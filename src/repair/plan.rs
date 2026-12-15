use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use girpr_chunk_cost::nonneg;
use girpr_chunk_identity::{ChunkIdentity, IdentityKey};
use girpr_fetch::sophon::FetchedPatchManifest;
use girpr_repair_policy::RepairMode;
use girpr_staging::StagingError;

use girpr_persistent_plan::ManifestInput;
use girpr_repair_plan::{
    DownloadEstimate, LocalChunkMap, PatchCandidate, PlanSummaryValues, PurgeKeys, PurgePlan,
    RepairPlan, check_scope_selection, select_patch_candidates,
};

use crate::config::{RunCtx, RunExit, RunFailure};
use crate::hyp::{ChunkBuild, GameBranchPackage, HypClient};
use crate::phase::PhaseTimer;
use crate::report::{self, Outcome, Summary};
use crate::sophon::{FetchedManifest, OldFileMap, SophonChunk};
use crate::util;

use super::phases::manifest::ManifestBudget;
use super::phases::{manifest, metadata};
use super::scan::ScanReport;
use super::{
    Meta, PlanOutcome, PlanPhase, persistent, purge, scan, scope, session, spawn_blocking_traced,
};

/// The build a run stages/fetches against: the predownload target when the
/// run selected it, `main` otherwise.
pub(crate) fn effective_build(meta: &Meta) -> &ChunkBuild {
    meta.target_build.as_ref().unwrap_or(&meta.latest_build)
}

/// The branch package serving the effective build: the predownload
/// package when the run selected it, `main` otherwise. Its `categories`
/// are the ones that select the effective build's manifests — one
/// serving package per target, never mixed across packages.
pub(crate) fn effective_package(meta: &Meta) -> &GameBranchPackage {
    if meta.target_tag.is_some() {
        meta.pre_download.as_ref().unwrap_or(&meta.branch)
    } else {
        &meta.branch
    }
}

/// The local build under the effective package, when one was served there.
///
/// Selection-aware, **not** a cross-package fallback: when a target was
/// selected (`target_tag` is `Some`) this returns `target_local_build`
/// exactly — `None` when the local leg under the predownload package
/// settled unserved (a mismatch or a failed lookup), which widens the
/// stage/reuse set to "nothing reusable locally" instead of borrowing
/// `main`'s local manifests under the wrong package. No cross-package
/// mixing: one serving package per target. Only an unselected run reads
/// the main local build.
pub(crate) fn effective_local_build(meta: &Meta) -> Option<&ChunkBuild> {
    if meta.target_tag.is_some() {
        meta.target_local_build.as_ref()
    } else {
        meta.local_build.as_ref()
    }
}

/// The tag of the effective target package: the predownload package's tag
/// when selected, the live `main` tag otherwise.
pub(crate) fn effective_tag(meta: &Meta) -> &str {
    meta.target_tag.as_deref().unwrap_or(&meta.latest)
}

/// One blob a stage pass would fetch: the first planned chunk naming its
/// identity (the representative — its `id`, `url_prefix` and
/// `compressed_size` drive the fetch; its uncompressed digest/size are
/// the store identity and the gate), cloned out of the plan.
#[derive(Clone, Debug)]
pub(crate) struct StageRep {
    pub chunk: SophonChunk,
    pub url_prefix: Arc<str>,
}

/// One patch bundle the execute half must fetch: the object named
/// `diff_id` under one manifest's `diff_download` prefix, carrying the
/// slices of every rel in `rels` (in filtered-plan order). `declared_size`
/// is the first rel's declared diff-file size -- the whole object's size,
/// which is also the download-meter reservation for the fetch. Bundles
/// are fetched once per object, never per slice.
///
/// `identity` is the bundle's staging-store key, decided at derivation
/// grouping time: every candidate referencing this bundle must agree on
/// `(diff_file_size, diff_file_md5)`, and a disagreeing, unparseable or
/// negative declaration leaves it `None` -- the bundle is then
/// *unstageable* (no download, no slices, chunk fallback), because under
/// store-only homes there is no safe single key for it.
#[derive(Clone, Debug)]
pub(crate) struct PatchBundlePlan {
    pub url_prefix: String,
    pub diff_id: String,
    pub declared_size: i64,
    pub identity: Option<IdentityKey>,
    pub rels: Vec<String>,
}

/// The stage work list and its figures, walked from a filtered plan.
///
/// `work` is in plan order, first occurrence per identity. `stage_bytes`
/// is the saturating Σ of `nonneg(compressed_size)` over the work
/// representatives — a stage-only run's pre-flight figure.
/// `staged_chunks`/`staged_bytes_plan` count the distinct identities the
/// store already holds *for this plan* (any chunk, locally reusable or
/// not, first occurrence per identity) — the `PLAN` staged keys.
#[derive(Clone, Debug, Default)]
pub(crate) struct StageWorkTotals {
    pub work: Vec<(IdentityKey, StageRep)>,
    pub stage_bytes: u64,
    pub staged_chunks: u64,
    pub staged_bytes_plan: u64,
}

/// Collect the distinct missing blobs of `plan` against the local reuse
/// map and the staged set, in plan order.
///
/// A chunk is missing when the local map holds no slice for it — the
/// estimate's exact rule, including a file with no local-map entry at
/// all (fresh file: nothing is reusable) — and the staged set does not
/// hold its identity. First occurrence per identity wins as the
/// representative, for the work list and for the already-staged tally
/// alike. A chunk whose digest does not parse has no identity: it is
/// skipped in both lists (it can neither be staged nor be staged-from,
/// and the estimate counts it as a download). Membership, not
/// scan-exactness, is the rule — the same predicate as the unscanned
/// estimate, so a chunk a later scan proves locally salvable may still
/// be staged. Pure: no I/O, no fetch.
pub(crate) fn stage_work(
    plan: &RepairPlan,
    local_map: &LocalChunkMap,
    staged: &HashSet<IdentityKey>,
) -> StageWorkTotals {
    let mut totals = StageWorkTotals::default();
    let mut seen: HashSet<IdentityKey> = HashSet::new();
    for file in plan.files() {
        let reuse = local_map.get(&file.rel);
        for c in &file.chunks {
            let Some(key) = ChunkIdentity::of(c).parse() else {
                continue;
            };
            if !seen.insert(key) {
                continue;
            }
            if staged.contains(&key) {
                totals.staged_chunks += 1;
                totals.staged_bytes_plan = totals
                    .staged_bytes_plan
                    .saturating_add(nonneg(c.compressed_size));
                continue;
            }
            if reuse.is_none_or(|r| !r.contains(c)) {
                totals.stage_bytes = totals.stage_bytes.saturating_add(nonneg(c.compressed_size));
                totals.work.push((
                    key,
                    StageRep {
                        chunk: c.clone(),
                        url_prefix: Arc::clone(&file.url_prefix),
                    },
                ));
            }
        }
    }
    totals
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
pub(super) async fn plan_phase(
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

    // Staging validation precedes every network spend: a refused store
    // path is a usage/write refusal about local paths, decided before
    // metadata is fetched. The enumeration (local I/O only, creates
    // nothing) starts here too and overlaps both the metadata fetch and
    // the manifest fan-out below; it is awaited once the manifests land.
    // Dropping the handle on an early metadata failure detaches the
    // read, which is harmless — it only ever reads the store tree.
    let staging_root = validate_staging(ctx, &game_dir)?;
    let staging: Option<Arc<girpr_staging::StagingStore>> = staging_root
        .as_ref()
        .map(|root| Arc::new(girpr_staging::StagingStore::open(root.clone())));
    let staged_enum = staging.as_ref().map(|store| {
        let store = Arc::clone(store);
        spawn_blocking_traced(move || store.enumerate())
    });

    // 1 + 2 + 2.5. local state, server metadata, and the begin report.
    let meta = fetch_and_report(ctx, &game_dir).await?;

    // 3. manifests (latest, per-manifest prefix kept), local chunk map and both
    // best-effort stale lists — four independent network phases under one
    // shared client and budget. The sweep target is derived here, before any
    // write, by subtracting every live chunk path from their union. The two
    // observed identity values (deprecated-list hash, patch-build identity)
    // come back with them; they are the last best-effort answers this run gets.
    let http = meta.hyp.http();
    let (
        per_manifest,
        local_map,
        old_files,
        stale,
        persistent_fetched,
        observations,
        patch_entries,
    ) = fetch_plan_network(ctx, &meta, &http, summary).await?;
    // The enumeration started before the metadata fetch, so this await
    // is normally already-settled. Empty when no store is configured.
    let staged_set: Arc<HashSet<IdentityKey>> = match staged_enum {
        Some(handle) => Arc::new(handle.await.map_err(staging_enumerate_join_failure)?),
        None => Arc::new(HashSet::new()),
    };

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
        old_files: &old_files,
        stale,
        persistent_fetched,
        manifest_observations: &mut manifest_observations,
        staging: staging.clone(),
        staged_set: Arc::clone(&staged_set),
        staging_root: staging_root.clone(),
        patch_entries,
    })
    .await?
    else {
        // A limit, returned rather than raised: it is "the run failed", not
        // "the run was misconfigured", and routing it through the normal return
        // gives every exit path one uniform SUMMARY tail.
        // Nothing has been written at this point — no directory created, no
        // `.tmp` opened, no file deleted, no `config.ini` touched.
        return Ok(PlanOutcome::Finished(RunExit::Limit));
    };

    // 4.7 `--print-plan` / `--plan-out`: report the whole plan and stop.
    // Read-only by construction — this returns before `create_dir_all`, so no
    // `game_dir`, no `.tmp`, no delete, no `config.ini` write. It does **not**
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
    // Destructured rather than read field by field, so a field added to the
    // work bag fails to compile here until it is either carried into the
    // phase or named as publish-only — the three the publish step already
    // consumed (`plan`, `estimate`, `disk`) are discarded explicitly, never
    // silently skipped.
    let PlanWork {
        plan: _,
        filtered_plan,
        purge_plan,
        purge_keys,
        stale,
        scan,
        estimate: _,
        disk: _,
        patch_candidates,
        patch_bundles,
        patch_disk,
        persistent,
        old_files,
        staging,
        staged_set,
        staging_root,
        stage_work,
    } = work;
    Ok(PlanOutcome::Ready(Box::new(PlanPhase {
        game_dir,
        meta,
        http,
        filtered_plan,
        purge_plan: purge_plan.map(Arc::new),
        purge_keys,
        scan,
        stale,
        local_map,
        old_files,
        persistent,
        recorder,
        observations,
        manifest_observations,
        staging,
        staged_set,
        staging_root,
        stage_work,
        patch_candidates,
        patch_bundles,
        patch_disk,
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
    /// Built against the **unfiltered** plan: publishing reads it in plan
    /// order, and that surface is unchanged by patching.
    disk: Option<scope::report::DiskPlan>,
    /// Patch candidates by cleaned planned rel, selected in the plan half
    /// against the filtered plan (so `--update`-trusted files, which the
    /// trust filter already removed from the units, are never candidates).
    /// Empty when no patch build is eligible for this run.
    patch_candidates: Arc<HashMap<String, PatchCandidate>>,
    /// The bundles those candidates slice into, in first-reference order.
    /// The execute half fetches each once, after the filtered plan is final.
    patch_bundles: Vec<PatchBundlePlan>,
    /// The disk figures against the **filtered** plan, computed only when
    /// candidates exist: the patch executor's temp-space gate indexes them
    /// by filtered-plan file id. Reuses the publishing figures when the
    /// filtered plan is the unfiltered one.
    patch_disk: Option<Arc<scope::report::DiskPlan>>,
    /// The persistent tier's decided work, when `--with-persistent` was passed.
    persistent: Option<Arc<persistent::PersistentState>>,
    /// The old build's whole-file identities (empty when degraded), folded
    /// beside the local reuse map and consumed by the trust filter and the
    /// stale sweep in the plan half; carried to `PlanPhase`, never recorder
    /// evidence.
    old_files: Arc<OldFileMap>,
    /// The staging store at its resolved root, when `--staging-dir` was
    /// configured; `None` (with an empty `staged_set` and empty
    /// `stage_work`) on an unconfigured run.
    staging: Option<Arc<girpr_staging::StagingStore>>,
    /// The store's plan-time enumeration (empty when unconfigured).
    staged_set: Arc<HashSet<IdentityKey>>,
    /// The resolved staging root the store was opened at (`None` when
    /// unconfigured) — carried so publishing/execute never re-derive it
    /// from the user's spelling.
    staging_root: Option<PathBuf>,
    /// The stage work list and figures walked from the filtered plan;
    /// empty/default when unconfigured. Feeds the staged `PLAN` keys here
    /// and is carried to the execute half for the staging pass.
    stage_work: StageWorkTotals,
}

/// Resolve a staging path for the overlap/marker checks: canonicalize it
/// when it exists; otherwise canonicalize the nearest existing ancestor
/// and append the lexical remainder.
///
/// Remainder components are applied literally: `Normal` pushes, `CurDir`
/// is skipped, `ParentDir` pops the resolved path when it can and is kept
/// literal when it cannot (at a root). `RootDir`/`Prefix` components
/// cannot occur in a remainder — the ancestor's canonical form already
/// carries the root/prefix — and are skipped if one somehow appears.
/// Residual: a symlink *inside* the remainder is not followed here (its
/// target may not exist yet); the execute-half re-check, after the store
/// directory is created and the whole path canonicalizes, closes that.
fn resolve_staging_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }
    for ancestor in path.ancestors() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        let Ok(canonical) = ancestor.canonicalize() else {
            continue;
        };
        let Ok(remainder) = path.strip_prefix(ancestor) else {
            continue;
        };
        return append_lexical_remainder(canonical, remainder);
    }
    // No existing ancestor at all (a relative spelling whose ancestors
    // are all missing): anchor at the canonical current directory and
    // apply the whole spelling lexically.
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let base = cwd.canonicalize().unwrap_or(cwd);
    append_lexical_remainder(base, path)
}

/// Append `remainder`'s components to `resolved` under the rules
/// [`resolve_staging_path`] documents.
fn append_lexical_remainder(mut resolved: PathBuf, remainder: &Path) -> PathBuf {
    for component in remainder.components() {
        match component {
            Component::Normal(name) => resolved.push(name),
            Component::CurDir => {}
            Component::ParentDir => {
                if !resolved.pop() {
                    // Pop-or-keep: at a root there is nothing to pop, so
                    // the literal `..` stays (the execute re-check is
                    // what finally resolves it).
                    resolved.push(component.as_os_str());
                }
            }
            // Handled via the ancestor: its canonical form already
            // carries the root/prefix, and a remainder never spells one.
            Component::RootDir | Component::Prefix(_) => {}
        }
    }
    resolved
}

/// Plan-phase staging validation, before any network spend (step 3 of
/// the plan-half contract): resolve the store path, refuse an overlap
/// with the install in either direction, and classify the directory
/// read-only. A nonexistent path passes (creation is deferred to a
/// writable execute run); an owned or empty/lock-only directory passes.
///
/// Returns the resolved root to carry into the store/`PlanPhase`, or
/// `None` when no `--staging-dir` was configured.
fn validate_staging(ctx: &RunCtx, game_dir: &Path) -> Result<Option<PathBuf>, RunFailure> {
    let Some(user) = ctx.staging_dir.as_ref() else {
        return Ok(None);
    };
    let resolved = resolve_staging_path(user);
    // The install root resolves the same way for this comparison only;
    // the `game_dir` the run plans against keeps today's
    // canonicalize-or-raw form.
    let resolved_game = resolve_staging_path(game_dir);
    if girpr_staging::paths_overlap(&resolved_game, &resolved) {
        return Err(RunFailure::usage(anyhow::anyhow!(
            "--staging-dir {} overlaps --game-path {}; the store must live outside the install",
            user.display(),
            ctx.game_dir.display()
        )));
    }
    match girpr_staging::check_foreign_or_marker(&resolved) {
        Ok(_) => Ok(Some(resolved)),
        Err(err @ StagingError::ForeignDir { .. }) => Err(RunFailure::usage(anyhow::anyhow!(
            "--staging-dir {}: {err}",
            user.display()
        ))),
        Err(err @ StagingError::MarkerMismatch { .. }) => Err(RunFailure::usage(anyhow::anyhow!(
            "--staging-dir {}: {err}",
            user.display()
        ))),
        Err(err @ StagingError::Io(_)) => Err(RunFailure::write(anyhow::anyhow!(
            "--staging-dir {}: {err}",
            user.display()
        ))),
    }
}

/// The staging enumeration task's join failure, with its recovered
/// payload under this site's label — the disk-planning shape. Enumeration
/// itself never fails the run (the leaf's walk is best-effort); only a
/// lost task lands here.
fn staging_enumerate_join_failure(error: tokio::task::JoinError) -> RunFailure {
    let wording =
        girpr_async_join::Wording::new("staging enumeration", girpr_async_join::DEFAULT_FALLBACK);
    RunFailure::write(anyhow::anyhow!(
        "staging enumeration failed before any write: {}",
        girpr_async_join::join_failure(error, &wording)
    ))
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
    // REPORT provenance names the effective package/build: the
    // predownload package when this run selected it (its branch,
    // package_id and diff_tags, the target build's id, the target tag),
    // `main`'s values otherwise — byte-identical on an unselected run.
    let effective_pkg = effective_package(&meta);
    report::emit(
        &report::report_record(&report::ReportProvenance {
            local_version: &meta.local_version,
            latest_version: effective_tag(&meta),
            biz: ctx.biz.as_str(),
            exe_file_name: meta.config.exe_file_name.as_str(),
            default_download_mode: meta.config.default_download_mode.as_str(),
            branch: effective_pkg.branch.as_str(),
            package_id: effective_pkg.package_id.as_str(),
            build_id: effective_build(&meta).build_id.as_str(),
            diff_tags: effective_pkg.diff_tags.as_slice(),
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
        Vec<FetchedManifest>,
        Arc<LocalChunkMap>,
        Arc<OldFileMap>,
        Arc<[String]>,
        Vec<ManifestInput>,
        session::TargetObservations,
        Vec<FetchedPatchManifest>,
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

    // An installed version that already equals the effective target tag
    // describes the same build the plan was fetched from. Its local
    // manifest fan-out would re-download and re-decode those exact bytes,
    // so skip it and rebuild the reuse map from the fetched (effective)
    // file lists below. The `getBuild(local)` lookup still runs above,
    // so its tag check, failure text and the published `local_manifest`
    // flag are unchanged. A missing or mismatched local build *under the
    // effective package* keeps the documented full-fetch fallback honest
    // instead of silently reusing chunks from the fetched manifests —
    // and for a selected predownload target whose local leg settled to
    // `None`, [`effective_local_build`] is `None` (never main's build),
    // so the shortcut cannot fire and `local_reuse_map` widens to the
    // empty map, exactly right under the target package.
    let effective_local = effective_local_build(meta);
    let current_install = reuse_from_latest(
        meta.local_version.as_deref(),
        effective_tag(meta),
        effective_local.is_some(),
    );
    // Deletes degradation (machine contracts, "Update operation"): tag-keyed
    // deletes iff trust is actually available — `--update` passed, a
    // local version is known to key on, and an effective local build
    // exists (an old manifest was served). A `-202`/failed local build
    // has a version but no old manifest: the run then *is* plain repair
    // (the update operation, degraded), union-all deletes included.
    // Without a version there is no tag to key on at all.
    let tag_keyed_deletes =
        ctx.update_trusted && meta.local_version.is_some() && effective_local.is_some();
    let deletes_tag: Option<&str> = tag_keyed_deletes
        .then_some(meta.local_version.as_deref())
        .flatten();
    let (
        per_manifest,
        fetched_local,
        deprecated,
        (patch_entries, patch_deletes, patch_identity),
        persistent_fetched,
    ) = tokio::try_join!(
        manifest::fetch_latest(
            manifest::ManifestFetch {
                http,
                backoff,
                build: effective_build(meta),
                categories: &effective_package(meta).categories,
                audio_langs: &meta.audio,
                ignore: &meta.ignore,
                jobs: ctx.jobs,
                budget: budget.clone(),
            },
            &meta.blacklist,
            &ctx.path_scope,
        ),
        async {
            Ok::<_, RunFailure>(if current_install {
                (LocalChunkMap::new(), OldFileMap::new())
            } else {
                manifest::local_reuse_map(
                    http,
                    backoff,
                    effective_local,
                    &effective_package(meta).categories,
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
            // Same gate as the legacy list: neither read-only mode reaches
            // the sweep, so neither needs a patch-build round-trip; a
            // stage-only run sweeps nothing either, for either target.
            // A skipped or failed fetch contributes no paths and —
            // importantly — no identity: absence is never positive
            // evidence for a target roll.
            if ctx.print_plan || ctx.check_only || ctx.stage_only {
                tracing::debug!("read-only mode: not fetching the patch-build delete list");
                return Ok::<_, RunFailure>((Vec::new(), Vec::new(), None));
            }
            // One manifests fetch derives both inputs: the deletes (the
            // selector follows `deletes_tag` exactly as the deletes fetch
            // did -- tag-keyed iff trust is available, see above) and the
            // decoded manifests the plan derives patch candidates from.
            // A failure fails the same way either derivation would have:
            // warn, no paths, no identity, no candidates -- so a failed
            // tag-keyed fetch narrows the patch deletes to nothing while
            // the deprecated list and the old-only stale input still apply.
            let fetched = girpr_fetch::sophon::fetch_patch_manifests(
                &meta.hyp,
                backoff,
                &meta.branch,
                &meta.audio,
                &meta.ignore,
                &patch_budget,
            )
            .await;
            Ok::<_, RunFailure>(match fetched {
                Ok((entries, identity)) => {
                    let deletes =
                        girpr_fetch::sophon::patch_deletes_from_manifests(&entries, deletes_tag);
                    (entries, deletes, Some(identity))
                }
                Err(e) => {
                    tracing::warn!("patch-build delete list unavailable: {e:#}");
                    (Vec::new(), Vec::new(), None)
                }
            })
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
    // The reuse map and the old-file identities are one pair from here:
    // fetched locally above, or folded from the latest manifests on a
    // current install (old == latest there). Empty when degraded — no
    // effective local build served any usable file.
    let (reuse_map, fetched_old_files) = if current_install {
        manifest::reuse_map_from_latest(&per_manifest)
    } else {
        fetched_local
    };
    let local_map = Arc::new(reuse_map);
    let old_files = Arc::new(fetched_old_files);
    if ctx.update_trusted {
        tracing::debug!(
            "--update: {} old file identities available",
            old_files.len()
        );
    }
    // The live set comes from the chunk manifests that were fetched above, not
    // from the patch manifest's own patch list. Both inputs were normalised at
    // their fetch boundaries; the exemption folds case exactly as the
    // filesystem does, like the files-cleanup's own keep sets. An `--update`
    // run adds the old-only paths as a third input — exact by subtraction,
    // since old-only paths are by construction absent from the live set;
    // every other run is byte-identical to the two-input union.
    let stale = build_stale_list(
        deprecated.unwrap_or_default().into(),
        patch_deletes,
        &per_manifest,
        ctx.update_trusted.then_some(old_files.as_ref()),
    );
    timer.finish();
    // The local manifest loading is the one degradation that changes the
    // reported numbers while leaving the exit code at `0`: with no local build
    // the reuse map is empty, so every chunk downloads and both
    // `download_bytes` and `est_download_bytes` rise. The fallback is correct
    // (`docs/girpr/repair-chunk-spec.md`: more downloads, never a wrong result) — this only makes the
    // degradation visible on the data plane, so a consumer can tell "reused 8,
    // fetched 2" from "fetched all 10". Emitted only when a local version was
    // known and the lookup was therefore actually attempted, so a fresh install
    // and an unflagged run's line are unaffected.
    if meta.local_version.is_some() {
        // Effective, like the reuse map above: a selected predownload
        // target whose local leg went unserved reports `unavailable`
        // (and widens) even when main's local build loaded fine.
        summary.flags.local_manifest = Some(if effective_local.is_some() {
            "ok"
        } else {
            "unavailable"
        });
    }
    Ok((
        per_manifest,
        local_map,
        old_files,
        stale,
        persistent_fetched,
        observations,
        patch_entries,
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
    per_manifest: Vec<FetchedManifest>,
    local_map: &'a Arc<LocalChunkMap>,
    /// The old build's whole-file identities beside the local map (empty
    /// when degraded); the trust filter keys on them.
    old_files: &'a Arc<OldFileMap>,
    /// The decided sweep target fetched and folded in step 3; passed through to
    /// the plan so step 4 only decides how it is used.
    stale: Arc<[String]>,
    /// The three fetched-and-verified persistent manifests, when the query ran.
    persistent_fetched: Vec<ManifestInput>,
    /// The manifest observations to complete with the persistent plan's asset
    /// owners once that plan exists below.
    manifest_observations: &'a mut session::ManifestObservations,
    /// The staging store at its resolved root, when configured.
    staging: Option<Arc<girpr_staging::StagingStore>>,
    /// The store's plan-time enumeration (empty when unconfigured).
    staged_set: Arc<HashSet<IdentityKey>>,
    /// The resolved staging root (`None` when unconfigured).
    staging_root: Option<PathBuf>,
    /// The decoded patch manifests (with their `diff_download`
    /// descriptors) from the one patch-build fetch in step 3. Empty when
    /// that fetch was skipped (read-only/stage modes) or failed.
    patch_entries: Vec<FetchedPatchManifest>,
}

/// The disk-planning task's join failure, with its recovered payload under
/// this site's label and prefix.
///
/// The rendering goes through the shared leaf so a panicking task keeps its
/// own message: the task error's `Display` uses the runtime's generic task
/// label (and drops a non-string payload), which is not the text that says
/// why the disk pass failed. The write class is unchanged.
pub(super) fn disk_planning_join_failure(error: tokio::task::JoinError) -> RunFailure {
    let wording =
        girpr_async_join::Wording::new("disk planning", girpr_async_join::DEFAULT_FALLBACK);
    RunFailure::write(anyhow::anyhow!(
        "disk planning task failed before any write: {}",
        girpr_async_join::join_failure(error, &wording)
    ))
}

/// The `--update` trust rule as a pure predicate over a plan and the old
/// build's identities: a planned file is trusted iff the old manifest
/// carries the same cleaned rel with the same whole-file `(md5, size)` —
/// the digest parsed once at this boundary (case-insensitive; an
/// unparseable planned spelling never matches), the size compared
/// exactly. Both facts are server-manifest facts; the target file is
/// never opened, stat'd or presence-checked — an unchanged identity is
/// the whole premise, and a missing or corrupt trusted file is the
/// documented `--update` risk `--check-only` exists to catch. Returned
/// in plan order.
pub(crate) fn trusted_rels(plan: &RepairPlan, old: &OldFileMap) -> Vec<String> {
    plan.files()
        .iter()
        .filter_map(|file| {
            let old = old.get(&file.rel)?;
            (old.size == file.size && util::Md5::try_parse_hex(&file.md5) == Some(old.md5))
                .then(|| file.rel.clone())
        })
        .collect()
}

/// Derive the run's patch candidates and bundle plans from the fetched
/// patch manifests, against the filtered plan.
///
/// Eligibility is a conjunction: `--patch` on, an explicit
/// `--repair-mode temp` (`auto` -- even where it would resolve to
/// temp per file -- `inplace` and `discard` never patch), and a
/// staging store available (`staging_available`; present-but-invalid
/// staging was already refused by staging validation, before any of
/// this). Any failed conjunct derives nothing -- no candidates, no
/// bundle plans, and therefore no second disk-plan pass and no store
/// lookups or downloads downstream -- and the run takes the chunk path
/// exactly as an unpatched run does; it is never a run error. The
/// flag-off return is first and silent. The mode/staging warning
/// fires only after the pre-existing gates below (a fetched build, a
/// unit-dispatching mode, a known local version in `diff_tags`) have
/// passed, so it means "patching was on offer and the mode/staging
/// conjunct refused it" -- exactly one per run, and only when
/// `--patch` was passed; a read-only, stage-only, print-plan or
/// purge-only run, a run with no patch build on offer, and an
/// unknown-version run derive nothing silently, for those other
/// reasons, exactly as they did before the flag existed.
///
/// Beyond the conjunction: a local version is known and is one of the
/// effective package's `diff_tags` (the same gate the reference
/// launchers apply), in a mode that dispatches repair units at all --
/// read-only, `--print-plan`, `--purge-only` and `--stage-only` runs
/// derive nothing (and fetched no manifests to derive from in the first
/// place). Trusted files need no gate here: the trust filter already
/// removed them from `filtered_plan`, and only candidates naming a
/// filtered-plan rel survive below.
///
/// Build-level descriptor gates, from each manifest's `diff_download`:
/// any declared encryption other than `""`/`"0"`/`"none"` makes the
/// whole patch build ineligible (warned once; chunk writing proceeds);
/// a declared compression other than `""`/`"0"` does not gate the build
/// -- slices are then expected compressed, the raw applier refuses them
/// per file, and each such file falls back to chunk writing (warned
/// once here). Per candidate: `patch_mode` outside `{0, 2}` is excluded
/// (mode 1 included -- the executor's table agrees), and both the target
/// spelling and a rename source spelling must `clean_rel`-validate or
/// the candidate is dropped with a warning, never handed on. The first
/// candidate selected for a path wins across manifests, exactly as
/// [`select_patch_candidates`] decides within one manifest; an excluded
/// first candidate still decides, so a later manifest's entry for the
/// same path is not consulted.
/// The staging-store identity one candidate declares for its bundle:
/// `(diff_file_md5, diff_file_size)` parsed, or `None` when the
/// declaration cannot name a blob -- an empty/unparseable MD5, or a
/// negative size. Server-derived spellings never panic here: every
/// refusal is `None`, which the grouping above treats as unstageable.
fn bundle_identity(candidate: &PatchCandidate) -> Option<IdentityKey> {
    if candidate.diff_file_size < 0 {
        return None;
    }
    let digest = girpr_digest::Md5::try_parse_hex(&candidate.diff_file_md5)?;
    Some(IdentityKey::new(digest, candidate.diff_file_size))
}

fn derive_patch_candidates(
    ctx: &RunCtx,
    meta: &Meta,
    entries: &[FetchedPatchManifest],
    filtered_plan: &RepairPlan,
    staging_available: bool,
) -> (HashMap<String, PatchCandidate>, Vec<PatchBundlePlan>) {
    let empty = || (HashMap::new(), Vec::new());
    // The eligibility conjunction (see the doc above): the flag
    // refuses first and silently, then the pre-existing gates, and
    // only then do the mode/staging conjuncts warn -- so the single
    // warning names the real refusal (a run no build, version or
    // unit mode reaches patching in is silent for those reasons,
    // and its fallback is not chunk writing at all in read-only
    // modes).
    if !ctx.patch_enabled {
        return empty();
    }
    if entries.is_empty()
        || ctx.print_plan
        || ctx.check_only
        || ctx.stage_only
        || ctx.purge_only
        || ctx.readonly()
    {
        return empty();
    }
    let Some(local_tag) = meta.local_version.as_deref() else {
        return empty();
    };
    if !effective_package(meta)
        .diff_tags
        .iter()
        .any(|tag| tag == local_tag)
    {
        return empty();
    }
    if ctx.repair_mode != RepairMode::Temp {
        tracing::warn!(
            "patching requires --repair-mode temp (explicit); this run falls back to chunk writing"
        );
        return empty();
    }
    if !staging_available {
        tracing::warn!("patching requires --staging-dir; this run falls back to chunk writing");
        return empty();
    }
    let encryption_declared =
        |value: &str| !value.is_empty() && value != "0" && !value.eq_ignore_ascii_case("none");
    if entries
        .iter()
        .any(|entry| encryption_declared(&entry.diff_download.encryption))
    {
        tracing::warn!(
            "patch build declares encryption; patch candidates disabled, chunk writing proceeds"
        );
        return empty();
    }
    if entries.iter().any(|entry| {
        !entry.diff_download.compression.is_empty() && entry.diff_download.compression != "0"
    }) {
        tracing::warn!(
            "patch build declares compression; patch slices are expected compressed \
             and will fall back to chunk writing per file"
        );
    }

    let planned: HashSet<&str> = filtered_plan
        .files()
        .iter()
        .map(|f| f.rel.as_str())
        .collect();
    let mut candidates: HashMap<String, PatchCandidate> = HashMap::new();
    let mut prefixes: HashMap<String, String> = HashMap::new();
    let mut seen: HashSet<String> = HashSet::new();
    for entry in entries {
        let selected = select_patch_candidates(std::slice::from_ref(&entry.manifest), local_tag);
        for (raw_path, mut candidate) in selected {
            let cleaned = match util::clean_rel(&raw_path) {
                Ok(cleaned) => cleaned,
                Err(e) => {
                    tracing::warn!(
                        path = %raw_path,
                        error = %e,
                        "dropping a patch candidate whose path is not a plain relative path"
                    );
                    continue;
                }
            };
            if !seen.insert(cleaned.clone()) {
                continue;
            }
            if !planned.contains(cleaned.as_str()) {
                continue;
            }
            if candidate.patch_mode != 0 && candidate.patch_mode != 2 {
                continue;
            }
            if !candidate.original_file_name.is_empty() {
                match util::clean_rel(&candidate.original_file_name) {
                    Ok(clean_original) => candidate.original_file_name = clean_original,
                    Err(e) => {
                        tracing::warn!(
                            file = %cleaned,
                            original = %candidate.original_file_name,
                            error = %e,
                            "dropping a patch candidate whose original_file_name is not a plain relative path"
                        );
                        continue;
                    }
                }
            }
            candidate.encryption = (!entry.diff_download.encryption.is_empty())
                .then(|| entry.diff_download.encryption.clone());
            candidate.compression = (!entry.diff_download.compression.is_empty())
                .then(|| entry.diff_download.compression.clone());
            prefixes.insert(cleaned.clone(), entry.diff_download.url_prefix.clone());
            candidates.insert(cleaned, candidate);
        }
    }

    // Group by bundle object in filtered-plan order: one fetch per
    // (prefix, diff id), however many planned files slice into it. The
    // store identity is decided here, where every candidate referencing
    // the bundle is visible: all of them must agree on the declared
    // `(diff_file_size, diff_file_md5)` pair (parsed, so hex case does
    // not matter). A candidate with an unparseable/empty MD5 or a
    // negative size has no identity, and a disagreement poisons the
    // bundle the same way -- `None` marks it unstageable, warned once
    // per bundle, and the execute half cuts it no slices.
    let mut bundles: Vec<PatchBundlePlan> = Vec::new();
    for file in filtered_plan.files() {
        let Some(candidate) = candidates.get(&file.rel) else {
            continue;
        };
        let Some(prefix) = prefixes.get(&file.rel) else {
            continue;
        };
        let identity = bundle_identity(candidate);
        match bundles
            .iter_mut()
            .find(|bundle| bundle.url_prefix == *prefix && bundle.diff_id == candidate.diff_id)
        {
            Some(bundle) => {
                if bundle.identity != identity {
                    bundle.identity = None;
                }
                bundle.rels.push(file.rel.clone());
            }
            None => bundles.push(PatchBundlePlan {
                url_prefix: prefix.clone(),
                diff_id: candidate.diff_id.clone(),
                declared_size: candidate.diff_file_size,
                identity,
                rels: vec![file.rel.clone()],
            }),
        }
    }
    // One warning per unstageable bundle (bundles are unique by
    // (prefix, diff id), so this loop warns at most once per bundle).
    for bundle in &bundles {
        if bundle.identity.is_none() {
            tracing::warn!(
                bundle = %bundle.diff_id,
                files = bundle.rels.len(),
                "patch bundle declares no agreed diff_file_size/diff_file_md5; \
                 it is unstageable and its files fall back to chunk writing"
            );
        }
    }
    (candidates, bundles)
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
        old_files,
        stale,
        persistent_fetched,
        manifest_observations,
        staging,
        staged_set,
        staging_root,
        patch_entries,
    } = inputs;

    // Build the persistent plan from already-verified bytes. Its input map is
    // the unfiltered Sophon manifest: a row that collides with a base file the
    // scope hides is still a hotfix. No byte is spent and no file is written.
    let persistent = match meta.dispatch.as_ref() {
        Some(dispatch) => {
            let base_entries = persistent::base_md5_entries(&per_manifest);
            let source = persistent::read_base_hash_source(game_dir, &meta.config.exe_file_name)?;
            let state = persistent::build(persistent::BuildInputs {
                ctx,
                exe_file_name: &meta.config.exe_file_name,
                audio_scan_dir: &meta.config.audio_pkg_scan_dir,
                dispatch,
                fetched: persistent_fetched,
                base_entries: &base_entries,
                base_hash_source: source.as_deref(),
            })?;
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

    // `--update` trust filter: after the resume survivors, before the
    // disk pass starts, the scan and the stage walk, so neither the scan
    // nor staging ever reads a trusted file. A second
    // `RepairPlan::filter` complement over the
    // survivors-filtered view, mirroring that block's shape exactly: the
    // full plan still answers `plan_files=`, purge keep-sets and
    // publishing, and only this work view loses the trusted files. A
    // file both resume-surviving and trusted was already removed by the
    // first filter, so it counts once, as resume-skipped. Presence of
    // the target is not checked — trust means trust (see
    // [`trusted_rels`]). Trusted files are pre-ticked `Skipped` like
    // survivors and reported only in their own flag keys; they never
    // become units, so the recorder never sees them. With no old
    // manifest the trusted set is empty by construction and the run is
    // plain repair, warned once here — never a refusal. An unflagged
    // run takes neither branch: no flags, no ticks, byte-identical.
    let filtered_plan = if ctx.update_trusted {
        if old_files.is_empty() {
            tracing::warn!("--update: no old manifest available; degrading to repair planning");
        }
        let trusted = trusted_rels(&filtered_plan, old_files);
        let trusted_set: HashSet<&str> = trusted.iter().map(String::as_str).collect();
        let trusted_bytes = filtered_plan
            .files()
            .iter()
            .filter(|file| trusted_set.contains(file.rel.as_str()))
            .fold(0u64, |total, file| total.saturating_add(nonneg(file.size)));
        for _ in &trusted {
            summary.tick_outcome(Outcome::Skipped);
        }
        summary.flags.trusted = Some(trusted.len() as u64);
        summary.flags.trusted_bytes = Some(trusted_bytes);
        if trusted.is_empty() {
            filtered_plan
        } else {
            let work: HashSet<String> = filtered_plan
                .files()
                .iter()
                .filter(|file| !trusted_set.contains(file.rel.as_str()))
                .map(|file| file.rel.clone())
                .collect();
            Arc::new(filtered_plan.filter(&work))
        }
    } else {
        filtered_plan
    };

    // Seed the staged `SUMMARY` keys here, beside the trusted pair above, so
    // the plan-half early returns (print-plan, ceiling refusal) report them
    // at zero exactly as the trusted keys do; the execute half's
    // `apply_staging_flags` overwrites them from the atomics. A stage-only
    // run gets `staged_bytes` only, never `staged_hits`.
    if ctx.staging_dir.is_some() {
        if ctx.stage_only {
            summary.flags.staged_bytes = Some(0);
        } else {
            summary.flags.staged_hits = Some(0);
            summary.flags.staged_bytes = Some(0);
        }
    }

    // Patch candidates, derived against the filtered plan: after the
    // resume survivors and the trust filter above, so a trusted or
    // resume-skipped file is never a candidate (it is not a unit), and
    // before the disk pass below, whose filtered figures the executor's
    // temp-space gate reads. Derivation spends no network: the manifests
    // rode the step-3 fetch the deletes already needed, and the bundles
    // are fetched in the execute half for the candidates that survive.
    let (patch_candidates_map, patch_bundles) =
        derive_patch_candidates(ctx, meta, &patch_entries, &filtered_plan, staging.is_some());
    let patch_candidates = Arc::new(patch_candidates_map);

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
    // The executor's disk figures, against the filtered plan, only when
    // candidates exist. Started here so its stat pass overlaps the scan
    // exactly like the publishing one above. When the publishing pass is
    // already computing against the same (unfiltered) plan object, its
    // figures are reused instead of statting twice (see the await below).
    let patch_disk_handle = if patch_candidates.is_empty()
        || ((ctx.print_plan || ctx.plan_out.is_some()) && Arc::ptr_eq(&filtered_plan, &plan))
    {
        None
    } else {
        let disk_game_dir = game_dir.to_path_buf();
        let disk_root = root.cloned();
        let disk_plan = Arc::clone(&filtered_plan);
        let repair_mode = ctx.repair_mode;
        let jobs = ctx.jobs;
        Some(tokio::task::spawn_blocking(move || {
            scope::report::DiskPlan::new(
                &disk_game_dir,
                disk_root.as_ref(),
                &disk_plan,
                repair_mode,
                jobs,
            )
        }))
    };

    let scan = scan_if_requested(ctx, game_dir, root, &filtered_plan, local_map).await;

    // The stage walk over the filtered plan (the effective target's),
    // only when a store is configured: the distinct missing blobs and
    // the already-staged tally. The scan itself needs no staged input —
    // it reads the install; the staged set threads into the estimate
    // computed from the scan (or the unscanned fallback) just below.
    // `staged_opt` distinguishes "configured, enumerated empty" (`Some`)
    // from "not configured" (`None`, today's unstaged predicate exactly).
    let staged_opt: Option<&HashSet<IdentityKey>> =
        staging.is_some().then_some(staged_set.as_ref());
    let stage_totals = if staging.is_some() {
        stage_work(&filtered_plan, local_map, &staged_set)
    } else {
        StageWorkTotals::default()
    };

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
        staged_opt,
        stage_totals.stage_bytes,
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
            None => (0, persistent::PersistentStatus::Skipped, false),
        };
        summary.flags.persistent = Some(status.as_str());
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
    // The pre-flight figure: a stage-only run's network spend is the
    // stage figure (distinct missing blobs), not the repair estimate;
    // every other run keeps today's figure (already staged-excluded).
    // `plan_summary.reported_bytes` above selected the same figure, so
    // `SUMMARY plan_download_bytes` quotes the number checked here.
    let preflight_bytes = if ctx.stage_only && staging.is_some() {
        estimate.stage_bytes
    } else {
        estimate.bytes
    };
    if !within_limits(
        ctx,
        &filtered_plan,
        purge_plan.as_ref(),
        preflight_bytes,
        persistent_files,
        persistent_bytes,
    ) {
        // A refusal never publishes a plan; do not leave the speculative disk
        // pass running on the pool after we return.
        if let Some(handle) = &disk_handle {
            handle.abort();
        }
        if let Some(handle) = &patch_disk_handle {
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
    // The filtered figures: the dedicated pass when one ran, else the
    // publishing pass's figures reused (the spawn above declined to run
    // only when the two plans are the same object), else -- defensively,
    // when neither ran -- a filtered pass computed now.
    let patch_disk = if patch_candidates.is_empty() {
        None
    } else if let Some(handle) = patch_disk_handle {
        Some(Arc::new(handle.await.map_err(disk_planning_join_failure)?))
    } else if let Some(disk) = &disk {
        Some(Arc::new(disk.clone()))
    } else {
        let filtered = Arc::clone(&filtered_plan);
        let disk_game_dir = game_dir.to_path_buf();
        let disk_root = root.cloned();
        let repair_mode = ctx.repair_mode;
        let jobs = ctx.jobs;
        Some(Arc::new(
            tokio::task::spawn_blocking(move || {
                scope::report::DiskPlan::new(
                    &disk_game_dir,
                    disk_root.as_ref(),
                    &filtered,
                    repair_mode,
                    jobs,
                )
            })
            .await
            .map_err(disk_planning_join_failure)?,
        ))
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
        patch_candidates,
        patch_bundles,
        patch_disk,
        persistent,
        old_files: Arc::clone(old_files),
        staging,
        staged_set,
        staging_root,
        stage_work: stage_totals,
    }))
}

/// The purge-planning task's join failure, with its recovered payload under
/// this site's label and prefix. The write class is unchanged; see
/// [`disk_planning_join_failure`] for why the rendering goes through the leaf.
pub(super) fn purge_planning_join_failure(error: tokio::task::JoinError) -> RunFailure {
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
    per_manifest: Vec<FetchedManifest>,
    purge_wanted: bool,
    persistent_expected: Arc<[String]>,
    persistent_selected: bool,
    mirrored_keep: bool,
) -> Result<(Arc<RepairPlan>, Option<Arc<PurgeKeys>>, Option<PurgePlan>), RunFailure> {
    let scope = &ctx.path_scope;
    let timer = PhaseTimer::start("plan");
    let plan = Arc::new(
        girpr_repair_plan::build_plan(per_manifest, &meta.blacklist, effective_tag(meta), scope)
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
    // promotes every `*.tmp` it creates.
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
/// round-trip and throw the answer away. A `--stage-only` run also skips
/// it (and the patch-build fetch in step 3, the same gate): staging
/// sweeps nothing, for either target. Observations stay `None` there —
/// stage-only conflicts with both resume modes, so no record can be
/// written from them.
///
/// Apart from stage-only, those two modes are the whole exclusion.
/// `readonly()` is `dry_run || check_only`, so once `check_only` is
/// excluded the remaining `dry_run || !readonly` reduces to
/// `dry_run || !dry_run` — always true — and the gate is
/// `!print_plan && !check_only && !stage_only`.
///
/// Overlapping the fetch means a run refused by the step 4.2 scope guard may
/// have made this one advisory request before the refusal. The request is
/// read-only and best-effort, and the guard's outcome and message are unchanged.
///
/// `Some(list)` means the fetch succeeded — even with an empty list — while
/// `None` means it was skipped (read-only mode) or failed. Only `Some` becomes
/// an identity observation; the delete behavior is unchanged either way.
async fn load_deprecated(ctx: &RunCtx, meta: &Meta) -> Option<Vec<String>> {
    let wants_deprecated = !ctx.print_plan && !ctx.check_only && !ctx.stage_only;
    if wants_deprecated {
        fetch_deprecated(&meta.hyp).await
    } else {
        tracing::debug!("read-only mode: not fetching the deprecated-file list");
        None
    }
}

/// Fold the advisory stale inputs into the sweep's target list.
///
/// The legacy deprecated names and the patch-build deletes are unioned in that
/// order, then every path still present in a fetched live chunk manifest is
/// removed. The live set is built from the manifests themselves — not from the
/// patch manifest's own patch list — so a path the new version still ships is
/// never swept even if an old tag asks for its deletion.
///
/// `--update` adds a third input, `old_only`: every path in the old build's
/// manifest. The live subtraction makes it exact for free (old-only paths are
/// by construction absent from the live set, so they survive; paths the new
/// version still ships are exempted). Its keys enter sorted — map iteration
/// order is not a contract, and the sweep order stays deterministic. Passed
/// only when updating; otherwise the fold is byte-identical to the two-input
/// union.
///
/// Both advisory inputs were normalised with `clean_rel` at their fetch
/// boundaries, and the old identities were keyed by cleaned rels at theirs.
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
    per_manifest: &[FetchedManifest],
    old_only: Option<&OldFileMap>,
) -> Arc<[String]> {
    let mut live: HashSet<String> = HashSet::new();
    for fetched in per_manifest {
        for file in &fetched.files {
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
    let mut push_stale = |path: &str| {
        let key = util::path::path_key(path);
        if !live.contains(&key) && seen.insert(key) {
            stale.push(path.to_string());
        }
    };
    for path in deprecated.iter().chain(patch_deletes.iter()) {
        push_stale(path);
    }
    if let Some(old_only) = old_only {
        let mut keys: Vec<&String> = old_only.keys().collect();
        keys.sort();
        for path in keys {
            push_stale(path);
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
/// A configured staged set threads through both derivations (scan-exact
/// and fallback), and the returned estimate also carries the stage
/// figure (`stage_bytes`, walked by [`stage_work`] in the caller) beside
/// the repair estimate.
// The inputs are already split by phase (plan, scan, local/staged inputs,
// summary context): grouping them in a struct would add an indirection
// used once, and the call site reads as the estimate's own checklist.
#[allow(clippy::too_many_arguments)]
fn estimate_download(
    ctx: &RunCtx,
    scan: Option<&ScanReport>,
    plan: &Arc<RepairPlan>,
    plan_file_count: u64,
    game_dir: &Path,
    root: Option<&util::PathRoot>,
    local_map: &Arc<LocalChunkMap>,
    staged: Option<&HashSet<IdentityKey>>,
    stage_bytes: u64,
) -> (DownloadEstimate, PlanSummaryValues) {
    let by_file = match scan {
        Some(s) => {
            s.est_download_bytes_by_file(plan, game_dir, root, ctx.repair_mode, local_map, staged)
        }
        None => plan.est_download_bytes_by_file(local_map, staged),
    };
    let bytes = by_file
        .iter()
        .fold(0u64, |total, n| total.saturating_add(*n));
    // Both figures ride out on the estimate; the reported/pre-flight
    // figure is the stage figure on a configured stage-only run (its
    // whole network spend) and the repair estimate otherwise — the
    // same selection `build_and_assert_plan` makes for the ceiling, so
    // `SUMMARY plan_download_bytes` quotes the checked number. The
    // `PLAN` total and `--plan-out` per-file sum keep `bytes`.
    let reported = if ctx.stage_only && staged.is_some() {
        stage_bytes
    } else {
        bytes
    };
    (
        DownloadEstimate {
            by_file,
            bytes,
            stage_bytes,
        },
        PlanSummaryValues {
            reported_bytes: ctx.limits.download_bytes.map(|_| reported),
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
                status: p.status.as_str(),
                assets: p.plan.assets.iter().map(|a| a.rel.clone()).collect(),
                markers: p.plan.marker_paths().map(str::to_owned).collect(),
                mirrors: p.plan.mirrors.iter().map(|(rel, _)| rel.clone()).collect(),
            });
    // The staged group exists iff a store was configured (`staging`
    // present); its figures were walked from the filtered plan in
    // `build_and_assert_plan`, so a `--print-plan` run that never reaches
    // execute still carries the keys.
    let staged_totals = work
        .staging
        .as_ref()
        .map(|_| scope::report::StagedPlanTotals {
            chunks: work.stage_work.staged_chunks,
            bytes: work.stage_work.staged_bytes_plan,
        });
    if ctx.print_plan {
        let mut totals = scope::report::PlanTotals::new(
            plan,
            purge_plan,
            est_download_bytes,
            ctx.path_scope.is_active(),
            disk.expect("the print-plan branch asks for it"),
            scan.map(|s| s.bytes),
            persistent_totals.clone(),
        );
        totals.staged = staged_totals.clone();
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
        let doc = match staged_totals {
            Some(s) => doc.with_staging(scope::report::StagingDocument {
                chunks: s.chunks,
                bytes: s.bytes,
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
        build_stale_list, effective_build, effective_local_build, effective_package, effective_tag,
        fetch_deprecated, hash_deprecated_list, normalize_deprecated, resolve_staging_path,
        reuse_from_latest, stage_work, trusted_rels,
    };
    use crate::Biz;
    use std::collections::HashSet;

    use crate::hyp::HypClient;
    use crate::retry::BackoffPolicy;
    use crate::sophon::{FetchedManifest, SophonChunkFile};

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

    /// The effective-* accessors are selection-aware: unselected runs read
    /// main everywhere; a selected predownload target reads its own build
    /// and tag, and its local build *exactly* — `None` when the target's
    /// local leg went unserved, never main's local build borrowed across
    /// packages (which would widen nothing and mix packages).
    #[test]
    fn effective_accessors_are_selection_aware() {
        use crate::hyp::{ChunkBuild, GameBranchPackage, GameConfig, GameIdRef, HypClient};
        use crate::repair::Meta;

        fn build(id: &str, tag: &str) -> ChunkBuild {
            ChunkBuild {
                build_id: id.into(),
                tag: tag.into(),
                manifests: Vec::new(),
            }
        }
        fn pkg(branch: &str, tag: &str) -> GameBranchPackage {
            GameBranchPackage {
                package_id: format!("pkg-{branch}"),
                branch: branch.into(),
                password: "pw".into(),
                tag: tag.into(),
                diff_tags: Vec::new(),
                categories: Vec::new(),
            }
        }
        let mut meta = Meta {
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
            branch: pkg("main", "7.2.0"),
            pre_download: Some(pkg("predownload", "7.3.0")),
            target_build: None,
            target_local_build: None,
            target_tag: None,
            latest: "7.2.0".into(),
            latest_build: build("main-latest", "7.2.0"),
            local_build: Some(build("main-local", "7.1.0")),
            local_version: Some("7.1.0".into()),
            ignore: HashSet::new(),
            blacklist: HashSet::new(),
            audio: HashSet::new(),
            dispatch: None,
        };

        // Unselected: main everywhere.
        assert_eq!(effective_build(&meta).build_id, "main-latest");
        assert_eq!(effective_package(&meta).branch, "main");
        assert_eq!(effective_tag(&meta), "7.2.0");
        assert_eq!(
            effective_local_build(&meta).map(|b| b.build_id.as_str()),
            Some("main-local")
        );

        // Selected, target local leg unserved: build/tag switch, and the
        // local build is exactly `None` — main's local build must not leak.
        meta.target_build = Some(build("target", "7.3.0"));
        meta.target_tag = Some("7.3.0".into());
        assert_eq!(effective_build(&meta).build_id, "target");
        assert_eq!(effective_package(&meta).branch, "predownload");
        assert_eq!(effective_tag(&meta), "7.3.0");
        assert_eq!(
            effective_local_build(&meta).map(|b| b.build_id.as_str()),
            None
        );

        // Selected and served under the target package: that build.
        meta.target_local_build = Some(build("target-local", "7.1.0"));
        assert_eq!(
            effective_local_build(&meta).map(|b| b.build_id.as_str()),
            Some("target-local")
        );
    }

    /// The stage walk: missing = not locally reusable and not staged,
    /// first occurrence per identity wins (representative and bytes),
    /// already-staged identities count any chunk (locally reusable
    /// included), and an unparseable digest is skipped in both lists.
    #[test]
    fn stage_work_collects_first_occurrences_and_staged_matches() {
        use girpr_chunk_identity::{ChunkIdentity as CI, IdentityKey};
        use girpr_repair_plan::{LocalChunkMap, PlannedFile, RepairPlan};
        use std::sync::Arc;

        const A: &str = "d41d8cd98f00b204e9800998ecf8427e";
        const B: &str = "0cc175b9c0f1b6a831c399e269772661";
        const C: &str = "900150983cd24fb0d6963f7d28e17f72";
        fn digest_chunk(id: &str, md5: &str, compressed: i64) -> crate::sophon::SophonChunk {
            crate::sophon::SophonChunk {
                id: id.into(),
                uncompressed_md5: md5.into(),
                offset: 0,
                compressed_size: compressed,
                uncompressed_size: 20,
                unknown: 0,
                compressed_md5: String::new(),
            }
        }
        let a = digest_chunk("a", A, 10);
        let b = digest_chunk("b", B, 20);
        let c = digest_chunk("c1", C, 30);
        let c_dup = digest_chunk("c2", C, 999);
        let bad = digest_chunk("bad", "md5-bad", 40);
        let key = |chunk: &crate::sophon::SophonChunk| CI::of(chunk).parse().expect("a digest");
        let plan = RepairPlan::from_files(
            "7.2.0",
            vec![
                PlannedFile {
                    rel: "a.dat".into(),
                    size: 60,
                    md5: "m".into(),
                    url_prefix: Arc::from("http://x"),
                    chunks: vec![a.clone(), b.clone(), c.clone()],
                },
                PlannedFile {
                    rel: "b.dat".into(),
                    size: 60,
                    md5: "m".into(),
                    url_prefix: Arc::from("http://y"),
                    chunks: vec![c_dup, bad],
                },
            ],
        );
        let mut local_map = LocalChunkMap::new();
        local_map.insert(
            "a.dat".to_string(),
            crate::sophon::FileReuse::new(vec![crate::sophon::map::ReuseEntry {
                md5: key(&a).digest,
                size: 20,
                offset: 0,
            }]),
        );
        let staged: HashSet<IdentityKey> = [key(&a), key(&b)].into_iter().collect();

        let totals = stage_work(&plan, &local_map, &staged);

        // Only `c` is missing; the second file's later copy (different
        // declared compressed size) does not replace the representative.
        assert_eq!(totals.work.len(), 1);
        assert_eq!(totals.work[0].0, key(&c));
        assert_eq!(totals.work[0].1.chunk.id, "c1");
        assert_eq!(totals.work[0].1.url_prefix.as_ref(), "http://x");
        assert_eq!(totals.stage_bytes, 30);
        // `a` counts as already-staged even though it is also locally
        // reusable; `bad` (unparseable) is in neither list.
        assert_eq!(totals.staged_chunks, 2);
        assert_eq!(totals.staged_bytes_plan, 10 + 20);
    }

    /// Staging resolution anchors at the nearest existing ancestor and
    /// applies the remainder lexically (`..` pops, `.` is skipped), so a
    /// not-yet-created store path still has a resolved spelling.
    #[test]
    fn staging_resolution_anchors_at_the_nearest_existing_ancestor() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_staging_resolve", "nested");
        let canonical = dir.canonicalize().expect("the temp dir canonicalizes");

        assert_eq!(
            resolve_staging_path(&dir.join("nope").join("store")),
            canonical.join("nope").join("store")
        );
        assert_eq!(
            resolve_staging_path(&dir.join("nope").join("..").join("store2")),
            canonical.join("store2")
        );
        assert_eq!(
            resolve_staging_path(&dir.join(".").join("store3")),
            canonical.join("store3")
        );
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
            FetchedManifest {
                url_prefix: "game".to_string(),
                files: vec![live("game\\kept.dat"), live("live.dat")],
            },
            FetchedManifest {
                url_prefix: "en-us".to_string(),
                files: vec![live("en-us/old.dat")],
            },
        ];

        let stale = build_stale_list(deprecated.into(), patch, &per_manifest, None);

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
        let per_manifest = vec![FetchedManifest {
            url_prefix: "game".to_string(),
            files: vec![live("game/foo.dat")],
        }];

        let stale = build_stale_list(deprecated.into(), patch, &per_manifest, None);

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

    /// The trust predicate is manifest-to-manifest only: same rel, parsed
    /// digest equal (either case), size equal. A size or digest mismatch,
    /// an unparseable planned digest, or a rel the old build never carried
    /// is not trusted; an old-only rel (absent from the plan) contributes
    /// nothing here.
    #[test]
    fn trusted_rels_match_only_identical_old_identities() {
        use crate::sophon::{OldFile, OldFileMap};
        use girpr_repair_plan::{PlannedFile, RepairPlan};
        use std::sync::Arc as StdArc;

        const A: &str = "d41d8cd98f00b204e9800998ecf8427e";
        const B: &str = "0cc175b9c0f1b6a831c399e269772661";
        fn planned(rel: &str, md5: &str, size: i64) -> PlannedFile {
            PlannedFile {
                rel: rel.into(),
                size,
                md5: md5.into(),
                url_prefix: StdArc::from("http://x"),
                chunks: Vec::new(),
            }
        }
        let old: OldFileMap = [
            (
                "changed-size.dat".to_string(),
                OldFile {
                    md5: crate::util::Md5::parse_hex(A).expect("a digest"),
                    size: 20,
                },
            ),
            (
                "changed-digest.dat".to_string(),
                OldFile {
                    md5: crate::util::Md5::parse_hex(B).expect("a digest"),
                    size: 20,
                },
            ),
            (
                "same.dat".to_string(),
                OldFile {
                    md5: crate::util::Md5::parse_hex(A).expect("a digest"),
                    size: 20,
                },
            ),
            (
                "upper.dat".to_string(),
                OldFile {
                    md5: crate::util::Md5::parse_hex(A).expect("a digest"),
                    size: 20,
                },
            ),
            (
                "unparseable.dat".to_string(),
                OldFile {
                    md5: crate::util::Md5::parse_hex(A).expect("a digest"),
                    size: 20,
                },
            ),
            (
                "old-only.dat".to_string(),
                OldFile {
                    md5: crate::util::Md5::parse_hex(B).expect("a digest"),
                    size: 5,
                },
            ),
        ]
        .into_iter()
        .collect();
        let plan = RepairPlan::from_files(
            "7.2.0",
            vec![
                planned("changed-digest.dat", A, 20),
                planned("changed-size.dat", A, 21),
                planned("new.dat", A, 20),
                planned("same.dat", A, 20),
                planned("unparseable.dat", "m-not-a-digest", 20),
                planned("upper.dat", &A.to_uppercase(), 20),
            ],
        );

        assert_eq!(
            trusted_rels(&plan, &old),
            ["same.dat", "upper.dat"],
            "only identical (md5, size) identities, in plan order, either digest case"
        );
        assert!(
            trusted_rels(&plan, &OldFileMap::new()).is_empty(),
            "no old manifest trusts nothing (the degraded run)"
        );
    }

    /// `--update`'s old-only input joins the sweep after both advisory
    /// lists: an old path absent from the live manifests is swept even
    /// with no delete entry, an old path the new version still ships is
    /// exempted by the same live subtraction, and duplicates against the
    /// advisory lists keep their first sighting. Old-only keys arrive
    /// sorted, so the order is deterministic.
    #[test]
    fn the_stale_target_adds_old_only_paths_when_updating() {
        use crate::sophon::{OldFile, OldFileMap};

        fn live(rel: &str) -> SophonChunkFile {
            SophonChunkFile {
                file: rel.to_string(),
                ..Default::default()
            }
        }
        fn old_file() -> OldFile {
            OldFile {
                md5: crate::util::Md5::parse_hex("d41d8cd98f00b204e9800998ecf8427e")
                    .expect("a digest"),
                size: 1,
            }
        }
        let deprecated: Vec<String> = vec!["old/legacy.dll".to_string()];
        let patch = vec!["shared.dat".to_string()];
        let per_manifest = vec![FetchedManifest {
            url_prefix: "game".to_string(),
            files: vec![live("game/kept.dat"), live("live.dat")],
        }];
        let old_only: OldFileMap = [
            "game/kept.dat".to_string(),
            "old/aaa.dat".to_string(),
            "old/only.dat".to_string(),
            "shared.dat".to_string(),
        ]
        .into_iter()
        .map(|rel| (rel, old_file()))
        .collect();

        let stale = build_stale_list(deprecated.into(), patch, &per_manifest, Some(&old_only));

        assert_eq!(
            &stale[..],
            [
                "old/legacy.dll",
                "shared.dat",
                "old/aaa.dat",
                "old/only.dat"
            ],
            "advisory lists first, then sorted old-only paths minus live ones"
        );
    }
}
