//! Structured, in-process repair diagnostics.
//!
//! The per-file repair decides things the stdout `SUMMARY` does not carry:
//! which direction the banded tier wrote in, how many
//! chunks that direction retained, whether the eager trim ran, and which
//! chunk tier (staged or banded) each file was dispatched to. Today those
//! decisions are visible only as
//! `tracing` lines, so a test that needs them spawns the binary and parses its
//! log file.
//!
//! This module records the same decisions as plain values while the repair
//! runs. Records are attributed to the thread that started the unit window,
//! not to the thread that happens to poll a file task: file tasks run on the
//! blocking pool, so a task carries its origin's thread id onto the pool
//! thread while it runs. Only the test seam reads the record; a shipped run
//! writes to it and never looks at it, so no output byte, exit code, log line
//! or CLI flag changes. Nextest runs one test per process, so a `take` after a
//! run sees exactly that run's decisions. Under plain `cargo test` the records
//! are keyed by originating thread instead, and libtest gives each test a fresh
//! thread, so the two runners have the same property by different means (a
//! second repair on the *same* thread without an intervening `take` would
//! merge records under either; the in-process test harness takes before a
//! run for exactly that reason). A record its thread never took is not kept
//! forever: the owning thread's registration removes it as that thread
//! exits, so dead threads cannot accumulate stale records in the map.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::thread::ThreadId;

/// The structured decisions of one in-process repair run.
///
/// Every field is a plain value so a test can assert on the decision itself
/// instead of on the prose a logger rendered for it. `None` means the run
/// never made that decision (the staged tier has no salvage direction, and a
/// run that repaired no file in place has no in-place chunk accounting).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RepairDiagnostics {
    /// The direction the banded planner chose. The staged tier records
    /// none.
    pub ascending: Option<bool>,
    /// Retained chunks, and the number they were retained out of. Set
    /// together with [`Self::ascending`] by the banded tier's shared
    /// `record_order`.
    ///
    /// `salvaged` is the planner's retained count — the bad chunks whose
    /// disposition is not a download, every one of which has a
    /// scan-verified source fitting the usable file length. The denominator
    /// depends on the budget: over a nonzero cap `salvaged_of` is the
    /// *sourceful* bad-chunk count under that same predicate, while at
    /// budget 0 (`Banded(0)`) it is every bad chunk considered — the former
    /// Ordered tier's denominator, pinned by the `banded_b0` tests. Both are
    /// the plan-time figures, before any runtime downgrade to a download.
    pub salvaged: Option<u64>,
    pub salvaged_of: Option<u64>,
    /// The chunk accounting the `repaired in place` line carries.
    pub chunks_total: Option<u64>,
    pub chunks_kept: Option<u64>,
    pub chunks_reused: Option<u64>,
    pub chunks_downloaded: Option<u64>,
    /// The guarded plan-scan verdict was reused in the in-place writer.
    pub plan_scan_reused: bool,
    /// Files dispatched to the chunk **Staged** tier. Counted once per file
    /// at tier dispatch in the in-place attempt — before the RAM pool wait,
    /// so a cancelled wait still counts and a retry counts again: an
    /// attempt-level count, not a success count. Test seam only; no
    /// `SUMMARY` key.
    pub chunk_staged_files: u64,
    /// Files dispatched to the chunk **Banded** tier (payload over a nonzero
    /// per-job cap, or any payload at a zero cap — `Some(0)` dispatches
    /// `Banded(0)`). Same counting point and semantics as
    /// [`Self::chunk_staged_files`]. Test seam only; no `SUMMARY` key.
    pub chunk_banded_files: u64,
    /// Bands started across banded attempts (see
    /// [`Self::chunk_banded_files`] for the attempt-level counting rule).
    /// Test seam only; no `SUMMARY` key.
    pub chunk_banded_bands: u64,
    /// Bytes read whole and hash-gated in a banded attempt's precapture pass
    /// (before any write), summed over the chunks that captured
    /// successfully. Test seam only; no `SUMMARY` key.
    pub chunk_banded_precaptured_bytes: u64,
    /// The eager dead-tail trim ran.
    pub dead_tail_trimmed: bool,
    /// The trim was deferred because a reuse candidate reaches past the end.
    pub trim_deferred: bool,
    /// An unexpected I/O failure on a reuse read — the temp path's reuse
    /// slice (open, seek, read, or a short source), the in-place writer's
    /// staged capture, or a banded-tier live in-file copy whose source could
    /// not be read whole at write time — fell back to a download. The
    /// expected MD5 mismatch is deliberately not counted: it is the ordinary
    /// "candidate did not verify" outcome, not a failure worth surfacing.
    pub reuse_io_fallbacks: u64,
    /// A chunk inside the temp file's at-open resume prefix failed its
    /// per-chunk MD5 re-validation, so the temp path fell through to the
    /// same-file salvage / download for that chunk. Distinct from
    /// `reuse_io_fallbacks`: a salvage MD5 mismatch counts in neither
    /// counter, and a resume-prefix mismatch counts only here. Temp mode
    /// only; the in-place path has no resume prefix to validate.
    pub resume_md5_fallbacks: u64,
    /// A unit outcome reached the repair fold in a combination the dispatch
    /// never produces, so no counter moved for it. Unreachable with the
    /// current dispatch; counted (and logged, and asserted against in debug
    /// builds) so a future dispatch change cannot fold silently again.
    pub unhandled_fold_outcomes: u64,
    /// Pre-stage population failures: a blob the best-effort pre-stage pass
    /// could not fetch. The unit window's network fallback is the backstop,
    /// so these never change the exit; they are counted so a flaky origin
    /// during population is visible to a test rather than only in the log.
    /// A download-ceiling stop is not one: the ceiling bound the pass, it
    /// did not fail a blob.
    pub staging_populate_failures: u64,
    /// Staged blobs the consume seam gated out (decode or digest failure)
    /// and unlinked before falling back to the network. The file still
    /// verifies over the wire; the count says the store handed the seam a
    /// blob it had to throw away.
    pub staged_corrupt_fallbacks: u64,
    /// Files the patch executor produced from a diff slice and promoted
    /// through the whole-file gate. Internal-only, staging precedent: no
    /// `SUMMARY` key in v1.
    pub patch_applied: u64,
    /// Patch attempts a gate refused (mode, estimate, source or slice
    /// digest, disk figures, applier refusal) that fell back to the
    /// chunk writers. A write-ceiling stop is not one — it is not a
    /// fallback — and neither is a file with no candidate at all.
    pub patch_fallbacks: u64,
}

/// Records by originating thread. Keyed by thread rather than held in TLS
/// because a file task records from a blocking-pool thread (see
/// [`DiagnosticsOwner`]).
static RECORDS: OnceLock<Mutex<HashMap<ThreadId, RepairDiagnostics>>> = OnceLock::new();

fn records() -> &'static Mutex<HashMap<ThreadId, RepairDiagnostics>> {
    RECORDS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The registration of one thread as a record owner.
///
/// Its `Drop` runs as the thread exits (TLS destructor) and removes that
/// thread's record, had it never been taken: a thread that recorded and
/// died cannot leave its entry behind to accumulate in the map.
/// The map is a plain static, so this touches no TLS and is safe during
/// teardown.
struct OwnerRegistration(ThreadId);

impl Drop for OwnerRegistration {
    fn drop(&mut self) {
        let mut map = records().lock().unwrap_or_else(|e| e.into_inner());
        map.remove(&self.0);
    }
}

thread_local! {
    /// The id records from this thread are attributed to.
    static OWNER: OwnerRegistration = OwnerRegistration(std::thread::current().id());
    /// Override set on a pool thread while it runs a moved file task.
    static ADOPTED: Cell<Option<ThreadId>> = const { Cell::new(None) };
}

fn owner() -> ThreadId {
    // `try_with`, not `with`, throughout the seam's TLS access: a record
    // made (or a guard dropped) while this thread's TLS is already being
    // torn down must attribute to the current thread by id, not panic.
    if let Ok(Some(id)) = ADOPTED.try_with(|a| a.get()) {
        return id;
    }
    OWNER
        .try_with(|owner| owner.0)
        .unwrap_or_else(|_| std::thread::current().id())
}

fn with_record<R>(f: impl FnOnce(&mut RepairDiagnostics) -> R) -> R {
    let key = owner();
    let mut map = records().lock().unwrap_or_else(|e| e.into_inner());
    f(map.entry(key).or_default())
}

/// Attribute the current thread's diagnostics to `owner` while this guard is
/// alive. A file task moved to the blocking pool adopts the thread that
/// started the unit window, so a `take` on that thread sees its decisions.
pub(crate) struct DiagnosticsOwner(Option<ThreadId>);

impl DiagnosticsOwner {
    pub(crate) fn adopt(owner: ThreadId) -> Self {
        // Adopting from a thread whose TLS is already gone has nothing to
        // override; the guard then restores nothing on drop.
        Self(ADOPTED.try_with(|a| a.replace(Some(owner))).unwrap_or(None))
    }
}

impl Drop for DiagnosticsOwner {
    fn drop(&mut self) {
        // A guard dropped during thread-local teardown (its owning thread
        // is exiting, its TLS statics already destroyed in some order) must
        // not panic: `try_with` simply finds nothing left to restore.
        let _ = ADOPTED.try_with(|a| a.set(self.0));
    }
}

/// Drain the originating thread's record, leaving a fresh one behind.
pub(crate) fn take() -> RepairDiagnostics {
    let key = owner();
    let mut map = records().lock().unwrap_or_else(|e| e.into_inner());
    map.remove(&key).unwrap_or_default()
}

/// Record the write direction and retained figures from the banded
/// planner — shared by the over-cap and budget-0 banded paths (see
/// [`RepairDiagnostics::salvaged`] for what the numbers mean at each budget).
pub(crate) fn record_order(ascending: bool, salvaged: u64, of: u64) {
    with_record(|d| {
        d.ascending = Some(ascending);
        d.salvaged = Some(salvaged);
        d.salvaged_of = Some(of);
    });
}

/// Record the in-place writer's chunk accounting.
pub(crate) fn record_chunk_stats(stats: &super::file::ChunkStats) {
    with_record(|d| {
        d.chunks_total = Some(stats.chunks_total);
        d.chunks_kept = Some(stats.chunks_kept);
        d.chunks_reused = Some(stats.chunks_reused);
        d.chunks_downloaded = Some(stats.chunks_downloaded);
    });
}

/// Record that the guarded plan-scan verdict was reused.
pub(crate) fn record_plan_scan_reused() {
    with_record(|d| d.plan_scan_reused = true);
}

/// Record one file dispatched to the chunk Staged tier (attempt-level:
/// counted at tier dispatch, before the pool wait).
pub(crate) fn record_chunk_staged_file() {
    with_record(|d| d.chunk_staged_files += 1);
}

/// Record one file dispatched to the chunk Banded tier (attempt-level:
/// counted at tier dispatch, before the pool wait).
pub(crate) fn record_chunk_banded_file() {
    with_record(|d| d.chunk_banded_files += 1);
}

/// Record one band started by the banded executor.
pub(crate) fn record_banded_band() {
    with_record(|d| d.chunk_banded_bands += 1);
}

/// Record bytes captured whole and hash-gated by a precapture pass.
pub(crate) fn record_banded_precaptured_bytes(n: u64) {
    with_record(|d| d.chunk_banded_precaptured_bytes += n);
}

/// Record that the eager dead-tail trim ran.
pub(crate) fn record_dead_tail_trimmed() {
    with_record(|d| d.dead_tail_trimmed = true);
}

/// Record that the trim was deferred to the end.
pub(crate) fn record_trim_deferred() {
    with_record(|d| d.trim_deferred = true);
}

/// Record an unexpected reuse-path I/O failure that fell back to a download.
pub(crate) fn record_reuse_io_fallback() {
    with_record(|d| d.reuse_io_fallbacks += 1);
}

/// Record one resume-prefix chunk whose MD5 re-validation failed and fell
/// through to salvage / download. Mirrors [`record_reuse_io_fallback`] but
/// stays distinct: a salvage slice MD5 mismatch is counted in neither.
pub(crate) fn record_resume_md5_fallback() {
    with_record(|d| d.resume_md5_fallbacks += 1);
}

/// Record a unit outcome the repair fold had no arm for.
pub(crate) fn record_unhandled_fold_outcome() {
    with_record(|d| d.unhandled_fold_outcomes += 1);
}

/// Record one pre-stage population failure (best-effort: the unit window
/// falls back to the network for the same blob).
pub(crate) fn record_staging_populate_failure() {
    with_record(|d| d.staging_populate_failures += 1);
}

/// Record one staged blob the consume seam gated out and unlinked before
/// falling back to the network.
pub(crate) fn record_staged_corrupt_fallback() {
    with_record(|d| d.staged_corrupt_fallbacks += 1);
}

/// Record one file the patch executor produced and promoted.
pub(crate) fn record_patch_applied() {
    with_record(|d| d.patch_applied += 1);
}

/// Record one patch attempt a gate refused into chunk fallback.
pub(crate) fn record_patch_fallback() {
    with_record(|d| d.patch_fallbacks += 1);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `take` drains this thread's record: a second take sees a fresh one,
    /// so a run's taken figures cannot leak into the next take.
    #[test]
    fn take_drains_the_callers_record() {
        let _ = take();
        record_reuse_io_fallback();
        assert_eq!(take().reuse_io_fallbacks, 1);
        assert_eq!(take().reuse_io_fallbacks, 0);
    }

    /// A thread that records and exits without a `take` leaves no stale
    /// entry behind: its registration is swept as the thread exits.
    #[test]
    fn a_record_is_swept_when_its_thread_exits() {
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            record_reuse_io_fallback();
            let _ = tx.send(std::thread::current().id());
        });
        let gone = rx.recv().expect("the spawned thread reports its id");
        handle.join().expect("the spawned thread exits cleanly");
        let map = records().lock().unwrap_or_else(|e| e.into_inner());
        assert!(
            !map.contains_key(&gone),
            "the exited thread's unattended record was swept"
        );
    }

    /// A [`DiagnosticsOwner`] guard dropped by TLS teardown itself must not
    /// panic: the thread exits cleanly however its TLS statics are ordered.
    #[test]
    fn an_owner_guard_dropped_at_thread_teardown_does_not_panic() {
        thread_local! {
            static GUARD: std::cell::RefCell<Option<DiagnosticsOwner>> =
                const { std::cell::RefCell::new(None) };
        }
        let handle = std::thread::spawn(move || {
            GUARD.with(|slot| {
                *slot.borrow_mut() = Some(DiagnosticsOwner::adopt(std::thread::current().id()));
            });
        });
        handle
            .join()
            .expect("dropping the guard during TLS teardown must not panic");
    }
}
