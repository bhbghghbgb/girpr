//! The one command, split into phases.
//!
//! [`run`] is the coordinator and holds no logic of its own beyond phase order
//! and the exit-code contract; the work lives in the submodules:
//!
//! | Phase | Module | docs/02 |
//! |---|---|---|
//! | local state + server metadata | `metadata` | steps 1–2 |
//! | begin `REPORT` | [`crate::report`] | step 2.5 |
//! | manifests + local chunk map | `manifest` | step 3 |
//! | work list + purge candidates | `plan` | steps 4, 5, 7 |
//! | repair + `--check-only` unit executor | `jobs` | steps 6, 6.5 |
//! | per-file repair leaf | `file` | step 6 |
//! | `--check-only` verify leaf | `check` | step 6.5 |
//! | post-phase | `post` | step 7 |
//!
//! `audio` owns the audio scan-file format used by `metadata` and `post`.
//!
//! The run has two halves:
//!
//! **Plan** — metadata → `REPORT` → manifests (with the local reuse map and both
//! stale inputs — the legacy deprecated list and the patch-build deletes —
//! fetched alongside) → `girpr_repair_plan::build_plan` → the purge plan. The two
//! lists are unioned and every path still present in the fetched live chunk
//! manifests is subtracted, so the sweep target is decided here and touches
//! nothing. That is what lets the scope-of-work ceilings refuse *before* any of
//! it runs.
//!
//! **Execute** — `create_dir_all` → the stale sweep → `--purge-before` →
//! one bounded unit window (repair units, or check-only verification) →
//! the post-phase. Every write and delete lives here.
//!
//! Phase order overall:
//! 1. prepare `game_dir` (create when missing, unless read-only),
//! 2. metadata, then the begin report, so a parser sees the on-disk and target
//!    versions before anything is downloaded,
//! 3. manifests + reuse map + both stale lists (in parallel) → the sweep target
//!    (live paths subtracted) → work list (nothing written yet),
//! 4. `create_dir_all` + stale sweep + `--purge-before` cleanup, to free room
//!    for the repair,
//! 5. `--check-only` returns here, before any download (exit `0` clean / `4`
//!    damaged),
//! 6. one bounded unit window over persistent assets and base files; any failed
//!    unit returns exit `3` and skips the post-phase, so `config.ini` never
//!    advances over a damaged install,
//! 7. post-phase, then the caller prints `SUMMARY`.

// The audio scan-file boundary lives in its own acyclic leaf crate. The alias
// keeps every existing `audio::…` call site (here and in `phases::metadata`)
// pointing at the same names, while the facade depends on the crate directly
// so an edit to the repair, report or CLI modules leaves it cached and narrow
// consumers can link it without this facade.
use girpr_audio as audio;
pub(crate) mod diagnostics;
pub(crate) mod file;
mod jobs;
pub(crate) mod persistent;
pub(crate) mod persistent_exec;
pub mod phases;
mod plan;
pub mod purge;
pub mod reuse;
pub mod scan;
pub mod scope;
pub(crate) mod session;
#[cfg(test)]
pub(crate) mod test_support;

use girpr_repair_plan::{PurgePlan, RepairPlan};
pub use phases::metadata::Meta;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use anyhow::Context;

// The plan values and their pure decisions live in an acyclic leaf. This module
// keeps only the I/O, fetch, walk and publish policies that consume them.
use girpr_repair_plan::{LocalChunkMap, PurgeKeys};

// The single-writer lock lives in its own leaf crate, so a repair-phase edit
// leaves it cached and a lock-only test target can skip the product facade.
use girpr_lock as lock;

use crate::config::{RunCtx, RunExit, RunFailure};
use crate::phase::PhaseTimer;
use crate::report::{Outcome, Summary};
use crate::util;

use scan::ScanReport;

/// Bring one install to the latest live version.
///
/// Returns the run counters and the process exit code as a [`RunExit`].
///
/// The work is split in two halves: `plan_phase` decides everything and
/// touches nothing, then `execute_phase` carries it out. This function is
/// only the phase order.
pub async fn run(ctx: RunCtx) -> Result<(Summary, RunExit), RunFailure> {
    // The whole run's duration is not a substitute for the phase durations: it
    // is the context that makes them add up.
    let run_timer = PhaseTimer::start("run");
    // The counters accumulate across both halves and an early plan return still
    // has to hand them back, so `run` owns the `Summary` and lends it out.
    let mut summary = Summary::default();
    // The record is opened/discarded here, after argument validation and before
    // any plan work. A bad CLI invocation cannot destroy evidence, and every
    // plan-half return leaves whatever prepare decided untouched.
    let mut session = session::prepare(&ctx)?;
    // Both halves are captured so the one `Ok` gate can own the plain run's
    // deferred discard. A fatal `Err` from either half leaves the record
    // untouched, and the timer's drop reports the run as incomplete.
    let outcome = match plan::plan_phase(&ctx, &mut summary, &mut session).await {
        Ok(PlanOutcome::Finished(code)) => Ok((summary, code)),
        Ok(PlanOutcome::Ready(phase)) => execute_phase(&ctx, *phase, summary, &mut session).await,
        Err(e) => Err(e),
    };
    if outcome.is_ok() {
        session::finish_pending_discard(&session);
        run_timer.finish();
    }
    outcome
}

/// Everything the plan half decided, handed to the execute half unchanged.
///
/// Every value here was computed before `game_dir` was created, which is what
/// makes the plan half inspectable and its refusals free of side effects. The
/// execute half re-derives its own root after `create_dir_all`; the `game_dir`
/// carried here is the plan-phase form, which the second canonicalize refines.
struct PlanPhase {
    /// The install root as the plan phase resolved it (`canonicalize`, or the
    /// raw `ctx.game_dir`). The execute half re-canonicalizes after creating it.
    game_dir: PathBuf,
    /// The metadata the plan was built against; the post-phase and the audio
    /// scan-file write read it.
    meta: Meta,
    /// The HTTP client the manifests were fetched with. The unit executor reuses
    /// it rather than constructing a second one.
    http: reqwest::Client,
    /// The work list after the fast-resume filter, shared with the unit
    /// executor and the check-only verifier. The unit window derives the
    /// all-in `SUMMARY::total` from the units it actually dispatches from this
    /// view. The full plan is also what the plan half used for purge keep-sets
    /// and publishing before this view was made.
    filtered_plan: Arc<RepairPlan>,
    /// The up-front purge candidates, when a purge or `--print-plan` asked for
    /// them. Shared rather than cloned: the before pass hands the blocking
    /// delete task the same plan the post-phase later reads.
    purge_plan: Option<Arc<PurgePlan>>,
    /// The plan-derived keep inputs, folded once here and reused by the
    /// post-repair pass. `None` when no purge flag or `--print-plan` asked for
    /// a purge plan at all.
    purge_keys: Option<Arc<PurgeKeys>>,
    /// The install scan, when `--scan` asked for it. Shared with the
    /// `--check-only` verifier so neither path deep-clones it.
    scan: Option<Arc<ScanReport>>,
    /// The stale sweep target: the legacy deprecated list unioned with the
    /// patch-build deletes, with every path still present in the fetched live
    /// chunk manifests subtracted (empty in read-only modes, or when both
    /// best-effort fetches failed). Shared by `Arc` so the sweep's blocking
    /// delete task borrows the same elements instead of cloning them for
    /// `'static`.
    stale: Arc<[String]>,
    /// The local chunk map, shared with the unit executor and the scan.
    local_map: Arc<LocalChunkMap>,
    /// The persistent plan and its scope verdict, when the flag was passed.
    /// The unit executor reads its assets and the post phase publishes the
    /// marker block from it.
    persistent: Option<Arc<persistent::PersistentState>>,
    /// The fast-resume recorder, `None` when no writable session opted in.
    /// Shared with every file task and the persistent tasks; read once more by
    /// the store at the end of the execute half.
    recorder: Option<session::Recorder>,
    /// Best-effort identity observations from the plan-phase fetch, needed by
    /// the store to write the session's live target row.
    observations: session::TargetObservations,
    /// Per-manifest identities and their verified-rel owners, derived from the
    /// same already-fetched values. The store records them and the recorder
    /// uses the owners map to tag each row; no new network request is made.
    manifest_observations: session::ManifestObservations,
}

/// How [`plan_phase`] ends.
///
/// The assertion and `--print-plan` returns happen before anything is mutated,
/// so they are outcomes of the plan rather than failures. The [`Summary`] is
/// owned by [`run`], which returns it with the code here.
enum PlanOutcome {
    /// The plan is complete and execute half still has work to do.
    ///
    /// Boxed so the enum stays one word; `PlanPhase` is the whole run state.
    Ready(Box<PlanPhase>),
    /// The run ends in the plan half: [`RunExit::Limit`] for a scope ceiling,
    /// [`RunExit::Success`] for `--print-plan`.
    Finished(RunExit),
}

/// The execute half: everything here may touch the disk.
///
/// Entered only with a completed [`PlanPhase`], so every refusal has already
/// happened and `create_dir_all` below is the first mutation. The stale sweep
/// runs immediately after the audio selection and before `--purge-before`, so
/// its targets are gone before any repair bytes land. The early returns keep
/// their order and meaning: `--check-only` (success/found damage),
/// `--purge-only` (success/limit), a runtime ceiling (limit), a failed file
/// (write), then the post-phase (success/limit).
async fn execute_phase(
    ctx: &RunCtx,
    phase: PlanPhase,
    mut summary: Summary,
    session: &mut session::Session,
) -> Result<(Summary, RunExit), RunFailure> {
    let PlanPhase {
        game_dir,
        meta,
        http,
        filtered_plan,
        purge_plan,
        purge_keys,
        scan,
        stale,
        local_map,
        persistent,
        recorder,
        observations,
        manifest_observations,
    } = phase;
    let readonly = ctx.readonly();

    // === execution phase: everything below may touch the disk ===

    // 5. prepare `game_dir`, then take the single-writer lock.
    let (game_dir, root, game_dir_canonical) = prepare_install(ctx, game_dir, readonly)?;
    let _lock = acquire_lock(ctx, &game_dir, game_dir_canonical, readonly)?;

    // 5.1 the explicit `--audio` selection.
    write_explicit_audio(ctx, &game_dir, &meta, readonly)?;

    // 5.15 the stale sweep: delete (or list, in a dry run) the union of the
    // legacy deprecated files and the patch-build deletes, minus every path
    // the live chunk manifests still carry. It runs before `--purge-before`
    // and before any repair bytes land, and `--check-only` never reaches it.
    let stale_keep = stale_keep_keys(&purge_keys, &meta, persistent.as_deref());
    if run_stale_sweep(ctx, &game_dir, &stale, stale_keep, &mut summary).await {
        // The sweep's own total tripped `--max-delete-bytes`; the sink
        // deleted nothing. Refuse here, before any repair byte lands and
        // before `--purge-before`, with the same limit class the purge
        // preflight uses — the ceiling the operator asked for bounds this
        // pass too, so a run that cannot delete within it does not proceed
        // as if it had.
        tracing::error!("--max-delete-bytes blocked the stale sweep; nothing in it was deleted");
        note_stopped(&mut summary, "--max-delete-bytes");
        return finish_with_store(
            ctx,
            session,
            recorder,
            &meta,
            &observations,
            &manifest_observations,
            &game_dir,
            summary,
            RunExit::Limit,
        );
    }

    // 5.2a Collapse-parity relocation of stranded non-patch AV files, before
    // any purge. The purge candidates were walked in the plan half, before
    // this move: a stranded `Persistent/` `.pck`/`.usm`/`.cuepoint` is in no
    // manifest and is therefore named as an orphan there. Moving it first lands
    // it at its `StreamingAssets/` counterpart, which the plan expects when
    // that destination is in a manifest, so the purge keeps the moved file and
    // the unit executor treats it as an ordinary base-file candidate. Read-only runs never
    // reach a write; `--purge-only` puts no bytes in place and is not a repair
    // run.
    if let Some(state) = persistent.as_deref()
        && !ctx.purge_only
        && !readonly
    {
        persistent_exec::relocate_stranded_av(ctx, &game_dir, &meta.config.exe_file_name, state)?;
    }

    // 5.2 files-cleanup before.
    run_purge_before(ctx, purge_plan.clone(), &mut summary).await?;

    // 5.5 check-only: verify only, then return. Nothing is written.
    if ctx.check_only {
        if ctx.with_persistent {
            summary.flags.persistent = Some("listed");
        }
        return run_check_only(
            ctx,
            jobs::UnitInputs {
                http: http.clone(),
                game_dir: game_dir.to_path_buf(),
                root: root.clone(),
                filtered_plan: Arc::clone(&filtered_plan),
                local_map: Arc::clone(&local_map),
                scan,
                exe_file_name: meta.config.exe_file_name.clone(),
                persistent: persistent.clone(),
                recorder: recorder.clone(),
            },
            summary,
        )
        .await;
    }

    // 5.6 purge-only: every phase but the unit window.
    if ctx.purge_only {
        return run_purge_only(
            ctx,
            &game_dir,
            purge_keys,
            purge_plan.as_deref(),
            &meta,
            persistent.as_deref(),
            summary,
        )
        .await;
    }

    // 6. one fused, bounded window over persistent assets and base files. The
    // flat order is the sequential order (every hotfix, then every base
    // file); with `--jobs > 1` the two kinds overlap. The executor installs the
    // run's ceilings exactly once, starts the one progress ticker, and returns
    // an owned `Summary`. Prerequisites are its barrier before any hotfix byte;
    // `--dry-run` units stop before writes. Everything after the window (flags,
    // failed-file gate, post, store) stays as it was.
    let mut units = Vec::new();
    if let Some(state) = persistent.as_deref() {
        units.extend((0..state.plan.assets.len()).map(jobs::Unit::PersistentAsset));
    }
    units.extend((0..filtered_plan.len()).map(jobs::Unit::GameFile));
    summary = jobs::run_units(
        ctx,
        jobs::UnitInputs {
            http,
            game_dir: game_dir.to_path_buf(),
            root,
            filtered_plan,
            local_map,
            scan,
            exe_file_name: meta.config.exe_file_name.clone(),
            persistent: persistent.clone(),
            recorder: recorder.clone(),
        },
        units,
        jobs::Purpose::Repair,
        summary,
    )
    .await?;
    // `apply_run_flags` still fills every flag and records a hard stop in
    // `SUMMARY stopped=`, but a failed file outranks the ceiling as the exit:
    // a damaged install is exit 3 even when a later ceiling also bound.
    let limit = apply_run_flags(ctx, &mut summary);
    if let Some(code) =
        failed_file_outranks_limit(summary.files_failed.load(Ordering::Relaxed), limit)
    {
        return finish_with_store(
            ctx,
            session,
            recorder,
            &meta,
            &observations,
            &manifest_observations,
            &game_dir,
            summary,
            code,
        );
    }

    // 7. post phase, when the run actually mutates the install or lists what a
    // dry run would mutate.
    let mutates = !readonly;
    let lists_dry_run = ctx.dry_run && !ctx.check_only && !ctx.print_plan;
    if mutates || lists_dry_run {
        let (summary, code) = run_post(
            ctx,
            &game_dir,
            purge_keys,
            purge_plan.as_deref(),
            &meta,
            persistent.as_deref(),
            summary,
        )
        .await?;
        return finish_with_store(
            ctx,
            session,
            recorder,
            &meta,
            &observations,
            &manifest_observations,
            &game_dir,
            summary,
            code,
        );
    }

    finish_with_store(
        ctx,
        session,
        recorder,
        &meta,
        &observations,
        &manifest_observations,
        &game_dir,
        summary,
        RunExit::Success,
    )
}

/// Commit the session while the install lock is still held, then hand back the
/// run's outcome.
///
/// Every successful `execute_phase` return goes through here — success, the
/// per-file exit 3 and the runtime exit 5 — so the store sees the same live
/// filesystem the repair just finished and no other run can change it between
/// a gate and its row. A fatal `Err` and the early `--check-only` /
/// `--purge-only` returns never reach this function. A gated session has no
/// store outcome, so no resume key is added to an unflagged `SUMMARY`.
#[allow(clippy::too_many_arguments)]
fn finish_with_store(
    ctx: &RunCtx,
    session: &session::Session,
    recorder: Option<session::Recorder>,
    meta: &Meta,
    observations: &session::TargetObservations,
    manifest_observations: &session::ManifestObservations,
    game_dir: &Path,
    mut summary: Summary,
    code: RunExit,
) -> Result<(Summary, RunExit), RunFailure> {
    let outcome = session::store(
        ctx,
        session,
        recorder,
        meta,
        observations,
        manifest_observations,
        game_dir,
    )?;
    if session.rolled && (ctx.fast_resume || ctx.resume) {
        // A roll reports `discarded` even where `--fast-resume` has just
        // written a fresh record for the new target: the record that described
        // the old one is gone, and that is the state change worth reporting.
        summary.flags.resume_state = Some("discarded");
        summary.flags.resume_skipped = Some(0);
    } else if let Some(outcome) = outcome {
        summary.flags.resume_state = Some(outcome.state);
        summary.flags.resume_skipped = Some(outcome.skipped);
    }
    Ok((summary, code))
}

/// Step 5 of the execute half: create `game_dir` when the run may write, then
/// canonicalize it again and resolve the execute-phase install root.
///
/// `create_dir_all` is deferred from the top of the run so a refusal in the
/// plan half creates nothing.
/// The second element reports whether `game_dir` is canonical, so the lock can
/// reuse that form instead of resolving it a third time. A `false` keeps the
/// full canonicalizing lock path: a non-canonical spelling must still map all
/// runs of one install onto the same lock file.
fn prepare_install(
    ctx: &RunCtx,
    game_dir: PathBuf,
    readonly: bool,
) -> Result<(PathBuf, Option<util::PathRoot>, bool), RunFailure> {
    if !readonly {
        // A failed mkdir (permission, full disk, a file in the path) is a
        // write-path failure, not a bad request: name the path and let the OS
        // error carry the reason.
        std::fs::create_dir_all(&ctx.game_dir)
            .with_context(|| format!("create game dir {}", ctx.game_dir.display()))
            .map_err(RunFailure::write)?;
    }
    // The directory may have been created by the line above, so canonicalize
    // again before any path is built from it. This is the phase's one
    // canonicalize; the root and the lock both reuse the result.
    let (game_dir, game_dir_canonical) = match game_dir.canonicalize() {
        Ok(canonical) => (canonical, true),
        Err(_) => (game_dir, false),
    };
    let root = if game_dir_canonical {
        Some(util::PathRoot::new_canonical(&game_dir))
    } else {
        util::PathRoot::new(&game_dir).ok()
    };
    Ok((game_dir, root, game_dir_canonical))
}

/// Take the single-writer lock when this run mutates the install.
///
/// Two runs against one install can write conflicting bytes into the same
/// file, so every run that mutates the install takes the lock. The lock lives
/// at the root of the canonical game dir, so a path scope cannot hide it from
/// one run while another run mutates the same files.
fn acquire_lock(
    ctx: &RunCtx,
    game_dir: &Path,
    game_dir_canonical: bool,
    readonly: bool,
) -> Result<Option<lock::Lock>, RunFailure> {
    if !lock::takes_lock(readonly, ctx.check_only, ctx.print_plan) {
        return Ok(None);
    }
    // The execute phase already canonicalized this path. Reuse that form so the
    // lock does not touch the filesystem again; a path that could not be
    // canonicalized still goes through the full form to keep the lock keyed by
    // a single spelling of the install.
    // A live lock is a write-path refusal, not a bad request. The error from
    // `held()` already names the holder; classifying it with the write
    // failures stops automation reading a busy install as a bad invocation.
    let lock = if game_dir_canonical {
        lock::Lock::acquire_canonical(game_dir)
    } else {
        lock::Lock::acquire(game_dir)
    }
    .map_err(|e| RunFailure::write(e.context("single-writer lock")))?;
    tracing::info!(path = %lock.path().display(), "single-writer lock taken");
    Ok(Some(lock))
}

/// Step 5.1: write the explicit `--audio` selection now rather than in
/// `metadata`.
///
/// The plan half is documented to leave the install untouched, and this write
/// creates the scan file and its parent. Every refusal is already behind us, and
/// the repair reads the in-memory `meta.audio`, so the timing changes nothing
/// else. The path itself was validated (containment and scope) in `metadata`.
fn write_explicit_audio(
    ctx: &RunCtx,
    game_dir: &Path,
    meta: &Meta,
    readonly: bool,
) -> Result<(), RunFailure> {
    if ctx.audio_explicit && !readonly && !meta.config.audio_pkg_scan_dir.is_empty() {
        audio::write_scan_file(game_dir, &meta.config.audio_pkg_scan_dir, &meta.audio)
            .context("write audio scan file")
            .map_err(RunFailure::write)?;
    }
    Ok(())
}

/// The keep keys the stale sink classifies against.
///
/// A purge-enabled run already folded the full set — expected rels, server
/// keeps and blacklist, with the persistent tier's paths extended in — so
/// share it. A run with no purge flag never folded one, and folding the
/// expected set only for the sweep would charge every plain run the
/// manifest-sized fold the purge planning deliberately skips: the sweep
/// target was already subtracted against the live manifests when it was
/// built, so only the manifest-external keeps are folded here, plus the
/// persistent tier's expected paths when that tier produced a plan.
fn stale_keep_keys(
    purge_keys: &Option<Arc<PurgeKeys>>,
    meta: &Meta,
    persistent: Option<&persistent::PersistentState>,
) -> Arc<PurgeKeys> {
    if let Some(keys) = purge_keys {
        return Arc::clone(keys);
    }
    let mut keys = PurgeKeys::without_expected(purge::keep_set(), &meta.blacklist);
    if let Some(state) = persistent {
        keys.extend_expected(state.plan.expected_rels.iter().map(String::as_str));
    }
    Arc::new(keys)
}

/// Step 5.15: the stale sweep, before `--purge-before` and before any repair
/// byte lands.
///
/// The target list was decided in the plan half and is shared by `Arc`, so the
/// blocking delete task only takes a reference bump. The delete itself is
/// best-effort — a refused path is warned about and skipped, and a panicked
/// task is logged by the post module's spawn wrapper, so neither changes the
/// run's exit class. Its bytes accumulate into the same
/// `deleted_extra_bytes` counter as every other cleanup delete.
///
/// The sweep's own candidate total is charged to `--max-delete-bytes` like
/// every delete pass: a total over the ceiling (or one that cannot be
/// totalled) deletes nothing and returns `true`, which the caller turns
/// into the limit exit before any repair byte lands.
///
/// `--check-only` verifies and returns before any delete; `--print-plan` never
/// reaches the execute half. A dry run reaches the sink, which lists the target
/// names and returns `0`, so nothing is counted as freed — and stops on the
/// same ceiling a real run would.
async fn run_stale_sweep(
    ctx: &RunCtx,
    game_dir: &Path,
    stale: &Arc<[String]>,
    keep: Arc<PurgeKeys>,
    summary: &mut Summary,
) -> bool {
    if ctx.check_only {
        return false;
    }
    match phases::post::spawn_delete_stale(
        game_dir.to_path_buf(),
        Arc::clone(stale),
        ctx.path_scope.clone(),
        keep,
        ctx.limits.delete_bytes,
        ctx.dry_run,
    )
    .await
    {
        phases::post::StaleOutcome::Deleted(deleted) => {
            summary.add_deleted_bytes(deleted);
            false
        }
        phases::post::StaleOutcome::Refused => true,
    }
}

/// Run a blocking closure on the blocking pool with the caller's tracing
/// dispatcher installed.
///
/// `spawn_blocking` starts on a pool thread with no thread-local subscriber.
/// Production installs a global one, so its lines are unaffected; this keeps a
/// caller that scoped a subscriber (a test, or any explicit `with_default`)
/// seeing the step's log lines, which are part of the operator contract.
///
/// The dispatcher is read from the calling thread at call time, so the call
/// must be made on the thread carrying the subscriber — not from inside a
/// spawned task, which a runtime may run on a worker without it. Called from
/// such a task, this captures whatever dispatcher that worker carries instead
/// of the caller's (for a scoped subscriber, none), so the closure's lines
/// silently go there rather than to the scoped subscriber: the work still runs,
/// the log record does not reach the caller.
///
/// The task is spawned before the handle is returned, so a caller can start a
/// read alongside other work and await it later. Dropping the handle detaches
/// the task rather than cancelling it: it still runs to completion on the
/// blocking pool.
fn spawn_blocking_traced<F, R>(f: F) -> tokio::task::JoinHandle<R>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    let dispatcher = tracing::dispatcher::get_default(|d| d.clone());
    // The setup hook installs (and, through its guard, later restores) the
    // dispatcher captured here, at the spawn call site. The leaf owns the one
    // blocking-pool entry point; this call site keeps the capture-at-spawn-time
    // rule and the documented eager-spawn/detach behaviour.
    girpr_async_join::spawn_blocking_with(move || tracing::dispatcher::set_default(&dispatcher), f)
}

/// The purge-delete task's join failure, with its recovered payload under
/// this site's label and prefix. The write class is unchanged; see
/// [`disk_planning_join_failure`] for why the rendering goes through the leaf.
fn purge_delete_join_failure(error: tokio::task::JoinError) -> RunFailure {
    let wording =
        girpr_async_join::Wording::new("purge delete", girpr_async_join::DEFAULT_FALLBACK);
    RunFailure::write(anyhow::anyhow!(
        "purge delete task failed before the repair: {}",
        girpr_async_join::join_failure(error, &wording)
    ))
}

/// Step 5.2: the up-front files-cleanup.
///
/// The plan built in step 4.1 is executed here to free space for the repair
/// itself. Skipped entirely in `--check-only` (verification reports damage; it
/// must not delete). In `--dry-run` it runs in log-only mode.
///
/// The delete is a sequence of blocking syscalls over the whole candidate
/// list, so it runs on the blocking pool; the async worker only waits for the
/// byte total. The plan is shared by `Arc`, not cloned, so this costs one
/// reference bump.
async fn run_purge_before(
    ctx: &RunCtx,
    purge_plan: Option<Arc<PurgePlan>>,
    summary: &mut Summary,
) -> Result<(), RunFailure> {
    if ctx.purge_before
        && !ctx.check_only
        && let Some(pp) = purge_plan
    {
        let timer = PhaseTimer::start("purge-before");
        let dry = ctx.dry_run;
        let bytes = spawn_blocking_traced(move || purge::apply_purge(&pp, dry))
            .await
            .map_err(purge_delete_join_failure)?
            .map_err(RunFailure::write)?;
        summary.add_deleted_bytes(bytes);
        timer.finish();
    }
    Ok(())
}

/// Step 5.5: verify only, then return. Nothing is written.
///
/// Check-only is another purpose of the same unit executor: base files in plan
/// order, then the one persistent block when the tier is present. The executor
/// owns the single ticker, folds the counters and emits the ordered `CHECK fail`
/// lines; the persistent group's plan-phase SUMMARY flags stay as they were.
/// No lock is taken and no byte is written on this path.
async fn run_check_only(
    ctx: &RunCtx,
    inputs: jobs::UnitInputs,
    summary: Summary,
) -> Result<(Summary, RunExit), RunFailure> {
    let mut units: Vec<jobs::Unit> = (0..inputs.filtered_plan.len())
        .map(jobs::Unit::GameFile)
        .collect();
    if inputs.persistent.is_some() {
        units.push(jobs::Unit::PersistentBlock);
    }
    let summary = jobs::run_units(ctx, inputs, units, jobs::Purpose::Check, summary).await?;
    // Both folds (base files and the persistent block) move into
    // `files_failed`, so the summary's failed count is the check's bad count.
    // A broken verifier returned `Err` above (exit 3), never a damage verdict.
    let code = if summary.files_failed.load(Ordering::Relaxed) > 0 {
        RunExit::CheckFailed
    } else {
        RunExit::Success
    };
    Ok((summary, code))
}

/// Step 5.6: `check_only` inverted — every phase but the unit window.
///
/// It **implies** the cleanup (a flag that cleaned up nothing would be a lie),
/// and `config.ini` is **not** bumped: a cleanup does not put the bytes in
/// place, so claiming the newer version would desync the launcher the same way
/// a scoped run does, and on an already-current install it is a no-op anyway.
async fn run_purge_only(
    ctx: &RunCtx,
    game_dir: &Path,
    purge_keys: Option<Arc<PurgeKeys>>,
    before_purge: Option<&PurgePlan>,
    meta: &Meta,
    persistent: Option<&persistent::PersistentState>,
    mut summary: Summary,
) -> Result<(Summary, RunExit), RunFailure> {
    summary.flags.config_bumped_zero = true;
    if ctx.with_persistent {
        summary.flags.persistent = Some("skipped");
    }
    tracing::warn!("--purge-only: cleaning up without repairing; config.ini is not bumped");
    let outcome = phases::post::run(
        ctx,
        game_dir,
        purge_keys,
        before_purge,
        meta,
        &mut summary,
        persistent,
    )
    .await?;
    let code = finish(outcome, &mut summary);
    Ok((summary, code))
}

/// Install the run's live ceilings on the shared `Summary`.
///
/// Called once, by the unit executor before its first unit, so a hotfix byte and
/// a base chunk are subject to the same ceiling and hard-stop marker. Check-only
/// never installs these: its ceiling is a plan-phase preflight.
fn install_run_limits(ctx: &RunCtx, summary: &mut Summary) {
    summary.set_download_limit(ctx.limits.download_bytes);
    summary.set_verified_download_limit(ctx.limits.verified_download_bytes);
    summary.set_write_limit(ctx.limits.write_bytes);
    summary.set_verified_write_limit(ctx.limits.verified_write_bytes);
    summary.set_ram_limit(ctx.limits.ram_bytes);
    summary.set_fail_fast(ctx.fail_fast);
}

/// Step 7: the post phase.
///
/// It runs when the run actually mutates the install, and for `--dry-run` so
/// the listing covers what the post-phase would do. `--check-only` already
/// returned above and `--print-plan` never reaches the execution phase.
async fn run_post(
    ctx: &RunCtx,
    game_dir: &Path,
    purge_keys: Option<Arc<PurgeKeys>>,
    before_purge: Option<&PurgePlan>,
    meta: &Meta,
    persistent: Option<&persistent::PersistentState>,
    mut summary: Summary,
) -> Result<(Summary, RunExit), RunFailure> {
    if ctx.with_persistent && ctx.dry_run {
        summary.flags.persistent = Some("listed");
    }
    let outcome = phases::post::run(
        ctx,
        game_dir,
        purge_keys,
        before_purge,
        meta,
        &mut summary,
        persistent,
    )
    .await?;
    let code = finish(outcome, &mut summary);
    Ok((summary, code))
}

/// A failed file wins over a runtime ceiling as the run's exit code.
///
/// The ceiling is still applied and recorded in `SUMMARY stopped=` by the
/// caller; only the exit class changes. `None` means the unit window is clear
/// to continue into the post-phase.
fn failed_file_outranks_limit(files_failed: u64, limit: Option<RunExit>) -> Option<RunExit> {
    if files_failed > 0 {
        Some(RunExit::Write)
    } else {
        limit
    }
}

/// Fill in the conditional `SUMMARY` keys, then name any runtime hard stop.
///
/// Every key here is emitted **only when its flag was passed**: the
/// `is_some` / `explicit` checks are the whole rule, kept in one function so
/// it can be read against the rendering order in
/// `girpr_report::summary::conditional_extras`. Returns
/// [`RunExit::Limit`] when a runtime ceiling bound, after recording it in
/// `stopped=`; the caller must return that code without running the post-phase.
fn apply_run_flags(ctx: &RunCtx, summary: &mut Summary) -> Option<RunExit> {
    // The byte figures, when their ceilings were asked for. The **settled**
    // one is what the repair achieved; the **spent** one is what it cost.
    // They are the same number in a clean run and differ exactly when the
    // transport misbehaved, so a reader who has only one of them cannot tell
    // a clean run from a lucky one.
    //
    // The settled write figure is reported when *either* write ceiling is
    // active: a run that asked "how much may I rewrite?" wants to see the
    // answer, whichever of the two ceilings it asked with.
    if ctx.limits.download_bytes.is_some() {
        summary.flags.download_bytes_spent = Some(summary.download.live());
    }
    if ctx.limits.write_bytes.is_some() || ctx.limits.verified_write_bytes.is_some() {
        summary.flags.write_bytes = Some(summary.write.settled());
    }
    if ctx.limits.write_bytes.is_some() {
        summary.flags.write_bytes_spent = Some(summary.write.live());
    }
    // The repair-mode group: what was asked for, what happened, and how many
    // bytes did not have to be written. Emitted only when the flag was
    // passed, so an unflagged run's `SUMMARY` stays byte-identical.
    if ctx.repair_mode_explicit {
        summary.flags.repair_mode = Some(ctx.repair_mode.as_str());
        summary.flags.files_inplace = Some(summary.files_inplace.load(Ordering::Relaxed));
        summary.flags.files_temp = Some(summary.files_temp.load(Ordering::Relaxed));
        summary.flags.kept_bytes = Some(summary.kept_bytes.load(Ordering::Relaxed));
    }
    // The peak staged payload, when a RAM budget was asked for.
    if ctx.limits.ram_bytes.is_some() {
        summary.flags.ram_bytes = Some(summary.ram_bytes.load(Ordering::Relaxed));
    }
    // A failed persistent file behaves like any other failed file: no marker
    // block is published and the run exits 3. The execute half fills
    // `persistent_repaired`/`persistent_failed` from the persistent units
    // themselves, so the tier is marked failed only when persistent work
    // actually failed — a base-file failure alone leaves the status the
    // plan published (`published`, suppressed, listed) untouched.
    if ctx.with_persistent && summary.flags.persistent_failed.unwrap_or(0) > 0 {
        summary.flags.persistent = Some("failed");
    }
    // A runtime hard stop is the one place the run writes *some* of what it was
    // asked to do and then stops. It leaves the work it had done in place —
    // the temp path's `_tmp` is resumed by length, the in-place path's
    // correct chunks stay correct — but it is state, so `SUMMARY` says so
    // rather than leaving it to be discovered.
    //
    // The value is the **flag** that bound, not a vocabulary word: it says
    // which ceiling it was without the reader having to know a mapping, and it
    // scales with the number of ceilings.
    let stopped = summary.stopped_by();
    let flag = stopped.flag()?;
    tracing::error!(
        "stopped: {} is a hard stop, at {} bytes (the {} figure); \
         *_tmp files left in place are resumed by the next run",
        flag,
        stopped.count(summary),
        stopped.figure()
    );
    note_stopped(summary, flag);
    Some(RunExit::Limit)
}

/// Record which ceiling bound the run, keeping the first one that did.
///
/// `SUMMARY`'s `stopped=` names the flag that bound, so a later ceiling (the
/// post-phase delete budget after a clean unit window) must not rewrite the
/// answer the earlier one already gave.
fn note_stopped(summary: &mut Summary, flag: &'static str) {
    if summary.flags.stopped.is_none() {
        summary.flags.stopped = Some(flag);
    }
}

/// Count one failed unit, run its extra tally, and abort a fail-fast run.
///
/// The failed unit is honestly counted first; `tally` then records whatever
/// only this caller knows (a persistent asset's failed tally, say) before
/// `--fail-fast` stops new work. The per-site log line stays with the caller:
/// its wording is the caller's, and it is emitted before this fold so the
/// abort still follows the line that explains it.
fn note_failed(summary: &Summary, tally: impl FnOnce()) {
    summary.tick_outcome(Outcome::Failed);
    tally();
    if summary.fail_fast() {
        summary.abort();
    }
}

/// Turn a post-phase outcome into the run's exit code, and say which ceiling
/// bound.
///
/// A runtime hard stop in the cleanup is [`RunExit::Limit`] like every other
/// limit, and `stopped=--max-delete-bytes` says which one — deletion is the one
/// irreversible act in the tool, so a bounded delete that got refused has to be
/// visible.
fn finish(outcome: phases::post::PostOutcome, summary: &mut Summary) -> RunExit {
    match outcome {
        phases::post::PostOutcome::Ok | phases::post::PostOutcome::DeletedNothing => {
            RunExit::Success
        }
        phases::post::PostOutcome::DeleteCeiling => {
            tracing::error!(
                "--max-delete-bytes blocked the post-repair cleanup pass; nothing in it was deleted"
            );
            note_stopped(summary, "--max-delete-bytes");
            RunExit::Limit
        }
    }
}

#[cfg(test)]
mod tests {
    use super::plan::{
        build_stale_list, disk_planning_join_failure, fetch_deprecated, hash_deprecated_list,
        normalize_deprecated, purge_planning_join_failure, reuse_from_latest,
    };
    use super::{
        RunExit, Summary, apply_run_flags, failed_file_outranks_limit, finish, note_failed,
        note_stopped, phases, prepare_install, purge_delete_join_failure, spawn_blocking_traced,
    };
    use crate::Biz;
    use crate::hyp::HypClient;
    use crate::retry::BackoffPolicy;
    use crate::sophon::SophonChunkFile;
    use std::path::PathBuf;
    use std::sync::atomic::Ordering;

    /// A blocking task still reaches the caller's scoped subscriber: the pool
    /// thread has no thread-local dispatcher, and the cleanup passes log the
    /// deletes they perform.
    #[tokio::test(flavor = "current_thread")]
    async fn a_blocking_task_keeps_the_callers_subscriber() {
        let (_, logs) = girpr_log::test_support::logs_of_async(async {
            spawn_blocking_traced(|| tracing::info!("blocking line"))
                .await
                .unwrap();
        })
        .await;
        assert!(logs.contains("blocking line"), "{logs}");
    }

    /// `spawn_blocking_traced` spawns eagerly: the closure runs before its
    /// handle is awaited, which is what lets a caller start a read alongside
    /// other work and collect it later.
    ///
    /// The receive is the proof: a handle that only spawned on `await` would
    /// leave it to time out. The deadline is a guard against hanging the suite,
    /// not a timing bound, because the closure signals as soon as it runs.
    #[tokio::test]
    async fn a_blocking_task_starts_before_its_handle_is_awaited() {
        const RECEIVE_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = spawn_blocking_traced(move || {
            tx.send(()).expect("the test receiver is alive");
        });

        // Nothing has awaited `handle` yet.
        rx.recv_timeout(RECEIVE_WAIT)
            .expect("the blocking closure ran before its handle was awaited");

        handle.await.expect("the blocking task finishes");
    }

    /// Each single-task join site outside the bounded window keeps its
    /// existing prefix and write class, and reports the lost task's payload
    /// under its own label: a string payload as-is, a non-string payload
    /// marked with the fallback and its type. A cancelled task is reported
    /// as cancelled, never as a panic.
    #[tokio::test]
    async fn single_task_join_failures_keep_their_prefix_label_and_write_class() {
        type JoinFailure = fn(tokio::task::JoinError) -> crate::config::RunFailure;
        let sites: [(&str, JoinFailure, &str, &str); 3] = [
            (
                "disk planning",
                disk_planning_join_failure,
                "disk planning task failed before any write:",
                "the disk planning task panicked:",
            ),
            (
                "purge planning",
                purge_planning_join_failure,
                "purge planning task failed before any delete:",
                "the purge planning task panicked:",
            ),
            (
                "purge delete",
                purge_delete_join_failure,
                "purge delete task failed before the repair:",
                "the purge delete task panicked:",
            ),
        ];

        for (site, join_failure, prefix, label) in sites {
            // A string panic keeps its payload, under the site's prefix and label.
            let task = tokio::spawn(async move { panic!("{site} exploded") });
            let error = task.await.expect_err("the task panicked");
            let failure = join_failure(error);
            assert_eq!(failure.exit_code, RunExit::Write, "{site}");
            let text = format!("{failure:#}");
            assert!(
                text.starts_with(&format!("{prefix} {label}")),
                "{site}: the failure keeps its prefix and label: {text}"
            );
            assert!(
                text.contains(&format!("{site} exploded")),
                "{site}: the payload is kept, not the generic task label: {text}"
            );

            // A non-string panic is marked with the fallback and its payload type.
            let task = tokio::spawn(async { std::panic::panic_any(42u32) });
            let error = task.await.expect_err("the task panicked");
            let failure = join_failure(error);
            assert_eq!(failure.exit_code, RunExit::Write, "{site}");
            let text = format!("{failure:#}");
            assert!(
                text.starts_with(&format!("{prefix} {label}")),
                "{site}: the failure keeps its prefix and label: {text}"
            );
            assert!(
                text.contains(girpr_async_join::DEFAULT_FALLBACK) && text.contains("TypeId"),
                "{site}: a non-string payload is marked, not silently the fallback: {text}"
            );
        }

        // A cancelled task is not a panic, and keeps the same write class.
        let task = tokio::spawn(std::future::pending::<()>());
        task.abort();
        let error = task.await.expect_err("an aborted task fails to join");
        let failure = disk_planning_join_failure(error);
        assert_eq!(failure.exit_code, RunExit::Write);
        let text = format!("{failure:#}");
        assert!(
            text.starts_with(
                "disk planning task failed before any write: \
                 the disk planning task was cancelled:"
            ),
            "a cancelled task is not reported as a panic: {text}"
        );
        assert!(
            !text.contains("the disk planning task panicked"),
            "a cancelled task is not reported as a panic: {text}"
        );
    }

    /// `SUMMARY`'s `stopped=` names the **first** ceiling to bind: a later
    /// phase that also hits one must not rewrite the answer.
    #[test]
    fn the_first_ceiling_to_bind_keeps_the_stopped_flag() {
        let mut summary = Summary::new();
        note_stopped(&mut summary, "--max-write-bytes");
        note_stopped(&mut summary, "--max-delete-bytes");
        assert_eq!(summary.flags.stopped, Some("--max-write-bytes"));
    }

    /// A failed unit is counted and tallied exactly once; the run aborts only
    /// when fail-fast is armed, so other failures let the window continue.
    #[test]
    fn note_failed_counts_tallies_and_aborts_only_on_fail_fast() {
        let summary = Summary::new();
        let mut tallied = false;
        note_failed(&summary, || tallied = true);
        assert!(tallied, "the caller's tally runs with the tick");
        assert_eq!(summary.files_failed.load(Ordering::Relaxed), 1);
        assert!(!summary.aborted(), "no abort without fail-fast");

        let mut fast = Summary::new();
        fast.set_fail_fast(true);
        note_failed(&fast, || {});
        assert_eq!(fast.files_failed.load(Ordering::Relaxed), 1);
        assert!(fast.aborted(), "fail-fast aborts after the tick");
    }

    /// `persistent=failed` names persistent work only: a base-file failure
    /// (global `files_failed > 0` with no persistent failure folded) leaves
    /// the plan's status word untouched, and a folded persistent failure
    /// replaces it.
    #[test]
    fn a_base_only_failure_does_not_mark_the_persistent_tier_failed() {
        let mut ctx = crate::test_support::ctx_default(PathBuf::from("game"));
        ctx.with_persistent = true;
        let mut summary = Summary::new();
        summary.flags.persistent = Some("published");
        summary.flags.persistent_files = Some(1);
        summary.flags.persistent_repaired = Some(0);
        summary.flags.persistent_failed = Some(0);
        summary.tick_outcome(crate::report::Outcome::Failed);

        let limit = apply_run_flags(&ctx, &mut summary);
        assert!(limit.is_none(), "no ceiling was installed on this summary");
        assert_eq!(
            summary.flags.persistent,
            Some("published"),
            "a base-only failure is not a persistent failure"
        );

        summary.flags.persistent_failed = Some(1);
        apply_run_flags(&ctx, &mut summary);
        assert_eq!(summary.flags.persistent, Some("failed"));
    }

    /// The latest-manifest shortcut needs a usable local build as well as tag
    /// equality. Without it the published `local_manifest=unavailable` and
    /// "full-fetch fallback" must stay truthful: no latest-derived reuse map,
    /// so every chunk downloads as the run announced.
    #[test]
    fn the_latest_reuse_shortcut_requires_a_local_build() {
        assert!(reuse_from_latest(Some("5.0.0"), "5.0.0", true));
        assert!(!reuse_from_latest(Some("5.0.0"), "5.0.0", false));
        assert!(!reuse_from_latest(Some("4.9.0"), "5.0.0", true));
        assert!(!reuse_from_latest(None, "5.0.0", true));
    }

    /// A failed file is exit 3 even when a ceiling also stopped the run; the
    /// ceiling is still recorded in `SUMMARY` by `apply_run_flags`.
    #[test]
    fn a_failed_file_outranks_a_runtime_ceiling() {
        assert_eq!(
            failed_file_outranks_limit(1, Some(RunExit::Limit)),
            Some(RunExit::Write)
        );
        assert_eq!(
            failed_file_outranks_limit(0, Some(RunExit::Limit)),
            Some(RunExit::Limit)
        );
        assert_eq!(failed_file_outranks_limit(0, None), None);
        assert_eq!(
            failed_file_outranks_limit(3, None),
            Some(RunExit::Write),
            "a failure needs no ceiling to be a write-class exit"
        );
    }

    /// A clean post-phase is success; only a delete ceiling is a limit.
    #[test]
    fn the_post_outcomes_keep_their_documented_codes() {
        let cases = [
            (phases::post::PostOutcome::Ok, RunExit::Success),
            (phases::post::PostOutcome::DeletedNothing, RunExit::Success),
            (phases::post::PostOutcome::DeleteCeiling, RunExit::Limit),
        ];
        for (outcome, expected) in cases {
            let mut summary = Summary::new();
            assert_eq!(finish(outcome, &mut summary), expected);
        }
    }

    /// The deprecated list is normalised in place and keeps its order, while a
    /// name that is not a plain relative path is dropped and warned about: the
    /// list is a delete sink, so an absolute or escaping name must never reach
    /// it.
    #[test]
    fn deprecated_names_are_normalised_and_unsafe_ones_dropped() {
        let mut list = vec![
            "old\\legacy.dll".to_string(),
            "../victim.dll".to_string(),
            "./kept//file.dat".to_string(),
            "/abs/evil.dll".to_string(),
            "other\\stale.bin".to_string(),
            "C:/abs/evil.dll".to_string(),
            "a//b\\c.dat".to_string(),
        ];

        let logs = crate::repair::test_support::logs_of(|| normalize_deprecated(&mut list));

        assert_eq!(
            list,
            vec![
                "old/legacy.dll",
                "kept/file.dat",
                "other/stale.bin",
                "a/b/c.dat",
            ],
            "survivors keep their input order and take the / form"
        );
        assert_eq!(
            logs.matches("deprecated path is not a plain relative path; ignored")
                .count(),
            3,
            "each dropped name warns exactly once: {logs}"
        );
        for dropped in ["../victim.dll", "/abs/evil.dll", "C:/abs/evil.dll"] {
            assert!(
                logs.contains(dropped),
                "the warning names the dropped path {dropped:?}: {logs}"
            );
        }
    }

    /// The fetch path normalises the server's names before they reach the
    /// post-phase: unsafe entries never enter the delete list, and the
    /// survivors are in `/` form. Calling the helper directly would not catch
    /// a fetch that skipped it.
    #[tokio::test]
    async fn fetch_deprecated_normalises_the_server_list() {
        let server = crate::test_http::serve_bodies(vec![
            r#"{"retcode":0,"message":"OK","data":{"deprecated_file_configs":[{"deprecated_files":[{"name":"old\\legacy.dll"},{"name":"../victim.dll"},{"name":"./kept//file.dat"},{"name":"/abs/evil.dll"},{"name":"a//b\\c.dat"}]}]}}"#,
        ])
        .await;
        let hyp = HypClient::new_with_bases(
            Biz::Hk4eGlobal,
            server.uri(),
            "http://sophon.test/api".into(),
            BackoffPolicy::none(),
        )
        .expect("build the stub client");

        let list = fetch_deprecated(&hyp)
            .await
            .expect("the server answered successfully");

        assert_eq!(
            &list[..],
            ["old/legacy.dll", "kept/file.dat", "a/b/c.dat"],
            "the fetch drops unsafe names and hands on / forms in input order"
        );
    }

    /// A failed deprecated fetch is `None`, not an empty success: only a real
    /// answer may become an identity observation.
    #[tokio::test]
    async fn fetch_deprecated_reports_failure_as_none() {
        let server = crate::test_http::serve_bodies(vec![
            r#"{"retcode":-1,"message":"busy","data":null}"#,
            r#"{"retcode":-1,"message":"busy","data":null}"#,
        ])
        .await;
        let hyp = HypClient::new_with_bases(
            Biz::Hk4eGlobal,
            server.uri(),
            "http://sophon.test/api".into(),
            BackoffPolicy::none(),
        )
        .expect("build the stub client");
        assert!(fetch_deprecated(&hyp).await.is_none());
    }

    /// The content hash is over normalized names in fetch order, length-prefixed
    /// so distinct lists cannot collide by concatenation.
    #[test]
    fn deprecated_list_hash_depends_on_the_exact_normalized_list() {
        let one = vec!["ab".to_string(), "c".to_string()];
        let two = vec!["a".to_string(), "bc".to_string()];
        assert_ne!(hash_deprecated_list(&one), hash_deprecated_list(&two));
        assert_eq!(
            hash_deprecated_list(&one),
            hash_deprecated_list(&one.clone())
        );
        assert_ne!(hash_deprecated_list(&[]), hash_deprecated_list(&one));
    }

    /// The sweep target is the union of both advisory lists, minus whatever the
    /// live chunk manifests still carry. The keep set comes from the fetched
    /// manifests only, duplicates keep their first sighting, and a live path
    /// spelled with `\` still exempts the `/` target.
    #[test]
    fn the_stale_target_unions_both_lists_and_exempts_live_paths() {
        fn live(rel: &str) -> SophonChunkFile {
            SophonChunkFile {
                file: rel.to_string(),
                ..Default::default()
            }
        }

        let deprecated: Vec<String> = ["old/legacy.dll", "game/kept.dat", "shared.dat"]
            .into_iter()
            .map(String::from)
            .collect();
        // Patch paths arrive already normalised from `fetch_patch_deletes`;
        // the live manifest below deliberately spells its copy with `\`.
        let patch = vec![
            "stale/patch.dat".to_string(),
            "shared.dat".to_string(),
            "game/kept.dat".to_string(),
        ];
        let per_manifest = vec![
            (
                "game".to_string(),
                vec![live("game\\kept.dat"), live("live.dat")],
            ),
            ("en-us".to_string(), vec![live("en-us/old.dat")]),
        ];

        let stale = build_stale_list(deprecated.into(), patch, &per_manifest);

        assert_eq!(
            &stale[..],
            ["old/legacy.dll", "shared.dat", "stale/patch.dat"],
            "both lists contribute, live paths are kept, first sighting wins"
        );
    }

    /// A stale entry that differs from a live path only in case names the same
    /// file where the filesystem folds case, so it must be exempt — and two
    /// stale spellings of one file must be attempted once. On a case-sensitive
    /// host the variants are distinct paths and each survives on its own.
    #[test]
    fn a_case_variant_of_a_live_path_is_exempt_and_deduped() {
        fn live(rel: &str) -> SophonChunkFile {
            SophonChunkFile {
                file: rel.to_string(),
                ..Default::default()
            }
        }

        let deprecated: Vec<String> = vec!["GAME/FOO.DAT".to_string()];
        let patch = vec!["dup.dat".to_string(), "DUP.DAT".to_string()];
        let per_manifest = vec![("game".to_string(), vec![live("game/foo.dat")])];

        let stale = build_stale_list(deprecated.into(), patch, &per_manifest);

        if cfg!(windows) {
            assert_eq!(
                &stale[..],
                ["dup.dat"],
                "the case-variant live path is exempt and the duplicate is attempted once"
            );
        } else {
            assert_eq!(
                &stale[..],
                ["GAME/FOO.DAT", "dup.dat", "DUP.DAT"],
                "on a case-sensitive host each spelling is a distinct path"
            );
        }
    }

    /// A failed `create_dir_all` is a write-path failure (exit 3), not a bad
    /// request. The refusal carries the path and the underlying OS error so
    /// the caller can tell a full disk or a permissions problem from a typo.
    #[test]
    fn a_failed_game_dir_creation_is_a_write_failure_naming_the_path() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_repair", "mkdir_fail");
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, b"not a directory").expect("a regular file, not a directory");
        let game_dir = blocker.join("child");

        let ctx = crate::test_support::ctx_default(game_dir.clone());

        let err = prepare_install(&ctx, game_dir.clone(), false)
            .expect_err("a path under a regular file cannot be created");
        assert_eq!(err.exit_code, RunExit::Write);
        let msg = format!("{err:#}");
        assert!(msg.contains("create game dir"), "{msg}");
        assert!(
            msg.contains(game_dir.to_string_lossy().as_ref()),
            "the refusal names the path: {msg}"
        );
    }
}
