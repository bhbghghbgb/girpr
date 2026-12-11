//! The stat guard and the gate snapshots it shares with the recorder and
//! the store: what a proved file looked like at its gate, and whether the
//! file on disk is still that file.

use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::sync::Arc;

use futures_util::StreamExt;
use girpr_fast_resume::VerifiedRec;

use super::{Session, SessionMode};
use crate::util;

/// The widest filesystem timestamp tick the resume guard accounts for, in
/// nanoseconds. FAT/exFAT record 2 s ticks; HFS+ and some SMB/NFS servers are
/// at 1–2 s. This is the same margin `file::mtime_predates_scan` uses for a
/// plan-scan verdict, expressed in the unit the stored row carries.
const COARSE_MTIME_TICK_NS: i128 = 2_000_000_000;

/// Modification time as nanoseconds since the epoch, when the metadata
/// carries a usable one.
///
/// `None` means the guard has no stamp to compare: the metadata carries no
/// modification time, the stamp is before the epoch, or it is too large for
/// `i64` nanoseconds. An unknown stamp is never folded to a number a row
/// could be recorded with, so it can neither match nor be stored; the caller
/// treats `None` as "unverified — read the file again". The one exception is
/// the epoch itself, which is a real stamp and folds to `0`; recording and
/// trusting a `0` are refused separately (see [`gate_snapshot_at`] and
/// [`row_survives_stat`]), because a stored `0` cannot be told apart from a
/// stamp an older record could not read.
///
/// `filetime` owns the seconds/nanos split — including the platform-specific
/// Windows epoch — so no calendar or rounding happens here.
pub(crate) fn mtime_ns_of(meta: &std::fs::Metadata) -> Option<i64> {
    let t = meta.modified().ok()?;
    if t < std::time::UNIX_EPOCH {
        return None;
    }
    file_time_ns(filetime::FileTime::from_system_time(t))
}

/// Fold one `FileTime` into the exact nanosecond count the record stores.
/// Kept separate from the filesystem probe so the range rule can be tested
/// with a stamp no filesystem is required to accept. A stamp past `i64::MAX`
/// nanoseconds is `None`, never a clamp: two different far-future stamps
/// must not collapse onto one recorded value they could both match.
fn file_time_ns(ft: filetime::FileTime) -> Option<i64> {
    let total = (ft.unix_seconds() as u128) * 1_000_000_000 + ft.nanoseconds() as u128;
    if total > i64::MAX as u128 {
        return None;
    }
    Some(total as i64)
}

/// Exact-nanosecond end of the session, used as the stored coarse-tick guard.
///
/// `filetime` owns the seconds/nanos split, so there is no rounding to a
/// seconds-only intermediate. `SystemTime::now()` is always post-epoch and
/// inside the `i64` nanosecond range here, so the `None` case is defensive
/// only and falls back to the largest representable end.
pub(super) fn now_ns() -> i64 {
    file_time_ns(filetime::FileTime::from_system_time(
        std::time::SystemTime::now(),
    ))
    .unwrap_or(i64::MAX)
}

/// Did the recorded mtime predate the end of the recorded session by **more**
/// than one coarse tick?
///
/// The same inference as `file::mtime_predates_scan`, in nanoseconds: a write
/// at or after the session end stamps a time no earlier than that end, so a
/// recorded mtime more than a tick older cannot be the stamp of a rewrite that
/// happened after the verdict was taken. `i128` keeps the subtraction safe at
/// both ends of the `i64` range. Missing or backwards stamps answer `false`,
/// i.e. the row is treated as unverified and the file is read again.
pub(crate) fn mtime_predates_session_end(mtime_ns: i64, session_end_ns: i64) -> bool {
    (session_end_ns as i128) - (mtime_ns as i128) > COARSE_MTIME_TICK_NS
}

/// Does one verified row still describe the file on disk?
///
/// A cheap stat is the whole re-check: existence, a regular file behind the
/// path, exact length, exact nanosecond mtime, and the coarse-tick age rule.
/// The stat follows symlinks, so "regular file" is judged on the file the
/// link names — the same followed file the writer's scan stat judged. No
/// hash is taken just to re-verify a row — that would defeat the feature. A
/// missing file, a failed stat, a non-regular target, a recorded `0`, any
/// difference, an unknown mtime or a too-recent stamp means "unverified";
/// the file goes back into the plan and the row (when writable) is queued
/// for removal.
///
/// A recorded `0` never survives: no snapshot is recorded with one (see
/// [`gate_snapshot_at`]), and a `0` already on disk cannot be told apart
/// from a stamp that was unreadable when it was recorded, so trusting it
/// would let an unknown mtime match a recorded unknown.
pub(crate) fn row_survives_stat(
    rec: &VerifiedRec,
    stat: io::Result<std::fs::Metadata>,
    session_end_ns: i64,
) -> bool {
    let Ok(meta) = stat else {
        return false;
    };
    if !meta.is_file() || rec.mtime_ns == 0 {
        return false;
    }
    if meta.len() != rec.size || mtime_ns_of(&meta) != Some(rec.mtime_ns) {
        return false;
    }
    mtime_predates_session_end(rec.mtime_ns, session_end_ns)
}

/// The stat facts one whole-file gate proved, captured when the gate passed.
///
/// The recorder holds this instead of a bare path, so [`super::store`] can prove
/// the file it is about to record is still the file that passed: the same
/// size and mtime, and — where the platform reported one at both reads —
/// the same file identity. A replacement file that preserves size and
/// mtime but is a different file fails the identity half; a file rewritten
/// in place between the gate and the store fails the stat half unless it
/// also preserves both, which is the documented residual.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GateSnapshot {
    pub(crate) rec: VerifiedRec,
    pub(super) identity: Option<girpr_fs_identity::IdentityFacts>,
}

impl GateSnapshot {
    /// Does a later snapshot still describe the gated file?
    ///
    /// The stat half must match exactly. The identity half must match when
    /// both reads reported one; a platform (or a failed hint read) that
    /// reported none on either side waives only that half, never the stat.
    pub(super) fn matches(&self, current: &Self) -> bool {
        self.rec == current.rec
            && match (self.identity, current.identity) {
                (Some(gated), Some(now)) => gated == now,
                _ => true,
            }
    }
}

/// Snapshot the followed file at `path` for the recorder, when it can be
/// recorded at all: a regular file with a known, nonzero mtime.
///
/// `None` — a missing or unstatable path, a non-regular target, an unknown
/// mtime or the epoch stamp — earns no row: one extra verification next
/// time is always safer than a row a later guard cannot tell from a
/// stamp it never read. The metadata read follows symlinks, like the
/// writer's own stats, and everything but the Windows identity hint comes
/// from that one read; the identity facts (`girpr_fs_identity`) name the
/// followed file itself, so a link retargeted between the gate and the
/// store is a different snapshot even when its target's stat matches.
pub(crate) fn gate_snapshot_at(path: &Path) -> Option<GateSnapshot> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mtime_ns = mtime_ns_of(&meta)?;
    if mtime_ns == 0 {
        return None;
    }
    Some(GateSnapshot {
        rec: VerifiedRec {
            size: meta.len(),
            mtime_ns,
        },
        identity: identity_facts_at(path, &meta),
    })
}

/// The followed file's identity facts for one snapshot read.
///
/// Unix reads them from the metadata already taken. Windows reports a
/// file's identity only through a handle, so the followed path is opened
/// once for the hint; a failed open just waives the hint for that read
/// (the stat half still guards the row). Every other platform reports
/// none, and [`GateSnapshot::matches`] waives the identity half there.
fn identity_facts_at(
    path: &Path,
    meta: &std::fs::Metadata,
) -> Option<girpr_fs_identity::IdentityFacts> {
    #[cfg(unix)]
    {
        let _ = path;
        girpr_fs_identity::facts_of_metadata(meta)
    }
    #[cfg(windows)]
    {
        let _ = meta;
        std::fs::File::open(path)
            .ok()
            .and_then(|file| girpr_fs_identity::facts_of(&file))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, meta);
        None
    }
}

/// Snapshot one install-relative file, resolving it exactly as the stat
/// guard and the writer resolve it.
pub(crate) fn gate_snapshot_for(
    game_dir: &Path,
    root: Option<&util::PathRoot>,
    rel: &str,
) -> Option<GateSnapshot> {
    let joined = util::resolve_rel(game_dir, root, rel);
    joined.ok().and_then(|path| gate_snapshot_at(&path))
}

/// Stat every row of a reused session on the blocking pool, `jobs` wide, and
/// return the rels that still pass the guard.
///
/// Each stat follows symlinks, like the writer's own reuse guard, and uses the
/// plan-phase install root when one was resolved. A row that fails is pushed
/// into [`Session::dropped_rows`] only when `queue_drops` is set: a writable run
/// removes all of them in one later transaction, while `--dry-run`,
/// `--check-only` and `--print-plan` leave the record untouched. The returned
/// set is in no particular order — it is used as a membership filter — but
/// the dropped rels are queued in record order so the store sees a stable list.
pub(crate) async fn stat_validated_rels(
    game_dir: &Path,
    root: Option<&util::PathRoot>,
    session: &mut Session,
    jobs: usize,
    queue_drops: bool,
) -> HashSet<String> {
    let (files, session_end_ns) = match &session.mode {
        SessionMode::Reuse { session_end_ns, .. } => (session.verified().to_vec(), *session_end_ns),
        _ => return HashSet::new(),
    };
    let files = Arc::new(files);
    let root: Option<Arc<util::PathRoot>> = root.cloned().map(Arc::new);
    let task_files = Arc::clone(&files);
    let mut stream = girpr_async_join::join_iter(
        0..files.len(),
        jobs,
        girpr_async_join::Wording::new("fast-resume stat", girpr_async_join::DEFAULT_FALLBACK),
        move |idx| {
            let file = task_files[idx].clone();
            let game_dir = game_dir.to_path_buf();
            let root = root.clone();
            async move {
                // Raw `spawn_blocking`: the guard emits no per-file diagnostics,
                // and a failed task is treated as an unverified row rather than
                // a run failure — safe in either direction.
                let result = tokio::task::spawn_blocking(move || {
                    let joined = util::resolve_rel(&game_dir, root.as_deref(), &file.rel);
                    match joined {
                        Ok(path) => {
                            row_survives_stat(&file.rec, std::fs::metadata(&path), session_end_ns)
                        }
                        Err(_) => false,
                    }
                })
                .await;
                // The guard never fails the run: a lost/panicked task is just
                // one more unverified row. The leaf still wants a `Result`, so
                // hand it an infallible one.
                (
                    idx,
                    Ok::<bool, std::convert::Infallible>(result.unwrap_or(false)),
                )
            }
        },
    );

    let mut survivors = vec![false; files.len()];
    while let Some((idx, outcome)) = stream.next().await {
        survivors[idx] = outcome.unwrap_or(false);
    }
    let mut keep = HashSet::with_capacity(survivors.iter().filter(|&&ok| ok).count());
    for (file, ok) in files.iter().zip(survivors) {
        if ok {
            keep.insert(file.rel.clone());
        } else if queue_drops {
            session.dropped_rows.push(file.rel.clone());
        }
    }
    keep
}

#[cfg(test)]
mod tests {
    use super::super::VerifiedFile;
    use super::super::tests::write_stamped;
    use super::*;
    use girpr_fast_resume::state_path;
    use std::collections::HashSet;
    use std::io;
    #[test]
    fn mtime_ns_of_keeps_exact_nanoseconds() {
        let dir = girpr_tempdir::TempDir::new("girpr_session", "mtime_exact");
        let path = write_stamped(&dir, "exact.bin", b"x", 1_700_000_000, 123_456_700);
        assert_eq!(
            mtime_ns_of(&std::fs::metadata(&path).unwrap()),
            Some(1_700_000_000_123_456_700),
            "no seconds-only intermediate rounds the stamp away"
        );
    }

    #[test]
    fn mtime_ns_of_maps_pre_epoch_to_none() {
        let dir = girpr_tempdir::TempDir::new("girpr_session", "mtime_past");
        let path = write_stamped(&dir, "past.bin", b"x", -10, 0);
        assert_eq!(
            mtime_ns_of(&std::fs::metadata(&path).unwrap()),
            None,
            "a pre-epoch stamp is unknown to the guard, not the number 0"
        );
    }

    #[test]
    fn mtime_ns_of_rejects_a_stamp_past_i64_max() {
        // A stamp past i64::MAX nanoseconds (year 2262) is server/OS data.
        // It has no representable value: refusing it keeps two different
        // far-future stamps from collapsing onto one recorded number.
        let huge = filetime::FileTime::from_unix_time(10_000_000_000, 999_999_999);
        assert_eq!(file_time_ns(huge), None);
        assert_eq!(
            file_time_ns(filetime::FileTime::from_unix_time(1, 500)),
            Some(1_000_000_500)
        );
    }

    /// One row survives only when the file still exists, has the recorded
    /// length and the recorded exact mtime, and that mtime is old enough.
    #[test]
    fn stat_guard_survives_only_an_unchanged_row() {
        let dir = girpr_tempdir::TempDir::new("girpr_session", "stat_guard");
        let mtime_ns = 1_700_000_000_123_456_700;
        let path = write_stamped(&dir, "a.dat", b"abcd", 1_700_000_000, 123_456_700);
        let rec = VerifiedRec { size: 4, mtime_ns };
        let session_end_ns = mtime_ns + 3_000_000_000;
        assert!(row_survives_stat(
            &rec,
            std::fs::metadata(&path),
            session_end_ns
        ));

        let changed_size = VerifiedRec { size: 5, ..rec };
        assert!(!row_survives_stat(
            &changed_size,
            std::fs::metadata(&path),
            session_end_ns
        ));
        let changed_mtime = VerifiedRec {
            mtime_ns: mtime_ns + 1,
            ..rec
        };
        assert!(!row_survives_stat(
            &changed_mtime,
            std::fs::metadata(&path),
            session_end_ns
        ));
        assert!(!row_survives_stat(
            &rec,
            std::fs::metadata(dir.join("missing.dat")),
            session_end_ns
        ));
    }

    /// The documented residual, pinned without a link fixture: the
    /// cross-session guard is the stat alone, so different bytes at the
    /// same size presenting the recorded stamp still survive it. A future
    /// hardening that detects this must update this test and the residual
    /// wording together.
    #[test]
    fn stat_guard_residual_same_size_and_stamp_replacement_survives() {
        let dir = girpr_tempdir::TempDir::new("girpr_session", "stat_residual");
        let mtime_ns = 1_700_000_000_123_456_700;
        let path = write_stamped(&dir, "a.dat", b"abcd", 1_700_000_000, 123_456_700);
        let rec = VerifiedRec { size: 4, mtime_ns };
        let session_end_ns = mtime_ns + 3_000_000_000;
        assert!(row_survives_stat(
            &rec,
            std::fs::metadata(&path),
            session_end_ns
        ));
        write_stamped(&dir, "a.dat", b"wxyz", 1_700_000_000, 123_456_700);
        assert!(
            row_survives_stat(&rec, std::fs::metadata(&path), session_end_ns),
            "documented residual: a same-size replacement presenting the \
             recorded stamp is not detected by the stat guard"
        );
    }

    #[test]
    fn stat_guard_drops_a_row_within_one_coarse_tick_of_session_end() {
        let mtime_ns = 1_700_000_000_000_000_000i64;
        // Strictly more than the tick: exactly 2 s is not enough.
        assert!(!mtime_predates_session_end(
            mtime_ns,
            mtime_ns + 2_000_000_000
        ));
        assert!(!mtime_predates_session_end(mtime_ns, mtime_ns + 1));
        assert!(mtime_predates_session_end(
            mtime_ns,
            mtime_ns + 2_000_000_001
        ));
        assert!(mtime_predates_session_end(i64::MIN, i64::MAX));

        let dir = girpr_tempdir::TempDir::new("girpr_session", "stat_tick");
        let path = write_stamped(&dir, "near.dat", b"x", 1_700_000_000, 0);
        let rec = VerifiedRec { size: 1, mtime_ns };
        assert!(!row_survives_stat(
            &rec,
            std::fs::metadata(&path),
            mtime_ns + 2_000_000_000
        ));
        assert!(row_survives_stat(
            &rec,
            std::fs::metadata(&path),
            mtime_ns + 2_000_000_001
        ));
    }

    /// The keep set is a stat result; the drop queue is a write-side decision.
    /// A read-only run still stats and filters, but never queues a row it will
    /// not remove in a store transaction.
    #[tokio::test(flavor = "current_thread")]
    async fn stat_guard_queues_dropped_rows_only_in_writable_modes() {
        let dir = girpr_tempdir::TempDir::new("girpr_session", "stat_drops");
        let mtime_ns = 1_700_000_000_000_000_000i64;
        let session_end_ns = mtime_ns + 3_000_000_000;
        write_stamped(&dir, "keep.dat", b"abcd", 1_700_000_000, 0);
        write_stamped(&dir, "changed.dat", b"abcd", 1_700_000_000, 0);
        let files = vec![
            VerifiedFile {
                rel: "keep.dat".into(),
                rec: VerifiedRec { size: 4, mtime_ns },
                subsystem: "chunk:en-us".into(),
            },
            VerifiedFile {
                rel: "changed.dat".into(),
                rec: VerifiedRec { size: 5, mtime_ns },
                subsystem: "chunk:en-us".into(),
            },
        ];

        let mut writable = Session::new(state_path(&dir));
        writable.mode = SessionMode::Reuse {
            files,
            session_end_ns,
        };
        let keep = stat_validated_rels(&dir, None, &mut writable, 2, true).await;
        assert_eq!(keep, HashSet::from(["keep.dat".to_string()]));
        assert_eq!(writable.dropped_rows, vec!["changed.dat"]);

        let mut readonly = Session::new(state_path(&dir));
        readonly.mode = SessionMode::Reuse {
            files: writable.verified().to_vec(),
            session_end_ns,
        };
        let keep = stat_validated_rels(&dir, None, &mut readonly, 2, false).await;
        assert_eq!(keep, HashSet::from(["keep.dat".to_string()]));
        assert!(readonly.dropped_rows.is_empty());
    }

    /// A recorded `0` never survives: it cannot be told apart from a stamp
    /// that was unreadable when the row was written, so an unknown
    /// (pre-epoch) mtime — and even a genuine epoch stamp — must not match
    /// it. A stat that fails at all is likewise unverified.
    #[test]
    fn stat_guard_never_trusts_a_recorded_zero() {
        let dir = girpr_tempdir::TempDir::new("girpr_session", "stat_zero");
        let rec = VerifiedRec {
            size: 1,
            mtime_ns: 0,
        };
        let past = write_stamped(&dir, "past.bin", b"x", -10, 0);
        assert!(!row_survives_stat(
            &rec,
            std::fs::metadata(&past),
            3_000_000_000
        ));
        let epoch = write_stamped(&dir, "epoch.bin", b"x", 0, 0);
        assert!(!row_survives_stat(
            &rec,
            std::fs::metadata(&epoch),
            3_000_000_000
        ));
        assert!(!row_survives_stat(
            &rec,
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "denied")),
            3_000_000_000
        ));
        // And no snapshot is ever taken for such a file to record.
        assert!(gate_snapshot_at(&past).is_none());
        assert!(gate_snapshot_at(&epoch).is_none());
    }

    /// A directory (or any non-regular target) at a recorded path never
    /// survives, even when a row was written from that target's own stat.
    #[test]
    fn stat_guard_rejects_a_non_regular_at_the_recorded_path() {
        let dir = girpr_tempdir::TempDir::new("girpr_session", "stat_dir");
        let sub = dir.as_ref().join("sub.dat");
        std::fs::create_dir(&sub).unwrap();
        let meta = std::fs::metadata(&sub).unwrap();
        let mtime_ns = mtime_ns_of(&meta).expect("a directory stamp is known");
        let rec = VerifiedRec {
            size: meta.len(),
            mtime_ns,
        };
        assert!(!row_survives_stat(
            &rec,
            std::fs::metadata(&sub),
            mtime_ns + 3_000_000_000
        ));
        assert!(gate_snapshot_at(&sub).is_none());
    }

    /// Create a file symlink, using the shared host-refusal decision when
    /// the host will not permit one.
    fn symlink_file(target: &Path, link: &Path) {
        let created = {
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(target, link)
            }
            #[cfg(windows)]
            {
                std::os::windows::fs::symlink_file(target, link)
            }
            #[cfg(not(any(unix, windows)))]
            {
                let _ = (target, link);
                Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "file symlinks are not supported on this platform",
                ))
            }
        };
        if let Err(e) = created {
            use crate::test_support::FixtureRefusal;
            use crate::util::symlink_support::{require_symlink, symlink_fixture_decision};
            symlink_fixture_decision(e, require_symlink(), FixtureRefusal::Host);
        }
    }

    /// The guard follows a symlink to the regular file it names: that
    /// target's stat is what is trusted. Retargeting the link at a file
    /// with a different stamp fails; retargeting it at a different file
    /// with the *same* size and stamp still passes — that is the
    /// documented residual (a same-size, same-mtime replacement), pinned
    /// here so a future hardening notices it. Within one run, the gate
    /// snapshot's file identity does tell the two targets apart.
    #[test]
    fn stat_guard_follows_a_link_to_its_regular_target() {
        let dir = girpr_tempdir::TempDir::new("girpr_session", "stat_link");
        let base = dir.as_ref();
        let target = write_stamped(base, "target.dat", b"abcd", 1_700_000_000, 0);
        let preserved = write_stamped(base, "preserved.dat", b"wxyz", 1_700_000_000, 0);
        let restamped = write_stamped(base, "restamped.dat", b"wxyz", 1_700_000_010, 0);
        let link = base.join("a.dat");
        symlink_file(&target, &link);
        if !link.exists() {
            return; // the host refused the fixture and the decision skipped us
        }
        let meta = std::fs::metadata(&link).unwrap();
        let rec = VerifiedRec {
            size: meta.len(),
            mtime_ns: mtime_ns_of(&meta).expect("the target stamp is known"),
        };
        let session_end_ns = rec.mtime_ns + 3_000_000_000;
        assert!(row_survives_stat(
            &rec,
            std::fs::metadata(&link),
            session_end_ns
        ));

        // A different target file, same size and same stamp: the residual.
        std::fs::remove_file(&link).unwrap();
        symlink_file(&preserved, &link);
        if !link.exists() {
            return;
        }
        assert!(
            row_survives_stat(&rec, std::fs::metadata(&link), session_end_ns),
            "documented residual: a same-size, same-mtime replacement is not \
             detected by the stat guard"
        );
        let preserved_snapshot = gate_snapshot_at(&link).expect("link target snapshots");

        // A different stamp fails outright, and the snapshot identity (on
        // platforms that report one) separates the two same-stat targets.
        std::fs::remove_file(&link).unwrap();
        symlink_file(&target, &link);
        if !link.exists() {
            return;
        }
        let target_snapshot = gate_snapshot_at(&link).expect("link target snapshots");
        assert_eq!(preserved_snapshot.rec, target_snapshot.rec);
        if preserved_snapshot.identity.is_some() && target_snapshot.identity.is_some() {
            assert!(
                !preserved_snapshot.matches(&target_snapshot),
                "gate snapshots of two different files must not match, \
                 even at the same size and stamp"
            );
        }
        std::fs::remove_file(&link).unwrap();
        symlink_file(&restamped, &link);
        if !link.exists() {
            return;
        }
        assert!(!row_survives_stat(
            &rec,
            std::fs::metadata(&link),
            session_end_ns
        ));
    }

    /// Two different files at the same size and stamp have equal recorded
    /// stats but are not the same gated file: where the platform reports
    /// a file identity, gate snapshots of them must not match — identity
    /// is the within-run half of the guard the stat alone cannot give.
    #[test]
    fn gate_snapshot_identity_separates_files_at_the_same_stat() {
        let dir = girpr_tempdir::TempDir::new("girpr_session", "stat_identity");
        let a = write_stamped(&dir, "a.dat", b"abcd", 1_700_000_000, 0);
        let b = write_stamped(&dir, "b.dat", b"wxyz", 1_700_000_000, 0);
        let snap_a = gate_snapshot_at(&a).expect("a snapshot");
        let snap_b = gate_snapshot_at(&b).expect("b snapshot");
        assert_eq!(snap_a.rec, snap_b.rec);
        assert!(snap_a.matches(&gate_snapshot_at(&a).expect("a snapshot")));
        if snap_a.identity.is_some() && snap_b.identity.is_some() {
            assert!(!snap_a.matches(&snap_b));
        }
    }
}
