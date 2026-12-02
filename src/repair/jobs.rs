//! The one fused unit window: persistent assets first, then base files.
//!
//! Today's two bounded passes (the persistent full-file pass and the base
//! repair loop) each own a window, a counter fold and a progress ticker. This
//! module puts both kinds of work in **one** flat, bounded list so a disk-bound
//! verify on one unit overlaps a network-bound download on another while the
//! peak concurrency stays at `--jobs`. The writers themselves are unchanged:
//! [`super::file::repair_one_file`] and [`super::persistent_exec::download_one`]
//! are already complete verify → repair → reverify units.
//!
//! The plan half, the single-writer lock, the pre-unit setup and the commit
//! barrier (post → config.ini) all stay outside this window. With `jobs = 1`
//! the flat order reproduces today's sequential passes exactly: every
//! persistent asset, then every base file.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use anyhow::Error;
use futures_util::StreamExt;
use girpr_chunk_cost::nonneg;
use girpr_persistent_plan::PersistentAsset;
use girpr_repair_plan::{LocalChunkMap, RepairPlan};
use tracing::Instrument;

use super::diagnostics::DiagnosticsOwner;
use super::file::{self, ChunkStats, FileCtx, Repaired};
use super::install_run_limits;
use super::persistent::PersistentState;
use super::persistent_exec::{self, AssetOutcome};
use super::scan::ScanReport;
use super::session::{Recorder, RecorderOutcome, note_outcome};
use crate::config::RunCtx;
use crate::phase::PhaseTimer;
use crate::report::{OutputFormat, ProgressGuard, StoppedBy, Summary};
use crate::retry::BackoffPolicy;
use crate::util;

/// One item in the flat, bounded window.
#[derive(Clone, Copy)]
pub(super) enum Unit {
    /// A base file, by index into the fast-resume-filtered plan.
    GameFile(usize),
    /// A hotfix asset, by index into the persistent plan's deduped assets.
    PersistentAsset(usize),
    /// The mirror + marker block. Check mode only; routed by the check-fusion
    /// commit, which also replaces the sequential `verify_persistent`.
    #[allow(dead_code)]
    PersistentBlock,
}

/// What the window is for. Check-only still takes its old path in this commit;
/// the variant is defined here so the executor already has the right shape.
#[allow(dead_code)] // Purpose::Check is constructed by the check-fusion commit.
#[derive(Clone, Copy)]
pub(super) enum Purpose {
    Repair,
    Check,
}

/// The per-unit figures a fold needs. A persistent asset has no per-file chunk
/// tally: `download_one` has already charged its own download/write meters and
/// file counters before returning.
#[derive(Default)]
pub(super) struct UnitStats {
    pub(super) chunk: Option<ChunkStats>,
}

/// What one unit reported back to the fold.
pub(super) enum UnitOutcome {
    Skipped,
    Repaired(UnitStats),
    DryRun,
    Stopped,
    Failed(Error),
}

/// Everything one unit needs, built once per run.
///
/// `file` is the same shared [`FileCtx`] `repair_all` builds: the large inputs
/// (plan, local map, scan) are `Arc`s, so a task takes a reference bump rather
/// than a deep clone. The persistent inputs ride alongside it.
pub(super) struct UnitCtx {
    file: Arc<FileCtx>,
    http: reqwest::Client,
    game_dir: PathBuf,
    /// Re-read by the check-only `PersistentBlock` unit in a later commit.
    #[allow(dead_code)]
    exe_file_name: String,
    /// Used to decide whether the persistent `SUMMARY` group applies at all.
    persistent: Option<Arc<PersistentState>>,
    assets: Arc<[PersistentAsset]>,
    summary: Arc<Summary>,
    backoff: BackoffPolicy,
    dry_run: bool,
    output: OutputFormat,
    jobs: usize,
}

/// The plan-half values the executor needs, handed over unchanged.
pub(super) struct UnitInputs {
    pub(super) http: reqwest::Client,
    pub(super) game_dir: PathBuf,
    pub(super) root: Option<util::PathRoot>,
    pub(super) filtered_plan: Arc<RepairPlan>,
    pub(super) local_map: Arc<LocalChunkMap>,
    pub(super) scan: Option<Arc<ScanReport>>,
    pub(super) exe_file_name: String,
    pub(super) persistent: Option<Arc<PersistentState>>,
    pub(super) recorder: Option<Recorder>,
}

/// Persistent outcomes, folded from the units themselves rather than from a
/// mid-run snapshot of the global counters. With interleaved units the global
/// `files_repaired`/`files_failed` figures belong to both kinds and cannot be
/// attributed to either.
#[derive(Default)]
struct Tallies {
    persistent_repaired: u64,
    persistent_failed: u64,
}

/// Drive one flat window of units and return an **owned** `Summary`.
///
/// The run's ceilings are installed here and nowhere else, before any unit
/// starts; one `ProgressGuard` owns the one ticker and is dropped before the
/// final snapshot. Counter folds happen as units complete so the ticker sees
/// them live. A failed unit is counted, never fatal; fail-fast stops new units
/// from starting, and a task that never reported (`JoinOutcome::Failed` or
/// `JoinOutcome::Lost`) counts as one more failed file.
pub(super) async fn run_units(
    ctx: &RunCtx,
    inputs: UnitInputs,
    units: Vec<Unit>,
    purpose: Purpose,
    mut summary: Summary,
) -> Summary {
    // The one ceiling install. Setting the same values twice was harmless, but
    // it made the persistent pass's snapshot point load-bearing; a fused fold
    // has exactly one install, before the first unit.
    install_run_limits(ctx, &mut summary);
    tracing::info!(
        mode = ctx.repair_mode.as_str(),
        ram_budget = ?ctx.ram_budget(),
        "repair mode"
    );
    let timer = PhaseTimer::start("repair");

    // Persistent prerequisites are a real barrier before any hotfix byte. A
    // dry run only lists the work: it skips the prerequisite writes and each
    // persistent unit stops before its own request (see `dispatch_unit`).
    let mut prereq_failed = false;
    let mut units = units;
    if inputs.persistent.is_some()
        && !ctx.dry_run
        && matches!(purpose, Purpose::Repair)
        && let Err(e) = persistent_exec::prerequisites(&inputs.game_dir, &inputs.exe_file_name)
    {
        tracing::error!(
            error = %format!("{e:#}"),
            "persistent prerequisites failed; no hotfix was attempted"
        );
        summary.files_failed.fetch_add(1, Ordering::Relaxed);
        summary.flags.persistent_repaired = Some(0);
        summary.flags.persistent_failed = Some(1);
        prereq_failed = true;
        // The base files are still repairable; only the hotfix bytes are
        // withheld. This is what the old sequential passes did.
        units.retain(|u| !matches!(u, Unit::PersistentAsset(_)));
    }

    let summary = Arc::new(summary);
    let file_ctx = Arc::new(FileCtx {
        game_dir: inputs.game_dir.clone(),
        root: inputs.root,
        http: inputs.http.clone(),
        decoders: Arc::new(girpr_fetch::sophon::DecodePool::new()),
        plan: Arc::clone(&inputs.filtered_plan),
        local_map: inputs.local_map,
        scan: inputs.scan,
        summary: Arc::clone(&summary),
        recorder: inputs.recorder,
        dry_run: ctx.dry_run,
        repair_mode: ctx.repair_mode,
        backoff: ctx.backoff.clone(),
        chunk_window: ctx.chunk_window,
    });
    let assets: Arc<[PersistentAsset]> = inputs
        .persistent
        .as_deref()
        .map(|state| state.plan.assets.to_vec().into())
        .unwrap_or_default();
    let unit_ctx = Arc::new(UnitCtx {
        file: file_ctx,
        http: inputs.http,
        game_dir: inputs.game_dir,
        exe_file_name: inputs.exe_file_name,
        persistent: inputs.persistent,
        assets,
        summary: Arc::clone(&summary),
        backoff: ctx.backoff.clone(),
        dry_run: ctx.dry_run,
        output: ctx.output,
        jobs: ctx.jobs,
    });
    // The one ticker for this whole window, started here and dropped before
    // the final snapshot. Its plane comes from the same context as the run.
    let progress = ProgressGuard::start(Arc::clone(&summary), unit_ctx.output);
    let units: Arc<[Unit]> = units.into();

    let handle = tokio::runtime::Handle::current();
    // The dispatcher and the diagnostics owner are captured on the calling
    // thread and adopted onto the blocking pool. Without the latter, a
    // diagnostics test loses `plan_scan_reused` and the salvage direction
    // recorded inside a file unit.
    let dispatcher = tracing::dispatcher::get_default(|d| d.clone());
    let diag_owner = std::thread::current().id();
    let wording = girpr_async_join::Wording::new("repair unit", girpr_async_join::DEFAULT_FALLBACK);

    // Lazy index iterator: `--fail-fast` stops new units before they are
    // spawned, so the in-flight window is drained but not refilled.
    let total = units.len();
    let mut next = 0;
    let mut warned = false;
    let indices = std::iter::from_fn(|| {
        if summary.aborted() {
            if !warned && next < total {
                warned = true;
                tracing::warn!(
                    remaining = total - next,
                    "fail-fast: not starting the remaining units"
                );
            }
            return None;
        }
        if next >= total {
            return None;
        }
        let idx = next;
        next += 1;
        Some(idx)
    });

    let task_units = Arc::clone(&units);
    let task_ctx = Arc::clone(&unit_ctx);
    let mut tasks =
        girpr_async_join::join_iter(indices, unit_ctx.jobs.max(1), wording.clone(), move |idx| {
            let ctx = Arc::clone(&task_ctx);
            let handle = handle.clone();
            let dispatcher = dispatcher.clone();
            let unit = task_units[idx];
            let fut = dispatch_unit(ctx, purpose, unit);
            let setup = move || {
                let _dispatch = tracing::dispatcher::set_default(&dispatcher);
                let _diag = DiagnosticsOwner::adopt(diag_owner);
                (_dispatch, _diag)
            };
            let result = girpr_async_join::spawn_blocking_with(setup, move || handle.block_on(fut));
            async move { (idx, result.await) }
        });

    let mut tallies = Tallies::default();
    while let Some((idx, result)) = tasks.next().await {
        match result {
            Ok(outcome) => fold(&units[idx], &outcome, &unit_ctx, &summary, &mut tallies),
            // A blocking task can fail (panic/cancel) without reporting. The
            // leaf gives us its recovered payload; first-wins `stop()` and the
            // live counter fold stay the same as for an ordinary unit error.
            Err(girpr_async_join::JoinOutcome::Failed(e)) => {
                summary.files_failed.fetch_add(1, Ordering::Relaxed);
                tracing::error!(
                    error = %girpr_async_join::join_failure(e, &wording),
                    "repair task failed"
                );
                if summary.fail_fast() {
                    summary.abort();
                }
            }
            Err(girpr_async_join::JoinOutcome::Lost { why }) => {
                summary.files_failed.fetch_add(1, Ordering::Relaxed);
                let why = why.unwrap_or_else(|| "the repair unit did not report".to_string());
                tracing::error!(error = %why, "repair task did not report");
                if summary.fail_fast() {
                    summary.abort();
                }
            }
        }
    }

    // The phase is over: the lazy iterator still borrows the shared summary,
    // so release the drained window before converting it back to an owned one.
    drop(tasks);
    // Stop the one ticker before the final unwrap, so no tick can read the
    // counters while they are being converted.
    drop(progress);
    timer.finish();
    let mut summary = Arc::try_unwrap(summary).unwrap_or_else(|a| a.snapshot());
    if !prereq_failed && unit_ctx.persistent.is_some() {
        // Fold the persistent group from the persistent outcomes only. A dry
        // run's units all report `DryRun`, so it keeps the plan's measured 0/0.
        summary.flags.persistent_repaired = Some(tallies.persistent_repaired);
        summary.flags.persistent_failed = Some(tallies.persistent_failed);
    }
    summary
}

/// Run one unit to its own verify → repair → reverify conclusion.
///
/// The leaf writers are deliberately untouched: a unit is coarse enough that
/// the structural write invariant (write only into regions already wrong, no
/// resize before salvage, promote only after the final MD5) stays inside them.
async fn dispatch_unit(ctx: Arc<UnitCtx>, purpose: Purpose, unit: Unit) -> UnitOutcome {
    match (purpose, unit) {
        (Purpose::Repair, Unit::GameFile(idx)) => {
            // The same per-file span and one-line duration `file_task` used to
            // carry: logs group a file's lines, and the completion line is an
            // operator-visible contract.
            let rel = ctx.file.plan.files()[idx].rel.clone();
            let span = tracing::info_span!(
                "file",
                seq = idx + 1,
                total = ctx.file.plan.len(),
                task = ?tokio::task::try_id(),
                path = %rel,
            );
            let outcome = async {
                tracing::debug!(thread = ?std::thread::current().id(), "picked up by file task");
                let started = std::time::Instant::now();
                let outcome = file::repair_one_file(&ctx.file, idx).await;
                tracing::debug!(
                    file = %rel,
                    duration_ms = crate::phase::millis_between(started, std::time::Instant::now()),
                    "file repair finished"
                );
                outcome
            }
            .instrument(span)
            .await;
            // Fast resume records only whole-file gates that actually passed,
            // exactly as `file_task` did: a dry run, a stop and a failure
            // verify nothing and an unflagged run has no recorder (a no-op).
            let recorded = match &outcome {
                Ok(Repaired::Skipped) => RecorderOutcome::Skipped,
                Ok(Repaired::Repaired(_)) => RecorderOutcome::Repaired,
                Ok(Repaired::DryRun) => RecorderOutcome::DryRun,
                Ok(Repaired::Stopped) => RecorderOutcome::Stopped,
                Err(_) => RecorderOutcome::Failed,
            };
            note_outcome(ctx.file.recorder.as_ref(), &rel, recorded);
            match outcome {
                Ok(Repaired::Skipped) => UnitOutcome::Skipped,
                Ok(Repaired::Repaired(stats)) => {
                    UnitOutcome::Repaired(UnitStats { chunk: Some(stats) })
                }
                Ok(Repaired::DryRun) => UnitOutcome::DryRun,
                Ok(Repaired::Stopped) => UnitOutcome::Stopped,
                Err(e) => UnitOutcome::Failed(e),
            }
        }
        (Purpose::Repair, Unit::PersistentAsset(idx)) => {
            let asset = &ctx.assets[idx];
            if ctx.dry_run {
                // Read-only: list the work, spend no byte, touch no tree. This
                // is the per-unit form of the old pass's early read-only gate.
                tracing::info!(
                    path = %asset.rel,
                    bytes = asset.size,
                    "would repair persistent file"
                );
                return UnitOutcome::DryRun;
            }
            let outcome = persistent_exec::download_one(
                &ctx.backoff,
                &ctx.http,
                &ctx.game_dir,
                asset,
                &ctx.summary,
            )
            .await;
            match outcome {
                AssetOutcome::Skipped => {
                    note_outcome(
                        ctx.file.recorder.as_ref(),
                        &asset.rel,
                        RecorderOutcome::Skipped,
                    );
                    UnitOutcome::Skipped
                }
                AssetOutcome::Repaired => {
                    note_outcome(
                        ctx.file.recorder.as_ref(),
                        &asset.rel,
                        RecorderOutcome::Repaired,
                    );
                    // No per-file stats: `download_one` already folded the
                    // download bytes and the file counters itself.
                    UnitOutcome::Repaired(UnitStats::default())
                }
                AssetOutcome::Stopped => UnitOutcome::Stopped,
                // `download_one` already counted the failed file and armed
                // fail-fast; this outcome only feeds the persistent tally.
                AssetOutcome::Failed => {
                    UnitOutcome::Failed(anyhow::anyhow!("persistent asset {} failed", asset.rel))
                }
            }
        }
        // Repair publishes the marker block in the post phase, after every
        // unit and the commit barrier; it is not a unit here.
        (Purpose::Repair, Unit::PersistentBlock) => {
            unreachable!("PersistentBlock is a check-only unit")
        }
        // Check-only keeps its old path in this commit. The check-fusion commit
        // routes it here and adds the ordered CHECK-fail emission.
        (Purpose::Check, _) => unreachable!("Purpose::Check is not routed until check fusion"),
    }
}

/// Fold one reported outcome into the shared counters as soon as it completes.
///
/// Counters move here (not in a post-pass over sorted results) so the one
/// ticker's `done` tracks the window live. A base file's byte figures are
/// settled exactly as `file_task` settled them; a persistent asset's byte and
/// file counters were charged inside `download_one`, so only the persistent
/// tallies move here.
fn fold(
    unit: &Unit,
    outcome: &UnitOutcome,
    ctx: &UnitCtx,
    summary: &Summary,
    tallies: &mut Tallies,
) {
    match (unit, outcome) {
        (Unit::GameFile(_), UnitOutcome::Skipped) => {
            summary.files_skipped.fetch_add(1, Ordering::Relaxed);
        }
        (Unit::GameFile(idx), UnitOutcome::Repaired(UnitStats { chunk: Some(stats) })) => {
            // The file is repaired, so its downloaded bytes are the settled
            // ones. The live figure already carries abandoned attempts' bytes.
            if !summary.settle_download_bytes(stats.download_bytes) {
                summary.stop(StoppedBy::VerifiedDownload);
                tracing::warn!(
                    limit = ?summary.max_verified_download_bytes(),
                    have = summary.download.settled(),
                    "verified-download-bytes ceiling reached -> stopping the run"
                );
            }
            summary.files_repaired.fetch_add(1, Ordering::Relaxed);
            match stats.mode {
                girpr_repair_policy::Mode::Inplace => {
                    summary.files_inplace.fetch_add(1, Ordering::Relaxed);
                }
                girpr_repair_policy::Mode::Temp => {
                    summary.files_temp.fetch_add(1, Ordering::Relaxed);
                }
            }
            let kept =
                nonneg(ctx.file.plan.files()[*idx].size).saturating_sub(stats.settled_writes);
            summary.kept_bytes.fetch_add(kept, Ordering::Relaxed);
        }
        (Unit::GameFile(_), UnitOutcome::DryRun | UnitOutcome::Stopped) => {}
        (Unit::GameFile(_), UnitOutcome::Failed(e)) => {
            summary.files_failed.fetch_add(1, Ordering::Relaxed);
            tracing::error!("repair failed: {e:#}");
            if summary.fail_fast() {
                summary.abort();
            }
        }
        // `download_one` already moved `files_skipped` for an intact target.
        (Unit::PersistentAsset(_), UnitOutcome::Skipped) => {}
        (Unit::PersistentAsset(_), UnitOutcome::Repaired(_)) => {
            tallies.persistent_repaired += 1;
        }
        // `download_one` already moved `files_failed` and armed fail-fast.
        (Unit::PersistentAsset(_), UnitOutcome::Failed(_)) => {
            tallies.persistent_failed += 1;
        }
        (Unit::PersistentAsset(_), UnitOutcome::DryRun | UnitOutcome::Stopped) => {}
        // Check units are folded by the check-fusion commit.
        _ => {}
    }
}
