//! The published-copy and record registries.
//!
//! What this process published beside a cache, and the records that speak
//! for a published copy while its run is still between publishing it and
//! opening the folder's cache. The bound in [`super::retain`] and the open
//! in [`super`] read these registries; they hold no other state.

use anyhow::{Context, Result};
use std::collections::HashMap;
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use tracing::{trace, warn};

use super::{HOLD_PREFIX, TOOL_PREFIX, folder_of};

/// The copies this process published in one folder.
///
/// The bound must not take back a copy the run made: that run is the one
/// reporting the copy, and a bound that removed it would leave the run
/// reporting a backup that is not on disk.
///
/// The two lists are the two halves of that sentence. A copy is **pending**
/// from the moment it is published until the folder's cache is opened: the
/// copies waiting when the cache opens are the copies the opening run
/// spares. They are **spared** from then on, and the bounds that run makes
/// spare them.
///
/// A copy an earlier run in this process published is neither — unless it is
/// still waiting. A run that published a copy and never opened the folder's
/// cache leaves it pending, and the next run to open that folder adopts it
/// and spares it: an older copy kept in place of a newer one, for one bound
/// cycle, and reachable only when two runs share a process.
#[derive(Default)]
struct FolderCopies {
    /// Published since the folder's cache was last opened: waiting for an
    /// open.
    pending: Vec<PathBuf>,
    /// The copies a bound for this folder spares.
    ///
    /// They are the copies the run that opened the folder's cache
    /// published. A run whose open did not happen spares the copies that are
    /// waiting instead — its own are among them, and it cannot tell them
    /// from an earlier run's in the same process — and leaves them waiting.
    spared: Vec<PathBuf>,
}

/// The copies this process published, by the folder they sit in.
///
/// The registry is keyed by the folder, because the copies are made in more
/// than one place — the command layer copies a cache aside before it opens
/// one, and an open can copy one aside itself — and a bound for one folder
/// has to know about both of them without disturbing another folder's.
///
/// **A bound does not consume an entry.** The copy a run published is the copy
/// that run reports, so every bound that run makes for that list spares it,
/// and not only the first one: a bound that took the entry would leave the
/// next bound free to take the copy the run is still about to report. An
/// entry is forgotten when the copy is gone, because there is nothing left to
/// spare.
///
/// The bound spares the copies the run that opened the folder's cache
/// published, and for each list the newest of them: a run publishes one copy
/// per list, so the newest is the copy that run reports. A copy an earlier
/// run in this process published is not among them — it is an ordinary copy
/// again — and nothing in the registry speaks for it. A run whose open did
/// not happen spares the copies that are waiting instead, and leaves them
/// waiting.
///
/// **The boundary is the open, and the registry is process-wide.** The copies
/// waiting for an open are the ones the next open adopts, whoever published
/// them: a run that publishes a copy and never opens the folder's cache
/// leaves it waiting, and the run that opens the folder next adopts it and
/// spares it — an older copy kept in place of a newer one for one bound
/// cycle. The command line runs one command per process and the registry
/// lives in the process, so there the copies waiting are the previous
/// process's, and they are ordinary copies again by the time the next run
/// looks.
///
/// Potential flake under plain `cargo test`: the registry is per *binary*, not
/// per test, so sibling tests that publish and open the same path can adopt each
/// other's pending copies. Fixture paths are unique per test, so no case does
/// today and no reproduction was found; a future test that reuses a path across
/// cases should reset the registry or use a fresh tree.
fn published_registry() -> &'static Mutex<HashMap<PathBuf, FolderCopies>> {
    static PUBLISHED: OnceLock<Mutex<HashMap<PathBuf, FolderCopies>>> = OnceLock::new();
    PUBLISHED.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Record a published copy, so that the run that published it spares it.
///
/// The copy is **pending**: it belongs to the run that opens the folder's
/// cache next, and it becomes that run's copy when the cache is opened. That
/// run is usually the run that published it; a run that publishes and never
/// opens leaves the copy waiting, and the next run to open the folder adopts
/// it.
pub(super) fn remember_published(path: &Path) {
    let mut published = published_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let copies = published.entry(folder_of(path).to_path_buf()).or_default();
    copies.pending.retain(|p| p != path);
    copies.pending.push(path.to_path_buf());
}

/// The copies a bound for this folder spares.
///
/// The entries are read and not taken: a bound spares the copy the run
/// published, and a later bound for the same folder spares it too. An entry
/// whose copy is gone is forgotten — there is nothing left to spare.
pub(super) fn published_under(folder: &Path) -> Vec<PathBuf> {
    let mut published = published_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(copies) = published.get_mut(folder) else {
        return Vec::new();
    };
    copies.spared.retain(|p| p.exists());
    copies.pending.retain(|p| p.exists());
    let spared = copies.spared.clone();
    if spared.is_empty() && copies.pending.is_empty() {
        published.remove(folder);
    }
    spared
}

/// The run that opens this folder's cache adopts the copies waiting for it.
///
/// The copies published since the folder's cache was last opened are the
/// ones its bound spares. They are usually this run's own: it published them
/// before it opened the cache. A run that published a copy and never opened
/// the folder's cache leaves it waiting, and this run adopts it — an older
/// copy kept in place of a newer one, for one bound cycle. The copies an
/// earlier run in this process published are ordinary copies again: sparing
/// one of them would keep an older copy in place of a newer one.
///
/// A run whose open **failed** is not that run: it does not adopt them, and
/// they keep waiting (see [`begin_after_a_failed_open`]).
///
/// **A bound does not consume the entries.** The copy a run published is the
/// copy that run reports, so every bound that run makes for that list spares
/// it, and not only the first one: a bound that took the entry would leave
/// the next bound free to take the copy the run is still about to report.
pub(super) fn begin_run(folder: &Path) {
    let mut published = published_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(copies) = published.get_mut(folder) else {
        return;
    };
    copies.spared = std::mem::take(&mut copies.pending);
}

/// A run whose open did not happen bounds the folder, and its bound spares
/// the copies that are waiting for an open.
///
/// The open is the boundary, and a run whose open failed did not cross it:
/// the copies waiting for an open keep waiting, and the next run that opens
/// this folder's cache adopts them.
///
/// The bound this run makes spares them all the same. The waiting list
/// holds the copies this process published since the folder's cache was
/// last opened, and this run cannot tell its own from an earlier run's in
/// the same process — so it spares them all. The ones that are its own are
/// the ones it is about to report, and the ones that are not are spared at
/// the price of the folder holding more copies than its bound for a cycle.
///
/// The copies of the run that last opened the folder's cache are ordinary
/// again: that run is an earlier run in this process, and sparing its copy
/// would keep an older copy in place of a newer one.
pub(super) fn begin_after_a_failed_open(folder: &Path) {
    let mut published = published_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(copies) = published.get_mut(folder) else {
        return;
    };
    copies.spared = copies.pending.clone();
}

/// The record that says a published copy is in use, and the lock that says the
/// run holding it is still in the gap between publishing the copy and
/// opening the folder's cache.
///
/// The **handle** is the record's life: the OS lock on it is what a bound
/// tests, and the handle has to stay open for the lock to be held. Dropping
/// it releases the lock — which is what happens when the process ends, and
/// what happens when the process is killed.
pub(crate) struct Hold {
    path: PathBuf,
    file: File,
}

impl Drop for Hold {
    fn drop(&mut self) {
        // The OS handle is the exclusion; releasing it lets the next run in.
        // The file is not removed here: a caller that gives the record up
        // removes it while the lock is still held, and a record that outlives
        // its holder says nothing and is reclaimed by the next bound.
        let _ = self.file.unlock();
    }
}

/// The records this process is holding, one per published copy.
///
/// A record is held from the moment the copy is published until the run
/// opens the folder's cache: that is the gap in which another run's bound
/// could take the copy, and it is over the moment the run holds the cache's
/// own exclusive lock.
///
/// The records are process-wide because the copies are made in more than one
/// place — the command layer copies a cache aside before it opens one, and an
/// open can copy one aside itself — and the open has to know about both.
fn hold_registry() -> &'static Mutex<Vec<Hold>> {
    static HOLDS: OnceLock<Mutex<Vec<Hold>>> = OnceLock::new();
    HOLDS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Keep a record until the folder's cache is open.
///
/// A copy published without a record has nothing to keep.
pub(super) fn keep_hold(hold: Option<Hold>) {
    let Some(hold) = hold else {
        return;
    };
    hold_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(hold);
}

/// Release the records of the copies published beside `parent`.
///
/// The run has opened the folder's cache, so it holds the cache's own
/// exclusive lock, and no other run is in its run phase for the folder: from
/// here on the lock is what keeps another run's bound off the copy, and the
/// record has nothing left to say.
///
/// The record's file goes with it. The removal happens while the lock is
/// still held, so no other run can have taken the record over in the
/// meantime, and the copy is left with the protection that now covers it.
pub(super) fn release_holds_under(parent: &Path) {
    let mut holds = hold_registry().lock().unwrap_or_else(|e| e.into_inner());
    let mut released = Vec::new();
    let mut kept = Vec::with_capacity(holds.len());
    for hold in holds.drain(..) {
        if hold.path.parent() == Some(parent) {
            released.push(hold);
        } else {
            kept.push(hold);
        }
    }
    *holds = kept;
    drop(holds);
    // The file goes while the lock is still held: a run that took the record
    // over in the meantime would be holding the lock, and the record would
    // not be ours to remove.
    for hold in &released {
        let _ = std::fs::remove_file(&hold.path);
    }
    drop(released);
}

/// Give a record up: the copy was not published, so nothing is using it.
///
/// The file goes before the handle does. While the lock is held no other run
/// can take the record over, so the removal is unambiguously ours.
///
/// A copy published without a record has nothing to give up.
pub(super) fn discard_hold(hold: Option<Hold>) {
    let Some(hold) = hold else {
        return;
    };
    let _ = std::fs::remove_file(&hold.path);
    drop(hold);
}

/// The name of the record that speaks for a published copy.
///
/// The record is named after the copy: the copy's own name with the tool's
/// prefix (`girpr-cache-`) replaced by the record's (`girpr-cache-hold-`). A
/// `girpr-cache-backup-<ts>` copy is therefore spoken for by a
/// `girpr-cache-hold-backup-<ts>` record, and the two lists keep their own
/// records: a `girpr-cache-old-<ts>` snapshot by a `girpr-cache-hold-old-<ts>`
/// one. The name never carries a prefix of its own, so a record is not one of
/// the copies a bound ranges over.
pub(super) fn hold_name(copy_name: &str) -> Option<String> {
    copy_name
        .strip_prefix(TOOL_PREFIX)
        .map(|tail| format!("{HOLD_PREFIX}{tail}"))
}

/// The record that speaks for a published copy, if it has one.
fn record_path(parent: &Path, copy_name: &str) -> Option<PathBuf> {
    hold_name(copy_name).map(|name| parent.join(name))
}

/// How many times a record is taken before the copy is published without one.
///
/// The retry is for the one race there is: a bound that meets a record between
/// its creation and its lock may reclaim it, and the record is then created
/// again. The number is a floor on a pathological folder, not a number
/// anything is expected to reach.
const HOLD_ATTEMPTS: u32 = 3;

/// What taking the record that speaks for a copy about to be published says.
///
/// The three answers are three different things, and the publisher reads each
/// of them differently: one is a mark it holds, one is a name that is not
/// its own, and one is a mark this filesystem cannot make at all.
pub(crate) enum Claim {
    /// The record is ours and locked: the copy is marked in use, and the lock
    /// is held until the run opens the folder's cache.
    Ours(Hold),
    /// Another live run holds the record: the name is that run's, and the
    /// next name is ours to try.
    Taken,
    /// The filesystem cannot lock a file: there is no record to keep, and the
    /// copy is published without one.
    Unusable,
}

/// Take the record that speaks for a copy about to be published.
///
/// The record is created and locked **before** the copy's published name
/// appears, so a published name does not appear without one beside it: the
/// two are published together, in that order.
///
/// The lock is what makes the record live. The OS releases it when the
/// holding process ends — and it releases it when the process is killed, so a
/// record left behind by a dead run is stale rather than a claim that never
/// expires. There is no age and no lease in it: either a run holds the
/// record or it does not. The record is an empty file, because the lock is
/// what a bound reads and there is nothing else for it to say.
///
/// A filesystem that cannot lock a file has no records to speak: the copy is
/// published without one, which is what it was published as before a record
/// existed, and the run does not fail over a mark it cannot make.
pub(super) fn take_hold(parent: &Path, copy_name: &str) -> Result<Claim> {
    let Some(path) = record_path(parent, copy_name) else {
        return Ok(Claim::Unusable);
    };
    for _ in 1..=HOLD_ATTEMPTS {
        // Create the record, or open the one that is already there.
        let (file, created) = match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => (file, true),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                match OpenOptions::new().read(true).write(true).open(&path) {
                    Ok(file) => (file, false),
                    // The record was reclaimed between the two opens: it is
                    // made again from scratch.
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(e) => {
                        return Err(e).with_context(|| format!("open record {}", path.display()));
                    }
                }
            }
            Err(e) => {
                return Err(e).with_context(|| format!("create record {}", path.display()));
            }
        };
        // The lock is the record: it is taken for as long as the copy is in
        // use, and the OS takes it back when the holder is gone. It is taken
        // once, here, on the handle that will keep it.
        match lock_record(&file) {
            Ok(()) => {
                // The record must still be at its path: a bound that met it
                // between the create and the lock may have reclaimed it, and a
                // record that is not at its path says nothing to a bound.
                if path.symlink_metadata().is_err() {
                    continue;
                }
                return Ok(Claim::Ours(Hold { path, file }));
            }
            Err(TryLockError::WouldBlock) => {
                // A live run holds this record: the copy is that run's.
                return Ok(Claim::Taken);
            }
            Err(TryLockError::Error(e)) => {
                warn!(
                    path = %path.display(),
                    error = %e,
                    "cannot lock the record of a copy; the copy is published without one"
                );
                // A record this run made goes with the decision: nobody holds
                // it, and a record nobody holds *and nobody can lock* reads as
                // "a live run holds it" to a bound, which would spare the copy
                // for good. One this run did not make is left alone: it is
                // not ours to remove, and the name is not ours to publish
                // under.
                if created {
                    let _ = std::fs::remove_file(&path);
                    return Ok(Claim::Unusable);
                }
                return Ok(Claim::Taken);
            }
        }
    }
    // The record would not stay put: it was taken away between the create and
    // the lock, again and again. A mark that will not stay put is not a mark,
    // so the copy is published without one rather than not published at all.
    Ok(Claim::Unusable)
}

/// Take an exclusive lock on a record, if the filesystem can lock a file.
///
/// A filesystem that cannot lock one is a filesystem whose records cannot say
/// anything: the publisher publishes the copy without a record rather than
/// failing the run, and a bound reads such a record as saying nothing at
/// all.
fn lock_record(file: &File) -> std::result::Result<(), TryLockError> {
    #[cfg(test)]
    if LOCKING_UNAVAILABLE.with(|f| f.get()) {
        return Err(TryLockError::Error(std::io::Error::other(
            "this filesystem cannot lock a file",
        )));
    }
    file.try_lock()
}

// The test-only switch that makes taking a record's lock fail.
//
// A filesystem that cannot lock a file is not something a test can make, so
// the failure is injected here: with the switch on, a record's lock fails the
// way it fails on such a filesystem — for the publisher and for the bound
// alike, because both read the same lock.
#[cfg(test)]
std::thread_local! {
    pub(super) static LOCKING_UNAVAILABLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What a published copy's record says about it.
pub(super) enum Record {
    /// Nothing says the copy is in use: there is no record, or the record
    /// cannot be read or cannot be locked — and either of those says
    /// nothing at all.
    Unmarked,
    /// A live run holds the record: the copy is that run's to keep.
    InUse,
    /// The record is stale — the run that made it is gone. The lock is held
    /// here, so the record can be reclaimed with the copy it spoke for.
    Stale { path: PathBuf, _file: File },
}

/// What a copy's record says, and whether the bound may take the copy.
///
/// A record a live run holds spares the copy. A stale record says nothing, so
/// the copy is the bound's to take like any other, and the record is
/// reclaimed with it.
///
/// A record that cannot be read or cannot be locked says nothing as well, so
/// it does not spare the copy either: nobody can be holding a lock on a file
/// the filesystem cannot lock, and a record that cannot be read cannot be the
/// record of a live run. Such a record is left where it is — a bound that
/// cannot judge a record cannot claim it either — but it does not stop the
/// bound, so the copy it spoke for is an ordinary copy again.
pub(super) fn record_state(parent: &Path, copy_name: &str) -> Result<Record> {
    let Some(path) = record_path(parent, copy_name) else {
        return Ok(Record::Unmarked);
    };
    match take_the_lock(&path) {
        RecordLock::Stale(file) => Ok(Record::Stale { path, _file: file }),
        RecordLock::Held => {
            trace!(path = %path.display(), "a copy's record is held; the copy is spared");
            Ok(Record::InUse)
        }
        RecordLock::Unreadable | RecordLock::Untestable => Ok(Record::Unmarked),
    }
}

/// What a record's lock says.
enum RecordLock {
    /// The lock was taken: nobody holds the record, so it is stale.
    Stale(File),
    /// A live run holds the record.
    Held,
    /// The record cannot be read.
    Unreadable,
    /// The lock cannot be tested: the filesystem cannot lock a file.
    Untestable,
}

/// Take the lock on a record, if it can be taken.
///
/// The answers are told apart because the bound reads them differently: a
/// record nobody holds is stale and the copy is the bound's to take, a record
/// a live run holds spares the copy, and a record that cannot be read or
/// whose lock cannot be tested says nothing at all — so it spares nothing
/// either.
///
/// The record is opened the way the run that holds it opens it, so a record
/// that cannot be opened that way is one no run could be holding.
fn take_the_lock(path: &Path) -> RecordLock {
    let file = match open_record(path) {
        Ok(file) => file,
        Err(e) => {
            trace!(path = %path.display(), error = %e, "a record cannot be read");
            return RecordLock::Unreadable;
        }
    };
    match lock_record(&file) {
        Ok(()) => RecordLock::Stale(file),
        Err(TryLockError::WouldBlock) => RecordLock::Held,
        Err(TryLockError::Error(e)) => {
            trace!(path = %path.display(), error = %e, "cannot test a record's lock");
            RecordLock::Untestable
        }
    }
}

/// Open a record, the way the run that holds it opens it.
///
/// The run that publishes a copy opens its record for reading and writing,
/// so a record that cannot be opened that way is one no run is holding.
fn open_record(path: &Path) -> std::io::Result<File> {
    match OpenOptions::new().read(true).write(true).open(path) {
        Ok(file) => Ok(file),
        Err(e) => match File::open(path) {
            Ok(file) => Ok(file),
            Err(_) => Err(e),
        },
    }
}

/// Reclaim the records that no live run is holding.
///
/// A record whose run has ended says nothing: the copy it spoke for is an
/// ordinary copy again, and the record is tool state with no business sitting
/// in the folder. The lock is what tells the two apart, so a record a live run
/// holds is left alone.
///
/// The removal happens while the lock is held, so a run that took the record
/// over in the meantime — which it can only do once the lock is free — is not
/// left holding a record that is no longer there.
pub(super) fn reclaim_records(folder: &[(std::ffi::OsString, PathBuf)]) -> Result<()> {
    for (name, path) in folder {
        if !name.to_string_lossy().starts_with(HOLD_PREFIX) {
            continue;
        }
        // Only a record whose lock can be taken is reclaimed: that is the
        // one that says its run is gone. A record that cannot be read or
        // whose lock cannot be tested says nothing, and a bound that cannot
        // judge it does not own it.
        if let RecordLock::Stale(file) = take_the_lock(path) {
            let _ = std::fs::remove_file(path);
            drop(file);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{BACKUP_PREFIX, CacheOpen, HOLD_PREFIX, backup_db, open_db};
    use super::*;

    /// The published-copy registry is keyed by folder: a copy published in
    /// one folder is adopted only by an open of that folder, never by an
    /// open of a sibling folder.
    ///
    /// The registry is process-wide, so this keying is the whole of what
    /// keeps concurrent tests (or concurrent runs in one process) from
    /// adopting each other's pending copies: fixture folders are unique per
    /// test, and this case pins that the uniqueness is load-bearing by
    /// showing the two folders' entries stay apart in one process.
    #[test]
    fn published_copies_are_keyed_by_folder_not_adopted_across_folders() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "published_keyed");
        let a = t.subdir("a");
        let b = t.subdir("b");
        let copy_a = a.join(format!("{BACKUP_PREFIX}1"));
        std::fs::write(&copy_a, b"folder a's copy").unwrap();

        remember_published(&copy_a);

        // Opening folder b adopts nothing of folder a's.
        begin_run(&b);
        assert!(
            published_under(&b).is_empty(),
            "folder b must not adopt folder a's published copy"
        );

        // Opening folder a adopts exactly its own copy.
        begin_run(&a);
        assert_eq!(
            published_under(&a),
            vec![copy_a.clone()],
            "folder a's open spares the copy folder a published"
        );

        // Drain the registry entry so no other case in this binary inherits it.
        std::fs::remove_file(&copy_a).unwrap();
        assert!(
            published_under(&a).is_empty(),
            "a copy that is gone is forgotten"
        );
    }

    /// A published copy carries a record of its own, and the record is held.
    ///
    /// The record says the copy is in use by the run that published it, and
    /// the lock on it is what says that run is still alive: while the run
    /// holds it, no other handle can take it.
    #[test]
    fn a_published_copy_carries_a_record_of_its_own() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "record");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        std::fs::write(&db, b"the cache bytes").unwrap();

        let published = backup_db(&db).unwrap().expect("the cache was copied aside");

        let record = dir.join(
            hold_name(published.file_name().unwrap().to_str().unwrap())
                .expect("the record is named after the copy"),
        );
        assert!(
            record.exists(),
            "a published copy is published with a record of its own"
        );
        let other = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&record)
            .expect("the record can be opened");
        assert!(
            other.try_lock().is_err(),
            "the record is held by the run that published the copy"
        );
    }

    /// A record is a lock and nothing else.
    ///
    /// The record carries no body: the lock on it is the whole of what it
    /// says, and a pid or a clock would say nothing a bound could act on. A
    /// run that holds the record is alive whatever it wrote down, and a run
    /// that is gone cannot be asked about it.
    #[test]
    fn a_record_carries_nothing_but_its_lock() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "record_body");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        std::fs::write(&db, b"the cache bytes").unwrap();

        let published = backup_db(&db).unwrap().expect("the cache was copied aside");

        let record = dir.join(
            hold_name(published.file_name().unwrap().to_str().unwrap())
                .expect("the record is named after the copy"),
        );
        assert_eq!(
            std::fs::metadata(&record).unwrap().len(),
            0,
            "the record says nothing but its lock"
        );
    }

    /// Two runs publishing at once each end up with a copy and a record.
    ///
    /// The record is taken before the name is claimed, so the two runs cannot
    /// land on one name: the second run finds the first run's record held and
    /// moves on to the next name.
    #[test]
    fn concurrent_publishes_get_copies_and_records_of_their_own() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "publish_race");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        std::fs::write(&db, b"the cache bytes").unwrap();

        let handles: Vec<_> = (0..4)
            .map(|_| {
                let db = db.clone();
                std::thread::spawn(move || backup_db(&db).unwrap())
            })
            .collect();
        let published: Vec<PathBuf> = handles
            .into_iter()
            .map(|h| h.join().unwrap().expect("the cache was copied aside"))
            .collect();

        let names: std::collections::HashSet<&PathBuf> = published.iter().collect();
        assert_eq!(
            names.len(),
            published.len(),
            "every run published under a name of its own"
        );
        for copy in &published {
            let record = dir.join(hold_name(copy.file_name().unwrap().to_str().unwrap()).unwrap());
            assert!(
                record.exists(),
                "every published copy carries a record of its own"
            );
        }
    }

    /// The record is released once the run holds the cache's sidecar lock.
    ///
    /// From then on the cache's lock is what keeps another run's bound off
    /// the copy: no other run is in its run phase for a folder whose cache is
    /// open. The record has nothing left to say, and it goes.
    #[test]
    fn the_record_is_released_once_the_cache_is_open() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "release");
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

        let published = backup_db(&db).unwrap().expect("the cache was copied aside");
        let record = dir.join(
            hold_name(published.file_name().unwrap().to_str().unwrap())
                .expect("the record is named after the copy"),
        );
        assert!(
            record.exists(),
            "the copy is published with a record of its own"
        );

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

        assert!(
            !record.exists(),
            "the record is released once the cache's lock is held"
        );
        assert!(
            published.exists(),
            "and the copy is left with the lock's protection"
        );
    }

    /// A filesystem that cannot lock a file still gets the copy published.
    ///
    /// The record is what says a published copy is in use, and a filesystem
    /// that cannot lock one cannot say it. The copy is published without a
    /// record rather than not published at all, and the record the attempt
    /// made goes with it: a record nobody holds and nobody can lock reads as
    /// "a live run holds it" to a bound, which would spare the copy for good.
    #[test]
    fn a_copy_is_published_on_a_filesystem_that_cannot_lock_a_record() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "nolock");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        std::fs::write(&db, b"the cache bytes").unwrap();

        LOCKING_UNAVAILABLE.with(|f| f.set(true));
        let published = backup_db(&db).unwrap().expect("the cache was copied aside");
        LOCKING_UNAVAILABLE.with(|f| f.set(false));

        assert!(
            published.exists(),
            "the copy is published even though it cannot be marked"
        );
        let name = published.file_name().unwrap().to_string_lossy().to_string();
        assert!(
            !name.ends_with("_2"),
            "and the publish did not walk the names looking for one it could lock"
        );
        let records: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(HOLD_PREFIX))
            .collect();
        assert!(
            records.is_empty(),
            "and no record is left behind to spare the copy for good"
        );
    }
}
