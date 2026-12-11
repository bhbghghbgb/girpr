//! Session lifecycle and identity checks for fast resume.
//!
//! This is the facade-side half of the feature. The [`girpr_fast_resume`] leaf
//! owns the byte format and the pure comparisons; this module answers the two
//! questions the phases have to ask: *is this record usable for this run?* and
//! *did the target roll while the live APIs were queried?*
//!
//! The stat guard returns the rels that still pass and the plan phase applies
//! them as a filter; the recorder collects rels whose whole-file gate passed in
//! this run and [`store`] commits them under the install lock. A failed fetch or
//! a record I/O error never deletes evidence.

mod gate;
mod identity;
mod observations;
mod recorder;

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

use anyhow::anyhow;

#[cfg(test)]
pub(crate) use gate::mtime_ns_of;
use gate::now_ns;
pub(crate) use gate::{GateSnapshot, gate_snapshot_at, gate_snapshot_for, stat_validated_rels};
use girpr_fast_resume::{
    CONFIG_REVISION, Fingerprint, ManifestIdentity, MetaRows, STATE_VERSION, StateDb, StateError,
    TargetIdentity, VerifiedRec, VerifiedRow, discard_state_record, lock_sidecar_path, state_path,
};
#[cfg(test)]
use identity::DEPRECATED_HASH_UNAVAILABLE;
use identity::carried_identity;
pub use identity::{
    carried_manifest_identities, fingerprint_of, identity_differences, manifest_roll_of,
    target_identity_of,
};
pub(crate) use identity::{is_unusable_record, record_failure};
pub use observations::{ManifestObservations, TargetObservations, manifest_observations_of};
pub use recorder::VerifiedFile;
#[cfg(test)]
pub(crate) use recorder::note_outcome;
pub(crate) use recorder::{Recorder, RecorderOutcome, SessionRecorder, note_gated_outcome};

use crate::config::{RunCtx, RunFailure};
use crate::repair::Meta;
use crate::util;

/// What a committed store reports to `SUMMARY`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreOutcome {
    /// `written` for a fresh record, `reused` when the batch changes
    /// nothing that was recorded, `updated` when any row or manifest
    /// identity it writes differs from the recorded one.
    pub state: &'static str,
    /// Files the recorded session's plan filter skipped without reading.
    pub skipped: u64,
}

/// What this run may do with the session record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionMode {
    /// Neither opt-in: the record was discarded (if one existed) and stays
    /// untouched by the rest of the run.
    Plain,
    /// Opt-in with no usable record: a fresh session that a later commit will
    /// write before `execute_phase` returns.
    Fresh,
    /// A compatible record: verified rows and the session-end guard value came
    /// from one read snapshot.
    Reuse {
        files: Vec<VerifiedFile>,
        session_end_ns: i64,
    },
    /// Positive evidence invalidated the record this run: no skip and no store.
    Discarded,
}

/// The prepared session, lent to both phases.
///
/// `fingerprint` is the configuration a later store would write; `dropped_rows`
/// collects rows the future stat guard removes. Both are public because the
/// recorder and the store are part of this same module family.
pub struct Session {
    pub mode: SessionMode,
    pub fingerprint: Option<Fingerprint>,
    /// Rows the stat guard drops; kept here so recorder and store share
    /// the same session value. Filled only in writable modes: a read-only run
    /// must not queue a delete it will never commit.
    pub dropped_rows: Vec<String>,
    /// The record's path, kept so a roll can discard it without reopening redb.
    state_path: PathBuf,
    /// The record's target identity, when a compatible record was loaded.
    target: Option<TargetIdentity>,
    /// Files the recorded session's plan filter skipped. Set in the plan
    /// phase from the full plan minus the filtered view, not from the ordinary
    /// `files_skipped` counter, and reported only after a successful store.
    pub resume_skipped: u64,
    /// A live target rolled this run. Set even when `--fast-resume` immediately
    /// starts a fresh record, so the `SUMMARY` can report the discard instead
    /// of the fresh write that follows it.
    pub rolled: bool,
    /// A manifest identity rolled this run. Set by the caller when the plan
    /// phase compares fresh identities with the recorded ones; it makes a
    /// store report `updated` even when no verified file row changed (a
    /// patch-only or build-id-only roll, for instance). Cleared on a whole
    /// record roll and on a fresh reset.
    pub manifest_rolled: bool,
    /// The manifest identities the reused record held, loaded in [`prepare`]
    /// before the handle was dropped. Empty on a fresh or discarded session.
    manifests: Vec<ManifestIdentity>,
    /// A plain run found a record at prepare time. The actual delete is
    /// deferred until `run()` knows the invocation succeeded; a fatal `Err`
    /// leaves the record untouched.
    pub pending_discard: bool,
}

impl Session {
    fn new(state_path: PathBuf) -> Self {
        Self {
            mode: SessionMode::Plain,
            fingerprint: None,
            dropped_rows: Vec::new(),
            state_path,
            target: None,
            resume_skipped: 0,
            rolled: false,
            manifest_rolled: false,
            manifests: Vec::new(),
            pending_discard: false,
        }
    }

    /// The verified rows this run may skip, empty unless a record was reused.
    pub fn verified(&self) -> &[VerifiedFile] {
        match &self.mode {
            SessionMode::Reuse { files, .. } => files,
            _ => &[],
        }
    }

    /// The identity recorded by the reused record, if any.
    pub(crate) fn recorded_target(&self) -> Option<&TargetIdentity> {
        self.target.as_ref()
    }

    /// The manifest identities recorded by the reused record, for the partial
    /// roll comparison. Empty unless a record was loaded in [`prepare`].
    pub fn recorded_manifests(&self) -> &[ManifestIdentity] {
        &self.manifests
    }

    /// A live target roll: warn, discard the record under its sidecar lock,
    /// and make sure neither the scan nor the store treats this run as a
    /// resume.
    ///
    /// Returns whether the old record is actually gone. A failed or refused
    /// delete (the sidecar held by another run, a file that cannot be
    /// removed) is a warning, never a run failure: the run against the new
    /// target must proceed either way, but it must proceed *discarded* —
    /// the caller may only start a fresh record via [`fresh_after_roll`]
    /// when this returned `true`, because a fresh store over a surviving
    /// record would merge the old target's rows into the new record. When
    /// the record was discarded, its manifest identities and partial-roll
    /// flag are cleared too.
    ///
    /// [`fresh_after_roll`]: Session::fresh_after_roll
    pub fn note_target_roll(&mut self) -> bool {
        tracing::warn!(
            path = %self.state_path.display(),
            "fast-resume record discarded: the live target rolled"
        );
        let discarded = discard_best_effort(&self.state_path);
        self.mode = SessionMode::Discarded;
        self.target = None;
        self.manifests.clear();
        self.manifest_rolled = false;
        self.rolled = true;
        discarded
    }

    /// Invalidate only the rows proved by the named manifest keys.
    ///
    /// `changed` holds `"<family>:<subsystem>"` table keys whose identities
    /// rolled: a digest changed or a required-family key disappeared. Every
    /// reused row whose subsystem is one of them is removed from the set the
    /// plan will skip, and its rel is returned so the caller can queue it for
    /// deletion at the store. A brand-new key produces no drops because no row
    /// can carry it yet.
    ///
    /// This is a *partial* roll: the database is left intact, `rolled` stays
    /// `false`, and the fingerprint, target and config are untouched — under
    /// `--resume` the run continues normally with the same record.
    pub fn note_manifest_roll(&mut self, changed: &[String]) -> Vec<String> {
        tracing::warn!(
            manifests = %changed.join(", "),
            "fast-resume record: manifest identities changed; invalidating only their rows"
        );
        self.manifest_rolled = true;
        let mut dropped = Vec::new();
        if let SessionMode::Reuse { files, .. } = &mut self.mode {
            files.retain(|file| {
                if changed.contains(&file.subsystem) {
                    dropped.push(file.rel.clone());
                    false
                } else {
                    true
                }
            });
        }
        dropped
    }

    /// `--fast-resume` starts a fresh record for the *new* target after a roll.
    ///
    /// Call only when [`note_target_roll`](Session::note_target_roll) actually
    /// discarded the old record: the verified rows, the stat-guard drop
    /// queue and the recorded identity all describe the old target and must be
    /// dropped. The fingerprint stays: the CLI flags still describe this run,
    /// so the fresh record is written with the same fingerprint at the store.
    /// `--resume` does not call this — its CLI config came from the discarded
    /// record and must be re-supplied by the next invocation.
    pub fn fresh_after_roll(&mut self) {
        self.mode = SessionMode::Fresh;
        self.dropped_rows.clear();
        self.target = None;
        self.manifests.clear();
        self.manifest_rolled = false;
    }

    /// Only a fresh or reused session may write a record. Plain and discarded
    /// runs leave the file alone after the prepare-time discard.
    pub fn should_store(&self) -> bool {
        matches!(self.mode, SessionMode::Fresh | SessionMode::Reuse { .. })
    }
}

/// Discard the record at prepare time, where proceeding fresh depends on
/// the old record being gone. A failure to discard is a write-class run
/// failure naming the discard, never a silent fresh start over the
/// surviving record.
fn discard_strict(session: &Session) -> Result<(), RunFailure> {
    discard_state_record(&session.state_path).map_err(|e| {
        RunFailure::write(anyhow!(
            "cannot discard the fast-resume record at {}: {e}",
            session.state_path.display()
        ))
    })
}

/// Called from `run()` after argument validation and before `plan_phase`.
///
/// The plain run only discards; the two opt-ins open the record read-only, take
/// one snapshot of its rows, and leave the handle closed so a later store can
/// take the exclusive sidecar under the install lock.
pub fn prepare(ctx: &RunCtx) -> Result<Session, RunFailure> {
    let mut session = Session::new(state_path(&ctx.game_dir));

    // Unflagged: self-cleaning, best-effort, warning only. The delete is
    // deferred until `run()` knows the invocation succeeded: a fatal `Err`
    // leaves the record untouched. The warning stays here so a plain run's
    // stderr contract does not depend on which phase later fails.
    if !ctx.fast_resume && !ctx.resume {
        if session.state_path.exists() || lock_sidecar_path(&session.state_path).exists() {
            session.pending_discard = true;
            tracing::warn!(
                path = %session.state_path.display(),
                "discarded the fast-resume record: an unflagged run does not reuse it"
            );
        }
        return Ok(session);
    }

    let current = fingerprint_of(ctx);

    // The discard-and-start-fresh tail shared by the branches below. Each
    // branch keeps its own warning (and fields) and says explicitly whether
    // it discards or propagates; this only runs the discard itself.
    fn discard_fresh(session: Session, current: Fingerprint) -> Result<Session, RunFailure> {
        discard_strict(&session)?;
        fresh(session, current)
    }

    let db = match StateDb::open_existing(&ctx.game_dir) {
        Ok(db) => db,
        Err(StateError::Io(e)) if e.kind() == io::ErrorKind::NotFound => {
            // `--fast-resume` starts fresh; under `--resume` the file vanished
            // between `into_ctx` and here, which is worth a warning but is not
            // a reason to invent a config or fail the run.
            if ctx.resume {
                tracing::warn!(
                    path = %session.state_path.display(),
                    "the fast-resume record vanished after configuration was loaded; running fresh"
                );
            }
            return fresh(session, current);
        }
        Err(StateError::VersionMismatch { found, expected }) if ctx.fast_resume => {
            tracing::warn!(
                path = %session.state_path.display(),
                found,
                expected,
                "discarded the fast-resume record: unsupported state version"
            );
            return discard_fresh(session, current);
        }
        Err(StateError::ConfigRevisionMismatch { found, expected }) if ctx.fast_resume => {
            tracing::warn!(
                path = %session.state_path.display(),
                found,
                expected,
                "discarded the fast-resume record: incompatible config revision"
            );
            return discard_fresh(session, current);
        }
        Err(StateError::Corrupt(reason)) if ctx.fast_resume => {
            tracing::warn!(
                path = %session.state_path.display(),
                %reason,
                "discarded the fast-resume record: the database could not be decoded"
            );
            return discard_fresh(session, current);
        }
        // A whole file that is not a database at all arrives as I/O of the
        // corrupt-record kinds, not as `Corrupt`: under `--fast-resume` it
        // takes the same warn + discard + fresh path, while `--resume`
        // classifies it usage below (`record_failure` owns that mapping).
        Err(StateError::Io(e))
            if ctx.fast_resume
                && matches!(
                    e.kind(),
                    io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
                ) =>
        {
            tracing::warn!(
                path = %session.state_path.display(),
                error = %e,
                "discarded the fast-resume record: the database could not be decoded"
            );
            return discard_fresh(session, current);
        }
        // Busy or a real I/O error is an environment failure (write class,
        // like the same failure at store time); any other unusable record
        // under `--resume` stays a usage error. Nothing is deleted — an I/O
        // failure is not evidence that the recorded verdicts are wrong, so
        // the file is kept for inspection either way.
        Err(e) => {
            return Err(record_failure(
                format!(
                    "cannot use the fast-resume record at {}: {e}",
                    session.state_path.display()
                ),
                &e,
            ));
        }
    };

    // One read of the opened record, mapped like the open above: the rows
    // on success; warn + drop the handle + discard-and-fresh for an
    // unusable record under `--fast-resume`; the record-kept failure
    // otherwise. The context named at each call site is the read's part of
    // that failure's message.
    macro_rules! read_or_discard {
        ($read:expr, $context:literal) => {
            match $read {
                Ok(rows) => rows,
                Err(e) if ctx.fast_resume && is_unusable_record(&e) => {
                    tracing::warn!(
                        path = %session.state_path.display(),
                        error = %e,
                        "discarded the fast-resume record: the database could not be decoded"
                    );
                    drop(db);
                    return discard_fresh(session, current);
                }
                Err(e) => {
                    return Err(record_failure(
                        format!("{} at {}: {e}", $context, session.state_path.display()),
                        &e,
                    ));
                }
            }
        };
    }

    // The open already decoded every row, so a failure here is a race (the
    // file changed under the shared sidecar) or a storage failure. An
    // unusable-record failure still takes the `--fast-resume` discard path
    // below; a genuine I/O failure keeps the write class either way and
    // keeps the record.
    let meta_rows = read_or_discard!(db.read_meta(), "cannot read the fast-resume record");

    if ctx.fast_resume {
        let differences = current.differences(&meta_rows.fingerprint);
        if !differences.is_empty() {
            // Keep the record: the caller may want to fix the flags and retry.
            return Err(RunFailure::usage(anyhow!(
                "--fast-resume cannot reuse the recorded session; differing config fields: {} \
                 (record kept at {})",
                differences.join(", "),
                session.state_path.display()
            )));
        }
    } else {
        // `into_ctx` built the config from this record. Re-validate it here in
        // case the file was replaced in between. `plan_out_requested` is now a
        // restored field too, so the fingerprint round-trips byte-for-byte and
        // no field needs a special case here.
        let differences = current.differences(&meta_rows.fingerprint);
        if !differences.is_empty() {
            return Err(RunFailure::usage(anyhow!(
                "--resume record at {} no longer matches the loaded config: {}",
                session.state_path.display(),
                differences.join(", ")
            )));
        }
    }

    let files = read_or_discard!(
        db.snapshot_files(),
        "cannot read verified rows from the fast-resume record"
    )
    .into_iter()
    .map(|(rel, row)| VerifiedFile {
        rel,
        rec: row.rec,
        subsystem: row.subsystem,
    })
    .collect();
    // Load the manifest identities from the same open handle, before the
    // shared sidecar is dropped. The plan phase compares these with fresh
    // identities to invalidate one manifest's rows without dropping the rest.
    let manifests = read_or_discard!(
        db.snapshot_manifests(),
        "cannot read manifest identities from the fast-resume record"
    );
    // Close the shared sidecar before any later writer needs the exclusive one.
    drop(db);

    reuse(session, current, meta_rows, files, manifests, ctx.resume)
}

fn fresh(mut session: Session, fingerprint: Fingerprint) -> Result<Session, RunFailure> {
    session.mode = SessionMode::Fresh;
    session.fingerprint = Some(fingerprint);
    Ok(session)
}

fn reuse(
    mut session: Session,
    fingerprint: Fingerprint,
    rows: MetaRows,
    files: Vec<VerifiedFile>,
    manifests: Vec<ManifestIdentity>,
    resumed: bool,
) -> Result<Session, RunFailure> {
    let MetaRows {
        target,
        session_end_ns,
        fingerprint: recorded_fingerprint,
        ..
    } = rows;
    session.mode = SessionMode::Reuse {
        files,
        session_end_ns,
    };
    session.manifests = manifests;
    // A resumed run carries the recorded shape forward (its plan-out path was
    // deliberately not restored); a `--fast-resume` run reuses only an
    // identical fingerprint, so either spelling is the same there.
    session.fingerprint = Some(if resumed {
        recorded_fingerprint
    } else {
        fingerprint
    });
    session.target = Some(target);
    Ok(session)
}

/// Remove the database and its sidecar under the sidecar lock, warning on
/// any failure and reporting whether the record is actually gone. This is
/// the discard a whole-record roll performs: the caller may only proceed
/// as if discarded when this returned `true`.
fn discard_best_effort(path: &Path) -> bool {
    match discard_state_record(path) {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!(
                path = %path.display(),
                error = %e,
                "could not discard the fast-resume record"
            );
            false
        }
    }
}

/// Perform the plain run's deferred discard, once the run is known to have
/// succeeded. Called by `run()` only on its `Ok` return; a fatal `Err` skips it
/// so the record stays available for inspection.
///
/// The sidecar lock is held exclusively across the delete itself, so no
/// other run can open the record in between and have it unlinked under it.
/// A sidecar held by another run is never forced: the other run still owns
/// the state, so this run warns and leaves both files in place. A real
/// delete failure is a warning too — a plain run stores nothing, so a
/// surviving record can merge into nothing. (The discards a fresh start
/// depends on are strict instead: see [`discard_strict`].)
pub fn finish_pending_discard(session: &Session) {
    if !session.pending_discard {
        return;
    }
    match discard_state_record(&session.state_path) {
        Ok(()) => {}
        Err(StateError::Busy) => {
            tracing::warn!(
                path = %session.state_path.display(),
                "did not discard the fast-resume record: its sidecar is held by another run"
            );
        }
        Err(e) => {
            tracing::warn!(
                path = %session.state_path.display(),
                error = %e,
                "could not discard the fast-resume record"
            );
        }
    }
}

/// Commit the session record. Called only from `execute_phase`, while the
/// single-writer lock is held, immediately before each successful return.
///
/// Every gate is repeated here rather than trusted to the call site: a plain,
/// read-only, plan-only or discarded session returns `None` without opening
/// redb, so no `SUMMARY` key can appear for one of those runs. A write or
/// commit failure is an exit-3 failure naming the state path; a crash before
/// the commit can lose a row but can never record an unverified file.
///
/// One pinned [`girpr_fast_resume::StateWrite`] holds every mutation, so no
/// batch threshold can commit part of the batch: meta rows, the manifest
/// identities, the stat guard's and roll's removals and the recorder's rows
/// land in one transaction or none, and the record describes exactly one
/// session end. The same batch sweeps any recorded row whose proving
/// subsystem is no longer recorded, or rolled to a new digest, and that
/// this run did not re-prove — an orphaned row must not outlive the
/// identity that proved it merely because the plan phase queued no drop
/// for it. Each recorded path is re-snapshotted **inside the lock** and
/// compared with the
/// snapshot taken when its gate passed: a vanished file, a non-regular
/// target, an unknown mtime or any change since the gate is skipped, never
/// recorded with whatever stat the file happens to have now — one extra
/// verification next time is always safer than a bogus row for bytes that
/// were never gated. The recorder pairs each rel with the subsystem that
/// proved it and that gate's snapshot, so a row is never stored with a
/// guessed owner or a guessed stat.
pub fn store(
    ctx: &RunCtx,
    session: &Session,
    recorder: Option<Recorder>,
    meta: &Meta,
    observations: &TargetObservations,
    manifest_observations: &ManifestObservations,
    game_dir: &Path,
) -> Result<Option<StoreOutcome>, RunFailure> {
    if !session.should_store()
        || ctx.readonly()
        || ctx.check_only
        || ctx.print_plan
        || ctx.purge_only
    {
        return Ok(None);
    }

    let path = session.state_path.display().to_string();
    let fail = |e: girpr_fast_resume::StateError| {
        RunFailure::write(anyhow!("write fast-resume record at {path}: {e}"))
    };
    let mut db = StateDb::open_create(&ctx.game_dir).map_err(fail)?;

    // Snapshot the successful (rel, subsystem, gate snapshot) triples before
    // starting the batch. The recorder is no longer written after the unit
    // window returns, so one lock covers them.
    let rels = recorder.as_ref().map(|recorder| {
        let guard = recorder.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .rels
            .iter()
            .map(|(rel, gate)| (rel.clone(), gate.subsystem.clone(), gate.snapshot))
            .collect::<Vec<_>>()
    });
    // Re-snapshot every gated rel under the install lock and keep only the
    // ones that still match the snapshot taken when their gate passed. A
    // file changed, replaced or vanished since its gate — or one that can
    // no longer be snapshotted at all — is not stored: recording its
    // current stat would mint a row for bytes this run never gated. This
    // runs before the pinned batch opens, so no database transaction is
    // held across the stats.
    let storable: Vec<(String, String, VerifiedRec)> =
        rels.as_ref().map_or_else(Vec::new, |rels| {
            rels.iter()
                .filter_map(|(rel, subsystem, snapshot)| {
                    let current = util::contained_join(game_dir, rel)
                        .ok()
                        .and_then(|path| gate_snapshot_at(&path));
                    current
                        .filter(|current| snapshot.matches(current))
                        .map(|_| (rel.clone(), subsystem.clone(), snapshot.rec))
                })
                .collect()
        });
    // Snapshot the record's own rows before the batch. They feed the sweep
    // below (each row's recorded subsystem) and the outcome, which compares
    // the rows this batch will actually write against the rows already
    // recorded.
    let existing_rows = db.snapshot_files().map_err(fail)?;
    let existing: HashSet<String> = existing_rows.iter().map(|(rel, _)| rel.clone()).collect();

    // A failed patch fetch carries the recorded patch identity forward; every
    // other fresh identity is written as observed. An identity that genuinely
    // disappeared is removed from the table in the same pinned commit that
    // writes the new identities and drops the rows they invalidate, so the
    // table never carries a new digest beside stale rows through a crash.
    let recorded_manifests = db.snapshot_manifests().map_err(fail)?;
    // A fresh record starts from nothing this run observed: it must not
    // carry a patch identity forward from whatever record happens to sit
    // at the path (a discarded-then-swapped file would otherwise smuggle
    // the old target's identity into the new record). A reused record
    // carries its recorded patch identity forward as before.
    let fresh_session = matches!(session.mode, SessionMode::Fresh);
    let identities = if fresh_session {
        manifest_observations.all().into_iter().cloned().collect()
    } else {
        carried_manifest_identities(manifest_observations, &recorded_manifests)
    };
    let present: HashMap<String, String> = identities
        .iter()
        .map(|id| (id.key(), id.digest.clone()))
        .collect();
    let recorded_by_key: HashMap<String, String> = recorded_manifests
        .iter()
        .map(|id| (id.key(), id.digest.clone()))
        .collect();
    let gone: Vec<ManifestIdentity> = recorded_manifests
        .iter()
        .filter(|id| !present.contains_key(&id.key()))
        .cloned()
        .collect();

    // Rows to drop in this batch beyond the drops the plan phase already
    // queued: every recorded row this run did not re-prove whose subsystem
    // is not recorded with an unchanged digest — because the identity is
    // gone from the table, or because the fresh digest rolled — and, for a
    // fresh session, every recorded row at the path without exception.
    // Keeping
    // such a row would let a later run trust a verdict whose proving
    // manifest this record no longer holds; dropping it costs one extra
    // verification. Rows the recorder re-proved keep their place (they are
    // rewritten below from their gate snapshots when the re-snapshot
    // matches), and rows already queued are removed once, by the queue.
    let reproved: HashSet<&str> = rels.as_ref().map_or_else(HashSet::default, |rels| {
        rels.iter().map(|(rel, ..)| rel.as_str()).collect()
    });
    let queued: HashSet<&str> = session.dropped_rows.iter().map(String::as_str).collect();
    // Every recorded row whose proving identity does not survive unchanged
    // into this record. A fresh session counts every row already at the
    // path, even one whose subsystem digest is unchanged: the discard that
    // preceded it may have failed or the file may have been swapped in
    // since prepare, and a fresh record must never inherit rows this run
    // did not prove.
    let stale: HashSet<&str> = existing_rows
        .iter()
        .filter(|(_, row)| {
            fresh_session
                || !matches!(
                    (
                        recorded_by_key.get(&row.subsystem),
                        present.get(&row.subsystem),
                    ),
                    (Some(recorded), Some(fresh)) if recorded == fresh,
                )
        })
        .map(|(rel, _)| rel.as_str())
        .collect();
    // Rows re-proved by the recorder are rewritten by the recorder loop
    // below (or removed there when the re-snapshot cannot match), and rows
    // the plan phase queued are removed by the queue, so neither is swept
    // here.
    let swept: Vec<String> = existing_rows
        .iter()
        .filter(|(rel, _)| {
            stale.contains(rel.as_str())
                && !reproved.contains(rel.as_str())
                && !queued.contains(rel.as_str())
        })
        .map(|(rel, _)| rel.clone())
        .collect();

    // The outcome is computed from what the batch below will actually write
    // and remove, all of it derived from the re-snapshot at the top of this
    // function: a storable row whose recorded row is absent or differs in
    // stat or subsystem is a change, as is a re-proved row the re-snapshot
    // could not keep whose proving identity rolled (the recorder loop below
    // removes it, a removal neither the sweep nor the drop queue covers),
    // and any manifest identity the batch rewrites or removes. A vanished
    // new rel is in none of those sets, and a re-proof identical to the
    // recorded row changes nothing — so the reported state describes the
    // rows actually written, not the rows the recorder hoped to write.
    let existing_by_rel: HashMap<&str, &VerifiedRow> = existing_rows
        .iter()
        .map(|(rel, row)| (rel.as_str(), row))
        .collect();
    let written_changed =
        storable.iter().any(
            |(rel, subsystem, rec)| match existing_by_rel.get(rel.as_str()) {
                None => true,
                Some(row) => row.subsystem != *subsystem || row.rec != *rec,
            },
        );
    let stored_rels: HashSet<&str> = storable.iter().map(|(rel, _, _)| rel.as_str()).collect();
    let reproved_removed = rels.as_ref().is_some_and(|rels| {
        rels.iter().any(|(rel, _, _)| {
            !stored_rels.contains(rel.as_str())
                && stale.contains(rel.as_str())
                && existing.contains(rel)
        })
    });
    let identities_changed = present != recorded_by_key;

    let outcome = StoreOutcome {
        state: match session.mode {
            SessionMode::Fresh => "written",
            SessionMode::Reuse { .. }
                if written_changed
                    || reproved_removed
                    || identities_changed
                    || !session.dropped_rows.is_empty()
                    || !swept.is_empty()
                    || session.manifest_rolled =>
            {
                "updated"
            }
            SessionMode::Reuse { .. } => "reused",
            _ => unreachable!("gated by should_store"),
        },
        skipped: session.resume_skipped,
    };

    let commit = (|| -> std::result::Result<(), girpr_fast_resume::StateError> {
        // Pinned: no batch threshold may commit the new digests ahead of
        // the removals they invalidate. Everything below lands at the one
        // commit or not at all.
        let mut w = db.begin_write_pinned()?;
        w.put_meta_schema(STATE_VERSION)?;
        w.put_meta_config_revision(CONFIG_REVISION)?;
        w.put_meta_fingerprint(&fingerprint_of(ctx))?;
        // A failed best-effort fetch must not overwrite recorded identity with
        // a sentinel: the next run needs that value to notice a real roll.
        w.put_meta_target(&carried_identity(
            target_identity_of(ctx, meta, observations),
            session.recorded_target(),
        ))?;
        w.put_meta_session_end_ns(now_ns())?;
        for identity in &identities {
            w.put_manifest(identity)?;
        }
        for identity in &gone {
            w.remove_manifest(identity.family, &identity.subsystem)?;
        }
        for rel in &session.dropped_rows {
            w.remove_file(rel)?;
        }
        for rel in &swept {
            w.remove_file(rel)?;
        }
        if let Some(rels) = &rels {
            // Only the rels the re-snapshot above kept are written, with
            // the stat taken at their gate (the re-snapshot proved it is
            // still the file's stat). Everything else the recorder noted
            // is skipped here.
            let stored: HashSet<&str> = storable.iter().map(|(rel, _, _)| rel.as_str()).collect();
            for (rel, subsystem, snapshot) in rels {
                if stored.contains(rel.as_str()) {
                    w.put_file(
                        rel,
                        VerifiedRow {
                            rec: snapshot.rec,
                            subsystem: subsystem.clone(),
                        },
                    )?;
                } else if stale.contains(rel.as_str()) {
                    // The sweep above spared this row only because the
                    // recorder re-proved it, expecting the rewrite above to
                    // replace it. When the re-snapshot cannot match — the
                    // file vanished or changed since its gate — the rewrite
                    // never happens, so a stale row whose proving identity
                    // rolled or is gone must be removed here rather than
                    // survive beside the new digest.
                    w.remove_file(rel)?;
                }
            }
        }
        w.commit()
    })();
    commit.map_err(fail)?;
    Ok(Some(outcome))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Biz;
    use crate::hyp::PatchBuildIdentity;
    use crate::retry::BackoffPolicy;
    use crate::sophon::SophonChunkFile;
    use crate::test_support::ctx_default;
    use girpr_dispatch::{DispatchInfo, ManifestDescriptor, ManifestKind};
    use girpr_fast_resume::ManifestFamily;
    use girpr_fetch::hyp::{
        ChunkBuild, ChunkManifestMeta, GameBranchPackage, GameConfig, GameIdRef, HypClient,
        ManifestFile,
    };
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    /// Write a file with an exact mtime, so a recorded row can be compared to
    /// a known nanosecond stamp instead of whatever the host happens to give.
    pub(crate) fn write_stamped(
        dir: &Path,
        rel: &str,
        bytes: &[u8],
        secs: i64,
        nanos: u32,
    ) -> PathBuf {
        let path = dir.join(rel);
        std::fs::write(&path, bytes).unwrap();
        let stamp = filetime::FileTime::from_unix_time(secs, nanos);
        #[allow(deprecated)] // filetime 0.2.30 defers these setters to std
        filetime::set_file_mtime(&path, stamp).unwrap();
        path
    }

    pub(crate) fn meta(dispatch: Option<DispatchInfo>) -> Meta {
        let descriptor = ManifestDescriptor {
            kind: ManifestKind::Res,
            url: "http://127.0.0.1:1/manifest".into(),
            expected_md5: "md5".into(),
            expected_size: 42,
            mirror_rel: "res/manifest".into(),
        };
        let dispatch = dispatch.map(|mut d| {
            d.manifest_digests = [descriptor.clone(), descriptor.clone(), descriptor.clone()];
            d
        });
        Meta {
            hyp: HypClient::new_with_bases(
                Biz::Hk4eGlobal,
                "http://127.0.0.1:1".into(),
                "http://127.0.0.1:1".into(),
                BackoffPolicy::none(),
            )
            .expect("a loopback client is built without I/O"),
            config: GameConfig {
                exe_file_name: "game.exe".into(),
                audio_pkg_scan_dir: "scan".into(),
                audio_pkg_res_dir: "res".into(),
                audio_pkg_cache_dir: "cache".into(),
                default_download_mode: "chunk".into(),
                res_category_dir: "categories".into(),
                blacklist_dir: "blacklist".into(),
                enable_resource_blacklist: true,
                game: Some(GameIdRef {
                    id: "id".into(),
                    biz: "hk4e_global".into(),
                }),
            },
            branch: GameBranchPackage {
                package_id: "pkg".into(),
                branch: "main".into(),
                password: "pw".into(),
                tag: "7.2.0".into(),
                diff_tags: vec!["7.1.0".into(), "7.0.0".into()],
            },
            latest: "7.2.0".into(),
            latest_build: ChunkBuild {
                build_id: "b1".into(),
                tag: "7.2.0".into(),
                manifests: Vec::new(),
            },
            local_build: None,
            local_version: None,
            ignore: HashSet::from(["x".into()]),
            blacklist: HashSet::from(["y".into()]),
            audio: HashSet::from(["en-us".into(), "zh-cn".into()]),
            dispatch,
        }
    }

    pub(crate) fn dispatch(version: &str) -> DispatchInfo {
        DispatchInfo {
            game_version: version.into(),
            channel_name: "not identity".into(),
            server_name: "not identity".into(),
            codename: "hk4e_global".into(),
            res_revision: 1,
            data_revision: 2,
            silence_revision: 3,
            audio_revision: 4,
            res_hash: "r".into(),
            data_hash: "d".into(),
            silence_hash: "s".into(),
            audio_hash: "a".into(),
            client_game_res_url: "http://url".into(),
            client_design_data_url: "http://url".into(),
            client_silence_data_url: "http://url".into(),
            client_audio_assets_url: "http://url".into(),
            manifest_digests: [
                ManifestDescriptor {
                    kind: ManifestKind::Res,
                    url: "http://url".into(),
                    expected_md5: "m1".into(),
                    expected_size: 1,
                    mirror_rel: "res/1".into(),
                },
                ManifestDescriptor {
                    kind: ManifestKind::Data,
                    url: "http://url".into(),
                    expected_md5: "m2".into(),
                    expected_size: 2,
                    mirror_rel: "data/2".into(),
                },
                ManifestDescriptor {
                    kind: ManifestKind::Silence,
                    url: "http://url".into(),
                    expected_md5: "m3".into(),
                    expected_size: 3,
                    mirror_rel: "silence/3".into(),
                },
            ],
        }
    }

    /// An owners map naming each rel as proved by one chunk manifest.
    pub(crate) fn owners(rels: &[&str]) -> HashMap<String, String> {
        rels.iter()
            .map(|rel| ((*rel).to_owned(), "chunk:en-us".to_owned()))
            .collect()
    }

    /// A recorder that will accept exactly `rels`.
    pub(crate) fn recorder(rels: &[&str]) -> Recorder {
        Arc::new(Mutex::new(SessionRecorder::new(owners(rels))))
    }

    /// A snapshot under no filesystem identity — the recorder-only tests
    /// never reach a store that would compare it. Store tests take a real
    /// [`gate_snapshot_at`] so their files match at the re-snapshot.
    pub(crate) fn dummy_snapshot() -> GateSnapshot {
        GateSnapshot {
            rec: VerifiedRec {
                size: 1,
                mtime_ns: 2,
            },
            identity: None,
        }
    }

    pub(crate) fn chunk_meta(
        field: &str,
        checksum: &str,
        id: &str,
        size: i64,
    ) -> ChunkManifestMeta {
        ChunkManifestMeta {
            category_id: field.to_owned(),
            category_name: field.to_owned(),
            matching_field: field.to_owned(),
            manifest: ManifestFile {
                id: id.to_owned(),
                checksum: checksum.to_owned(),
                compressed_size: size,
                uncompressed_size: size,
            },
            chunk_download: Default::default(),
            manifest_download: Default::default(),
        }
    }

    pub(crate) fn chunk_file(rel: &str) -> SophonChunkFile {
        SophonChunkFile {
            file: rel.to_owned(),
            chunks: Vec::new(),
            is_folder: false,
            size: 1,
            md5: "m".into(),
        }
    }

    /// Observations with the given deprecated hash and patch tag. `None`
    /// simulates a skipped or failed fetch.
    pub(crate) fn observations(hash: Option<&str>, patch_tag: Option<&str>) -> TargetObservations {
        TargetObservations {
            deprecated_list_hash: hash.map(str::to_owned),
            patch_build: patch_tag.map(|tag| PatchBuildIdentity {
                build_id: "b1".into(),
                patch_id: "p1".into(),
                tag: tag.to_owned(),
            }),
        }
    }

    /// All four observation-backed fields at once, so a test can carry and
    /// roll each of them independently.
    fn full_observations(
        hash: &str,
        build_id: &str,
        patch_id: &str,
        patch_tag: &str,
    ) -> TargetObservations {
        TargetObservations {
            deprecated_list_hash: Some(hash.to_owned()),
            patch_build: Some(PatchBuildIdentity {
                build_id: build_id.to_owned(),
                patch_id: patch_id.to_owned(),
                tag: patch_tag.to_owned(),
            }),
        }
    }

    /// A run whose best-effort fetches all failed must keep both the recorded
    /// deprecated hash and the recorded patch manifest identity; otherwise a
    /// later run with a real (but different) value has nothing to compare
    /// against and silently reuses verdicts for a different target.
    #[test]
    fn store_carries_recorded_identity_when_a_fetch_was_unavailable() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "carry_identity");
        let game_dir = scratch.as_ref().to_path_buf();
        let ctx = ctx_default(game_dir.clone());
        let m = meta(None);
        let recorded_obs = full_observations("hash-a", "build-a", "patch-a", "7.2.0");
        let recorded = target_identity_of(&ctx, &m, &recorded_obs);
        let recorded_manifests = manifest_observations_of(&m, &[], &recorded_obs);

        // Seed the existing record with the patch identity a previous,
        // successful fetch wrote.
        {
            let mut db = StateDb::open_create(&game_dir).unwrap();
            let mut w = db.begin_write().unwrap();
            w.put_manifest(recorded_manifests.patch.as_ref().unwrap())
                .unwrap();
            w.commit().unwrap();
        }

        let mut reuse = Session::new(state_path(&game_dir));
        reuse.mode = SessionMode::Reuse {
            files: Vec::new(),
            session_end_ns: 1,
        };
        reuse.fingerprint = Some(fingerprint_of(&ctx));
        reuse.target = Some(recorded);
        // Every fetch failed this run: no hash, no patch-build identity.
        store(
            &ctx,
            &reuse,
            None,
            &m,
            &TargetObservations::default(),
            &ManifestObservations::default(),
            &game_dir,
        )
        .unwrap()
        .expect("a reused session stores");

        let db = StateDb::open_existing(&game_dir).unwrap();
        let stored = db.read_meta().unwrap().target;
        assert_eq!(stored.deprecated_list_hash, "hash-a");
        let manifests = db.snapshot_manifests().unwrap();
        let patch = manifests
            .iter()
            .find(|identity| identity.key() == "patch:patch")
            .expect("a failed patch fetch carries the recorded identity forward");
        assert_eq!(
            patch.digest,
            recorded_manifests.patch.as_ref().unwrap().digest
        );
        drop(db);

        // A later run with two different real observations rolls on both: the
        // deprecated hash in the whole-record identity and the patch digest in
        // the manifest identity.
        let later_obs = full_observations("hash-b", "build-b", "patch-b", "7.3.0");
        let later = target_identity_of(&ctx, &m, &later_obs);
        assert_eq!(
            identity_differences(&later, &stored),
            vec!["deprecated_list_hash"]
        );
        let later_patch = manifest_observations_of(&m, &[], &later_obs).patch.unwrap();
        assert_ne!(patch.digest, later_patch.digest);
    }

    #[test]
    fn fresh_store_keeps_the_unavailable_sentinels() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "fresh_sentinel");
        let game_dir = scratch.as_ref().to_path_buf();
        let ctx = ctx_default(game_dir.clone());
        let mut fresh = Session::new(state_path(&game_dir));
        fresh.mode = SessionMode::Fresh;
        fresh.fingerprint = Some(fingerprint_of(&ctx));
        store(
            &ctx,
            &fresh,
            None,
            &meta(None),
            &TargetObservations::default(),
            &ManifestObservations::default(),
            &game_dir,
        )
        .unwrap()
        .expect("a fresh session stores");

        let db = StateDb::open_existing(&game_dir).unwrap();
        let stored = db.read_meta().unwrap().target;
        assert_eq!(stored.deprecated_list_hash, DEPRECATED_HASH_UNAVAILABLE);
        assert!(
            db.snapshot_manifests().unwrap().is_empty(),
            "a fresh run with no observations records no manifest identity"
        );
    }

    #[test]
    fn session_helpers_track_reuse_and_roll() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "helpers");
        let path = state_path(&scratch);
        std::fs::write(&path, b"fake").unwrap();
        let mut session = Session::new(path.clone());
        assert!(!session.should_store());
        assert!(session.verified().is_empty());

        session.mode = SessionMode::Reuse {
            files: vec![VerifiedFile {
                rel: "a.dat".into(),
                rec: VerifiedRec {
                    size: 1,
                    mtime_ns: 2,
                },
                subsystem: "chunk:en-us".into(),
            }],
            session_end_ns: 3,
        };
        assert!(session.should_store());
        assert_eq!(session.verified().len(), 1);
        assert_eq!(session.verified()[0].rel, "a.dat");

        session.note_target_roll();
        assert!(
            session.rolled,
            "a roll is reported even after a fresh reset"
        );
        assert!(!session.should_store());
        assert!(session.verified().is_empty());
        assert!(!path.exists());

        // `--fast-resume` starts over with the still-current fingerprint; the
        // old rows and target must not leak into the fresh record.
        let fingerprint = session.fingerprint.clone();
        session.fresh_after_roll();
        assert!(session.rolled, "the SUMMARY still reports the discard");
        assert!(session.should_store());
        assert!(
            !path.exists(),
            "the reset does not resurrect the old record"
        );
        assert_eq!(session.fingerprint, fingerprint);
        assert!(session.recorded_target().is_none());
        assert!(session.dropped_rows.is_empty());
    }

    #[test]
    fn deferred_discard_deletes_only_a_pending_record() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "deferred_discard");
        let path = state_path(&scratch);
        std::fs::write(&path, b"fake").unwrap();
        let mut session = Session::new(path.clone());

        // No pending flag: a plain run that found nothing, and a fatal Err the
        // moment one was found, both leave the file alone.
        finish_pending_discard(&session);
        assert!(path.exists());

        session.pending_discard = true;
        finish_pending_discard(&session);
        assert!(!path.exists());
        assert!(!lock_sidecar_path(&path).exists());
    }

    #[test]
    fn deferred_discard_skips_a_record_whose_sidecar_is_held() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "deferred_held");
        let game_dir = scratch.as_ref().to_path_buf();
        let db = StateDb::open_create(&game_dir).unwrap();
        let mut session = Session::new(state_path(&game_dir));
        session.pending_discard = true;

        // A live reader owns the sidecar: the deferred discard must leave the
        // record for it instead of forcing a delete.
        finish_pending_discard(&session);
        assert!(state_path(&game_dir).exists());
        assert!(lock_sidecar_path(&state_path(&game_dir)).exists());
        drop(db);

        finish_pending_discard(&session);
        assert!(!state_path(&game_dir).exists());
        assert!(!lock_sidecar_path(&state_path(&game_dir)).exists());
    }

    #[test]
    fn store_noops_for_unflagged_read_only_and_discarded_sessions() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "store_gate");
        let game_dir = scratch.as_ref().to_path_buf();
        let path = state_path(&game_dir);
        let m = meta(None);
        let obs = TargetObservations::default();

        // Plain: no opt-in at all.
        let plain_ctx = ctx_default(game_dir.clone());
        let plain = Session::new(path.clone());
        assert!(
            store(
                &plain_ctx,
                &plain,
                None,
                &m,
                &obs,
                &ManifestObservations::default(),
                &game_dir,
            )
            .unwrap()
            .is_none()
        );
        assert!(!path.exists());

        // Opted in but read-only: a dry run never commits a record.
        let mut dry_ctx = ctx_default(game_dir.clone());
        dry_ctx.fast_resume = true;
        dry_ctx.dry_run = true;
        let mut dry = Session::new(path.clone());
        dry.mode = SessionMode::Fresh;
        let recorder = recorder(&["a.dat"]);
        note_outcome(
            Some(&recorder),
            "a.dat",
            RecorderOutcome::Repaired,
            Some(dummy_snapshot()),
        );
        assert!(
            store(
                &dry_ctx,
                &dry,
                Some(recorder),
                &m,
                &obs,
                &ManifestObservations::default(),
                &game_dir,
            )
            .unwrap()
            .is_none()
        );
        assert!(!path.exists());

        // Opted in, then the live target rolled: nothing is written.
        let mut rolled_ctx = ctx_default(game_dir.clone());
        rolled_ctx.fast_resume = true;
        let mut rolled = Session::new(path.clone());
        rolled.mode = SessionMode::Fresh;
        rolled.note_target_roll();
        assert!(
            store(
                &rolled_ctx,
                &rolled,
                None,
                &m,
                &obs,
                &ManifestObservations::default(),
                &game_dir,
            )
            .unwrap()
            .is_none()
        );
        assert!(!path.exists());
    }

    #[test]
    fn store_commits_a_fresh_record_with_only_verified_rows() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "store_fresh");
        let game_dir = scratch.as_ref().to_path_buf();
        let verified = write_stamped(&game_dir, "a.dat", b"abcd", 1_700_000_000, 0);
        let expected = VerifiedRec {
            size: 4,
            mtime_ns: mtime_ns_of(&std::fs::metadata(&verified).unwrap())
                .expect("the stamped file carries a known mtime"),
        };

        let mut ctx = ctx_default(game_dir.clone());
        ctx.fast_resume = true;
        let m = meta(None);
        let mut session = Session::new(state_path(&game_dir));
        session.mode = SessionMode::Fresh;
        session.fingerprint = Some(fingerprint_of(&ctx));
        let recorder = recorder(&["a.dat"]);
        note_outcome(
            Some(&recorder),
            "a.dat",
            RecorderOutcome::Repaired,
            gate_snapshot_at(&verified),
        );
        // The file never appeared, so it has no gate snapshot: it is
        // skipped, never given a bogus row.
        note_outcome(
            Some(&recorder),
            "gone.dat",
            RecorderOutcome::Skipped,
            gate_snapshot_at(&game_dir.join("gone.dat")),
        );
        let manifest = manifest_observations_of(&m, &[], &TargetObservations::default());

        let outcome = store(
            &ctx,
            &session,
            Some(recorder),
            &m,
            &TargetObservations::default(),
            &manifest,
            &game_dir,
        )
        .unwrap()
        .expect("a stored session reports its outcome");
        assert_eq!(
            outcome,
            StoreOutcome {
                state: "written",
                skipped: 0
            }
        );

        let db = StateDb::open_existing(&game_dir).unwrap();
        let rows = db.read_meta().unwrap();
        assert_eq!(rows.schema, STATE_VERSION);
        assert_eq!(rows.config_revision, CONFIG_REVISION);
        assert_eq!(
            db.snapshot_files().unwrap(),
            vec![(
                "a.dat".to_owned(),
                VerifiedRow {
                    rec: expected,
                    subsystem: "chunk:en-us".to_owned(),
                }
            )]
        );
        assert_eq!(
            db.snapshot_manifests().unwrap(),
            vec![manifest.build.clone().unwrap()],
            "the no-row build identity is recorded in a fresh store"
        );
    }

    #[test]
    fn store_distinguishes_reused_from_updated() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "store_reuse");
        let game_dir = scratch.as_ref().to_path_buf();
        write_stamped(&game_dir, "a.dat", b"abcd", 1_700_000_000, 0);
        write_stamped(&game_dir, "b.dat", b"efgh", 1_700_000_000, 0);
        let ctx = ctx_default(game_dir.clone());
        let m = meta(None);
        let obs = TargetObservations::default();
        let note = |recorder: &Recorder, rel: &str| {
            note_outcome(
                Some(recorder),
                rel,
                RecorderOutcome::Repaired,
                gate_snapshot_at(&game_dir.join(rel)),
            );
        };
        let manifest = manifest_observations_of(&m, &[], &obs);

        // First session: fresh, one verified row.
        let mut fresh = Session::new(state_path(&game_dir));
        fresh.mode = SessionMode::Fresh;
        fresh.fingerprint = Some(fingerprint_of(&ctx));
        let rec = recorder(&["a.dat"]);
        note(&rec, "a.dat");
        assert_eq!(
            store(
                &ctx,
                &fresh,
                Some(Arc::clone(&rec)),
                &m,
                &obs,
                &manifest,
                &game_dir
            )
            .unwrap()
            .unwrap()
            .state,
            "written"
        );

        // Re-proving the same row leaves the verified set unchanged.
        let mut reuse = Session::new(state_path(&game_dir));
        reuse.mode = SessionMode::Reuse {
            files: vec![VerifiedFile {
                rel: "a.dat".into(),
                rec: VerifiedRec {
                    size: 4,
                    mtime_ns: 1,
                },
                subsystem: "chunk:en-us".into(),
            }],
            session_end_ns: 2,
        };
        reuse.fingerprint = Some(fingerprint_of(&ctx));
        let again = recorder(&["a.dat"]);
        note(&again, "a.dat");
        assert_eq!(
            store(&ctx, &reuse, Some(again), &m, &obs, &manifest, &game_dir)
                .unwrap()
                .unwrap()
                .state,
            "reused"
        );

        // A new row and a dropped row make it an update.
        let mut changed = Session::new(state_path(&game_dir));
        changed.mode = SessionMode::Reuse {
            files: Vec::new(),
            session_end_ns: 2,
        };
        changed.fingerprint = Some(fingerprint_of(&ctx));
        changed.dropped_rows.push("a.dat".into());
        let newer = recorder(&["b.dat"]);
        note(&newer, "b.dat");
        assert_eq!(
            store(&ctx, &changed, Some(newer), &m, &obs, &manifest, &game_dir)
                .unwrap()
                .unwrap()
                .state,
            "updated"
        );
        let db = StateDb::open_existing(&game_dir).unwrap();
        let rows: Vec<_> = db
            .snapshot_files()
            .unwrap()
            .into_iter()
            .map(|(rel, _)| rel)
            .collect();
        assert_eq!(rows, vec!["b.dat".to_owned()]);
    }

    /// Seed a record holding one verified row under the given manifest
    /// observations, so a reuse store starts from a known recorded state.
    fn seed_record(game_dir: &Path, manifest: &ManifestObservations, rel: &str, row: VerifiedRow) {
        let mut db = StateDb::open_create(game_dir).unwrap();
        let mut w = db.begin_write().unwrap();
        for id in manifest.all() {
            w.put_manifest(id).unwrap();
        }
        w.put_file(rel, row).unwrap();
        w.commit().unwrap();
    }

    fn reuse_session(game_dir: &Path, ctx: &RunCtx) -> Session {
        let mut reuse = Session::new(state_path(game_dir));
        reuse.mode = SessionMode::Reuse {
            files: Vec::new(),
            session_end_ns: 1,
        };
        reuse.fingerprint = Some(fingerprint_of(ctx));
        reuse
    }

    /// The manifest observations whose identities match the seeded record:
    /// one chunk identity plus the no-row build identity.
    fn seeded_manifest(m: &Meta) -> ManifestObservations {
        let base = manifest_observations_of(m, &[], &TargetObservations::default());
        ManifestObservations {
            chunk: vec![identity(ManifestFamily::Chunk, "en-us", "d1")],
            build: base.build,
            ..ManifestObservations::default()
        }
    }

    /// A new rel the recorder proved but the store-time re-snapshot cannot
    /// keep (the file vanished) was never written, so it cannot make the
    /// store an update: the outcome and the recorded rows are both unchanged.
    #[test]
    fn a_vanished_new_row_keeps_a_reused_store_reused() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "vanished_new");
        let game_dir = scratch.as_ref().to_path_buf();
        let path = write_stamped(&game_dir, "a.dat", b"abcd", 1_700_000_000, 0);
        let expected = VerifiedRec {
            size: 4,
            mtime_ns: mtime_ns_of(&std::fs::metadata(&path).unwrap()).unwrap(),
        };
        let ctx = ctx_default(game_dir.clone());
        let m = meta(None);
        let manifest = seeded_manifest(&m);
        seed_record(
            &game_dir,
            &manifest,
            "a.dat",
            VerifiedRow {
                rec: expected,
                subsystem: "chunk:en-us".to_owned(),
            },
        );

        let reuse = reuse_session(&game_dir, &ctx);
        let rec = recorder(&["gone.dat"]);
        note_outcome(
            Some(&rec),
            "gone.dat",
            RecorderOutcome::Repaired,
            Some(dummy_snapshot()),
        );
        let outcome = store(
            &ctx,
            &reuse,
            Some(rec),
            &m,
            &TargetObservations::default(),
            &manifest,
            &game_dir,
        )
        .unwrap()
        .expect("a reused session stores");
        assert_eq!(outcome.state, "reused");

        let db = StateDb::open_existing(&game_dir).unwrap();
        assert_eq!(
            db.snapshot_files().unwrap(),
            vec![(
                "a.dat".to_owned(),
                VerifiedRow {
                    rec: expected,
                    subsystem: "chunk:en-us".to_owned(),
                }
            )],
            "the recorded row is untouched and the vanished rel was never written"
        );
    }

    /// A re-proved row whose gate stat differs from the recorded row is
    /// written with the new stat: the store is an update, and the recorded
    /// row carries the new stat afterwards.
    #[test]
    fn a_reproved_row_with_a_new_stat_is_an_update() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "restat_update");
        let game_dir = scratch.as_ref().to_path_buf();
        let path = write_stamped(&game_dir, "a.dat", b"abcd", 1_700_000_000, 0);
        let recorded = VerifiedRec {
            size: 4,
            mtime_ns: mtime_ns_of(&std::fs::metadata(&path).unwrap()).unwrap(),
        };
        let ctx = ctx_default(game_dir.clone());
        let m = meta(None);
        let manifest = seeded_manifest(&m);
        seed_record(
            &game_dir,
            &manifest,
            "a.dat",
            VerifiedRow {
                rec: recorded,
                subsystem: "chunk:en-us".to_owned(),
            },
        );

        // The file is re-proved after a rewrite the recorded stat predates.
        let rewritten = write_stamped(&game_dir, "a.dat", b"abcd", 1_700_000_100, 0);
        let current = VerifiedRec {
            size: 4,
            mtime_ns: mtime_ns_of(&std::fs::metadata(&rewritten).unwrap()).unwrap(),
        };
        assert_ne!(current, recorded);
        let reuse = reuse_session(&game_dir, &ctx);
        let rec = recorder(&["a.dat"]);
        note_outcome(
            Some(&rec),
            "a.dat",
            RecorderOutcome::Repaired,
            gate_snapshot_at(&rewritten),
        );
        let outcome = store(
            &ctx,
            &reuse,
            Some(rec),
            &m,
            &TargetObservations::default(),
            &manifest,
            &game_dir,
        )
        .unwrap()
        .expect("a reused session stores");
        assert_eq!(outcome.state, "updated");

        let db = StateDb::open_existing(&game_dir).unwrap();
        assert_eq!(
            db.snapshot_files().unwrap(),
            vec![(
                "a.dat".to_owned(),
                VerifiedRow {
                    rec: current,
                    subsystem: "chunk:en-us".to_owned(),
                }
            )]
        );
    }

    /// A re-proved row attributed to a different subsystem than the recorded
    /// row is rewritten under the new provenance: an update, not a reuse.
    #[test]
    fn a_reproved_row_under_a_new_subsystem_is_an_update() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "resubsystem_update");
        let game_dir = scratch.as_ref().to_path_buf();
        let path = write_stamped(&game_dir, "a.dat", b"abcd", 1_700_000_000, 0);
        let recorded = VerifiedRec {
            size: 4,
            mtime_ns: mtime_ns_of(&std::fs::metadata(&path).unwrap()).unwrap(),
        };
        let ctx = ctx_default(game_dir.clone());
        let m = meta(None);
        let base = manifest_observations_of(&m, &[], &TargetObservations::default());
        let manifest = ManifestObservations {
            chunk: vec![
                identity(ManifestFamily::Chunk, "en-us", "d1"),
                identity(ManifestFamily::Chunk, "zh-cn", "d2"),
            ],
            build: base.build,
            ..ManifestObservations::default()
        };
        seed_record(
            &game_dir,
            &manifest,
            "a.dat",
            VerifiedRow {
                rec: recorded,
                subsystem: "chunk:en-us".to_owned(),
            },
        );

        let reuse = reuse_session(&game_dir, &ctx);
        let mut owner_map = HashMap::new();
        owner_map.insert("a.dat".to_owned(), "chunk:zh-cn".to_owned());
        let rec: Recorder = Arc::new(Mutex::new(SessionRecorder::new(owner_map)));
        note_outcome(
            Some(&rec),
            "a.dat",
            RecorderOutcome::Repaired,
            gate_snapshot_at(&path),
        );
        let outcome = store(
            &ctx,
            &reuse,
            Some(rec),
            &m,
            &TargetObservations::default(),
            &manifest,
            &game_dir,
        )
        .unwrap()
        .expect("a reused session stores");
        assert_eq!(outcome.state, "updated");

        let db = StateDb::open_existing(&game_dir).unwrap();
        assert_eq!(
            db.snapshot_files().unwrap(),
            vec![(
                "a.dat".to_owned(),
                VerifiedRow {
                    rec: recorded,
                    subsystem: "chunk:zh-cn".to_owned(),
                }
            )]
        );
    }

    /// A disappeared identity is removed from the `manifests` table in the
    /// same commit that sweeps the rows it proved — and any row whose
    /// subsystem is no longer recorded at all. A row whose subsystem is
    /// still recorded with an unchanged digest survives.
    #[test]
    fn store_removes_a_disappeared_manifest_and_the_rows_it_proved() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "manifest_gone");
        let game_dir = scratch.as_ref().to_path_buf();
        let ctx = ctx_default(game_dir.clone());
        let m = meta(None);
        let fresh = manifest_observations_of(&m, &[], &TargetObservations::default());
        // The one identity this run still records, with its fresh digest.
        let build = fresh.build.clone().unwrap();
        let obsolete = ManifestIdentity {
            family: ManifestFamily::Chunk,
            subsystem: "fr-fr".to_owned(),
            digest: "checksum=1:x".to_owned(),
        };
        let row = |subsystem: &str| VerifiedRow {
            rec: VerifiedRec {
                size: 1,
                mtime_ns: 2,
            },
            subsystem: subsystem.to_owned(),
        };
        {
            let mut db = StateDb::open_create(&game_dir).unwrap();
            let mut w = db.begin_write().unwrap();
            w.put_manifest(&obsolete).unwrap();
            w.put_manifest(&build).unwrap();
            w.put_file("fr.dat", row("chunk:fr-fr")).unwrap();
            w.put_file("orphan.dat", row("chunk:en-us")).unwrap();
            w.put_file("kept.dat", row(&build.key())).unwrap();
            w.commit().unwrap();
        }

        let mut reuse = Session::new(state_path(&game_dir));
        reuse.mode = SessionMode::Reuse {
            files: Vec::new(),
            session_end_ns: 1,
        };
        reuse.fingerprint = Some(fingerprint_of(&ctx));
        let outcome = store(
            &ctx,
            &reuse,
            None,
            &m,
            &TargetObservations::default(),
            &fresh,
            &game_dir,
        )
        .unwrap()
        .expect("a reused session stores");
        assert_eq!(
            outcome.state, "updated",
            "sweeping rows is an update, not a plain reuse"
        );

        let db = StateDb::open_existing(&game_dir).unwrap();
        assert!(
            db.snapshot_manifests()
                .unwrap()
                .iter()
                .all(|id| id.key() != obsolete.key()),
            "the disappeared identity is removed"
        );
        let files = db.snapshot_files().unwrap();
        assert_eq!(
            files,
            vec![("kept.dat".to_owned(), row(&build.key()))],
            "rows for subsystems no longer recorded are swept with the identity; \
             the row proved by the unchanged identity survives"
        );
    }

    /// The store itself drops the rows of a rolled digest in the same
    /// commit that writes the new digest, even when the plan phase queued
    /// no drop for them: the new identity and the removal cannot be split
    /// by a crash, and nothing stale sits beside the new digest afterwards.
    #[test]
    fn store_drops_a_rolled_manifests_rows_beside_its_new_digest() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "manifest_rolled_sweep");
        let game_dir = scratch.as_ref().to_path_buf();
        let ctx = ctx_default(game_dir.clone());
        let m = meta(None);
        let row = |subsystem: &str| VerifiedRow {
            rec: VerifiedRec {
                size: 1,
                mtime_ns: 2,
            },
            subsystem: subsystem.to_owned(),
        };
        {
            let mut db = StateDb::open_create(&game_dir).unwrap();
            let mut w = db.begin_write().unwrap();
            w.put_manifest(&identity(ManifestFamily::Chunk, "en-us", "d1"))
                .unwrap();
            w.put_manifest(&identity(ManifestFamily::Chunk, "zh-cn", "d2"))
                .unwrap();
            w.put_file("en.dat", row("chunk:en-us")).unwrap();
            w.put_file("zh.dat", row("chunk:zh-cn")).unwrap();
            w.commit().unwrap();
        }

        // No drops are queued on the session: the roll is recognised from
        // the record and the fresh observations alone.
        let mut reuse = Session::new(state_path(&game_dir));
        reuse.mode = SessionMode::Reuse {
            files: Vec::new(),
            session_end_ns: 1,
        };
        reuse.fingerprint = Some(fingerprint_of(&ctx));
        let fresh = ManifestObservations {
            chunk: vec![
                identity(ManifestFamily::Chunk, "en-us", "d1-rolled"),
                identity(ManifestFamily::Chunk, "zh-cn", "d2"),
            ],
            ..ManifestObservations::default()
        };
        let outcome = store(
            &ctx,
            &reuse,
            None,
            &m,
            &TargetObservations::default(),
            &fresh,
            &game_dir,
        )
        .unwrap()
        .expect("a reused session stores");
        assert_eq!(outcome.state, "updated");

        let db = StateDb::open_existing(&game_dir).unwrap();
        assert_eq!(
            db.snapshot_files().unwrap(),
            vec![("zh.dat".to_owned(), row("chunk:zh-cn"))],
            "only the unchanged manifest's row survives the roll"
        );
        let mut manifests = db.snapshot_manifests().unwrap();
        manifests.sort_by_key(|id| id.key());
        assert_eq!(
            manifests,
            vec![
                identity(ManifestFamily::Chunk, "en-us", "d1-rolled"),
                identity(ManifestFamily::Chunk, "zh-cn", "d2"),
            ],
            "the new digest is recorded in the same commit as the drop"
        );
    }

    /// A re-proved row is spared by the sweep only because the recorder loop
    /// rewrites it with a fresh stat. If that stat cannot be taken (the
    /// file vanished since its gate), there is no rewrite, and a row whose
    /// proving manifest rolled must not survive beside the new digest.
    #[test]
    fn store_removes_a_rolled_row_it_could_not_restat() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "manifest_rolled_restat");
        let game_dir = scratch.as_ref().to_path_buf();
        let ctx = ctx_default(game_dir.clone());
        let m = meta(None);
        let row = |subsystem: &str| VerifiedRow {
            rec: VerifiedRec {
                size: 1,
                mtime_ns: 2,
            },
            subsystem: subsystem.to_owned(),
        };
        {
            let mut db = StateDb::open_create(&game_dir).unwrap();
            let mut w = db.begin_write().unwrap();
            w.put_manifest(&identity(ManifestFamily::Chunk, "en-us", "d1"))
                .unwrap();
            w.put_manifest(&identity(ManifestFamily::Chunk, "zh-cn", "d2"))
                .unwrap();
            w.put_file("en.dat", row("chunk:en-us")).unwrap();
            w.put_file("zh.dat", row("chunk:zh-cn")).unwrap();
            w.commit().unwrap();
        }

        // Both rows were re-proved this run (with the dummy gate snapshot
        // a recorder-only test can supply), but neither file exists at
        // store time to re-snapshot against: no file is created for
        // either rel.
        let mut owner_map = HashMap::new();
        owner_map.insert("en.dat".to_owned(), "chunk:en-us".to_owned());
        owner_map.insert("zh.dat".to_owned(), "chunk:zh-cn".to_owned());
        let rec: Recorder = Arc::new(Mutex::new(SessionRecorder::new(owner_map)));
        note_outcome(
            Some(&rec),
            "en.dat",
            RecorderOutcome::Repaired,
            Some(dummy_snapshot()),
        );
        note_outcome(
            Some(&rec),
            "zh.dat",
            RecorderOutcome::Repaired,
            Some(dummy_snapshot()),
        );

        let mut reuse = Session::new(state_path(&game_dir));
        reuse.mode = SessionMode::Reuse {
            files: Vec::new(),
            session_end_ns: 1,
        };
        reuse.fingerprint = Some(fingerprint_of(&ctx));
        reuse.manifest_rolled = true;
        let fresh = ManifestObservations {
            chunk: vec![
                identity(ManifestFamily::Chunk, "en-us", "d1-rolled"),
                identity(ManifestFamily::Chunk, "zh-cn", "d2"),
            ],
            ..ManifestObservations::default()
        };
        store(
            &ctx,
            &reuse,
            Some(rec),
            &m,
            &TargetObservations::default(),
            &fresh,
            &game_dir,
        )
        .unwrap()
        .expect("a reused session stores");

        let db = StateDb::open_existing(&game_dir).unwrap();
        assert_eq!(
            db.snapshot_files().unwrap(),
            vec![("zh.dat".to_owned(), row("chunk:zh-cn"))],
            "the rolled row that could not be restated is gone beside the new \
             digest; the unchanged manifest's row is untouched"
        );
        assert!(
            db.snapshot_manifests()
                .unwrap()
                .iter()
                .any(|id| id.digest == "d1-rolled"),
            "the new digest is recorded in the same commit"
        );
    }

    pub(crate) fn identity(
        family: ManifestFamily,
        subsystem: &str,
        digest: &str,
    ) -> ManifestIdentity {
        ManifestIdentity {
            family,
            subsystem: subsystem.to_owned(),
            digest: digest.to_owned(),
        }
    }

    pub(crate) fn verified(rel: &str, subsystem: &str) -> VerifiedFile {
        VerifiedFile {
            rel: rel.to_owned(),
            rec: VerifiedRec {
                size: 1,
                mtime_ns: 2,
            },
            subsystem: subsystem.to_owned(),
        }
    }

    pub(crate) fn reuse_with(files: Vec<VerifiedFile>) -> Session {
        let mut session = Session::new(PathBuf::from("unused-state"));
        session.mode = SessionMode::Reuse {
            files,
            session_end_ns: 3,
        };
        session
    }

    /// A whole-record roll still deletes the database and clears every piece
    /// of reused state, including the partial-roll flag and manifest list.
    #[test]
    fn a_whole_record_roll_still_clears_everything() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "whole_roll");
        let game_dir = scratch.as_ref().to_path_buf();
        let path = state_path(&game_dir);
        std::fs::write(&path, b"fake").unwrap();
        let ctx = ctx_default(game_dir.clone());

        let mut session = Session::new(path.clone());
        session.mode = SessionMode::Reuse {
            files: vec![verified("en.pkg", "chunk:en-us")],
            session_end_ns: 3,
        };
        let fingerprint = fingerprint_of(&ctx);
        session.fingerprint = Some(fingerprint.clone());
        session.target = Some(target_identity_of(
            &ctx,
            &meta(None),
            &TargetObservations::default(),
        ));
        session.manifests = vec![identity(ManifestFamily::Chunk, "en-us", "d1")];
        session.manifest_rolled = true;
        session.dropped_rows.push("old.pkg".into());

        session.note_target_roll();
        assert!(session.rolled);
        assert!(session.manifests.is_empty());
        assert!(!session.manifest_rolled);
        assert!(session.recorded_target().is_none());
        assert!(session.verified().is_empty());
        assert!(!session.should_store());
        assert!(!path.exists(), "the whole record is still deleted");
        assert_eq!(session.fingerprint, Some(fingerprint.clone()));

        assert!(
            store(
                &ctx,
                &session,
                None,
                &meta(None),
                &TargetObservations::default(),
                &ManifestObservations::default(),
                &game_dir,
            )
            .unwrap()
            .is_none(),
            "a discarded session never stores"
        );

        session.fresh_after_roll();
        assert!(session.rolled);
        assert!(!session.manifest_rolled);
        assert!(session.manifests.is_empty());
        assert!(session.dropped_rows.is_empty());
        assert_eq!(session.fingerprint, Some(fingerprint));
    }

    /// The flag alone makes a reused store an update: a manifest identity can
    /// change (a patch or build id) while no verified file row does.
    #[test]
    fn store_reports_updated_when_only_a_manifest_identity_rolled() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "manifest_flag");
        let game_dir = scratch.as_ref().to_path_buf();
        let ctx = ctx_default(game_dir.clone());
        let m = meta(None);
        let obs = TargetObservations::default();
        let manifest = manifest_observations_of(&m, &[], &obs);

        let mut fresh = Session::new(state_path(&game_dir));
        fresh.mode = SessionMode::Fresh;
        fresh.fingerprint = Some(fingerprint_of(&ctx));
        assert_eq!(
            store(&ctx, &fresh, None, &m, &obs, &manifest, &game_dir)
                .unwrap()
                .unwrap()
                .state,
            "written"
        );

        let mut reuse = Session::new(state_path(&game_dir));
        reuse.mode = SessionMode::Reuse {
            files: Vec::new(),
            session_end_ns: 1,
        };
        reuse.fingerprint = Some(fingerprint_of(&ctx));
        assert_eq!(
            store(&ctx, &reuse, None, &m, &obs, &manifest, &game_dir)
                .unwrap()
                .unwrap()
                .state,
            "reused"
        );

        let mut rolled = Session::new(state_path(&game_dir));
        rolled.mode = SessionMode::Reuse {
            files: Vec::new(),
            session_end_ns: 1,
        };
        rolled.fingerprint = Some(fingerprint_of(&ctx));
        rolled.manifest_rolled = true;
        assert_eq!(
            store(&ctx, &rolled, None, &m, &obs, &manifest, &game_dir)
                .unwrap()
                .unwrap()
                .state,
            "updated"
        );
    }

    /// `prepare` loads the recorded manifest identities from the same snapshot
    /// as the verified rows, so the plan phase has something to compare with.
    #[test]
    fn prepare_loads_recorded_manifest_identities() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "prepare_manifests");
        let game_dir = scratch.as_ref().to_path_buf();
        let mut ctx = ctx_default(game_dir.clone());
        ctx.fast_resume = true;
        let fp = fingerprint_of(&ctx);
        let id = identity(ManifestFamily::Chunk, "en-us", "d1");
        {
            let mut db = StateDb::open_create(&game_dir).unwrap();
            let mut w = db.begin_write().unwrap();
            w.put_meta_schema(STATE_VERSION).unwrap();
            w.put_meta_config_revision(CONFIG_REVISION).unwrap();
            w.put_meta_fingerprint(&fp).unwrap();
            w.put_meta_target(&target_identity_of(
                &ctx,
                &meta(None),
                &TargetObservations::default(),
            ))
            .unwrap();
            w.put_meta_session_end_ns(1).unwrap();
            w.put_manifest(&id).unwrap();
            w.commit().unwrap();
        }

        let session = prepare(&ctx).unwrap();
        assert!(matches!(session.mode, SessionMode::Reuse { .. }));
        assert_eq!(session.recorded_manifests(), &[id]);
        assert!(!session.manifest_rolled);
    }

    /// A record whose sidecar another open holds is an environment failure,
    /// not a bad invocation: the same refusal when storing the record is
    /// exit 3, so preparing must agree. The record itself is untouched.
    #[test]
    fn prepare_busy_record_is_a_write_failure_and_keeps_the_record() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "prepare_busy");
        let game_dir = scratch.as_ref().to_path_buf();
        drop(StateDb::open_create(&game_dir).unwrap());
        let held = StateDb::open_create(&game_dir).unwrap();

        let mut ctx = ctx_default(game_dir.clone());
        ctx.fast_resume = true;
        let failure = prepare(&ctx)
            .err()
            .expect("a held record cannot be prepared");
        assert_eq!(failure.exit_code, crate::config::RunExit::Write);
        assert!(
            format!("{failure:#}").contains("cannot use the fast-resume record"),
            "{failure:#}"
        );
        drop(held);
        assert!(state_path(&game_dir).is_file(), "the record is kept");
    }

    /// A sidecar that cannot be opened for I/O reasons (here a directory
    /// stands where the lock file belongs) is likewise a write-class
    /// failure at prepare time, matching the store path.
    #[test]
    fn prepare_record_io_failure_is_a_write_failure_and_keeps_the_record() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "prepare_io");
        let game_dir = scratch.as_ref().to_path_buf();
        drop(StateDb::open_create(&game_dir).unwrap());
        let sidecar = lock_sidecar_path(&state_path(&game_dir));
        std::fs::remove_file(&sidecar).unwrap();
        std::fs::create_dir(&sidecar).unwrap();

        let mut ctx = ctx_default(game_dir.clone());
        ctx.fast_resume = true;
        let failure = prepare(&ctx)
            .err()
            .expect("an unreadable record cannot be prepared");
        assert_eq!(failure.exit_code, crate::config::RunExit::Write);
        assert!(
            format!("{failure:#}").contains("cannot use the fast-resume record"),
            "{failure:#}"
        );
        assert!(state_path(&game_dir).is_file(), "the record is kept");
    }

    /// Under `--resume` an unusable record stays a usage error and is kept:
    /// a corrupt database and an unknown state version are record defects,
    /// not environment failures.
    #[test]
    fn prepare_unusable_record_under_resume_is_a_usage_failure() {
        for (tag, bump_version) in [("corrupt", false), ("version", true)] {
            let scratch = girpr_tempdir::TempDir::new("girpr_session", tag);
            let game_dir = scratch.as_ref().to_path_buf();
            let path = state_path(&game_dir);
            if bump_version {
                let mut db = StateDb::open_create(&game_dir).unwrap();
                let mut w = db.begin_write().unwrap();
                w.put_meta_schema(STATE_VERSION + 1).unwrap();
                w.commit().unwrap();
                drop(db);
            } else {
                std::fs::write(&path, b"not a database").unwrap();
            }

            let mut ctx = ctx_default(game_dir.clone());
            ctx.resume = true;
            let failure = prepare(&ctx)
                .err()
                .expect("an unusable record cannot be prepared");
            assert_eq!(failure.exit_code, crate::config::RunExit::Usage, "{tag}");
            assert!(
                format!("{failure:#}").contains("cannot use the fast-resume record"),
                "{tag}: {failure:#}"
            );
            assert!(path.is_file(), "{tag}: the record is kept");
        }
    }

    /// A wrongly-versioned record under `--fast-resume` is discarded with a
    /// warning and the run starts fresh, exactly as before: the exit-class
    /// split changes classification, not the discard lifecycle.
    #[test]
    fn prepare_wrong_version_under_fast_resume_starts_fresh() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "prepare_version_fresh");
        let game_dir = scratch.as_ref().to_path_buf();
        let path = state_path(&game_dir);
        {
            let mut db = StateDb::open_create(&game_dir).unwrap();
            let mut w = db.begin_write().unwrap();
            w.put_meta_schema(STATE_VERSION + 1).unwrap();
            w.commit().unwrap();
        }

        let mut ctx = ctx_default(game_dir.clone());
        ctx.fast_resume = true;
        let session = prepare(&ctx).expect("a wrongly-versioned record starts fresh");
        assert!(matches!(session.mode, SessionMode::Fresh));
        assert!(!path.exists(), "the incompatible record was discarded");
    }

    /// A whole file that is not a database arrives as corrupt-record I/O at
    /// open. Under `--fast-resume` it takes the warn + discard + fresh path
    /// (the `--resume` usage arm is pinned above); the garbage is gone.
    #[test]
    fn prepare_garbage_record_under_fast_resume_starts_fresh() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "prepare_garbage_fresh");
        let game_dir = scratch.as_ref().to_path_buf();
        let path = state_path(&game_dir);
        std::fs::write(&path, b"not a database").unwrap();

        let mut ctx = ctx_default(game_dir.clone());
        ctx.fast_resume = true;
        let session = prepare(&ctx).expect("a garbage record starts fresh");
        assert!(matches!(session.mode, SessionMode::Fresh));
        assert!(!path.exists(), "the garbage record was discarded");
    }

    /// A discard prepare depends on must actually remove the record: when
    /// it cannot, the run fails in the write class naming the discard
    /// instead of starting fresh over the surviving record.
    #[test]
    fn discard_strict_failure_is_a_write_failure() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "discard_strict");
        let dir_path = scratch.as_ref().join("record.redb");
        std::fs::create_dir(&dir_path).unwrap();
        let session = Session::new(dir_path);
        let failure =
            discard_strict(&session).expect_err("an undeletable record cannot be discarded");
        assert_eq!(failure.exit_code, crate::config::RunExit::Write);
        assert!(
            format!("{failure:#}").contains("cannot discard the fast-resume record"),
            "{failure:#}"
        );
    }

    /// A roll whose discard fails stays discarded and reports that nothing
    /// was discarded, so the caller cannot start a fresh record over the
    /// surviving old one; the run itself still proceeds.
    #[test]
    fn a_roll_whose_discard_fails_stays_discarded() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "roll_undeletable");
        let dir_path = scratch.as_ref().join("record.redb");
        std::fs::create_dir(&dir_path).unwrap();
        let mut session = Session::new(dir_path);
        session.mode = SessionMode::Reuse {
            files: Vec::new(),
            session_end_ns: 1,
        };

        assert!(
            !session.note_target_roll(),
            "an undeletable record was not discarded"
        );
        assert!(matches!(session.mode, SessionMode::Discarded));
        assert!(
            !session.should_store(),
            "a surviving record is never stored over"
        );
        assert!(session.rolled);
    }

    /// A `--check-only --fast-resume` probe writes nothing: preparing
    /// against a record whose sidecar was removed must not recreate it.
    #[test]
    fn prepare_check_only_probe_creates_no_sidecar() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "prepare_check_only");
        let game_dir = scratch.as_ref().to_path_buf();
        let mut ctx = ctx_default(game_dir.clone());
        ctx.fast_resume = true;
        ctx.check_only = true;
        {
            let mut db = StateDb::open_create(&game_dir).unwrap();
            let mut w = db.begin_write().unwrap();
            w.put_meta_schema(STATE_VERSION).unwrap();
            w.put_meta_config_revision(CONFIG_REVISION).unwrap();
            w.put_meta_fingerprint(&fingerprint_of(&ctx)).unwrap();
            w.put_meta_target(&target_identity_of(
                &ctx,
                &meta(None),
                &TargetObservations::default(),
            ))
            .unwrap();
            w.put_meta_session_end_ns(1).unwrap();
            w.commit().unwrap();
        }
        let sidecar = lock_sidecar_path(&state_path(&game_dir));
        std::fs::remove_file(&sidecar).unwrap();

        let session = prepare(&ctx).expect("a check-only probe reads the record");
        assert!(matches!(session.mode, SessionMode::Reuse { .. }));
        assert!(
            !sidecar.exists(),
            "a read-only probe must not create the sidecar"
        );
    }

    /// A fresh store over a record that survived (failed discard, or a
    /// file swapped in between prepare and store) inherits nothing: rows
    /// are cleared even when their subsystem digest is unchanged, and a
    /// recorded patch identity is not carried into the fresh record.
    #[test]
    fn fresh_store_clears_a_surviving_record() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "fresh_clears");
        let game_dir = scratch.as_ref().to_path_buf();
        let ctx = ctx_default(game_dir.clone());
        let chunk = identity(ManifestFamily::Chunk, "en-us", "d1");
        {
            let mut db = StateDb::open_create(&game_dir).unwrap();
            let mut w = db.begin_write().unwrap();
            w.put_manifest(&chunk).unwrap();
            w.put_manifest(&identity(ManifestFamily::Patch, "patch", "p-old"))
                .unwrap();
            w.put_file(
                "stale.dat",
                VerifiedRow {
                    rec: VerifiedRec {
                        size: 1,
                        mtime_ns: 2,
                    },
                    subsystem: "chunk:en-us".into(),
                },
            )
            .unwrap();
            w.commit().unwrap();
        }

        let mut fresh = Session::new(state_path(&game_dir));
        fresh.mode = SessionMode::Fresh;
        fresh.fingerprint = Some(fingerprint_of(&ctx));
        let observations = ManifestObservations {
            chunk: vec![chunk.clone()],
            ..ManifestObservations::default()
        };
        let outcome = store(
            &ctx,
            &fresh,
            None,
            &meta(None),
            &TargetObservations::default(),
            &observations,
            &game_dir,
        )
        .unwrap()
        .expect("a fresh session stores");
        assert_eq!(outcome.state, "written");

        let db = StateDb::open_existing(&game_dir).unwrap();
        assert!(
            db.snapshot_files().unwrap().is_empty(),
            "no row from the surviving record reaches the fresh record"
        );
        assert_eq!(
            db.snapshot_manifests().unwrap(),
            vec![chunk],
            "only the freshly observed identity is recorded"
        );
    }

    /// Bytes that change between a file's gate and the store earn no row:
    /// the store re-snapshots under the lock and refuses a snapshot that
    /// no longer matches the one taken at the gate, instead of recording
    /// whatever stat the file has by then.
    #[test]
    fn store_skips_a_file_changed_since_its_gate() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "store_changed");
        let game_dir = scratch.as_ref().to_path_buf();
        let gated = write_stamped(&game_dir, "a.dat", b"abcd", 1_700_000_000, 0);
        let mut ctx = ctx_default(game_dir.clone());
        ctx.fast_resume = true;
        let m = meta(None);
        let mut session = Session::new(state_path(&game_dir));
        session.mode = SessionMode::Fresh;
        session.fingerprint = Some(fingerprint_of(&ctx));
        let recorder = recorder(&["a.dat"]);
        note_outcome(
            Some(&recorder),
            "a.dat",
            RecorderOutcome::Repaired,
            gate_snapshot_at(&gated),
        );
        // Bytes change after the gate, before store: same size, new mtime.
        write_stamped(&game_dir, "a.dat", b"wxyz", 1_700_000_010, 0);
        let manifest = manifest_observations_of(&m, &[], &TargetObservations::default());
        store(
            &ctx,
            &session,
            Some(recorder),
            &m,
            &TargetObservations::default(),
            &manifest,
            &game_dir,
        )
        .unwrap()
        .expect("stores");
        let db = StateDb::open_existing(&game_dir).unwrap();
        assert!(
            db.snapshot_files().unwrap().is_empty(),
            "bytes changed after the gate must not earn a row"
        );
    }
}
