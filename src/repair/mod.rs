//! The one command, split into phases.
//!
//! [`run`] is the coordinator and holds no logic of its own beyond phase order
//! and the exit-code contract; the work lives in the submodules:
//!
//! | Phase | Module | docs/girpr/repair-chunk-spec.md |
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
mod execute;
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
pub(crate) mod staging_exec;
#[cfg(test)]
pub(crate) mod test_support;

use girpr_repair_plan::{PurgePlan, RepairPlan};
pub use phases::metadata::Meta;

// The unit executor and the persistent/post/metadata modules reach these
// execute-half helpers through this module, as they did when they lived here.
use execute::{install_run_limits, note_failed, spawn_blocking_traced};

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use girpr_chunk_identity::IdentityKey;
use girpr_fetch::sophon::OldFileMap;

// The plan values and their pure decisions live in an acyclic leaf. This module
// keeps only the I/O, fetch, walk and publish policies that consume them.
use girpr_repair_plan::{LocalChunkMap, PurgeKeys};

use crate::config::{RunCtx, RunExit, RunFailure};
use crate::phase::PhaseTimer;
use crate::report::Summary;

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
        Ok(PlanOutcome::Ready(phase)) => {
            execute::execute_phase(&ctx, *phase, summary, &mut session).await
        }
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
    /// The old build's whole-file identities, folded beside `local_map`
    /// from the same effective local manifests (empty when degraded).
    /// Consumed by the plan half's trust filter and stale sweep; carried
    /// so the execute half never re-derives them.
    #[allow(dead_code)] // plan-half trust filter and stale sweep only
    old_files: Arc<OldFileMap>,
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
    /// The staging store at its plan-phase resolved root, when
    /// `--staging-dir` was configured. The execute half threads it into
    /// the unit window on read-only runs and replaces it with the prepared
    /// canonical store (rebuilt from `staging_root` under the store lock)
    /// on writable ones.
    staging: Option<Arc<girpr_staging::StagingStore>>,
    /// The store's plan-time enumeration: every blob identity the tree
    /// spelled when the plan was built. Empty when no store is configured.
    /// Consumed by the plan half's estimates and `PLAN` keys; the execute
    /// half re-checks presence under the lock per unit instead (authoritative
    /// over this snapshot), so it reads nothing here.
    #[allow(dead_code)] // plan-half estimates only; execute re-checks present under the lock
    staged_set: Arc<HashSet<IdentityKey>>,
    /// The staging root as the plan phase resolved it (canonical, or
    /// nearest existing ancestor plus lexical remainder) — the spelling
    /// the store was opened at, carried so the execute half creates,
    /// canonicalizes and overlap-re-checks this resolution instead of
    /// re-deriving it from the user's spelling in `ctx`. `None` when
    /// unconfigured.
    staging_root: Option<PathBuf>,
    /// The stage work list and its totals, walked from the filtered plan
    /// at plan time (distinct missing blobs, first representative wins).
    /// Empty when no store is configured. Consumed by the execute half's
    /// stage-only branch and pre-stage pass.
    stage_work: plan::StageWorkTotals,
    /// Patch candidates by planned rel, derived against the filtered
    /// plan. Empty when no patch build is eligible for this run; the
    /// execute half fetches the bundles below and threads both into the
    /// unit window through `UnitInputs`.
    patch_candidates: Arc<std::collections::HashMap<String, girpr_repair_plan::PatchCandidate>>,
    /// The bundles the candidates slice into, in first-reference order.
    /// Fetched once each by the execute half before the unit window; the
    /// fetch-phase temps live and die with that window.
    patch_bundles: Vec<plan::PatchBundlePlan>,
    /// The disk figures against the filtered plan, when candidates
    /// exist: the patch executor's temp-space gate reads them by
    /// filtered-plan file id. `None` beside an empty candidate map.
    patch_disk: Option<Arc<scope::report::DiskPlan>>,
}

/// How [`plan::plan_phase`] ends.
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
