//! The post-phase: Starward-handling audio move + `config.ini` bump, then the
//! optional files-cleanup (docs/02 step 7).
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
//! lands. Its shared delete sink is in this module because it applies the same
//! scope and containment safety rules as the audio move.
//!
//! The whole phase is skipped by `--check-only`/`--print-plan` and whenever
//! any file failed. `--dry-run` reaches it, but every destructive step below
//! lists instead of acting, and the `config.ini` bump is skipped.

mod audio_move;
mod purge_after;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};

use crate::config::{RunCtx, RunFailure};
use crate::report::Summary;
use crate::util;
use audio_move::spawn_audio_move;
use purge_after::purge_after_pass;

use super::metadata::Meta;
use crate::repair::persistent::{self, PersistentState, Suppression};
use crate::repair::purge;
use crate::repair::spawn_blocking_traced;
use girpr_persistent_plan::scope_decision;
use girpr_repair_plan::{PathScope, PurgeKeys, PurgePlan};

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
    let (ch, sub, cps) = ctx.biz.channel_tuple();
    util::write_config_ini(game_dir, &meta.latest, ctx.biz.as_str(), (ch, sub, cps))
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

/// Run the blocking stale sweep on the blocking pool, keeping the step
/// best-effort: a panicked task is logged and the run carries on, the same way
/// the audio move does. Returns the bytes it deleted, which is `0` in a dry
/// run, or [`StaleOutcome::Refused`] when the delete-bytes ceiling refuses
/// the sweep. Called from the execute half before `--purge-before`; the
/// post-phase no longer owns a delete of its own.
pub(crate) async fn spawn_delete_stale(
    game_dir: PathBuf,
    list: Arc<[String]>,
    scope: PathScope,
    keep: Arc<PurgeKeys>,
    delete_limit: Option<u64>,
    dry_run: bool,
) -> StaleOutcome {
    let delete = move || delete_stale(&game_dir, &list, &scope, &keep, delete_limit, dry_run);
    run_stale_delete(delete).await
}

/// Run the blocking stale sweep itself, keeping a lost task best-effort.
///
/// Split from [`spawn_delete_stale`] so the lost-task rendering and the
/// [`StaleOutcome::Deleted`] folding are testable without a filesystem that
/// can make the sweep panic. A lost task is logged with its recovered
/// payload and folded to `Deleted(0)`, exactly as before.
async fn run_stale_delete(delete: impl FnOnce() -> StaleOutcome + Send + 'static) -> StaleOutcome {
    match spawn_blocking_traced(delete).await {
        Ok(outcome) => outcome,
        Err(e) => {
            let wording =
                girpr_async_join::Wording::new("stale delete", girpr_async_join::DEFAULT_FALLBACK);
            tracing::warn!(
                error = %girpr_async_join::join_failure(e, &wording),
                "stale delete task failed; the run carries on"
            );
            StaleOutcome::Deleted(0)
        }
    }
}

/// How the stale sweep ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StaleOutcome {
    /// The sweep ran (or, in a dry run, listed). The payload is the bytes
    /// actually deleted, `0` in a dry run.
    Deleted(u64),
    /// The delete-bytes ceiling refused the sweep: its candidate total is
    /// over the limit, or a candidate could not be stat'd so the total is
    /// unknown. Nothing was deleted and no dry-run line was listed.
    Refused,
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

/// Delete every path in the sweep's target list. The list was fetched and
/// folded during the plan phase and is advisory: an empty list (both fetches
/// failed, or every path is still live) simply means there is nothing to do.
/// A path outside the active scope does not exist, so it is not deleted either.
///
/// The scope gate runs first, exactly as the files-cleanup's rule 0 does.
/// Past it, the same keep rules the cleanup applies run over the folded
/// [`PurgeKeys`]: the expected set, the server keeps (`config.ini`,
/// `pkg_version`, the lock and the resume record), the launcher blacklist,
/// and the audio/verification filename patterns. The list is server data,
/// so a name it carries for one of those files — absent from every live
/// manifest, which is how it entered the list — survives the sweep just as
/// it survives a cleanup.
///
/// All names were normalised to the `/` form before they entered the list —
/// the legacy list in `repair::plan::fetch_deprecated`, the patch-build deletes in
/// `girpr_fetch::sophon::fetch_patch_deletes` — so this gate and the
/// `contained_join` sink below see one spelling.
///
/// `delete_limit` is the operator's `--max-delete-bytes` ceiling for this
/// pass. The candidates are totalled before anything is deleted — exactly
/// the bytes this pass would delete, after the scope and keep gates — and a
/// total over the limit refuses the whole sweep, deleting nothing, with
/// [`StaleOutcome::Refused`]. That is the files-cleanup's own ceiling
/// refusal, applied to this pass on its own total. A candidate whose size
/// is unknown makes the total a lower bound, so with a ceiling set it
/// refuses the same way rather than deleting against a short figure;
/// without a ceiling it deletes as before, uncounted.
///
/// `dry_run` lists instead of deleting, under the same refusal: a sweep the
/// ceiling would refuse is not listed as if it would run. A real run
/// returns the bytes it deleted.
pub(crate) fn delete_stale(
    game_dir: &Path,
    list: &[String],
    scope: &PathScope,
    keep: &PurgeKeys,
    delete_limit: Option<u64>,
    dry_run: bool,
) -> StaleOutcome {
    // First pass: decide and stat every candidate, delete nothing. The
    // ceiling is a promise about an exact delete set, which only exists
    // once the total is in hand; deleting as we go could not take it back.
    let mut candidates: Vec<(String, PathBuf, Option<u64>)> = Vec::new();
    for n in list {
        if !scope.is_visible(n) {
            tracing::debug!("stale path out of scope, kept: {n}");
            continue;
        }
        if purge::classify_purge_path_visible(
            n,
            true,
            keep.expected(),
            keep.server_keep(),
            keep.blacklist(),
        ) == purge::PurgeVerdict::Keep
        {
            tracing::debug!("stale path is protected, kept: {n}");
            continue;
        }
        let p = match util::contained_join(game_dir, n) {
            Ok(p) => p,
            Err(e) => {
                // The list is server data and this is a **delete** sink: an
                // escape is skipped, never followed, and the skip is visible.
                tracing::warn!(
                    path = %n,
                    error = %format!("{e:#}"),
                    "stale path escapes the game dir; kept"
                );
                continue;
            }
        };
        // One stat, four answers. The old `if !p.is_file()` collapsed "not a
        // file" with every stat failure: an ACL or a sharing violation took
        // the same silent `continue` as a directory, so the stale file was
        // left in place with no log and no counter, while the comment below
        // claimed the stat had succeeded.
        let sz = match stat_stale(&p) {
            StaleStat::File(len) => Some(len),
            StaleStat::AlreadyGone => {
                tracing::debug!(path = %n, "stale file is already gone");
                continue;
            }
            StaleStat::NotAFile => {
                tracing::debug!(path = %n, "stale path is not a file; kept");
                continue;
            }
            StaleStat::Failed(e) => {
                // A stat failure is not "0 bytes" and not "not a file": with
                // no ceiling the delete still runs (the entry is
                // server-named and contained), leaving the figure out of
                // the counter instead of under-reporting it, and the
                // dry-run line says the size is unknown rather than 0. With
                // a ceiling the unknown size refuses the sweep below.
                tracing::warn!(
                    path = %n,
                    error = %e,
                    "stale file could not be stat'd; its size is unknown"
                );
                None
            }
        };
        candidates.push((n.clone(), p, sz));
    }

    // Saturating: the sum of on-disk sizes can only exceed `u64::MAX` if the
    // volume itself could, so the clamp is unreachable and the add is never
    // allowed to panic on a large install.
    let total: u64 = candidates
        .iter()
        .fold(0u64, |t, (_, _, sz)| t.saturating_add(sz.unwrap_or(0)));
    let unknown = candidates.iter().any(|(_, _, sz)| sz.is_none());
    if stale_ceiling_refuses(delete_limit, total, unknown) {
        // The limit is `Some` exactly in the refusing branches.
        let limit = delete_limit.unwrap_or_default();
        if unknown {
            tracing::error!(
                "limit exceeded: --max-delete-bytes cannot be enforced for the stale sweep: \
                 a stale file could not be stat'd, so the sweep byte total is unknown \
                 (refusing before deleting anything — fix the unreadable path or remove --max-delete-bytes)"
            );
        } else {
            let hit = crate::repair::scope::limits::LimitHit::Exceeded {
                what: "--max-delete-bytes",
                key: "stale_bytes",
                actual: total,
                limit,
            };
            tracing::error!("limit exceeded: {hit}");
        }
        return StaleOutcome::Refused;
    }

    // Second pass: act on the decided set, in list order.
    let mut deleted_bytes = 0u64;
    for (n, p, sz) in &candidates {
        if dry_run {
            match sz {
                Some(sz) => tracing::info!("would delete stale {n} ({sz} bytes)"),
                None => tracing::info!("would delete stale {n} (size unavailable)"),
            }
        } else {
            // Clear a read-only bit on this one file first, so the bytes
            // counted below are the bytes actually freed; a dry run never
            // reaches here and clears nothing. A failed clear is warned
            // about and the unlink is still attempted.
            let (result, clear_err) = purge::remove_file_clearing_readonly(p);
            if let Some(e) = clear_err {
                tracing::warn!(
                    path = %n,
                    error = %e,
                    "could not clear read-only before deleting the stale file; the delete is still attempted"
                );
            }
            match result {
                Ok(()) => {
                    if let Some(sz) = sz {
                        deleted_bytes = deleted_bytes.saturating_add(*sz);
                    }
                    tracing::info!("deleted stale {n}");
                }
                Err(e) => {
                    // Not fatal: a locked or vanished file is not something a
                    // retry of the whole run would fix, but it must not look
                    // like a delete either.
                    tracing::warn!(
                        path = %n,
                        error = %e,
                        "stale file could not be deleted; left in place"
                    );
                }
            }
        }
    }
    StaleOutcome::Deleted(deleted_bytes)
}

/// Whether the stale sweep's decided total trips the delete-bytes ceiling.
///
/// No ceiling asked for never refuses. With one, an unknown candidate size
/// refuses — the total is only a lower bound — and so does a total over the
/// limit; the boundary itself passes, exactly as the files-cleanup's check.
fn stale_ceiling_refuses(delete_limit: Option<u64>, total: u64, unknown_size: bool) -> bool {
    match delete_limit {
        None => false,
        Some(limit) => unknown_size || total > limit,
    }
}

/// What a stale entry's one `metadata` call said.
///
/// Keeping the four states apart is the point: `Path::is_file()` is
/// `metadata().map(|m| m.is_file()).unwrap_or(false)`, which reads a stat
/// failure as "not a file" and loses the reason.
#[derive(Debug)]
enum StaleStat {
    /// A regular file, with the size the delete can report.
    File(u64),
    /// A directory or other non-file: never a delete candidate.
    NotAFile,
    /// The path is already absent, which is the delete's desired end state.
    AlreadyGone,
    /// The path exists but could not be stat'd (ACL, sharing violation, …).
    Failed(std::io::Error),
}

/// View the shared stat classification as this delete site's four states.
///
/// Split from [`stat_stale`] so the error-vs-not-a-file distinction is
/// unit-testable without an injection seam. A failed stat stays `Failed`: it
/// is never folded into `NotAFile` (nor into "already gone").
fn classify_stale(stat: std::io::Result<std::fs::Metadata>) -> StaleStat {
    match util::classify_metadata(stat) {
        util::MetadataFact::Found { len, is_file: true } => StaleStat::File(len),
        util::MetadataFact::Found { .. } => StaleStat::NotAFile,
        util::MetadataFact::Absent(_) => StaleStat::AlreadyGone,
        util::MetadataFact::Unreadable(e) => StaleStat::Failed(e),
    }
}

fn stat_stale(path: &Path) -> StaleStat {
    classify_stale(std::fs::metadata(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::time::{Duration, SystemTime};

    use crate::repair::test_support::logs_of;

    /// The names left in a directory, so a test can assert that no temp file
    /// outlives a publish without knowing the temp name the crate picked.
    pub(crate) fn entries(path: &Path) -> Vec<String> {
        girpr_tempdir::test_support::entry_names_with(path, |_| true)
    }

    /// S-3: `Path::is_file()` folded "not a file" and every stat error into
    /// `false`, so an ACL or sharing violation skipped the stale delete
    /// silently. The classifier keeps the error a separate state.
    #[test]
    fn a_failed_stale_stat_is_not_a_non_file() {
        let denied = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        assert!(
            matches!(classify_stale(Err(denied)), StaleStat::Failed(_)),
            "an ACL failure is a stat failure, not a non-file"
        );
        let gone = std::io::Error::new(std::io::ErrorKind::NotFound, "gone");
        assert!(matches!(classify_stale(Err(gone)), StaleStat::AlreadyGone));
    }

    /// The three real filesystem answers the delete turns on.
    #[test]
    fn stat_stale_separates_file_non_file_and_absent() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_stale", "stat");
        std::fs::write(dir.join("old.dll"), b"12345").unwrap();
        std::fs::create_dir_all(dir.join("old_dir")).unwrap();

        assert!(matches!(
            stat_stale(&dir.join("old.dll")),
            StaleStat::File(5)
        ));
        assert!(matches!(
            stat_stale(&dir.join("old_dir")),
            StaleStat::NotAFile
        ));
        assert!(matches!(
            stat_stale(&dir.join("gone.dll")),
            StaleStat::AlreadyGone
        ));
    }

    /// A dry run names the stale file it would delete, leaves it in
    /// place, and counts no bytes.
    #[test]
    fn a_dry_run_lists_the_stale_delete() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_stale", "dry_run");
        let base = &*dir;
        std::fs::create_dir_all(base.join("old")).unwrap();
        std::fs::write(base.join("old/legacy.dll"), b"12345").unwrap();

        let logs = logs_of(|| {
            let deleted = delete_stale(
                base,
                &["old/legacy.dll".to_string()],
                &PathScope::default(),
                &purge_keys(),
                None,
                true,
            );
            assert_eq!(
                deleted,
                StaleOutcome::Deleted(0),
                "a dry run counts no deleted bytes"
            );
        });

        assert!(
            logs.contains("would delete stale old/legacy.dll (5 bytes)"),
            "the dry run names the delete and its size: {logs}"
        );
        assert_eq!(
            std::fs::read(base.join("old/legacy.dll")).unwrap(),
            b"12345",
            "a dry run deletes nothing"
        );
    }

    /// A server stale entry naming a protected file must not delete it: the
    /// sink applies the same keep rules as the files-cleanup (server keeps,
    /// root verification list, verification markers, blacklist, expected
    /// set), while an unprotected entry in the same list is still deleted
    /// and counted.
    #[test]
    fn protected_names_survive_the_stale_sink() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_stale", "protected");
        let base = &*dir;
        for rel in [
            "config.ini",
            "pkg_version",
            "GenshinImpact_Data/Persistent/res_versions_persist",
            "mods/blacklisted.dat",
            "live/kept.dat",
            "stale/drop.dat",
        ] {
            let path = base.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"keep").unwrap();
        }
        std::fs::write(base.join("stale/drop.dat"), b"1234567").unwrap();

        let blacklist: HashSet<String> = ["mods/blacklisted.dat".to_string()].into_iter().collect();
        let plan = girpr_repair_plan::RepairPlan::from_files(
            "5.0",
            vec![girpr_repair_plan::PlannedFile {
                rel: "live/kept.dat".to_string(),
                size: 4,
                md5: String::new(),
                url_prefix: Arc::from(""),
                chunks: vec![],
            }],
        );
        let keys = PurgeKeys::new(&plan, purge::keep_set(), &blacklist);
        let list: Vec<String> = [
            "config.ini",
            "pkg_version",
            "GenshinImpact_Data/Persistent/res_versions_persist",
            "mods/blacklisted.dat",
            "live/kept.dat",
            "stale/drop.dat",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();

        let deleted = delete_stale(base, &list, &PathScope::default(), &keys, None, false);

        assert_eq!(
            deleted,
            StaleOutcome::Deleted(7),
            "only the unprotected entry's bytes are counted"
        );
        for rel in [
            "config.ini",
            "pkg_version",
            "GenshinImpact_Data/Persistent/res_versions_persist",
            "mods/blacklisted.dat",
            "live/kept.dat",
        ] {
            assert!(
                base.join(rel).exists(),
                "{rel} is protected and must survive"
            );
        }
        assert!(
            !base.join("stale/drop.dat").exists(),
            "the unprotected entry is deleted"
        );
    }

    /// On a host whose filesystem folds case, a protected name spelled in
    /// another case is the same file and survives; the keys are folded, so
    /// the sink meets it. Pinned Windows-only because elsewhere the variant
    /// names a different (here absent) path.
    #[cfg(windows)]
    #[test]
    fn a_case_variant_of_a_protected_name_survives_the_stale_sink() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_stale", "protected_case");
        let base = &*dir;
        std::fs::write(base.join("config.ini"), b"keep").unwrap();

        let deleted = delete_stale(
            base,
            &["CONFIG.INI".to_string()],
            &PathScope::default(),
            &purge_keys(),
            None,
            false,
        );

        assert_eq!(
            deleted,
            StaleOutcome::Deleted(0),
            "the variant deletes nothing"
        );
        assert!(
            base.join("config.ini").exists(),
            "the protected file survives"
        );
    }

    /// The scope gate stays first: an out-of-scope entry is kept whether or
    /// not a keep rule protects it, and an in-scope unprotected entry is
    /// deleted.
    #[test]
    fn an_out_of_scope_stale_entry_is_kept_whatever_the_keep_rules_say() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_stale", "protected_scope");
        let base = &*dir;
        std::fs::create_dir_all(base.join("game")).unwrap();
        std::fs::write(base.join("game/kept.dat"), b"12345").unwrap();
        std::fs::write(base.join("outer.dat"), b"12345").unwrap();
        let scope = PathScope::new(&["game/*".to_string()], &[]).unwrap();

        let deleted = delete_stale(
            base,
            &[
                "game/kept.dat".to_string(),
                "outer.dat".to_string(),
                "config.ini".to_string(),
            ],
            &scope,
            &purge_keys(),
            None,
            false,
        );

        assert_eq!(deleted, StaleOutcome::Deleted(5));
        assert!(
            !base.join("game/kept.dat").exists(),
            "in scope and unprotected, so deleted"
        );
        assert!(
            base.join("outer.dat").exists(),
            "out of scope, so kept even though nothing protects it"
        );
    }

    /// The ceiling decision itself: no limit never refuses, the boundary
    /// passes, one byte over refuses, and an unknown size refuses under any
    /// limit because the total is only a lower bound.
    #[test]
    fn the_stale_ceiling_decision_matches_the_cleanup_boundary() {
        assert!(!stale_ceiling_refuses(None, u64::MAX, true));
        assert!(!stale_ceiling_refuses(Some(10), 10, false));
        assert!(stale_ceiling_refuses(Some(10), 11, false));
        assert!(stale_ceiling_refuses(Some(10), 0, true));
        assert!(stale_ceiling_refuses(Some(0), 1, false));
    }

    /// A stale total over the delete ceiling refuses the whole sweep:
    /// nothing is deleted — not even the entries that would have fitted —
    /// and the outcome says so instead of counting a partial delete.
    #[test]
    fn a_stale_total_over_the_ceiling_deletes_nothing() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_stale", "ceiling");
        let base = &*dir;
        std::fs::write(base.join("a.dat"), b"12345").unwrap();
        std::fs::write(base.join("b.dat"), b"123456").unwrap();
        let list = vec!["a.dat".to_string(), "b.dat".to_string()];

        // 5 + 6 = 11 bytes against a 10-byte ceiling.
        let logs = logs_of(|| {
            let outcome = delete_stale(
                base,
                &list,
                &PathScope::default(),
                &purge_keys(),
                Some(10),
                false,
            );
            assert_eq!(outcome, StaleOutcome::Refused);
        });

        assert!(
            logs.contains("--max-delete-bytes exceeded: stale_bytes=11 limit=10"),
            "the refusal names the flag, the total and the limit: {logs}"
        );
        assert!(base.join("a.dat").exists(), "nothing was deleted");
        assert!(base.join("b.dat").exists(), "nothing was deleted");
    }

    /// A total exactly at the ceiling deletes normally, and bytes of
    /// protected or out-of-scope entries never count toward it.
    #[test]
    fn a_stale_total_at_the_ceiling_deletes_normally() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_stale", "ceiling_boundary");
        let base = &*dir;
        std::fs::write(base.join("a.dat"), b"12345").unwrap();
        std::fs::write(base.join("b.dat"), b"12345").unwrap();
        // Protected: never a candidate, so its bytes cannot trip the ceiling.
        std::fs::write(base.join("config.ini"), b"123456789012345").unwrap();
        let list = vec![
            "a.dat".to_string(),
            "b.dat".to_string(),
            "config.ini".to_string(),
        ];

        let outcome = delete_stale(
            base,
            &list,
            &PathScope::default(),
            &purge_keys(),
            Some(10),
            false,
        );

        assert_eq!(outcome, StaleOutcome::Deleted(10));
        assert!(!base.join("a.dat").exists());
        assert!(!base.join("b.dat").exists());
        assert!(base.join("config.ini").exists());
    }

    /// A dry run stops on the same ceiling a real run would: it lists no
    /// would-delete lines and reports the refusal rather than a listing the
    /// ceiling forbids.
    #[test]
    fn a_dry_run_stale_ceiling_refuses_without_listing() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_stale", "ceiling_dry");
        let base = &*dir;
        std::fs::write(base.join("a.dat"), b"123456").unwrap();

        let logs = logs_of(|| {
            let outcome = delete_stale(
                base,
                &["a.dat".to_string()],
                &PathScope::default(),
                &purge_keys(),
                Some(5),
                true,
            );
            assert_eq!(outcome, StaleOutcome::Refused);
        });

        assert!(
            !logs.contains("would delete stale"),
            "a refused dry sweep lists nothing: {logs}"
        );
        assert!(base.join("a.dat").exists(), "a dry run deletes nothing");
    }

    fn set_readonly(path: &Path) {
        let mut permissions = std::fs::metadata(path).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(path, permissions).unwrap();
    }

    /// A read-only stale file is deleted and counted: its bit is cleared
    /// before the unlink, so the bytes the sweep reports are the bytes it
    /// actually freed. Where the bit does not block unlinking this pins the
    /// counting; where it does (Windows) it pins the delete.
    #[test]
    fn a_read_only_stale_file_is_deleted_and_counted() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_stale", "readonly");
        let base = &*dir;
        std::fs::write(base.join("old.dll"), b"12345").unwrap();
        set_readonly(&base.join("old.dll"));

        let outcome = delete_stale(
            base,
            &["old.dll".to_string()],
            &PathScope::default(),
            &purge_keys(),
            None,
            false,
        );

        assert_eq!(outcome, StaleOutcome::Deleted(5));
        assert!(
            !base.join("old.dll").exists(),
            "the read-only file is deleted"
        );
    }

    /// A dry run clears nothing: the read-only bit is part of deleting, and
    /// the listing must leave the file exactly as it found it.
    #[test]
    fn a_dry_run_leaves_a_read_only_stale_file_read_only() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_stale", "readonly_dry");
        let base = &*dir;
        std::fs::write(base.join("old.dll"), b"12345").unwrap();
        set_readonly(&base.join("old.dll"));

        let outcome = delete_stale(
            base,
            &["old.dll".to_string()],
            &PathScope::default(),
            &purge_keys(),
            None,
            true,
        );

        assert_eq!(outcome, StaleOutcome::Deleted(0));
        assert!(base.join("old.dll").exists());
        assert!(
            std::fs::metadata(base.join("old.dll"))
                .unwrap()
                .permissions()
                .readonly(),
            "a dry run must not clear the bit"
        );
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

    /// A lost stale-delete task is logged with its payload and folded to
    /// `Deleted(0)`: the sweep stays best-effort, exactly as before.
    #[tokio::test(flavor = "current_thread")]
    async fn a_lost_stale_delete_is_logged_with_its_payload_and_carries_on() {
        let (outcome, logs) = girpr_log::test_support::logs_of_async(run_stale_delete(|| {
            panic!("injected stale delete failure")
        }))
        .await;
        assert_eq!(outcome, StaleOutcome::Deleted(0));
        assert!(
            logs.contains("stale delete task failed; the run carries on"),
            "the warning keeps its message: {logs}"
        );
        assert!(
            logs.contains("the stale delete task panicked: injected stale delete failure"),
            "the payload is kept under this site's label: {logs}"
        );

        let (outcome, logs) = girpr_log::test_support::logs_of_async(run_stale_delete(|| {
            std::panic::panic_any(42u32)
        }))
        .await;
        assert_eq!(outcome, StaleOutcome::Deleted(0));
        assert!(
            logs.contains(girpr_async_join::DEFAULT_FALLBACK) && logs.contains("TypeId"),
            "a non-string payload is marked, not silently the fallback: {logs}"
        );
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
            status: "published",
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
