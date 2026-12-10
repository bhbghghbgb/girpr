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
pub mod purge;
pub mod reuse;
pub mod scan;
pub mod scope;
pub(crate) mod session;
#[cfg(test)]
pub(crate) mod test_support;

use girpr_repair_plan::{PurgePlan, RepairPlan};
pub use phases::metadata::Meta;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use anyhow::Context;

// The plan values and their pure decisions live in an acyclic leaf. This module
// keeps only the I/O, fetch, walk and publish policies that consume them.
use girpr_persistent_plan::ManifestInput;
use girpr_repair_plan::{
    DownloadEstimate, LocalChunkMap, PlanSummaryValues, PurgeKeys, check_scope_selection,
};

// The single-writer lock lives in its own leaf crate, so a repair-phase edit
// leaves it cached and a lock-only test target can skip the product facade.
use girpr_lock as lock;

use crate::config::{RunCtx, RunExit, RunFailure};
use crate::hyp::HypClient;
use crate::phase::PhaseTimer;
use crate::report::{self, Outcome, Summary};
use crate::sophon::SophonChunkFile;
use crate::util;

use phases::manifest::ManifestBudget;
use phases::{manifest, metadata};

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
    let outcome = match plan_phase(&ctx, &mut summary, &mut session).await {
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

/// The plan half: decide everything, touch nothing.
///
/// Metadata → `REPORT` → manifests → `build_plan` → the purge plan → the stale
/// sweep target → the scan → the ceilings → `--print-plan` / `--plan-out`.
/// The two early exits here (`--print-plan` success, a scope ceiling) are
/// [`PlanOutcome::Finished`]; the run never reaches `create_dir_all`.
///
/// `summary` arrives empty and leaves with the plan-phase flags and totals set;
/// `--plan-out` is the one write this half performs. It is the requested
/// artifact, and it lands before the execute half so a write failure is exit `3`
/// with nothing in the install mutated.
async fn plan_phase(
    ctx: &RunCtx,
    summary: &mut Summary,
    session: &mut session::Session,
) -> Result<PlanOutcome, RunFailure> {
    // Read-only modes must not write anything: `--dry-run` logs actions only,
    // `--check-only` verifies only.
    // NOTE: `game_dir` is NOT created here. `create_dir_all` lives in the
    // execution phase so a run that refuses before doing any work leaves no
    // directory behind. Reads tolerate a missing dir, so the plan phase can
    // proceed against it.
    // Canonicalize once here and keep the answer: a successful canonicalize is
    // idempotent, so the root can take the canonical form directly instead of
    // resolving the same base a second time.
    let (game_dir, game_dir_canonical) = match ctx.game_dir.canonicalize() {
        Ok(canonical) => (canonical, true),
        Err(_) => (ctx.game_dir.clone(), false),
    };
    // Resolve the install root once for the plan-phase callers. `None` means
    // the base itself could not be resolved; those callers then fall back to
    // `contained_join`, so a refusal stays per file and keeps its message.
    let root = if game_dir_canonical {
        Some(util::PathRoot::new_canonical(&game_dir))
    } else {
        util::PathRoot::new(&game_dir).ok()
    };

    // NOTE: no unconditional temp sweep. All cleanup is the single
    // Collapse-style files-cleanup (`plan::purge`), run before and/or
    // after patching only when the corresponding flag is set.
    // `--purge-before` and `--purge-after` delete the same things; only the
    // timing differs.

    // 1 + 2 + 2.5. local state, server metadata, and the begin report.
    let meta = fetch_and_report(ctx, &game_dir).await?;

    // 3. manifests (latest, per-manifest prefix kept), local chunk map and both
    // best-effort stale lists — four independent network phases under one
    // shared client and budget. The sweep target is derived here, before any
    // write, by subtracting every live chunk path from their union. The two
    // observed identity values (deprecated-list hash, patch-build identity)
    // come back with them; they are the last best-effort answers this run gets.
    let http = meta.hyp.http();
    let (per_manifest, local_map, stale, persistent_fetched, observations) =
        fetch_plan_network(ctx, &meta, &http, summary).await?;

    // Fold the already-fetched values into per-manifest identities and the
    // verified-rel owner map. This is pure: no new request, no full response
    // retained. The persistent plan's asset owners are added inside
    // `build_and_assert_plan`, where that authoritative plan first exists.
    let mut manifest_observations =
        session::manifest_observations_of(&meta, &per_manifest, &observations);

    // The live target check runs here — after every observation is in, still in
    // the plan phase and before any mutation. A roll discards the record and
    // this run proceeds normally; a missing observation never counts as a roll.
    if let Some(recorded) = session.recorded_target() {
        let fresh = session::target_identity_of(ctx, &meta, &observations);
        let differences = session::identity_differences(&fresh, recorded);
        if !differences.is_empty() {
            tracing::warn!(
                fields = %differences.join(", "),
                "fast-resume record discarded: the live target rolled"
            );
            let discarded = session.note_target_roll();
            // The roll is a flag-only `SUMMARY` key on an opted-in run. Set it
            // here as well as in `finish_with_store` so a plan-half exit (a
            // ceiling, or `--print-plan`) reports the discard too.
            if ctx.fast_resume || ctx.resume {
                summary.flags.resume_state = Some("discarded");
                summary.flags.resume_skipped = Some(0);
            }
            // `--fast-resume` records the new target; its CLI config is still
            // current. `--resume` must stay discarded: its config came from
            // the record just deleted and has to be re-supplied next time.
            // A roll whose discard failed (sidecar held, undeletable file)
            // also stays discarded: starting fresh over the surviving
            // record is exactly the merge this guard exists to prevent.
            if ctx.fast_resume && discarded {
                session.fresh_after_roll();
            }
        }
    }

    // Per-manifest roll: compare the fresh identities with the ones the
    // record holds. This runs only for a still-reused record — a whole-record
    // roll above has already discarded it and cleared its identities. A key
    // whose digest changed, or a required-family key that disappeared, drops
    // only that manifest's verified rows; a brand-new key adds an identity
    // row and drops nothing. The best-effort `patch:patch` observation is
    // carried forward by `store` when its fetch failed, so its absence is not
    // a roll. No database delete and no `resume_state=discarded` here: under
    // `--resume` the run continues with the same config and record.
    if matches!(session.mode, session::SessionMode::Reuse { .. }) {
        let roll = session::manifest_roll_of(&manifest_observations, session.recorded_manifests());
        if roll.identities_changed {
            session.manifest_rolled = true;
        }
        if !roll.changed.is_empty() {
            let dropped = session.note_manifest_roll(&roll.changed);
            // Match the stat guard: a read-only or plan-only run must not
            // queue a delete it will never commit.
            if !ctx.readonly() && !ctx.print_plan && !ctx.purge_only {
                session.dropped_rows.extend(dropped);
            }
        }
    }

    // 4. work list, purge candidates, scan, estimates, and the ceilings —
    // everything decided before a byte is written. The stale sweep target was
    // already derived in step 3; only its use happens here.
    let Some(work) = build_and_assert_plan(PlanInputs {
        ctx,
        summary,
        session,
        game_dir: &game_dir,
        root: root.as_ref(),
        meta: &meta,
        per_manifest,
        local_map: &local_map,
        stale,
        persistent_fetched,
        manifest_observations: &mut manifest_observations,
    })
    .await?
    else {
        // A limit, returned rather than raised: it is "the run failed", not
        // "the run was misconfigured", and routing it through the normal return
        // gives every exit path one uniform SUMMARY tail.
        // Nothing has been written at this point — no directory created, no
        // `_tmp` opened, no file deleted, no `config.ini` touched.
        return Ok(PlanOutcome::Finished(RunExit::Limit));
    };

    // 4.7 `--print-plan` / `--plan-out`: report the whole plan and stop.
    // Read-only by construction — this returns before `create_dir_all`, so no
    // `game_dir`, no `_tmp`, no delete, no `config.ini` write. It does **not**
    // imply `--check-only`: it answers "what would you do", not "what is wrong".
    //
    // The ceilings above still apply, and still trip here: narrowing what is
    // verified is not a licence to skip the assertion.
    //
    // The document is published after the purge candidates were walked, so an
    // in-install `--plan-out` is not among them: `--purge-before` executes that
    // exact pre-flight set and leaves the document in place, while the
    // post-repair re-plan sees it as any other extra file.
    publish_plan(ctx, &work).await?;
    if ctx.print_plan {
        return Ok(PlanOutcome::Finished(RunExit::Success));
    }

    // Only a writable session that opted in gets a recorder. A plain,
    // read-only, discarded or plan-only run carries `None`, so every file task
    // takes the no-op branch and an unflagged run is unchanged. The recorder
    // is handed the owners map here so its call sites only ever pass a rel and
    // an outcome: an unowned rel is skipped, never stored with a guess.
    let recorder = session.should_store().then(|| {
        Arc::new(Mutex::new(session::SessionRecorder::new(
            manifest_observations.owners.clone(),
        )))
    });
    Ok(PlanOutcome::Ready(Box::new(PlanPhase {
        game_dir,
        meta,
        http,
        filtered_plan: work.filtered_plan,
        purge_plan: work.purge_plan.map(Arc::new),
        purge_keys: work.purge_keys,
        scan: work.scan,
        stale: work.stale,
        local_map,
        persistent: work.persistent,
        recorder,
        observations,
        manifest_observations,
    })))
}

/// The plan half's decision, before `--print-plan` / `--plan-out` publish it.
///
/// This is an output bag for [`build_and_assert_plan`], not a new phase: the
/// caller hands it straight to [`publish_plan`] and then to [`PlanPhase`].
struct PlanWork {
    /// The unfiltered work list: `SUMMARY total`, purge keep inputs and
    /// `--plan-out` / `--print-plan` all read this, never the filtered view.
    plan: Arc<RepairPlan>,
    /// The view the scan, the estimate and the unit executor read. Identical to
    /// `plan` unless a reused session's stat guard removed verified rows.
    filtered_plan: Arc<RepairPlan>,
    purge_plan: Option<PurgePlan>,
    purge_keys: Option<Arc<PurgeKeys>>,
    stale: Arc<[String]>,
    scan: Option<Arc<ScanReport>>,
    /// The per-file download estimate, owned by the `girpr-repair-plan` leaf.
    /// One derivation feeds both the `PLAN` total and the `--plan-out` document.
    estimate: DownloadEstimate,
    /// The disk figures, computed by a blocking task started alongside the scan
    /// so its per-file stat pass overlaps the scan's reads instead of following
    /// them. `None` when neither `--print-plan` nor `--plan-out` needs them.
    disk: Option<scope::report::DiskPlan>,
    /// The persistent tier's decided work, when `--with-persistent` was passed.
    persistent: Option<Arc<persistent::PersistentState>>,
}

/// Steps 1 + 2 of the plan half: local state and server metadata, then the
/// begin report to stdout (mirrored to log), so a stdout parser sees what is on
/// disk and what it will become before any repair starts.
async fn fetch_and_report(ctx: &RunCtx, game_dir: &Path) -> Result<Meta, RunFailure> {
    let timer = PhaseTimer::start("metadata");
    let mut meta = metadata::fetch(ctx, game_dir).await?;
    // The persistent query is part of the plan half: it touches nothing. It
    // runs whenever the flag is set, `--purge-only` included: the dispatcher
    // and its manifests are needed only to widen the purge keep set, so files
    // the manifests expect survive a cleanup-only run. No marker or mirror is
    // published in that mode (the post-phase guard), so the version claim is
    // unchanged. An unflagged run never constructs the provider at all.
    if ctx.with_persistent {
        let http = meta.hyp.http();
        meta.dispatch = Some(persistent::query(ctx, &meta.latest, &http).await?);
    }
    timer.finish();
    report::emit(
        &report::report_record(&report::ReportProvenance {
            local_version: &meta.local_version,
            latest_version: &meta.latest,
            biz: ctx.biz.as_str(),
            exe_file_name: meta.config.exe_file_name.as_str(),
            default_download_mode: meta.config.default_download_mode.as_str(),
            branch: meta.branch.branch.as_str(),
            package_id: meta.branch.package_id.as_str(),
            build_id: meta.latest_build.build_id.as_str(),
            diff_tags: meta.branch.diff_tags.as_slice(),
            audio_langs: &meta.audio,
        }),
        ctx.output,
    );

    // A metadata/network failure returned above never reaches here and
    // therefore never touches the record. The live identity comparison waits
    // for the plan-phase network fetch in `plan_phase`, so it can include the
    // deprecated-list hash and the patch-build identity as well; under
    // `--resume` a roll leaves the loaded config in `ctx` for this invocation
    // only and the next run must be re-issued as a normal flagged run.
    Ok(meta)
}

/// Whether the up-to-date-install shortcut may rebuild the reuse map from the
/// latest manifests. Both tag equality and a usable local build are required:
/// when the local lookup failed or its tag mismatched, the run has already
/// published `local_manifest=unavailable` and a "full-fetch fallback", so no
/// latest-derived map may be built — the announced full fetch must happen.
fn reuse_from_latest(local_version: Option<&str>, latest: &str, local_build: bool) -> bool {
    local_version == Some(latest) && local_build
}

/// Step 3: the latest manifests (with each manifest's chunk URL prefix kept),
/// the local chunk-reuse map, and the two advisory stale inputs.
///
/// These are four independent network requests: none consumes another's output,
/// and both stale lists are best-effort. They are started together under one
/// shared client (the manifest fetches use `http`, a clone of the metadata
/// client's pool; the two advisory fetches use the same pool through
/// `meta.hyp`) and one shared [`ManifestBudget`], so the wall-clock is the
/// slowest phase rather than their sum and the peak decoded-manifest memory is
/// unchanged. `try_join!` keeps `fetch_latest`'s fatal error short-circuiting
/// the others; the best-effort phases are wrapped so their success is never
/// mistaken for a reason to fail the run.
///
/// Once the manifests are in hand the stale inputs are folded into one list:
/// the legacy deprecated names and the patch-build deletes are unioned, and any
/// path still present in a fetched live chunk manifest is subtracted. That
/// cross-check uses the live manifests, not the patch manifest's own patch
/// list, and compares `clean_rel`-normalised paths under the folded identity
/// the files-cleanup uses. Nothing here decides
/// whether a delete happens — it only decides what the sweep may target.
async fn fetch_plan_network(
    ctx: &RunCtx,
    meta: &Meta,
    http: &reqwest::Client,
    summary: &mut Summary,
) -> Result<
    (
        Vec<(String, Vec<SophonChunkFile>)>,
        Arc<LocalChunkMap>,
        Arc<[String]>,
        Vec<ManifestInput>,
        session::TargetObservations,
    ),
    RunFailure,
> {
    let timer = PhaseTimer::start("manifest");
    let backoff = &ctx.backoff;
    let budget = ManifestBudget::new();
    // The persistent branch is required, not best-effort: a failed manifest
    // fails the run with exit 2. It charges the same reserved pool as the
    // latest fan-out, so a patch burst cannot take its slots. It is absent
    // unless the query above ran.
    let persistent_dispatch = meta.dispatch.as_ref();
    let persistent_budget = budget.clone();
    let patch_budget = budget.clone();

    // An installed version that already equals `latest` describes the same
    // build the plan was fetched from. Its local manifest fan-out would
    // re-download and re-decode those exact bytes, so skip it and rebuild the
    // reuse map from the latest file lists below. The `getBuild(local)` lookup
    // still runs above, so its tag check, failure text and the published
    // `local_manifest` flag are unchanged. A missing or mismatched local build
    // keeps the documented full-fetch fallback honest instead of silently
    // reusing chunks from the latest manifests.
    let current_install = reuse_from_latest(
        meta.local_version.as_deref(),
        &meta.latest,
        meta.local_build.is_some(),
    );
    let (
        per_manifest,
        fetched_local_map,
        deprecated,
        (patch_deletes, patch_identity),
        persistent_fetched,
    ) = tokio::try_join!(
        manifest::fetch_latest(
            http,
            backoff,
            &meta.latest_build,
            &meta.audio,
            &meta.ignore,
            &meta.blacklist,
            &ctx.path_scope,
            ctx.jobs,
            budget.clone(),
        ),
        async {
            Ok::<_, RunFailure>(if current_install {
                LocalChunkMap::new()
            } else {
                manifest::local_reuse_map(
                    http,
                    backoff,
                    meta.local_build.as_ref(),
                    &meta.audio,
                    &meta.ignore,
                    ctx.jobs,
                    budget.clone(),
                )
                .await
            })
        },
        async { Ok::<_, RunFailure>(load_deprecated(ctx, meta).await) },
        async {
            // Same gate as the legacy list: neither read-only mode reaches the
            // sweep, so neither needs a patch-build round-trip. A skipped or
            // failed fetch contributes no paths and — importantly — no identity:
            // absence is never positive evidence for a target roll.
            if ctx.print_plan || ctx.check_only {
                tracing::debug!("read-only mode: not fetching the patch-build delete list");
                return Ok::<_, RunFailure>((Vec::new(), None));
            }
            Ok::<_, RunFailure>(
                match girpr_fetch::sophon::fetch_patch_deletes_with_identity(
                    &meta.hyp,
                    backoff,
                    &meta.branch,
                    &meta.audio,
                    &meta.ignore,
                    &patch_budget,
                )
                .await
                {
                    Ok((list, identity)) => (list, Some(identity)),
                    Err(e) => {
                        tracing::warn!("patch-build delete list unavailable: {e:#}");
                        (Vec::new(), None)
                    }
                },
            )
        },
        async {
            match persistent_dispatch {
                Some(dispatch) => {
                    persistent::fetch_manifests(http, backoff, dispatch, &persistent_budget).await
                }
                None => Ok(Vec::new()),
            }
        },
    )?;
    // A successful fetch yields `Some(list)` even when the list is empty; a
    // skipped or failed one yields `None`. Hash only the former — the response
    // has no version field, so its normalized content is the identity — then
    // hand the names to the sweep as before (absence contributes no paths).
    let observations = session::TargetObservations {
        deprecated_list_hash: deprecated.as_deref().map(hash_deprecated_list),
        patch_build: patch_identity,
    };
    // The live set comes from the chunk manifests that were fetched above, not
    // from the patch manifest's own patch list. Both inputs were normalised at
    // their fetch boundaries; the exemption folds case exactly as the
    // filesystem does, like the files-cleanup's own keep sets.
    let stale = build_stale_list(
        deprecated.unwrap_or_default().into(),
        patch_deletes,
        &per_manifest,
    );
    let reuse_map = if current_install {
        manifest::reuse_map_from_latest(&per_manifest)
    } else {
        fetched_local_map
    };
    let local_map = Arc::new(reuse_map);
    timer.finish();
    // The local manifest loading is the one degradation that changes the
    // reported numbers while leaving the exit code at `0`: with no local build
    // the reuse map is empty, so every chunk downloads and both
    // `download_bytes` and `est_download_bytes` rise. The fallback is correct
    // (`docs/02`: more downloads, never a wrong result) — this only makes the
    // degradation visible on the data plane, so a consumer can tell "reused 8,
    // fetched 2" from "fetched all 10". Emitted only when a local version was
    // known and the lookup was therefore actually attempted, so a fresh install
    // and an unflagged run's line are unaffected.
    if meta.local_version.is_some() {
        summary.flags.local_manifest = Some(if meta.local_build.is_some() {
            "ok"
        } else {
            "unavailable"
        });
    }
    Ok((
        per_manifest,
        local_map,
        stale,
        persistent_fetched,
        observations,
    ))
}

/// SHA-256 of the normalized deprecated names in fetch order.
///
/// Length-prefixed so two different lists cannot collide by concatenation
/// (`["ab", "c"]` vs `["a", "bc"]`). Called only for a successful fetch; an
/// empty list is a real observation with a real hash, unlike a failure.
fn hash_deprecated_list(list: &[String]) -> String {
    let mut bytes = Vec::new();
    for name in list {
        bytes.extend_from_slice(&(name.len() as u64).to_le_bytes());
        bytes.extend_from_slice(name.as_bytes());
    }
    girpr_digest::sha256_hex(&bytes)
}

/// The inputs to [`build_and_assert_plan`]: the values `plan_phase` already
/// resolved, grouped so the signature names one run rather than eight roles.
struct PlanInputs<'a> {
    ctx: &'a RunCtx,
    summary: &'a mut Summary,
    /// The prepared session: the stat guard reads its verified rows in Reuse
    /// mode and queues dropped rows here only for writable runs.
    session: &'a mut session::Session,
    game_dir: &'a Path,
    root: Option<&'a util::PathRoot>,
    meta: &'a Meta,
    per_manifest: Vec<(String, Vec<SophonChunkFile>)>,
    local_map: &'a Arc<LocalChunkMap>,
    /// The decided sweep target fetched and folded in step 3; passed through to
    /// the plan so step 4 only decides how it is used.
    stale: Arc<[String]>,
    /// The three fetched-and-verified persistent manifests, when the query ran.
    persistent_fetched: Vec<ManifestInput>,
    /// The manifest observations to complete with the persistent plan's asset
    /// owners once that plan exists below.
    manifest_observations: &'a mut session::ManifestObservations,
}

/// The disk-planning task's join failure, with its recovered payload under
/// this site's label and prefix.
///
/// The rendering goes through the shared leaf so a panicking task keeps its
/// own message: the task error's `Display` uses the runtime's generic task
/// label (and drops a non-string payload), which is not the text that says
/// why the disk pass failed. The write class is unchanged.
fn disk_planning_join_failure(error: tokio::task::JoinError) -> RunFailure {
    let wording =
        girpr_async_join::Wording::new("disk planning", girpr_async_join::DEFAULT_FALLBACK);
    RunFailure::write(anyhow::anyhow!(
        "disk planning task failed before any write: {}",
        girpr_async_join::join_failure(error, &wording)
    ))
}

/// Step 4: the work list, the purge candidates, the scan, the download
/// estimate, and the scope-of-work ceilings. The stale sweep target is decided
/// in step 3 and only carried through here.
///
/// Returns `Ok(None)` when a ceiling refused the run; the caller owns the
/// [`PlanOutcome::Finished`] return so a helper never hands back an exit code.
///
/// The body is the remaining conceptual steps in order (plan + purge, the
/// include guard, the scan, the estimate + ceilings); each one keeps its own
/// side effects and log lines.
async fn build_and_assert_plan(inputs: PlanInputs<'_>) -> Result<Option<PlanWork>, RunFailure> {
    let PlanInputs {
        ctx,
        summary,
        session,
        game_dir,
        root,
        meta,
        per_manifest,
        local_map,
        stale,
        persistent_fetched,
        manifest_observations,
    } = inputs;

    // Build the persistent plan from already-verified bytes. Its input map is
    // the unfiltered Sophon manifest: a row that collides with a base file the
    // scope hides is still a hotfix. No byte is spent and no file is written.
    let persistent = match meta.dispatch.as_ref() {
        Some(dispatch) => {
            let base_entries = persistent::base_md5_entries(&per_manifest);
            let source = persistent::read_base_hash_source(game_dir, &meta.config.exe_file_name)?;
            let state = persistent::build(
                ctx,
                game_dir,
                &meta.config.exe_file_name,
                &meta.config.audio_pkg_scan_dir,
                dispatch,
                persistent_fetched,
                &base_entries,
                source.as_deref(),
            )?;
            // The authoritative (post-scope) asset rels are the ones the
            // executor may prove. Tag them with their manifest's subsystem so
            // the recorder can attribute a row without guessing. First wins.
            manifest_observations.note_persistent_owners(
                state
                    .plan
                    .assets
                    .iter()
                    .map(|asset| (asset.rel.as_str(), asset.source.as_str())),
            );
            Some(Arc::new(state))
        }
        None => None,
    };
    // Only a purge-enabled run can have a candidate that rescues an empty
    // selection, so only that run needs the post-walk check below. An unpurged
    // run's verdict is decidable the moment the plan exists; it is checked
    // inside `plan_work_and_purge` before the full install walk.
    let purge_wanted = ctx.purge_before || ctx.purge_after || ctx.purge_only || ctx.print_plan;

    // Every key with a `*` glob needs this; the persistent paths join the
    // expected set so a cleanup cannot delete a hotfix or a marker it was told
    // to keep.
    // The plan already owns this sorted, deduped set. Share its allocation
    // instead of copying every rel; the purge task below takes the Arc by value.
    // Without the flag there is no live dispatcher set, but a purge-enabled
    // plain run proves its hotfix rels from the on-disk mirrors an earlier
    // run (or the game) published. The read is gated on `purge_wanted`: a run
    // that never folds purge keys never pays for it.
    let persistent_expected: Arc<[String]> = persistent
        .as_ref()
        .map(|p| Arc::clone(&p.plan.expected_rels))
        .unwrap_or_else(|| {
            if purge_wanted {
                Arc::from(persistent::mirrored_expected_rels(
                    game_dir,
                    &meta.config.exe_file_name,
                ))
            } else {
                Arc::from(Vec::new())
            }
        });

    // A scoped run whose *only* selected files are persistent ones is not an
    // `--include` typo: the base plan is empty by design but there is work to
    // do. The base rule stays untouched for unflagged runs.
    let persistent_selected = persistent
        .as_ref()
        .is_some_and(|p| !p.plan.assets.is_empty());
    // A run with no live dispatcher set proves its hotfix rels from the
    // on-disk mirrors instead; the purge planner uses this to warn about
    // Persistent candidates no mirror lists.
    let mirrored_keep = persistent.is_none();
    let (plan, purge_keys, purge_plan) = plan_work_and_purge(
        ctx,
        summary,
        game_dir,
        meta,
        per_manifest,
        purge_wanted,
        persistent_expected,
        persistent_selected,
        mirrored_keep,
    )
    .await?;

    if purge_wanted && !persistent_selected {
        let purge_candidates = purge_plan.as_ref().map_or(0, |p| p.files.len());
        // The rule and its diagnosis live in the plan leaf; only the mapping to
        // this program's usage error stays here.
        if let Err(e) = check_scope_selection(
            &ctx.path_scope,
            &plan,
            purge_candidates,
            purge_plan.as_ref(),
        ) {
            return Err(RunFailure::usage(anyhow::anyhow!("{}", e.message())));
        }
    }

    // Fast resume: stat every verified row once, then work on the complement
    // of the survivors. `RepairPlan::filter` keeps the files whose rel is in
    // the supplied set, so the set it must be handed here is the *work* —
    // planned files minus the stat-validated (verified, to-be-skipped) ones.
    // The full plan above still answers `SUMMARY total`, the purge keep
    // inputs and plan publishing; only the scan, the estimate, the ceilings
    // and the unit executor see this view. A plain/fresh/discarded run stats
    // nothing and shares the full plan's `Arc`, so its numbers are unchanged.
    let (filtered_plan, skipped) = if matches!(session.mode, session::SessionMode::Reuse { .. }) {
        // `--dry-run`, `--check-only` and `--print-plan` never commit a store,
        // so they must not queue rows for deletion even when the stat fails.
        let queue_drops = !ctx.readonly() && !ctx.print_plan;
        let survivors =
            session::stat_validated_rels(game_dir, root, session, ctx.jobs, queue_drops).await;
        // Fold the full plan once: a survivor that is in the plan is skipped
        // (and counted), every other planned rel is work. A recorded rel that
        // is no longer planned is neither: it must not inflate the count.
        let mut work = HashSet::with_capacity(plan.len());
        let mut skipped = 0usize;
        for file in plan.files() {
            if survivors.contains(&file.rel) {
                skipped += 1;
            } else {
                work.insert(file.rel.clone());
            }
        }
        (Arc::new(plan.filter(&work)), skipped)
    } else {
        (Arc::clone(&plan), 0)
    };
    // These files were proved correct in the recorded session: count them as
    // skipped without reading them. They are still part of the all-in budget,
    // which the unit window rebuilds from its dispatch list plus these
    // pre-counted ticks.
    for _ in 0..skipped {
        summary.tick_outcome(Outcome::Skipped);
    }
    // The store reports this figure separately from the ordinary
    // `files_skipped` counter: it is the contribution of the recorded session
    // alone, and only a successful store adds the `SUMMARY` key.
    session.resume_skipped = skipped as u64;

    // The disk figures stat every planned file, and under `--scan` the scan
    // stats the same files as it reads them. Start the disk pass as a blocking
    // task before the scan so the two O(n) passes overlap on the blocking pool
    // instead of running back to back. They cannot share one stat: the scan
    // follows symlinks for a modification-time guard and uses the length it
    // read, while the disk plan uses `symlink_metadata` for the symlink/dir →
    // temp decision and the on-disk length. Only their wall-clock overlaps;
    // every figure keeps the probe that gives it the right meaning.
    let disk_handle = (ctx.print_plan || ctx.plan_out.is_some()).then(|| {
        let disk_game_dir = game_dir.to_path_buf();
        let disk_root = root.cloned();
        let disk_plan = Arc::clone(&plan);
        let repair_mode = ctx.repair_mode;
        let jobs = ctx.jobs;
        // Raw `spawn_blocking`: `DiskPlan::new` emits only best-effort
        // warnings (a rel that escapes the install, a file that cannot be
        // stat'd). No test drives them through this spawn site; a test that
        // needed to would use `spawn_blocking_traced`.
        tokio::task::spawn_blocking(move || {
            scope::report::DiskPlan::new(
                &disk_game_dir,
                disk_root.as_ref(),
                &disk_plan,
                repair_mode,
                jobs,
            )
        })
    });

    let scan = scan_if_requested(ctx, game_dir, root, &filtered_plan, local_map).await;

    // The estimate is a pure computation; the summary values it derives are
    // written once, here, in the same order and under the same conditions as
    // before. `plan_file_count` keeps the unfiltered base plan while the byte
    // figures describe only the files this run will read. The unit window
    // later refines `total` from the units it dispatches; both figures stay on
    // the base plan here so an early exit (print-plan, ceiling) reports one.
    let (estimate, plan_summary) = estimate_download(
        ctx,
        scan.as_deref(),
        &filtered_plan,
        plan.len() as u64,
        game_dir,
        root,
        local_map,
    );
    if let Some(bytes) = plan_summary.reported_bytes {
        tracing::info!("estimated download: {bytes} bytes");
        summary.flags.plan_download_bytes = Some(bytes);
    }
    if let Some(damaged_chunks) = plan_summary.damaged_chunks {
        summary.flags.damaged_chunks = Some(damaged_chunks);
    }
    // `plan_files=` is base-only; `total` starts on the same base figure so an
    // early exit reports it. The unit window replaces `total` with the all-in
    // tick budget once it knows which units it will dispatch.
    summary.plan_file_count = plan_summary.plan_file_count;
    summary.total = plan_summary.plan_file_count;
    summary.flags.limited = plan_summary.limited;
    if ctx.with_persistent {
        let (files, status, omitted) = match persistent.as_deref() {
            Some(p) => (p.plan.assets.len() as u64, p.status, p.base_hash_omitted),
            None => (0, "skipped", false),
        };
        summary.flags.persistent = Some(status);
        summary.flags.persistent_files = Some(files);
        summary.flags.persistent_repaired = Some(0);
        summary.flags.persistent_failed = Some(0);
        if omitted {
            summary.flags.persistent_base_hash = Some("omitted");
        }
    }
    let (persistent_files, persistent_bytes) = if ctx.purge_only {
        // The state exists only to widen the keep set: a cleanup-only run
        // downloads and repairs no hotfix byte, so a ceiling on that work must
        // not refuse it. The same figures still appear in `SUMMARY` as the
        // plan's size; only the enforcement inputs are zeroed here.
        (0, 0)
    } else {
        persistent
            .as_deref()
            .map_or((0, 0), |p| (p.plan.assets.len() as u64, p.plan.total_bytes))
    };
    if !within_limits(
        ctx,
        &filtered_plan,
        purge_plan.as_ref(),
        estimate.bytes,
        persistent_files,
        persistent_bytes,
    ) {
        // A refusal never publishes a plan; do not leave the speculative disk
        // pass running on the pool after we return.
        if let Some(handle) = &disk_handle {
            handle.abort();
        }
        return Ok(None);
    }

    // The scan (if any) has finished; the disk task has been running alongside
    // it. Await it here, still before anything is written, so its figures are
    // ready to publish without a second stat pass.
    let disk = match disk_handle {
        Some(handle) => Some(handle.await.map_err(disk_planning_join_failure)?),
        None => None,
    };

    Ok(Some(PlanWork {
        plan,
        filtered_plan,
        purge_plan,
        purge_keys,
        stale,
        scan,
        estimate,
        disk,
        persistent,
    }))
}

/// The purge-planning task's join failure, with its recovered payload under
/// this site's label and prefix. The write class is unchanged; see
/// [`disk_planning_join_failure`] for why the rendering goes through the leaf.
fn purge_planning_join_failure(error: tokio::task::JoinError) -> RunFailure {
    let wording =
        girpr_async_join::Wording::new("purge planning", girpr_async_join::DEFAULT_FALLBACK);
    RunFailure::write(anyhow::anyhow!(
        "purge planning task failed before any delete: {}",
        girpr_async_join::join_failure(error, &wording)
    ))
}

/// Step 4.0: the work list and, when a purge will happen, its candidates.
///
/// The `plan` timer covers both, and stops before the include guard and the
/// network work that follow. An unpurged run applies the include guard here,
/// right after the plan is built: with no walk there can be no purge candidate
/// to rescue an empty selection, so a typo must not pay for that walk.
// The inputs are already split by phase: grouping them in a struct would add
// an indirection used once, and the call site reads as the plan's own checklist.
#[allow(clippy::too_many_arguments)]
async fn plan_work_and_purge(
    ctx: &RunCtx,
    summary: &mut Summary,
    game_dir: &Path,
    meta: &Meta,
    per_manifest: Vec<(String, Vec<SophonChunkFile>)>,
    purge_wanted: bool,
    persistent_expected: Arc<[String]>,
    persistent_selected: bool,
    mirrored_keep: bool,
) -> Result<(Arc<RepairPlan>, Option<Arc<PurgeKeys>>, Option<PurgePlan>), RunFailure> {
    let scope = &ctx.path_scope;
    let timer = PhaseTimer::start("plan");
    let plan = Arc::new(
        girpr_repair_plan::build_plan(per_manifest, &meta.blacklist, &meta.latest, scope)
            .map_err(RunFailure::metadata)?,
    );

    // No purge flag means no walk will run, so `purge_candidates` is necessarily
    // 0 and the scope-typo verdict is already final. Refuse now rather than
    // after a full install walk. Passing `None` for the purge plan keeps the
    // exact "matched no file in the live manifest" wording an unpurged run has
    // always produced; the alternative wording belongs to purge-enabled runs,
    // whose post-walk check stays in `build_and_assert_plan`.
    if !purge_wanted
        && !persistent_selected
        && let Err(e) = check_scope_selection(scope, &plan, 0, None)
    {
        return Err(RunFailure::usage(anyhow::anyhow!("{}", e.message())));
    }

    tracing::info!(
        "work list: {} files{}",
        plan.len(),
        if scope.is_active() {
            " (filtered by --include/--exclude)"
        } else {
            ""
        }
    );

    summary.flags.scoped = scope.is_active();

    // 4.1 the purge candidates, planned up front and unconditionally whenever a
    // purge is going to happen — a purge flag, `--print-plan` asking for the
    // numbers, or `--purge-only` (which implies the cleanup) — for the same
    // reason: "how much would this delete?" is only answerable before the first
    // delete. `game_dir` may not exist yet; planning a missing directory yields
    // an empty plan, which is what planning the freshly-created empty directory
    // would have yielded too.
    //
    // This is the union both purge passes act on as far as can be known up
    // front. `post::run` re-checks the ceiling against its own post-repair
    // re-plan, whose candidates could in principle differ — so the bound does
    // not rest on the pipeline's current promise that a successful repair
    // promotes every `*_tmp` it creates.
    // The keep inputs are derived only from the immutable plan and the run's
    // configuration, so fold them once and let both purge passes (and the
    // `--print-plan` numbers) share them. The walked candidates stay
    // per-pass: the filesystem can change between the before and after walks.
    //
    // The fold keys every expected rel with `path_key`, which is proportional
    // to the manifest size (hundreds of milliseconds on a large install). It
    // runs in the same blocking task as the walk, so neither the fold nor the
    // walk occupies an async worker.
    let (purge_keys, purge_plan) = if purge_wanted {
        let purge_game_dir = game_dir.to_path_buf();
        let keys_plan = Arc::clone(&plan);
        let blacklist = meta.blacklist.clone();
        let purge_scope = ctx.path_scope.clone();
        // A plain (mirror-sourced) run proves hotfix rels only for the rows
        // a readable mirror lists. If the walk finds candidates under
        // `Persistent/`, they are by construction unlisted, and they may be
        // hotfix files from an earlier run that this cleanup cannot see;
        // that is warned about from the finished plan below, once, before
        // anything is deleted. A flagged run's live set is authoritative,
        // so it never warns.
        let persistent_prefix = girpr_persistent_plan::data_dir_name(&meta.config.exe_file_name)
            .ok()
            .map(|d| format!("{d}/Persistent/").to_ascii_lowercase());

        // Raw `spawn_blocking`: the walk emits only best-effort diagnostics
        // (a path it could not read, a candidate it could not stat), which
        // nothing asserts through a scoped subscriber. A test that needed them
        // would use `spawn_blocking_traced`.
        let (keys, plan) = tokio::task::spawn_blocking(move || {
            let mut keys = PurgeKeys::new(&keys_plan, purge::keep_set(), &blacklist);
            keys.extend_expected(persistent_expected.iter().map(String::as_str));
            let plan = purge::plan_purge(&purge_game_dir, &keys, &purge_scope);
            (keys, plan)
        })
        .await
        .map_err(purge_planning_join_failure)?;
        // Surface the walk's own counters on the caller thread from the
        // finished plan, never from a rayon worker (those carry a thread-local
        // dispatcher). They are independent of any ceiling: a lower-bound
        // delete total is worth a machine-readable warning even when no
        // `--max-delete-bytes` was asked for. Emitted only when non-zero, so a
        // clean purge leaves `SUMMARY` byte-identical.
        if plan.errors > 0 {
            summary.flags.purge_errors = Some(plan.errors);
        }
        if plan.hidden > 0 {
            summary.flags.purge_hidden = Some(plan.hidden);
        }
        if mirrored_keep && let Some(prefix) = &persistent_prefix {
            let threatened = plan
                .files
                .iter()
                .filter(|c| c.rel.to_ascii_lowercase().starts_with(prefix.as_str()))
                .count();
            if threatened > 0 {
                tracing::warn!(
                    "{threatened} purge candidate(s) under {prefix} are not listed in any \
                     readable Persistent mirror; they may be hotfix files from an earlier \
                     run, which a plain purge cannot see. Pass --with-persistent \
                     --purge-only to protect the live hotfix set instead"
                );
            }
        }
        (Some(Arc::new(keys)), Some(plan))
    } else {
        (None, None)
    };

    timer.finish();
    Ok((plan, purge_keys, purge_plan))
}

// Step 4.2 is now `girpr_repair_plan::check_scope_selection`: the rule and
// its typed diagnosis live with the two plans they decide over. Exit `1` — a
// property of the request — rather than `5`, and the caller owns only the
// mapping to this binary's usage error. Unpurged runs apply it earlier, in
// `plan_work_and_purge`, where the verdict is already final.

/// The legacy deprecated-file list, fetched in step 3 alongside the manifests.
///
/// Fetched in the plan rather than the execute sweep: it is part of what the
/// run will act on. Still best-effort (the list is advisory) and independent of
/// the manifests and the reuse map, so it overlaps with both.
///
/// `--dry-run` needs it because the sweep now runs in a dry run and lists the
/// deletes it would make. `--check-only` and `--print-plan` still skip it:
/// neither reaches the sweep, so the request would only add a network
/// round-trip and throw the answer away. The patch-build fetch in step 3 uses
/// exactly the same gate.
///
/// Those two modes are the whole exclusion. `readonly()` is
/// `dry_run || check_only`, so once `check_only` is excluded the remaining
/// `dry_run || !readonly` reduces to `dry_run || !dry_run` — always true — and
/// the gate is just `!print_plan && !check_only`.
///
/// Overlapping the fetch means a run refused by the step 4.2 scope guard may
/// have made this one advisory request before the refusal. The request is
/// read-only and best-effort, and the guard's outcome and message are unchanged.
///
/// `Some(list)` means the fetch succeeded — even with an empty list — while
/// `None` means it was skipped (read-only mode) or failed. Only `Some` becomes
/// an identity observation; the delete behavior is unchanged either way.
async fn load_deprecated(ctx: &RunCtx, meta: &Meta) -> Option<Vec<String>> {
    let wants_deprecated = !ctx.print_plan && !ctx.check_only;
    if wants_deprecated {
        fetch_deprecated(&meta.hyp).await
    } else {
        tracing::debug!("read-only mode: not fetching the deprecated-file list");
        None
    }
}

/// Fold the two advisory stale inputs into the sweep's target list.
///
/// The legacy deprecated names and the patch-build deletes are unioned in that
/// order, then every path still present in a fetched live chunk manifest is
/// removed. The live set is built from the manifests themselves — not from the
/// patch manifest's own patch list — so a path the new version still ships is
/// never swept even if an old tag asks for its deletion.
///
/// Both inputs were normalised with `clean_rel` at their fetch boundaries.
/// Identity is the folded [`util::path::path_key`] the files-cleanup uses:
/// where the filesystem folds case (Windows) a stale spelling that differs
/// from a live path only in case names the same file, so it is exempt, and
/// case-variant duplicates of one target collapse to their first sighting.
/// No rewrite happens here — the surviving spelling is the first sighting.
/// A live path that cannot be normalised is warned about and dropped from the
/// keep set: an escape is not a path this run could write into the install.
fn build_stale_list(
    deprecated: Arc<[String]>,
    patch_deletes: Vec<String>,
    per_manifest: &[(String, Vec<SophonChunkFile>)],
) -> Arc<[String]> {
    let mut live: HashSet<String> = HashSet::new();
    for (_, files) in per_manifest {
        for file in files {
            match util::clean_rel(&file.file) {
                Ok(rel) => {
                    live.insert(util::path::path_key(&rel));
                }
                Err(e) => {
                    tracing::warn!(
                        path = %file.file,
                        error = %format!("{e:#}"),
                        "live chunk path is not a plain relative path; ignored"
                    );
                }
            }
        }
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut stale: Vec<String> = Vec::new();
    for path in deprecated.iter().chain(patch_deletes.iter()) {
        let key = util::path::path_key(path);
        if live.contains(&key) {
            continue;
        }
        if seen.insert(key) {
            stale.push(path.clone());
        }
    }
    stale.into()
}

/// The scan, when it was asked for. It reads every planned file once and turns
/// the plan's estimates from upper bounds into figures.
async fn scan_if_requested(
    ctx: &RunCtx,
    game_dir: &Path,
    root: Option<&util::PathRoot>,
    plan: &Arc<RepairPlan>,
    local_map: &Arc<LocalChunkMap>,
) -> Option<Arc<ScanReport>> {
    if !ctx.scan {
        return None;
    }
    Some(Arc::new(
        scan::scan_plan(
            game_dir,
            root,
            Arc::clone(plan),
            Arc::clone(local_map),
            ctx.jobs,
        )
        .await,
    ))
}

/// The download estimate and the `SUMMARY` values it derives now live in the
/// `girpr-repair-plan` leaf as [`DownloadEstimate`] and [`PlanSummaryValues`].
///
/// The estimate is exactly `gircap`'s `patch_fetch` formula, but a **lower
/// bound, not a promise**: a local slice that fails its MD5 falls back to a
/// download, so the runtime hard stop still enforces the ceiling. Under
/// `--scan` it is the exact figure for each file's write path, with the mode
/// resolved by the repair-policy leaf. The split is computed once and both
/// consumers fold it: the `PLAN` total and the `--plan-out` document.
fn estimate_download(
    ctx: &RunCtx,
    scan: Option<&ScanReport>,
    plan: &Arc<RepairPlan>,
    plan_file_count: u64,
    game_dir: &Path,
    root: Option<&util::PathRoot>,
    local_map: &Arc<LocalChunkMap>,
) -> (DownloadEstimate, PlanSummaryValues) {
    let by_file = match scan {
        Some(s) => s.est_download_bytes_by_file(plan, game_dir, root, ctx.repair_mode, local_map),
        None => plan.est_download_bytes_by_file(local_map),
    };
    let bytes = by_file
        .iter()
        .fold(0u64, |total, n| total.saturating_add(*n));
    (
        DownloadEstimate { by_file, bytes },
        PlanSummaryValues {
            reported_bytes: ctx.limits.download_bytes.map(|_| bytes),
            damaged_chunks: scan.map(|s| s.damaged_chunks),
            // The full work list, not the filtered one: verified files were
            // counted as skipped above but still belong to the base figure.
            plan_file_count,
            limited: ctx.limits.is_active(),
        },
    )
}

/// === assert: the ceilings, before anything is mutated ===
///
/// Filter → assert → work, in that order. Checking the ceilings *after* the
/// scope filter is what makes them usable at all: before filtering,
/// `--max-files 8` would refuse on every real install.
///
/// Returns `false` when a ceiling refused the run, after logging every hit.
fn within_limits(
    ctx: &RunCtx,
    plan: &Arc<RepairPlan>,
    purge_plan: Option<&PurgePlan>,
    est_download_bytes: u64,
    persistent_files: u64,
    persistent_bytes: u64,
) -> bool {
    let hits = ctx.limits.check_preflight(scope::Preflight {
        plan,
        est_download_bytes,
        purge: purge_plan.filter(|_| !ctx.check_only),
        persistent_files,
        persistent_bytes,
    });
    if hits.is_empty() {
        return true;
    }
    for hit in &hits {
        tracing::error!("limit exceeded: {hit}");
    }
    false
}

/// Step 4.7: publish the plan when `--print-plan` or `--plan-out` asked for it.
///
/// Both consumers of the disk figures need the same table: the `PLAN` line and
/// the `--plan-out` document. Compute it when either was asked for, so the
/// document is written for a run that does the work as well as for
/// `--print-plan`. Publishing reads `work.plan`, the **full** work list: a
/// reused session's verified files are skipped by the scan and the repair
/// loop, but the published artifact still describes the whole install.
#[allow(clippy::expect_used)] // each `disk` use is under a flag that made `build_and_assert_plan` compute it
async fn publish_plan(ctx: &RunCtx, work: &PlanWork) -> Result<(), RunFailure> {
    let plan = &work.plan;
    let purge_plan = work.purge_plan.as_ref();
    let scan = work.scan.as_deref();
    let est_download_by_file = &work.estimate.by_file;
    let est_download_bytes = work.estimate.bytes;
    // The figures were computed by a blocking task started alongside the scan
    // (see `build_and_assert_plan`); publishing itself is now just the two
    // consumers folding the same table. No per-file stat happens here.
    let disk = work.disk.as_ref();
    // Publishing only costs anything when it produces a plan; an ordinary run's
    // call is a no-op and must not add a zero-duration line.
    let timer = (ctx.print_plan || ctx.plan_out.is_some()).then(|| PhaseTimer::start("publish"));
    let persistent_totals =
        work.persistent
            .as_deref()
            .map(|p| scope::report::PersistentPlanTotals {
                files: p.plan.assets.len() as u64,
                bytes: p.plan.total_bytes,
                scan_excludes_persistent: ctx.scan,
                status: p.status,
                assets: p.plan.assets.iter().map(|a| a.rel.clone()).collect(),
                markers: p.plan.marker_paths().map(str::to_owned).collect(),
                mirrors: p.plan.mirrors.iter().map(|(rel, _)| rel.clone()).collect(),
            });
    if ctx.print_plan {
        let totals = scope::report::PlanTotals::new(
            plan,
            purge_plan,
            est_download_bytes,
            ctx.path_scope.is_active(),
            disk.expect("the print-plan branch asks for it"),
            scan.map(|s| s.bytes),
            persistent_totals.clone(),
        );
        // One `PLAN` record, rendered once, so the JSON plane carries one
        // object per event rather than a second line repeating the numbers.
        report::emit(&scope::report::plan_record(&totals), ctx.output);
    }
    // A requested artifact is never silently omitted: the flag promises the
    // plan of a run that does the work, and the same document is written for
    // `--print-plan`. It lands before the execution phase, so a write failure
    // is exit `3` with nothing mutated, the same class as the `--print-plan`
    // write.
    if let Some(out) = ctx.plan_out.as_deref() {
        let doc = scope::report::PlanDocument::new(
            plan,
            purge_plan,
            est_download_by_file,
            disk.expect("the plan-out branch asks for it"),
        );
        let doc = match persistent_totals {
            Some(p) => doc.with_persistent(scope::report::PersistentDocument {
                files: p.files,
                bytes: p.bytes,
                scan_excludes_persistent: p.scan_excludes_persistent,
                scope: p.status,
                assets: p.assets,
                markers: p.markers,
                mirrors: p.mirrors,
            }),
            None => doc,
        };
        doc.write_to(Path::new(out))
            .map_err(|e| RunFailure::write(e.context("write --plan-out")))?;
    }
    if let Some(timer) = timer {
        timer.finish();
    }
    Ok(())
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

/// The server's deprecated-file list, fetched with the rest of the plan.
/// Best-effort: the list is advisory, so a failed call only warns and the run
/// continues with nothing to delete.
///
/// `Some` (even `Some(Vec::new())`) is a successful fetch; `None` is a failure.
/// That distinction feeds the fast-resume identity check: a failure is never
/// positive evidence for a roll, while an empty answer is a real observation.
///
/// Each name is normalised to the `/` form once, here, because the post-phase
/// scope gate and the delete sink must compare the same string. A name that is
/// not a plain relative path is dropped with a warning: it is a delete sink, so
/// it is never followed.
async fn fetch_deprecated(hyp: &HypClient) -> Option<Vec<String>> {
    match hyp.deprecated_files().await {
        Ok(mut list) => {
            // Filter in place: the fetch already allocated the `Vec`, and the
            // retain reuses its buffer instead of collecting the survivors
            // into another one. The caller converts to `Arc<[String]>` once
            // for the sweep; its header cannot reuse the `Vec`'s buffer.
            normalize_deprecated(&mut list);
            Some(list)
        }
        Err(e) => {
            tracing::warn!("deprecated list unavailable: {e:#}");
            None
        }
    }
}

/// Normalise each deprecated name to the `/` form the sweep compares
/// against, dropping (with a warning) anything that is not a plain relative
/// path. The list is a delete sink, so a name that would escape the install is
/// never followed.
fn normalize_deprecated(list: &mut Vec<String>) {
    list.retain_mut(|name| match util::clean_rel(name) {
        Ok(rel) => {
            *name = rel;
            true
        }
        Err(e) => {
            tracing::warn!(
                path = %name,
                error = %format!("{e:#}"),
                "deprecated path is not a plain relative path; ignored"
            );
            false
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{
        RunExit, Summary, apply_run_flags, build_stale_list, disk_planning_join_failure,
        failed_file_outranks_limit, fetch_deprecated, finish, hash_deprecated_list,
        normalize_deprecated, note_failed, note_stopped, phases, prepare_install,
        purge_delete_join_failure, purge_planning_join_failure, reuse_from_latest,
        spawn_blocking_traced,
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
