//! `--check-only` verification leaves: verify planned files and report damage,
//! write nothing (docs/girpr/repair-chunk-spec.md step 6.5). The production entry is the unit executor
//! in [`super::super::jobs`], which drives `check_one`, `record_check`,
//! `report_check_failure` and the per-item persistent leaves in plan order.
//!
//! This path answers "is my install intact?" without touching it: no
//! `config.ini` bump, no purge, no `*_tmp` sweep, no audio scan write.
//!
//! **With `--scan`, a scan verdict is reused only while a fresh stat proves
//! it still describes the file.** The plan-phase scan already read every file
//! once, so reusing its digest is what makes `--check-only --scan` a single
//! read of the install — but only for a file the stat cannot tell apart from
//! the scanned one: the scan's length, its exact modification time, and a
//! recorded mtime more than one coarse tick older than the scan start (the
//! same guard the repair writers apply).
//! Any other shape — a changed length or mtime, a missing scan time or
//! recorded mtime, a file modified too close to the scan — falls back to
//! hashing the current bytes, counted as check work. A same-length change
//! after the scan and a file fixed after a damaged scan verdict are therefore
//! both answered from the bytes now on disk. The residual is the writers'
//! own: a store that does not advance the mtime, a tick coarser than the
//! guard accounts for, a writer that backdates the mtime, or a backwards
//! clock jump can still hide a same-length change from the stat. An operator
//! who needs an answer with none of that residual must run `--check-only`
//! without `--scan`.
//!
//! The exit status is [`RunExit::Success`](crate::RunExit::Success) when clean
//! and [`RunExit::CheckFailed`](crate::RunExit::CheckFailed) when any file
//! fails size, MD5, or is unreadable. A check task that panics is a run failure
//! ([`RunExit::Write`](crate::RunExit::Write)), not a damage verdict: the file
//! was not shown to be bad, the verifier itself broke.
//!
//! `files_skipped` counts verified-clean files and `files_failed` counts damaged
//! ones, so the `SUMMARY`/`PROGRESS` counters read the same as a repair run.

use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::Ordering;
use std::time::SystemTime;

use crate::report::{Outcome, Summary};
use crate::util;

use crate::repair::persistent::{self, PersistentState};
use girpr_chunk_cost::nonneg;
use girpr_chunk_verify::{Verdict, WholeFileVerdict, verify_whole_file};
use girpr_fetch::persistent::{MAX_MANIFEST_BYTES, hotfix_is_intact, verify_manifest_bytes};
use girpr_persistent_plan::{MarkerSet, PersistentAsset, PersistentRow};
use girpr_repair_plan::PlannedFile;

// The whole-plan verifier below is now exercised only by this module's tests:
// production check-only runs through the shared unit executor in `jobs.rs`,
// which calls `check_one` and the warning fold helpers directly. Keeping the
// phase's own timer and ticker test-only is what guarantees the executor owns
// the one ticker a check run has.
use crate::config::RunFailure;
#[cfg(test)]
use crate::repair::scan::ScanReport;
#[cfg(test)]
use crate::report;
#[cfg(test)]
use futures_util::StreamExt;
#[cfg(test)]
use girpr_repair_plan::{FileId, RepairPlan};
#[cfg(test)]
use std::sync::Arc;

/// Verify the whole plan; returns the number of damaged files.
///
/// Test-only now: production check-only drives `check_one` through the unit
/// executor in `super::super::jobs`, which calls the same leaf and the same
/// warning/counter helpers below. This adapter stays for the phase's tests.
///
/// When the run carried a `--scan`, a scan verdict is passed to the check
/// leaf as its digest source, and the leaf reuses it only while the file's
/// fresh stat proves it unchanged since the scan — the length and exact
/// mtime the scan recorded, with the mtime predating the scan start by more
/// than one coarse tick. Anything else is hashed fresh, so the answer is
/// about the bytes now on disk, not only about the bytes the scan saw. That
/// guard is what keeps `--check-only --scan` a single read for the files the
/// scan can still vouch for.
///
/// The checks are blocking filesystem reads, so each file is checked on the
/// blocking pool and `jobs` bounds how many run at once. The results are folded
/// in plan order even when the tasks finish out of order, so the failure log
/// and the counters stay deterministic.
#[cfg(test)]
pub async fn verify_plan(
    game_dir: &Path,
    root: Option<&util::PathRoot>,
    plan: Arc<RepairPlan>,
    summary: Arc<Summary>,
    output: report::OutputFormat,
    scan: Option<Arc<ScanReport>>,
    jobs: usize,
) -> Result<u64, RunFailure> {
    verify_plan_with(
        game_dir, root, plan, summary, output, scan, jobs, None, check_one,
    )
    .await
}

/// The body of [`verify_plan`], with the per-file check injectable for tests.
///
/// `folded` receives the number of outcomes folded so far, once per completion.
/// Most tests pass `None`; the live-progress test uses it to wait for a specific
/// fold instead of polling the counters.
#[cfg(test)]
#[allow(clippy::too_many_arguments)] // the phase's inputs are one run's shared context
async fn verify_plan_with<F>(
    game_dir: &Path,
    root: Option<&util::PathRoot>,
    plan: Arc<RepairPlan>,
    summary: Arc<Summary>,
    output: report::OutputFormat,
    scan: Option<Arc<ScanReport>>,
    jobs: usize,
    folded: Option<std::sync::mpsc::Sender<usize>>,
    check: F,
) -> Result<u64, RunFailure>
where
    F: for<'a> Fn(&PlannedFile, &anyhow::Result<PathBuf>, DigestSource<'a>) -> CheckOutcome
        + Send
        + Sync
        + 'static,
{
    let timer = crate::phase::PhaseTimer::start("check");
    // One progress owner for the phase: the ticker reads the counters below as
    // they are folded. Dropping the guard on return stops it, so the check-only
    // path never leaves a ticker behind.
    let _progress = report::ProgressGuard::start(Arc::clone(&summary), output);
    // The install root is resolved once here, not once per file, and shared by
    // the blocking tasks. `None` keeps the per-file `contained_join` fallback.
    let root: Option<Arc<util::PathRoot>> = root.cloned().map(Arc::new);
    let game_dir = game_dir.to_path_buf();
    let check = Arc::new(check);
    let mut outcomes: Vec<(usize, CheckOutcome)> = Vec::with_capacity(plan.len());
    // The window comes from the shared leaf; this phase keeps its own failure
    // policy: a broken verifier is a fatal run failure, never a damage verdict.
    let wording = girpr_async_join::Wording::new("check", girpr_async_join::DEFAULT_FALLBACK);
    let mut checks = girpr_async_join::join_iter(0..plan.len(), jobs, wording.clone(), |idx| {
        let plan = Arc::clone(&plan);
        let game_dir = game_dir.clone();
        let root = root.clone();
        let scan = scan.clone();
        let check = Arc::clone(&check);
        async move {
            // Raw `spawn_blocking` is enough here: the closure only reads
            // and returns a `CheckOutcome`, and every `CHECK fail` line is
            // emitted by the ordered fold below, on the caller's thread. A
            // closure that logged per file would need
            // `spawn_blocking_traced` to carry a scoped dispatcher.
            let result = tokio::task::spawn_blocking(move || {
                let f = &plan.files()[idx];
                // Resolve once. A containment failure is a *diagnostic*:
                // `build_plan` already refused an escaping rel, so this is
                // defence in depth, and it must not be mislabelled as a
                // size mismatch (which is what `.ok()` did here). The run's
                // cached root saves the per-file base resolution when it has
                // one; `None` keeps the old `contained_join` fallback.
                let path = util::resolve_rel(&game_dir, root.as_deref(), &f.rel);
                let scanned_at = scan.as_deref().and_then(|s| s.scanned_at);
                match scan.as_deref().and_then(|s| s.get(&plan, FileId::new(idx))) {
                    Some(v) => check(
                        f,
                        &path,
                        DigestSource::Scanned {
                            verdict: v,
                            scanned_at,
                        },
                    ),
                    None => check(f, &path, DigestSource::Read),
                }
            })
            .await;
            (idx, result)
        }
    });
    // Fold each finished task into the live counters immediately. The ordered
    // pass below still owns the failure log, so its order stays deterministic.
    while let Some((idx, result)) = checks.next().await {
        match result {
            Ok(outcome) => {
                record_check(&summary, &outcome);
                outcomes.push((idx, outcome));
                if let Some(tx) = &folded {
                    // The count, not a bare ping: a waiter can tell which
                    // completion it observed.
                    let _ = tx.send(outcomes.len());
                }
            }
            Err(girpr_async_join::JoinOutcome::Failed(e)) => {
                // A panicked or cancelled task is a bug, not a damage verdict:
                // the file was never shown to be bad. Report the same run
                // failure class the purge tasks use instead of folding it into
                // `RunExit::CheckFailed`.
                //
                // Returning drops the stream, so no further file starts. A
                // check already running on the blocking pool cannot be
                // cancelled: it finishes its read before releasing the thread.
                // That tail is bounded by `jobs` reads, and it affects only
                // teardown — the output and exit class above are already
                // decided. Cutting it short would need a cancellation check
                // threaded through the read itself, which is a wider change
                // than this failure path justifies. The payload is recovered
                // through the leaf, so the reason the verifier wrote reaches
                // the fatal error instead of a generic task label.
                return Err(RunFailure::write(anyhow::anyhow!(
                    "check task failed: {}",
                    girpr_async_join::join_failure(e, &wording)
                )));
            }
            Err(girpr_async_join::JoinOutcome::Lost { why }) => {
                // The leaf recovered the payload; the same fatal class applies
                // when a future never reported at all.
                let why = why.unwrap_or_else(|| "the check task did not report".to_string());
                return Err(RunFailure::write(anyhow::anyhow!(
                    "check task failed: {why}"
                )));
            }
        }
    }
    outcomes.sort_by_key(|(idx, _)| *idx);

    let mut bad = 0u64;
    let mut damaged_chunks = 0u64;
    for (idx, outcome) in outcomes {
        let f = &plan.files()[idx];
        if !outcome.ok {
            bad += 1;
            damaged_chunks += outcome.damaged_chunks.unwrap_or(0);
            report_check_failure(f, &outcome);
        }
    }
    // Keep the check's own damaged-chunk tally on the summary for callers that
    // need it, but leave the emitted `damaged_chunks` key alone: that key is
    // the plan-phase scan's figure and its presence is part of the output
    // contract. Publishing after the tally is what tells a clean check
    // (measured, zero) apart from a check that never ran.
    summary.publish_check_damaged_chunks(damaged_chunks);
    tracing::info!(
        phase = % "check",
        duration_ms = timer.elapsed_ms(),
        "check-only: total={} bad={} damaged_chunks={}",
        plan.len(),
        bad,
        damaged_chunks
    );
    timer.disarm();
    Ok(bad)
}

/// Fold one finished check into the phase counters as soon as it completes, so
/// the ticker's `done` tracks the pass instead of waiting for the ordered fold.
///
/// Shared with the unit executor: counters move on completion there too, so the
/// executor's one ticker sees the same live figures the check path always used.
pub(in crate::repair) fn record_check(summary: &Summary, outcome: &CheckOutcome) {
    if outcome.ok {
        summary.tick_outcome(Outcome::Skipped);
    } else {
        summary.tick_outcome(Outcome::Failed);
    }
}

/// Emit one `CHECK fail` line, with exactly the message and fields the phase
/// has always used.
///
/// The executor folds counters in completion order but emits warnings in unit
/// input order. Both call sites go through this one warn site so the two planes
/// cannot drift: the message text, the field names and the optional fields are
/// defined here alone.
pub(in crate::repair) fn report_check_failure(f: &PlannedFile, outcome: &CheckOutcome) {
    if outcome.ok {
        return;
    }
    // The one warn site: every failure shape is logged here, in the same
    // fields as before the branches were merged.
    if let Some(failure) = &outcome.failure {
        match failure {
            CheckFailure::PathEscaped(e) => {
                tracing::warn!(
                    file = %f.rel,
                    error = %e,
                    "CHECK fail: path escapes the game dir"
                );
            }
            CheckFailure::Unreadable(e) => {
                tracing::warn!(file = %f.rel, error = %e, "CHECK fail: unreadable");
            }
            CheckFailure::Absent => {
                tracing::warn!(file = %f.rel, expect_size = f.size, actual_size = ?Option::<u64>::None, "CHECK fail: size");
            }
            CheckFailure::Size(n) => {
                tracing::warn!(file = %f.rel, expect_size = f.size, actual_size = ?Some(n), "CHECK fail: size");
            }
            CheckFailure::Md5 {
                actual,
                damaged_chunks: Some(n),
            } => {
                tracing::warn!(
                    file = %f.rel,
                    expect_md5 = %f.md5,
                    actual_md5 = %actual,
                    damaged_chunks = *n,
                    "CHECK fail: md5"
                );
            }
            CheckFailure::Md5 {
                actual,
                damaged_chunks: None,
            } => {
                tracing::warn!(file = %f.rel, expect_md5 = %f.md5, actual_md5 = %actual, "CHECK fail: md5");
            }
            CheckFailure::Read(e) => {
                tracing::warn!(file = %f.rel, "CHECK fail: unreadable: {e}");
            }
            #[cfg(test)]
            CheckFailure::TestGateExpired(why) => {
                tracing::warn!(file = %f.rel, "CHECK fail: test double: {why}");
            }
        }
    }
}

/// Join one persistent rel through the run's cached root when it has one,
/// so the base is resolved once for the whole check instead of once per
/// item. Both forms run the full lexical check and the filesystem
/// containment check; the root only caches the base and parent
/// resolutions, re-checking a cached parent against the live tree on
/// every hit. `None` keeps the per-item `contained_join` fallback.
fn persistent_join(
    game_dir: &Path,
    root: Option<&util::PathRoot>,
    rel: &str,
) -> anyhow::Result<PathBuf> {
    match root {
        Some(root) => root.join(rel),
        None => util::contained_join(game_dir, rel),
    }
}

/// What checking one persistent item found: intact, damaged, or a path
/// that escaped the game dir (the error formatted for the warn site).
pub(in crate::repair) struct PersistentVerdict {
    pub(in crate::repair) intact: bool,
    pub(in crate::repair) escape_error: Option<String>,
}

impl PersistentVerdict {
    fn judged(intact: bool) -> Self {
        Self {
            intact,
            escape_error: None,
        }
    }

    fn escaped(error: String) -> Self {
        Self {
            intact: false,
            escape_error: Some(error),
        }
    }
}

/// Check one persistent asset: size and preferred digest (MD5 or XXH64
/// when the row has one) via the same `girpr_fetch` gate the execute half
/// uses. Read-only; logs nothing — the caller folds the verdict.
pub(in crate::repair) fn check_persistent_asset(
    asset: &PersistentAsset,
    game_dir: &Path,
    root: Option<&util::PathRoot>,
) -> PersistentVerdict {
    let row = PersistentRow {
        remote_name: asset.rel.clone(),
        md5: asset.md5.clone(),
        hash: asset.hash,
        file_size: asset.size,
    };
    match persistent_join(game_dir, root, &asset.rel) {
        Ok(target) => PersistentVerdict::judged(hotfix_is_intact(&row, &target)),
        Err(e) => PersistentVerdict::escaped(format!("{e:#}")),
    }
}

/// Check one persistent mirror against the dispatcher's descriptor
/// MD5/size: a truncated or replaced `*_versions_persist` is damage even
/// when the hotfix files themselves are intact. Read-only; logs nothing.
pub(in crate::repair) fn check_persistent_mirror(
    rel: &str,
    state: &PersistentState,
    game_dir: &Path,
    root: Option<&util::PathRoot>,
) -> PersistentVerdict {
    match persistent_join(game_dir, root, rel) {
        // Capped at the manifest ceiling while streaming: a mirror the
        // fetch path could never have accepted is damage here, and its
        // bytes are never held whole to learn that.
        Ok(target) => {
            PersistentVerdict::judged(match util::read_capped(&target, MAX_MANIFEST_BYTES) {
                Ok(bytes) => state
                    .dispatch
                    .manifest_digests
                    .iter()
                    .find(|d| util::clean_rel(&d.mirror_rel).is_ok_and(|r| r == rel))
                    .is_some_and(|d| verify_manifest_bytes(d, &bytes).is_ok()),
                Err(_) => false,
            })
        }
        Err(e) => PersistentVerdict::escaped(format!("{e:#}")),
    }
}

/// Check one persistent marker's presence and exact bytes. Compared
/// against the expected value only: at most its length plus one piece of
/// the on-disk file is ever read, however long a replaced marker is.
/// Read-only; logs nothing.
pub(in crate::repair) fn check_persistent_marker(
    marker: &MarkerSet,
    game_dir: &Path,
    root: Option<&util::PathRoot>,
) -> PersistentVerdict {
    match persistent_join(game_dir, root, &marker.path) {
        Ok(target) => PersistentVerdict::judged(
            util::file_equals_bytes(&target, marker.value.as_bytes()).unwrap_or(false),
        ),
        Err(e) => PersistentVerdict::escaped(format!("{e:#}")),
    }
}

/// The marker block a check must answer about: the one publish would
/// write, not the one the plan rendered from pre-repair bytes. The same
/// helper post uses re-reads the base hash source, so check and publish
/// cannot disagree; an omitted source is expected, not damage.
pub(in crate::repair) fn refreshed_persistent_markers(
    game_dir: &Path,
    exe_file_name: &str,
    state: &PersistentState,
) -> Result<Vec<MarkerSet>, RunFailure> {
    persistent::refresh_markers_after_repair(game_dir, exe_file_name, state)
        .map(|(markers, _)| markers)
}

/// Fold one persistent verdict into the counters as soon as it completes,
/// so the ticker tracks the check live. The warning waits for the
/// caller's plan-order pass, exactly as a base file's does.
pub(in crate::repair) fn record_persistent_verdict(summary: &Summary, verdict: &PersistentVerdict) {
    if verdict.intact {
        summary.tick_outcome(Outcome::Skipped);
    } else {
        summary.tick_outcome(Outcome::Failed);
    }
}

/// Emit an asset's `CHECK fail` line, with exactly the message and
/// fields the sequential check always used. A clean verdict logs nothing.
pub(in crate::repair) fn report_persistent_asset_failure(
    asset: &PersistentAsset,
    verdict: &PersistentVerdict,
) {
    if verdict.intact {
        return;
    }
    if let Some(error) = &verdict.escape_error {
        tracing::warn!(file = %asset.rel, error = %error, "CHECK fail: persistent path escapes the game dir");
    } else {
        tracing::warn!(file = %asset.rel, expect_size = asset.size, "CHECK fail: persistent file");
    }
}

/// Emit a mirror's `CHECK fail` line. A clean verdict logs nothing.
pub(in crate::repair) fn report_persistent_mirror_failure(rel: &str, verdict: &PersistentVerdict) {
    if verdict.intact {
        return;
    }
    if let Some(error) = &verdict.escape_error {
        tracing::warn!(file = %rel, error = %error, "CHECK fail: persistent path escapes the game dir");
    } else {
        tracing::warn!(file = %rel, "CHECK fail: persistent mirror");
    }
}

/// Emit a marker's `CHECK fail` line. A clean verdict logs nothing.
pub(in crate::repair) fn report_persistent_marker_failure(
    marker: &MarkerSet,
    verdict: &PersistentVerdict,
) {
    if verdict.intact {
        return;
    }
    if let Some(error) = &verdict.escape_error {
        tracing::warn!(file = %marker.path, error = %error, "CHECK fail: persistent path escapes the game dir");
    } else {
        tracing::warn!(file = %marker.path, expect_value = %marker.value, "CHECK fail: marker");
    }
}

/// Fold the unreadable-base-hash-source early return: one failed tick
/// and its warning, and no per-item verdict at all. Returns the bad
/// count it represents (one).
pub(in crate::repair) fn report_persistent_base_unreadable(
    summary: &Summary,
    error: &RunFailure,
) -> u64 {
    tracing::warn!(
        error = %format!("{error:#}"),
        "CHECK fail: persistent base hash source unreadable"
    );
    summary.tick_outcome(Outcome::Failed);
    1
}

/// With `--with-persistent`, "intact" also covers the persistent tier.
///
/// Three independent checks, all read-only and all against the decisions the
/// plan half already made:
/// 1. every asset's size and preferred digest (MD5 or XXH64 when the row has
///    one) via the same `girpr_fetch` gate the execute half uses;
/// 2. every mirror's bytes against the dispatcher's descriptor MD5/size —
///    a truncated or replaced `*_versions_persist` is damage even when the
///    hotfix files themselves are intact;
/// 3. every marker's presence and exact bytes, with the base hash source
///    re-read here so the block is the one publish would write — an omission
///    is expected, not damage.
///
/// Each bad item increments `files_failed` and the returned count, so the
/// caller turns any of them into `RunExit::CheckFailed` (exit 4). A clean item
/// increments `files_skipped`, matching the base check's counters.
///
/// Test-only now: production check-only drives the same leaves through
/// the unit executor in `super::super::jobs` on the bounded window, with
/// counters folded on completion and warnings in plan order. This
/// sequential driver stays for this module's tests.
#[cfg(test)]
pub fn verify_persistent(
    game_dir: &Path,
    root: Option<&util::PathRoot>,
    exe_file_name: &str,
    state: &PersistentState,
    summary: &Summary,
) -> u64 {
    let markers = match refreshed_persistent_markers(game_dir, exe_file_name, state) {
        Ok(markers) => markers,
        Err(e) => return report_persistent_base_unreadable(summary, &e),
    };
    let mut bad = 0u64;
    for asset in &state.plan.assets {
        let verdict = check_persistent_asset(asset, game_dir, root);
        record_persistent_verdict(summary, &verdict);
        if !verdict.intact {
            bad += 1;
        }
        report_persistent_asset_failure(asset, &verdict);
    }
    for (rel, _) in &state.plan.mirrors {
        let verdict = check_persistent_mirror(rel, state, game_dir, root);
        record_persistent_verdict(summary, &verdict);
        if !verdict.intact {
            bad += 1;
        }
        report_persistent_mirror_failure(rel, &verdict);
    }
    for marker in &markers {
        let verdict = check_persistent_marker(marker, game_dir, root);
        record_persistent_verdict(summary, &verdict);
        if !verdict.intact {
            bad += 1;
        }
        report_persistent_marker_failure(marker, &verdict);
    }
    bad
}

/// Where the digest a check compares against the manifest came from.
#[derive(Clone, Copy)]
pub(in crate::repair) enum DigestSource<'a> {
    /// The plan-phase scan already hashed the file; its verdict also knows
    /// which chunks are wrong where they belong. `scanned_at` is the scan's
    /// start time, which the reuse guard ages the recorded mtime against.
    ///
    /// Passing a scanned verdict is a *candidate*, not a decision: the leaf
    /// reuses the scan's digest only while the file's fresh stat proves it
    /// is still the file the scan read (see the module doc). Every other
    /// shape is hashed fresh here, exactly as under [`Self::Read`], so a
    /// caller cannot accidentally trust a stale verdict by selecting it.
    Scanned {
        verdict: &'a Verdict,
        scanned_at: Option<SystemTime>,
    },
    /// The check hashes the file itself, and only after the presence and
    /// length checks pass, so an absent or wrongly sized file is never read.
    Read,
}

/// Why one checked file is damaged. Each shape has its own fields, and the
/// caller has the one warn site for all of them.
pub(in crate::repair) enum CheckFailure {
    /// The rel escaped the game dir (defence in depth; `build_plan` already
    /// refused an escaping rel).
    PathEscaped(String),
    /// The presence probe could not stat the file.
    Unreadable(String),
    /// The file is not there.
    Absent,
    /// The file exists with another length.
    Size(u64),
    /// The length matched but the digest did not. `damaged_chunks` is the
    /// scan's count, and `None` when the digest was read here.
    Md5 {
        actual: String,
        damaged_chunks: Option<u64>,
    },
    /// Reading the file for its digest failed.
    Read(String),
    /// Test double only: a deliberate gate wait expired, not a real read
    /// failure. Compiled out of production so it cannot become a verdict.
    #[cfg(test)]
    TestGateExpired(&'static str),
}

/// What checking one planned file found.
pub(in crate::repair) struct CheckOutcome {
    /// The file matched the manifest: present, the declared length, the
    /// declared digest.
    pub(in crate::repair) ok: bool,
    /// The chunks the scan found wrong where they belong, on a scanned
    /// mismatch.
    pub(in crate::repair) damaged_chunks: Option<u64>,
    /// The failure shape, for the caller's one warn site. `None` when `ok`.
    pub(in crate::repair) failure: Option<CheckFailure>,
}

impl CheckOutcome {
    fn clean() -> Self {
        Self {
            ok: true,
            damaged_chunks: None,
            failure: None,
        }
    }

    fn failed(failure: CheckFailure) -> Self {
        let damaged_chunks = match &failure {
            CheckFailure::Md5 { damaged_chunks, .. } => *damaged_chunks,
            _ => None,
        };
        Self {
            ok: false,
            damaged_chunks,
            failure: Some(failure),
        }
    }
}

/// What one stat of a checked file found.
///
/// The length is the presence/length gate's input; the modification time is
/// the scan-reuse guard's. Both come from the one stat, so the guard never
/// pairs one file's length with another file's timestamp. Like the scan's
/// own stat, this follows symlinks (`std::fs::metadata`).
enum StatFact {
    /// The file exists; this is whether it is a regular file, its length
    /// and its modification time (`None` when the metadata carried no
    /// modification time). The regular-file fact rides along so the shared
    /// scan-reuse guard judges it, not this phase's construction of the
    /// variant.
    Present {
        regular: bool,
        len: u64,
        modified: Option<SystemTime>,
    },
    /// The path is not there.
    Absent,
    /// The path could not be statted, so its presence is unknown.
    Unreadable(std::io::Error),
    /// The stat found something present that is not a regular file (a FIFO,
    /// device, socket or directory). It is never hashed: the digest read
    /// opens the path, and a read-only open of a FIFO blocks until a writer
    /// appears.
    NotRegular,
}

/// The filesystem reads a check makes.
///
/// Production always uses [`CheckIo::REAL`]. Naming the two reads lets a test
/// hand the real check a failing stat or digest, so the failure shapes a host
/// will not produce on demand are reached through the check itself rather
/// than by injecting its result.
struct CheckIo {
    stat: fn(&Path) -> StatFact,
    md5_file: fn(&Path) -> anyhow::Result<util::Md5>,
}

impl CheckIo {
    /// The reads every production check uses.
    const REAL: Self = Self {
        stat: |path| match std::fs::metadata(path) {
            Ok(m) if m.is_file() => StatFact::Present {
                regular: m.is_file(),
                len: m.len(),
                modified: m.modified().ok(),
            },
            Ok(_) => StatFact::NotRegular,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => StatFact::Absent,
            Err(e) => StatFact::Unreadable(e),
        },
        md5_file: util::md5::md5_file_digest,
    };
}

/// Check one planned file against the manifest.
///
/// Presence and length are checked for both digest sources: the scan is a
/// shortcut for the *read*, not for the "is it there" answer. An absent or
/// unreadable file's scan verdict carries the empty digest, and a legitimate
/// empty file's manifest entry has exactly that digest, so the digest alone
/// cannot tell them apart.
///
/// A scanned verdict is reused only while this check's own stat proves the
/// file unchanged since the scan — the guard the repair writers apply
/// before trusting a plan verdict. Any stat the guard cannot vouch for
/// (changed length or mtime, a missing recorded time, an mtime too close
/// to the scan start) hashes the current bytes instead, so the answer
/// tracks the disk rather than the scan. The one stat supplies both the
/// length gate and the guard, so the two never describe different files.
pub(in crate::repair) fn check_one(
    f: &PlannedFile,
    path: &anyhow::Result<PathBuf>,
    digest: DigestSource<'_>,
) -> CheckOutcome {
    check_one_with(f, path, digest, CheckIo::REAL)
}

/// [`check_one`] with its filesystem reads named, for tests that need a read
/// the host cannot be made to fail.
fn check_one_with(
    f: &PlannedFile,
    path: &anyhow::Result<PathBuf>,
    digest: DigestSource<'_>,
    io: CheckIo,
) -> CheckOutcome {
    let path = match path {
        Ok(path) => path,
        Err(e) => {
            return CheckOutcome::failed(CheckFailure::PathEscaped(format!("{e:#}")));
        }
    };
    // A stat that fails for a reason other than absence is a diagnostic, not a
    // presence answer. It stays here: the gate knows only "there" and "not
    // there", and this phase keeps its own wording for the third case.
    let (observed_size, present_stat) = match (io.stat)(path) {
        StatFact::Present {
            regular,
            len,
            modified,
        } => (Some(len), Some((regular, len, modified))),
        StatFact::Unreadable(e) => {
            return CheckOutcome::failed(CheckFailure::Unreadable(e.to_string()));
        }
        // Present but not a regular file: never hashed (the digest read
        // would open it, and opening a FIFO blocks), and never trusted
        // from a scan verdict either. A repair replaces the path.
        StatFact::NotRegular => {
            return CheckOutcome::failed(CheckFailure::Read(format!(
                "not a regular file: {}",
                path.display()
            )));
        }
        StatFact::Absent => (None, None),
    };
    // The digest source is injected, and a scanned candidate is admitted
    // only by the same guard the repair writers apply before trusting a
    // plan verdict: this stat's length and mtime must still describe the
    // scanned file, aged past one coarse tick from the scan start. A
    // candidate the guard rejects hashes the current bytes instead, exactly
    // as `Read` does — and still only after presence and length pass, which
    // the one gate below enforces for both shapes. Both flow through that
    // gate; the next action and warning stay in this caller's arms.
    let scanned = match &digest {
        DigestSource::Scanned {
            verdict,
            scanned_at,
        } => present_stat.and_then(|(regular, len, modified)| {
            crate::repair::file::verdict_is_reusable(
                verdict,
                f,
                regular,
                len,
                modified,
                *scanned_at,
            )
            .then_some(*verdict)
        }),
        DigestSource::Read => None,
    };
    let verdict = match scanned {
        Some(v) => verify_whole_file(nonneg(f.size), &f.md5, observed_size, || {
            Ok::<_, anyhow::Error>(v.file_md5.to_hex())
        }),
        None => verify_whole_file(nonneg(f.size), &f.md5, observed_size, || {
            (io.md5_file)(path).map(|digest| digest.to_hex())
        }),
    };
    match verdict {
        WholeFileVerdict::Absent => CheckOutcome::failed(CheckFailure::Absent),
        WholeFileVerdict::LengthMismatch { actual, .. } => {
            CheckOutcome::failed(CheckFailure::Size(actual))
        }
        WholeFileVerdict::DigestUnavailable(e) => {
            CheckOutcome::failed(CheckFailure::Read(format!("{e:#}")))
        }
        WholeFileVerdict::DigestMismatch { actual, .. } => {
            // Only a reused scan verdict can locate the bad chunks. A fresh
            // hash — including the fallback for a stale candidate — names
            // the whole-file digest only, as `Read` always has.
            let damaged_chunks = scanned.map(|v| v.damaged_chunks());
            CheckOutcome::failed(CheckFailure::Md5 {
                actual,
                damaged_chunks,
            })
        }
        WholeFileVerdict::Match { .. } => CheckOutcome::clean(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::Md5;
    use serde_json::{Value, json};
    use std::time::{Duration, Instant};
    use tracing::Level;

    /// The live-progress test's whole budget for a stuck gate. The harness
    /// waits and the injected slow check's release wait all measure against one
    /// absolute deadline derived from this, so a gate that never opens fails at
    /// a single known point instead of granting each wait its own fresh
    /// allowance. This bounds how long the test tolerates a broken gate; it is
    /// not a timing assertion, because every wait wakes on its notify.
    const GATE_WAIT: Duration = Duration::from_secs(2);

    /// Time left before `deadline`, or `None` once it has passed. The slow
    /// check's release wait records an expired deadline (no positive time
    /// left) as a failed outcome; the two harness waits collapse it to a zero
    /// timeout because they only need to wake, and the assertion that follows
    /// reports the shared deadline.
    fn before(deadline: Instant) -> Option<Duration> {
        deadline.checked_duration_since(Instant::now())
    }

    /// A passed deadline means the wait that uses this expires immediately.
    fn remaining_or_zero(deadline: Instant) -> Duration {
        before(deadline).unwrap_or_default()
    }

    fn planned(rel: &str, size: i64, md5: &str) -> PlannedFile {
        PlannedFile {
            rel: rel.into(),
            size,
            md5: md5.into(),
            url_prefix: Arc::from(""),
            chunks: Vec::new(),
        }
    }

    /// A planned file with `chunk_count` dummy chunks. Only the count matters
    /// to the check leaf — the reuse guard compares verdict shapes against
    /// it — so the ranges are placeholders a real scan would fill in.
    fn planned_with_chunks(rel: &str, size: i64, md5: &str, chunk_count: usize) -> PlannedFile {
        PlannedFile {
            chunks: (0..chunk_count)
                .map(|i| crate::sophon::SophonChunk {
                    id: format!("c{i}"),
                    uncompressed_md5: String::new(),
                    offset: 0,
                    compressed_size: 0,
                    uncompressed_size: 0,
                    unknown_field6: 0,
                    compressed_md5: String::new(),
                })
                .collect(),
            ..planned(rel, size, md5)
        }
    }

    /// A stamp safely older than the two-second coarse-tick guard, or the
    /// test returns having reported the host clock limitation the shared
    /// helper prints — never a younger stamp than the case asked for.
    fn an_old_stamp() -> Option<SystemTime> {
        let stamp = crate::test_support::stamp_ago(Duration::from_secs(24 * 60 * 60));
        if stamp.is_none() {
            crate::clock_support::skip_pre_epoch("the fixture's age, a day before the clock");
        }
        stamp
    }

    /// Write `bytes` as `rel` with an aged mtime and read the recorded stamp
    /// back, so a scan verdict built on it passes the reuse guard's age rule
    /// exactly as a settled install's files would.
    fn aged_file(dir: &Path, rel: &str, bytes: &[u8]) -> Option<SystemTime> {
        std::fs::write(dir.join(rel), bytes).unwrap();
        let old = an_old_stamp()?;
        girpr_tempdir::test_support::set_mtime(&dir.join(rel), old);
        std::fs::metadata(dir.join(rel)).ok()?.modified().ok()
    }

    fn plan_of(files: Vec<PlannedFile>) -> RepairPlan {
        RepairPlan::from_files("9.9", files)
    }

    fn verdict(file_md5: &str, dest_ok: Vec<bool>) -> Verdict {
        Verdict {
            file_md5: Md5::parse_hex(file_md5).unwrap(),
            dest_ok,
            source_ok: Vec::new(),
            file_len: 0,
            modified: None,
        }
    }

    /// A verdict shaped like the one a real scan produces for a file it
    /// read: one source answer per chunk, the length it read, and the mtime
    /// it recorded. Pair it with a matching planned chunk count for the
    /// reuse guard to admit it.
    fn scanned_verdict(
        file_md5: &str,
        dest_ok: Vec<bool>,
        file_len: u64,
        modified: SystemTime,
    ) -> Verdict {
        Verdict {
            source_ok: vec![true; dest_ok.len()],
            file_len,
            modified: Some(modified),
            ..verdict(file_md5, dest_ok)
        }
    }

    /// The documented `level` field of a captured JSON record.
    ///
    /// The JSON subscriber writes the level as its own named field, so there is
    /// no rendered prefix to scan and no bare number that could be mistaken for
    /// a level.
    fn logged_level(record: &Value) -> Result<Level, String> {
        let name = record["level"]
            .as_str()
            .ok_or_else(|| format!("captured record has no string `level`: {record}"))?;
        name.parse()
            .map_err(|_| format!("captured record has an unknown `level` {name:?}"))
    }

    /// The documented `message` field of a captured JSON record.
    fn logged_message(record: &Value) -> Result<&str, String> {
        record["message"]
            .as_str()
            .ok_or_else(|| format!("captured record has no string `message`: {record}"))
    }

    /// One captured event per record, as `(level, message)` read straight from
    /// the two documented fields. A record missing either field fails instead
    /// of silently shrinking the set of events under assertion.
    fn log_records(logs: &[Value]) -> Result<Vec<(Level, &str)>, String> {
        logs.iter()
            .map(|record| Ok((logged_level(record)?, logged_message(record)?)))
            .collect()
    }

    /// A captured event reduced to the fields a check assertion uses: the
    /// documented `level` and `message` plus the event's own fields. The
    /// formatter's `timestamp` and `target` are dropped so two runs over the
    /// same plan compare equal; they are bookkeeping, not part of the decision.
    fn check_fields(record: &Value) -> Value {
        let mut fields = record
            .as_object()
            .expect("a captured record is a JSON object")
            .clone();
        fields.remove("timestamp");
        fields.remove("target");
        Value::Object(fields)
    }

    /// The `CHECK fail` events from a capture, with their documented fields,
    /// so two runs can be compared for the same warning set and order and a
    /// failure that stops being a warning is caught too.
    fn check_warnings(logs: &[Value]) -> Result<Vec<(Level, Value)>, String> {
        Ok(log_records(logs)?
            .into_iter()
            .zip(logs)
            .filter(|((_, message), _)| message.contains("CHECK fail"))
            .map(|((level, _), record)| (level, check_fields(record)))
            .collect())
    }

    /// The one `check-only: total=` event, with the level it was logged at.
    fn check_summary(logs: &[Value]) -> Result<(Level, Value), String> {
        let mut found = log_records(logs)?
            .into_iter()
            .zip(logs)
            .filter(|((_, message), _)| message.contains("check-only: total="));
        match (found.next(), found.next()) {
            (Some(((level, _), record)), None) => Ok((level, check_fields(record))),
            (None, _) => Err("the check summary was not logged".to_string()),
            (Some(_), Some(_)) => Err("the check summary was logged twice".to_string()),
        }
    }

    /// A capture missing either documented field is an error rather than a
    /// silently dropped event: the warning set under assertion must be whole.
    #[test]
    fn a_capture_missing_a_documented_field_is_an_error() {
        assert!(check_warnings(&[json!({ "message": "CHECK fail: md5" })]).is_err());
        assert!(check_warnings(&[json!({ "level": "WARN" })]).is_err());
    }

    /// Run one verify on a current-thread runtime and return its counters and
    /// captured JSON records. The check tasks use the blocking pool; only the
    /// ordered fold logs, so the captured events stay deterministic.
    async fn run_verify(
        base: &Path,
        plan: &Arc<RepairPlan>,
        scan: &Option<Arc<ScanReport>>,
        jobs: usize,
    ) -> (u64, u64, u64, u64, Vec<Value>) {
        let summary = Arc::new(Summary::default());
        let (bad, logs) = girpr_log::test_support::logs_of_async_json(verify_plan(
            base,
            None,
            Arc::clone(plan),
            Arc::clone(&summary),
            report::OutputFormat::Text,
            scan.clone(),
            jobs,
        ))
        .await;
        let bad = bad.expect("the check tasks finish");
        (
            bad,
            summary.files_skipped.load(Ordering::Relaxed),
            summary.files_failed.load(Ordering::Relaxed),
            summary
                .check_damaged_chunks()
                .expect("the check measured it"),
            logs,
        )
    }

    /// The jobs flag bounds the checks without changing their answer: same
    /// clean/failed counts, same damaged-chunk total, same warnings in the same
    /// plan order, whether one file runs at a time or all of them do.
    #[tokio::test(flavor = "current_thread")]
    async fn parallel_checks_match_one_job_and_stay_in_plan_order() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "parallel_parity");
        let base = &*dir;
        std::fs::write(base.join("a.dat"), b"aaaa").unwrap();
        std::fs::write(base.join("b.dat"), b"bbbb").unwrap();
        // The scanned file carries an old mtime, so the reuse guard admits
        // its verdict — the shape a real scan of a settled install produces.
        // A file written moments ago would be re-hashed instead and could
        // not contribute the scan's damaged-chunk count this test folds.
        let Some(old) = an_old_stamp() else {
            return;
        };
        girpr_tempdir::test_support::set_mtime(&base.join("b.dat"), old);
        let recorded = std::fs::metadata(base.join("b.dat"))
            .unwrap()
            .modified()
            .unwrap();
        let clean_md5 = util::md5::md5_digest(b"aaaa").to_hex();
        let plan = Arc::new(plan_of(vec![
            planned("a.dat", 4, &clean_md5),
            planned_with_chunks("b.dat", 4, "ffffffffffffffffffffffffffffffff", 3),
            planned("c.dat", 7, "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"),
        ]));
        let scan = Some(Arc::new(ScanReport::for_test_at(
            &plan,
            vec![
                None,
                Some(scanned_verdict(
                    "00000000000000000000000000000000",
                    vec![true, false, false],
                    4,
                    recorded,
                )),
                None,
            ],
            SystemTime::now(),
        )));

        let one = run_verify(base, &plan, &scan, 1).await;
        let many = run_verify(base, &plan, &scan, 4).await;

        assert_eq!(
            (one.0, one.1, one.2, one.3),
            (many.0, many.1, many.2, many.3),
            "jobs must not change the verdict or the counters"
        );
        assert_eq!((one.0, one.1, one.2, one.3), (2, 1, 2, 2));
        let one_warnings =
            check_warnings(&one.4).expect("every captured record has a level and a message");
        assert_eq!(
            one_warnings,
            check_warnings(&many.4).expect("every captured record has a level and a message"),
            "the warning set and its plan order are jobs-independent"
        );
        assert_eq!(one_warnings.len(), 2, "{one_warnings:?}");
        assert!(
            one_warnings.iter().all(|(level, _)| *level == Level::WARN),
            "every check failure is a warning: {one_warnings:?}"
        );
        assert_eq!(one_warnings[0].1["level"], "WARN");
        assert_eq!(one_warnings[0].1["message"], "CHECK fail: md5");
        assert_eq!(one_warnings[0].1["file"], "b.dat");
        assert_eq!(one_warnings[1].1["level"], "WARN");
        assert_eq!(one_warnings[1].1["message"], "CHECK fail: size");
        assert_eq!(one_warnings[1].1["file"], "c.dat");
        let (summary_level, summary) =
            check_summary(&one.4).expect("the check summary is logged once");
        assert_eq!(
            summary_level,
            Level::INFO,
            "the check summary is informational"
        );
        assert_eq!(
            summary["message"], "check-only: total=3 bad=2 damaged_chunks=2",
            "the scan's damaged-chunk total is folded once: {summary}"
        );
    }

    /// A clean pass records a measured zero, not the same "never measured"
    /// state a default `Summary` carries.
    #[tokio::test(flavor = "current_thread")]
    async fn a_clean_check_measures_zero() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "clean_zero");
        let base = &*dir;
        std::fs::write(base.join("a.dat"), b"aaaa").unwrap();
        let md5 = util::md5::md5_digest(b"aaaa").to_hex();
        let plan = Arc::new(plan_of(vec![planned("a.dat", 4, &md5)]));
        let scan = None;

        let (bad, skipped, failed, damaged_chunks, _) = run_verify(base, &plan, &scan, 2).await;

        assert_eq!((bad, skipped, failed), (0, 1, 0));
        assert_eq!(
            damaged_chunks, 0,
            "a clean check measured zero damaged chunks"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_panicked_check_task_fails_the_run_instead_of_reporting_damage() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "task_panic");
        let base = &*dir;
        let plan = Arc::new(plan_of(vec![planned(
            "a.dat",
            0,
            "00000000000000000000000000000000",
        )]));
        let summary = Arc::new(Summary::default());

        let err = verify_plan_with(
            base,
            None,
            plan,
            Arc::clone(&summary),
            report::OutputFormat::Text,
            None,
            1,
            None,
            |_: &PlannedFile, _: &anyhow::Result<PathBuf>, _: DigestSource<'_>| -> CheckOutcome {
                panic!("injected check-task panic")
            },
        )
        .await
        .expect_err("a panicked check task is a run failure");

        assert_eq!(
            err.exit_code,
            crate::RunExit::Write,
            "a broken verifier is RunExit::Write, not RunExit::CheckFailed"
        );
        assert_eq!(
            summary.files_failed.load(Ordering::Relaxed),
            0,
            "the file was never shown to be damaged"
        );
        let text = err.to_string();
        assert!(
            text.contains("injected check-task panic"),
            "the fatal error carries the panicked verifier's own payload: {text}"
        );
        assert!(text.contains("the check task panicked"), "{text}");
    }

    /// The test-double failure shape is logged by the same warn site as a real
    /// damage verdict. Injecting the outcome exercises that branch without
    /// waiting for a gate to expire.
    #[tokio::test(flavor = "current_thread")]
    async fn an_expired_gate_outcome_is_logged_as_a_test_double() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "test_double_log");
        let base = &*dir;
        let rel = "a.dat";
        let plan = Arc::new(plan_of(vec![planned(
            rel,
            0,
            "00000000000000000000000000000000",
        )]));
        let summary = Arc::new(Summary::default());
        let why = "injected gate expiry";

        let (bad, logs) = girpr_log::test_support::logs_of_async_json(verify_plan_with(
            base,
            None,
            plan,
            Arc::clone(&summary),
            report::OutputFormat::Text,
            None,
            1,
            None,
            move |_: &PlannedFile,
                  _: &anyhow::Result<PathBuf>,
                  _: DigestSource<'_>|
                  -> CheckOutcome {
                CheckOutcome::failed(CheckFailure::TestGateExpired(why))
            },
        ))
        .await;
        let bad = bad.expect("the check task finishes");
        assert_eq!(bad, 1, "the injected failure is counted as damage");

        assert_eq!(summary.files_failed.load(Ordering::Relaxed), 1);
        let expected = format!("CHECK fail: test double: {why}");
        let warnings =
            check_warnings(&logs).expect("every captured record has a level and a message");
        assert_eq!(
            warnings.len(),
            1,
            "the expired gate is logged once, through the one warn site"
        );
        assert_eq!(warnings[0].0, Level::WARN);
        assert_eq!(warnings[0].1["message"].as_str(), Some(expected.as_str()));
        assert_eq!(warnings[0].1["file"].as_str(), Some(rel));
    }

    /// The failure shape one planned file reports, keyed by its rel.
    ///
    /// Every arm of the one warn site prints its own line, so the shapes are
    /// named here once and the expected lines are written out in full below:
    /// a message, a field, or an arm that stops firing has to fail the test.
    fn injected_failure(rel: &str) -> Option<CheckFailure> {
        Some(match rel {
            "escaped.dat" => CheckFailure::PathEscaped("the rel escapes the game dir".to_string()),
            "unreadable.dat" => {
                CheckFailure::Unreadable("the file could not be statted".to_string())
            }
            "absent.dat" => CheckFailure::Absent,
            "sized.dat" => CheckFailure::Size(19),
            "md5.dat" => CheckFailure::Md5 {
                actual: "66666666666666666666666666666666".to_string(),
                damaged_chunks: None,
            },
            "scanned_md5.dat" => CheckFailure::Md5 {
                actual: "88888888888888888888888888888888".to_string(),
                damaged_chunks: Some(2),
            },
            "read.dat" => CheckFailure::Read("the digest read failed".to_string()),
            _ => return None,
        })
    }

    /// Every failure shape reaches the operator as its own line.
    ///
    /// The shapes are injected through the same seam the real check uses, so
    /// the lines come from the one production warn site and not from a copy of
    /// it. The plan's rels name the arms, and an unknown rel is a bug in the
    /// plan rather than a silent clean file.
    #[tokio::test(flavor = "current_thread")]
    async fn every_failure_shape_is_logged_with_its_own_line() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "warn_arms");
        let base = &*dir;
        let plan = Arc::new(plan_of(vec![
            planned("escaped.dat", 7, "11111111111111111111111111111111"),
            planned("unreadable.dat", 11, "22222222222222222222222222222222"),
            planned("absent.dat", 13, "33333333333333333333333333333333"),
            planned("sized.dat", 17, "44444444444444444444444444444444"),
            planned("md5.dat", 23, "55555555555555555555555555555555"),
            planned("scanned_md5.dat", 29, "77777777777777777777777777777777"),
            planned("read.dat", 31, "99999999999999999999999999999999"),
            planned("clean.dat", 37, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        ]));
        let summary = Arc::new(Summary::default());

        let (bad, logs) = girpr_log::test_support::logs_of_async_json(verify_plan_with(
            base,
            None,
            plan,
            Arc::clone(&summary),
            report::OutputFormat::Text,
            None,
            1,
            None,
            |f: &PlannedFile, _: &anyhow::Result<PathBuf>, _: DigestSource<'_>| -> CheckOutcome {
                match injected_failure(&f.rel) {
                    Some(failure) => CheckOutcome::failed(failure),
                    None => {
                        assert_eq!(
                            f.rel, "clean.dat",
                            "the plan holds the injected arms and one clean file"
                        );
                        CheckOutcome::clean()
                    }
                }
            },
        ))
        .await;
        let bad = bad.expect("the check tasks finish");
        assert_eq!(bad, 7, "every injected failure counts as damage");

        let expected_warnings = vec![
            (
                Level::WARN,
                json!({
                    "level": "WARN",
                    "message": "CHECK fail: path escapes the game dir",
                    "file": "escaped.dat",
                    "error": "the rel escapes the game dir",
                }),
            ),
            (
                Level::WARN,
                json!({
                    "level": "WARN",
                    "message": "CHECK fail: unreadable",
                    "file": "unreadable.dat",
                    "error": "the file could not be statted",
                }),
            ),
            (
                Level::WARN,
                json!({
                    "level": "WARN",
                    "message": "CHECK fail: size",
                    "file": "absent.dat",
                    "expect_size": 13,
                    "actual_size": "None",
                }),
            ),
            (
                Level::WARN,
                json!({
                    "level": "WARN",
                    "message": "CHECK fail: size",
                    "file": "sized.dat",
                    "expect_size": 17,
                    "actual_size": "Some(19)",
                }),
            ),
            (
                Level::WARN,
                json!({
                    "level": "WARN",
                    "message": "CHECK fail: md5",
                    "file": "md5.dat",
                    "expect_md5": "55555555555555555555555555555555",
                    "actual_md5": "66666666666666666666666666666666",
                }),
            ),
            (
                Level::WARN,
                json!({
                    "level": "WARN",
                    "message": "CHECK fail: md5",
                    "file": "scanned_md5.dat",
                    "expect_md5": "77777777777777777777777777777777",
                    "actual_md5": "88888888888888888888888888888888",
                    "damaged_chunks": 2,
                }),
            ),
            (
                Level::WARN,
                json!({
                    "level": "WARN",
                    "message": "CHECK fail: unreadable: the digest read failed",
                    "file": "read.dat",
                }),
            ),
        ];
        assert_eq!(
            check_warnings(&logs).expect("every captured record has a level and a message"),
            expected_warnings,
            "each failure shape has its own fields, in plan order, at the warn level"
        );
        assert_eq!(summary.files_failed.load(Ordering::Relaxed), 7);
        assert_eq!(summary.files_skipped.load(Ordering::Relaxed), 1);
        assert_eq!(
            summary.check_damaged_chunks(),
            Some(2),
            "only the scanned mismatch carries a chunk count"
        );
    }

    /// A containment failure is a diagnostic the check itself makes: the
    /// escaping path is the input, so no filesystem failure has to be faked.
    #[test]
    fn an_escaped_path_is_a_check_failure() {
        let f = planned("..\\outside.dat", 4, "00000000000000000000000000000000");
        let path: anyhow::Result<PathBuf> = Err(anyhow::anyhow!("the rel escapes the game dir"));

        let outcome = check_one(&f, &path, DigestSource::Read);

        assert!(!outcome.ok);
        assert!(matches!(
            outcome.failure,
            Some(CheckFailure::PathEscaped(ref e)) if e == "the rel escapes the game dir"
        ));
        assert_eq!(outcome.damaged_chunks, None);
    }

    /// A stat that fails for a reason other than absence is unreadable, not
    /// absent and not a length mismatch. The injected probe stands in for the
    /// denied stat a test host will not grant on demand.
    #[test]
    fn an_unreadable_length_probe_is_a_check_failure() {
        let f = planned("f.dat", 4, "00000000000000000000000000000000");
        let path: anyhow::Result<PathBuf> = Ok(PathBuf::from("f.dat"));

        let outcome = check_one_with(
            &f,
            &path,
            DigestSource::Read,
            CheckIo {
                stat: |_| {
                    StatFact::Unreadable(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "attribute read denied",
                    ))
                },
                md5_file: |_| panic!("an unreadable file is never hashed"),
            },
        );

        assert!(!outcome.ok);
        assert!(matches!(
            outcome.failure,
            Some(CheckFailure::Unreadable(ref e)) if e.contains("attribute read denied")
        ));
        assert_eq!(outcome.damaged_chunks, None);
    }

    /// A digest read that fails after the presence and length checks is its
    /// own failure shape. The injected digest probe stands in for a read the
    /// test cannot make fail after a successful stat.
    #[test]
    fn a_failed_digest_read_is_a_check_failure() {
        let expected = util::md5::md5_digest(b"aaaa").to_hex();
        let f = planned("f.dat", 4, &expected);
        let path: anyhow::Result<PathBuf> = Ok(PathBuf::from("f.dat"));

        let outcome = check_one_with(
            &f,
            &path,
            DigestSource::Read,
            CheckIo {
                stat: |_| StatFact::Present {
                    regular: true,
                    len: 4,
                    modified: None,
                },
                md5_file: |_| Err(anyhow::anyhow!("the digest read failed")),
            },
        );

        assert!(!outcome.ok);
        assert!(matches!(
            outcome.failure,
            Some(CheckFailure::Read(ref e)) if e == "the digest read failed"
        ));
        assert_eq!(outcome.damaged_chunks, None);
    }

    /// A present non-regular target is never hashed — the digest read would
    /// open it, and a read-only open of a FIFO blocks — and fails as a read
    /// failure naming the reason. The injected stat stands in for the
    /// special file a test host may not be able to create.
    #[test]
    fn a_non_regular_target_fails_without_being_hashed() {
        let f = planned("f.dat", 0, &Md5::EMPTY.to_hex());
        let path: anyhow::Result<PathBuf> = Ok(PathBuf::from("f.dat"));

        let outcome = check_one_with(
            &f,
            &path,
            DigestSource::Read,
            CheckIo {
                stat: |_| StatFact::NotRegular,
                md5_file: |_| panic!("a non-regular target is never hashed"),
            },
        );

        assert!(!outcome.ok);
        assert!(
            matches!(outcome.failure, Some(CheckFailure::Read(ref e)) if e.contains("not a regular file")),
            "the failure names the non-regular target"
        );
        assert_eq!(outcome.damaged_chunks, None);
    }

    /// The real stat agrees: a directory at the target path (the portable
    /// non-regular target) fails the same way, with no digest read.
    #[test]
    fn a_directory_target_fails_the_real_check_without_a_digest_read() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "non_regular");
        let target = dir.join("f.dat");
        std::fs::create_dir_all(&target).unwrap();
        let f = planned("f.dat", 0, &Md5::EMPTY.to_hex());

        let outcome = check_one(&f, &Ok(target), DigestSource::Read);

        assert!(!outcome.ok);
        assert!(
            matches!(outcome.failure, Some(CheckFailure::Read(ref e)) if e.contains("not a regular file")),
            "the failure names the non-regular target"
        );
    }

    /// Run `f` on a thread with a bounded wait, so a regression that blocks
    /// (opening a FIFO to hash it) fails the test instead of parking the
    /// suite.
    #[cfg(unix)]
    fn completes_within<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(std::time::Duration::from_secs(10)).ok()
    }

    #[cfg(unix)]
    fn make_fifo(path: &Path) -> bool {
        std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }

    /// The blocking case itself: a FIFO at a zero-size declaration (the
    /// length gate alone would let the digest read through) fails in
    /// bounded time instead of parking on the open.
    #[cfg(unix)]
    #[test]
    fn a_fifo_target_fails_the_real_check_instead_of_blocking_the_digest_read() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "fifo_target");
        let fifo = dir.join("f.dat");
        if !make_fifo(&fifo) {
            eprintln!("skip: mkfifo unavailable on this host");
            return;
        }
        let outcome = completes_within(move || {
            let f = planned("f.dat", 0, &Md5::EMPTY.to_hex());
            check_one(&f, &Ok(fifo), DigestSource::Read)
        })
        .expect("the check must not block opening a FIFO to hash it");

        assert!(!outcome.ok);
        assert!(
            matches!(outcome.failure, Some(CheckFailure::Read(ref e)) if e.contains("not a regular file")),
            "the failure names the non-regular target"
        );
    }

    /// A negative declared size reads as no bytes, the same conversion the
    /// repair writers apply: an empty file carrying the empty digest checks
    /// clean against it rather than against a widened huge length.
    #[test]
    fn a_negative_declared_size_reads_as_no_bytes() {
        let f = planned("f.dat", -1, &Md5::EMPTY.to_hex());
        let path: anyhow::Result<PathBuf> = Ok(PathBuf::from("f.dat"));

        let outcome = check_one_with(
            &f,
            &path,
            DigestSource::Read,
            CheckIo {
                stat: |_| StatFact::Present {
                    regular: true,
                    len: 0,
                    modified: None,
                },
                md5_file: |_| Ok(Md5::EMPTY),
            },
        );

        assert!(outcome.ok, "an empty file satisfies a no-bytes declaration");
        assert!(outcome.failure.is_none());
    }

    /// The ticker reads the counters while the pass is still running, so a
    /// finished check is folded before the slowest one returns. The gate keeps
    /// one task blocked without sleeping; the other task's counter must be
    /// visible while it is held.
    #[test]
    fn finished_checks_move_the_counters_before_the_pass_ends() {
        #[derive(Default)]
        struct Gate {
            slow_started: bool,
            fast_done: bool,
            release_slow: bool,
            slow_wait_expired: bool,
        }

        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "live_progress");
        let base = dir.to_path_buf();
        let plan = Arc::new(plan_of(vec![
            planned("slow.dat", 0, "00000000000000000000000000000000"),
            planned("fast.dat", 0, "00000000000000000000000000000000"),
        ]));
        let summary = Arc::new(Summary::default());
        let gate = Arc::new((
            std::sync::Mutex::new(Gate::default()),
            std::sync::Condvar::new(),
        ));
        // The fold reports each completion on this channel. The test waits for
        // the signal instead of polling the counter, so it has no timing
        // assumption to violate on a single-core or heavily loaded host.
        let (folded_tx, folded_rx) = std::sync::mpsc::channel::<usize>();
        // One absolute deadline for the whole test. The slow check's release
        // wait and both harness waits measure against it, so on a stuck gate
        // there is one expiry point to read in the failure, not three
        // independent allowances that can race. Each wait's headroom is the
        // time left at that point, not a fresh `GATE_WAIT`: a wait that starts
        // late gets less of the shared budget.
        let deadline = Instant::now() + GATE_WAIT;

        let thread_summary = Arc::clone(&summary);
        let thread_gate = Arc::clone(&gate);
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime
                .block_on(verify_plan_with(
                    &base,
                    None,
                    plan,
                    thread_summary,
                    report::OutputFormat::Text,
                    None,
                    2,
                    Some(folded_tx),
                    move |f: &PlannedFile,
                          _: &anyhow::Result<PathBuf>,
                          _: DigestSource<'_>|
                          -> CheckOutcome {
                        let (lock, cv) = &*thread_gate;
                        let mut state = lock.lock().unwrap();
                        if f.rel == "slow.dat" {
                            state.slow_started = true;
                            cv.notify_all();
                            // The release wait shares the test's deadline: a
                            // release that never comes expires here and is
                            // reported as a failed outcome, so a stuck gate
                            // cannot be folded as a clean pass. It is a hang
                            // guard, not a timing assertion: the wait wakes on
                            // the release notify.
                            while !state.release_slow {
                                match before(deadline) {
                                    Some(left) if !left.is_zero() => {
                                        state = cv.wait_timeout(state, left).unwrap().0;
                                    }
                                    _ => {
                                        state.slow_wait_expired = true;
                                        cv.notify_all();
                                        break;
                                    }
                                }
                            }
                            if state.slow_wait_expired {
                                // Deliberately not `clean()`: an expired
                                // release must move the counters, so the
                                // failure cannot read as a passing check.
                                return CheckOutcome::failed(CheckFailure::TestGateExpired(
                                    "the slow check's gate wait expired before release",
                                ));
                            }
                        } else {
                            state.fast_done = true;
                            cv.notify_all();
                        }
                        CheckOutcome::clean()
                    },
                ))
                .expect("the checks finish")
        });

        // Wait until both tasks have reached their gate: one is held, the
        // other has returned and is ready to be folded. This measures against
        // the shared deadline, which only guards against the suite hanging
        // when a task never arrives; the wait still wakes on the notify, so it
        // is not a timing bound.
        let (lock, cv) = &*gate;
        let state = lock.lock().unwrap();
        let (state, _) = cv
            .wait_timeout_while(state, remaining_or_zero(deadline), |state| {
                !(state.slow_started && state.fast_done)
            })
            .unwrap();
        assert!(
            state.slow_started && state.fast_done,
            "the checks did not reach the live-progress gate before the shared {GATE_WAIT:?} deadline"
        );
        drop(state);

        // The first fold is the finished task. `recv_timeout` parks the test
        // thread until the fold happens and turns a lost fold into a clear
        // failure instead of hanging the suite.
        assert_eq!(
            folded_rx.recv_timeout(remaining_or_zero(deadline)),
            Ok(1),
            "the finished check was not folded before the shared {GATE_WAIT:?} deadline while the slow task was held"
        );
        assert_eq!(
            summary.files_skipped.load(Ordering::Relaxed),
            1,
            "only the finished task is folded so far"
        );
        assert_eq!(
            summary.files_failed.load(Ordering::Relaxed),
            0,
            "a failed fold here means the held check's wait expired instead of waiting"
        );

        let (lock, cv) = &*gate;
        let mut state = lock.lock().unwrap();
        state.release_slow = true;
        cv.notify_all();
        drop(state);

        let joined = thread.join().expect("the check thread finishes");
        let (lock, _) = &*gate;
        let state = lock.lock().unwrap();
        assert!(
            !state.slow_wait_expired,
            "the slow check's wait for release expired at the shared {GATE_WAIT:?} deadline"
        );
        drop(state);
        assert_eq!(
            joined, 0,
            "the slow check reported damage instead of a clean result"
        );
        assert_eq!(summary.files_skipped.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_scanned_mismatch_carries_the_damaged_chunks() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "scanned_md5");
        let base = &*dir;
        std::fs::write(base.join("f.dat"), b"on disk").unwrap();
        // An old mtime the recorded stamp can match exactly, so the reuse
        // guard admits the verdict: the scan's digest and chunk count are
        // the answer. The on-disk bytes hash to neither, so reporting the
        // scan's hex proves the file was not re-read.
        let Some(old) = an_old_stamp() else {
            return;
        };
        girpr_tempdir::test_support::set_mtime(&base.join("f.dat"), old);
        let recorded = std::fs::metadata(base.join("f.dat"))
            .unwrap()
            .modified()
            .unwrap();
        let f = planned_with_chunks("f.dat", 7, "expected", 3);
        let path = util::contained_join(base, &f.rel);
        let actual_hex = "00000000000000000000000000000002";
        let scan = scanned_verdict(actual_hex, vec![true, false, false], 7, recorded);

        let outcome = check_one(
            &f,
            &path,
            DigestSource::Scanned {
                verdict: &scan,
                scanned_at: Some(SystemTime::now()),
            },
        );
        assert!(!outcome.ok);
        assert_eq!(
            outcome.damaged_chunks,
            Some(2),
            "the scan's count is carried once"
        );
        assert!(matches!(
            outcome.failure,
            Some(CheckFailure::Md5 {
                ref actual,
                damaged_chunks: Some(2)
            }) if actual == actual_hex
        ));
    }

    #[test]
    fn an_absent_file_fails_before_the_digest_is_read() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "absent");
        let f = planned("missing.dat", 7, "expected");
        let path = util::contained_join(&dir, &f.rel);

        let absent_scan = verdict("00000000000000000000000000000000", vec![true]);
        for digest in [
            DigestSource::Read,
            DigestSource::Scanned {
                verdict: &absent_scan,
                scanned_at: None,
            },
        ] {
            let outcome = check_one(&f, &path, digest);
            assert!(!outcome.ok);
            assert!(
                matches!(outcome.failure, Some(CheckFailure::Absent)),
                "presence is checked even when the scan has a verdict"
            );
            assert_eq!(outcome.damaged_chunks, None);
        }
    }

    /// An unchanged file is answered from the scan without a second read:
    /// the disk bytes here do not hash to the expected digest, so a clean
    /// result can only come from reusing the scan's. The length gate is not
    /// delegated either — a declared length the stat disagrees with is
    /// damage before any digest is compared.
    #[test]
    fn an_unchanged_scanned_file_is_clean_without_a_second_read() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "scanned_unchanged");
        let base = &*dir;
        let Some(recorded) = aged_file(base, "f.dat", b"on disk") else {
            return;
        };
        let expected = "0123456789abcdef0123456789abcdef";
        let scan = scanned_verdict(expected, vec![true], 7, recorded);
        let digest = DigestSource::Scanned {
            verdict: &scan,
            scanned_at: Some(SystemTime::now()),
        };

        let same_size = planned_with_chunks("f.dat", 7, expected, 1);
        let path = util::contained_join(base, &same_size.rel);
        assert!(
            check_one(&same_size, &path, digest).ok,
            "an unchanged file reuses the scan's digest"
        );

        let changed_length = planned_with_chunks("f.dat", 8, expected, 1);
        let outcome = check_one(&changed_length, &path, digest);
        assert!(!outcome.ok);
        assert!(
            matches!(outcome.failure, Some(CheckFailure::Size(7))),
            "a length change after the scan is still damage"
        );
    }

    /// A same-length change after the scan is not reported clean: the fresh
    /// stat's mtime no longer matches the recorded one, so the candidate
    /// verdict is rejected and the current bytes are hashed — and found
    /// damaged, with the fresh digest named and no chunk count carried.
    #[test]
    fn a_same_length_change_after_the_scan_is_rehashed_and_found_damaged() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "scanned_changed");
        let base = &*dir;
        let good = b"aaaaaaaa";
        let bad = b"bbbbbbbb";
        let Some(recorded) = aged_file(base, "f.dat", good) else {
            return;
        };
        let good_md5 = util::md5::md5_digest(good).to_hex();
        let f = planned_with_chunks("f.dat", 8, &good_md5, 1);
        let scan = scanned_verdict(&good_md5, vec![true], 8, recorded);

        std::fs::write(base.join("f.dat"), bad).unwrap();
        girpr_tempdir::test_support::set_mtime(
            &base.join("f.dat"),
            recorded + Duration::from_secs(24 * 60 * 60),
        );
        let path = util::contained_join(base, &f.rel);
        let outcome = check_one(
            &f,
            &path,
            DigestSource::Scanned {
                verdict: &scan,
                scanned_at: Some(SystemTime::now()),
            },
        );

        assert!(!outcome.ok, "the changed bytes must not read as intact");
        let bad_md5 = util::md5::md5_digest(bad).to_hex();
        assert!(
            matches!(
                outcome.failure,
                Some(CheckFailure::Md5 {
                    ref actual,
                    damaged_chunks: None
                }) if actual == &bad_md5
            ),
            "the fresh digest is reported, not the scan's"
        );
        assert_eq!(outcome.damaged_chunks, None);
    }

    /// A file fixed after a damaged scan verdict is clean: the stale
    /// verdict's recorded mtime no longer matches the stat, so the current
    /// bytes are hashed rather than condemning the repaired file.
    #[test]
    fn a_file_fixed_after_a_damaged_scan_is_clean_on_a_fresh_read() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "scanned_fixed");
        let base = &*dir;
        let good = b"aaaaaaaa";
        let bad = b"bbbbbbbb";
        let Some(recorded) = aged_file(base, "f.dat", bad) else {
            return;
        };
        let good_md5 = util::md5::md5_digest(good).to_hex();
        let f = planned_with_chunks("f.dat", 8, &good_md5, 1);
        let bad_md5 = util::md5::md5_digest(bad).to_hex();
        let scan = scanned_verdict(&bad_md5, vec![false], 8, recorded);

        std::fs::write(base.join("f.dat"), good).unwrap();
        girpr_tempdir::test_support::set_mtime(
            &base.join("f.dat"),
            recorded + Duration::from_secs(24 * 60 * 60),
        );
        let path = util::contained_join(base, &f.rel);
        let outcome = check_one(
            &f,
            &path,
            DigestSource::Scanned {
                verdict: &scan,
                scanned_at: Some(SystemTime::now()),
            },
        );

        assert!(outcome.ok, "the fixed file must not read as damaged");
    }

    /// A file created after an absent scan verdict is checked fresh: the
    /// absent verdict recorded no mtime to match against, so it can never
    /// be reused — the present, intact file is clean on its own bytes.
    #[test]
    fn a_file_created_after_an_absent_scan_verdict_is_checked_fresh() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "scanned_created");
        let base = &*dir;
        let good = b"aaaaaaaa";
        std::fs::write(base.join("f.dat"), good).unwrap();
        let good_md5 = util::md5::md5_digest(good).to_hex();
        let f = planned_with_chunks("f.dat", 8, &good_md5, 1);
        let scan = verdict(&Md5::EMPTY.to_hex(), vec![false]);
        let path = util::contained_join(base, &f.rel);

        let outcome = check_one(
            &f,
            &path,
            DigestSource::Scanned {
                verdict: &scan,
                scanned_at: Some(SystemTime::now()),
            },
        );

        assert!(outcome.ok, "the created file is judged on its own bytes");
    }

    /// The age rule, at the leaf: a verdict whose recorded mtime is too
    /// close to the scan start — or whose report has no scan start at all —
    /// is rehashed even when the mtime still matches, because a rewrite in
    /// the same coarse tick cannot be ruled out. The same file with an
    /// aged scan start is reused and reads clean on the scan's digest.
    #[test]
    fn a_scan_verdict_too_close_to_the_scan_start_is_rehashed() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "scanned_recent");
        let base = &*dir;
        let good = b"aaaaaaaa";
        let bad = b"bbbbbbbb";
        // The disk holds the bad bytes under the recorded mtime: only the
        // verdict claims the good digest. Reuse would report clean.
        let Some(recorded) = aged_file(base, "f.dat", bad) else {
            return;
        };
        let good_md5 = util::md5::md5_digest(good).to_hex();
        let f = planned_with_chunks("f.dat", 8, &good_md5, 1);
        let scan = scanned_verdict(&good_md5, vec![true], 8, recorded);
        let path = util::contained_join(base, &f.rel);
        let bad_md5 = util::md5::md5_digest(bad).to_hex();

        for scanned_at in [
            Some(recorded),
            Some(recorded + Duration::from_secs(1)),
            None,
        ] {
            let outcome = check_one(
                &f,
                &path,
                DigestSource::Scanned {
                    verdict: &scan,
                    scanned_at,
                },
            );
            assert!(
                !outcome.ok,
                "scanned_at={scanned_at:?}: an unaged verdict must be rehashed"
            );
            assert!(
                matches!(
                    outcome.failure,
                    Some(CheckFailure::Md5 {
                        ref actual,
                        damaged_chunks: None
                    }) if actual == &bad_md5
                ),
                "scanned_at={scanned_at:?}: the fresh digest is reported"
            );
        }

        let outcome = check_one(
            &f,
            &path,
            DigestSource::Scanned {
                verdict: &scan,
                scanned_at: Some(SystemTime::now()),
            },
        );
        assert!(
            outcome.ok,
            "an aged scan start admits the verdict unchanged"
        );
    }

    /// A persistent state carrying only the mirrors and markers the test
    /// names, over a dispatcher whose descriptors are built from `bodies`.
    fn persistent_state_with(
        bodies: [(crate::test_support::ManifestKind, &'static str, &[u8]); 3],
        mirrors: Vec<(String, Vec<u8>)>,
        markers: Vec<girpr_persistent_plan::MarkerSet>,
    ) -> PersistentState {
        use girpr_persistent_plan::PersistentPlan;
        PersistentState {
            dispatch: crate::test_support::persistent_dispatch(
                "http://127.0.0.1:1",
                "GenshinImpact",
                bodies,
            ),
            plan: PersistentPlan {
                assets: vec![],
                mirrors,
                markers,
                expected_rels: Arc::from(Vec::new()),
                total_bytes: 0,
            },
            suppression: persistent::Suppression::Proceed,
            status: persistent::PersistentStatus::Listed,
            base_hash_omitted: true,
        }
    }

    /// A mirror replaced by a file one byte past the manifest ceiling is
    /// damage — the verdict a wrong-sized mirror already gets — without the
    /// oversized bytes ever being held whole to reach it. The sparse file
    /// keeps the fixture itself cheap: the read, not the write, is capped.
    #[test]
    fn an_oversized_mirror_is_damage_without_being_read_whole() {
        use crate::test_support::ManifestKind;
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "mirror_over_cap");
        let base = &*dir;
        let rel = "GenshinImpact_Data/Persistent/res_versions_persist";
        let state = persistent_state_with(
            [
                (ManifestKind::Res, "res.ndjson", b""),
                (ManifestKind::Data, "data.ndjson", b""),
                (ManifestKind::Silence, "silence.ndjson", b""),
            ],
            vec![(rel.to_string(), vec![])],
            vec![],
        );
        let target = base.join(rel);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let f = std::fs::File::create(&target).unwrap();
        f.set_len(MAX_MANIFEST_BYTES as u64 + 1).unwrap();
        drop(f);

        let summary = Summary::default();
        let bad = verify_persistent(base, None, "GenshinImpact.exe", &state, &summary);
        assert_eq!(bad, 1, "an over-ceiling mirror is damage");
        assert_eq!(summary.files_failed.load(Ordering::Relaxed), 1);
        assert_eq!(summary.files_skipped.load(Ordering::Relaxed), 0);
    }

    /// A mirror of exactly the manifest ceiling still verifies: the refusal
    /// is for the byte that crosses the line, not the one that reaches it.
    #[test]
    fn a_mirror_at_exactly_the_manifest_ceiling_verifies() {
        use crate::test_support::ManifestKind;
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "mirror_at_cap");
        let base = &*dir;
        let body = vec![0u8; MAX_MANIFEST_BYTES];
        let rel = "GenshinImpact_Data/Persistent/res_versions_persist";
        let state = persistent_state_with(
            [
                (ManifestKind::Res, "res.ndjson", &body),
                (ManifestKind::Data, "data.ndjson", b""),
                (ManifestKind::Silence, "silence.ndjson", b""),
            ],
            vec![(rel.to_string(), vec![])],
            vec![],
        );
        let target = base.join(rel);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let f = std::fs::File::create(&target).unwrap();
        f.set_len(MAX_MANIFEST_BYTES as u64).unwrap();
        drop(f);

        let summary = Summary::default();
        let bad = verify_persistent(base, None, "GenshinImpact.exe", &state, &summary);
        assert_eq!(bad, 0, "a mirror at exactly the ceiling is intact");
        assert_eq!(summary.files_skipped.load(Ordering::Relaxed), 1);
    }

    /// A marker file longer than its expected value is damage, found by
    /// comparing against the value only — the tail past the value is never
    /// read whole. The exact value still verifies clean.
    #[test]
    fn a_marker_longer_than_its_value_is_damage() {
        use crate::test_support::ManifestKind;
        let dir = girpr_tempdir::TempDir::new("girpr_test_check", "marker_longer");
        let base = &*dir;
        let marker = girpr_persistent_plan::MarkerSet {
            path: "GenshinImpact_Data/Persistent/res_revision".to_string(),
            value: "49530578".to_string(),
        };
        let state = persistent_state_with(
            [
                (ManifestKind::Res, "res.ndjson", b""),
                (ManifestKind::Data, "data.ndjson", b""),
                (ManifestKind::Silence, "silence.ndjson", b""),
            ],
            vec![],
            vec![marker.clone()],
        );
        let target = base.join(&marker.path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();

        std::fs::write(&target, b"49530578").unwrap();
        // One cached root serves both verdicts below, so the second pass
        // proves a file replaced between joins through the root is still
        // judged on its current bytes.
        let root = util::PathRoot::new(base).unwrap();
        let summary = Summary::default();
        assert_eq!(
            verify_persistent(base, Some(&root), "GenshinImpact.exe", &state, &summary),
            0,
            "the exact value is intact"
        );

        let mut long = b"49530578".to_vec();
        long.extend(std::iter::repeat_n(b'x', 1 << 20));
        std::fs::write(&target, &long).unwrap();
        let summary = Summary::default();
        assert_eq!(
            verify_persistent(base, Some(&root), "GenshinImpact.exe", &state, &summary),
            1,
            "value plus a long tail is damage, not a prefix match"
        );
        assert_eq!(summary.files_failed.load(Ordering::Relaxed), 1);
    }
}
