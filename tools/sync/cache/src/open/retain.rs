//! Bounding the copies kept beside a cache.
//!
//! The bound over the published copies and snapshots in a folder: how many
//! of each list are kept, and which copies it may not take. The open in
//! [`super`] applies it; the registries in [`super::registries`] say which
//! copies are spoken for.

use anyhow::{Context, Result};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use super::registries::{Record, published_under, reclaim_records, record_state};
use super::{BACKUP_PREFIX, OLD_PREFIX, folder_of, remove_cache_path};

/// Bound the copies the tool keeps beside a cache to `keep` of each list, and
/// leave the ones that are spoken for alone.
///
/// **The bound is about the folder, not about a copy.** The copies a folder
/// accumulates are bounded by what the user asked for whether or not this run
/// added one, so the bound is a step of its own rather than a side effect of
/// a successful copy: a folder whose cache is absent, and a run that copies
/// nothing aside, are bounded just the same.
///
/// The two prefixes are separate lists with separate bounds — the
/// `girpr-cache-backup-*` copies and the `girpr-cache-old-*` snapshots are
/// different things, and a bound on one is not a bound on the other. Only
/// siblings carrying a prefix are considered, so a file of the user's that
/// happens to sit in the same directory is never touched.
///
/// **The bound runs under the folder's cache lock.** A bound that runs while
/// another run is in its run phase for the folder can take that run's
/// copies: the cache's sidecar lock is what says no other run is
/// there. The open holds that sidecar while it bounds, and a folder whose
/// cache did not open already took it before trying; a folder whose
/// filesystem cannot lock a file is bounded without one, and the copies a
/// live run published there are protected by the records beside them instead.
///
/// **A copy a live run is using is not the bound's to remove.** A published
/// copy carries a record of its own, and the run that published it holds a
/// lock on that record until it opens the folder's cache. A bound that meets
/// a locked record leaves the copy alone: the run that published it is the
/// run that reports it, and a bound that took it back would leave that run
/// reporting a backup that is not on disk.
///
/// **The folder ends within its bound only while no copy in it is spoken
/// for.** A copy that is spoken for does not spend the removal budget
/// either: the bound walks on to the next copy in age order instead, and the
/// count is made up from there. That next copy may be one of the newest
/// ones, so the bound can take a copy that is among the newest it keeps and
/// leave an older copy in its place — the copies a folder keeps are not
/// necessarily its newest. The folder holds the bound while there are enough
/// copies the bound may remove to make the count up, and a folder whose
/// oldest copies are spoken for by live runs can end with more copies than
/// the bound asks for.
///
/// **The copy the run published is spared as well**, and for the same reason,
/// whether or not the copy could be given a record at all: a folder whose
/// filesystem cannot lock a file still must not lose the copy the run is
/// about to report. It is spared by every bound that run makes for that list,
/// and not only by the first one: a bound that took the copy's entry would
/// leave the next bound free to take the copy the run is still about to
/// report. A copy an **earlier** run in this process published is an
/// ordinary copy again — sparing it would keep an older copy in place of a
/// newer one — so only the copies the run that opened this folder's cache
/// published are spared.
pub(super) fn retain_copies(db_path: &Path, keep: NonZeroUsize) -> Result<()> {
    let parent = folder_of(db_path);
    let published = published_under(parent);
    // One reading of the folder: the bound is a statement about what the
    // folder holds now, and a copy published after this is not one of them.
    let folder = read_folder(parent)?;
    retain_siblings(&folder, parent, BACKUP_PREFIX, keep, &published)?;
    retain_siblings(&folder, parent, OLD_PREFIX, keep, &published)?;
    reclaim_records(&folder)
}

/// The folder's entries, read once and ordered by name.
///
/// One reading serves both lists and the records: the bound is a statement
/// about the folder as it is now. The order is by name, which is very nearly
/// the order by age: the bound orders the copies it ranges over by age
/// proper (see [`published_age`]).
fn read_folder(parent: &Path) -> Result<Vec<(std::ffi::OsString, PathBuf)>> {
    let mut entries: Vec<(std::ffi::OsString, PathBuf)> = std::fs::read_dir(parent)
        .with_context(|| format!("read dir {}", parent.display()))?
        .filter_map(|e| e.ok())
        .map(|e| (e.file_name(), e.path()))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(entries)
}

/// When a published copy became whole: the stamp its name carries and, when
/// the name carries the fallback suffix, the number after it.
///
/// The stamp sorts lexicographically, so comparing the stamps compares the
/// times. The fallback suffix does not: `_10` sorts before `_9`, so a folder
/// holding ten copies published inside one microsecond would order them
/// wrongly by name alone. The number is therefore read as a number and
/// compared as one, and the two together are the age of a copy.
///
/// The plain name has no suffix and is the first of its microsecond, so it
/// counts as zero.
fn published_age(path: &Path, prefix: &str) -> (String, u32) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tail = name.strip_prefix(prefix).unwrap_or(&name);
    match tail.rsplit_once('_') {
        Some((stamp, n)) => match n.parse::<u32>() {
            Ok(n) => (stamp.to_string(), n),
            Err(_) => (tail.to_string(), 0),
        },
        None => (tail.to_string(), 0),
    }
}

/// Remove the oldest siblings of `prefix` in `parent` until `keep` of them
/// are left, and leave the ones that are spoken for alone.
///
/// The sibling names carry a timestamp that sorts lexicographically, so the
/// age of a copy is read from its name (see [`published_age`]), and the
/// copies are walked from the oldest to the newest. The bound removes the
/// oldest copies it may remove, because the user asked for a bound and a
/// bound that does not remove anything is not a bound. A copy that is spoken
/// for by a live run is not
/// removed at all, and it does not spend the removal budget either: the
/// bound walks on to the next copy in age order, and the count is made up
/// from there. That next copy can be one of the newest ones, so the bound
/// can take a copy that is among the newest `keep` and leave an older copy
/// in its place. The folder holds the bound while there are enough copies
/// the bound may remove to make the count up, and a folder whose oldest
/// copies are spoken for can end with more copies than the bound asks for.
///
/// Only siblings carrying **this** prefix are considered: the tool's own
/// namespace. A file of the user's that happens to sit in the same directory
/// is never touched, and neither is a sibling of the other prefix — the
/// `girpr-cache-backup-*` copies and the `girpr-cache-old-*` snapshots are two
/// separate lists, each with its own bound.
///
/// Every sibling of the prefix is a **published** copy — a copy that is
/// still being written carries a working name and is not in this list at all
/// — so the bound can only ever take a whole copy away.
///
/// The copies in `published` under `prefix`: the ones the run that opened the
/// folder's cache published.
///
/// A run publishes one copy per list, and the copy it publishes is the one
/// it reports, so the bound spares the **newest** of them. A copy an earlier
/// run published is not among them — it is an ordinary copy again — so the
/// bound takes it like any other, which is what keeps the folder within its
/// bound.
fn newest_published<'a>(published: &'a [PathBuf], prefix: &str) -> Option<&'a Path> {
    published
        .iter()
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(prefix))
        })
        // The stamp says when the copy became whole, and the fallback suffix
        // says which of the copies made in that microsecond it is.
        .max_by(|a, b| published_age(a, prefix).cmp(&published_age(b, prefix)))
        .map(PathBuf::as_path)
}

/// A copy whose record a live run holds is spared for the same reason, and by
/// the same rule: the run that published it is still using it.
fn retain_siblings(
    folder: &[(std::ffi::OsString, PathBuf)],
    parent: &Path,
    prefix: &str,
    keep: NonZeroUsize,
    published: &[PathBuf],
) -> Result<()> {
    let mut siblings: Vec<&(std::ffi::OsString, PathBuf)> = folder
        .iter()
        .filter(|(name, _)| name.to_string_lossy().starts_with(prefix))
        .collect();
    // The oldest first: the bound takes the oldest copies away, so the order
    // it walks them in is the order of their age and not the order of their
    // names — the fallback suffix does not sort as a number.
    //
    // The key is built once per sibling rather than once per comparison: an
    // age is a string and a number, and building it again for every
    // comparison built it again for every comparison.
    siblings.sort_by_cached_key(|s| published_age(&s.1, prefix));
    let keep = keep.get();
    if siblings.len() <= keep {
        return Ok(());
    }
    let spared = newest_published(published, prefix);
    let mut to_remove = siblings.len() - keep;
    for (name, path) in siblings {
        if to_remove == 0 {
            break;
        }
        if spared == Some(path.as_path()) {
            continue;
        }
        match record_state(parent, &name.to_string_lossy())? {
            // A live run is using this copy: it is not the bound's to take.
            Record::InUse => continue,
            Record::Unmarked => {}
            Record::Stale {
                path: record,
                _file,
            } => {
                // The record is stale, so it goes with the copy it spoke for.
                // The removal happens while the lock is held, so no other run
                // can have taken the record over in the meantime.
                let _ = std::fs::remove_file(&record);
            }
        }
        remove_cache_path(path)?;
        to_remove -= 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::registries::{LOCKING_UNAVAILABLE, hold_name};
    use super::super::{
        BACKUP_PREFIX, CacheOpen, HOLD_PREFIX, WORK_PREFIX, backup_db, candidate_name, open_db,
    };
    use super::*;
    use std::fs::OpenOptions;

    /// The stamp every claim in these cases asks for: a claim is asked for a
    /// *name*, so the name is the thing under test and the timestamp is
    /// pinned to keep the expectation readable.
    const STAMP: &str = "20240101T000000.000000Z";

    /// A copy that is still being written is not a member of a bounded list,
    /// so the bound cannot select it.
    ///
    /// The bound ranges over the published copies only, and a copy in flight
    /// carries a working name — so a run that merely opens a folder cannot
    /// take away the copy another run is making there, however often the
    /// bound is applied.
    #[test]
    fn a_copy_that_is_still_being_written_is_not_the_bounds_business() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "working");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");

        // The copy another run is making: the working name carries neither
        // of the two published prefixes.
        let working = dir.join(format!("{WORK_PREFIX}{STAMP}"));
        std::fs::write(&working, b"half a copy").unwrap();
        // Two published copies, so the bound has something to remove.
        let older = dir.join(format!("{BACKUP_PREFIX}20240101T000000.000000Z"));
        let newer = dir.join(format!("{BACKUP_PREFIX}20240102T000000.000000Z"));
        std::fs::write(&older, b"old").unwrap();
        std::fs::write(&newer, b"newer").unwrap();

        retain_copies(&db, NonZeroUsize::new(1).unwrap()).unwrap();

        assert!(
            working.exists(),
            "the copy that is being written is left alone"
        );
        assert!(!older.exists(), "the oldest published copy is gone");
        assert!(
            newer.exists(),
            "the newest published copy is kept: a working copy is not one of the N"
        );
    }

    /// The bound orders the copies by age, not by their names.
    ///
    /// The fallback suffix does not sort as a number: `_10` sorts before
    /// `_9`, so ten copies published inside one microsecond would be ordered
    /// wrongly by name alone. The bound takes the oldest away, so the order
    /// it walks the copies in is the order they were published in.
    #[test]
    fn the_bound_orders_the_copies_by_age_and_not_by_name() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "age_order");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");

        // Ten copies published inside one microsecond: the plain name and
        // the `_2` … `_10` fallbacks.
        let names: Vec<String> = (1..=10)
            .map(|n| candidate_name(BACKUP_PREFIX, STAMP, n))
            .collect();
        for name in &names {
            std::fs::write(dir.join(name), b"a copy").unwrap();
        }

        retain_copies(&db, NonZeroUsize::new(1).unwrap()).unwrap();

        assert!(
            dir.join(&names[9]).exists(),
            "the newest copy is kept: {}",
            names[9]
        );
        assert!(
            !dir.join(&names[8]).exists(),
            "and the one published before it is gone: {}",
            names[8]
        );
    }

    /// The bound does not take back the copy the run applying it published.
    ///
    /// That run is the one reporting the copy, so a bound that removed it
    /// would leave the run reporting a backup that is not on disk. The
    /// folder still ends within its bound: the count is made up from the
    /// next copy in age order instead.
    #[test]
    fn the_bound_keeps_the_copy_the_run_published() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "spared");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        {
            // A first open, so that the cache is a cache and not a copy of
            // one.
            let _first = open_db(
                &db,
                true,
                CacheOpen::ReadWrite {
                    ignore_cache: false,
                    backup_first: false,
                    retain: None,
                },
            )
            .expect("the cache opens");
        }

        // The run publishes a copy of the cache.
        let published = backup_db(&db).unwrap().expect("the cache was copied aside");
        // The run opens the folder's cache: the copy is the run's, and the
        // run's bound is the one that must not take it.
        {
            let _cache = open_db(
                &db,
                true,
                CacheOpen::ReadWrite {
                    ignore_cache: false,
                    backup_first: false,
                    retain: None,
                },
            )
            .expect("the cache opens again");
        }
        // Another run published a newer copy after this one.
        let newer = dir.join(format!("{BACKUP_PREFIX}29991231T235959.999999Z"));
        std::fs::write(&newer, b"newer").unwrap();

        retain_copies(&db, NonZeroUsize::new(1).unwrap()).unwrap();

        assert!(
            published.exists(),
            "the copy this run published is not the bound's to remove"
        );
        assert!(
            !newer.exists(),
            "and the folder still holds exactly the bound"
        );
    }

    /// A copy an earlier run published is not spared by a later run that
    /// published nothing.
    ///
    /// The bound takes the oldest copies it may take, so sparing an older one
    /// would keep an older copy in place of a newer one. The run that applies
    /// the bound published nothing into this list, so it has nothing of its
    /// own to spare — and the copy the earlier run published is an ordinary
    /// copy again.
    #[test]
    fn an_earlier_runs_copy_is_not_spared_by_a_run_that_published_nothing() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "earlier_not_spared");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        {
            // A first open, so that the cache is a cache and not a copy of
            // one.
            let _first = open_db(
                &db,
                true,
                CacheOpen::ReadWrite {
                    ignore_cache: false,
                    backup_first: false,
                    retain: None,
                },
            )
            .expect("the cache opens");
        }

        // The run publishes a copy and opens the cache: the copy is that
        // run's, and its own bound spares it.
        let published = backup_db(&db).unwrap().expect("the cache was copied aside");
        {
            let _run = open_db(
                &db,
                true,
                CacheOpen::ReadWrite {
                    ignore_cache: false,
                    backup_first: false,
                    retain: None,
                },
            )
            .expect("the cache opens again");
        }

        // Another run published a newer copy.
        let newer = dir.join(format!("{BACKUP_PREFIX}29991231T235959.999999Z"));
        std::fs::write(&newer, b"newer").unwrap();

        // A run that publishes nothing into this list opens the cache: the
        // earlier run's copy belongs to that run, not to this one.
        {
            let _second = open_db(
                &db,
                true,
                CacheOpen::ReadWrite {
                    ignore_cache: false,
                    backup_first: false,
                    retain: None,
                },
            )
            .expect("the cache opens again");
        }

        retain_copies(&db, NonZeroUsize::new(1).unwrap()).unwrap();

        assert!(
            !published.exists(),
            "the earlier run's copy is an ordinary copy again"
        );
        assert!(
            newer.exists(),
            "and the newer copy is the one the bound keeps"
        );
    }

    /// A second bound for a folder still spares the copy the run published.
    ///
    /// The copy a run published is the copy that run reports, so every bound
    /// that run makes for that folder spares it, and not only the first
    /// one. A bound that took the copy's entry would leave the next bound
    /// free to take the copy the run is still about to report.
    ///
    /// The copy has no record beside it here: the run opened the cache, so
    /// the record was released, and what is left to speak for the copy is the
    /// bound's own knowledge of what this process published.
    #[test]
    fn a_second_bound_still_spares_the_copy_the_process_published() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "spared_twice");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        {
            // A first open, so that the cache is a cache and not a copy of
            // one.
            let _first = open_db(
                &db,
                true,
                CacheOpen::ReadWrite {
                    ignore_cache: false,
                    backup_first: false,
                    retain: None,
                },
            )
            .expect("the cache opens");
        }

        // The run publishes a copy of the cache: it carries a record.
        let published = backup_db(&db).unwrap().expect("the cache was copied aside");
        // A copy another run published after this one, so that the bound has
        // something to remove.
        let newer = dir.join(format!("{BACKUP_PREFIX}29991231T235959.999999Z"));
        std::fs::write(&newer, b"newer").unwrap();

        // The run opens the cache: the record is released, and the cache's
        // own lock is what speaks for the copy from here on.
        let _cache = open_db(
            &db,
            true,
            CacheOpen::ReadWrite {
                ignore_cache: false,
                backup_first: false,
                retain: None,
            },
        )
        .expect("the cache opens again");

        // The first bound.
        retain_copies(&db, NonZeroUsize::new(1).unwrap()).unwrap();
        assert!(
            published.exists(),
            "the first bound spares the copy this process published"
        );
        assert!(
            !newer.exists(),
            "and the folder still holds exactly the bound"
        );

        // Another copy lands, and a second bound runs.
        let newest = dir.join(format!("{BACKUP_PREFIX}29991232T235959.999999Z"));
        std::fs::write(&newest, b"newest").unwrap();
        retain_copies(&db, NonZeroUsize::new(1).unwrap()).unwrap();

        assert!(
            published.exists(),
            "the second bound spares the copy this process published too"
        );
        assert!(
            !newest.exists(),
            "and the folder still holds exactly the bound"
        );
    }

    /// The copies this process published for earlier runs are ordinary copies.
    ///
    /// A process that runs more than once against a folder publishes a copy
    /// each time, and only the newest one belongs to the run that is running
    /// now. The earlier ones are ordinary copies again — the run that
    /// published them is done with them — so the bound takes them like any
    /// other and the folder still ends within its bound.
    #[test]
    fn an_earlier_runs_copy_is_an_ordinary_copy_again() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "earlier");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        {
            // A first open, so that the cache is a cache and not a copy of
            // one.
            let _first = open_db(
                &db,
                true,
                CacheOpen::ReadWrite {
                    ignore_cache: false,
                    backup_first: false,
                    retain: None,
                },
            )
            .expect("the cache opens");
        }

        // Three runs, each publishing a copy and each opening the cache: the
        // open releases the copy's record, so what is left to speak for the
        // two older copies is the bound's own knowledge of what this process
        // published.
        let mut published = Vec::new();
        for _ in 0..3 {
            published.push(backup_db(&db).unwrap().expect("the cache was copied aside"));
            let _cache = open_db(
                &db,
                true,
                CacheOpen::ReadWrite {
                    ignore_cache: false,
                    backup_first: false,
                    retain: None,
                },
            )
            .expect("the cache opens again");
        }

        retain_copies(&db, NonZeroUsize::new(1).unwrap()).unwrap();

        assert!(
            published[2].exists(),
            "the copy the current run published is spared"
        );
        assert!(
            !published[0].exists(),
            "an earlier run's copy is an ordinary copy again"
        );
        assert!(!published[1].exists(), "and so is the one before it");
    }

    /// A copy a live run is using is not the bound's to take.
    ///
    /// The run that published the copy is the run that reports it, so a bound
    /// that took it back would leave that run reporting a backup that is not
    /// on disk. The record is what says the copy is in use, and the lock on
    /// it is what says the run is still alive.
    #[test]
    fn a_copy_a_live_run_is_using_is_not_the_bounds_to_take() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "in_use");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");

        // A copy another run published, and the record saying that run is
        // still using it.
        let name = format!("{BACKUP_PREFIX}{STAMP}");
        let copy = dir.join(&name);
        std::fs::write(&copy, b"a copy").unwrap();
        let record = dir.join(hold_name(&name).expect("the record is named after the copy"));
        let held = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&record)
            .expect("the record is created");
        held.try_lock().expect("the other run holds the record");

        // A newer copy, so the bound has something to remove.
        let newer = dir.join(format!("{BACKUP_PREFIX}29991231T235959.999999Z"));
        std::fs::write(&newer, b"newer").unwrap();

        retain_copies(&db, NonZeroUsize::new(1).unwrap()).unwrap();

        assert!(
            copy.exists(),
            "a copy a live run is using is not the bound's to take"
        );
        assert!(
            !newer.exists(),
            "and the folder still ends within its bound"
        );
        assert!(record.exists(), "the record of a copy in use is left alone");
    }

    /// A folder of copies that live runs are using can hold more than its
    /// bound.
    ///
    /// The bound removes the oldest copies it may remove. A copy a live run
    /// is using is not the bound's to remove, and it does not spend the
    /// removal budget either: the bound walks on to the next copy in age
    /// order, and that copy may be one of the newest. So a folder whose
    /// oldest copies are all spoken for by live runs ends with more copies
    /// than the bound asks for — the exactly-N holds only while no copy in
    /// the folder is spoken for — and the copy that is taken in their place
    /// can be one of the newest.
    #[test]
    fn a_folder_of_copies_a_live_run_is_using_can_hold_more_than_its_bound() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "bound_spoken_for");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");

        // Two copies, each spoken for by a live run: each carries a record of
        // its own, and each record is locked.
        let mut held = Vec::new();
        for stamp in ["20240101T000000.000000Z", "20240102T000000.000000Z"] {
            let name = format!("{BACKUP_PREFIX}{stamp}");
            std::fs::write(dir.join(&name), b"a copy").unwrap();
            let record = dir.join(hold_name(&name).expect("the record is named after the copy"));
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&record)
                .expect("the record is created");
            file.try_lock().expect("the other run holds the record");
            held.push(file);
        }
        // A third copy, which nothing holds.
        let newest = format!("{BACKUP_PREFIX}29991231T235959.999999Z");
        std::fs::write(dir.join(&newest), b"newest").unwrap();

        retain_copies(&db, NonZeroUsize::new(1).unwrap()).unwrap();

        let copies: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(BACKUP_PREFIX))
            .collect();
        assert_eq!(
            copies.len(),
            2,
            "the folder holds more copies than its bound: {copies:?}"
        );
        assert!(
            held.iter().all(|h| h.try_lock().is_err()),
            "and the copies a live run is using are still there"
        );
        assert!(
            !dir.join(&newest).exists(),
            "the newest copy is the one that goes: the spoken-for copies did not spend the removal budget"
        );
    }

    /// A record whose run is gone does not stop the bound.
    ///
    /// The OS releases the lock when the holding process ends — and when it
    /// is killed — so a record left behind says nothing: the copy it spoke
    /// for is an ordinary copy again, and the bound takes it like any other.
    #[test]
    fn a_record_whose_run_is_gone_does_not_stop_the_bound() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "stale");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");

        let name = format!("{BACKUP_PREFIX}{STAMP}");
        let copy = dir.join(&name);
        std::fs::write(&copy, b"a copy").unwrap();
        // A record nobody holds: the run that made it is gone.
        let record = dir.join(hold_name(&name).expect("the record is named after the copy"));
        std::fs::write(&record, b"").unwrap();

        let newer = dir.join(format!("{BACKUP_PREFIX}29991231T235959.999999Z"));
        std::fs::write(&newer, b"newer").unwrap();

        retain_copies(&db, NonZeroUsize::new(1).unwrap()).unwrap();

        assert!(
            !copy.exists(),
            "a copy whose run is gone is the bound's to take again"
        );
        assert!(!record.exists(), "and the stale record goes with it");
        assert!(newer.exists(), "the newest copy is kept");
    }

    /// A record that cannot be locked does not spare its copy for good.
    ///
    /// A filesystem that cannot lock a file has no records to speak: a
    /// record left behind by an older build says nothing, so the copy it
    /// spoke for is an ordinary copy again and the bound takes it like any
    /// other. A record that spared the copy for good would leave the copy
    /// beside the cache for ever.
    #[test]
    fn a_record_that_cannot_be_locked_does_not_spare_its_copy() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "nolock_record");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");

        let name = format!("{BACKUP_PREFIX}{STAMP}");
        let copy = dir.join(&name);
        std::fs::write(&copy, b"a copy").unwrap();
        // A record nobody holds, on a filesystem that cannot lock a file:
        // the lock cannot be tested, so the record says nothing.
        let record = dir.join(hold_name(&name).expect("the record is named after the copy"));
        std::fs::write(&record, b"").unwrap();

        let newer = dir.join(format!("{BACKUP_PREFIX}29991231T235959.999999Z"));
        std::fs::write(&newer, b"newer").unwrap();

        LOCKING_UNAVAILABLE.with(|f| f.set(true));
        retain_copies(&db, NonZeroUsize::new(1).unwrap()).unwrap();
        LOCKING_UNAVAILABLE.with(|f| f.set(false));

        assert!(
            !copy.exists(),
            "a record that cannot be locked does not spare the copy for good"
        );
        assert!(newer.exists(), "the newest copy is kept");
    }

    /// A record nothing speaks for any more is reclaimed.
    ///
    /// The copy it spoke for is gone and the run that made it is gone with
    /// it, so the record is tool state with nothing left to say.
    #[test]
    fn a_record_of_a_copy_that_is_gone_is_reclaimed() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "orphan");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");

        let record = dir.join(format!("{HOLD_PREFIX}backup-{STAMP}"));
        std::fs::write(&record, b"").unwrap();

        retain_copies(&db, NonZeroUsize::new(1).unwrap()).unwrap();

        assert!(!record.exists(), "a record no live run holds is reclaimed");
    }

    /// A record is not one of the copies the bound ranges over.
    ///
    /// The record is named after the copy it speaks for, but it is not a
    /// copy: the bound counts copies, and a folder holding two copies and a
    /// record is a folder holding two copies.
    #[test]
    fn a_record_is_not_one_of_the_copies_the_bound_counts() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "count");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");

        let older = dir.join(format!("{BACKUP_PREFIX}20240101T000000.000000Z"));
        let newer = dir.join(format!("{BACKUP_PREFIX}20240102T000000.000000Z"));
        std::fs::write(&older, b"old").unwrap();
        std::fs::write(&newer, b"newer").unwrap();
        let record = dir.join(hold_name(older.file_name().unwrap().to_str().unwrap()).unwrap());
        std::fs::write(&record, b"").unwrap();

        retain_copies(&db, NonZeroUsize::new(2).unwrap()).unwrap();

        assert!(
            older.exists(),
            "two copies and a record are two copies, and the bound keeps them"
        );
        assert!(newer.exists(), "the newest copy is kept");
    }
}
