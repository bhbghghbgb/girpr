//! The audio-cache move: relocate cached audio files into the res tree.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;
use walkdir::WalkDir;

use crate::repair::spawn_blocking_traced;
use crate::util;
use crate::util::path::{
    any_component_has_windows_trailing_dot_or_space, join_rel, rel_pair_from_base,
};
use girpr_repair_plan::PathScope;

/// Run the blocking audio-cache move on the blocking pool, keeping the step
/// best-effort: a panicked task is logged and the phase carries on. The same
/// traced helper as the deletes keeps its log lines attached to the caller's
/// subscriber.
pub(super) async fn spawn_audio_move(
    game_dir: PathBuf,
    config: crate::hyp::GameConfig,
    scope: PathScope,
    dry_run: bool,
) {
    run_audio_move(move || move_audio_cache(&game_dir, &config, &scope, dry_run)).await
}

/// Run the blocking audio-cache move itself, keeping a lost task best-effort.
///
/// Split from [`spawn_audio_move`] so the lost-task rendering is testable
/// without a filesystem that can make the move panic. A lost task is logged
/// with its recovered payload and the phase carries on, exactly as before.
async fn run_audio_move(work: impl FnOnce() + Send + 'static) {
    if let Err(e) = spawn_blocking_traced(work).await {
        let wording =
            girpr_async_join::Wording::new("audio cache move", girpr_async_join::DEFAULT_FALLBACK);
        tracing::warn!(
            error = %girpr_async_join::join_failure(e, &wording),
            "audio cache move task failed; the post-phase carries on"
        );
    }
}

/// The target name a publish may write under.
///
/// Both writers that relocate a cache file apply this rule — the copy fallback
/// and the rename the move tries first — so a spelling one refuses is refused
/// by the other. A `target` with no file name has no name to publish under: the
/// temp would be created in the parent and then persisted to a path that names
/// no file, so there is nothing this writer can publish to.
///
/// The same refusal covers a target with a Windows-trailing dot or space in any
/// component. Windows strips the character when it resolves a name, so `foo.`
/// and `foo ` alias `foo` and a directory spelled `res.` aliases `res`; the
/// install tree this writer feeds is a Windows tree, so the rule is lexical and
/// applied on every host. It is
/// [`any_component_has_windows_trailing_dot_or_space`], shared with the atomic
/// publisher.
fn check_publish_target(target: &Path) -> std::io::Result<()> {
    // A target with no file name cannot be the destination of a publish: the
    // temp would be created under the target's directory and persisted to a
    // spelling that names no file. Refuse before creating a temp or copying a
    // byte.
    //
    // No audio-cache walk change makes this production-reachable. `WalkDir`
    // does not follow links by default and `is_file()` admits only regular
    // files, so a link or a directory is filtered out; enabling `follow_links`
    // would admit a link only under the link's own name, and admitting
    // directories would still leave `res.join(rel_path)` named (the cache root
    // strips to an empty rel, and `res.join("")` is `res`). The guard is
    // reached only when a caller builds `target` without a file name, as a
    // path ending in `..` does. When such a production caller appears, add a
    // test that drives it through `move_audio_cache_with` (or that caller) and
    // asserts the refusal before the copy and the temp; until then the direct
    // unit test is the whole coverage.
    if target.file_name().is_none() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "audio cache destination has no file name",
        ));
    }
    // Windows resolves `foo.` and `foo ` to `foo`, and the same holds for a
    // directory component. The rule is the atomic publisher's, so the two
    // writers refuse the same spellings; refuse before naming the temp or
    // copying a byte.
    if any_component_has_windows_trailing_dot_or_space(target) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "audio cache destination has a Windows-trailing dot or space",
        ));
    }
    Ok(())
}

/// Copy `src` to `target` without ever publishing a partial file.
///
/// The bytes go to a [`NamedTempFile`] in the destination directory (same
/// volume, so the publish is a rename, not another copy), and only a complete
/// temp file is persisted over `target`. The crate owns the temp name and its
/// cleanup: dropping the temp on any failure removes it, so a truncated copy
/// can never be mistaken for a complete one. On Windows `persist` is
/// `MoveFileEx` with `MOVEFILE_REPLACE_EXISTING`, so an existing `target` is
/// replaced; the crate does not create the parent, so the caller does.
///
/// `target` must pass [`check_publish_target`], so a name with no file name or
/// with a Windows-trailing dot or space in any component is refused before any
/// copy is attempted. The rename path in [`move_audio_cache_with`] applies the
/// same rule, so neither publish path writes an alias-shaped name.
///
/// The caller creates the destination directory and removes `src` only after
/// this returns `Ok`.
fn copy_publish_with(
    src: &Path,
    target: &Path,
    copy: impl Fn(&Path, &Path) -> std::io::Result<u64>,
) -> std::io::Result<()> {
    check_publish_target(target)?;
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let tmp = NamedTempFile::new_in(parent)?;
    copy(src, tmp.path())?;
    // Dropping the temporary file on failure (including the `PersistError`)
    // removes the temp, leaving `target` and `src` untouched.
    tmp.persist(target).map_err(|e| e.error)?;
    Ok(())
}

/// How a destination file that already exists compares with the cache
/// source about to replace it.
#[derive(Debug, PartialEq, Eq)]
enum ExistingTarget {
    /// Nothing is in the way: the ordinary move applies. A non-file at the
    /// destination (a directory, say) also lands here, so the rename/copy
    /// failure path reports it exactly as it did before this comparison.
    Absent,
    /// Both files hold the same bytes: the destination is already correct
    /// and the source is a duplicate.
    Identical,
    /// The sizes differ, or the sizes match and the bytes do not.
    Different,
    /// The destination exists as a file but the comparison itself failed
    /// (an unreadable source stat, a comparison read error): unproven bytes
    /// must not replace it either.
    Unverifiable(String),
}

/// Compare `target`, when a file already sits there, with `src`.
///
/// Size first — a length mismatch settles it without a read — then a
/// streamed byte compare that stops at the first differing piece. Only an
/// existing file is read at all, so the ordinary move into an empty
/// destination pays one stat.
fn existing_target(src: &Path, target: &Path) -> ExistingTarget {
    let target_meta = match std::fs::metadata(target) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return ExistingTarget::Absent,
        Err(e) => return ExistingTarget::Unverifiable(e.to_string()),
    };
    if !target_meta.is_file() {
        return ExistingTarget::Absent;
    }
    let src_meta = match std::fs::metadata(src) {
        Ok(m) => m,
        Err(e) => return ExistingTarget::Unverifiable(e.to_string()),
    };
    if src_meta.len() != target_meta.len() {
        return ExistingTarget::Different;
    }
    match util::files_equal(src, target) {
        Ok(true) => ExistingTarget::Identical,
        Ok(false) => ExistingTarget::Different,
        Err(e) => ExistingTarget::Unverifiable(e.to_string()),
    }
}

/// Move `audio_pkg_cache_dir/**/*` into `audio_pkg_res_dir`, Starward parity
/// (`StepBase.MoveCachedResourceAsync` in
/// `reference-projects/Starward-next/src/Starward.GameInstall/Step/StepBase.cs`
/// @ `ae5fcf9759289d86950ec486cf0daeb9a73616cc`, audio branch lines 110-127;
/// called by `ChunkRepairStep.cs` line 43 and `ChunkUpdateStep.cs` line 87).
/// `docs/girpr/repair-findings-and-verdict.md` §3 owns that audio-move claim.
///
/// Both dirs must be configured and distinct. Leftover empty cache dirs are
/// cleaned by the files-cleanup's emptied-dir sweep, whenever a purge is
/// enabled.
///
/// A scoped run does not relocate audio: a file whose source or destination is
/// outside the scope is left alone, since moving it is a mutation of a path the
/// scope may not have admitted. A file already sitting at the destination was
/// verified in place, so it is never replaced with uncompared cache bytes: an
/// identical source deduplicates, a differing one is kept and warned about.
///
/// `dry_run` logs the move and does none of it. The listing spells each entry
/// with the same `/` rel the scope keys, not the host separator, so a nested
/// file reads `sub/a.pck` on every platform.
///
/// The summary line at the end is **derived from the outcomes**, not emitted
/// because the function was reached: `moved` counts the sources that are gone
/// from the cache (renamed, copied and then removed, or deduplicated against
/// an identical destination) and `kept` counts the
/// ones still there. An empty cache and a move that was refused both end
/// without a success claim.
fn move_audio_cache(
    game_dir: &Path,
    config: &crate::hyp::GameConfig,
    scope: &PathScope,
    dry_run: bool,
) {
    move_audio_cache_with(
        game_dir,
        config,
        scope,
        dry_run,
        |from, to| std::fs::rename(from, to),
        |from, to| std::fs::copy(from, to),
    );
}

/// The body of [`move_audio_cache`], with the two filesystem operations a
/// caller can inject so the rename-then-copy fallback is exercised without
/// relying on a host-specific rename failure.
fn move_audio_cache_with(
    game_dir: &Path,
    config: &crate::hyp::GameConfig,
    scope: &PathScope,
    dry_run: bool,
    rename: impl Fn(&Path, &Path) -> std::io::Result<()>,
    copy: impl Fn(&Path, &Path) -> std::io::Result<u64>,
) {
    move_audio_cache_with_mkdir(game_dir, config, scope, dry_run, rename, copy, |parent| {
        std::fs::create_dir_all(parent)
    });
}

/// [`move_audio_cache_with`] with destination-directory creation injected too,
/// so the once-per-parent creation can be asserted without counting real
/// syscalls. Production reachability, scoping and best-effort handling live in
/// the outer function; this is the same move with one more seam for tests.
fn move_audio_cache_with_mkdir(
    game_dir: &Path,
    config: &crate::hyp::GameConfig,
    scope: &PathScope,
    dry_run: bool,
    rename: impl Fn(&Path, &Path) -> std::io::Result<()>,
    copy: impl Fn(&Path, &Path) -> std::io::Result<u64>,
    mkdir: impl Fn(&Path) -> std::io::Result<()>,
) {
    let (cache_dir, res_dir) = (&config.audio_pkg_cache_dir, &config.audio_pkg_res_dir);
    if cache_dir.is_empty() || res_dir.is_empty() || cache_dir == res_dir {
        return;
    }
    // `metadata::fetch` normalised both spellings to the `/` form the scope
    // matches on, at the boundary where `getGameConfigs` enters the run, so the
    // gate below and `contained_join` see one string.
    let cache_rel = cache_dir.as_str();
    let res_rel = res_dir.as_str();
    if !scope.is_visible(cache_rel) || !scope.is_visible(res_rel) {
        tracing::debug!("audio cache->res out of scope, skipped");
        return;
    }
    let (cache, res) = match (
        util::contained_join(game_dir, cache_dir),
        util::contained_join(game_dir, res_dir),
    ) {
        (Ok(cache), Ok(res)) => (cache, res),
        (cache, res) => {
            // Both are server data and this sink **moves files**: an escape is
            // skipped, never followed.
            tracing::warn!(
                cache = %cache_dir,
                res = %res_dir,
                cache_ok = cache.is_ok(),
                res_ok = res.is_ok(),
                "audio cache/res dir escapes the game dir; skipped"
            );
            return;
        }
    };
    if !cache.is_dir() {
        return;
    }
    // Stream the walk straight into the per-file decision instead of
    // materialising a PathBuf per cache file up front. Every entry is still
    // handled independently: an unreadable entry is logged and skipped, so the
    // best-effort housekeeping semantics are unchanged.
    let walk = WalkDir::new(&cache)
        .into_iter()
        .filter_map(|e| match e {
            Ok(e) => Some(e),
            Err(e) => {
                tracing::warn!(
                    error = %format!("{e:#}"),
                    "audio cache walk: entry unreadable; skipped"
                );
                None
            }
        })
        .filter(|e| e.file_type().is_file());

    let mut moved = 0u64;
    let mut kept = 0u64;
    // Files in the same destination directory share one mkdir. Record only
    // parents whose creation succeeded: a failed create is still retried for
    // the next file in that directory, so the phase stays best-effort.
    let mut created_dirs: HashSet<PathBuf> = HashSet::new();
    for entry in walk {
        let src = entry.path();
        // One strip gives both halves: the `/` scope key and the byte-exact
        // destination path, so a name that is not UTF-8 is not rewritten.
        let Some((rel, rel_path)) = rel_pair_from_base(src, &cache) else {
            continue;
        };
        if !scope.is_visible(&join_rel(cache_rel, Path::new(&rel))) {
            continue;
        }
        // The destination is a second scope key for the same file: an
        // exclusion naming the `res` subtree hides the destination even
        // when the cache source is admitted, and moving into it would
        // mutate a path the scope declared nonexistent. The directory-level
        // check above cannot see this — it judges `res` itself, not the
        // file's path under it.
        let dest_rel = join_rel(res_rel, Path::new(&rel));
        if !scope.is_visible(&dest_rel) {
            tracing::debug!(dest = %dest_rel, "audio cache destination out of scope, kept");
            if !dry_run {
                kept += 1;
            }
            continue;
        }
        // A dry run lists the same files, in the same walk order, and does no
        // move; the outcome counters stay at zero so no summary is claimed.
        if dry_run {
            tracing::info!("would move audio cache {} -> res", rel);
            continue;
        }
        let target = res.join(rel_path);
        // Refuse an alias-shaped destination before creating its parent: the
        // refusal must not leave an empty directory behind, and no rename or
        // copy may run for a name the copy path would refuse anyway.
        if let Err(e) = check_publish_target(&target) {
            kept += 1;
            tracing::warn!(
                target = %target.display(),
                error = %e,
                "audio cache move: destination refused; source kept"
            );
            continue;
        }
        // A file already at the destination was repaired and verified in
        // place; the cache source was not. Neither publish path may replace
        // it with uncompared bytes — the rename replaces it silently where
        // the host allows that, and the copy fallback replaces it by
        // design — so the comparison runs before both. Identical bytes
        // deduplicate (the source goes, the destination is untouched);
        // different or unverifiable bytes keep both files and warn.
        match existing_target(src, &target) {
            ExistingTarget::Absent => {}
            ExistingTarget::Identical => {
                match std::fs::remove_file(src) {
                    Ok(()) => moved += 1,
                    Err(e) => {
                        kept += 1;
                        tracing::warn!(
                            src = %src.display(),
                            target = %target.display(),
                            error = %e,
                            "audio cache move: destination already holds the same bytes, \
                             but the duplicate source could not be removed"
                        );
                    }
                }
                continue;
            }
            ExistingTarget::Different => {
                kept += 1;
                tracing::warn!(
                    src = %src.display(),
                    target = %target.display(),
                    "audio cache move: destination exists with different bytes; source kept"
                );
                continue;
            }
            ExistingTarget::Unverifiable(e) => {
                kept += 1;
                tracing::warn!(
                    src = %src.display(),
                    target = %target.display(),
                    error = %e,
                    "audio cache move: destination bytes could not be compared; source kept"
                );
                continue;
            }
        }
        // `rename` first (cheap, same volume); fall back to copy+remove when
        // the file is in use or the rename is otherwise refused.
        let parent = target.parent().unwrap_or(&res);
        if !created_dirs.contains(parent) {
            if let Err(e) = mkdir(parent) {
                tracing::warn!(
                    src = %src.display(),
                    error = %e,
                    "audio cache move: destination directory could not be created; source kept"
                );
                kept += 1;
                continue;
            }
            created_dirs.insert(parent.to_path_buf());
        }
        match rename(src, &target) {
            Ok(()) => moved += 1,
            Err(rename_err) => {
                // The copy fallback publishes through a temp sibling, so a
                // truncated copy can never be mistaken for a complete one.
                match copy_publish_with(src, &target, &copy) {
                    Ok(()) => {
                        // Only now is there a complete destination: the source
                        // is removed **after** it, never before. Removing it
                        // unconditionally would delete a cache file that had no
                        // copy if the copy failed.
                        match std::fs::remove_file(src) {
                            Ok(()) => moved += 1,
                            Err(e) => {
                                kept += 1;
                                tracing::warn!(
                                    src = %src.display(),
                                    error = %e,
                                    "audio cache move: copied, but the source could not be removed"
                                );
                            }
                        }
                    }
                    Err(copy_err) => {
                        // Keep the source when the copy fails, say why, and do
                        // not claim the move: the target was never published.
                        kept += 1;
                        tracing::warn!(
                            src = %src.display(),
                            target = %target.display(),
                            rename_error = %rename_err,
                            error = %copy_err,
                            "audio cache move failed; source kept"
                        );
                    }
                }
            }
        }
    }
    // The one line an operator greps for: only when a relocation was
    // attempted, and with both halves of the outcome, so "moved" cannot stand
    // for a run that moved nothing.
    if moved + kept > 0 {
        tracing::info!(moved, kept, "audio cache -> res");
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::entries;
    use super::*;

    use crate::hyp::GameConfig;
    use crate::repair::test_support::logs_of;

    fn config(cache: &str, res: &str) -> GameConfig {
        serde_json::from_value(serde_json::json!({
            "audio_pkg_cache_dir": cache,
            "audio_pkg_res_dir": res,
        }))
        .unwrap()
    }

    /// The source is removed only after a successful copy: a locked
    /// destination or a cross-volume refusal never deletes the cache file
    /// without a destination.
    ///
    /// A directory at the destination makes both `rename` and `copy` fail on
    /// every platform, which is the deterministic shape of that failure.
    #[test]
    fn a_failed_copy_keeps_the_audio_cache_source() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_audio_move", "copy_fail");
        let base = &*dir;
        std::fs::create_dir_all(base.join("Audio/cache")).unwrap();
        std::fs::write(base.join("Audio/cache/a.pck"), b"cache bytes").unwrap();
        std::fs::create_dir_all(base.join("Audio/res/a.pck")).unwrap();

        let logs = logs_of(|| {
            move_audio_cache(
                base,
                &config("Audio/cache", "Audio/res"),
                &PathScope::default(),
                false,
            )
        });

        assert_eq!(
            std::fs::read(base.join("Audio/cache/a.pck")).unwrap(),
            b"cache bytes",
            "the source must survive a failed copy"
        );
        assert!(
            base.join("Audio/res/a.pck").is_dir(),
            "the destination that made the move fail is untouched"
        );

        // The summary line must not claim a move: the source is still there,
        // and the counts say so.
        assert!(
            logs.contains("audio cache -> res")
                && logs.contains("moved=0")
                && logs.contains("kept=1"),
            "a refused move is reported as kept, not moved: {logs}"
        );
    }

    /// A copy that fails partway must not publish its truncated bytes: the temp
    /// is removed, the destination stays absent, and the source stays.
    #[test]
    fn a_partial_copy_publishes_nothing() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_audio_move", "partial_copy");
        let base = &*dir;
        std::fs::create_dir_all(base.join("Audio/cache")).unwrap();
        std::fs::create_dir_all(base.join("Audio/res")).unwrap();
        let src = base.join("Audio/cache/a.pck");
        let target = base.join("Audio/res/a.pck");
        std::fs::write(&src, b"cache bytes").unwrap();

        let err = copy_publish_with(&src, &target, |_, dst| {
            std::fs::write(dst, b"partial")?;
            Err(std::io::Error::other("injected copy failure"))
        })
        .unwrap_err();

        assert_eq!(err.to_string(), "injected copy failure");
        assert!(!target.exists(), "a partial copy is never published");
        assert!(
            entries(&base.join("Audio/res")).is_empty(),
            "the temp is cleaned up on failure"
        );
        assert_eq!(
            std::fs::read(&src).unwrap(),
            b"cache bytes",
            "the source survives a failed copy"
        );
    }

    /// The same failure with a destination already in place: the original file
    /// keeps its bytes, since only a complete temp file is persisted over it.
    #[test]
    fn a_partial_copy_leaves_an_existing_target_alone() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_audio_move", "partial_keeps_target");
        let base = &*dir;
        std::fs::create_dir_all(base.join("Audio/cache")).unwrap();
        std::fs::create_dir_all(base.join("Audio/res")).unwrap();
        let src = base.join("Audio/cache/a.pck");
        let target = base.join("Audio/res/a.pck");
        std::fs::write(&src, b"cache bytes").unwrap();
        std::fs::write(&target, b"old bytes").unwrap();

        copy_publish_with(&src, &target, |_, dst| {
            std::fs::write(dst, b"partial")?;
            Err(std::io::Error::other("injected copy failure"))
        })
        .unwrap_err();

        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"old bytes",
            "the previous target is untouched"
        );
        assert_eq!(
            entries(&base.join("Audio/res")),
            ["a.pck"],
            "the temp is cleaned up on failure"
        );
        assert_eq!(std::fs::read(&src).unwrap(), b"cache bytes");
    }

    /// The same partial-copy failure through the post-phase move: the source is
    /// kept, nothing is published, and the outcome is reported as `kept`, not
    /// as a move that did not happen.
    #[test]
    fn a_partial_copy_through_the_move_keeps_the_source_and_reports_kept() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_audio_move", "partial_move");
        let base = &*dir;
        std::fs::create_dir_all(base.join("Audio/cache")).unwrap();
        std::fs::create_dir_all(base.join("Audio/res")).unwrap();
        let src = base.join("Audio/cache/a.pck");
        let target = base.join("Audio/res/a.pck");
        std::fs::write(&src, b"cache bytes").unwrap();

        let logs = logs_of(|| {
            move_audio_cache_with(
                base,
                &config("Audio/cache", "Audio/res"),
                &PathScope::default(),
                false,
                |_, _| Err(std::io::Error::other("injected rename refusal")),
                |_, dst| {
                    std::fs::write(dst, b"partial")?;
                    Err(std::io::Error::other("injected partial copy"))
                },
            )
        });

        assert_eq!(
            std::fs::read(&src).unwrap(),
            b"cache bytes",
            "a partial copy must not remove its source"
        );
        assert!(!target.exists(), "a partial copy is never published");
        assert!(
            entries(&base.join("Audio/res")).is_empty(),
            "the temp is cleaned up on failure"
        );
        assert!(
            logs.contains("audio cache -> res")
                && logs.contains("moved=0")
                && logs.contains("kept=1"),
            "the failed move is reported as kept: {logs}"
        );
    }

    /// A complete copy publishes exactly the source bytes and leaves nothing
    /// behind; the caller removes the source only after that.
    #[test]
    fn a_completed_copy_publishes_the_whole_file() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_audio_move", "copy_publish");
        let base = &*dir;
        std::fs::create_dir_all(base.join("Audio/cache")).unwrap();
        std::fs::create_dir_all(base.join("Audio/res")).unwrap();
        let src = base.join("Audio/cache/a.pck");
        let target = base.join("Audio/res/a.pck");
        std::fs::write(&src, b"cache bytes").unwrap();

        copy_publish_with(&src, &target, |from, to| std::fs::copy(from, to)).unwrap();

        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"cache bytes",
            "the published file is the complete source"
        );
        assert_eq!(
            entries(&base.join("Audio/res")),
            ["a.pck"],
            "no temp outlives the publish"
        );
    }

    /// A target that has no file name is refused before a temp is named: there
    /// is no name to persist the temp under, so nothing may be created.
    #[test]
    fn a_target_without_a_file_name_is_refused() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_audio_move", "no_file_name");
        let base = &*dir;
        std::fs::create_dir_all(base.join("Audio/cache")).unwrap();
        std::fs::create_dir_all(base.join("Audio/res")).unwrap();
        let src = base.join("Audio/cache/a.pck");
        // A trailing `..` is the portable path with no file name.
        let target = base.join("Audio/res").join("..");
        assert!(target.file_name().is_none(), "the test needs no file name");
        std::fs::write(&src, b"cache bytes").unwrap();

        let copied = std::cell::Cell::new(false);
        let err = copy_publish_with(&src, &target, |_, _| {
            copied.set(true);
            Ok(0)
        })
        .unwrap_err();

        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        assert_eq!(err.to_string(), "audio cache destination has no file name");
        assert!(
            !copied.get(),
            "the refusal happens before any copy is attempted"
        );
        assert!(
            entries(&base.join("Audio/res")).is_empty(),
            "the refusal leaves no temp"
        );
        assert_eq!(
            std::fs::read(&src).unwrap(),
            b"cache bytes",
            "the refused publish keeps its source"
        );
    }

    /// Windows strips a trailing dot or space when it resolves a name, so a
    /// destination named `foo.` or `foo ` would publish under the aliased
    /// `foo`. The install tree is a Windows tree even on a Unix host, so the
    /// rule is lexical; the refusal comes before the copy closure runs and
    /// before a temp is named.
    #[test]
    fn a_windows_trailing_dot_or_space_target_is_refused() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_audio_move", "windows_alias");
        let base = &*dir;
        std::fs::create_dir_all(base.join("Audio/cache")).unwrap();
        let src = base.join("Audio/cache/a.pck");
        std::fs::write(&src, b"cache bytes").unwrap();

        for name in ["foo.", "foo "] {
            // Lexical: such a destination never exists on any host, and the
            // test never needs to create one.
            let target = base.join("Audio/res").join(name);
            assert!(
                target.file_name().is_some(),
                "the fixture has a file name; only the alias rule refuses it"
            );

            let copied = std::cell::Cell::new(false);
            let err = copy_publish_with(&src, &target, |_, _| {
                copied.set(true);
                Ok(0)
            })
            .unwrap_err();

            assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
            assert_eq!(
                err.to_string(),
                "audio cache destination has a Windows-trailing dot or space"
            );
            assert!(
                !copied.get(),
                "the refusal happens before any copy is attempted"
            );
            assert!(
                !base.join("Audio/res").exists(),
                "no destination directory is created for {name:?}"
            );
            assert_eq!(
                std::fs::read(&src).unwrap(),
                b"cache bytes",
                "the refused publish keeps its source"
            );
        }
    }

    /// The rename the move tries first applies the same target-name rule as
    /// the copy fallback, so the two paths cannot disagree about an alias
    /// spelling.
    ///
    /// A Windows host strips the trailing character when the name is created,
    /// so the cache fixture cannot exist here; this pins the shared rule, and
    /// the Unix case below drives it through the move.
    #[test]
    fn the_rename_path_shares_the_copy_paths_target_name_rule() {
        for name in ["foo.", "foo ", "dir./foo.pck"] {
            let target = Path::new("Audio/res").join(name);
            let err = check_publish_target(&target).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
            assert_eq!(
                err.to_string(),
                "audio cache destination has a Windows-trailing dot or space",
                "{name:?}"
            );
        }
        check_publish_target(Path::new("Audio/res/foo.pck")).unwrap();
    }

    /// On a host that keeps the trailing character, a cache name Windows would
    /// alias must not be published by the rename, which runs before the copy
    /// fallback. Windows cannot create the fixture (it strips the dot), so this
    /// case is Unix-only; the check above pins the same rule on every host.
    #[cfg(unix)]
    #[test]
    fn an_alias_shaped_cache_name_is_not_published_by_the_rename() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_audio_move", "rename_alias");
        let base = &*dir;
        std::fs::create_dir_all(base.join("Audio/cache")).unwrap();
        let src = base.join("Audio/cache/foo.");
        std::fs::write(&src, b"cache bytes").unwrap();
        let target = base.join("Audio/res/foo.");

        let renamed = std::cell::Cell::new(false);
        let copied = std::cell::Cell::new(false);
        let logs = logs_of(|| {
            move_audio_cache_with(
                base,
                &config("Audio/cache", "Audio/res"),
                &PathScope::default(),
                false,
                |from, to| {
                    renamed.set(true);
                    std::fs::rename(from, to)
                },
                |from, to| {
                    copied.set(true);
                    std::fs::copy(from, to)
                },
            )
        });

        assert!(!renamed.get(), "the refused name never reaches the rename");
        assert!(!copied.get(), "the refused name never reaches the copy");
        assert!(
            !target.exists(),
            "the alias-shaped target is never published"
        );
        assert!(
            !base.join("Audio/res").exists(),
            "a refused destination creates no parent directory"
        );
        assert_eq!(
            std::fs::read(&src).unwrap(),
            b"cache bytes",
            "the refused move keeps its source"
        );
        assert!(
            logs.contains("audio cache move: destination refused; source kept"),
            "a refused destination has its own warning: {logs}"
        );
        assert!(
            !logs.contains("audio cache move failed; source kept"),
            "the refusal is not reported as a failed move: {logs}"
        );
        assert!(
            logs.contains("audio cache -> res")
                && logs.contains("moved=0")
                && logs.contains("kept=1"),
            "the refused move is reported as kept: {logs}"
        );
    }

    /// A refused nested spelling must fail before its parent is created: the
    /// old order created `res/dir.` and only then refused the target, leaving
    /// an empty directory behind. Windows strips the fixture's trailing dot,
    /// so this case cannot run here; the helper test above pins the rule.
    #[cfg(unix)]
    #[test]
    fn a_refused_nested_audio_target_creates_no_parent_directory() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_audio_move", "nested_refusal");
        let base = &*dir;
        std::fs::create_dir_all(base.join("Audio/cache/dir.")).unwrap();
        let src = base.join("Audio/cache/dir./foo.pck");
        std::fs::write(&src, b"cache bytes").unwrap();
        let res = base.join("Audio/res");

        let renamed = std::cell::Cell::new(false);
        let copied = std::cell::Cell::new(false);
        let logs = logs_of(|| {
            move_audio_cache_with(
                base,
                &config("Audio/cache", "Audio/res"),
                &PathScope::default(),
                false,
                |_, _| {
                    renamed.set(true);
                    Ok(())
                },
                |_, _| {
                    copied.set(true);
                    Ok(0)
                },
            )
        });

        assert!(!renamed.get(), "the refused name never reaches the rename");
        assert!(!copied.get(), "the refused name never reaches the copy");
        assert!(
            !res.exists(),
            "the refusal must not create the destination parent"
        );
        assert_eq!(
            std::fs::read(&src).unwrap(),
            b"cache bytes",
            "the refused move keeps its source"
        );
        assert!(
            logs.contains("audio cache move: destination refused; source kept"),
            "a refused destination has its own warning: {logs}"
        );
        assert!(
            !logs.contains("audio cache move failed; source kept"),
            "the refusal is not reported as a failed move: {logs}"
        );
        assert!(
            logs.contains("audio cache -> res")
                && logs.contains("moved=0")
                && logs.contains("kept=1"),
            "the refused move is reported as kept: {logs}"
        );
    }

    /// The other half of the same line: a relocation that did happen is
    /// reported with its counts.
    #[test]
    fn a_completed_audio_move_logs_the_count() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_audio_move", "moved");
        let base = &*dir;
        std::fs::create_dir_all(base.join("Audio/cache/sub")).unwrap();
        std::fs::write(base.join("Audio/cache/sub/a.pck"), b"cache bytes").unwrap();

        let logs = logs_of(|| {
            move_audio_cache(
                base,
                &config("Audio/cache", "Audio/res"),
                &PathScope::default(),
                false,
            )
        });

        assert!(
            !base.join("Audio/cache/sub/a.pck").exists(),
            "the source moved"
        );
        assert_eq!(
            std::fs::read(base.join("Audio/res/sub/a.pck")).unwrap(),
            b"cache bytes"
        );
        assert!(
            logs.contains("audio cache -> res")
                && logs.contains("moved=1")
                && logs.contains("kept=0"),
            "the summary names what happened: {logs}"
        );
    }

    /// Files sharing a destination directory pay one mkdir between them: the
    /// walk streams straight into the move, and a parent is created the first
    /// time a file needs it rather than once per file.
    #[test]
    fn shared_destination_directories_are_created_once() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_audio_move", "mkdir_dedup");
        let base = &*dir;
        std::fs::create_dir_all(base.join("Audio/cache/sub")).unwrap();
        for name in ["a.pck", "b.pck"] {
            std::fs::write(base.join("Audio/cache").join(name), b"cache bytes").unwrap();
        }
        std::fs::write(base.join("Audio/cache/sub/c.pck"), b"cache bytes").unwrap();

        let created: std::cell::RefCell<Vec<PathBuf>> = std::cell::RefCell::new(Vec::new());
        move_audio_cache_with_mkdir(
            base,
            &config("Audio/cache", "Audio/res"),
            &PathScope::default(),
            false,
            |from, to| std::fs::rename(from, to),
            |from, to| std::fs::copy(from, to),
            |parent| {
                created.borrow_mut().push(parent.to_path_buf());
                std::fs::create_dir_all(parent)
            },
        );

        let mut dirs = created.borrow().clone();
        dirs.sort();
        assert_eq!(
            dirs,
            vec![base.join("Audio/res"), base.join("Audio/res/sub")],
            "one mkdir per distinct destination parent: {dirs:?}"
        );
        for name in ["a.pck", "b.pck"] {
            assert!(!base.join("Audio/cache").join(name).exists());
            assert_eq!(
                std::fs::read(base.join("Audio/res").join(name)).unwrap(),
                b"cache bytes"
            );
        }
        assert!(!base.join("Audio/cache/sub/c.pck").exists());
        assert_eq!(
            std::fs::read(base.join("Audio/res/sub/c.pck")).unwrap(),
            b"cache bytes"
        );
    }

    /// A rename the caller refuses still publishes the file through the copy
    /// fallback: the destination gets the whole file, no temp survives, and the
    /// source is removed only after the publish. The injected copy checks that
    /// the source is still present and the target still absent while it runs.
    /// The first rename is injected
    /// because a same-volume rename does not fail portably while the copy of
    /// the same pair succeeds.
    #[test]
    fn a_refused_rename_falls_back_to_a_complete_copy() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_audio_move", "rename_fallback");
        let base = &*dir;
        std::fs::create_dir_all(base.join("Audio/cache")).unwrap();
        std::fs::create_dir_all(base.join("Audio/res")).unwrap();
        let src = base.join("Audio/cache/a.pck");
        let target = base.join("Audio/res/a.pck");
        std::fs::write(&src, b"cache bytes").unwrap();

        let logs = logs_of(|| {
            move_audio_cache_with(
                base,
                &config("Audio/cache", "Audio/res"),
                &PathScope::default(),
                false,
                |_, _| Err(std::io::Error::other("injected rename refusal")),
                |from, to| {
                    assert!(
                        from.exists(),
                        "the source is still present when the fallback copies it"
                    );
                    assert!(
                        !target.exists(),
                        "the fallback copies before the target is published"
                    );
                    assert!(
                        to.exists(),
                        "the crate has already created the temp to copy into"
                    );
                    std::fs::copy(from, to)
                },
            )
        });

        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"cache bytes",
            "the fallback publishes the complete file"
        );
        assert_eq!(
            entries(&base.join("Audio/res")),
            ["a.pck"],
            "the fallback leaves no temp"
        );
        assert!(
            !src.exists(),
            "the source is removed only after the copy is published"
        );
        assert!(
            logs.contains("audio cache -> res")
                && logs.contains("moved=1")
                && logs.contains("kept=0"),
            "the fallback move is reported as moved: {logs}"
        );
    }

    /// The move runs on the blocking pool, whose threads start without the
    /// caller's thread-local subscriber. Routing it through the traced helper
    /// keeps the operator's `audio cache -> res` line (and the move itself)
    /// intact under a scoped subscriber.
    #[tokio::test(flavor = "current_thread")]
    async fn a_blocking_audio_move_keeps_the_callers_subscriber() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_audio_move", "traced");
        let base = &*dir;
        std::fs::create_dir_all(base.join("Audio/cache")).unwrap();
        std::fs::write(base.join("Audio/cache/a.pck"), b"cache bytes").unwrap();

        let (_, logs) = girpr_log::test_support::logs_of_async(spawn_audio_move(
            base.to_path_buf(),
            config("Audio/cache", "Audio/res"),
            PathScope::default(),
            false,
        ))
        .await;

        assert!(
            logs.contains("audio cache -> res")
                && logs.contains("moved=1")
                && logs.contains("kept=0"),
            "the blocking move reaches the scoped subscriber: {logs}"
        );
        assert!(!base.join("Audio/cache/a.pck").exists());
        assert_eq!(
            std::fs::read(base.join("Audio/res/a.pck")).unwrap(),
            b"cache bytes"
        );
    }

    /// An empty cache relocates nothing, so there is nothing to report.
    #[test]
    fn an_empty_audio_cache_logs_no_relocation() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_audio_move", "empty");
        let base = &*dir;
        std::fs::create_dir_all(base.join("Audio/cache")).unwrap();

        let logs = logs_of(|| {
            move_audio_cache(
                base,
                &config("Audio/cache", "Audio/res"),
                &PathScope::default(),
                false,
            )
        });

        assert!(
            !logs.contains("audio cache -> res"),
            "nothing moved, so no move is claimed: {logs}"
        );
    }

    /// A dry run names each audio cache file it would move with the `/` rel the
    /// scope keys — including a nested entry — and leaves both sides alone.
    #[test]
    fn a_dry_run_lists_the_audio_cache_move() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_audio_move", "dry_run");
        let base = &*dir;
        std::fs::create_dir_all(base.join("Audio/cache/sub")).unwrap();
        std::fs::write(base.join("Audio/cache/sub/track_1.pcm"), b"cache bytes").unwrap();

        let logs = logs_of(|| {
            move_audio_cache(
                base,
                &config("Audio/cache", "Audio/res"),
                &PathScope::default(),
                true,
            )
        });

        assert!(
            logs.contains("would move audio cache sub/track_1.pcm -> res"),
            "the dry run names the move in the key spelling: {logs}"
        );
        assert!(
            base.join("Audio/cache/sub/track_1.pcm").exists(),
            "the source stays in place"
        );
        assert!(
            !base.join("Audio/res/sub/track_1.pcm").exists(),
            "nothing is published at the destination"
        );
    }

    /// A lost audio-move task is logged with its payload and the phase
    /// carries on, exactly as before.
    #[tokio::test(flavor = "current_thread")]
    async fn a_lost_audio_move_is_logged_with_its_payload_and_carries_on() {
        let ((), logs) = girpr_log::test_support::logs_of_async(run_audio_move(|| {
            panic!("injected audio move failure")
        }))
        .await;
        assert!(
            logs.contains("audio cache move task failed; the post-phase carries on"),
            "the warning keeps its message: {logs}"
        );
        assert!(
            logs.contains("the audio cache move task panicked: injected audio move failure"),
            "the payload is kept under this site's label: {logs}"
        );

        let ((), logs) =
            girpr_log::test_support::logs_of_async(run_audio_move(|| std::panic::panic_any(42u32)))
                .await;
        assert!(
            logs.contains(girpr_async_join::DEFAULT_FALLBACK) && logs.contains("TypeId"),
            "a non-string payload is marked, not silently the fallback: {logs}"
        );
    }

    /// An exclusion naming only the destination subtree must bind the move:
    /// the source stays in the cache, no destination is created, and the
    /// summary reports the file as kept. A dry run under the same scope does
    /// not list the move at all, and an in-scope run still moves the file.
    #[test]
    fn an_out_of_scope_audio_destination_keeps_the_cache_source() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_audio_move", "dest_scope");
        let base = &*dir;
        std::fs::create_dir_all(base.join("Audio/cache/sub")).unwrap();
        let src = base.join("Audio/cache/sub/a.pck");
        std::fs::write(&src, b"cache bytes").unwrap();
        let scope =
            PathScope::new(&[], &["Audio/res/sub/*".to_string()]).expect("the glob compiles");

        let dry_logs =
            logs_of(|| move_audio_cache(base, &config("Audio/cache", "Audio/res"), &scope, true));
        assert!(
            !dry_logs.contains("would move audio cache"),
            "an excluded destination is not listed as a would-move: {dry_logs}"
        );
        assert!(src.exists(), "a dry run keeps the source in place");

        let logs =
            logs_of(|| move_audio_cache(base, &config("Audio/cache", "Audio/res"), &scope, false));
        assert_eq!(
            std::fs::read(&src).unwrap(),
            b"cache bytes",
            "the excluded destination leaves the source in the cache"
        );
        assert!(
            !base.join("Audio/res/sub/a.pck").exists(),
            "nothing may be moved into the excluded subtree"
        );
        assert!(
            logs.contains("audio cache -> res")
                && logs.contains("moved=0")
                && logs.contains("kept=1"),
            "the skipped move is reported as kept: {logs}"
        );

        // The same file under no scope still moves: the guard binds only the
        // excluded destination.
        move_audio_cache(
            base,
            &config("Audio/cache", "Audio/res"),
            &PathScope::default(),
            false,
        );
        assert!(!src.exists(), "the in-scope move relocates the source");
        assert_eq!(
            std::fs::read(base.join("Audio/res/sub/a.pck")).unwrap(),
            b"cache bytes"
        );
    }

    /// A cache file whose bytes differ from the res file at its destination
    /// must not overwrite it: the verified res bytes survive, the cache
    /// source stays, and neither the rename nor the copy runs. The rename is
    /// injected as refused so the copy-fallback path is the one that would
    /// have overwritten.
    #[test]
    fn a_cache_file_with_different_bytes_does_not_overwrite_an_existing_res_file() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_audio_move", "differing_bytes");
        let base = &*dir;
        std::fs::create_dir_all(base.join("Audio/cache")).unwrap();
        std::fs::create_dir_all(base.join("Audio/res")).unwrap();
        let src = base.join("Audio/cache/a.pck");
        let target = base.join("Audio/res/a.pck");
        // Same length, different bytes: the size alone cannot tell them apart.
        std::fs::write(&src, b"stale cache!").unwrap();
        std::fs::write(&target, b"verified res").unwrap();

        let renamed = std::cell::Cell::new(false);
        let copied = std::cell::Cell::new(false);
        let logs = logs_of(|| {
            move_audio_cache_with(
                base,
                &config("Audio/cache", "Audio/res"),
                &PathScope::default(),
                false,
                |_, _| {
                    renamed.set(true);
                    Err(std::io::Error::other("injected rename refusal"))
                },
                |from, to| {
                    copied.set(true);
                    std::fs::copy(from, to)
                },
            )
        });

        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"verified res",
            "the existing res file keeps its verified bytes"
        );
        assert_eq!(
            std::fs::read(&src).unwrap(),
            b"stale cache!",
            "the differing cache source is left in place"
        );
        assert!(
            !renamed.get(),
            "the refused overwrite never reaches the rename"
        );
        assert!(
            !copied.get(),
            "the refused overwrite never reaches the copy"
        );
        assert!(
            logs.contains("destination exists with different bytes")
                && logs.contains("audio cache -> res")
                && logs.contains("moved=0")
                && logs.contains("kept=1"),
            "the refusal is warned about and reported as kept: {logs}"
        );
    }

    /// A cache file that differs from the res file at its destination only
    /// in its last byte — past the first comparison piece — must not
    /// overwrite it either: the comparison reads to the end before it can
    /// call the bytes the same.
    #[test]
    fn a_cache_file_differing_only_in_its_last_byte_does_not_overwrite_an_existing_res_file() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_audio_move", "differing_last_byte");
        let base = &*dir;
        std::fs::create_dir_all(base.join("Audio/cache")).unwrap();
        std::fs::create_dir_all(base.join("Audio/res")).unwrap();
        let src = base.join("Audio/cache/a.pck");
        let target = base.join("Audio/res/a.pck");
        let target_bytes = vec![0x5au8; 600_000];
        let mut src_bytes = target_bytes.clone();
        *src_bytes.last_mut().unwrap() ^= 0xff;
        std::fs::write(&src, &src_bytes).unwrap();
        std::fs::write(&target, &target_bytes).unwrap();

        let renamed = std::cell::Cell::new(false);
        let copied = std::cell::Cell::new(false);
        let logs = logs_of(|| {
            move_audio_cache_with(
                base,
                &config("Audio/cache", "Audio/res"),
                &PathScope::default(),
                false,
                |_, _| {
                    renamed.set(true);
                    Err(std::io::Error::other("injected rename refusal"))
                },
                |from, to| {
                    copied.set(true);
                    std::fs::copy(from, to)
                },
            )
        });

        assert_eq!(
            std::fs::read(&target).unwrap(),
            target_bytes,
            "the existing res file keeps its verified bytes"
        );
        assert_eq!(
            std::fs::read(&src).unwrap(),
            src_bytes,
            "the differing cache source is left in place"
        );
        assert!(
            !renamed.get(),
            "the refused overwrite never reaches the rename"
        );
        assert!(
            !copied.get(),
            "the refused overwrite never reaches the copy"
        );
        assert!(
            logs.contains("destination exists with different bytes")
                && logs.contains("audio cache -> res")
                && logs.contains("moved=0")
                && logs.contains("kept=1"),
            "the refusal is warned about and reported as kept: {logs}"
        );
    }

    /// A cache file byte-identical to the res file at its destination is a
    /// duplicate: the res file is left alone, the source is removed, and the
    /// move counts as moved without a copy.
    #[test]
    fn a_cache_file_identical_to_the_res_file_is_deduplicated() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_audio_move", "identical_bytes");
        let base = &*dir;
        std::fs::create_dir_all(base.join("Audio/cache")).unwrap();
        std::fs::create_dir_all(base.join("Audio/res")).unwrap();
        let src = base.join("Audio/cache/a.pck");
        let target = base.join("Audio/res/a.pck");
        std::fs::write(&src, b"same bytes").unwrap();
        std::fs::write(&target, b"same bytes").unwrap();

        let copied = std::cell::Cell::new(false);
        let logs = logs_of(|| {
            move_audio_cache_with(
                base,
                &config("Audio/cache", "Audio/res"),
                &PathScope::default(),
                false,
                |_, _| Err(std::io::Error::other("injected rename refusal")),
                |from, to| {
                    copied.set(true);
                    std::fs::copy(from, to)
                },
            )
        });

        assert!(!src.exists(), "the duplicate cache source is removed");
        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"same bytes",
            "the destination keeps its bytes"
        );
        assert!(!copied.get(), "a duplicate needs no copy");
        assert!(
            logs.contains("audio cache -> res")
                && logs.contains("moved=1")
                && logs.contains("kept=0"),
            "the deduplicated source is reported as moved: {logs}"
        );
    }
}
