//! Per-file repair: skip check, in-place patch, chunk reuse vs download,
//! final MD5 (docs/girpr/repair-chunk-spec.md step 6).
//!
//! Per file, in order:
//! 1. `size + whole-file MD5` match → [`Repaired::Skipped`], 0 bytes touched.
//! 2. Otherwise the file is repaired **in place**: the target is opened
//!    `read+write` and only the bytes that are wrong are written, at the
//!    offsets they belong at. No `.tmp` file, and the peak extra disk is the
//!    file's *growth* rather than its size.
//! 3. `--repair-mode temp` writes the file the other way: `{path}.tmp` is
//!    written (kept, not truncated) and renamed over the target, so the
//!    target file is never modified and the swap is atomic. That is the
//!    property to pick the mode for, and it is also the fallback for a
//!    target that cannot be opened for writing.
//!
//! The in-place path runs scan → stage → patch → verify; the steps are
//! stated on `inplace::attempt_inplace`, the bounded download window is
//! `inplace::window`, and step 5's verify/redo tail is `inplace::verify`.
//!
//! Every byte written lands in a region that was **already wrong at the
//! moment of the write**, and the whole-file MD5 decides whether the file is
//! good.
//!
//! A *downloaded* chunk cannot be hash-gated before it lands: the digest of a
//! decoded stream is only known when the stream ends, and the stream ends
//! after the last byte has been written. What replaces the gate is checkable
//! in the code rather than hopeful:
//!
//! - the in-place path writes only to the chunks the scan found wrong, and to
//!   the ones the whole-file MD5 still finds wrong after a re-do — so the
//!   bytes it lands replace bytes that were already bad;
//! - a downloaded chunk's bytes come from the network, not from the file, so
//!   it consumes no source region: the salvage rule is not *weakened*, it
//!   just loses a candidate when a download fails its digest — the region it
//!   overwrote may have been another chunk's source, and the next scan
//!   re-checks every source, so the cost is a download, never a wrong byte;
//! - the in-place path has **no rollback**, and does not need one: it has no
//!   resume artefact, and the next attempt's scan finds the chunk wrong and
//!   rewrites it. The temp mode is the other way round — it resumes a
//!   per-chunk-MD5-validated prefix, so a chunk that failed its digest is
//!   rolled back to its offset (see `rollback_tmp`);
//! - the temp path is safe by construction: the `.tmp` is promoted only after
//!   the whole-file MD5 passes, and the rollback keeps its *resume* honest;
//! - a staged source's MD5 is still checked before it is staged, so that path
//!   keeps the stronger property it always had.
//!
//! Production dispatches one [`repair_one_file`] unit per planned file through
//! the one bounded window in [`super::jobs`], at most `jobs` units in flight;
//! persistent-asset units share that window. Inside one file, the salvage
//! (ordered) tier and any overlapping layout stay strictly sequential; the
//! staged tier of a disjoint layout overlaps the fetch and zstd decode of up to
//! `chunk_window` download chunks (default `CHUNK_FETCH_WINDOW`), each written
//! at its own offset through its own checked-out handle from a pool so
//! concurrent writes never reach the same range or share a cursor. The temp
//! path keeps its own sequential write order, validating each resumed
//! prefix slice by its chunk MD5 before keeping it.
//!
//! The whole-plan driver in this module (`repair_all`, `file_task` and
//! `join_file_tasks`) is a test seam for the file-task counter and panic
//! contract; production reaches [`repair_one_file`] from the unit executor.

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(test)]
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use anyhow::Result;
#[cfg(test)]
use futures_util::StreamExt;
#[cfg(test)]
use tracing::Instrument;

use crate::repair::scope::ledger::StoppedBy;
#[cfg(test)]
use crate::report::Outcome;
use crate::report::Summary;
use crate::retry::{BackoffPolicy, RetryState, retry_state};
#[cfg(test)]
use crate::sophon::SophonChunk;
use crate::util;
#[cfg(test)]
use girpr_chunk_cost::nonneg;
use girpr_repair_policy::{Mode, RepairMode, resolve_mode};
use girpr_util_io::{
    CopyWithinEnd, PIECE, copy_within_classified, scratch as scratch_buf, zero_bounded,
};

use super::session::Recorder;
#[cfg(test)]
use super::session::{RecorderOutcome, gate_snapshot_for, note_outcome};
use crate::repair::scan::ScanReport;
use girpr_chunk_verify::Verdict;
use girpr_repair_plan::{FileId, LocalChunkMap, PatchCandidate, PlannedFile, RepairPlan};

mod inplace;
mod mode;
mod patch;
mod temp;

/// The execute half's validate-before-download pre-filter verifies
/// patch sources through the executor's own resolution + verification
/// (see `patch::verify_patch_source`); the re-export keeps the `patch`
/// module itself private to this module.
pub(super) use self::patch::verify_patch_source;

use self::inplace::FinalDigestMismatch;

#[cfg(test)]
use self::inplace::trim_is_free;

/// Max attempts per file before it is counted as failed.
const MAX_ATTEMPTS: u32 = 5;

/// Default concurrent downloaded chunks per file, and the `--chunk-window`
/// default. The flag may raise this (bounded to 16) on hosts where overlapping
/// decode and network pay off; leaving it alone keeps HDD behaviour unchanged.
///
/// The bound is per in-flight chunk, not per staged byte: each window task
/// streams straight into its own file handle at the chunk's offset, so no
/// decoded chunk is held in RAM and the extra memory is one decoder's worth
/// per task. Ordering-sensitive layouts (an overlap or the salvage tier) and
/// the temp path never use this window — they keep the single-handle,
/// single-chunk write order their correctness depends on.
pub(crate) const CHUNK_FETCH_WINDOW: usize = 4;

/// Idle connections to keep for a host shared by all file tasks.
///
/// Peak in-flight chunk fetches are `jobs × chunk_window`; the client also
/// serves the API and manifest routes on the same pool. Sizing the idle cap to
/// that peak keeps surplus sockets available instead of closing them after
/// each burst, including when `--chunk-window` raises the per-file width. It
/// does not open connections by itself: the active window is the only thing
/// that decides how many requests are in flight.
pub(super) fn chunk_host_idle_cap(jobs: usize, window: usize) -> usize {
    window
        .saturating_mul(jobs)
        .max(girpr_fetch::hyp::DEFAULT_MAX_IDLE_PER_HOST)
}

/// Total backoff a single file may spend across its whole retry tree.
///
/// Every file attempt can start a fresh five-attempt retry per chunk, so the
/// two loops multiply. One shared allowance, scoped to one file, keeps a
/// permanently failing file in seconds without changing how many attempts it
/// makes or which error survives them. Files run in parallel, so the budget is
/// built per file rather than once for the run.
const FILE_RETRY_SLEEP_BUDGET: Duration = Duration::from_secs(5);

/// The piece size and the reusable scratch/zero block are owned by the shared
/// I/O leaf; both repair writers and their tests name `COPY_BUF` here.
pub(crate) use girpr_util_io::PIECE as COPY_BUF;

/// The widest filesystem timestamp tick the reuse guard accounts for.
///
/// FAT/exFAT record modification times at 2 s; HFS+ and some SMB/NFS servers
/// at 1-2 s. A store that truncates further is outside this margin and is
/// covered by the residual limit documented on [`reusable_verdict`].
const COARSE_MTIME_TICK: Duration = Duration::from_secs(2);

/// Did the recorded mtime predate the scan by more than one coarse tick?
///
/// A rewrite that happens at or after the scan can only present the recorded
/// mtime on a tick-truncating store when its own time falls in the recorded
/// tick. Requiring the scan start to be more than a tick after the recorded
/// mtime rules that out. Missing or backwards timestamps answer `false`, so
/// the caller reads the file again.
///
/// This inference assumes a forward-moving wall clock: a write at or after
/// `scanned_at` stamps a time no earlier than `scanned_at`. A backwards jump
/// can break it; the consequences are described on [`reusable_verdict`].
fn mtime_predates_scan(recorded: SystemTime, scanned_at: Option<SystemTime>) -> bool {
    let Some(scanned_at) = scanned_at else {
        return false;
    };
    scanned_at
        .duration_since(recorded)
        .is_ok_and(|age| age > COARSE_MTIME_TICK)
}

/// Whether a scan verdict still describes the file a fresh stat just saw.
///
/// The one guard shape both verdict consumers share: the repair writers (via
/// [`reusable_verdict`]) and the check-only leaf, which may reuse a scan
/// digest as its answer only while this holds. The caller supplies the stat
/// facts from its own metadata call — regular-file-ness, length and
/// modification time — so each consumer pairs the guard with the stat it
/// already made: the in-place writer's open handle, the temp writer's and
/// the check leaf's path stat. Every stat follows symlinks, which is what
/// the scan's own `modified` stat did, so "regular file" is judged on the
/// followed target everywhere.
///
/// Reuse is deliberately conservative: a non-regular target, a verdict for
/// another chunk layout, a missing recorded mtime, a stat with no
/// modification time, a length difference, any modification-time
/// difference, or a recorded mtime too close to the scan start all mean
/// "read it again". The coarse-timestamp residual and the clock-direction
/// limits are the ones documented on [`reusable_verdict`]; this predicate
/// is where they are applied, so the two consumers cannot drift apart on
/// them.
pub(crate) fn verdict_is_reusable(
    verdict: &Verdict,
    file: &PlannedFile,
    is_file: bool,
    len: u64,
    modified: Option<SystemTime>,
    scanned_at: Option<SystemTime>,
) -> bool {
    if !is_file {
        return false;
    }
    if verdict.dest_ok.len() != file.chunks.len() || verdict.source_ok.len() != file.chunks.len() {
        return false;
    }
    let Some(recorded) = verdict.modified else {
        return false;
    };
    if len != verdict.file_len {
        return false;
    }
    if modified != Some(recorded) {
        return false;
    }
    mtime_predates_scan(recorded, scanned_at)
}

/// The plan-phase verdict for this file, when a cheap stat proves the file the
/// caller is about to write is still the one that was scanned.
///
/// Shared by the in-place and temp paths so the two apply **identical** guard
/// conditions: [`verdict_is_reusable`] states every one of them. The caller
/// supplies the stat — in-place its open handle's `metadata()` (so a path
/// replacement between open and check cannot swap in another file's
/// metadata), temp a path stat of the target (it has no handle at the skip
/// check); both follow symlinks, as the scan's own `modified` stat did. A
/// missing report or a failed stat stops short here, before the predicate is
/// called: every uncertainty costs the read rather than risking a wrong write.
///
/// # The coarse-timestamp limit
///
/// A **coarse** filesystem ([`COARSE_MTIME_TICK`]) can let a rewrite keep the
/// length and land inside the same timestamp tick as the scan, so the
/// recorded and current mtimes are equal and the guard would accept a verdict
/// describing the previous bytes. The evasion window is exactly that: the
/// recorded mtime must share the coarse tick with the post-scan rewrite.
/// [`mtime_predates_scan`] states the age rule that closes the
/// **intact**-verdict gap; only a file whose mtime is within the tick of the
/// scan start pays the extra read.
///
/// What a stale verdict costs depends on what the plan scan found:
///
/// - A verdict that found the file **damaged** cannot make a writer skip,
///   because its digest is not the manifest's. The in-place patch runs with
///   the stale per-chunk answers and its whole-file digest gate catches any
///   wrong byte; temp writes its own verified temp file. The cost is at most
///   one extra verify pass and a redo, never a wrong byte left in the file.
/// - A verdict that found the file **intact** is also the skip check: its
///   digest matches the manifest's, so the writer reports the file skipped
///   without reading or writing it. The age check in [`mtime_predates_scan`]
///   rejects the same-tick rewrite, but it cannot cover every store or writer.
///   The residual is a post-scan rewrite that can still present the recorded
///   mtime even though it is older than the scan:
///
///   - a store that does not advance the mtime on a write at all, where the
///     recorded value is preserved no matter how old it is;
///   - a store whose timestamp granularity is coarser than
///     [`COARSE_MTIME_TICK`], where a scan more than a tick after the recorded
///     mtime can still share the truncated tick with a later rewrite;
///   - a writer that backdates the mtime, for example by restoring the
///     original timestamp after changing the bytes.
///
///   Such a store or writer can still make this run report the file skipped
///   until a later scan sees it. Nothing is ever written from a stale verdict,
///   so this run cannot corrupt the file; it can only fail to repair it.
///
/// # The clock direction
///
/// The age rule assumes the wall clock moves forward between the file's last
/// write, the plan scan, and the writer's check. A backwards jump is not
/// detected. A jump before the scan starts leaves every recorded mtime at or
/// after the earlier scan start; [`mtime_predates_scan`] then answers `false`
/// and each file is read again, the safe direction at the cost of the read. A
/// jump during the scan is per file, because the scan start is one timestamp
/// taken before the files are read: one scanned before the jump recorded a
/// time at or after the scan start and is read again, while one scanned after
/// the jump recorded a lower time and the after-scan caveat above applies.
/// If the jump happens after the scan, a post-scan rewrite can stamp a time
/// earlier than the scan start, so "a later write is at least as new as the
/// scan" no longer holds. Should that rewrite then
/// present the recorded mtime exactly - naturally or because a coarse store
/// truncates it there - the guard can accept a stale intact verdict, with the
/// residual consequence above: skipped until a later scan, never written from
/// the stale verdict.
///
/// Not paying for a second read here is the trade that makes scanning worth it.
fn reusable_verdict<'a>(
    ctx: &'a FileCtx,
    id: FileId,
    file: &PlannedFile,
    stat: std::io::Result<std::fs::Metadata>,
) -> Option<&'a Verdict> {
    let report = ctx.scan.as_deref()?;
    let verdict = report.get(&ctx.plan, id)?;
    let metadata = stat.ok()?;
    verdict_is_reusable(
        verdict,
        file,
        metadata.is_file(),
        metadata.len(),
        metadata.modified().ok(),
        report.scanned_at,
    )
    .then_some(verdict)
}

/// Outcome of one file task.
#[allow(clippy::enum_variant_names)] // variant mirrors Starward parity naming; rename would touch 7 match sites
pub enum Repaired {
    Skipped,
    Repaired(ChunkStats),
    /// `--dry-run`: the file would be repaired, nothing was written.
    DryRun,
    /// A runtime hard stop fired. The file was **not** failed and
    /// **not** repaired, and the work already done for it is kept: under
    /// `--repair-mode temp` the `*.tmp` is left in place and the next run
    /// resumes from it, and in place the chunks that were already correct
    /// stay correct. Either way an aborted run is a smaller run rather than
    /// a broken one. Not counted in any counter.
    Stopped,
}

/// Per-file chunk accounting (logged on success, aggregated into the run).
#[derive(Default, Debug, Clone)]
pub struct ChunkStats {
    pub download_bytes: u64,
    pub chunks_total: u64,
    pub chunks_reused: u64,
    pub chunks_downloaded: u64,
    /// Chunks supplied from the staging store (gate-passed) instead of the
    /// network. They charge no download meter; the fold settles them into
    /// the run's staged atomics.
    pub chunks_staged: u64,
    /// Compressed bytes read from the store for `chunks_staged`.
    pub staged_bytes: u64,
    pub chunks_resumed: u64,
    /// Chunks that were already correct where they belong and were not
    /// written at all. The in-place path's own "kept" count.
    pub chunks_kept: u64,
    /// The bytes this file had written into the install **from sources that
    /// passed their gate**, accumulated across its attempts. `kept_bytes` is
    /// the complement of this figure; see `FileWrites` for why it outlives an
    /// attempt.
    pub settled_writes: u64,
    /// Which path wrote this file.
    pub mode: Mode,
}

/// The bytes one file has had written into the install, across its attempts.
///
/// This is the per-file half of the run's **settled** write figure, and it
/// outlives an attempt: an attempt that wrote a chunk and then failed on the
/// next one leaves those bytes in the install, and the next attempt does not
/// write them again. The per-attempt [`ChunkStats`] is dropped when the
/// attempt fails, so it cannot carry that figure — and `kept_bytes`, which is
/// the complement of this one, over-reported while it was derived from it.
#[derive(Debug, Default, Clone, Copy)]
struct FileWrites {
    /// The bytes written from a source that passed its gate.
    settled: u64,
}

/// Everything the whole-plan test driver needs, grouped so the signature names
/// one phase rather than twelve inputs.
///
/// The whole-plan driver below is a test seam: production dispatches individual
/// files through [`repair_one_file`] from the one bounded unit window.
#[cfg(test)]
pub(crate) struct RepairInputs {
    pub(super) http: reqwest::Client,
    pub(super) game_dir: PathBuf,
    pub(super) root: Option<util::PathRoot>,
    pub(super) plan: Arc<RepairPlan>,
    pub(super) local_map: Arc<LocalChunkMap>,
    /// The staging store the download seam consults, threaded like the
    /// production `UnitInputs` beside `local_map`.
    pub(super) staging: Option<Arc<girpr_staging::StagingStore>>,
    pub(super) scan: Option<Arc<ScanReport>>,
    pub(super) summary: Summary,
    /// Fast-resume recorder. `None` on an unflagged run, so noting an outcome
    /// is a no-op and the loop's behavior is unchanged.
    pub(super) recorder: Option<Recorder>,
    pub(super) jobs: usize,
    /// Concurrent chunk writes inside one file, validated by the CLI.
    pub(super) chunk_window: usize,
    pub(super) dry_run: bool,
    pub(super) output: crate::report::OutputFormat,
    pub(super) repair_mode: RepairMode,
    pub(super) backoff: BackoffPolicy,
}

/// Run the whole-plan test driver, bounded to `jobs` concurrent files.
///
/// Per-file failures are counted, never fatal; the caller decides that a
/// non-zero `files_failed` skips the post-phase.
///
/// `output` rides along rather than being read from a global: the progress
/// ticker this spawns emits records, and a record's plane has to come from the
/// same place the rest of the run's does.
#[cfg(test)]
pub async fn repair_all(inputs: RepairInputs) -> Summary {
    let RepairInputs {
        http,
        game_dir,
        root,
        plan,
        local_map,
        staging,
        scan,
        summary,
        recorder,
        jobs,
        chunk_window,
        dry_run,
        output,
        repair_mode,
        backoff,
    } = inputs;
    let summary = Arc::new(summary);
    let total_files = plan.len();
    // NOTE: these are shared by Arc on purpose. `local_map` holds every local
    // chunk (~10^4 entries) and the plan holds every planned file, so a
    // per-task deep clone once cost ~6GB across ~3k tasks.
    let ctx = Arc::new(FileCtx {
        game_dir,
        root,
        http,
        decoders: Arc::new(girpr_fetch::sophon::DecodePool::new()),
        plan: Arc::clone(&plan),
        local_map,
        staging,
        patch_candidates: Arc::new(std::collections::HashMap::new()),
        patch_slices: Arc::new(std::collections::HashMap::new()),
        disk: None,
        scan,
        summary: summary.clone(),
        job_mem_budget: None,
        recorder,
        dry_run,
        repair_mode,
        backoff,
        chunk_window,
    });
    let progress = crate::report::ProgressGuard::start(Arc::clone(&summary), output);

    // Keep at most `jobs` file tasks alive at once: a task is spawned only when
    // the in-flight window has room, so a large plan does not allocate one task
    // (and one `JoinHandle`) per file before the first chunk is fetched. The
    // window is drained in completion order, so `--fail-fast` sees a failure
    // before the next file starts.
    join_file_tasks(total_files, jobs, &summary, |idx| {
        let ctx = Arc::clone(&ctx);
        file_task(ctx, idx, total_files)
    })
    .await;
    // The phase is over: stop the ticker before the final unwrap, so no tick
    // can read the counters while they are being converted.
    drop(progress);
    // `try_unwrap` often fails: the aborted reporter task may not have dropped
    // its clone yet. Either way `snapshot` reads the live counters.
    Arc::try_unwrap(summary)
        .map(|s| s.snapshot())
        .unwrap_or_else(|a| a.snapshot())
}

/// One file task: repair a planned file and fold its outcome into the run.
///
/// The task body returns `()`, so its failure is a panic or a cancellation and
/// surfaces as a [`tokio::task::JoinError`] in [`join_file_tasks`]; an
/// `anyhow::Error` from the repair itself is counted here, as a failed file.
#[cfg(test)]
async fn file_task(ctx: Arc<FileCtx>, idx: usize, total_files: usize) {
    // Each file task gets a `file{seq,total,task,path}` span so its progress
    // can be grouped in logs; `task` is the tokio async-task id (stable across
    // thread hops), and the `picked up by file task` event records which
    // blocking-pool thread took the file.
    let span = tracing::info_span!(
        "file",
        seq = idx + 1,
        total = total_files,
        task = ?tokio::task::try_id(),
        path = %ctx.plan.files()[idx].rel,
    );
    async move {
        tracing::debug!(thread = ?std::thread::current().id(), "picked up by file task");
        let started = std::time::Instant::now();
        let outcome = repair_one_file(&ctx, idx).await;
        // Fast resume records only whole-file gates that actually passed. A
        // dry run wrote nothing, a stop and a failure verified nothing, and an
        // unflagged run has no recorder at all (a no-op).
        let recorded = match &outcome {
            Ok(Repaired::Skipped) => RecorderOutcome::Skipped,
            Ok(Repaired::Repaired(_)) => RecorderOutcome::Repaired,
            Ok(Repaired::DryRun) => RecorderOutcome::DryRun,
            Ok(Repaired::Stopped) => RecorderOutcome::Stopped,
            Err(_) => RecorderOutcome::Failed,
        };
        // The same gate snapshot the production units take (see jobs): the
        // store re-checks it rather than trusting a later stat.
        let snapshot = match recorded {
            RecorderOutcome::Skipped | RecorderOutcome::Repaired if ctx.recorder.is_some() => {
                gate_snapshot_for(&ctx.game_dir, ctx.root.as_ref(), &ctx.plan.files()[idx].rel)
            }
            _ => None,
        };
        note_outcome(
            ctx.recorder.as_ref(),
            &ctx.plan.files()[idx].rel,
            recorded,
            snapshot,
        );
        // One per-file total, at debug: a chunk line per chunk would drown the
        // log, and the phase's own duration is already on its completion line.
        tracing::debug!(
            file = %ctx.plan.files()[idx].rel,
            duration_ms = crate::phase::millis_between(started, std::time::Instant::now()),
            "file repair finished"
        );
        match outcome {
            Ok(Repaired::Skipped) => {
                ctx.summary.tick_outcome(Outcome::Skipped);
            }
            Ok(Repaired::Repaired(stats)) => {
                // The file is repaired, so its downloaded bytes are the
                // **settled** ones — the bytes of the files that were
                // actually repaired. The live figure already carries
                // them, and it carries the abandoned attempts' bytes
                // too: those crossed the wire, and a budget is about
                // the traffic, not about the install.
                if !ctx.summary.settle_download_bytes(stats.download_bytes) {
                    // The **verified** ceiling bound: the file is
                    // repaired and counted, and the run stops here.
                    // The line is crossed by a whole file, because a
                    // file is the atom the figure is counted in.
                    ctx.summary.stop(StoppedBy::VerifiedDownload);
                    tracing::warn!(
                        limit = ?ctx.summary.max_verified_download_bytes(),
                        have = ctx.summary.download.settled(),
                        "verified-download-bytes ceiling reached -> stopping the run"
                    );
                }
                ctx.summary.tick_outcome(Outcome::Repaired);
                // Which path wrote it. The disk claim of the run is
                // "how many files were written where they lie", and
                // this is the number that says it.
                match stats.mode {
                    Mode::Inplace => {
                        ctx.summary.add_inplace_file();
                    }
                    Mode::Temp => {
                        ctx.summary.add_temp_file();
                    }
                }
                // The bytes that did not have to be written: the file's
                // size minus what was written. The in-place path
                // leaves the correct chunks alone; the temp path
                // rewrites every chunk it does not resume, and a `.tmp`
                // prefix left by an earlier run is kept and counts
                // here.
                //
                // The subtraction is against the file's **settled**
                // writes, accumulated across its attempts: a chunk an
                // abandoned attempt wrote is in the install, so it is
                // not a byte the repair did not have to touch.
                let kept = nonneg(ctx.plan.files()[idx].size).saturating_sub(stats.settled_writes);
                ctx.summary.add_kept_bytes(kept);
                // Staged hits settle into the run's staged atomics exactly
                // like the download figure above, but with no ceiling: a
                // staged byte never entered the download meter.
                ctx.summary
                    .add_staged_hits(stats.chunks_staged, stats.staged_bytes);
            }
            Ok(Repaired::DryRun) | Ok(Repaired::Stopped) => {}
            Err(e) => {
                ctx.summary.tick_outcome(Outcome::Failed);
                tracing::error!("repair failed: {e:#}");
                // `--fail-fast`: the file that failed is honestly
                // counted and the run now stops instead of grinding
                // through hours of retry backoff. No new counter — the
                // fact is already visible as `failed > 0` + exit 3.
                if ctx.summary.fail_fast() {
                    ctx.summary.abort();
                }
            }
        }
    }
    .instrument(span)
    .await
}

// A test-only one-shot signal from the join loop to a file task: it fires the
// instant the join loop observes a panicked task. Production builds have no
// such hook; no timing or ordering of a real repair depends on it.
#[cfg(test)]
std::thread_local! {
    static FILE_PANIC_GATE: std::cell::RefCell<Option<tokio::sync::oneshot::Sender<()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Arm the panic-observation gate for one test. The receiver completes once
/// [`join_file_tasks`] has joined a panicked task (and tripped fail-fast), so
/// a task can wait on that event instead of on a fixed sleep.
#[cfg(test)]
fn arm_file_panic_gate() -> tokio::sync::oneshot::Receiver<()> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    FILE_PANIC_GATE.with(|gate| *gate.borrow_mut() = Some(tx));
    rx
}

/// Spawn and join the file tasks, keeping at most `jobs` of them alive.
///
/// The bounded window and the join's panic recovery belong to the shared
/// `girpr-async-join` leaf; the fail-fast iterator and the failure counting
/// stay here. `spawn` is called with a file index only when the window has
/// room, so a plan of 100k files does not allocate 100k tasks and `JoinHandle`s
/// up front. The window is drained in **completion order**, not spawn order: a
/// failure (or a panic) has to be observed before the next file starts, or
/// `--fail-fast` would keep starting files after the run already knew it had
/// failed.
///
/// A file task returns `()`, so its join's `Err` is a panic or a cancellation —
/// never an `anyhow::Error`. Dropping it would let a panicked file leave
/// `files_failed == 0`: the run would bump `config.ini` and exit `0` with that
/// file unrepaired, which is the launcher-desync failure the post-phase
/// ordering exists to prevent.
#[cfg(test)]
async fn join_file_tasks<F, Fut>(total_files: usize, jobs: usize, summary: &Summary, mut spawn: F)
where
    F: FnMut(usize) -> Fut,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let limit = jobs.max(1);
    // Repair file tasks interleave long synchronous scans/stages/verifies with
    // short awaits on the network stream. Run each whole task on the blocking
    // pool and drive its (Send) future with `Handle::block_on` there: the sync
    // disk work then never occupies a runtime worker, so the runtime can be
    // sized from the host alone without `jobs` file tasks starving timers and
    // network polling. The blocking pool grows on demand and is capped
    // independently of `--jobs`; the network and timer drivers keep running on
    // the runtime while a task is parked in `block_on`. `Handle::block_on` is
    // still called here — the leaf only supplies the blocking-pool entry point
    // and the thread-setup hook, so cancellation/detachment semantics do not
    // change.
    let handle = tokio::runtime::Handle::current();
    // The caller's tracing dispatcher is captured here, at spawn time, and
    // carried onto the pool thread so a file's lines still reach a scoped
    // subscriber (the global one in production needs no carrying). File tasks
    // also record structured diagnostics against this thread; the setup hook
    // adopts that id on the pool thread for the life of the task.
    let dispatcher = tracing::dispatcher::get_default(|d| d.clone());
    let diag_owner = std::thread::current().id();
    // The iterator keeps the `--fail-fast` rule — once a file has failed, no
    // further file is started; the unstarted ones are simply not counted
    // (`done < total` in `PROGRESS`, `failed > 0` in `SUMMARY`). Tasks already
    // in flight are drained in completion order by the shared window.
    let mut next = 0;
    let mut warned = false;
    let indices = std::iter::from_fn(|| {
        if summary.aborted() {
            if !warned && next < total_files {
                warned = true;
                tracing::warn!(
                    remaining = total_files - next,
                    "fail-fast: not starting the remaining files"
                );
            }
            return None;
        }
        if next >= total_files {
            return None;
        }
        let idx = next;
        next += 1;
        Some(idx)
    });
    let wording = girpr_async_join::Wording::new("repair file", girpr_async_join::DEFAULT_FALLBACK);
    let mut tasks = girpr_async_join::join_iter(indices, limit, wording.clone(), move |idx| {
        let handle = handle.clone();
        let dispatcher = dispatcher.clone();
        let fut = spawn(idx);
        let setup = move || {
            let _dispatch = tracing::dispatcher::set_default(&dispatcher);
            let _diag = crate::repair::diagnostics::DiagnosticsOwner::adopt(diag_owner);
            (_dispatch, _diag)
        };
        let result = girpr_async_join::spawn_blocking_with(setup, move || handle.block_on(fut));
        async move { (idx, result.await) }
    });

    while let Some((_idx, result)) = tasks.next().await {
        let (error, panicked) = match result {
            Ok(()) => continue,
            Err(girpr_async_join::JoinOutcome::Failed(e)) => {
                let panicked = e.is_panic();
                (girpr_async_join::join_failure(e, &wording), panicked)
            }
            Err(girpr_async_join::JoinOutcome::Lost { why }) => (
                why.unwrap_or_else(|| "the repair file task did not report".to_string()),
                true,
            ),
        };
        summary.tick_outcome(Outcome::Failed);
        tracing::error!(error = %error, "repair task failed");
        if summary.fail_fast() {
            summary.abort();
        }
        // Test-only: signal a panic the instant the join loop observes it.
        // This runs after `abort()` so a task waiting on the signal sees the
        // flag already set. No production path installs a receiver.
        #[cfg(test)]
        {
            if panicked {
                FILE_PANIC_GATE.with(|gate| {
                    if let Some(tx) = gate.borrow_mut().take() {
                        let _ = tx.send(());
                    }
                });
            }
        }
        // `panicked` is only read by the test gate; keep it used in release
        // builds without changing the failure policy above.
        let _ = panicked;
    }
}

/// Where one candidate's slice bytes live: an already-fetched local
/// file (a bundle temp in the wired run) and the slice's
/// `[offset, offset + length)` window inside it. The executor opens
/// the file read-only; fetching and addressing bundles is the
/// caller's plumbing, this is only the local shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PatchSliceSource {
    pub(super) file: PathBuf,
    pub(super) offset: u64,
    pub(super) length: u64,
}

/// Read-only inputs shared by every file task.
///
/// Clone is cheap: the large inputs are already `Arc`s. It exists so one file
/// can give itself a private retry budget without handing every other file a
/// spend allowance that has already been used.
#[derive(Clone)]
pub(super) struct FileCtx {
    pub(super) game_dir: PathBuf,
    /// The install root resolved once for the whole unit window.
    ///
    /// `None` means the base itself could not be resolved; `repair_one_file`
    /// then falls back to `contained_join`, keeping the per-file refusal and
    /// its message.
    pub(super) root: Option<util::PathRoot>,
    pub(super) http: reqwest::Client,
    /// Decode contexts reused across this run's chunk fetches. The pool grows
    /// to the number of chunks in flight and then stops allocating.
    pub(super) decoders: Arc<girpr_fetch::sophon::DecodePool>,
    pub(super) plan: Arc<RepairPlan>,
    pub(super) local_map: Arc<LocalChunkMap>,
    /// The chunk-staging store, when `--staging-dir` was configured. The
    /// download seam consults it before the network (see `temp::sink`);
    /// `None` on an unconfigured run keeps the seam untouched. Read-only
    /// runs may carry the plan-phase store: no writer reaches the seam
    /// there, so threading it changes nothing.
    pub(super) staging: Option<Arc<girpr_staging::StagingStore>>,
    /// Patch candidates by planned rel, selected in the plan phase.
    /// Empty when no patch build is eligible for this run, which is
    /// the ordinary state until the fetch wiring supplies them: the
    /// dispatch then never fires and every file takes the chunk
    /// writers unchanged.
    pub(super) patch_candidates: Arc<std::collections::HashMap<String, PatchCandidate>>,
    /// Fetched slice sources by planned rel (bundle temp file +
    /// offset + length), beside the candidates they belong to. Empty
    /// beside an empty candidate map; a candidate without a source
    /// falls back in the executor.
    pub(super) patch_slices: Arc<std::collections::HashMap<String, PatchSliceSource>>,
    /// The disk plan's figures for this run, when the plan phase
    /// computed them. The patch executor's temp-space gate reads the
    /// per-file figure from here; `None` skips patching (conservative).
    pub(super) disk: Option<Arc<crate::repair::scope::report::DiskPlan>>,
    /// The plan-phase scan, when `--scan` ran. Shared by every file task.
    pub(super) scan: Option<Arc<ScanReport>>,
    pub(super) summary: Arc<Summary>,
    /// The effective per-job memory budget `J_eff` (S§R6): the cap a repair
    /// rung is compared against. `None` = unlimited.
    pub(super) job_mem_budget: Option<u64>,
    /// Fast-resume recorder, `None` unless a writable session opted in.
    pub(super) recorder: Option<Recorder>,
    pub(super) dry_run: bool,
    /// How each file is repaired.
    pub(super) repair_mode: RepairMode,
    /// Concurrent chunk writes inside this file. Independent of `jobs`.
    pub(super) chunk_window: usize,
    /// Retry wait policy: production uses exponential backoff with jitter,
    /// tests use [`BackoffPolicy::none`] so retries are instant.
    pub(super) backoff: BackoffPolicy,
}

/// The manifest-relative path whose file task panics in tests.
///
/// Only [`repair_one_file`] and the wiring test use it; a real manifest cannot
/// contain it, because it names no file the repair would ever plan.
#[cfg(test)]
const TEST_PANIC_REL: &str = "__girpr_test_panic__";

/// Skip check, then up to [`MAX_ATTEMPTS`] repair attempts with backoff.
pub(super) async fn repair_one_file(ctx: &FileCtx, idx: usize) -> Result<Repaired> {
    // A runtime hard stop already fired: drop out without touching the file.
    // The work already done for it is kept — under `--repair-mode temp` the
    // `*.tmp` stays and the next run resumes from it, in place the chunks
    // that are already right stay right — so an aborted run is a smaller
    // run, not a broken one.
    if ctx.summary.stopped_by() != StoppedBy::None || ctx.summary.aborted() {
        return Ok(Repaired::Stopped);
    }
    // The file's outer retry loop and every chunk retry beneath it share one
    // budget. The per-file clone keeps concurrent files independent, and the
    // shared sleeper still honours `--fail-fast`'s one-attempt cap: with one
    // attempt there is no wait at all to spend.
    let file = &ctx.plan.files()[idx];
    // Every chunk of a `PlannedFile` carries the same `url_prefix` (the plan
    // assigns one prefix to all files from a manifest), so resolve it once for
    // the file rather than once per chunk and per retry. The id's security
    // checks still run for each chunk in `stream_chunk_to`.
    let base = crate::sophon::stream::url_base(file.url_prefix.as_ref())?;
    // A shared reference is `Copy`, so each file attempt can capture it in an
    // `async move` future without moving the Url itself out of the loop.
    let base = &base;
    let file_ctx = FileCtx {
        backoff: ctx.backoff.with_budget(FILE_RETRY_SLEEP_BUDGET),
        ..(*ctx).clone()
    };
    let ctx = &file_ctx;
    // A test-only seam for the wiring, not the helper: the unit test on
    // `join_file_tasks` proves the join loop counts a `JoinError`, but only a
    // panic raised *inside* a real `repair_all` task proves that `repair_all`
    // still calls it. Without this, reverting line 294 to `let _ = h.await`
    // would be invisible to the suite.
    #[cfg(test)]
    if file.rel == TEST_PANIC_REL {
        panic!("injected panic in the file task");
    }
    let joined = util::resolve_rel(&ctx.game_dir, ctx.root.as_ref(), &file.rel);
    let final_path = joined?;
    if let Some(parent) = final_path.parent()
        && !ctx.dry_run
    {
        std::fs::create_dir_all(parent)?;
    }
    tracing::debug!(expect_size = file.size, expect_md5 = %file.md5, chunks = file.chunks.len(), "check start");
    // NOTE(starward-parity): temp-then-atomic-promote. Starward writes
    // `fullPath + ".tmp"` (OpenOrCreate), verifies MD5, then `Move(tmp, final,
    // true)` and `Delete(tmp)` on mismatch — same contract here, including the
    // suffix, so foreign leftovers are swept on the next run.
    // This is the `--repair-mode temp` path, and the way a file is written
    // when its target cannot be opened for writing; the in-place path is the
    // default and never creates a `.tmp`.
    // Starward parity: `ChunkStepBase.DownloadSophonChunkFileAsync`
    // (line 65: `string path_tmp = fullPath + ".tmp";`) in
    // `reference-projects/Starward/src/Starward.GameInstall/Step/ChunkStepBase.cs`
    // @ `ae5fcf9759289d86950ec486cf0daeb9a73616cc`.
    // Append the suffix to the path's `OsString` rather than its `display()`:
    // `display()` is lossy, so a non-UTF-8 install path would name a different
    // temp file than the one intended.
    let mut tmp = final_path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp_path = PathBuf::from(tmp);

    // Patch first, before mode resolution: a candidate file is
    // produced whole from its diff slice through the temp sibling
    // (the in-place writer could never run it, and patching in place
    // is nobody's need), and any refusal falls through to the chunk
    // writers below exactly as an unpatched run. Patching is
    // temp-only by construction: derivation produces candidates only
    // for an explicit `--repair-mode temp` run, and this dispatch
    // re-checks that defensively — `auto` (even where it would resolve
    // to temp for this file), `inplace` and `discard` (which deletes
    // the target first, destroying the patch source) never patch, so
    // a hand-built context with candidates but a non-temp mode takes
    // the chunk writers here, before any temp sibling exists. A dry
    // run never patches (the writers report it), check-only never
    // dispatches this function at all, and a file already correct is
    // left for the writers' skip gate rather than rewritten.
    if !ctx.dry_run
        && ctx.repair_mode == RepairMode::Temp
        && ctx.patch_candidates.contains_key(&file.rel)
        && !patch::target_already_correct(ctx, FileId::new(idx), file, &final_path)
    {
        let mut writes = FileWrites::default();
        match patch::attempt_patch(
            ctx,
            FileId::new(idx),
            file,
            &final_path,
            &tmp_path,
            &mut writes,
        ) {
            patch::PatchOutcome::Applied(stats) => {
                return Ok(Repaired::Repaired(stats));
            }
            patch::PatchOutcome::CeilingStop => {
                return Ok(Repaired::Stopped);
            }
            patch::PatchOutcome::Fallback(reason) => {
                tracing::debug!(file = %file.rel, reason = %reason, "patch executor declined; chunk writers take the file");
            }
        }
    }

    // The mode for this file. `--repair-mode temp` never uses the in-place
    // path; the rest decide from what the target is.
    let mode = resolve_mode(ctx.repair_mode, &final_path);
    // `--fail-fast` caps a file's attempts at one instead of [`MAX_ATTEMPTS`].
    // `docs/girpr/scope-limitations.md` (`--fail-fast`) asks for "the run reaches its SUMMARY in seconds", and it cannot
    // mean that while the *first* file alone spends a whole budget of chunk-fetch
    // backoff plus file-level backoff in pure sleeping before anyone else is
    // spared (one failing chunk per attempt). The flag is an explicit "tell me
    // fast"; a user who wants the full budget does not pass it. Counter semantics
    // are unchanged: a file that fails on its first attempt is still just
    // `files_failed`.
    let max_attempts = if ctx.summary.fail_fast() {
        1
    } else {
        MAX_ATTEMPTS
    };
    // The file's settled writes, accumulated across its attempts (see
    // `FileWrites`).
    let state = AttemptState {
        writes: FileWrites::default(),
        mode,
        inplace: mode == Mode::Inplace,
    };
    let final_path = final_path.as_path();
    let tmp_path = tmp_path.as_path();
    retry_state(
        max_attempts,
        &ctx.backoff,
        state,
        |mut state, attempt| async move {
            loop {
                let outcome = if state.inplace {
                    inplace::attempt_inplace(
                        ctx,
                        FileId::new(idx),
                        file,
                        base,
                        final_path,
                        &mut state.writes,
                    )
                    .await
                } else {
                    temp::attempt_temp(
                        ctx,
                        FileId::new(idx),
                        file,
                        base,
                        tmp_path,
                        final_path,
                        &mut state.writes,
                    )
                    .await
                };
                match outcome {
                    Ok(Inplace::Skipped) => return RetryState::Done(Repaired::Skipped),
                    Ok(Inplace::DryRun) => return RetryState::Done(Repaired::DryRun),
                    Ok(Inplace::Repaired(mut stats)) => {
                        stats.mode = state.mode;
                        stats.settled_writes = state.writes.settled;
                        return RetryState::Done(Repaired::Repaired(stats));
                    }
                    // The target cannot be opened for writing, so this file cannot
                    // be written where it lies. The temp path can: it does not need
                    // write access to the target. The switch is permanent for this
                    // file — an attempt is not spent on it.
                    Ok(Inplace::Unavailable(reason)) => {
                        tracing::warn!(file = %file.rel, reason = %reason, "cannot write the target in place -> writing it through a temp file");
                        state.mode = Mode::Temp;
                        state.inplace = false;
                        continue;
                    }
                    // The ceiling, not the file: this must not be counted as a
                    // failure and must not be retried.
                    Err(_e) if ctx.summary.stopped_by() != StoppedBy::None => {
                        tracing::warn!(file = %file.rel, "byte ceiling reached -> stopped");
                        return RetryState::Done(Repaired::Stopped);
                    }
                    Err(e) => {
                        tracing::warn!(attempt, "attempt failed: {e:#}");
                        // `--fail-fast` cuts the backoff short. Without it, one bad
                        // file spends its whole backoff budget (and each attempt has
                        // its own 5× chunk retry inside `stream_chunk_to`) before the
                        // run even starts on the next file.
                        if ctx.summary.aborted() {
                            return RetryState::Fatal(e);
                        }
                        // A whole-file digest mismatch after every chunk range
                        // was verified is a function of the plan, not of the
                        // network: the next attempt would assemble the same
                        // bytes and fail the same gate. It is terminal by
                        // construction, so it must not spend the file's whole
                        // backoff budget. Transient download and write errors
                        // are ordinary errors here and stay retryable.
                        if e.downcast_ref::<FinalDigestMismatch>().is_some() {
                            return RetryState::Fatal(e);
                        }
                        return RetryState::Retry(state, e);
                    }
                }
            }
        },
    )
    .await
}

/// The state a file's next attempt starts from: its settled writes, the path
/// chosen for it, and whether it is the in-place one.
struct AttemptState {
    writes: FileWrites,
    mode: Mode,
    inplace: bool,
}

/// What one attempt at a file decided.
///
/// Both paths answer in the same vocabulary, so the caller does not have to
/// know which one ran.
enum Inplace {
    /// The file is already correct.
    Skipped,
    /// A dry run: the file would be repaired, nothing was written.
    DryRun,
    /// The file was repaired.
    Repaired(ChunkStats),
    /// This path cannot run for this file; the caller should use the other
    /// one. The reason is for the log, and carries the failure that decided
    /// it — the caller's fallback warning is the user's sight of it.
    Unavailable(String),
}

/// Which write ceiling refused a charge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WriteChargeRefusal {
    /// The live (`--max-write-bytes`) ceiling refused the reservation:
    /// nothing was committed.
    Live,
    /// The verified (`--max-verified-write-bytes`) ceiling was crossed by
    /// the settle. The settle committed — that is how the crossing was
    /// measured — so whether the settled figure stands or is given back
    /// is decided by the caller, on whether any byte landed.
    Verified,
}

/// The write-meter charge for bytes about to land in the install, or
/// that have landed.
///
/// Both write figures are charged on purpose (see [`note_write`]): the
/// live figure is reserved before the bytes land so `--max-write-bytes`
/// bounds the disk under `--jobs N`, and the settled figure is noted
/// after the bytes' source passed its gate so the reported figure stays
/// a function of the input state. [`WriteCharge::reserve`] and
/// [`WriteCharge::settle`] keep those two moments separate, for callers
/// whose bytes land between them; [`WriteCharge::charge`] takes both
/// moments before any byte lands, for a publish that can still be
/// refused whole, and [`WriteCharge::refund`] gives such a charge back.
///
/// A refusal trips the matching hard stop here, whichever moment it
/// refuses. What the refusal *says* is the caller's: each surface names
/// the ceiling in its own words.
pub(super) struct WriteCharge {
    summary: Arc<Summary>,
}

impl WriteCharge {
    pub(super) fn new(summary: Arc<Summary>) -> Self {
        Self { summary }
    }

    /// Reserve `n` live bytes, before they land.
    ///
    /// On refusal nothing is committed and the write hard stop trips, so
    /// no further file is queued behind the ceiling. The caller reports
    /// the refusal.
    pub(super) fn reserve(&self, n: u64) -> Result<(), WriteChargeRefusal> {
        if self.summary.reserve_write_bytes(n) {
            return Ok(());
        }
        self.summary.stop_writes();
        Err(WriteChargeRefusal::Live)
    }

    /// Note `n` settled bytes, for a source that passed its gate.
    ///
    /// The settle commits either way — the caller asked after the bytes
    /// landed, and the reported figure counts them — and a crossing
    /// trips the verified-write hard stop. Whether a committed settle
    /// is given back is the caller's: bytes that landed keep it.
    pub(super) fn settle(&self, n: u64) -> Result<(), WriteChargeRefusal> {
        if self.summary.note_write_bytes(n) {
            return Ok(());
        }
        self.summary.stop(StoppedBy::VerifiedWrite);
        Err(WriteChargeRefusal::Verified)
    }

    /// Charge both figures before any byte lands: reserve, then settle.
    ///
    /// A live refusal commits nothing. A verified refusal gives both
    /// charges back before the stop trips — no byte landed, so neither
    /// figure may keep them — and still trips it.
    pub(super) fn charge(&self, n: u64) -> Result<(), WriteChargeRefusal> {
        self.reserve(n)?;
        // Not `settle`: the give-back below must precede the stop.
        if self.summary.note_write_bytes(n) {
            return Ok(());
        }
        self.refund(n);
        self.summary.stop(StoppedBy::VerifiedWrite);
        Err(WriteChargeRefusal::Verified)
    }

    /// Give a charge back off both figures: the bytes it counted never
    /// landed, so neither figure may keep them. Nothing else moves.
    pub(super) fn refund(&self, n: u64) {
        self.summary.refund_settled_write_bytes(n);
        self.summary.refund_live_write_bytes(n);
    }
}

/// A write that passed its gate.
///
/// The bytes are counted twice, on purpose. The run's **settled** figure is
/// the reported one: the bytes written into the install from sources that
/// passed their gate. The **live** figure that the `--max-write-bytes`
/// ceiling reads is charged separately, by [`reserve_write`], at the moment the
/// bytes land — so the ceiling bounds the disk, and the reported figure stays
/// a function of the input state.
///
/// The streamed download calls this **after** its digest has been checked, so
/// a chunk that never validated contributes nothing to the reported figure.
///
/// The **verified** ceiling (`--max-verified-write-bytes`) is checked here,
/// where the bytes are settled: the figure is only known once the source has
/// passed its gate, so this is the earliest the question can be asked. The
/// bytes are counted either way — the write happened — and the guard trips
/// the stop; this helper only reports the refusal.
fn note_write(ctx: &FileCtx, writes: &mut FileWrites, n: u64) -> Result<()> {
    writes.settled += n;
    // The bytes have landed, so a verified refusal keeps the settle it
    // committed: the caller here only reports it.
    if WriteCharge::new(Arc::clone(&ctx.summary))
        .settle(n)
        .is_err()
    {
        tracing::warn!(
            limit = ?ctx.summary.max_verified_write_bytes(),
            have = ctx.summary.write.settled(),
            "verified-write-bytes ceiling reached -> stopping the run"
        );
        anyhow::bail!("verified-write-bytes ceiling reached");
    }
    Ok(())
}

/// Reserve `n` bytes of disk write against `--max-write-bytes`, or trip the
/// runtime hard stop.
///
/// Reserving **before** the write is what makes the ceiling meaningful: the
/// bytes land in the install as soon as `write_all` returns, so a
/// check-then-write under `--jobs N` would overshoot by up to N-1
/// buffers. On refusal the file is left where it is, and whatever was
/// already correct in it stays correct: the next run re-verifies and
/// continues.
fn reserve_write(ctx: &FileCtx, n: u64) -> Result<()> {
    if WriteCharge::new(Arc::clone(&ctx.summary))
        .reserve(n)
        .is_ok()
    {
        return Ok(());
    }
    tracing::warn!(
        limit = ?ctx.summary.max_write_bytes(),
        have = ctx.summary.write.live(),
        "write-bytes ceiling reached -> stopping the run"
    );
    anyhow::bail!("write-bytes ceiling reached")
}

/// Fold the bytes a fetch really spent into the live download meter.
///
/// The reservation was the manifest's declared size, taken before the fetch
/// so the ceiling holds with jobs in flight. `consumed` is what crossed the
/// wire for this fetch across every attempt: zero when the failure came
/// before any body, the partial count when a body died mid-stream, and the
/// full size for a gated body. Only the part of the reservation that never
/// arrived is refunded, so a failed attempt is charged for the bodies it
/// delivered rather than reported as delivering nothing; repeated partial
/// attempts can also spend more than one reservation, which the positive
/// delta keeps.
///
/// The reservation before the *next* fetch is what normally stops the run,
/// but a body already in flight can push the live figure over the line
/// between two reservations — including on the last fetch of the run. The
/// bytes are already spent, so the stop is tripped here, as soon as the real
/// figure is known. The overrun is bounded by the body that was already in
/// flight: it is the bytes of the piece that crossed the line, not a whole
/// new reservation.
///
/// `context` names that body in the warning ("a body" for a base chunk, "a
/// persistent body" for a hotfix), so each caller's wording is unchanged.
pub(super) fn settle_download_reservation(
    summary: &Summary,
    reserved: u64,
    consumed: u64,
    context: &str,
) {
    use std::cmp::Ordering;

    let delta = match consumed.cmp(&reserved) {
        Ordering::Greater => i64::try_from(consumed - reserved).unwrap_or(i64::MAX),
        Ordering::Less => -i64::try_from(reserved - consumed).unwrap_or(i64::MAX),
        Ordering::Equal => 0,
    };
    summary.adjust_download_bytes(delta);
    if let Some(limit) = summary.max_download_bytes()
        && summary.download.live() > limit
    {
        summary.stop(StoppedBy::Download);
        tracing::warn!(
            limit,
            have = summary.download.live(),
            "download-bytes ceiling crossed by {} already in flight -> stopping the run",
            context
        );
    }
}

/// Write `bytes` at `offset` and settle them.
///
/// The reservation is the caller's: the three write paths reserve at
/// different granularities on purpose (see [`write_at`], [`copy_within`] and
/// [`zero_fill`]), and the ceiling must be charged at exactly the same points.
/// This helper is only the part they share — seek, write, [`note_write`].
fn write_reserved(
    ctx: &FileCtx,
    writes: &mut FileWrites,
    f: &mut File,
    offset: u64,
    bytes: &[u8],
) -> Result<()> {
    f.seek(SeekFrom::Start(offset))?;
    f.write_all(bytes)?;
    note_write(ctx, writes, bytes.len() as u64)
}

/// Write `bytes` at `offset`, reserving the whole slice up front.
fn write_at(
    ctx: &FileCtx,
    writes: &mut FileWrites,
    f: &mut File,
    offset: u64,
    bytes: &[u8],
) -> Result<()> {
    reserve_write(ctx, bytes.len() as u64)?;
    write_reserved(ctx, writes, f, offset, bytes)
}

/// Copy `len` bytes from `src` to `dst` inside the same file.
///
/// The shared leaf reads each piece before it is charged, written and settled,
/// so a source overlapping the destination in the *file* survives its piece's
/// write; when the destination sits above the source and the copy spans
/// several pieces, the leaf walks backwards so no write lands on source bytes
/// that are still unread. This call site keeps the ceiling policy:
/// `reserve_write` before the piece lands and `note_write` after it.
///
/// The ending is the leaf's classification: a source that cannot be read
/// whole comes back as [`CopyWithinEnd::Short`] / [`CopyWithinEnd::Failed`]
/// for the caller's fallback policy, while a write failure or a refused
/// charge/settle stays the `Err` it always was.
fn copy_within(
    ctx: &FileCtx,
    writes: &mut FileWrites,
    f: &mut File,
    scratch: &mut Vec<u8>,
    src: u64,
    dst: u64,
    len: u64,
) -> Result<CopyWithinEnd> {
    if len == 0 {
        return Ok(CopyWithinEnd::Complete);
    }
    let buf = scratch_buf(scratch, PIECE.min(len as usize));
    copy_within_classified(
        f,
        src,
        dst,
        len,
        buf,
        |n| reserve_write(ctx, n),
        |n| note_write(ctx, writes, n),
    )
}

/// Write `len` zeros at `offset`.
///
/// A hole in the chunk coverage is a region no chunk claims, so nothing else
/// would ever write it: without this it would keep the old file's bytes.
///
/// The whole length is reserved once, before the first piece lands; the
/// pieces are then written without touching the ceiling again. The leaf owns
/// the piece loop and the shared zero block; this call site keeps the charge
/// and settle policy.
fn zero_fill(
    ctx: &FileCtx,
    writes: &mut FileWrites,
    out: &mut File,
    offset: u64,
    len: u64,
) -> Result<()> {
    // The zero-fill is a write like any other: it lands in the install and
    // the write ceiling counts it.
    zero_bounded(
        out,
        offset,
        len,
        |n| reserve_write(ctx, n),
        |n| note_write(ctx, writes, n),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::test_support::FixtureRefusal;
    #[cfg(unix)]
    use crate::util::symlink_support::{
        require_symlink, symlink_fixture_decision, try_symlink_dir,
    };

    #[test]
    fn the_idle_pool_cap_tracks_peak_chunk_concurrency_without_changing_it() {
        assert_eq!(
            chunk_host_idle_cap(4, CHUNK_FETCH_WINDOW),
            girpr_fetch::hyp::DEFAULT_MAX_IDLE_PER_HOST,
            "the default job count keeps the historical cap"
        );
        assert_eq!(
            chunk_host_idle_cap(64, CHUNK_FETCH_WINDOW),
            64 * CHUNK_FETCH_WINDOW
        );
        assert_eq!(
            chunk_host_idle_cap(64, 16),
            64 * 16,
            "a raised window raises the idle cap with it"
        );
        assert_eq!(chunk_host_idle_cap(usize::MAX, usize::MAX), usize::MAX);
    }

    /// The resolution table, as a table.
    ///
    /// The mode is decided from what the target **is**, not from what the
    /// repair would like it to be: a path that is not a regular file cannot
    /// be written in place, and the temp path is the one that replaces a
    /// path with a regular file.
    #[test]
    fn the_resolution_table_is_pinned() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_resolve", "table");

        // Not there: the in-place path creates it.
        let missing = dir.join("missing.dat");
        assert_eq!(resolve_mode(RepairMode::Auto, &missing), Mode::Inplace);
        assert_eq!(resolve_mode(RepairMode::Inplace, &missing), Mode::Inplace);

        // An existing regular file: in place.
        let file = dir.join("f.dat");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(resolve_mode(RepairMode::Auto, &file), Mode::Inplace);

        // A directory: not a file we can write into.
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        assert_eq!(resolve_mode(RepairMode::Auto, &sub), Mode::Temp);

        // `--repair-mode temp` never uses the in-place path.
        assert_eq!(resolve_mode(RepairMode::Temp, &file), Mode::Temp);
        assert_eq!(resolve_mode(RepairMode::Temp, &missing), Mode::Temp);
    }

    /// A symlink is not a regular file: the temp path replaces it with one,
    /// which is what a manifest entry means.
    ///
    /// The case needs a symlink, and a host that provably refuses one cannot
    /// confirm the mode, so the case is skipped with the reason rather than
    /// failed — unless `GIRPR_TEST_REQUIRE_SYMLINK` says it must run. Every
    /// other failure is a broken test environment and fails loudly.
    #[cfg(unix)]
    #[test]
    fn a_symlink_resolves_to_the_temp_mode() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_resolve", "symlink");
        let file = dir.join("f.dat");
        std::fs::write(&file, b"x").unwrap();
        let link = dir.join("link.dat");
        if let Err(e) = try_symlink_dir(&file, &link) {
            // The shared decision: a proven host refusal skips the case, and
            // every other failure fails it loudly.
            symlink_fixture_decision(e, require_symlink(), FixtureRefusal::Host);
            return;
        }
        assert_eq!(resolve_mode(RepairMode::Auto, &link), Mode::Temp);
    }

    /// The mode a file was repaired with is carried on its stats, so the run
    /// can count the paths it used.
    #[test]
    fn the_mode_is_part_of_the_file_stats() {
        let mut s = ChunkStats::default();
        assert_eq!(s.mode, Mode::Inplace, "the default is the disk-saving one");
        s.mode = Mode::Temp;
        assert_eq!(s.mode, Mode::Temp);
        assert_ne!(Mode::Inplace, Mode::Temp);
    }

    /// The trim's test: no **reuse candidate** reaches past the target's end.
    ///
    /// The candidates are the plan's **sources** — one per chunk, the first
    /// match for its identity — and not every entry in the local reuse map. The
    /// map's last entry always ends at the old file's end, because the file's
    /// chunks tile it, so with the map's rule the eager trim could never fire
    /// for any file at all.
    #[test]
    fn the_trim_is_free_when_no_reuse_candidate_reaches_past_the_target() {
        let chunk = |offset: i64, size: i64| SophonChunk {
            id: format!("c{offset}"),
            uncompressed_md5: format!("m{offset}"),
            offset,
            compressed_size: size,
            uncompressed_size: size,
            unknown: 0,
            compressed_md5: String::new(),
        };
        let chunks = vec![chunk(0, 10), chunk(10, 10)];
        let file = PlannedFile {
            rel: "f.bin".into(),
            size: 20,
            md5: "m".into(),
            url_prefix: Arc::from(""),
            chunks: chunks.clone(),
        };

        // Both candidates inside the target's end: the tail is dead weight.
        assert!(trim_is_free(&file, &chunks, &[Some(0), Some(10)]));
        // The second one reaches past it: the tail is not dead weight.
        assert!(!trim_is_free(&file, &chunks, &[Some(0), Some(15)]));
        // A source at the far end of the representable offsets is outside the
        // target, so the trim is deferred rather than truncating it.
        assert!(!trim_is_free(
            &file,
            &chunks,
            &[Some(i64::MAX as u64), None]
        ));
        // A chunk with no candidate at all: nothing to lose.
        assert!(trim_is_free(&file, &chunks, &[None, Some(10)]));
        // The test is against the **target's** end, so a bigger target frees it.
        let bigger = PlannedFile {
            size: 40,
            ..file.clone()
        };
        assert!(trim_is_free(&bigger, &chunks, &[Some(0), Some(30)]));
    }

    /// F-8: the seam is reached **through `repair_all`**, not just through
    /// `join_file_tasks`. Reverting `repair_all`'s join loop to a bare
    /// `let _ = handle.await` (or dropping the handles) would leave the panic
    /// invisible: the run would report success with the file unrepaired. This
    /// test fails in exactly that case, because it never calls the join helper
    /// itself.
    #[tokio::test]
    async fn a_panic_inside_a_file_task_fails_the_run() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_panic_wiring", "run");
        let plan = Arc::new(RepairPlan::from_files(
            "1.0",
            vec![PlannedFile {
                rel: TEST_PANIC_REL.into(),
                size: 4,
                md5: String::new(),
                url_prefix: Arc::from(""),
                chunks: Vec::new(),
            }],
        ));
        let summary = repair_all(RepairInputs {
            http: reqwest::Client::new(),
            game_dir: dir.to_path_buf(),
            root: None,
            plan,
            local_map: Arc::new(LocalChunkMap::new()),
            staging: None,
            scan: None,
            summary: Summary::new(),
            recorder: None,
            jobs: 1,
            chunk_window: CHUNK_FETCH_WINDOW,
            dry_run: false,
            output: crate::report::OutputFormat::Text,
            repair_mode: RepairMode::Inplace,
            backoff: BackoffPolicy::none(),
        })
        .await;
        assert_eq!(
            summary.files_failed.load(Ordering::Relaxed),
            1,
            "a panic in the file task must surface as a failed file"
        );
    }

    /// F-1: a panicked file task is a **failed file**, not a silent success.
    ///
    /// The task body returns `()`, so the only `Err` from its join is a panic
    /// or a cancellation. The join loop has to count that error: with
    /// `files_failed == 0` the run would reach the post phase, bump
    /// `config.ini`, and exit `0` with the file unrepaired.
    #[tokio::test]
    async fn a_panicked_file_task_is_counted_as_a_failure() {
        let mut summary = Summary::new();
        summary.set_fail_fast(true);
        let ((), logs) = girpr_log::test_support::logs_of_async(join_file_tasks(
            2,
            2,
            &summary,
            |idx| async move {
                if idx == 1 {
                    panic!("injected file-task panic");
                }
            },
        ))
        .await;
        assert_eq!(
            summary.files_failed.load(Ordering::Relaxed),
            1,
            "the panicked task must be the failed file"
        );
        assert!(summary.aborted(), "fail-fast must trip on the join error");
        assert!(
            logs.contains("the repair file task panicked")
                && logs.contains("injected file-task panic"),
            "the logged failure carries the payload, not a generic label: {logs}"
        );
    }

    /// N-7: the join loop must observe a panic as soon as its task finishes.
    /// Sequential awaiting in spawn order would wait for every earlier (here:
    /// deliberately slower) task first, so under `--fail-fast` the queued
    /// files would keep starting after the run already knew it had failed.
    ///
    /// The earlier task waits on a one-shot signal that the join loop fires
    /// the moment it observes task 1's panic, then samples the abort flag: it
    /// must already be set. With spawn-order awaiting the signal never comes
    /// while task 0 is still running, so the bounded wait fails instead of the
    /// test hanging on a fixed sleep.
    #[tokio::test]
    async fn a_panic_is_observed_before_a_slower_earlier_task() {
        let summary = Arc::new({
            let mut s = Summary::new();
            s.set_fail_fast(true);
            s
        });
        let saw_abort = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let slow_summary = Arc::clone(&summary);
        let slow_saw = Arc::clone(&saw_abort);
        // Task 0 waits on this instead of sleeping a fixed 300 ms: it proceeds
        // only once the join loop has observed task 1's panic.
        let mut panic_rx = Some(arm_file_panic_gate());
        join_file_tasks(2, 2, &summary, move |idx| {
            let slow_summary = Arc::clone(&slow_summary);
            let slow_saw = Arc::clone(&slow_saw);
            let panic_rx = if idx == 0 { panic_rx.take() } else { None };
            async move {
                if let Some(rx) = panic_rx {
                    // A dropped sender (a panicking test) also ends the wait,
                    // so a failure cannot turn into a hang. The timeout turns
                    // a spawn-order regression into a failure rather than a
                    // hang.
                    tokio::time::timeout(std::time::Duration::from_secs(2), rx)
                        .await
                        .expect("the join loop observes the panic before the earlier task finishes")
                        .expect("the panic-observation sender is not dropped early");
                    slow_saw.store(slow_summary.aborted(), Ordering::SeqCst);
                } else {
                    panic!("injected file-task panic");
                }
            }
        })
        .await;
        assert!(
            saw_abort.load(Ordering::SeqCst),
            "the panic must be observed before the slower task finishes"
        );
        assert_eq!(summary.files_failed.load(Ordering::Relaxed), 1);
    }

    /// The driver keeps at most `jobs` file tasks alive.
    ///
    /// A task is spawned only when the in-flight window has room, so a plan of
    /// many files does not allocate one task per file up front. The peak is
    /// sampled where a task is created: `created - finished` can never exceed
    /// the window, because a task that has not finished still occupies a slot.
    #[tokio::test]
    async fn the_file_task_window_is_bounded() {
        use std::sync::atomic::AtomicUsize;

        let summary = Summary::new();
        let created = Arc::new(AtomicUsize::new(0));
        let finished = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let jobs = 3;
        let total = 20;
        let created_task = Arc::clone(&created);
        let finished_task = Arc::clone(&finished);
        let peak_task = Arc::clone(&peak);
        join_file_tasks(total, jobs, &summary, move |_idx| {
            let live = created_task.fetch_add(1, Ordering::SeqCst) + 1
                - finished_task.load(Ordering::SeqCst);
            peak_task.fetch_max(live, Ordering::SeqCst);
            let finished = Arc::clone(&finished_task);
            async move {
                tokio::task::yield_now().await;
                finished.fetch_add(1, Ordering::SeqCst);
            }
        })
        .await;
        assert_eq!(
            created.load(Ordering::SeqCst),
            total,
            "every file must still run"
        );
        assert!(
            peak.load(Ordering::SeqCst) <= jobs,
            "at most {jobs} file tasks may be alive at once, saw {}",
            peak.load(Ordering::SeqCst)
        );
    }

    /// Settling folds the real wire count back in: a short body refunds the
    /// rest of its reservation, an exact body leaves it, and only a live
    /// figure past the limit trips the download stop.
    #[test]
    fn settling_a_download_reservation_folds_the_real_count_and_trips_only_past_the_limit() {
        let mut summary = Summary::new();
        summary.set_download_limit(Some(100));
        assert!(summary.reserve_download_bytes(80));
        settle_download_reservation(&summary, 80, 30, "a body");
        assert_eq!(
            summary.download.live(),
            30,
            "the unarrived part is refunded"
        );
        assert_eq!(summary.stopped_by(), StoppedBy::None);

        let mut summary = Summary::new();
        summary.set_download_limit(Some(100));
        assert!(summary.reserve_download_bytes(100));
        settle_download_reservation(&summary, 100, 100, "a body");
        assert_eq!(summary.download.live(), 100);
        assert_eq!(
            summary.stopped_by(),
            StoppedBy::None,
            "a live figure exactly at the limit is admitted"
        );

        let mut summary = Summary::new();
        summary.set_download_limit(Some(100));
        assert!(summary.reserve_download_bytes(80));
        let logs = crate::repair::test_support::logs_of(|| {
            settle_download_reservation(&summary, 80, 120, "a body");
        });
        assert_eq!(summary.download.live(), 120, "the excess is charged");
        assert_eq!(summary.stopped_by(), StoppedBy::Download);
        assert!(
            logs.contains(
                "download-bytes ceiling crossed by a body already in flight -> stopping the run"
            ),
            "the base-chunk wording is unchanged: {logs}"
        );
    }

    /// The persistent caller keeps its own warning word through the same
    /// settle: the body that crossed the line is named as a persistent body.
    #[test]
    fn settling_a_persistent_reservation_keeps_the_persistent_wording() {
        let mut summary = Summary::new();
        summary.set_download_limit(Some(100));
        assert!(summary.reserve_download_bytes(80));
        let logs = crate::repair::test_support::logs_of(|| {
            settle_download_reservation(&summary, 80, 120, "a persistent body");
        });
        assert_eq!(summary.download.live(), 120);
        assert_eq!(summary.stopped_by(), StoppedBy::Download);
        assert!(
            logs.contains(
                "download-bytes ceiling crossed by a persistent body already in flight -> stopping the run"
            ),
            "the persistent wording is unchanged: {logs}"
        );
    }

    /// Reserve and settle keep their separate moments: a reservation
    /// moves only the live figure, a settle only the settled one, and a
    /// verified refusal leaves the settle it committed — the bytes
    /// landed — while tripping its stop.
    #[test]
    fn a_reserve_and_a_settle_move_only_their_own_write_figure() {
        let mut plain = Summary::new();
        plain.set_verified_write_limit(Some(4));
        let summary = Arc::new(plain);
        let charge = WriteCharge::new(Arc::clone(&summary));

        assert_eq!(charge.reserve(8), Ok(()));
        assert_eq!(summary.write.live(), 8);
        assert_eq!(summary.write.settled(), 0);

        assert_eq!(charge.settle(8), Err(WriteChargeRefusal::Verified));
        assert_eq!(
            summary.write.settled(),
            8,
            "a settle after landing keeps the bytes it counted"
        );
        assert_eq!(summary.write.live(), 8);
        assert_eq!(summary.stopped_by(), StoppedBy::VerifiedWrite);
    }

    /// A refused reservation commits nothing on either figure and trips
    /// the write stop, so no later file queues behind the ceiling.
    #[test]
    fn a_refused_reservation_commits_nothing_and_trips_the_write_stop() {
        let mut plain = Summary::new();
        plain.set_write_limit(Some(4));
        let summary = Arc::new(plain);
        let charge = WriteCharge::new(Arc::clone(&summary));

        assert_eq!(charge.reserve(8), Err(WriteChargeRefusal::Live));
        assert_eq!(summary.write.live(), 0);
        assert_eq!(summary.write.settled(), 0);
        assert_eq!(summary.stopped_by(), StoppedBy::Write);
    }

    /// A charge taken before any byte lands commits both figures; a
    /// verified refusal of one gives both back and trips its stop, and
    /// a live refusal never commits either.
    #[test]
    fn a_verified_refusal_of_a_prelanding_charge_gives_both_figures_back() {
        let mut plain = Summary::new();
        plain.set_verified_write_limit(Some(0));
        let summary = Arc::new(plain);
        let charge = WriteCharge::new(Arc::clone(&summary));

        assert_eq!(charge.charge(8), Err(WriteChargeRefusal::Verified));
        assert_eq!(summary.write.live(), 0, "the live charge is given back");
        assert_eq!(summary.write.settled(), 0);
        assert_eq!(summary.stopped_by(), StoppedBy::VerifiedWrite);

        let mut plain = Summary::new();
        plain.set_write_limit(Some(0));
        let summary = Arc::new(plain);
        let charge = WriteCharge::new(Arc::clone(&summary));
        assert_eq!(charge.charge(8), Err(WriteChargeRefusal::Live));
        assert_eq!(summary.write.live(), 0);
        assert_eq!(summary.write.settled(), 0);
        assert_eq!(summary.stopped_by(), StoppedBy::Write);
    }

    /// A committed pre-landing charge is given back whole by `refund`:
    /// both write figures, and nothing else — the download meters are
    /// not the refund's. A charge at the ceiling boundary stands.
    #[test]
    fn a_committed_charge_refunds_both_figures_and_nothing_else() {
        let mut plain = Summary::new();
        plain.set_write_limit(Some(8));
        plain.set_verified_write_limit(Some(8));
        let summary = Arc::new(plain);
        let charge = WriteCharge::new(Arc::clone(&summary));

        assert_eq!(charge.charge(8), Ok(()));
        assert_eq!(summary.write.live(), 8);
        assert_eq!(summary.write.settled(), 8);
        assert_eq!(summary.stopped_by(), StoppedBy::None);

        charge.refund(8);
        assert_eq!(summary.write.live(), 0);
        assert_eq!(summary.write.settled(), 0);
        assert_eq!(summary.download.live(), 0);
        assert_eq!(summary.download.settled(), 0);
        assert_eq!(summary.stopped_by(), StoppedBy::None);
    }
}
