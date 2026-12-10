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

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::anyhow;
use futures_util::StreamExt;

use girpr_dispatch::{DispatchInfo, ManifestDescriptor, ManifestKind};
use girpr_fast_resume::{
    CONFIG_REVISION, DispatchIdentity, Fingerprint, ManifestFamily, ManifestIdentity, MetaRows,
    STATE_VERSION, StateDb, StateError, TargetIdentity, VerifiedRec, VerifiedRow,
    discard_state_record, lock_sidecar_path, state_path,
};

use crate::config::{RunCtx, RunFailure};
use crate::hyp::{ChunkManifestMeta, PatchBuildIdentity};
use crate::repair::Meta;
use crate::sophon::SophonChunkFile;
use crate::util;

/// The widest filesystem timestamp tick the resume guard accounts for, in
/// nanoseconds. FAT/exFAT record 2 s ticks; HFS+ and some SMB/NFS servers are
/// at 1–2 s. This is the same margin `file::mtime_predates_scan` uses for a
/// plan-scan verdict, expressed in the unit the stored row carries.
const COARSE_MTIME_TICK_NS: i128 = 2_000_000_000;

/// Sentinel for `TargetIdentity::deprecated_list_hash` when the list was not
/// fetched (read-only mode) or the fetch failed.
///
/// This is the one place the sentinel is defined. Only two *different real*
/// hashes count as positive evidence of a roll; the sentinel on either side
/// never does, so a skipped or failed fetch cannot discard a record.
const DEPRECATED_HASH_UNAVAILABLE: &str = "";

/// The best-effort observations collected during the plan-phase network fetch.
///
/// Every field is `None` when that value was not fetched (read-only mode) or
/// the fetch failed. `None` is absence of evidence, never evidence of a roll.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TargetObservations {
    /// SHA-256 of the normalized deprecated-name list, when it was fetched.
    pub deprecated_list_hash: Option<String>,
    /// The `getPatchBuild` identity, when the patch fetch ran and succeeded.
    pub patch_build: Option<PatchBuildIdentity>,
}

/// The per-manifest identities derived from the plan-phase fetches.
///
/// Every identity here is folded from values the caller already fetched: no
/// full API response and no manifest file list is stored. The four families
/// use pinned subsystem keys:
///
/// | key | source |
/// | --- | --- |
/// | `chunk:<matching_field>` | one per selected chunk manifest (`game`, `en-us`, …) |
/// | `persistent:<ManifestKind::as_str()>` | `res`, `data`, `silence_data`, plus `audio` |
/// | `patch:patch` | the `getPatchBuild` identity, folded — **no** verified rows |
/// | `chunk:build` | the latest chunk build id — **no** verified rows |
///
/// The last two are *no-row* identities: a roll in a patch build or a build id
/// must not invalidate a row, it is only recorded so a later run can see the
/// change. `owners` maps each verified rel to the subsystem key that proved it,
/// so `store` can tag a row without a caller having to guess its provenance.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManifestObservations {
    /// One identity per selected chunk manifest, in selection order.
    pub chunk: Vec<ManifestIdentity>,
    /// One identity per dispatcher descriptor, plus `persistent:audio`.
    pub persistent: Vec<ManifestIdentity>,
    /// The no-row patch identity, `None` when the patch fetch was absent.
    pub patch: Option<ManifestIdentity>,
    /// The no-row latest-build identity, `None` when no build id was fetched.
    pub build: Option<ManifestIdentity>,
    /// Verified rel -> subsystem key (the `manifests` table key) that proved it.
    pub owners: HashMap<String, String>,
}

impl ManifestObservations {
    /// Every fresh identity, in a stable order: chunk, persistent, patch, build.
    pub fn all(&self) -> Vec<&ManifestIdentity> {
        let mut out: Vec<&ManifestIdentity> =
            self.chunk.iter().chain(self.persistent.iter()).collect();
        if let Some(patch) = self.patch.as_ref() {
            out.push(patch);
        }
        if let Some(build) = self.build.as_ref() {
            out.push(build);
        }
        out
    }

    /// Add owners for the built persistent plan's assets.
    ///
    /// Called once the persistent plan exists (inside `build_and_assert_plan`),
    /// because its authoritative `rel` values are the ones the executor may
    /// prove. First wins, matching the chunk owner rule: a rel proved by two
    /// sources belongs to the first one in plan order.
    pub fn note_persistent_owners<'a>(
        &mut self,
        assets: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) {
        for (rel, source) in assets {
            let key = ManifestFamily::Persistent.key(source);
            self.owners.entry(rel.to_owned()).or_insert(key);
        }
    }
}

/// Append one labelled value to a manifest digest.
///
/// A decimal length prefix keeps two concatenations distinct even if a value
/// itself contains a separator, and keeps the digest deterministic across runs
/// (the fields are appended in a caller-chosen, pinned order).
fn digest_field(out: &mut String, label: &str, value: &str) {
    if !out.is_empty() {
        out.push(';');
    }
    out.push_str(label);
    out.push('=');
    out.push_str(&value.len().to_string());
    out.push(':');
    out.push_str(value);
}

/// The identity of one selected chunk manifest.
///
/// The manifest's own checksum, id and declared length describe the manifest's
/// bytes. The build id is deliberately *not* here: it has its own no-row
/// `chunk:build` identity, so a build-id-only roll leaves these rows valid.
fn chunk_manifest_digest(meta: &ChunkManifestMeta) -> String {
    let mut out = String::new();
    digest_field(&mut out, "checksum", &meta.manifest.checksum);
    digest_field(&mut out, "id", &meta.manifest.id);
    digest_field(
        &mut out,
        "size",
        &meta.manifest.uncompressed_size.to_string(),
    );
    out
}

/// The identity of one dispatcher-persisted manifest.
///
/// The descriptor's MD5 gate and size come from the dispatcher NDJSON; the
/// revision and hash come from the same response's matching fields. Both are
/// needed: either rolling means this manifest proved different bytes.
fn persistent_manifest_digest(
    descriptor: &ManifestDescriptor,
    revision: u64,
    hash: &str,
) -> String {
    let mut out = String::new();
    digest_field(&mut out, "md5", &descriptor.expected_md5);
    digest_field(&mut out, "size", &descriptor.expected_size.to_string());
    digest_field(&mut out, "rev", &revision.to_string());
    digest_field(&mut out, "hash", hash);
    out
}

/// The identity of the dispatcher's audio manifest, which has no descriptor.
fn audio_manifest_digest(revision: u64, hash: &str) -> String {
    let mut out = String::new();
    digest_field(&mut out, "rev", &revision.to_string());
    digest_field(&mut out, "hash", hash);
    out
}

/// Fold a patch-build identity into a compact, deterministic string.
fn patch_manifest_digest(build: &PatchBuildIdentity) -> String {
    let mut out = String::new();
    digest_field(&mut out, "build_id", &build.build_id);
    digest_field(&mut out, "patch_id", &build.patch_id);
    digest_field(&mut out, "tag", &build.tag);
    out
}

/// Derive every manifest identity and owner from values already in hand.
///
/// `per_manifest` and `select_manifests` are both in selection order, so they
/// are zipped to pair each subsystem with its file list. The `String` in
/// `per_manifest` is the shared chunk URL prefix, **not** a manifest id; the
/// subsystem comes from `matching_field`. No network request is made here and
/// no full API response is retained.
pub fn manifest_observations_of(
    meta: &Meta,
    per_manifest: &[(String, Vec<SophonChunkFile>)],
    observations: &TargetObservations,
) -> ManifestObservations {
    let mut out = ManifestObservations::default();

    let selected = crate::sophon::select_manifests(&meta.latest_build, &meta.audio, &meta.ignore);
    // Both lists come from the same selection rule and are in selection order;
    // a silent truncation here would tag trailing rows with the wrong subsystem.
    let aligned = selected.len() == per_manifest.len();
    if !aligned {
        tracing::warn!(
            selected = selected.len(),
            fetched = per_manifest.len(),
            "chunk manifest identities and fetched lists disagree; skipping chunk owners"
        );
    }
    if aligned {
        for (manifest, (_, files)) in selected.into_iter().zip(per_manifest.iter()) {
            let subsystem = manifest.matching_field.clone();
            out.chunk.push(ManifestIdentity {
                family: ManifestFamily::Chunk,
                subsystem: subsystem.clone(),
                digest: chunk_manifest_digest(manifest),
            });
            let key = ManifestFamily::Chunk.key(&subsystem);
            for file in files {
                // The same skip as `build_plan`: folders and empty names name no
                // file, so they cannot own a verified row.
                if file.is_folder || file.file.is_empty() {
                    continue;
                }
                // The same normalization `build_plan` applies before a rel enters
                // the plan. A rel that cannot be cleaned earns no owner, so the
                // recorder skips it conservatively.
                if let Ok(rel) = util::clean_rel(&file.file) {
                    out.owners.entry(rel).or_insert_with(|| key.clone());
                }
            }
        }
    }

    if let Some(dispatch) = meta.dispatch.as_ref() {
        for descriptor in &dispatch.manifest_digests {
            let (revision, hash) = match descriptor.kind {
                ManifestKind::Res => (dispatch.res_revision, dispatch.res_hash.as_str()),
                ManifestKind::Data => (dispatch.data_revision, dispatch.data_hash.as_str()),
                ManifestKind::Silence => {
                    (dispatch.silence_revision, dispatch.silence_hash.as_str())
                }
            };
            out.persistent.push(ManifestIdentity {
                family: ManifestFamily::Persistent,
                subsystem: descriptor.kind.as_str().to_owned(),
                digest: persistent_manifest_digest(descriptor, revision, hash),
            });
        }
        out.persistent.push(ManifestIdentity {
            family: ManifestFamily::Persistent,
            subsystem: "audio".to_owned(),
            digest: audio_manifest_digest(dispatch.audio_revision, &dispatch.audio_hash),
        });
    }

    if let Some(patch) = observations.patch_build.as_ref() {
        out.patch = Some(ManifestIdentity {
            family: ManifestFamily::Patch,
            subsystem: "patch".to_owned(),
            digest: patch_manifest_digest(patch),
        });
    }
    if !meta.latest_build.build_id.is_empty() {
        let mut digest = String::new();
        digest_field(&mut digest, "build", &meta.latest_build.build_id);
        out.build = Some(ManifestIdentity {
            family: ManifestFamily::Chunk,
            subsystem: "build".to_owned(),
            digest,
        });
    }

    out
}

/// One verified path as loaded from the record's `files` table.
///
/// The stat guard (a later commit) folds these into the plan as skips; until
/// then they are carried unchanged from the one snapshot taken in [`prepare`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedFile {
    pub rel: String,
    pub rec: VerifiedRec,
    /// The subsystem key of the manifest that proved this row, carried from
    /// the record so a later store can preserve provenance for untouched rows.
    pub subsystem: String,
}

/// The outcome of one file's gate, reduced to what the recorder may keep.
///
/// Only `Skipped` and `Repaired` passed a whole-file gate in this session; a
/// dry run wrote nothing, a stop and a failure did not verify anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecorderOutcome {
    Skipped,
    Repaired,
    DryRun,
    Stopped,
    Failed,
}

impl RecorderOutcome {
    fn passed(self) -> bool {
        matches!(self, Self::Skipped | Self::Repaired)
    }
}

/// The recorder handle carried from the plan phase through every file task.
///
/// `None` on an unflagged run: noting an outcome is then a no-op and costs no
/// lock, so an unflagged run behaves exactly as before.
pub(crate) type Recorder = Arc<Mutex<SessionRecorder>>;

/// One gated rel held by the recorder: its provenance subsystem and the
/// stat snapshot taken when its gate passed.
///
/// The snapshot is what [`store`] re-checks before writing the row. Holding
/// only the path would let the store record whatever the file happens to be
/// when the store finally stats it — bytes this run never gated.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RecordedGate {
    subsystem: String,
    snapshot: GateSnapshot,
}

/// Install-relative paths whose whole-file gate passed in this session, paired
/// with the subsystem key of the manifest that proved each one and the stat
/// snapshot taken at the gate.
///
/// A row is a claim of verified bytes, so only [`RecorderOutcome::Skipped`] and
/// [`RecorderOutcome::Repaired`] are accepted, and only with a snapshot: a
/// gate whose file cannot be snapshotted (missing, non-regular, unknown
/// mtime) earns no row. The map dedupes: one rel earns one row no matter how
/// many attempts proved it, and the latest gate's snapshot wins.
///
/// The recorder is built with the plan-phase owners map. A rel that has no
/// owner is **skipped**, never stored with a guessed subsystem: that costs one
/// extra verification next time, which is always safer than attributing a row
/// to the wrong manifest. The call sites pass a rel, an outcome and the
/// snapshot taken just after the gate; provenance is resolved here.
#[derive(Debug, Default)]
pub struct SessionRecorder {
    rels: HashMap<String, RecordedGate>,
    owners: HashMap<String, String>,
}

impl SessionRecorder {
    /// Build a recorder that may only record rels present in `owners`.
    pub fn new(owners: HashMap<String, String>) -> Self {
        Self {
            rels: HashMap::new(),
            owners,
        }
    }

    /// Add `rel` only when its gate passed, the plan proved its owner *and*
    /// the gated file was snapshotted; every other outcome, every unowned
    /// rel and every snapshot-less gate is skipped.
    pub fn note(
        &mut self,
        rel: impl Into<String>,
        outcome: RecorderOutcome,
        snapshot: Option<GateSnapshot>,
    ) {
        if !outcome.passed() {
            return;
        }
        let Some(snapshot) = snapshot else {
            return;
        };
        let rel = rel.into();
        let Some(subsystem) = self.owners.get(&rel).cloned() else {
            return;
        };
        self.rels.insert(
            rel,
            RecordedGate {
                subsystem,
                snapshot,
            },
        );
    }
}

/// Fold one task outcome into the recorder, if this run has one.
pub(crate) fn note_outcome(
    recorder: Option<&Recorder>,
    rel: &str,
    outcome: RecorderOutcome,
    snapshot: Option<GateSnapshot>,
) {
    if let Some(recorder) = recorder {
        // A poisoned lock must not fail a run: a recovered guard only ever
        // holds successful rels.
        let mut guard = recorder.lock().unwrap_or_else(|e| e.into_inner());
        guard.note(rel, outcome, snapshot);
    }
}

/// Snapshot a passed gate and fold its outcome into the recorder.
///
/// The snapshot is taken now, while the file is still the one the gate just
/// proved: the store re-checks this snapshot instead of recording whatever
/// the path holds when it gets there. Only a passed gate earns a snapshot,
/// and an unflagged run (no recorder) pays no stat for this.
pub(crate) fn note_gated_outcome(
    recorder: Option<&Recorder>,
    game_dir: &Path,
    root: Option<&util::PathRoot>,
    rel: &str,
    outcome: RecorderOutcome,
) {
    let snapshot = match outcome {
        RecorderOutcome::Skipped | RecorderOutcome::Repaired if recorder.is_some() => {
            gate_snapshot_for(game_dir, root, rel)
        }
        _ => None,
    };
    note_outcome(recorder, rel, outcome, snapshot);
}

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

/// Modification time as nanoseconds since the epoch, when the metadata
/// carries a usable one.
///
/// `None` means the guard has no stamp to compare: the metadata carries no
/// modification time, the stamp is before the epoch, or it is too large for
/// `i64` nanoseconds. An unknown stamp is never folded to a number a row
/// could be recorded with, so it can neither match nor be stored; the caller
/// treats `None` as "unverified — read the file again". The one exception is
/// the epoch itself, which is a real stamp and folds to `0`; recording and
/// trusting a `0` are refused separately (see [`gate_snapshot_at`] and
/// [`row_survives_stat`]), because a stored `0` cannot be told apart from a
/// stamp an older record could not read.
///
/// `filetime` owns the seconds/nanos split — including the platform-specific
/// Windows epoch — so no calendar or rounding happens here.
pub(crate) fn mtime_ns_of(meta: &std::fs::Metadata) -> Option<i64> {
    let t = meta.modified().ok()?;
    if t < std::time::UNIX_EPOCH {
        return None;
    }
    file_time_ns(filetime::FileTime::from_system_time(t))
}

/// Fold one `FileTime` into the exact nanosecond count the record stores.
/// Kept separate from the filesystem probe so the range rule can be tested
/// with a stamp no filesystem is required to accept. A stamp past `i64::MAX`
/// nanoseconds is `None`, never a clamp: two different far-future stamps
/// must not collapse onto one recorded value they could both match.
fn file_time_ns(ft: filetime::FileTime) -> Option<i64> {
    let total = (ft.unix_seconds() as u128) * 1_000_000_000 + ft.nanoseconds() as u128;
    if total > i64::MAX as u128 {
        return None;
    }
    Some(total as i64)
}

/// Exact-nanosecond end of the session, used as the stored coarse-tick guard.
///
/// `filetime` owns the seconds/nanos split, so there is no rounding to a
/// seconds-only intermediate. `SystemTime::now()` is always post-epoch and
/// inside the `i64` nanosecond range here, so the `None` case is defensive
/// only and falls back to the largest representable end.
fn now_ns() -> i64 {
    file_time_ns(filetime::FileTime::from_system_time(
        std::time::SystemTime::now(),
    ))
    .unwrap_or(i64::MAX)
}

/// Did the recorded mtime predate the end of the recorded session by **more**
/// than one coarse tick?
///
/// The same inference as `file::mtime_predates_scan`, in nanoseconds: a write
/// at or after the session end stamps a time no earlier than that end, so a
/// recorded mtime more than a tick older cannot be the stamp of a rewrite that
/// happened after the verdict was taken. `i128` keeps the subtraction safe at
/// both ends of the `i64` range. Missing or backwards stamps answer `false`,
/// i.e. the row is treated as unverified and the file is read again.
pub(crate) fn mtime_predates_session_end(mtime_ns: i64, session_end_ns: i64) -> bool {
    (session_end_ns as i128) - (mtime_ns as i128) > COARSE_MTIME_TICK_NS
}

/// Does one verified row still describe the file on disk?
///
/// A cheap stat is the whole re-check: existence, a regular file behind the
/// path, exact length, exact nanosecond mtime, and the coarse-tick age rule.
/// The stat follows symlinks, so "regular file" is judged on the file the
/// link names — the same followed file the writer's scan stat judged. No
/// hash is taken just to re-verify a row — that would defeat the feature. A
/// missing file, a failed stat, a non-regular target, a recorded `0`, any
/// difference, an unknown mtime or a too-recent stamp means "unverified";
/// the file goes back into the plan and the row (when writable) is queued
/// for removal.
///
/// A recorded `0` never survives: no snapshot is recorded with one (see
/// [`gate_snapshot_at`]), and a `0` already on disk cannot be told apart
/// from a stamp that was unreadable when it was recorded, so trusting it
/// would let an unknown mtime match a recorded unknown.
pub(crate) fn row_survives_stat(
    rec: &VerifiedRec,
    stat: io::Result<std::fs::Metadata>,
    session_end_ns: i64,
) -> bool {
    let Ok(meta) = stat else {
        return false;
    };
    if !meta.is_file() || rec.mtime_ns == 0 {
        return false;
    }
    if meta.len() != rec.size || mtime_ns_of(&meta) != Some(rec.mtime_ns) {
        return false;
    }
    mtime_predates_session_end(rec.mtime_ns, session_end_ns)
}

/// The stat facts one whole-file gate proved, captured when the gate passed.
///
/// The recorder holds this instead of a bare path, so [`store`] can prove
/// the file it is about to record is still the file that passed: the same
/// size and mtime, and — where the platform reported one at both reads —
/// the same file identity. A replacement file that preserves size and
/// mtime but is a different file fails the identity half; a file rewritten
/// in place between the gate and the store fails the stat half unless it
/// also preserves both, which is the documented residual.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GateSnapshot {
    pub(crate) rec: VerifiedRec,
    identity: Option<girpr_fs_identity::IdentityFacts>,
}

impl GateSnapshot {
    /// Does a later snapshot still describe the gated file?
    ///
    /// The stat half must match exactly. The identity half must match when
    /// both reads reported one; a platform (or a failed hint read) that
    /// reported none on either side waives only that half, never the stat.
    fn matches(&self, current: &Self) -> bool {
        self.rec == current.rec
            && match (self.identity, current.identity) {
                (Some(gated), Some(now)) => gated == now,
                _ => true,
            }
    }
}

/// Snapshot the followed file at `path` for the recorder, when it can be
/// recorded at all: a regular file with a known, nonzero mtime.
///
/// `None` — a missing or unstatable path, a non-regular target, an unknown
/// mtime or the epoch stamp — earns no row: one extra verification next
/// time is always safer than a row a later guard cannot tell from a
/// stamp it never read. The metadata read follows symlinks, like the
/// writer's own stats, and everything but the Windows identity hint comes
/// from that one read; the identity facts (`girpr_fs_identity`) name the
/// followed file itself, so a link retargeted between the gate and the
/// store is a different snapshot even when its target's stat matches.
pub(crate) fn gate_snapshot_at(path: &Path) -> Option<GateSnapshot> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mtime_ns = mtime_ns_of(&meta)?;
    if mtime_ns == 0 {
        return None;
    }
    Some(GateSnapshot {
        rec: VerifiedRec {
            size: meta.len(),
            mtime_ns,
        },
        identity: identity_facts_at(path, &meta),
    })
}

/// The followed file's identity facts for one snapshot read.
///
/// Unix reads them from the metadata already taken. Windows reports a
/// file's identity only through a handle, so the followed path is opened
/// once for the hint; a failed open just waives the hint for that read
/// (the stat half still guards the row). Every other platform reports
/// none, and [`GateSnapshot::matches`] waives the identity half there.
fn identity_facts_at(
    path: &Path,
    meta: &std::fs::Metadata,
) -> Option<girpr_fs_identity::IdentityFacts> {
    #[cfg(unix)]
    {
        let _ = path;
        girpr_fs_identity::facts_of_metadata(meta)
    }
    #[cfg(windows)]
    {
        let _ = meta;
        std::fs::File::open(path)
            .ok()
            .and_then(|file| girpr_fs_identity::facts_of(&file))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, meta);
        None
    }
}

/// Snapshot one install-relative file, resolving it exactly as the stat
/// guard and the writer resolve it.
pub(crate) fn gate_snapshot_for(
    game_dir: &Path,
    root: Option<&util::PathRoot>,
    rel: &str,
) -> Option<GateSnapshot> {
    let joined = util::resolve_rel(game_dir, root, rel);
    joined.ok().and_then(|path| gate_snapshot_at(&path))
}

/// Stat every row of a reused session on the blocking pool, `jobs` wide, and
/// return the rels that still pass the guard.
///
/// Each stat follows symlinks, like the writer's own reuse guard, and uses the
/// plan-phase install root when one was resolved. A row that fails is pushed
/// into [`Session::dropped_rows`] only when `queue_drops` is set: a writable run
/// removes all of them in one later transaction, while `--dry-run`,
/// `--check-only` and `--print-plan` leave the record untouched. The returned
/// set is in no particular order — it is used as a membership filter — but
/// the dropped rels are queued in record order so the store sees a stable list.
pub(crate) async fn stat_validated_rels(
    game_dir: &Path,
    root: Option<&util::PathRoot>,
    session: &mut Session,
    jobs: usize,
    queue_drops: bool,
) -> HashSet<String> {
    let (files, session_end_ns) = match &session.mode {
        SessionMode::Reuse { session_end_ns, .. } => (session.verified().to_vec(), *session_end_ns),
        _ => return HashSet::new(),
    };
    let files = Arc::new(files);
    let root: Option<Arc<util::PathRoot>> = root.cloned().map(Arc::new);
    let task_files = Arc::clone(&files);
    let mut stream = girpr_async_join::join_iter(
        0..files.len(),
        jobs,
        girpr_async_join::Wording::new("fast-resume stat", girpr_async_join::DEFAULT_FALLBACK),
        move |idx| {
            let file = task_files[idx].clone();
            let game_dir = game_dir.to_path_buf();
            let root = root.clone();
            async move {
                // Raw `spawn_blocking`: the guard emits no per-file diagnostics,
                // and a failed task is treated as an unverified row rather than
                // a run failure — safe in either direction.
                let result = tokio::task::spawn_blocking(move || {
                    let joined = util::resolve_rel(&game_dir, root.as_deref(), &file.rel);
                    match joined {
                        Ok(path) => {
                            row_survives_stat(&file.rec, std::fs::metadata(&path), session_end_ns)
                        }
                        Err(_) => false,
                    }
                })
                .await;
                // The guard never fails the run: a lost/panicked task is just
                // one more unverified row. The leaf still wants a `Result`, so
                // hand it an infallible one.
                (
                    idx,
                    Ok::<bool, std::convert::Infallible>(result.unwrap_or(false)),
                )
            }
        },
    );

    let mut survivors = vec![false; files.len()];
    while let Some((idx, outcome)) = stream.next().await {
        survivors[idx] = outcome.unwrap_or(false);
    }
    let mut keep = HashSet::with_capacity(survivors.iter().filter(|&&ok| ok).count());
    for (file, ok) in files.iter().zip(survivors) {
        if ok {
            keep.insert(file.rel.clone());
        } else if queue_drops {
            session.dropped_rows.push(file.rel.clone());
        }
    }
    keep
}

/// Record every output-affecting field of `ctx`, and none of the environmental
/// ones. The shape is destructured on purpose: a mismatch must be able to name
/// the field that differed via [`Fingerprint::differences`].
pub fn fingerprint_of(ctx: &RunCtx) -> Fingerprint {
    let mut audio: Vec<String> = ctx.audio.iter().cloned().collect();
    audio.sort();
    Fingerprint {
        biz: ctx.biz.as_str().to_owned(),
        audio,
        audio_explicit: ctx.audio_explicit,
        include: patterns(ctx.path_scope.written_includes()),
        exclude: patterns(ctx.path_scope.written_excludes()),
        max_files: ctx.limits.files,
        max_delete_bytes: ctx.limits.delete_bytes,
        max_download_bytes: ctx.limits.download_bytes,
        max_write_bytes: ctx.limits.write_bytes,
        max_verified_download_bytes: ctx.limits.verified_download_bytes,
        max_verified_write_bytes: ctx.limits.verified_write_bytes,
        max_ram_bytes: ctx.limits.ram_bytes,
        repair_mode: ctx.repair_mode.as_str().to_owned(),
        repair_mode_explicit: ctx.repair_mode_explicit,
        with_persistent: ctx.with_persistent,
        check_only: ctx.check_only,
        purge_only: ctx.purge_only,
        dry_run: ctx.dry_run,
        print_plan: ctx.print_plan,
        scan: ctx.scan,
        purge_before: ctx.purge_before,
        purge_after: ctx.purge_after,
        fail_fast: ctx.fail_fast,
        plan_out_requested: ctx.plan_out_requested,
        persistent_dispatch_override: ctx.persistent_dispatch_override.is_some(),
    }
}

/// Normalize each written glob the same way `PathScope::new` compiles it.
///
/// The accessors used here return one row per user-supplied pattern, never a
/// joined string, so a glob containing `", "` stays one row on both sides of
/// the `--resume` round-trip. `forward_slash` applies the same `\`-to-`/`
/// normalization the compiler applies, so two spellings of one glob are one
/// fingerprint.
fn patterns(written: Vec<String>) -> Vec<String> {
    written
        .iter()
        .map(|pattern| girpr_fs_names::forward_slash(pattern.as_str(), true))
        .collect()
}

/// The API-derived identity of the target this run is patching toward.
///
/// URLs, channel/server names and the on-disk `config.ini` version are absent
/// on purpose: they route or progress a run but do not describe verified bytes.
/// `biz` comes from the run config, not from `meta.config.game`: that field is
/// optional and may be empty, while the CLI/`--resume` biz always selects the
/// endpoints the metadata was fetched from. The deprecated-list hash comes from
/// the plan-phase observations; a missing one becomes the sentinel and is never
/// positive evidence. The build id, the patch identity and the dispatcher
/// revisions / hashes / manifest digests are per-manifest identities instead —
/// a roll in one of them does not invalidate unrelated verified rows.
pub fn target_identity_of(
    ctx: &RunCtx,
    meta: &Meta,
    observations: &TargetObservations,
) -> TargetIdentity {
    let mut diff_tags = meta.branch.diff_tags.clone();
    diff_tags.sort();
    let mut audio: Vec<String> = meta.audio.iter().cloned().collect();
    audio.sort();
    let mut ignore: Vec<String> = meta.ignore.iter().cloned().collect();
    ignore.sort();
    let mut blacklist: Vec<String> = meta.blacklist.iter().cloned().collect();
    blacklist.sort();

    let deprecated_list_hash = observations
        .deprecated_list_hash
        .clone()
        .unwrap_or_else(|| DEPRECATED_HASH_UNAVAILABLE.to_owned());

    TargetIdentity {
        biz: ctx.biz.as_str().to_owned(),
        branch: meta.branch.branch.clone(),
        package_id: meta.branch.package_id.clone(),
        latest_tag: meta.latest.clone(),
        latest_build_tag: meta.latest_build.tag.clone(),
        diff_tags,
        exe_file_name: meta.config.exe_file_name.clone(),
        default_download_mode: meta.config.default_download_mode.clone(),
        audio_scan_dir: meta.config.audio_pkg_scan_dir.clone(),
        audio_res_dir: meta.config.audio_pkg_res_dir.clone(),
        audio_cache_dir: meta.config.audio_pkg_cache_dir.clone(),
        audio,
        ignore,
        blacklist,
        deprecated_list_hash,
        dispatch: meta.dispatch.as_ref().map(dispatch_identity),
    }
}

/// Compare a fresh identity against the recorded one.
///
/// The leaf's [`TargetIdentity::differences`] compares every field literally,
/// which would report a roll when a best-effort fetch was skipped or failed.
/// Neutralize the one observation-backed field left here — the deprecated-list
/// hash — on *both* sides for that base comparison, then compare it here with
/// positive evidence only: a roll needs a recorded value and a fresh value that
/// are both present and different. The patch identity has moved to the
/// `patch:patch` manifest identity, so a patch roll is detected there instead
/// of here and does not discard unrelated rows. This is the one whole-record
/// identity check, run after the network fetch and before any mutation.
pub fn identity_differences(
    fresh: &TargetIdentity,
    recorded: &TargetIdentity,
) -> Vec<&'static str> {
    let mut base_fresh = fresh.clone();
    let mut base_recorded = recorded.clone();
    for side in [&mut base_fresh, &mut base_recorded] {
        side.deprecated_list_hash = DEPRECATED_HASH_UNAVAILABLE.to_owned();
    }
    let mut out = base_fresh.differences(&base_recorded);

    if present_and_different(&fresh.deprecated_list_hash, &recorded.deprecated_list_hash) {
        out.push("deprecated_list_hash");
    }
    out
}

/// Two real hashes that differ are positive evidence; either sentinel is not.
fn present_and_different(fresh: &str, recorded: &str) -> bool {
    fresh != DEPRECATED_HASH_UNAVAILABLE
        && recorded != DEPRECATED_HASH_UNAVAILABLE
        && fresh != recorded
}

/// Carry the recorded value into the observation this run could not make.
///
/// A skipped or failed deprecated-list fetch is absence of evidence, so
/// writing its sentinel over a recorded real value would destroy the ability
/// to notice a later roll. Every other field is freshly derived from the live
/// APIs. On a fresh run there is no recorded identity, so the sentinel stays
/// exactly as `target_identity_of` produced it. The patch observation is
/// carried forward separately, at the manifest-identity level, in [`store`].
fn carried_identity(
    mut fresh: TargetIdentity,
    recorded: Option<&TargetIdentity>,
) -> TargetIdentity {
    let Some(recorded) = recorded else {
        return fresh;
    };
    if fresh.deprecated_list_hash == DEPRECATED_HASH_UNAVAILABLE
        && recorded.deprecated_list_hash != DEPRECATED_HASH_UNAVAILABLE
    {
        fresh.deprecated_list_hash = recorded.deprecated_list_hash.clone();
    }
    fresh
}

/// Carry the recorded patch identity forward when this run could not observe
/// it. The patch fetch is the one best-effort manifest fetch whose failure is
/// not recorded anywhere else: without this, the next run would have nothing
/// to compare against and a real patch roll would be silently reused. Other
/// manifest families come from required fetches and are *not* merged — an
/// identity that genuinely disappeared must be removable by [`store`].
pub fn carried_manifest_identities(
    fresh: &ManifestObservations,
    recorded: &[ManifestIdentity],
) -> Vec<ManifestIdentity> {
    let mut out: Vec<ManifestIdentity> = fresh.all().into_iter().cloned().collect();
    if fresh.patch.is_none() {
        let key = ManifestFamily::Patch.key("patch");
        if let Some(patch) = recorded.iter().find(|identity| identity.key() == key) {
            out.push(patch.clone());
        }
    }
    out
}

/// The partial-roll decision from comparing fresh manifest identities with the
/// record's. Kept as a plain value so the plan phase can act on it and unit
/// tests can exercise the comparison without a database.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManifestRoll {
    /// Keys whose verified rows are invalidated: a recorded digest changed, or
    /// a required-family key disappeared. A brand-new key never appears here.
    pub changed: Vec<String>,
    /// Whether the `manifests` table will differ after the store. Also true for
    /// a brand-new key, which adds an identity row but drops no rows.
    pub identities_changed: bool,
}

/// Compare fresh manifest identities with the recorded ones by table key.
///
/// A recorded key whose digest changed, or that vanished from a required
/// family, rolls only that manifest's rows. A brand-new key merely adds an
/// identity row. The best-effort `patch:patch` identity is carried forward by
/// [`store`] when its fetch failed, so its absence here is absence of evidence:
/// it is neither a disappearance nor an identity-row change.
pub fn manifest_roll_of(
    fresh: &ManifestObservations,
    recorded: &[ManifestIdentity],
) -> ManifestRoll {
    let fresh_by_key: HashMap<String, String> = fresh
        .all()
        .into_iter()
        .map(|identity| (identity.key(), identity.digest.clone()))
        .collect();
    let recorded_keys: HashSet<String> = recorded.iter().map(|identity| identity.key()).collect();
    let patch_key = ManifestFamily::Patch.key("patch");

    let mut changed = Vec::new();
    for identity in recorded {
        let key = identity.key();
        match fresh_by_key.get(&key) {
            // Same key, same digest: this manifest proved the same bytes.
            Some(digest) if *digest == identity.digest => {}
            // Same key, different digest: this manifest rolled.
            Some(_) => changed.push(key),
            // The patch fetch is best-effort. Its failure is absence of
            // evidence, and `store` carries the recorded digest forward.
            None if key == patch_key => {}
            // A required-family key genuinely disappeared: its rows are stale.
            None => changed.push(key),
        }
    }

    let identities_changed =
        !changed.is_empty() || fresh_by_key.keys().any(|key| !recorded_keys.contains(key));

    ManifestRoll {
        changed,
        identities_changed,
    }
}

fn dispatch_identity(dispatch: &DispatchInfo) -> DispatchIdentity {
    DispatchIdentity {
        game_version: dispatch.game_version.clone(),
        codename: dispatch.codename.clone(),
    }
}

/// Classify a failure to open or read the fast-resume record.
///
/// An I/O failure (permission, a vanished or unreadable file, a full disk)
/// and a busy sidecar are environment failures: the caller did nothing
/// wrong, and the same failure while storing the record is already the
/// write class, so reading it must agree. A record that is present but
/// unusable — corrupt bytes, an unknown state version or config revision —
/// stays a usage error: under `--resume` that is the documented class for
/// a missing/corrupt/incompatible record, and the record is kept either
/// way. Callers intercept the no-record case (a not-found at open) before
/// this classification; it is never routed here.
///
/// Two I/O kinds are corrupt-record evidence, not disk failures: the
/// database layer reports a file that is not a database (a bad header, an
/// empty or truncated file) as `InvalidData`/`UnexpectedEof` I/O errors.
/// Genuine operating-system failures carry their own kinds (permission,
/// storage full, read-only file system, …), so the kind is what separates
/// "the bytes cannot be trusted" from "the disk cannot be reached".
pub(crate) fn record_failure(message: String, error: &StateError) -> RunFailure {
    match error {
        StateError::Io(e)
            if matches!(
                e.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
            ) =>
        {
            RunFailure::usage(anyhow::Error::msg(message))
        }
        StateError::Io(_) | StateError::Busy => RunFailure::write(anyhow::Error::msg(message)),
        StateError::Corrupt(_)
        | StateError::VersionMismatch { .. }
        | StateError::ConfigRevisionMismatch { .. } => {
            RunFailure::usage(anyhow::Error::msg(message))
        }
    }
}

/// Is this failure evidence that the stored bytes themselves are unusable —
/// the failure class `--fast-resume` answers with warn + discard + fresh,
/// while `--resume` keeps its usage error?
///
/// That is every unusable-record variant, plus the two I/O kinds the
/// database layer uses for a file that is not a database (see
/// [`record_failure`]). A genuine I/O failure (permission, disk, …) and a
/// busy sidecar are *not* evidence about the recorded verdicts: they reach
/// [`record_failure`] as the write class and the record is kept.
pub(crate) fn is_unusable_record(error: &StateError) -> bool {
    match error {
        StateError::Corrupt(_)
        | StateError::VersionMismatch { .. }
        | StateError::ConfigRevisionMismatch { .. } => true,
        StateError::Io(e) => matches!(
            e.kind(),
            io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
        ),
        StateError::Busy => false,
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
    use crate::repair::persistent::DispatchOverride;
    use crate::repair::scope::Limits;
    use crate::retry::BackoffPolicy;
    use crate::test_support::ctx_default;
    use girpr_dispatch::{DispatchInfo, ManifestDescriptor, ManifestKind};
    use girpr_fetch::hyp::{
        ChunkBuild, ChunkManifestMeta, GameBranchPackage, GameConfig, GameIdRef, HypClient,
        ManifestFile,
    };
    use girpr_repair_policy::RepairMode;
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};

    /// Write a file with an exact mtime, so a recorded row can be compared to
    /// a known nanosecond stamp instead of whatever the host happens to give.
    fn write_stamped(dir: &Path, rel: &str, bytes: &[u8], secs: i64, nanos: u32) -> PathBuf {
        let path = dir.join(rel);
        std::fs::write(&path, bytes).unwrap();
        let stamp = filetime::FileTime::from_unix_time(secs, nanos);
        #[allow(deprecated)] // filetime 0.2.30 defers these setters to std
        filetime::set_file_mtime(&path, stamp).unwrap();
        path
    }

    fn meta(dispatch: Option<DispatchInfo>) -> Meta {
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

    fn dispatch(version: &str) -> DispatchInfo {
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
    fn owners(rels: &[&str]) -> HashMap<String, String> {
        rels.iter()
            .map(|rel| ((*rel).to_owned(), "chunk:en-us".to_owned()))
            .collect()
    }

    /// A recorder that will accept exactly `rels`.
    fn recorder(rels: &[&str]) -> Recorder {
        Arc::new(Mutex::new(SessionRecorder::new(owners(rels))))
    }

    /// A snapshot under no filesystem identity — the recorder-only tests
    /// never reach a store that would compare it. Store tests take a real
    /// [`gate_snapshot_at`] so their files match at the re-snapshot.
    fn dummy_snapshot() -> GateSnapshot {
        GateSnapshot {
            rec: VerifiedRec {
                size: 1,
                mtime_ns: 2,
            },
            identity: None,
        }
    }

    /// The recorder row one owned gate with [`dummy_snapshot`] earns.
    fn dummy_gate() -> RecordedGate {
        RecordedGate {
            subsystem: "chunk:en-us".to_owned(),
            snapshot: dummy_snapshot(),
        }
    }

    fn chunk_meta(field: &str, checksum: &str, id: &str, size: i64) -> ChunkManifestMeta {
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

    fn chunk_file(rel: &str) -> SophonChunkFile {
        SophonChunkFile {
            file: rel.to_owned(),
            chunks: Vec::new(),
            is_folder: false,
            size: 1,
            md5: "m".into(),
        }
    }

    #[test]
    fn fingerprint_records_every_output_field_and_the_test_seam() {
        let mut ctx = ctx_default(PathBuf::from("game"));
        let plain = fingerprint_of(&ctx);
        assert_eq!(plain.biz, "hk4e_global");
        assert_eq!(plain.repair_mode, "auto");
        assert!(!plain.persistent_dispatch_override);
        assert!(!plain.plan_out_requested);

        ctx.biz = Biz::Hk4eCn;
        ctx.audio = HashSet::from(["ja-jp".into(), "en-us".into()]);
        ctx.audio_explicit = true;
        ctx.path_scope =
            girpr_repair_plan::PathScope::new(&["game\\*.blk".into()], &["**/tmp/**".into()])
                .unwrap();
        ctx.limits = Limits {
            files: Some(1),
            delete_bytes: Some(2),
            download_bytes: Some(3),
            write_bytes: Some(4),
            verified_download_bytes: Some(5),
            verified_write_bytes: Some(6),
            ram_bytes: Some(7),
        };
        ctx.repair_mode = RepairMode::Temp;
        ctx.repair_mode_explicit = true;
        ctx.with_persistent = true;
        ctx.check_only = true;
        ctx.purge_only = true;
        ctx.dry_run = true;
        ctx.print_plan = true;
        ctx.scan = true;
        ctx.purge_before = true;
        ctx.purge_after = true;
        ctx.fail_fast = true;
        ctx.plan_out = Some(PathBuf::from("plan.json"));
        ctx.plan_out_requested = true;
        ctx.persistent_dispatch_override = Some(DispatchOverride::new(|_, _| Err("seam".into())));

        let fp = fingerprint_of(&ctx);
        assert_eq!(fp.biz, "hk4e_cn");
        assert_eq!(fp.audio, vec!["en-us", "ja-jp"]);
        assert_eq!(fp.include, vec!["game/*.blk"]);
        assert_eq!(fp.exclude, vec!["**/tmp/**"]);
        assert_eq!(fp.max_files, Some(1));
        assert_eq!(fp.max_delete_bytes, Some(2));
        assert_eq!(fp.max_download_bytes, Some(3));
        assert_eq!(fp.max_write_bytes, Some(4));
        assert_eq!(fp.max_verified_download_bytes, Some(5));
        assert_eq!(fp.max_verified_write_bytes, Some(6));
        assert_eq!(fp.max_ram_bytes, Some(7));
        assert_eq!(fp.repair_mode, "temp");
        assert!(fp.repair_mode_explicit);
        assert!(fp.with_persistent && fp.check_only && fp.purge_only && fp.dry_run);
        assert!(fp.print_plan && fp.scan && fp.purge_before && fp.purge_after && fp.fail_fast);
        assert!(fp.plan_out_requested);
        assert!(fp.persistent_dispatch_override);
    }

    #[test]
    fn fingerprint_ignores_environmental_fields() {
        let mut ctx = ctx_default(PathBuf::from("game"));
        let before = fingerprint_of(&ctx);
        ctx.game_dir = PathBuf::from("elsewhere");
        ctx.jobs = 16;
        ctx.chunk_window = 9;
        ctx.hyp_base_override = Some("http://elsewhere".into());
        ctx.sophon_base_override = Some("http://elsewhere".into());
        ctx.hyp_base_env_override = Some("http://elsewhere".into());
        ctx.sophon_base_env_override = Some("http://elsewhere".into());
        ctx.output = crate::report::OutputFormat::Json;
        ctx.backoff = BackoffPolicy::real();
        assert_eq!(fingerprint_of(&ctx), before);
    }

    #[test]
    fn fingerprint_round_trips_a_glob_containing_comma_space() {
        let mut ctx = ctx_default(PathBuf::from("game"));
        // A glob with a literal ", " used to be split by the describe/split
        // path into two bogus rows. The exact rows must survive the round-trip
        // `--resume` performs when it rebuilds `PathScope` from the record.
        ctx.path_scope =
            girpr_repair_plan::PathScope::new(&["a, b/*.dat".into()], &["skip, me/*.dat".into()])
                .unwrap();
        let fp = fingerprint_of(&ctx);
        assert_eq!(fp.include, vec!["a, b/*.dat"]);
        assert_eq!(fp.exclude, vec!["skip, me/*.dat"]);

        let mut restored = ctx_default(PathBuf::from("game"));
        restored.resume = true;
        restored.path_scope = girpr_repair_plan::PathScope::new(&fp.include, &fp.exclude).unwrap();
        assert_eq!(fingerprint_of(&restored), fp);
    }

    /// Observations with the given deprecated hash and patch tag. `None`
    /// simulates a skipped or failed fetch.
    fn observations(hash: Option<&str>, patch_tag: Option<&str>) -> TargetObservations {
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

    #[test]
    fn target_identity_uses_api_values_and_compares_versions_exactly() {
        let ctx = ctx_default(PathBuf::from("game"));
        let none = TargetObservations::default();
        let base = meta(None);
        let identity = target_identity_of(&ctx, &base, &none);
        assert_eq!(identity.biz, "hk4e_global");
        assert_eq!(identity.branch, "main");
        assert_eq!(identity.package_id, "pkg");
        assert_eq!(identity.latest_tag, "7.2.0");
        assert_eq!(identity.latest_build_tag, "7.2.0");
        assert_eq!(identity.diff_tags, vec!["7.0.0", "7.1.0"]);
        assert_eq!(identity.exe_file_name, "game.exe");
        assert_eq!(identity.audio, vec!["en-us", "zh-cn"]);
        assert_eq!(identity.ignore, vec!["x"]);
        assert_eq!(identity.blacklist, vec!["y"]);
        assert!(identity.dispatch.is_none());
        assert_eq!(identity.deprecated_list_hash, DEPRECATED_HASH_UNAVAILABLE);
        assert!(
            identity_differences(&identity, &target_identity_of(&ctx, &base, &none)).is_empty()
        );

        let with_dispatch = meta(Some(dispatch("7.2.0")));
        let recorded = target_identity_of(&ctx, &with_dispatch, &none);
        let mut respelled = meta(Some(dispatch("7.2_live")));
        respelled.latest = "7.2.1".into(); // latest_tag is a roll on its own, too
        let respelled = target_identity_of(&ctx, &respelled, &none);
        assert_eq!(
            identity_differences(&respelled, &recorded),
            vec!["latest_tag", "dispatch.game_version"]
        );

        let mut rolled = meta(Some(dispatch("7.3.0")));
        rolled.config.exe_file_name = "other.exe".into();
        let rolled = target_identity_of(&ctx, &rolled, &none);
        assert_eq!(
            identity_differences(&rolled, &recorded),
            vec!["exe_file_name", "dispatch.game_version"]
        );
    }

    #[test]
    fn target_biz_comes_from_ctx_not_the_optional_game_config() {
        let mut m = meta(None);
        m.config.game.as_mut().unwrap().biz = "a_different_biz".into();
        let mut ctx = ctx_default(PathBuf::from("game"));
        ctx.biz = Biz::Hk4eCn;
        let identity = target_identity_of(&ctx, &m, &TargetObservations::default());
        assert_eq!(identity.biz, "hk4e_cn");
    }

    #[test]
    fn a_changed_deprecated_hash_rolls_the_target() {
        let ctx = ctx_default(PathBuf::from("game"));
        let base = meta(None);
        let recorded =
            target_identity_of(&ctx, &base, &observations(Some("hash-a"), Some("7.2.0")));
        let fresh = target_identity_of(&ctx, &base, &observations(Some("hash-b"), Some("7.2.0")));
        assert_eq!(
            identity_differences(&fresh, &recorded),
            vec!["deprecated_list_hash"]
        );
    }

    #[test]
    fn a_changed_patch_build_rolls_only_the_patch_manifest_identity() {
        let ctx = ctx_default(PathBuf::from("game"));
        let base = meta(None);
        let recorded =
            target_identity_of(&ctx, &base, &observations(Some("hash-a"), Some("7.2.0")));
        let fresh = target_identity_of(&ctx, &base, &observations(Some("hash-a"), Some("7.3.0")));
        // A patch change no longer rolls the whole record: it is a per-manifest
        // identity, so unrelated verified rows survive it.
        assert!(identity_differences(&fresh, &recorded).is_empty());

        let recorded_patch =
            manifest_observations_of(&base, &[], &observations(Some("hash-a"), Some("7.2.0")))
                .patch
                .expect("a patch observation yields a manifest identity");
        let fresh_patch =
            manifest_observations_of(&base, &[], &observations(Some("hash-a"), Some("7.3.0")))
                .patch
                .expect("a patch observation yields a manifest identity");
        assert_eq!(recorded_patch.key(), "patch:patch");
        assert_ne!(recorded_patch.digest, fresh_patch.digest);
    }

    #[test]
    fn missing_or_failed_observations_are_not_positive_evidence() {
        let ctx = ctx_default(PathBuf::from("game"));
        let base = meta(None);
        let recorded =
            target_identity_of(&ctx, &base, &observations(Some("hash-a"), Some("7.2.0")));

        // The deprecated-list fetch failed this time: its sentinel is not a
        // roll, in this direction or the reverse one.
        let skipped = target_identity_of(&ctx, &base, &TargetObservations::default());
        assert!(identity_differences(&skipped, &recorded).is_empty());
        assert!(identity_differences(&recorded, &skipped).is_empty());

        // A missing deprecated hash must not hide a real roll of it.
        let partial = target_identity_of(&ctx, &base, &observations(None, Some("7.3.0")));
        assert!(identity_differences(&partial, &recorded).is_empty());
        let partial = target_identity_of(&ctx, &base, &observations(Some("hash-b"), None));
        assert_eq!(
            identity_differences(&partial, &recorded),
            vec!["deprecated_list_hash"]
        );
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
    fn recorder_keeps_only_owned_gates_that_passed() {
        let mut rec = SessionRecorder::new(owners(&["skipped.dat", "repaired.dat"]));
        rec.note(
            "skipped.dat",
            RecorderOutcome::Skipped,
            Some(dummy_snapshot()),
        );
        rec.note(
            "repaired.dat",
            RecorderOutcome::Repaired,
            Some(dummy_snapshot()),
        );
        rec.note("dry.dat", RecorderOutcome::DryRun, Some(dummy_snapshot()));
        rec.note(
            "stopped.dat",
            RecorderOutcome::Stopped,
            Some(dummy_snapshot()),
        );
        rec.note(
            "failed.dat",
            RecorderOutcome::Failed,
            Some(dummy_snapshot()),
        );
        // One rel earns one row even when proved twice.
        rec.note(
            "repaired.dat",
            RecorderOutcome::Repaired,
            Some(dummy_snapshot()),
        );
        // A gate whose file could not be snapshotted earns no row either.
        rec.note("skipped.dat", RecorderOutcome::Skipped, None);
        assert_eq!(
            rec.rels,
            HashMap::from([
                ("skipped.dat".to_owned(), dummy_gate()),
                ("repaired.dat".to_owned(), dummy_gate()),
            ])
        );
    }

    /// An unowned rel is skipped, never stored with a guessed subsystem: one
    /// extra verification next time is safer than a misattributed row.
    #[test]
    fn recorder_skips_unowned_rels() {
        let mut rec = SessionRecorder::new(owners(&["owned.dat"]));
        rec.note(
            "unowned.dat",
            RecorderOutcome::Repaired,
            Some(dummy_snapshot()),
        );
        rec.note(
            "owned.dat",
            RecorderOutcome::Repaired,
            Some(dummy_snapshot()),
        );
        assert_eq!(
            rec.rels,
            HashMap::from([("owned.dat".to_owned(), dummy_gate())])
        );
    }

    #[test]
    fn note_outcome_without_a_recorder_is_a_noop() {
        let none: Option<Recorder> = None;
        note_outcome(
            none.as_ref(),
            "a.dat",
            RecorderOutcome::Repaired,
            Some(dummy_snapshot()),
        );
        assert!(none.is_none());

        let recorder = recorder(&["b.dat"]);
        let some = Some(Arc::clone(&recorder));
        note_outcome(
            some.as_ref(),
            "b.dat",
            RecorderOutcome::Skipped,
            Some(dummy_snapshot()),
        );
        note_outcome(
            some.as_ref(),
            "unowned.dat",
            RecorderOutcome::DryRun,
            Some(dummy_snapshot()),
        );
        assert_eq!(
            recorder.lock().unwrap().rels,
            HashMap::from([("b.dat".to_owned(), dummy_gate())])
        );
    }

    #[test]
    fn note_gated_outcome_snapshots_a_passed_gate_for_the_recorder() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "gated_outcome");
        let game_dir = scratch.as_ref().to_path_buf();
        let path = write_stamped(&game_dir, "a.dat", b"abcd", 1_700_000_000, 0);
        write_stamped(&game_dir, "b.dat", b"wxyz", 1_700_000_000, 0);
        let recorder = recorder(&["a.dat", "b.dat"]);

        note_gated_outcome(
            Some(&recorder),
            &game_dir,
            None,
            "a.dat",
            RecorderOutcome::Repaired,
        );
        // A gate that did not pass verifies nothing: no row, even though the
        // file on disk could be snapshotted.
        note_gated_outcome(
            Some(&recorder),
            &game_dir,
            None,
            "b.dat",
            RecorderOutcome::DryRun,
        );
        // No recorder: no stat is owed and nothing is recorded, not even for
        // a rel with no file behind it.
        note_gated_outcome(
            None,
            &game_dir,
            None,
            "missing.dat",
            RecorderOutcome::Skipped,
        );

        let guard = recorder.lock().unwrap();
        assert_eq!(guard.rels.len(), 1, "only the passed gate earns a row");
        let gate = &guard.rels["a.dat"];
        assert_eq!(gate.subsystem, "chunk:en-us");
        assert_eq!(
            gate.snapshot,
            gate_snapshot_at(&path).expect("the gated file snapshots cleanly")
        );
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

    #[test]
    fn mtime_ns_of_keeps_exact_nanoseconds() {
        let dir = girpr_tempdir::TempDir::new("girpr_session", "mtime_exact");
        let path = write_stamped(&dir, "exact.bin", b"x", 1_700_000_000, 123_456_700);
        assert_eq!(
            mtime_ns_of(&std::fs::metadata(&path).unwrap()),
            Some(1_700_000_000_123_456_700),
            "no seconds-only intermediate rounds the stamp away"
        );
    }

    #[test]
    fn mtime_ns_of_maps_pre_epoch_to_none() {
        let dir = girpr_tempdir::TempDir::new("girpr_session", "mtime_past");
        let path = write_stamped(&dir, "past.bin", b"x", -10, 0);
        assert_eq!(
            mtime_ns_of(&std::fs::metadata(&path).unwrap()),
            None,
            "a pre-epoch stamp is unknown to the guard, not the number 0"
        );
    }

    #[test]
    fn mtime_ns_of_rejects_a_stamp_past_i64_max() {
        // A stamp past i64::MAX nanoseconds (year 2262) is server/OS data.
        // It has no representable value: refusing it keeps two different
        // far-future stamps from collapsing onto one recorded number.
        let huge = filetime::FileTime::from_unix_time(10_000_000_000, 999_999_999);
        assert_eq!(file_time_ns(huge), None);
        assert_eq!(
            file_time_ns(filetime::FileTime::from_unix_time(1, 500)),
            Some(1_000_000_500)
        );
    }

    /// One row survives only when the file still exists, has the recorded
    /// length and the recorded exact mtime, and that mtime is old enough.
    #[test]
    fn stat_guard_survives_only_an_unchanged_row() {
        let dir = girpr_tempdir::TempDir::new("girpr_session", "stat_guard");
        let mtime_ns = 1_700_000_000_123_456_700;
        let path = write_stamped(&dir, "a.dat", b"abcd", 1_700_000_000, 123_456_700);
        let rec = VerifiedRec { size: 4, mtime_ns };
        let session_end_ns = mtime_ns + 3_000_000_000;
        assert!(row_survives_stat(
            &rec,
            std::fs::metadata(&path),
            session_end_ns
        ));

        let changed_size = VerifiedRec { size: 5, ..rec };
        assert!(!row_survives_stat(
            &changed_size,
            std::fs::metadata(&path),
            session_end_ns
        ));
        let changed_mtime = VerifiedRec {
            mtime_ns: mtime_ns + 1,
            ..rec
        };
        assert!(!row_survives_stat(
            &changed_mtime,
            std::fs::metadata(&path),
            session_end_ns
        ));
        assert!(!row_survives_stat(
            &rec,
            std::fs::metadata(dir.join("missing.dat")),
            session_end_ns
        ));
    }

    /// The documented residual, pinned without a link fixture: the
    /// cross-session guard is the stat alone, so different bytes at the
    /// same size presenting the recorded stamp still survive it. A future
    /// hardening that detects this must update this test and the residual
    /// wording together.
    #[test]
    fn stat_guard_residual_same_size_and_stamp_replacement_survives() {
        let dir = girpr_tempdir::TempDir::new("girpr_session", "stat_residual");
        let mtime_ns = 1_700_000_000_123_456_700;
        let path = write_stamped(&dir, "a.dat", b"abcd", 1_700_000_000, 123_456_700);
        let rec = VerifiedRec { size: 4, mtime_ns };
        let session_end_ns = mtime_ns + 3_000_000_000;
        assert!(row_survives_stat(
            &rec,
            std::fs::metadata(&path),
            session_end_ns
        ));
        write_stamped(&dir, "a.dat", b"wxyz", 1_700_000_000, 123_456_700);
        assert!(
            row_survives_stat(&rec, std::fs::metadata(&path), session_end_ns),
            "documented residual: a same-size replacement presenting the \
             recorded stamp is not detected by the stat guard"
        );
    }

    #[test]
    fn stat_guard_drops_a_row_within_one_coarse_tick_of_session_end() {
        let mtime_ns = 1_700_000_000_000_000_000i64;
        // Strictly more than the tick: exactly 2 s is not enough.
        assert!(!mtime_predates_session_end(
            mtime_ns,
            mtime_ns + 2_000_000_000
        ));
        assert!(!mtime_predates_session_end(mtime_ns, mtime_ns + 1));
        assert!(mtime_predates_session_end(
            mtime_ns,
            mtime_ns + 2_000_000_001
        ));
        assert!(mtime_predates_session_end(i64::MIN, i64::MAX));

        let dir = girpr_tempdir::TempDir::new("girpr_session", "stat_tick");
        let path = write_stamped(&dir, "near.dat", b"x", 1_700_000_000, 0);
        let rec = VerifiedRec { size: 1, mtime_ns };
        assert!(!row_survives_stat(
            &rec,
            std::fs::metadata(&path),
            mtime_ns + 2_000_000_000
        ));
        assert!(row_survives_stat(
            &rec,
            std::fs::metadata(&path),
            mtime_ns + 2_000_000_001
        ));
    }

    /// The keep set is a stat result; the drop queue is a write-side decision.
    /// A read-only run still stats and filters, but never queues a row it will
    /// not remove in a store transaction.
    #[tokio::test(flavor = "current_thread")]
    async fn stat_guard_queues_dropped_rows_only_in_writable_modes() {
        let dir = girpr_tempdir::TempDir::new("girpr_session", "stat_drops");
        let mtime_ns = 1_700_000_000_000_000_000i64;
        let session_end_ns = mtime_ns + 3_000_000_000;
        write_stamped(&dir, "keep.dat", b"abcd", 1_700_000_000, 0);
        write_stamped(&dir, "changed.dat", b"abcd", 1_700_000_000, 0);
        let files = vec![
            VerifiedFile {
                rel: "keep.dat".into(),
                rec: VerifiedRec { size: 4, mtime_ns },
                subsystem: "chunk:en-us".into(),
            },
            VerifiedFile {
                rel: "changed.dat".into(),
                rec: VerifiedRec { size: 5, mtime_ns },
                subsystem: "chunk:en-us".into(),
            },
        ];

        let mut writable = Session::new(state_path(&dir));
        writable.mode = SessionMode::Reuse {
            files,
            session_end_ns,
        };
        let keep = stat_validated_rels(&dir, None, &mut writable, 2, true).await;
        assert_eq!(keep, HashSet::from(["keep.dat".to_string()]));
        assert_eq!(writable.dropped_rows, vec!["changed.dat"]);

        let mut readonly = Session::new(state_path(&dir));
        readonly.mode = SessionMode::Reuse {
            files: writable.verified().to_vec(),
            session_end_ns,
        };
        let keep = stat_validated_rels(&dir, None, &mut readonly, 2, false).await;
        assert_eq!(keep, HashSet::from(["keep.dat".to_string()]));
        assert!(readonly.dropped_rows.is_empty());
    }

    /// The subsystem keys are pinned spellings; the chunk URL prefix in
    /// `per_manifest` is never mistaken for a subsystem or manifest id.
    #[test]
    fn manifest_observations_use_the_pinned_subsystem_keys() {
        let mut m = meta(None);
        m.dispatch = Some(dispatch("7.2.0"));
        m.latest_build.manifests = vec![
            chunk_meta("game", "c0", "m0", 10),
            chunk_meta("en-us", "c1", "m1", 20),
        ];
        let per = vec![
            (
                "http://prefix/game".to_owned(),
                vec![chunk_file("game.pkg")],
            ),
            ("http://prefix/en".to_owned(), vec![chunk_file("vo.pkg")]),
        ];
        let obs = manifest_observations_of(&m, &per, &observations(Some("h"), Some("7.2.0")));

        let keys: Vec<String> = obs.all().iter().map(|identity| identity.key()).collect();
        assert_eq!(
            keys,
            vec![
                "chunk:game",
                "chunk:en-us",
                "persistent:res",
                "persistent:data",
                "persistent:silence_data",
                "persistent:audio",
                "patch:patch",
                "chunk:build",
            ]
        );
        assert_eq!(obs.owners["game.pkg"], "chunk:game");
        assert_eq!(obs.owners["vo.pkg"], "chunk:en-us");
    }

    /// Each file is cleaned exactly as `build_plan` cleans it, and the first
    /// manifest in selection order wins a duplicated rel.
    #[test]
    fn chunk_owners_clean_rels_and_keep_the_first_manifest() {
        let mut m = meta(None);
        m.latest_build.manifests = vec![
            chunk_meta("game", "c0", "m0", 10),
            chunk_meta("en-us", "c1", "m1", 20),
        ];
        let per = vec![
            (
                "p0".to_owned(),
                vec![chunk_file("a\\b\\shared.pkg"), chunk_file("only.pkg")],
            ),
            ("p1".to_owned(), vec![chunk_file("a/b/shared.pkg")]),
        ];
        let obs = manifest_observations_of(&m, &per, &TargetObservations::default());
        assert_eq!(obs.owners["a/b/shared.pkg"], "chunk:game");
        assert_eq!(obs.owners["only.pkg"], "chunk:game");

        let mut folder = chunk_file("folder/");
        folder.is_folder = true;
        let per = vec![("p0".to_owned(), vec![folder, chunk_file("")])];
        let obs = manifest_observations_of(&m, &per, &TargetObservations::default());
        assert!(
            obs.owners.is_empty(),
            "folders and empty names own no verified row"
        );
    }

    #[test]
    fn persistent_owners_use_the_built_plan_asset_source() {
        let mut obs = ManifestObservations::default();
        obs.note_persistent_owners([
            ("StreamingAssets/a.pkg", "res"),
            ("StreamingAssets/b.pkg", "data"),
        ]);
        assert_eq!(obs.owners["StreamingAssets/a.pkg"], "persistent:res");
        assert_eq!(obs.owners["StreamingAssets/b.pkg"], "persistent:data");
        // First wins, as with chunk owners.
        obs.note_persistent_owners([("StreamingAssets/a.pkg", "silence_data")]);
        assert_eq!(obs.owners["StreamingAssets/a.pkg"], "persistent:res");
    }

    /// Each digest folds only the fields that describe that manifest's bytes.
    #[test]
    fn manifest_digests_derive_from_the_expected_fields() {
        let d = dispatch("7.2.0");
        let base = persistent_manifest_digest(&d.manifest_digests[0], d.res_revision, &d.res_hash);
        assert!(base.contains("md5=2:m1"), "{base}");
        assert!(base.contains("size=1:1"), "{base}");
        assert!(base.contains("rev=1:1"), "{base}");
        assert!(base.contains("hash=1:r"), "{base}");

        let changed_md5 = ManifestDescriptor {
            expected_md5: "other".into(),
            ..d.manifest_digests[0].clone()
        };
        assert_ne!(
            base,
            persistent_manifest_digest(&changed_md5, d.res_revision, &d.res_hash)
        );
        assert_ne!(
            base,
            persistent_manifest_digest(&d.manifest_digests[0], 9, &d.res_hash)
        );
        assert_ne!(
            base,
            persistent_manifest_digest(&d.manifest_digests[0], d.res_revision, "other")
        );

        let chunk = chunk_meta("game", "c1", "m1", 10);
        let digest = chunk_manifest_digest(&chunk);
        assert!(digest.contains("checksum=2:c1"), "{digest}");
        assert!(digest.contains("id=2:m1"), "{digest}");
        assert!(digest.contains("size=2:10"), "{digest}");
        let mut changed_checksum = chunk.clone();
        changed_checksum.manifest.checksum = "c2".into();
        assert_ne!(digest, chunk_manifest_digest(&changed_checksum));

        // The build id is a separate no-row identity: a build-only roll moves
        // `chunk:build` while leaving the chunk manifest digest untouched.
        let per = vec![("p".to_owned(), vec![chunk_file("only.pkg")])];
        let mut build_only = meta(None);
        build_only.latest_build.manifests = vec![chunk.clone()];
        let mut rolled = meta(None);
        rolled.latest_build.build_id = "b2".into();
        rolled.latest_build.manifests = vec![chunk.clone()];
        let a = manifest_observations_of(&build_only, &per, &TargetObservations::default());
        let b = manifest_observations_of(&rolled, &per, &TargetObservations::default());
        assert_eq!(a.chunk[0].digest, b.chunk[0].digest);
        assert_ne!(a.build.unwrap().digest, b.build.unwrap().digest);

        let audio = audio_manifest_digest(d.audio_revision, &d.audio_hash);
        assert!(audio.contains("rev=1:4"), "{audio}");
        assert!(audio.contains("hash=1:a"), "{audio}");
    }

    fn identity(family: ManifestFamily, subsystem: &str, digest: &str) -> ManifestIdentity {
        ManifestIdentity {
            family,
            subsystem: subsystem.to_owned(),
            digest: digest.to_owned(),
        }
    }

    fn verified(rel: &str, subsystem: &str) -> VerifiedFile {
        VerifiedFile {
            rel: rel.to_owned(),
            rec: VerifiedRec {
                size: 1,
                mtime_ns: 2,
            },
            subsystem: subsystem.to_owned(),
        }
    }

    fn reuse_with(files: Vec<VerifiedFile>) -> Session {
        let mut session = Session::new(PathBuf::from("unused-state"));
        session.mode = SessionMode::Reuse {
            files,
            session_end_ns: 3,
        };
        session
    }

    /// A changed chunk digest drops only that subsystem's rows: the other
    /// chunk's rows survive, and the record itself is untouched.
    #[test]
    fn a_changed_chunk_digest_drops_only_that_subsystems_rows() {
        let recorded = vec![
            identity(ManifestFamily::Chunk, "en-us", "d1"),
            identity(ManifestFamily::Chunk, "zh-cn", "d2"),
        ];
        let fresh = ManifestObservations {
            chunk: vec![
                identity(ManifestFamily::Chunk, "en-us", "d1-rolled"),
                identity(ManifestFamily::Chunk, "zh-cn", "d2"),
            ],
            ..ManifestObservations::default()
        };
        let roll = manifest_roll_of(&fresh, &recorded);
        assert_eq!(roll.changed, vec!["chunk:en-us"]);
        assert!(roll.identities_changed);

        let mut session = reuse_with(vec![
            verified("en.pkg", "chunk:en-us"),
            verified("zh.pkg", "chunk:zh-cn"),
        ]);
        assert_eq!(session.note_manifest_roll(&roll.changed), vec!["en.pkg"]);
        assert_eq!(session.verified().len(), 1);
        assert_eq!(session.verified()[0].rel, "zh.pkg");
        assert!(
            session.manifest_rolled,
            "a partial roll is reported as updated"
        );
        assert!(!session.rolled, "a partial roll is not a whole-record roll");
        assert!(session.should_store(), "the record is kept, not discarded");
    }

    /// A persistent-family change is just as selective as a chunk change.
    #[test]
    fn a_persistent_digest_change_drops_only_persistent_rows() {
        let recorded = vec![
            identity(ManifestFamily::Persistent, "res", "r1"),
            identity(ManifestFamily::Chunk, "en-us", "c1"),
        ];
        let fresh = ManifestObservations {
            chunk: vec![identity(ManifestFamily::Chunk, "en-us", "c1")],
            persistent: vec![identity(ManifestFamily::Persistent, "res", "r2")],
            ..ManifestObservations::default()
        };
        let roll = manifest_roll_of(&fresh, &recorded);
        assert_eq!(roll.changed, vec!["persistent:res"]);

        let mut session = reuse_with(vec![
            verified("res.pkg", "persistent:res"),
            verified("en.pkg", "chunk:en-us"),
        ]);
        assert_eq!(session.note_manifest_roll(&roll.changed), vec!["res.pkg"]);
        assert_eq!(session.verified().len(), 1);
        assert_eq!(session.verified()[0].rel, "en.pkg");
    }

    /// A new subsystem is an added identity row, not a roll: nothing is
    /// invalidated even though the `manifests` table will change.
    #[test]
    fn a_new_manifest_adds_no_drops() {
        let recorded = vec![identity(ManifestFamily::Chunk, "en-us", "d1")];
        let fresh = ManifestObservations {
            chunk: vec![
                identity(ManifestFamily::Chunk, "en-us", "d1"),
                identity(ManifestFamily::Chunk, "game", "new"),
            ],
            ..ManifestObservations::default()
        };
        let roll = manifest_roll_of(&fresh, &recorded);
        assert!(
            roll.changed.is_empty(),
            "a brand-new key never invalidates rows"
        );
        assert!(
            roll.identities_changed,
            "the new identity row still makes the store an update"
        );

        let mut session = reuse_with(vec![verified("en.pkg", "chunk:en-us")]);
        assert!(session.note_manifest_roll(&roll.changed).is_empty());
        assert_eq!(session.verified().len(), 1);
    }

    /// A required-family key that vanished from the fresh observations rolls
    /// only the rows that key proved.
    #[test]
    fn a_disappeared_required_manifest_drops_its_rows() {
        let recorded = vec![
            identity(ManifestFamily::Chunk, "en-us", "d1"),
            identity(ManifestFamily::Chunk, "fr-fr", "d3"),
        ];
        let fresh = ManifestObservations {
            chunk: vec![identity(ManifestFamily::Chunk, "en-us", "d1")],
            ..ManifestObservations::default()
        };
        let roll = manifest_roll_of(&fresh, &recorded);
        assert_eq!(roll.changed, vec!["chunk:fr-fr"]);
        assert!(roll.identities_changed);

        let mut session = reuse_with(vec![
            verified("en.pkg", "chunk:en-us"),
            verified("fr.pkg", "chunk:fr-fr"),
        ]);
        assert_eq!(session.note_manifest_roll(&roll.changed), vec!["fr.pkg"]);
        assert_eq!(session.verified().len(), 1);
        assert_eq!(session.verified()[0].rel, "en.pkg");
    }

    /// The patch fetch is best-effort: its absence is absence of evidence, so
    /// the recorded digest is carried forward and no row is dropped. A real
    /// patch digest change, by contrast, is a roll (of an identity with no
    /// verified rows).
    #[test]
    fn a_failed_patch_observation_is_not_a_roll() {
        let recorded = vec![
            identity(ManifestFamily::Patch, "patch", "p1"),
            identity(ManifestFamily::Chunk, "en-us", "c1"),
        ];
        let chunk = vec![identity(ManifestFamily::Chunk, "en-us", "c1")];

        let absent = manifest_roll_of(
            &ManifestObservations {
                chunk: chunk.clone(),
                ..ManifestObservations::default()
            },
            &recorded,
        );
        assert_eq!(
            absent,
            ManifestRoll {
                changed: Vec::new(),
                identities_changed: false,
            },
            "a failed patch fetch is not positive evidence of a roll"
        );

        let rolled = manifest_roll_of(
            &ManifestObservations {
                chunk,
                patch: Some(identity(ManifestFamily::Patch, "patch", "p2")),
                ..ManifestObservations::default()
            },
            &recorded,
        );
        assert_eq!(rolled.changed, vec!["patch:patch"]);
        assert!(rolled.identities_changed);
        let mut session = reuse_with(vec![verified("en.pkg", "chunk:en-us")]);
        assert!(
            session.note_manifest_roll(&rolled.changed).is_empty(),
            "the patch identity owns no verified rows"
        );
        assert_eq!(session.verified().len(), 1);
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

    /// Every record-error arm keeps its class: I/O and busy are the write
    /// class (the store path's class for the same failures), a corrupt or
    /// wrongly-versioned record is usage, and the caller's message naming
    /// the path and operation survives either way.
    #[test]
    fn record_failures_split_io_and_busy_from_unusable_records() {
        let cases = [
            (
                StateError::Io(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "the record cannot be opened",
                )),
                crate::config::RunExit::Write,
            ),
            (StateError::Busy, crate::config::RunExit::Write),
            // A file that is not a database (bad header, empty, truncated)
            // arrives dressed as I/O of these kinds; it is corrupt-record
            // evidence, so it keeps the usage class.
            (
                StateError::Io(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Not a redb database: magic number mismatch",
                )),
                crate::config::RunExit::Usage,
            ),
            (
                StateError::Io(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "failed to fill whole buffer",
                )),
                crate::config::RunExit::Usage,
            ),
            (
                StateError::Corrupt("bad row".into()),
                crate::config::RunExit::Usage,
            ),
            (
                StateError::VersionMismatch {
                    found: 99,
                    expected: STATE_VERSION,
                },
                crate::config::RunExit::Usage,
            ),
            (
                StateError::ConfigRevisionMismatch {
                    found: 99,
                    expected: CONFIG_REVISION,
                },
                crate::config::RunExit::Usage,
            ),
        ];
        for (error, expected) in cases {
            let failure = record_failure("cannot read the record at X".into(), &error);
            assert_eq!(failure.exit_code, expected, "{error}");
            assert_eq!(
                format!("{failure:#}"),
                "cannot read the record at X",
                "{error}"
            );
        }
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

    /// A recorded `0` never survives: it cannot be told apart from a stamp
    /// that was unreadable when the row was written, so an unknown
    /// (pre-epoch) mtime — and even a genuine epoch stamp — must not match
    /// it. A stat that fails at all is likewise unverified.
    #[test]
    fn stat_guard_never_trusts_a_recorded_zero() {
        let dir = girpr_tempdir::TempDir::new("girpr_session", "stat_zero");
        let rec = VerifiedRec {
            size: 1,
            mtime_ns: 0,
        };
        let past = write_stamped(&dir, "past.bin", b"x", -10, 0);
        assert!(!row_survives_stat(
            &rec,
            std::fs::metadata(&past),
            3_000_000_000
        ));
        let epoch = write_stamped(&dir, "epoch.bin", b"x", 0, 0);
        assert!(!row_survives_stat(
            &rec,
            std::fs::metadata(&epoch),
            3_000_000_000
        ));
        assert!(!row_survives_stat(
            &rec,
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "denied")),
            3_000_000_000
        ));
        // And no snapshot is ever taken for such a file to record.
        assert!(gate_snapshot_at(&past).is_none());
        assert!(gate_snapshot_at(&epoch).is_none());
    }

    /// A directory (or any non-regular target) at a recorded path never
    /// survives, even when a row was written from that target's own stat.
    #[test]
    fn stat_guard_rejects_a_non_regular_at_the_recorded_path() {
        let dir = girpr_tempdir::TempDir::new("girpr_session", "stat_dir");
        let sub = dir.as_ref().join("sub.dat");
        std::fs::create_dir(&sub).unwrap();
        let meta = std::fs::metadata(&sub).unwrap();
        let mtime_ns = mtime_ns_of(&meta).expect("a directory stamp is known");
        let rec = VerifiedRec {
            size: meta.len(),
            mtime_ns,
        };
        assert!(!row_survives_stat(
            &rec,
            std::fs::metadata(&sub),
            mtime_ns + 3_000_000_000
        ));
        assert!(gate_snapshot_at(&sub).is_none());
    }

    /// Create a file symlink, using the shared host-refusal decision when
    /// the host will not permit one.
    fn symlink_file(target: &Path, link: &Path) {
        let created = {
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(target, link)
            }
            #[cfg(windows)]
            {
                std::os::windows::fs::symlink_file(target, link)
            }
            #[cfg(not(any(unix, windows)))]
            {
                let _ = (target, link);
                Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "file symlinks are not supported on this platform",
                ))
            }
        };
        if let Err(e) = created {
            use crate::test_support::FixtureRefusal;
            use crate::util::symlink_support::{require_symlink, symlink_fixture_decision};
            symlink_fixture_decision(e, require_symlink(), FixtureRefusal::Host);
        }
    }

    /// The guard follows a symlink to the regular file it names: that
    /// target's stat is what is trusted. Retargeting the link at a file
    /// with a different stamp fails; retargeting it at a different file
    /// with the *same* size and stamp still passes — that is the
    /// documented residual (a same-size, same-mtime replacement), pinned
    /// here so a future hardening notices it. Within one run, the gate
    /// snapshot's file identity does tell the two targets apart.
    #[test]
    fn stat_guard_follows_a_link_to_its_regular_target() {
        let dir = girpr_tempdir::TempDir::new("girpr_session", "stat_link");
        let base = dir.as_ref();
        let target = write_stamped(base, "target.dat", b"abcd", 1_700_000_000, 0);
        let preserved = write_stamped(base, "preserved.dat", b"wxyz", 1_700_000_000, 0);
        let restamped = write_stamped(base, "restamped.dat", b"wxyz", 1_700_000_010, 0);
        let link = base.join("a.dat");
        symlink_file(&target, &link);
        if !link.exists() {
            return; // the host refused the fixture and the decision skipped us
        }
        let meta = std::fs::metadata(&link).unwrap();
        let rec = VerifiedRec {
            size: meta.len(),
            mtime_ns: mtime_ns_of(&meta).expect("the target stamp is known"),
        };
        let session_end_ns = rec.mtime_ns + 3_000_000_000;
        assert!(row_survives_stat(
            &rec,
            std::fs::metadata(&link),
            session_end_ns
        ));

        // A different target file, same size and same stamp: the residual.
        std::fs::remove_file(&link).unwrap();
        symlink_file(&preserved, &link);
        if !link.exists() {
            return;
        }
        assert!(
            row_survives_stat(&rec, std::fs::metadata(&link), session_end_ns),
            "documented residual: a same-size, same-mtime replacement is not \
             detected by the stat guard"
        );
        let preserved_snapshot = gate_snapshot_at(&link).expect("link target snapshots");

        // A different stamp fails outright, and the snapshot identity (on
        // platforms that report one) separates the two same-stat targets.
        std::fs::remove_file(&link).unwrap();
        symlink_file(&target, &link);
        if !link.exists() {
            return;
        }
        let target_snapshot = gate_snapshot_at(&link).expect("link target snapshots");
        assert_eq!(preserved_snapshot.rec, target_snapshot.rec);
        if preserved_snapshot.identity.is_some() && target_snapshot.identity.is_some() {
            assert!(
                !preserved_snapshot.matches(&target_snapshot),
                "gate snapshots of two different files must not match, \
                 even at the same size and stamp"
            );
        }
        std::fs::remove_file(&link).unwrap();
        symlink_file(&restamped, &link);
        if !link.exists() {
            return;
        }
        assert!(!row_survives_stat(
            &rec,
            std::fs::metadata(&link),
            session_end_ns
        ));
    }

    /// Two different files at the same size and stamp have equal recorded
    /// stats but are not the same gated file: where the platform reports
    /// a file identity, gate snapshots of them must not match — identity
    /// is the within-run half of the guard the stat alone cannot give.
    #[test]
    fn gate_snapshot_identity_separates_files_at_the_same_stat() {
        let dir = girpr_tempdir::TempDir::new("girpr_session", "stat_identity");
        let a = write_stamped(&dir, "a.dat", b"abcd", 1_700_000_000, 0);
        let b = write_stamped(&dir, "b.dat", b"wxyz", 1_700_000_000, 0);
        let snap_a = gate_snapshot_at(&a).expect("a snapshot");
        let snap_b = gate_snapshot_at(&b).expect("b snapshot");
        assert_eq!(snap_a.rec, snap_b.rec);
        assert!(snap_a.matches(&gate_snapshot_at(&a).expect("a snapshot")));
        if snap_a.identity.is_some() && snap_b.identity.is_some() {
            assert!(!snap_a.matches(&snap_b));
        }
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
