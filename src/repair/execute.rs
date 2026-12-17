use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use girpr_chunk_cost::nonneg;

use anyhow::Context;

// The single-writer lock lives in its own leaf crate, so a repair-phase edit
// leaves it cached and a lock-only test target can skip the product facade.
use girpr_lock as lock;
use girpr_repair_plan::{
    FileId, LocalChunkMap, PatchCandidate, PlannedFile, PurgeKeys, PurgePlan, RepairPlan,
    est_file_download_bytes,
};
use girpr_staging::{STAGE_TEMP_PREFIX, STAGE_TEMP_SUFFIX, StagingStore};
use girpr_util_path::atomic::ClaimedTemp;

use crate::config::{RunCtx, RunExit, RunFailure};
use crate::phase::PhaseTimer;
use crate::report::{Outcome, StoppedBy, Summary};
use crate::util;

use super::{
    Meta, PlanPhase, audio, jobs, persistent, persistent_exec, phases, purge, session, staging_exec,
};

/// The execute half: everything here may touch the disk.
///
/// Entered only with a completed [`PlanPhase`], so every refusal has already
/// happened and `create_dir_all` below is the first mutation. The stale sweep
/// runs immediately after the audio selection and before `--purge-before`, so
/// its targets are gone before any repair bytes land. The early returns keep
/// their order and meaning: `--check-only` (success/found damage),
/// `--purge-only` (success/limit), a runtime ceiling (limit), a failed file
/// (write), then the post-phase (success/limit).
pub(super) async fn execute_phase(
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
        // The old identities fed the plan half's trust filter and stale
        // sweep; the execute half re-derives nothing from them.
        old_files: _,
        persistent,
        recorder,
        observations,
        manifest_observations,
        staging,
        // The plan half's enumeration fed its estimates and `PLAN` keys;
        // the execute half re-checks presence under the lock per unit
        // (authoritative), so this snapshot is discarded here by name.
        staged_set: _,
        staging_root,
        stage_work,
        patch_candidates,
        patch_bundles,
        patch_disk,
    } = phase;
    let readonly = ctx.readonly();

    // === execution phase: everything below may touch the disk ===

    // 5. prepare `game_dir`, then take the single-writer lock.
    let (game_dir, root, game_dir_canonical) = prepare_install(ctx, game_dir, readonly)?;
    let _lock = acquire_lock(ctx, &game_dir, game_dir_canonical, readonly)?;

    // Staging prepare, immediately after the game lock (game always before
    // store — one global lock order, so no two runs can deadlock), before
    // any install write. Writable runs rebuild the store at its canonical
    // root under the store lock; read-only modes skip it entirely and
    // thread the plan phase's read-only store instead. The guard is held
    // for the whole run scope below.
    let (prepared_staging, _staging_lock) =
        prepare_staging(ctx, &game_dir, staging_root.as_deref())?;
    let effective_staging = prepared_staging.clone().or_else(|| staging.clone());

    // The store inputs are fixed once the install root is resolved: every
    // terminal return below hands this same bag to `finish_with_store`, so
    // no return can commit against a different root — or a different set
    // of observations — than the run actually used.
    let store_inputs = StoreInputs {
        ctx,
        session,
        recorder,
        meta: &meta,
        observations: &observations,
        manifest_observations: &manifest_observations,
        game_dir: &game_dir,
    };

    // Stage-only: stage the missing blobs and touch no install file, so
    // this branch precedes the audio write, the stale sweep and every
    // purge. It returns through `finish_with_store` like every other
    // terminal return; `session::store` is a no-op here (stage-only
    // conflicts with both resume modes, and a plain session's
    // `should_store` is false besides), so no resume key is recorded.
    if ctx.stage_only {
        let Some(store) = effective_staging.clone() else {
            return Err(RunFailure::usage(anyhow::anyhow!(
                "--stage-only requires --staging-dir"
            )));
        };
        let (mut summary, tallies) = staging_exec::run_staging(
            ctx,
            staging_exec::StageMode::StageOnly,
            store,
            stage_work.work,
            http.clone(),
            summary,
        )
        .await;
        apply_staging_flags(ctx, &mut summary);
        if tallies.stopped_download {
            note_stopped(&mut summary, StopFlag::Download);
        }
        // A failed blob outranks a ceiling as the exit, mirroring the
        // normal window's precedence (`failed_file_outranks_limit`); the
        // ceiling is still recorded in `SUMMARY stopped=` above.
        let code = if tallies.failed > 0 {
            RunExit::Write
        } else if tallies.stopped_download {
            RunExit::Limit
        } else {
            RunExit::Success
        };
        return finish_with_store(store_inputs, summary, code);
    }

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
        note_stopped(&mut summary, StopFlag::DeleteBytes);
        return finish_with_store(store_inputs, summary, RunExit::Limit);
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
        persistent_exec::relocate_stranded_av(
            ctx,
            &game_dir,
            root.as_ref(),
            &meta.config.exe_file_name,
            state,
        )?;
    }

    // 5.2 files-cleanup before.
    run_purge_before(ctx, purge_plan.clone(), &mut summary).await?;

    // 5.5 check-only: verify only, then return. Nothing is written.
    if ctx.check_only {
        if ctx.with_persistent {
            summary.flags.persistent = Some(persistent::PersistentStatus::Listed.as_str());
        }
        let (mut summary, code) = run_check_only(
            ctx,
            jobs::UnitInputs {
                http: http.clone(),
                game_dir: game_dir.to_path_buf(),
                root: root.clone(),
                filtered_plan: Arc::clone(&filtered_plan),
                local_map: Arc::clone(&local_map),
                staging: effective_staging.clone(),
                scan,
                exe_file_name: meta.config.exe_file_name.clone(),
                persistent: persistent.clone(),
                recorder: store_inputs.recorder.clone(),
                // Check-only never patches: no candidates, no slices, no
                // disk figures ride into its window.
                patch_candidates: Arc::new(HashMap::new()),
                patch_slices: Arc::new(HashMap::new()),
                patch_disk: None,
            },
            summary,
        )
        .await?;
        // Inert under staging, but the keys still report: a
        // check-only run consumes nothing, so both keys read zero.
        apply_staging_flags(ctx, &mut summary);
        return Ok((summary, code));
    }

    // 5.6 purge-only: every phase but the unit window.
    if ctx.purge_only {
        let (mut summary, code) = run_purge_only(
            ctx,
            &game_dir,
            purge_keys,
            purge_plan.as_deref(),
            &meta,
            persistent.as_deref(),
            summary,
        )
        .await?;
        // Inert under staging, but the keys still report, as in
        // the check-only branch above.
        apply_staging_flags(ctx, &mut summary);
        return Ok((summary, code));
    }

    // Pre-stage pass: populate the store with the filtered plan's distinct
    // missing blobs before the unit window consumes from it. Best-effort —
    // a fetch failure warns and counts in diagnostics, the window's network
    // fallback is the backstop, and no tick moves. Skipped entirely on a
    // read-only, check-only or purge-only run (the last two already
    // returned above; the guard states the whole rule in one place).
    if !readonly
        && !ctx.check_only
        && !ctx.purge_only
        && let Some(store) = effective_staging.clone()
    {
        let (next_summary, _tallies) = staging_exec::run_staging(
            ctx,
            staging_exec::StageMode::Prestage,
            store,
            stage_work.work,
            http.clone(),
            summary,
        )
        .await;
        summary = next_summary;
    }

    // Patch bundles: resolve each needed bundle object once, before
    // the unit window, against the staging store -- present blobs are
    // sliced where they lie, missing ones are downloaded into the
    // store (bounded by the download ceiling) and stay there after
    // the run, so there is no run-scoped temp to keep alive. Only
    // bundles whose source verifies download-worthy are touched at
    // all (see `fetch_patch_bundles`). Read-only modes never reach
    // here with candidates (the plan derived none), and the fetch
    // itself re-guards on the same conditions. A bundle failure
    // leaves its files without slices: they fall back to chunk
    // writing in the window. A download-ceiling refusal stops the run
    // (`StoppedBy::Download`) instead -- falling back would spend more
    // wire against a tripped meter. Limits install here, as the
    // pre-stage pass installs its own; the window reinstalls the same
    // values before its first unit.
    let mut patch_slices_map: HashMap<String, super::file::PatchSliceSource> = HashMap::new();
    if !patch_bundles.is_empty() {
        install_run_limits(ctx, &mut summary);
        patch_slices_map = fetch_patch_bundles(
            ctx,
            &http,
            effective_staging.as_deref(),
            &game_dir,
            root.as_ref(),
            &patch_bundles,
            &patch_candidates,
            &filtered_plan,
            &local_map,
            patch_disk.as_deref(),
            &summary,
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
            staging: effective_staging,
            scan,
            exe_file_name: meta.config.exe_file_name.clone(),
            persistent: persistent.clone(),
            recorder: store_inputs.recorder.clone(),
            patch_candidates: Arc::clone(&patch_candidates),
            patch_slices: Arc::new(patch_slices_map),
            patch_disk,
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
        return finish_with_store(store_inputs, summary, code);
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
        return finish_with_store(store_inputs, summary, code);
    }

    finish_with_store(store_inputs, summary, RunExit::Success)
}

/// Cut one [`super::file::PatchSliceSource`] per rel of `bundle`
/// whose `[offset, offset+length)` window fits inside `actual_len`
/// bytes of `source_path`, dropping (and warning once about) the
/// rest. The checked arithmetic is the fetch's panic firewall over
/// server-derived offsets/lengths: a negative bound, an overflowing
/// end, or an end past the bytes that arrived drops that rel's
/// slice -- server numbers never index a file unchecked.
fn cut_patch_slices(
    bundle: &super::plan::PatchBundlePlan,
    candidates: &HashMap<String, PatchCandidate>,
    source_path: &Path,
    actual_len: u64,
    slices: &mut HashMap<String, super::file::PatchSliceSource>,
) {
    let mut dropped = 0usize;
    for rel in &bundle.rels {
        let Some(candidate) = candidates.get(rel) else {
            continue;
        };
        let slice = (candidate.diff_offset >= 0 && candidate.diff_length >= 0)
            .then(|| {
                let offset = u64::try_from(candidate.diff_offset).ok()?;
                let length = u64::try_from(candidate.diff_length).ok()?;
                let end = offset.checked_add(length)?;
                (end <= actual_len).then_some(super::file::PatchSliceSource {
                    file: source_path.to_path_buf(),
                    offset,
                    length,
                })
            })
            .flatten();
        match slice {
            Some(slice) => {
                slices.insert(rel.clone(), slice);
            }
            None => dropped += 1,
        }
    }
    if dropped > 0 {
        tracing::warn!(
            bundle = %bundle.diff_id,
            dropped,
            "patch slices outside the fetched bundle; those files fall back to chunk writing"
        );
    }
}

/// One cheap-gate-passing candidate whose patch source the
/// pre-filter must verify before its bundle may be touched: the
/// cloned planned file and candidate, carried onto the blocking pool
/// where the streamed source reads run.
struct PatchSourceCheck {
    bundle: usize,
    candidate: PatchCandidate,
    file: PlannedFile,
}

/// Resolve every planned patch bundle against the staging store,
/// cutting a [`super::file::PatchSliceSource`] per rel whose slice
/// lies inside its bundle object.
///
/// Validate before download: a bundle is touched only when at least
/// one referencing candidate passes the download-worthiness
/// pre-filter -- (a) its slice beats the unstaged chunk-download
/// estimate (the executor's exact spelling), (b) the disk plan has
/// figures for its file, and (c) its mode-2 source is intact
/// (resolution + size/streamed-MD5 verification through the
/// executor's own helpers, on the blocking pool). The executor
/// revalidates everything at attempt time, so a source swapped
/// between the pre-filter and the attempt is still refused there.
///
/// A stageable bundle (`identity` decided at derivation) that is
/// already in the store is verified before slicing -- exact
/// metadata length, then one streamed MD5 against the identity --
/// and cuts its slices at the blob path with no download and no
/// reservation. A blob that fails verification (rot, a chunk frame
/// at the bundle's key, a hand edit) is unlinked as corrupt and the
/// bundle falls through to the miss path in the same pass, the
/// chunk store's self-heal parity: without it a poisoned blob would
/// short-circuit every later run at the executor's digest gate.
/// A miss reserves the declared size on
/// the live download meter, streams into a claimed shard temp,
/// settles by consumed bytes on every outcome, gates the temp
/// (exact size, then whole-bundle MD5) and only then publishes it
/// into the store, where it stays after the run. Reserve/settle
/// mirrors the chunk-body discipline (`write_downloaded_chunk`): a
/// refused reservation trips `StoppedBy::Download` and stops the
/// pass (the window then answers Stopped for every unit): chunk
/// fallback against a tripped ceiling would only spend more. Any
/// other failure -- IO, network, a status, a size/MD5 gate -- warns
/// once per bundle and leaves its files sliceless, so they fall
/// back to chunk writing; it never fails the run.
#[allow(clippy::too_many_arguments)]
async fn fetch_patch_bundles(
    ctx: &RunCtx,
    http: &reqwest::Client,
    store: Option<&StagingStore>,
    game_dir: &Path,
    root: Option<&util::PathRoot>,
    plans: &[super::plan::PatchBundlePlan],
    candidates: &HashMap<String, PatchCandidate>,
    filtered_plan: &RepairPlan,
    local_map: &LocalChunkMap,
    patch_disk: Option<&super::scope::report::DiskPlan>,
    summary: &Summary,
) -> HashMap<String, super::file::PatchSliceSource> {
    let mut slices: HashMap<String, super::file::PatchSliceSource> = HashMap::new();
    if plans.is_empty()
        || ctx.readonly()
        || ctx.check_only
        || ctx.purge_only
        || ctx.stage_only
        || !ctx.patch_enabled
        || ctx.repair_mode != girpr_repair_policy::RepairMode::Temp
    {
        return slices;
    }
    // Defensive: eligibility already guarantees a store on the
    // production path (derivation required one); a hand-built context
    // without one simply patches nothing.
    let Some(store) = store else {
        return slices;
    };

    // The filtered plan indexed once for the cheap gates: rel ->
    // (file id, planned file).
    let mut by_rel: HashMap<&str, (FileId, &PlannedFile)> = HashMap::new();
    for (index, file) in filtered_plan.files().iter().enumerate() {
        by_rel.insert(file.rel.as_str(), (FileId::new(index), file));
    }

    // Pre-filter steps (a) and (b): pure arithmetic and map lookups,
    // no I/O. A candidate failing either is not download-worthy and
    // never reaches a source read.
    let mut source_checks: Vec<PatchSourceCheck> = Vec::new();
    for (bundle_index, bundle) in plans.iter().enumerate() {
        if bundle.identity.is_none() {
            continue;
        }
        for rel in &bundle.rels {
            let Some(candidate) = candidates.get(rel) else {
                continue;
            };
            let Some((file_id, file)) = by_rel.get(rel.as_str()) else {
                continue;
            };
            let estimate = est_file_download_bytes(file, local_map.get(rel), None);
            if nonneg(candidate.diff_length) >= estimate {
                continue;
            }
            if patch_disk.and_then(|disk| disk.for_id(*file_id)).is_none() {
                continue;
            }
            source_checks.push(PatchSourceCheck {
                bundle: bundle_index,
                candidate: candidate.clone(),
                file: (*file).clone(),
            });
        }
    }

    // Pre-filter step (c): the streamed source reads run inside one
    // blocking-pool task, sequentially in bundle order -- never on
    // async runtime threads. The first passing rel decides its
    // bundle; a bundle no rel passes is never downloaded from.
    let mut worthy_bundles: HashSet<usize> = HashSet::new();
    if !source_checks.is_empty() {
        let check_game_dir = game_dir.to_path_buf();
        let check_root = root.cloned();
        let verified = spawn_blocking_traced(move || {
            let mut passed: HashSet<usize> = HashSet::new();
            for check in &source_checks {
                if passed.contains(&check.bundle) {
                    continue;
                }
                let Ok(final_path) =
                    util::resolve_rel(&check_game_dir, check_root.as_ref(), &check.file.rel)
                else {
                    continue;
                };
                if super::file::verify_patch_source(
                    &check_game_dir,
                    check_root.as_ref(),
                    &final_path,
                    &check.candidate,
                    &check.file,
                )
                .is_ok()
                {
                    passed.insert(check.bundle);
                }
            }
            passed
        })
        .await;
        match verified {
            Ok(passed) => worthy_bundles = passed,
            Err(e) => {
                let wording = girpr_async_join::Wording::new(
                    "patch source pre-filter",
                    girpr_async_join::DEFAULT_FALLBACK,
                );
                tracing::warn!(
                    error = %girpr_async_join::join_failure(e, &wording),
                    "patch source pre-filter failed; patch files fall back to chunk writing"
                );
            }
        }
    }

    for (bundle_index, bundle) in plans.iter().enumerate() {
        if summary.stopped_by() != StoppedBy::None {
            break;
        }
        let Some(identity) = bundle.identity else {
            // Unstageable (decided and warned at derivation): no
            // download, no slices.
            continue;
        };
        if !worthy_bundles.contains(&bundle_index) {
            continue;
        }

        // Store hit: verify the blob, then slice it where it lies.
        // Presence is authoritative under the held store lock -- the
        // plan-time enumeration snapshot is not consulted for
        // bundles. Verification is exact metadata length plus one
        // streamed MD5 against the identity (always declared for a
        // stageable bundle): the executor re-digests the whole
        // bundle per candidate file anyway, so one pass here is not
        // a new cost class, and it is what keeps a poisoned blob
        // (same-length rot publishes through the rename atomically,
        // so a torn publish cannot plant one -- rot, a chunk frame
        // at this key, or a hand edit can) from short-circuiting
        // every later run. A mismatch unlinks the blob as corrupt
        // -- the chunk consume seam's self-heal -- and falls
        // through to the miss path below in this same pass; an
        // unverifiable blob (stat/open/digest I/O, a non-regular
        // file) keeps the old warn-and-sliceless behaviour. The
        // executor's whole-bundle digest gate remains the per-file
        // authority over whatever is sliced here.
        if store.present(identity) {
            let blob_path = store.blob_path(identity);
            enum Hit {
                Verified(u64),
                Corrupt,
                Unusable,
            }
            let declared_len = u64::try_from(identity.size).unwrap_or(u64::MAX);
            let hit = match std::fs::metadata(&blob_path) {
                Ok(meta) if !meta.is_file() => {
                    tracing::warn!(
                        bundle = %bundle.diff_id,
                        "patch bundle in the staging store is not a regular file; its files fall back to chunk writing"
                    );
                    Hit::Unusable
                }
                Ok(meta) if meta.len() != declared_len => {
                    tracing::warn!(
                        bundle = %bundle.diff_id,
                        expect = declared_len,
                        got = meta.len(),
                        "patch bundle in the staging store has the wrong size; re-downloading it"
                    );
                    Hit::Corrupt
                }
                Ok(meta) => {
                    let digest = (|| {
                        let mut handle = std::fs::File::open(&blob_path)?;
                        util::md5::with_hash_scratch(|buf| {
                            util::md5::md5_reader_digest_with_buf(&mut handle, buf)
                        })
                    })();
                    match digest {
                        Ok(digest) if digest == identity.digest => Hit::Verified(meta.len()),
                        Ok(digest) => {
                            tracing::warn!(
                                bundle = %bundle.diff_id,
                                expect = %identity.digest.to_hex(),
                                got = %digest.to_hex(),
                                "patch bundle in the staging store fails its md5 gate; re-downloading it"
                            );
                            Hit::Corrupt
                        }
                        Err(e) => {
                            tracing::warn!(
                                bundle = %bundle.diff_id,
                                error = %e,
                                "cannot digest the patch bundle in the staging store; its files fall back to chunk writing"
                            );
                            Hit::Unusable
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!(
                        bundle = %bundle.diff_id,
                        error = %e,
                        "cannot stat the patch bundle in the staging store; its files fall back to chunk writing"
                    );
                    Hit::Unusable
                }
            };
            match hit {
                Hit::Verified(len) => {
                    cut_patch_slices(bundle, candidates, &blob_path, len, &mut slices);
                    continue;
                }
                Hit::Corrupt => store.unlink_corrupt(identity),
                Hit::Unusable => continue,
            }
        }

        // Miss: reserve the declared size before any byte is spent.
        let reserved = nonneg(bundle.declared_size);
        if !summary.reserve_download_bytes(reserved) {
            summary.stop(StoppedBy::Download);
            tracing::warn!(
                limit = ?summary.max_download_bytes(),
                have = summary.download.live(),
                "download-bytes ceiling reached -> stopping the run"
            );
            break;
        }
        let mut consumed = 0u64;
        let downloaded = async {
            let shard = store.shard_dir(&identity.digest);
            std::fs::create_dir_all(&shard)
                .with_context(|| format!("create staging shard {}", shard.display()))?;
            let mut tmp = ClaimedTemp::claim(&shard, STAGE_TEMP_PREFIX, STAGE_TEMP_SUFFIX)
                .with_context(|| format!("claim staging temp in {}", shard.display()))?;
            let base = girpr_fetch::sophon::stream::url_base(&bundle.url_prefix)?;
            let written = girpr_fetch::sophon::stream_raw_file(girpr_fetch::sophon::RawFileFetch {
                client: http,
                backoff: &ctx.backoff,
                base: &base,
                id: &bundle.diff_id,
                max_bytes: reserved,
                consumed: &mut consumed,
                sink: tmp.as_file_mut(),
            })
            .await?;
            // Gates before publish, in order: the streamed bytes are
            // exactly the declared size, flushed and synced, and
            // their whole-bundle MD5 is the declared digest. Any
            // failure drops the claimed temp (`ClaimedTemp` removes
            // it) -- nothing is published.
            anyhow::ensure!(
                written == reserved,
                "patch bundle size mismatch: expect {reserved} got {written}"
            );
            tmp.as_file_mut()
                .flush()
                .context("flush patch bundle temp")?;
            tmp.as_file().sync_all().context("sync patch bundle temp")?;
            let digest = util::md5::with_hash_scratch(|buf| {
                util::md5::md5_reader_digest_with_buf(tmp.as_file_mut(), buf)
            })
            .context("digest patch bundle temp")?;
            anyhow::ensure!(
                digest == identity.digest,
                "patch bundle md5 mismatch: expect {} got {}",
                identity.digest.to_hex(),
                digest.to_hex()
            );
            store
                .publish(tmp, identity)
                .context("publish patch bundle into the staging store")?;
            Ok::<u64, anyhow::Error>(written)
        }
        .await;
        // Settle by consumed bytes on every outcome out of the
        // reservation above: a failure before any body (bad prefix,
        // uncreatable shard, unclaimable temp) refunds it whole, a
        // drained or gated body keeps what crossed the wire.
        super::file::settle_download_reservation(summary, reserved, consumed, "a patch bundle");
        match downloaded {
            Err(e) => {
                tracing::warn!(
                    bundle = %bundle.diff_id,
                    files = bundle.rels.len(),
                    error = %format!("{e:#}"),
                    "patch bundle unavailable; its files fall back to chunk writing"
                );
            }
            Ok(actual_len) => {
                let blob_path = store.blob_path(identity);
                cut_patch_slices(bundle, candidates, &blob_path, actual_len, &mut slices);
            }
        }
    }
    slices
}

/// What a terminal return hands the store commit: the context, the session
/// being committed, the recorder's gated rows, the metadata and the two
/// observation sets the commit is built against, and the resolved install
/// root. Built once in [`execute_phase`] and handed, unchanged, to every
/// return that reaches the store, so no return can commit against a
/// different root or observation set than another.
struct StoreInputs<'a> {
    ctx: &'a RunCtx,
    session: &'a session::Session,
    recorder: Option<session::Recorder>,
    meta: &'a Meta,
    observations: &'a session::TargetObservations,
    manifest_observations: &'a session::ManifestObservations,
    game_dir: &'a Path,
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
fn finish_with_store(
    inputs: StoreInputs<'_>,
    mut summary: Summary,
    code: RunExit,
) -> Result<(Summary, RunExit), RunFailure> {
    let StoreInputs {
        ctx,
        session,
        recorder,
        meta,
        observations,
        manifest_observations,
        game_dir,
    } = inputs;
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
        summary.flags.resume_state = Some(outcome.state.as_str());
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

/// Prepare the staging store for a writable run: create its root, re-check
/// overlap against the execute-phase canonical game dir, take the store
/// lock, ensure the marker and sweep leftover temps — in that order, under
/// the lock, immediately after the game lock.
///
/// Read-only runs (`--dry-run`, `--check-only`, `--purge-only`) and
/// unconfigured runs return `(None, None)` and create nothing: no
/// directory, no lock file, no marker, no sweep. The caller threads the
/// plan phase's read-only store in that case. The guard returned lives in
/// `execute_phase` scope for the whole run, so a concurrent `--stage-only`
/// cannot publish under a consuming repair.
fn prepare_staging(
    ctx: &RunCtx,
    game_dir: &Path,
    staging_root: Option<&Path>,
) -> Result<(Option<Arc<girpr_staging::StagingStore>>, Option<lock::Lock>), RunFailure> {
    let Some(user) = ctx.staging_dir.as_ref() else {
        return Ok((None, None));
    };
    if ctx.readonly() || ctx.check_only || ctx.purge_only {
        return Ok((None, None));
    }
    // The plan phase threads the resolved root beside the configured flag;
    // a hand-built context without one has nothing to prepare against.
    let Some(root) = staging_root else {
        return Ok((None, None));
    };
    // A failed mkdir is a write-path failure naming the path, the
    // `prepare_install` precedent.
    std::fs::create_dir_all(root)
        .with_context(|| format!("create staging dir {}", root.display()))
        .map_err(RunFailure::write)?;
    // The directory exists now, so the whole path canonicalizes: re-run
    // the overlap check against the execute-phase canonical game dir as
    // defence in depth (the plan-phase check is the user-facing one, and
    // a symlink inside the not-yet-created remainder is only resolved
    // here).
    let canonical = root
        .canonicalize()
        .with_context(|| format!("canonicalize staging dir {}", root.display()))
        .map_err(RunFailure::write)?;
    if girpr_staging::paths_overlap(game_dir, &canonical) {
        return Err(RunFailure::usage(anyhow::anyhow!(
            "--staging-dir {} overlaps --game-path {}; the store must live outside the install",
            user.display(),
            ctx.game_dir.display()
        )));
    }
    // The store lock, game-lock-first order already established by the
    // caller. A held lock is a write-class refusal naming the lock file,
    // the `acquire_lock` mapping.
    let guard = lock::Lock::acquire_canonical(&canonical)
        .map_err(|e| RunFailure::write(e.context("staging lock")))?;
    tracing::info!(path = %guard.path().display(), "staging lock taken");
    let store = Arc::new(girpr_staging::StagingStore::open(canonical));
    // Under the lock: a foreign directory or an unsupported marker is a
    // usage refusal (the operator pointed the flag at the wrong place);
    // an I/O failure underneath the classification is a write refusal.
    match store.ensure_marker() {
        Ok(()) => {}
        Err(err @ girpr_staging::StagingError::ForeignDir { .. })
        | Err(err @ girpr_staging::StagingError::MarkerMismatch { .. }) => {
            return Err(RunFailure::usage(anyhow::anyhow!(
                "--staging-dir {}: {err}",
                user.display()
            )));
        }
        Err(err @ girpr_staging::StagingError::Io(_)) => {
            return Err(RunFailure::write(anyhow::anyhow!(
                "--staging-dir {}: {err}",
                user.display()
            )));
        }
    }
    store.sweep_temps();
    Ok((Some(store), Some(guard)))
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
pub(super) fn spawn_blocking_traced<F, R>(f: F) -> tokio::task::JoinHandle<R>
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
/// [`super::plan::disk_planning_join_failure`] for why the rendering goes
/// through the leaf.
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
/// Check-only is another purpose of the same unit executor: base files plus,
/// when the tier is present, one item per persistent asset, mirror and
/// refreshed marker. The executor owns the single ticker, folds the counters
/// and emits the ordered `CHECK fail` lines; the persistent group's plan-phase
/// SUMMARY flags stay as they were.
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
        summary.flags.persistent = Some(persistent::PersistentStatus::Skipped.as_str());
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
pub(super) fn install_run_limits(ctx: &RunCtx, summary: &mut Summary) {
    summary.set_download_limit(ctx.limits.download_bytes);
    summary.set_verified_download_limit(ctx.limits.verified_download_bytes);
    summary.set_write_limit(ctx.limits.write_bytes);
    summary.set_verified_write_limit(ctx.limits.verified_write_bytes);
    summary.set_mem_pool_limit(ctx.limits.global_mem_budget_bytes);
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
        summary.flags.persistent = Some(persistent::PersistentStatus::Listed.as_str());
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
/// Fill the staging `SUMMARY` keys from the run's staged atomics, iff
/// `--staging-dir` was configured. A stage-only run emits `staged_bytes`
/// only (its executor tallies bytes without consumption hits); every other
/// run emits both counters. Called from [`apply_run_flags`] and from the
/// stage-only branch, which returns before `apply_run_flags` would run.
fn apply_staging_flags(ctx: &RunCtx, summary: &mut Summary) {
    if ctx.staging_dir.is_some() {
        if ctx.stage_only {
            // Explicitly clear any plan-half seed: a stage-only run emits
            // `staged_bytes` only, even over the seeded `staged_hits`.
            summary.flags.staged_hits = None;
            summary.flags.staged_bytes = Some(summary.staged_bytes.load(Ordering::Relaxed));
        } else {
            summary.flags.staged_hits = Some(summary.staged_hits.load(Ordering::Relaxed));
            summary.flags.staged_bytes = Some(summary.staged_bytes.load(Ordering::Relaxed));
        }
    }
}

fn apply_run_flags(ctx: &RunCtx, summary: &mut Summary) -> Option<RunExit> {
    apply_staging_flags(ctx, summary);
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
    // The peak staged payload, when either RAM budget was asked for: the pool
    // and the per-job cap both make the figure meaningful, and the key keeps
    // its one meaning (peak held at once) whichever flag asked.
    if ctx.limits.global_mem_budget_bytes.is_some() || ctx.limits.job_mem_budget_bytes.is_some() {
        summary.flags.peak_mem_budget_bytes = Some(summary.peak_mem_budget_bytes());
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
    // the temp path's `.tmp` is resumed after per-chunk MD5 validation, the in-place path's
    // correct chunks stay correct — but it is state, so `SUMMARY` says so
    // rather than leaving it to be discovered.
    //
    // The value is the **flag** that bound, not a vocabulary word: it says
    // which ceiling it was without the reader having to know a mapping, and it
    // scales with the number of ceilings.
    let stopped = summary.stopped_by();
    let stop_flag = StopFlag::from_stopped_by(stopped)?;
    tracing::error!(
        "stopped: {} is a hard stop, at {} bytes (the {} figure); \
         .tmp files left in place are resumed by the next run",
        stop_flag.flag(),
        stopped.count(summary),
        stopped.figure()
    );
    note_stopped(summary, stop_flag);
    Some(RunExit::Limit)
}

/// A ceiling that bound the run, named by the flag the operator passed.
///
/// The four meter ceilings are the [`StoppedBy`] values; the delete ceiling
/// joins them here because it bounds a delete total rather than a meter, so
/// no meter stop ever carries it, but `SUMMARY stopped=` names it the same
/// way. [`StopFlag::flag`] is the emit boundary: the string it returns is
/// the published `stopped=` value, unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopFlag {
    Download,
    Write,
    VerifiedDownload,
    VerifiedWrite,
    DeleteBytes,
}

impl StopFlag {
    /// The flag as the user typed it.
    fn flag(self) -> &'static str {
        match self {
            StopFlag::Download => "--max-download-bytes",
            StopFlag::Write => "--max-write-bytes",
            StopFlag::VerifiedDownload => "--max-verified-download-bytes",
            StopFlag::VerifiedWrite => "--max-verified-write-bytes",
            StopFlag::DeleteBytes => "--max-delete-bytes",
        }
    }

    /// The meter stop as a stop flag, or `None` when no ceiling bound.
    fn from_stopped_by(stopped_by: StoppedBy) -> Option<Self> {
        match stopped_by {
            StoppedBy::None => None,
            StoppedBy::Download => Some(StopFlag::Download),
            StoppedBy::Write => Some(StopFlag::Write),
            StoppedBy::VerifiedDownload => Some(StopFlag::VerifiedDownload),
            StoppedBy::VerifiedWrite => Some(StopFlag::VerifiedWrite),
        }
    }
}

/// Record which ceiling bound the run, keeping the first one that did.
///
/// `SUMMARY`'s `stopped=` names the flag that bound, so a later ceiling (the
/// post-phase delete budget after a clean unit window) must not rewrite the
/// answer the earlier one already gave.
fn note_stopped(summary: &mut Summary, flag: StopFlag) {
    if summary.flags.stopped.is_none() {
        summary.flags.stopped = Some(flag.flag());
    }
}

/// Count one failed unit, run its extra tally, and abort a fail-fast run.
///
/// The failed unit is honestly counted first; `tally` then records whatever
/// only this caller knows (a persistent asset's failed tally, say) before
/// `--fail-fast` stops new work. The per-site log line stays with the caller:
/// its wording is the caller's, and it is emitted before this fold so the
/// abort still follows the line that explains it.
pub(super) fn note_failed(summary: &Summary, tally: impl FnOnce()) {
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
            note_stopped(summary, StopFlag::DeleteBytes);
            RunExit::Limit
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::plan::{disk_planning_join_failure, purge_planning_join_failure};
    use super::{
        RunExit, StopFlag, Summary, apply_run_flags, failed_file_outranks_limit, finish,
        note_failed, note_stopped, phases, prepare_install, purge_delete_join_failure,
        spawn_blocking_traced,
    };
    use std::path::PathBuf;
    use std::sync::atomic::Ordering;

    use crate::report::StoppedBy;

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

    /// The `stopped=` spellings are the published flag names, and the meter
    /// stops map onto them one-to-one; no stop maps to nothing.
    #[test]
    fn stop_flag_spellings_are_the_published_flag_names() {
        for (flag, spelling) in [
            (StopFlag::Download, "--max-download-bytes"),
            (StopFlag::Write, "--max-write-bytes"),
            (StopFlag::VerifiedDownload, "--max-verified-download-bytes"),
            (StopFlag::VerifiedWrite, "--max-verified-write-bytes"),
            (StopFlag::DeleteBytes, "--max-delete-bytes"),
        ] {
            assert_eq!(flag.flag(), spelling);
        }
        assert_eq!(StopFlag::from_stopped_by(StoppedBy::None), None);
        assert_eq!(
            StopFlag::from_stopped_by(StoppedBy::VerifiedWrite),
            Some(StopFlag::VerifiedWrite)
        );
    }

    /// `SUMMARY`'s `stopped=` names the **first** ceiling to bind: a later
    /// phase that also hits one must not rewrite the answer.
    #[test]
    fn the_first_ceiling_to_bind_keeps_the_stopped_flag() {
        let mut summary = Summary::new();
        note_stopped(&mut summary, StopFlag::Write);
        note_stopped(&mut summary, StopFlag::DeleteBytes);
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
