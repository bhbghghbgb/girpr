//! The stale sweep: delete the deprecated paths no live manifest carries.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::repair::purge;
use crate::repair::spawn_blocking_traced;
use crate::util;
use girpr_repair_plan::{PathScope, PurgeKeys};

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
    use super::super::tests::purge_keys;
    use super::*;
    use std::collections::HashSet;

    use crate::repair::test_support::logs_of;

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
}
