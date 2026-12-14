//! The post-phase: Starward-handling audio move + `config.ini` bump, then the
//! optional files-cleanup (docs/girpr/repair-chunk-spec.md step 7).
//!
//! Upstream counterparts at `reference-projects/Starward-next`
//! @ `ae5fcf9759289d86950ec486cf0daeb9a73616cc` are named steps, not this
//! phase's order: `StepBase.MoveCachedResourceAsync` for the audio move
//! (`src/Starward.GameInstall/Step/StepBase.cs` lines 110-127, called by
//! `ChunkRepairStep` and `ChunkUpdateStep`), then `DeprecatedFileStep` and
//! finally `ConfigIniStep` in `GameInstallRunner.PrepareContextStepsAsync`
//! (lines 351-358 of `src/Starward.GameInstall/GameInstallRunner.cs`); the
//! forced channel/sub_channel/game_biz values come from
//! `GameInstallRunner.PrepareContextAsync` (lines 170-173 there). Girpr's own
//! order below is girpr's, not that step sequence.
//!
//! Order matters and is load-bearing:
//! 1. audio cache → res move (Starward parity; prevents stranded duplicates),
//! 2. `--purge-after` files-cleanup,
//! 3. `config.ini` bump last, so the on-disk version only advances once the
//!    bytes are in place.
//!
//! The stale sweep (legacy deprecated files unioned with patch-build deletes,
//! minus every path the live chunk manifests still carry) no longer lives here:
//! the execute half runs it before `--purge-before` and before any repair byte
//! lands. Its shared delete sink is the `stale_sweep` submodule, because it
//! applies the same scope and containment safety rules as the audio move.
//!
//! The whole phase is skipped by `--check-only`/`--print-plan` and whenever
//! any file failed. `--dry-run` reaches it, but every destructive step below
//! lists instead of acting, and the `config.ini` bump is skipped.

mod audio_move;
mod purge_after;
mod stale_sweep;

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};

use crate::config::{RunCtx, RunFailure};
use crate::report::Summary;
use crate::util;
use audio_move::spawn_audio_move;
use purge_after::purge_after_pass;

use super::metadata::Meta;
use crate::repair::persistent::{self, PersistentState, Suppression};
use girpr_persistent_plan::scope_decision;
use girpr_repair_plan::{PurgeKeys, PurgePlan};

pub(crate) use stale_sweep::{StaleOutcome, spawn_delete_stale};

/// Run the post-phase.
///
/// Failures in the bookkeeping the launcher depends on are fatal (`exit 3`):
/// by that point the bytes are already repaired, so a half-finished
/// `config.ini` write would desync the launcher from the game. The
/// best-effort housekeeping steps — the audio cache move and the cleanup's
/// directory sweep — cannot be retried into success by failing the run, so a
/// refused move or delete is logged and the phase carries on. The stale sweep
/// uses the same best-effort sink from the execute half, before this phase.
///
/// **This phase owns its own `--dry-run` discipline.** It has more than one
/// call site — the repair run, `--purge-only`, and now a dry run — and a gate
/// every caller has to remember is not a gate. Each destructive step below
/// therefore consults `ctx.dry_run` itself.
pub async fn run(
    ctx: &RunCtx,
    game_dir: &Path,
    purge_keys: Option<Arc<PurgeKeys>>,
    before_purge: Option<&PurgePlan>,
    meta: &Meta,
    summary: &mut Summary,
    persistent: Option<&PersistentState>,
) -> Result<PostOutcome, RunFailure> {
    let timer = crate::phase::PhaseTimer::start("post");
    match run_inner(
        ctx,
        game_dir,
        purge_keys,
        before_purge,
        meta,
        summary,
        persistent,
    )
    .await
    {
        Ok(outcome) => {
            timer.finish();
            Ok(outcome)
        }
        // The error path leaves the timer to its drop, which reports the phase
        // as incomplete rather than completed.
        Err(e) => Err(e),
    }
}

/// The body of [`run`], wrapped so the timer only claims a completion on `Ok`.
async fn run_inner(
    ctx: &RunCtx,
    game_dir: &Path,
    purge_keys: Option<Arc<PurgeKeys>>,
    before_purge: Option<&PurgePlan>,
    meta: &Meta,
    summary: &mut Summary,
    persistent: Option<&PersistentState>,
) -> Result<PostOutcome, RunFailure> {
    let dry = ctx.dry_run;
    // The audio move walks the cache and renames/copies its files. It is
    // best-effort, so a panicked task is logged and the phase carries on; it
    // must not stall the runtime while it runs.
    let move_game_dir = game_dir.to_path_buf();
    let move_config = meta.config.clone();
    let move_scope = ctx.path_scope.clone();
    spawn_audio_move(move_game_dir, move_config, move_scope, dry).await;
    if let Some(outcome) =
        purge_after_pass(ctx, game_dir, purge_keys, before_purge, summary).await?
    {
        return Ok(outcome);
    }
    // The persistent state is published here — after every repair and
    // cleanup step, and before the `config.ini` bump below. A delete ceiling
    // returned above, so it publishes nothing. A failed marker or mirror is a
    // write failure, which skips the bump: the version must never advance over
    // an incomplete verification block.
    publish_persistent(
        ctx,
        game_dir,
        &meta.config.exe_file_name,
        persistent,
        dry,
        summary,
    )?;
    // `config.ini` is bumped last so the on-disk version only
    // advances once the bytes are in place. A dry run never put any bytes in
    // place, so it stops here: the mode lists what the phase would do and must
    // leave the launcher's version untouched.
    if dry {
        tracing::info!("dry run: not bumping config.ini");
        return Ok(PostOutcome::DeletedNothing);
    }
    // Two situations make that premise false by construction — the bytes were
    // deliberately *not* put in place:
    //
    // - an active path scope: the run only repaired a subset of the tree,
    // - `--purge-only`: a cleanup put no bytes in place at all.
    //
    // Bumping would be exactly the launcher desync the ordering exists to
    // prevent. Skip it, say so, and let `SUMMARY` carry `config_bumped=0` so a
    // test can assert it instead of reading the file.
    if ctx.path_scope.is_active() {
        tracing::warn!(
            "path scope active: not bumping config.ini, so its game_version still describes the un-scoped parts of the install"
        );
        return Ok(PostOutcome::Ok);
    }
    if ctx.purge_only {
        tracing::warn!("--purge-only: not bumping config.ini; no bytes were repaired");
        return Ok(PostOutcome::Ok);
    }
    util::write_config_ini(
        game_dir,
        &meta.latest,
        ctx.biz.as_str(),
        (ctx.biz.channel(), ctx.biz.sub_channel()),
    )
    .context("write config.ini")
    .map_err(RunFailure::write)?;
    Ok(PostOutcome::Ok)
}

/// Publish the persistent verification state: mirrors first, then the full
/// marker block, so the revision claim is the last persistent bytes written.
///
/// The gates are the ones the plan half decided, plus one re-check: the
/// refreshed block is judged against the scope again before it is listed or
/// written, because refresh can add a marker the plan-time guard never saw.
/// A read-only
/// run lists one line per file and touches nothing; a suppressed scope withholds
/// the whole block; `--purge-only` has no state, but the guard here keeps the
/// invariant local: no bytes in place means no revision claim. Every write is
/// fatal on failure (`RunFailure::write`), unlike the best-effort housekeeping
/// above — a partial marker block is worse than a stale one.
fn publish_persistent(
    ctx: &RunCtx,
    game_dir: &Path,
    exe_file_name: &str,
    persistent: Option<&PersistentState>,
    dry: bool,
    summary: &mut Summary,
) -> Result<(), RunFailure> {
    let Some(state) = persistent else {
        return Ok(());
    };
    if ctx.purge_only {
        tracing::warn!(
            "--purge-only: no bytes were put in place; persistent state is not published"
        );
        return Ok(());
    }
    if state.suppression == Suppression::Suppressed {
        tracing::warn!(
            "persistent markers and mirrors suppressed: a hotfix path is outside the path scope"
        );
        return Ok(());
    }
    // The plan rendered `base_res_version_hash` before the base repair ran.
    // Re-read its source now, so a file the repair created or corrected is
    // hashed from its final bytes — the game wipes Persistent state on a
    // stale hash. One shared helper feeds both this publish and check-only.
    let (markers, omitted) =
        persistent::refresh_markers_after_repair(game_dir, exe_file_name, state)?;
    // The refreshed block can name a marker the plan never rendered — its
    // source was absent at plan time and the repair created it — so the
    // plan-time scope guard never saw that path. Re-run the same decision
    // over the refreshed set before anything is listed or written: a marker
    // or mirror the scope hides refuses the publish exactly as it does at
    // plan time, and no part of the block is written ahead of the refusal.
    if ctx.path_scope.is_active() {
        let decision = scope_decision(&state.plan, &markers, |rel| ctx.path_scope.is_visible(rel));
        if let Some(failure) = persistent::scope_usage_failure(&ctx.path_scope, &decision) {
            return Err(failure);
        }
    }
    if omitted != state.base_hash_omitted {
        // The omit status is only decided now: a source that was absent at
        // plan time can have been created by the repair (and vice versa).
        summary.flags.persistent_base_hash = omitted.then_some("omitted");
    }
    if dry {
        for marker in &markers {
            tracing::info!("dry run: would write marker {}", marker.path);
        }
        for (rel, _) in &state.plan.mirrors {
            tracing::info!("dry run: would write mirror {rel}");
        }
    } else {
        // Mirror values are the verified raw manifests; marker values are the
        // freshly re-read block. Unchanged bodies are not rewritten: the
        // mirrors still precede the marker block, which stays last.
        for (rel, bytes) in &state.plan.mirrors {
            publish_bytes(game_dir, rel, bytes, "mirror")?;
        }
        for marker in &markers {
            publish_bytes(game_dir, &marker.path, marker.value.as_bytes(), "marker")?;
        }
    }
    Ok(())
}

/// Write one persistent file atomically under `game_dir`.
///
/// `rel` is server/dispatcher-derived data, so it is resolved through the same
/// containment gate as every other install path. The parent is created here
/// rather than assumed from the execute phase: the publish is the last act and
/// must stand on its own. A refused path or a failed temp publish is a write
/// failure, which aborts the block and skips the version bump.
fn publish_bytes(game_dir: &Path, rel: &str, bytes: &[u8], kind: &str) -> Result<(), RunFailure> {
    let target = util::contained_join(game_dir, rel)
        .with_context(|| format!("resolve persistent {kind} {rel}"))
        .map_err(RunFailure::write)?;
    // Keep the publisher's refusal for a skipped publish too: a byte-identical
    // file must not be accepted under a spelling a real publish would reject.
    util::atomic::check_atomic_target(&target)
        .with_context(|| format!("publish persistent {kind} {rel}"))
        .map_err(RunFailure::write)?;
    // A clean run would otherwise create a temp, write, flush and rename every
    // mirror and marker even though its bytes are already correct. Compare
    // first; a missing or unreadable target takes the same atomic publish as
    // before. The comparison streams against the bytes to publish — at most
    // their length plus one piece of the target is read — so a replaced
    // target of any size is refused as "different" without being held whole.
    // The compare-then-publish order is the shared helper's; the equality
    // reading, the parent-creation label and the publish label stay here.
    util::atomic::publish_if_differs(
        &target,
        || Ok(util::file_equals_bytes(&target, bytes).unwrap_or(false)),
        |parent| {
            std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))
        },
        || {
            util::atomic::write_atomic(&target, bytes, false)
                .with_context(|| format!("publish persistent {kind} {rel}"))
        },
    )
    .map_err(RunFailure::write)?;
    Ok(())
}

/// How the post-phase ended. The post-phase mutates the disk, so a caller that
/// reached it through a path the `readonly` gate does not cover still needs the
/// outcome spelled out rather than assumed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostOutcome {
    /// Finished, everything it was asked to do is done.
    Ok,
    /// `--max-delete-bytes` blocked the post-repair cleanup pass. Nothing in
    /// that pass was deleted; earlier passes were already applied. A dry run
    /// reports the same outcome because it stops on the same bound.
    DeleteCeiling,
    /// `--dry-run`: the post-phase listed what it would do and applied
    /// nothing.
    DeletedNothing,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    use crate::repair::persistent::PersistentStatus;
    use crate::repair::purge;
    use girpr_repair_plan::PathScope;

    /// The names left in a directory, so a test can assert that no temp file
    /// outlives a publish without knowing the temp name the crate picked.
    pub(crate) fn entries(path: &Path) -> Vec<String> {
        girpr_tempdir::test_support::entry_names_with(path, |_| true)
    }

    pub(crate) fn purge_ctx(game_dir: std::path::PathBuf) -> RunCtx {
        crate::test_support::ctx_default(game_dir)
    }

    pub(crate) fn purge_keys() -> Arc<PurgeKeys> {
        let plan = girpr_repair_plan::RepairPlan::from_files("5.0", Vec::new());
        Arc::new(PurgeKeys::new(
            &plan,
            purge::keep_set(),
            &std::collections::HashSet::new(),
        ))
    }

    /// A clean second publish leaves the file's timestamp alone. A rewrite
    /// would refresh it even though the bytes are identical, so this catches
    /// write amplification without relying on timestamp granularity.
    #[test]
    fn an_unchanged_persistent_file_is_not_rewritten() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_persistent_publish", "unchanged");
        let game_dir = &*dir;
        let rel = "GenshinImpact_Data/Persistent/res_versions_persist";
        let bytes = b"verified manifest bytes";
        let target = game_dir.join(rel);

        publish_bytes(game_dir, rel, bytes, "mirror").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), bytes);

        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        std::fs::File::options()
            .write(true)
            .open(&target)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert_eq!(std::fs::metadata(&target).unwrap().modified().unwrap(), old);

        publish_bytes(game_dir, rel, bytes, "mirror").unwrap();
        assert_eq!(
            std::fs::metadata(&target).unwrap().modified().unwrap(),
            old,
            "an unchanged body must not be republished"
        );
        assert_eq!(std::fs::read(&target).unwrap(), bytes);
        assert_eq!(
            entries(&game_dir.join("GenshinImpact_Data/Persistent")),
            ["res_versions_persist"],
            "a skipped publish leaves no temp behind"
        );
    }

    /// A body that differs by one byte is republished, so a stale mirror or
    /// marker can never be kept just because a file of that name exists.
    #[test]
    fn changed_persistent_bytes_are_republished() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_persistent_publish", "changed");
        let game_dir = &*dir;
        let rel = "GenshinImpact_Data/Persistent/PatchDone";
        let target = game_dir.join(rel);

        publish_bytes(game_dir, rel, b"9012", "marker").unwrap();
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        std::fs::File::options()
            .write(true)
            .open(&target)
            .unwrap()
            .set_modified(old)
            .unwrap();

        publish_bytes(game_dir, rel, b"9013", "marker").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"9013");
        assert!(
            std::fs::metadata(&target).unwrap().modified().unwrap() > old,
            "a changed marker must reach the publisher"
        );
    }

    /// A target longer than the bytes to publish — the right prefix with a
    /// long tail behind it — is different, not a prefix match: it is
    /// republished to exactly the expected bytes. The comparison reads at
    /// most the expected length plus one piece, so the tail's size never
    /// decides how much is held.
    #[test]
    fn a_longer_persistent_target_is_republished_to_the_expected_bytes() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_persistent_publish", "longer");
        let game_dir = &*dir;
        let rel = "GenshinImpact_Data/Persistent/res_versions_persist";
        let target = game_dir.join(rel);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let mut long = b"verified manifest bytes".to_vec();
        long.extend(std::iter::repeat_n(b'x', 1 << 20));
        std::fs::write(&target, &long).unwrap();

        publish_bytes(game_dir, rel, b"verified manifest bytes", "mirror").unwrap();
        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"verified manifest bytes",
            "the long tail is replaced, not kept as a prefix match"
        );
    }

    /// A persistent plan whose base-hash source was absent at plan time, so
    /// no base-hash marker was rendered for the plan-time scope guard.
    fn omitting_base_hash_state() -> PersistentState {
        use crate::test_support::{ManifestKind, persistent_dispatch};
        use girpr_persistent_plan::PersistentPlan;

        let dispatch = persistent_dispatch(
            "http://127.0.0.1:1",
            "GenshinImpact",
            [
                (ManifestKind::Res, "res.ndjson", b""),
                (ManifestKind::Data, "data.ndjson", b""),
                (ManifestKind::Silence, "silence.ndjson", b""),
            ],
        );
        let markers =
            girpr_persistent_plan::render_markers("GenshinImpact.exe", &dispatch, None).unwrap();
        PersistentState {
            dispatch,
            plan: PersistentPlan {
                assets: vec![],
                mirrors: vec![],
                markers,
                expected_rels: Arc::from(Vec::new()),
                total_bytes: 0,
            },
            suppression: Suppression::Proceed,
            status: PersistentStatus::Published,
            base_hash_omitted: true,
        }
    }

    fn write_streaming_source(dir: &Path, bytes: &[u8]) {
        let parent = dir.join("GenshinImpact_Data/StreamingAssets");
        std::fs::create_dir_all(&parent).unwrap();
        std::fs::write(parent.join("res_versions_streaming"), bytes).unwrap();
    }

    /// The repair created the base-hash source, so the refreshed marker block
    /// gains `base_res_version_hash` after the plan-time guard saw none. A
    /// scope excluding only that marker must still refuse the publish: the
    /// usage error fires and no marker or mirror is written.
    #[test]
    fn a_refreshed_base_hash_marker_outside_the_scope_is_not_published() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_persistent_publish", "scope_refresh");
        let base = &*dir;
        write_streaming_source(base, b"created by repair");
        let state = omitting_base_hash_state();
        let mut ctx = purge_ctx(base.to_path_buf());
        ctx.path_scope = PathScope::new(
            &[],
            &["GenshinImpact_Data/Persistent/base_res_version_hash".to_string()],
        )
        .expect("the glob compiles");
        let mut summary = Summary::new();

        let err = publish_persistent(
            &ctx,
            base,
            "GenshinImpact.exe",
            Some(&state),
            false,
            &mut summary,
        )
        .expect_err("an excluded refreshed marker refuses the publish");

        assert_eq!(err.exit_code, crate::config::RunExit::Usage);
        let text = format!("{err:#}");
        assert!(text.contains("base_res_version_hash"), "{text}");
        assert!(text.contains("outside the active path scope"), "{text}");
        assert!(
            !base
                .join("GenshinImpact_Data/Persistent/base_res_version_hash")
                .exists(),
            "the excluded marker must not be published"
        );
        assert!(
            !base
                .join("GenshinImpact_Data/Persistent/PatchDone")
                .exists(),
            "no part of the marker block is published ahead of the refusal"
        );
    }

    /// The same refreshed block under a scope that admits the marker is
    /// published whole, and a dry run of the same publish writes nothing.
    #[test]
    fn a_refreshed_base_hash_marker_in_scope_is_published_and_a_dry_run_writes_nothing() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_persistent_publish", "scope_refresh_ok");
        let base = &*dir;
        let source = b"created by repair";
        write_streaming_source(base, source);
        let state = omitting_base_hash_state();
        let ctx = purge_ctx(base.to_path_buf());
        let mut summary = Summary::new();
        let marker = base.join("GenshinImpact_Data/Persistent/base_res_version_hash");

        publish_persistent(
            &ctx,
            base,
            "GenshinImpact.exe",
            Some(&state),
            true,
            &mut summary,
        )
        .expect("a dry publish lists only");
        assert!(!marker.exists(), "a dry run publishes no marker");

        publish_persistent(
            &ctx,
            base,
            "GenshinImpact.exe",
            Some(&state),
            false,
            &mut summary,
        )
        .expect("an in-scope refreshed block publishes");
        assert_eq!(
            std::fs::read_to_string(&marker).unwrap(),
            girpr_digest::md5_hex(source),
            "the refreshed marker hashes the post-repair source"
        );
        assert!(
            base.join("GenshinImpact_Data/Persistent/PatchDone")
                .exists(),
            "the rest of the block publishes with it"
        );
    }
}
