//! The one fused unit window: persistent assets first, then base files.
//!
//! This module puts both kinds of work in **one** flat, bounded list so a disk-bound
//! verify on one unit overlaps a network-bound download on another while the
//! peak concurrency stays at `--jobs`. The writers themselves are unchanged:
//! [`super::file::repair_one_file`] and [`super::persistent_exec::download_one`]
//! are already complete verify → repair → reverify units.
//!
//! The plan half, the single-writer lock, the pre-unit setup and the commit
//! barrier (post → config.ini) all stay outside this window. With `jobs = 1`
//! the flat order is sequential: every persistent asset, then every base file.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use anyhow::Error;
use futures_util::StreamExt;
use girpr_chunk_cost::nonneg;
use girpr_persistent_plan::PersistentAsset;
use girpr_repair_plan::{FileId, LocalChunkMap, RepairPlan};
use tracing::Instrument;

use super::diagnostics::{DiagnosticsOwner, record_unhandled_fold_outcome};
use super::file::{self, ChunkStats, FileCtx, Repaired};
use super::install_run_limits;
use super::persistent::PersistentState;
use super::persistent_exec::{self, AssetOutcome};
use super::phases::check::{self, CheckOutcome, DigestSource};
use super::scan::ScanReport;
use super::session::{Recorder, RecorderOutcome, gate_snapshot_for, note_outcome};
use crate::config::{RunCtx, RunFailure};
use crate::phase::PhaseTimer;
use crate::report::{Outcome, OutputFormat, ProgressGuard, StoppedBy, Summary};
use crate::retry::BackoffPolicy;
use crate::util;

/// One item in the flat, bounded window.
#[derive(Clone, Copy)]
pub(super) enum Unit {
    /// A base file, by index into the fast-resume-filtered plan.
    GameFile(usize),
    /// A hotfix asset, by index into the persistent plan's deduped assets.
    PersistentAsset(usize),
    /// The mirror + marker block. Check mode only: one synchronous unit that
    /// calls the unchanged `check::verify_persistent` whole.
    PersistentBlock,
}

/// What the window is for.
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

/// What one check unit reports to the fold.
///
/// A base file carries its whole verdict so counters can move on completion
/// while the `CHECK fail` line waits for plan order. The persistent block is
/// deliberately one unit: `verify_persistent` emits its own warnings and folds
/// its own counters synchronously, so only its bad count crosses back here.
enum CheckUnitOutcome {
    GameFile(usize, CheckOutcome),
    PersistentBlock(u64),
}

/// Everything one unit needs, built once per run.
///
/// `file` is the one shared [`FileCtx`] built for the window: the large inputs
/// (plan, local map, scan) are `Arc`s, so a task takes a reference bump rather
/// than a deep clone. The persistent inputs ride alongside it.
pub(super) struct UnitCtx {
    file: Arc<FileCtx>,
    http: reqwest::Client,
    game_dir: PathBuf,
    /// Re-read by the check-only `PersistentBlock` unit (the base hash marker
    /// is checked against the same source publish would use).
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
/// One `ProgressGuard` owns the one ticker for either purpose and is dropped
/// before the final snapshot. Counter folds happen as units complete so the
/// ticker sees them live; check warnings wait for unit input order.
///
/// Repair installs the run's ceilings exactly once, counts a failed unit
/// without making it fatal, and stops starting new units on fail-fast. Check
/// installs no ceiling (its ceiling is a plan-phase preflight) and treats a
/// task that panicked or never reported as fatal: the file was never shown to
/// be bad, so a broken verifier is a run failure (exit 3), never damage.
pub(super) async fn run_units(
    ctx: &RunCtx,
    inputs: UnitInputs,
    units: Vec<Unit>,
    purpose: Purpose,
    mut summary: Summary,
) -> Result<Summary, RunFailure> {
    let timer = PhaseTimer::start(match purpose {
        Purpose::Check => "check",
        Purpose::Repair => "repair",
    });
    let mut prereq_failed = false;
    let mut units = units;
    // Ticks moved before the window (a fast-resume session's verified files).
    // No unit will be dispatched for them, but they are still part of the
    // all-in budget, so the window's total includes them.
    let pre_counted = summary.done();

    if matches!(purpose, Purpose::Repair) {
        // The one ceiling install, before the first unit, so every unit byte is
        // subject to the same live limits and hard-stop markers. Check-only
        // installs none: its ceiling is a plan-phase preflight, and adding these
        // here would drift the conditional SUMMARY keys of a verify-only run.
        install_run_limits(ctx, &mut summary);
        tracing::info!(
            mode = ctx.repair_mode.as_str(),
            ram_budget = ?ctx.ram_budget(),
            "repair mode"
        );

        // Persistent prerequisites are a real barrier before any hotfix byte. A
        // dry run only lists the work: it skips the prerequisite writes and each
        // persistent unit stops before its own request (see `dispatch_unit`).
        if inputs.persistent.is_some()
            && !ctx.dry_run
            && let Err(e) = persistent_exec::prerequisites(&inputs.game_dir, &inputs.exe_file_name)
        {
            tracing::error!(
                error = %format!("{e:#}"),
                "persistent prerequisites failed; no hotfix was attempted"
            );
            summary.tick_outcome(Outcome::Failed);
            summary.flags.persistent_repaired = Some(0);
            summary.flags.persistent_failed = Some(1);
            prereq_failed = true;
            // The base files are still repairable; only the hotfix bytes are
            // withheld.
            units.retain(|u| !matches!(u, Unit::PersistentAsset(_)));
        }
    }

    // The all-in budget comes from the units this window will actually run,
    // plus any ticks already moved before it. A base file and a persistent
    // asset are one tick each; the check-only persistent block is one unit
    // whose `planned_check_ticks()` verdicts all share the global counters.
    // A failed prerequisite is itself one explicit tick, replacing the old
    // hidden `max(1, …)` floor. This is the same figure `SUMMARY` reports;
    // `plan_file_count` still carries the base-only figure for `plan_files=`.
    let mut tick_budget = pre_counted;
    for unit in &units {
        tick_budget += match unit {
            Unit::GameFile(_) | Unit::PersistentAsset(_) => 1,
            Unit::PersistentBlock => inputs
                .persistent
                .as_deref()
                .map_or(1, PersistentState::planned_check_ticks)
                as u64,
        };
    }
    if prereq_failed {
        tick_budget += 1;
    }
    summary.total = tick_budget;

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
    let wording = girpr_async_join::Wording::new(
        match purpose {
            Purpose::Check => "check unit",
            Purpose::Repair => "repair unit",
        },
        girpr_async_join::DEFAULT_FALLBACK,
    );

    let mut tallies = Tallies::default();
    // The check-only persistent block's bad count, carried out of the check
    // arm so it can be folded into the persistent counters below. Zero when
    // there is no block (or no persistent tier at all).
    let mut check_block_bad = 0u64;
    let outcome: Result<(), RunFailure> = match purpose {
        Purpose::Repair => {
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
            let mut tasks = girpr_async_join::join_iter(
                indices,
                unit_ctx.jobs.max(1),
                wording.clone(),
                move |idx| {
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
                    let result =
                        girpr_async_join::spawn_blocking_with(setup, move || handle.block_on(fut));
                    async move { (idx, result.await) }
                },
            );

            while let Some((idx, result)) = tasks.next().await {
                match result {
                    Ok(outcome) => fold(&units[idx], &outcome, &unit_ctx, &summary, &mut tallies),
                    // A blocking task can fail (panic/cancel) without reporting.
                    // The leaf gives us its recovered payload; first-wins `stop()`
                    // and the live counter fold stay the same as for an ordinary
                    // unit error.
                    Err(girpr_async_join::JoinOutcome::Failed(e)) => {
                        summary.tick_outcome(Outcome::Failed);
                        if matches!(units[idx], Unit::PersistentAsset(_)) {
                            tallies.persistent_failed += 1;
                        }
                        tracing::error!(
                            error = %girpr_async_join::join_failure(e, &wording),
                            "repair task failed"
                        );
                        if summary.fail_fast() {
                            summary.abort();
                        }
                    }
                    Err(girpr_async_join::JoinOutcome::Lost { why }) => {
                        summary.tick_outcome(Outcome::Failed);
                        if matches!(units[idx], Unit::PersistentAsset(_)) {
                            tallies.persistent_failed += 1;
                        }
                        let why =
                            why.unwrap_or_else(|| "the repair unit did not report".to_string());
                        tracing::error!(error = %why, "repair task did not report");
                        if summary.fail_fast() {
                            summary.abort();
                        }
                    }
                }
            }
            // The lazy iterator still borrows the shared summary; release the
            // drained window before converting it back to an owned one.
            drop(tasks);
            Ok(())
        }
        Purpose::Check => {
            // Base files form one bounded window. The persistent block is the
            // last unit and is deliberately synchronous: `verify_persistent`
            // emits its own warnings and folds its own counters, so its lines
            // land after the base fold in unit input order.
            let base: Vec<usize> = (0..units.len())
                .filter(|&i| matches!(units[i], Unit::GameFile(_)))
                .collect();
            let has_block = units.iter().any(|u| matches!(u, Unit::PersistentBlock));

            let task_units = Arc::clone(&units);
            let task_ctx = Arc::clone(&unit_ctx);
            let mut checks = girpr_async_join::join_iter(
                base,
                unit_ctx.jobs.max(1),
                wording.clone(),
                move |unit_idx| {
                    let ctx = Arc::clone(&task_ctx);
                    let unit = task_units[unit_idx];
                    async move {
                        // The check leaf only reads and returns a verdict; every
                        // `CHECK fail` line is emitted by the ordered fold on
                        // this thread, so no scoped dispatcher is needed.
                        let result =
                            tokio::task::spawn_blocking(move || dispatch_check_unit(&ctx, unit))
                                .await;
                        (unit_idx, result)
                    }
                },
            );

            let mut outcomes: Vec<(usize, CheckOutcome)> =
                Vec::with_capacity(unit_ctx.file.plan.len());
            while let Some((_unit_idx, result)) = checks.next().await {
                match result {
                    Ok(CheckUnitOutcome::GameFile(idx, verdict)) => {
                        // Counters move on completion for the live ticker; the
                        // warning waits for the ordered pass below.
                        check::record_check(&summary, &verdict);
                        outcomes.push((idx, verdict));
                    }
                    Ok(CheckUnitOutcome::PersistentBlock(_)) => {
                        unreachable!("the persistent block is not a windowed unit")
                    }
                    Err(girpr_async_join::JoinOutcome::Failed(e)) => {
                        // A panicked or cancelled verifier is a bug, not a
                        // damage verdict. Exit 3; the file was never shown bad.
                        // The payload is recovered through the leaf, like the
                        // repair arm: a verifier that panicked with a reason
                        // surfaces that reason in the fatal error.
                        return Err(RunFailure::write(anyhow::anyhow!(
                            "check task failed: {}",
                            girpr_async_join::join_failure(e, &wording)
                        )));
                    }
                    Err(girpr_async_join::JoinOutcome::Lost { why }) => {
                        // The leaf recovered the payload when a future never
                        // reported; the same fatal class applies.
                        let why =
                            why.unwrap_or_else(|| "the check task did not report".to_string());
                        return Err(RunFailure::write(anyhow::anyhow!(
                            "check task failed: {why}"
                        )));
                    }
                }
            }
            drop(checks);

            // Counters were folded live; warnings are emitted in unit input
            // order (plan index, then the block), never completion order.
            outcomes.sort_by_key(|(idx, _)| *idx);
            let mut bad = 0u64;
            let mut damaged_chunks = 0u64;
            for (idx, verdict) in &outcomes {
                let f = &unit_ctx.file.plan.files()[*idx];
                if !verdict.ok {
                    bad += 1;
                    damaged_chunks += verdict.damaged_chunks.unwrap_or(0);
                    check::report_check_failure(f, verdict);
                }
            }
            // Publish after the fold: measured zero differs from never ran. The
            // emitted `damaged_chunks=` key is still the plan-phase scan's.
            summary.publish_check_damaged_chunks(damaged_chunks);
            tracing::info!(
                phase = % "check",
                duration_ms = timer.elapsed_ms(),
                "check-only: total={} bad={} damaged_chunks={}",
                unit_ctx.file.plan.len(),
                bad,
                damaged_chunks
            );

            if has_block {
                let CheckUnitOutcome::PersistentBlock(block_bad) =
                    dispatch_check_unit(&unit_ctx, Unit::PersistentBlock)
                else {
                    unreachable!("the block only reports a bad count")
                };
                // `verify_persistent` already folded each bad item into
                // `files_failed`; adding its count keeps this check's own tally
                // whole, and the caller reads the same figure to pick exit 4.
                bad += block_bad;
                check_block_bad = block_bad;
            }
            debug_assert_eq!(
                bad,
                summary.files_failed.load(Ordering::Relaxed),
                "the base + block tally is the summary's failed count"
            );
            Ok(())
        }
    };

    // Stop the one ticker before the final unwrap, so no tick can read the
    // counters while they are being converted.
    drop(progress);
    match purpose {
        Purpose::Repair => timer.finish(),
        Purpose::Check => timer.disarm(),
    }
    let mut summary = Arc::try_unwrap(summary).unwrap_or_else(|a| a.snapshot());
    if matches!(purpose, Purpose::Repair) && !prereq_failed && unit_ctx.persistent.is_some() {
        // Fold the persistent group from the persistent outcomes only. A dry
        // run's units all report `DryRun`, so it keeps the plan's measured 0/0.
        summary.flags.persistent_repaired = Some(tallies.persistent_repaired);
        summary.flags.persistent_failed = Some(tallies.persistent_failed);
    }
    if matches!(purpose, Purpose::Check) && unit_ctx.persistent.is_some() {
        // The block's bad count is the check-mode persistent failure count
        // (assets, mirrors and markers alike — each already moved
        // `files_failed`). Without this fold the plan's measured zero would
        // survive a damaged persistent tier, reading `persistent_failed=0`
        // over assets the check just failed. Nothing was repaired in a
        // check, so `persistent_repaired` keeps the plan's zero.
        summary.flags.persistent_failed = Some(check_block_bad);
    }
    outcome?;
    Ok(summary)
}

/// Run one check unit to its own verdict.
///
/// A base file resolves its path and digest source as the check path always has,
/// then calls the unchanged `check_one`. The mirror
/// and marker block stays whole: splitting it into per-asset units would change
/// the base-hash-source-unreadable early return and the warning/counter set of
/// `verify_persistent`.
fn dispatch_check_unit(ctx: &UnitCtx, unit: Unit) -> CheckUnitOutcome {
    match unit {
        Unit::GameFile(idx) => {
            let f = &ctx.file.plan.files()[idx];
            // Resolve once. A containment failure is a diagnostic (the plan
            // already refused an escaping rel), not a size mismatch. The
            // execute-phase root saves the per-file base resolution; `None`
            // keeps the old `contained_join` fallback.
            let path = ctx.file.root.as_ref().map_or_else(
                || util::contained_join(&ctx.file.game_dir, &f.rel),
                |root| root.join_validated(&f.rel),
            );
            // The scan start rides along so the check leaf can age the
            // verdict's recorded mtime against it: a candidate the reuse
            // guard rejects there is hashed fresh, never trusted stale.
            let scanned_at = ctx.file.scan.as_deref().and_then(|s| s.scanned_at);
            let digest = match ctx
                .file
                .scan
                .as_deref()
                .and_then(|s| s.get(&ctx.file.plan, FileId::new(idx)))
            {
                Some(v) => DigestSource::Scanned {
                    verdict: v,
                    scanned_at,
                },
                None => DigestSource::Read,
            };
            CheckUnitOutcome::GameFile(idx, check::check_one(f, &path, digest))
        }
        Unit::PersistentBlock => {
            let Some(state) = ctx.persistent.as_deref() else {
                unreachable!("PersistentBlock needs persistent state")
            };
            let bad =
                check::verify_persistent(&ctx.game_dir, &ctx.exe_file_name, state, &ctx.summary);
            CheckUnitOutcome::PersistentBlock(bad)
        }
        Unit::PersistentAsset(_) => unreachable!("check has no per-asset units"),
    }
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
            // Snapshot the gated file now, while it is still the file the
            // gate just proved: the store re-checks this snapshot instead
            // of recording whatever the path holds when it gets there. An
            // unflagged run (no recorder) pays no stat for this.
            let snapshot = match recorded {
                RecorderOutcome::Skipped | RecorderOutcome::Repaired
                    if ctx.file.recorder.is_some() =>
                {
                    gate_snapshot_for(&ctx.file.game_dir, ctx.file.root.as_ref(), &rel)
                }
                _ => None,
            };
            note_outcome(ctx.file.recorder.as_ref(), &rel, recorded, snapshot);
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
                    let snapshot = ctx.file.recorder.as_ref().and_then(|_| {
                        gate_snapshot_for(&ctx.game_dir, ctx.file.root.as_ref(), &asset.rel)
                    });
                    note_outcome(
                        ctx.file.recorder.as_ref(),
                        &asset.rel,
                        RecorderOutcome::Skipped,
                        snapshot,
                    );
                    UnitOutcome::Skipped
                }
                AssetOutcome::Repaired => {
                    let snapshot = ctx.file.recorder.as_ref().and_then(|_| {
                        gate_snapshot_for(&ctx.game_dir, ctx.file.root.as_ref(), &asset.rel)
                    });
                    note_outcome(
                        ctx.file.recorder.as_ref(),
                        &asset.rel,
                        RecorderOutcome::Repaired,
                        snapshot,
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
        // Check units go through `dispatch_check_unit`; this window only
        // carries base files and persistent assets.
        (Purpose::Check, _) => unreachable!("check units use dispatch_check_unit"),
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
            summary.tick_outcome(Outcome::Skipped);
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
            summary.tick_outcome(Outcome::Repaired);
            match stats.mode {
                girpr_repair_policy::Mode::Inplace => {
                    summary.add_inplace_file();
                }
                girpr_repair_policy::Mode::Temp => {
                    summary.add_temp_file();
                }
            }
            let kept =
                nonneg(ctx.file.plan.files()[*idx].size).saturating_sub(stats.settled_writes);
            summary.add_kept_bytes(kept);
        }
        (Unit::GameFile(_), UnitOutcome::DryRun | UnitOutcome::Stopped) => {}
        (Unit::GameFile(_), UnitOutcome::Failed(e)) => {
            summary.tick_outcome(Outcome::Failed);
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
        // Combinations the dispatch never produces: `dispatch_unit` answers
        // every combination this fold is called with (check units fold in
        // the check branch of `run_units`, and a repaired base file always
        // carries its chunk stats). These used to fold silently — no
        // counter moved for the unit — so they are counted and logged, and
        // loudly unreachable in debug builds: a future dispatch change
        // grows this counter instead of dropping outcomes on the floor.
        (Unit::PersistentBlock, _)
        | (Unit::GameFile(_), UnitOutcome::Repaired(UnitStats { chunk: None })) => {
            record_unhandled_fold_outcome();
            let unit_kind = match unit {
                Unit::GameFile(_) => "game file",
                Unit::PersistentAsset(_) => "persistent asset",
                Unit::PersistentBlock => "persistent block",
            };
            let outcome_kind = match outcome {
                UnitOutcome::Skipped => "skipped",
                UnitOutcome::Repaired(_) => "repaired without chunk stats",
                UnitOutcome::DryRun => "dry run",
                UnitOutcome::Stopped => "stopped",
                UnitOutcome::Failed(_) => "failed",
            };
            tracing::error!(
                unit = unit_kind,
                outcome = outcome_kind,
                "unhandled unit outcome reached the repair fold; no counter moved"
            );
            #[cfg(debug_assertions)]
            unreachable!("unhandled unit outcome reached the repair fold");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repair::persistent::Suppression;
    use crate::test_support::ctx_default;
    use girpr_persistent_plan::PersistentPlan;

    /// A persistent state whose plan holds no assets, so any
    /// `Unit::PersistentAsset(_)` index is out of range and the unit panics when
    /// the blocking pool polls it. The state is present so `run_units` still
    /// publishes `SUMMARY`'s persistent group from the folded tallies.
    fn state_without_assets() -> PersistentState {
        use crate::test_support::{ManifestKind, persistent_dispatch};

        let dispatch = persistent_dispatch(
            "http://127.0.0.1:1",
            "GenshinImpact",
            [
                (ManifestKind::Res, "res.ndjson", b""),
                (ManifestKind::Data, "data.ndjson", b""),
                (ManifestKind::Silence, "silence.ndjson", b""),
            ],
        );
        PersistentState {
            dispatch,
            plan: PersistentPlan {
                assets: vec![],
                mirrors: vec![],
                markers: vec![],
                expected_rels: Arc::from(Vec::new()),
                total_bytes: 0,
            },
            suppression: Suppression::Proceed,
            status: "published",
            base_hash_omitted: false,
        }
    }

    fn inputs(
        game_dir: PathBuf,
        plan: Arc<RepairPlan>,
        persistent: Option<Arc<PersistentState>>,
    ) -> UnitInputs {
        inputs_with_scan(game_dir, plan, persistent, None)
    }

    fn inputs_with_scan(
        game_dir: PathBuf,
        plan: Arc<RepairPlan>,
        persistent: Option<Arc<PersistentState>>,
        scan: Option<Arc<ScanReport>>,
    ) -> UnitInputs {
        UnitInputs {
            http: reqwest::Client::new(),
            game_dir,
            root: None,
            filtered_plan: plan,
            local_map: Arc::new(LocalChunkMap::new()),
            scan,
            exe_file_name: "GenshinImpact.exe".into(),
            persistent,
            recorder: None,
        }
    }

    /// A combination the dispatch never produces (a repaired base file with
    /// no chunk stats) reaching the fold is counted instead of folding
    /// silently, and in debug builds it is loudly unreachable. The context
    /// is built only to satisfy the call; the arm reads nothing from it.
    #[test]
    fn an_unhandled_unit_outcome_is_counted_not_silent() {
        crate::repair::diagnostics::take();
        let summary = Arc::new(Summary::new());
        let ctx = UnitCtx {
            file: Arc::new(FileCtx {
                game_dir: PathBuf::new(),
                root: None,
                http: reqwest::Client::new(),
                decoders: Arc::new(girpr_fetch::sophon::DecodePool::new()),
                plan: Arc::new(RepairPlan::from_files("", Vec::new())),
                local_map: Arc::new(LocalChunkMap::new()),
                scan: None,
                summary: Arc::clone(&summary),
                recorder: None,
                dry_run: false,
                repair_mode: girpr_repair_policy::RepairMode::Auto,
                chunk_window: crate::repair::file::CHUNK_FETCH_WINDOW,
                backoff: BackoffPolicy::none(),
            }),
            http: reqwest::Client::new(),
            game_dir: PathBuf::new(),
            exe_file_name: "GenshinImpact.exe".into(),
            persistent: None,
            assets: Arc::from(Vec::<PersistentAsset>::new()),
            summary: Arc::clone(&summary),
            backoff: BackoffPolicy::none(),
            dry_run: false,
            output: OutputFormat::Text,
            jobs: 1,
        };
        let mut tallies = Tallies::default();
        let folded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            fold(
                &Unit::GameFile(0),
                &UnitOutcome::Repaired(UnitStats::default()),
                &ctx,
                &summary,
                &mut tallies,
            );
        }));
        #[cfg(debug_assertions)]
        assert!(
            folded.is_err(),
            "an unhandled outcome is loudly unreachable in debug builds"
        );
        #[cfg(not(debug_assertions))]
        assert!(folded.is_ok(), "the fold counts and logs, then returns");
        assert_eq!(
            crate::repair::diagnostics::take().unhandled_fold_outcomes,
            1,
            "the unhandled outcome is counted, not silent"
        );
        assert_eq!(
            tallies.persistent_repaired + tallies.persistent_failed,
            0,
            "no persistent tally moves for a base-file outcome"
        );
    }

    /// A persistent unit that panics on the blocking pool surfaces as one
    /// failed file and, because the unit is a persistent asset, as one failed
    /// persistent file. This drives `run_units` directly: the check-side
    /// `verify_plan_with` adapter never reaches the repair join-failure arms.
    #[tokio::test(flavor = "current_thread")]
    async fn a_lost_persistent_unit_folds_into_persistent_failed() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_units", "lost_persistent");
        let plan = Arc::new(RepairPlan::from_files("9.9", Vec::new()));
        let ctx = ctx_default(dir.to_path_buf());
        let state = Arc::new(state_without_assets());

        // Index 7 has no asset behind it: `dispatch_unit` panics when the
        // blocking pool polls the unit, so the join reports a failed task.
        let summary = run_units(
            &ctx,
            inputs(
                dir.to_path_buf(),
                Arc::clone(&plan),
                Some(Arc::clone(&state)),
            ),
            vec![Unit::PersistentAsset(7)],
            Purpose::Repair,
            Summary::new(),
        )
        .await
        .expect("a failed repair unit is counted, not fatal");

        assert_eq!(
            summary.files_failed.load(Ordering::Relaxed),
            1,
            "the lost unit is one failed file"
        );
        assert_eq!(
            summary.flags.persistent_failed,
            Some(1),
            "the lost persistent unit is one failed persistent file"
        );
    }

    /// The check-only executor treats a panicking verifier as a run failure
    /// (exit 3), never a damage verdict. Index 0 has no plan file behind it, so
    /// `dispatch_check_unit` panics on the blocking pool; the fatal join branch
    /// returns before the ordered fold can record `files_failed` for a file
    /// that was never proved bad.
    #[tokio::test(flavor = "current_thread")]
    async fn a_panicked_check_unit_fails_the_run_instead_of_reporting_damage() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_units", "panicked_check");
        let plan = Arc::new(RepairPlan::from_files("9.9", Vec::new()));
        let ctx = ctx_default(dir.to_path_buf());

        let err = run_units(
            &ctx,
            inputs(dir.to_path_buf(), Arc::clone(&plan), None),
            vec![Unit::GameFile(0)],
            Purpose::Check,
            Summary::new(),
        )
        .await
        .expect_err("a panicked check unit is a run failure");

        assert_eq!(
            err.exit_code,
            crate::RunExit::Write,
            "a broken verifier is exit 3, not the damage verdict's exit 4"
        );
        assert_ne!(
            err.exit_code,
            crate::RunExit::CheckFailed,
            "the unproved file never became a damage verdict"
        );
        let text = err.to_string();
        assert!(
            text.contains("the check unit task panicked"),
            "the fatal error names the panicked task with its payload: {text}"
        );
        assert!(
            text.contains("index out of bounds"),
            "the fatal error carries the payload itself, not a generic label: {text}"
        );
    }

    /// The production check wiring passes the scan start to the leaf, so an
    /// unchanged file is answered from its scan verdict without a second
    /// read while a file changed after the scan is hashed fresh and found
    /// damaged. The unchanged file's disk bytes deliberately do not hash to
    /// the planned digest: clean here can only mean the scan's digest was
    /// reused, which needs the start time to age the recorded mtime.
    #[tokio::test(flavor = "current_thread")]
    async fn check_units_reuse_only_an_unchanged_scan_verdict() {
        use girpr_chunk_verify::Verdict;
        use std::time::{Duration, SystemTime};

        fn chunk() -> crate::sophon::SophonChunk {
            crate::sophon::SophonChunk {
                id: "c0".into(),
                uncompressed_md5: String::new(),
                offset: 0,
                compressed_size: 0,
                uncompressed_size: 0,
                unknown_field6: 0,
                compressed_md5: String::new(),
            }
        }
        fn planned(rel: &str, md5: &str) -> girpr_repair_plan::PlannedFile {
            girpr_repair_plan::PlannedFile {
                rel: rel.into(),
                size: 4,
                md5: md5.into(),
                url_prefix: Arc::from(""),
                chunks: vec![chunk()],
            }
        }
        let dir = girpr_tempdir::TempDir::new("girpr_test_units", "scan_reuse");
        let base = dir.to_path_buf();
        let Some(old) = crate::test_support::stamp_ago(Duration::from_secs(24 * 60 * 60)) else {
            crate::clock_support::skip_pre_epoch("the fixture's age, a day before the clock");
            return;
        };
        // Unchanged: disk bytes hash to neither digest, mtime recorded.
        std::fs::write(base.join("unchanged.dat"), b"bbbb").unwrap();
        girpr_tempdir::test_support::set_mtime(&base.join("unchanged.dat"), old);
        let recorded = std::fs::metadata(base.join("unchanged.dat"))
            .unwrap()
            .modified()
            .unwrap();
        // Changed: claimed clean by the scan, but the bytes and the mtime
        // on disk are both different now.
        std::fs::write(base.join("changed.dat"), b"dddd").unwrap();
        girpr_tempdir::test_support::set_mtime(
            &base.join("changed.dat"),
            recorded + Duration::from_secs(24 * 60 * 60),
        );

        let unchanged_md5 = util::md5::md5_digest(b"aaaa").to_hex();
        let changed_md5 = util::md5::md5_digest(b"cccc").to_hex();
        let plan = Arc::new(RepairPlan::from_files(
            "9.9",
            vec![
                planned("unchanged.dat", &unchanged_md5),
                planned("changed.dat", &changed_md5),
            ],
        ));
        let verdict_of = |md5: &util::Md5, modified: SystemTime| Verdict {
            file_md5: *md5,
            dest_ok: vec![true],
            source_ok: vec![true],
            file_len: 4,
            modified: Some(modified),
        };
        let scan = Arc::new(ScanReport::for_test_at(
            &plan,
            vec![
                Some(verdict_of(&util::md5::md5_digest(b"aaaa"), recorded)),
                Some(verdict_of(&util::md5::md5_digest(b"cccc"), recorded)),
            ],
            SystemTime::now(),
        ));

        let ctx = ctx_default(base.clone());
        let summary = run_units(
            &ctx,
            inputs_with_scan(base, Arc::clone(&plan), None, Some(scan)),
            vec![Unit::GameFile(0), Unit::GameFile(1)],
            Purpose::Check,
            Summary::new(),
        )
        .await
        .expect("the check units finish");

        assert_eq!(
            summary.files_skipped.load(Ordering::Relaxed),
            1,
            "the unchanged file is clean on its reused scan verdict"
        );
        assert_eq!(
            summary.files_failed.load(Ordering::Relaxed),
            1,
            "the changed file is rehashed and found damaged"
        );
    }
}
