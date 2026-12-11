//! Opening a cache: [`open_db`], the backups and snapshots, and the version gate.
//!
//! Everything here is a decision about **the file as a whole** — whether it
//! exists, what version it is, whether it is copied aside first, how many
//! copies of it are kept beside it — rather than about any one row. That is
//! why [`CacheOpen`] is its own enum here rather than a parameter threaded
//! through [`CacheDb`]'s methods.
//!
//! ## A copy is published, not written in place
//!
//! A copy is written under a **working name** and is **published** under a
//! name of the bounded lists only once it is complete. The publish puts the
//! whole copy under its name — a file copy is linked into place — so a name
//! of a list never holds half a copy, and a copy that is still being made is
//! not a member of any list — which is what makes the bound safe to apply at
//! any moment: it can only ever select a copy that is whole.
//!
//! A copy that cannot be linked into place — a file copy on a filesystem
//! that cannot link one — is renamed onto a name it claims first, and the
//! name is briefly an empty file until the rename lands. The claim is what
//! keeps two runs off one name, and a bound cannot tell a claim from a
//! published copy, so the publish checks that the name still holds *its own*
//! claim before the copy lands on it and fails loudly when it does not: the
//! claim can have been taken away and the name taken by another run, and
//! landing the copy on it would publish it over that run's copy.
//!
//! **The check and the rename are two calls.** No portable rename is
//! conditional on the name holding this run's claim, so the gap between them
//! is one syscall wide and cannot be closed: a claim taken away in that gap
//! is still landed on. The gap is only reachable on a filesystem that can
//! neither link nor lock a file — with a link the publish is atomic and
//! needs no claim, and with a lock the record below keeps a bound off the
//! claim until the run opens the folder's cache.
//!
//! **The drop is retried, and a lasting failure renames the claim aside.**
//! A removal that fails transiently is tried again a few times; a removal
//! that still fails renames the claim under the working prefix instead, so
//! the empty leftover is never counted as a published copy and is never
//! the one a bound keeps in place of a whole copy. Only a claim that can
//! neither be removed nor renamed aside is left under a published prefix,
//! and that leftover is logged: the publish itself has already failed
//! loudly by then, so the warning is what stops the leftover name from
//! being a silent one.
//!
//! **The ask and the removal are two calls as well**, and there is no
//! portable call that removes a claim by what it is rather than by what it
//! is called, so that gap cannot be closed either.
//!
//! The working name is scratch: it goes once the copy is published. A
//! removal that fails leaves it behind and the run warns about it — the copy
//! is published and whole either way, so the run does not fail over the
//! leftover.
//!
//! "Finished" and "in flight" are told apart by the name, and the name is
//! the only thing the bound reads to make that distinction.
//!
//! ## A published copy carries a record of its own
//!
//! A copy is published **before** the run opens the folder's cache, and that
//! gap is where a copy can be lost. The run that published it has not taken
//! the cache's own exclusive lock yet, so another run can be in its run phase
//! for the folder — and its bound can take the copy away from the run that is
//! about to report it.
//!
//! So a copy is published together with a **record**: a file of its own,
//! named after the copy, which the publishing run holds an exclusive OS lock
//! on until it opens the folder's cache. The lock is what says the run is
//! still in the gap, and the OS releases it when the process ends and when
//! the process is *killed*, so a record left behind by a dead run is stale
//! rather than a claim that never expires. There is no age and no lease in
//! it: either a run holds the record or it does not. The record is an empty
//! file, because the lock on it is the whole of what it says — there is
//! nothing in it to read, and nothing in it that could go stale.
//!
//! Once the run holds the cache's sidecar lock, that lock is the protection: no
//! other run is in its run phase for the folder, so no other run's bound can
//! take the copy. The record has done its work, and it is released.
//!
//! A filesystem that cannot lock a file has no records to speak: the copy is
//! published without one, as it was published before a record existed, and the
//! run does not fail over a mark it cannot make.
//!
//! ## The bound takes the oldest copies it may take
//!
//! The bound keeps a folder from accumulating copies: it removes the oldest
//! ones until the folder holds the number the user asked for. It removes the
//! **oldest copies it may remove** — a copy a live run is still using, and
//! the copy the run itself made, are left alone — and neither of those spends
//! the removal budget. The walk goes on to the next copy in age order, and
//! that copy may be one of the newest ones, so the bound can take a copy that
//! is among the newest it keeps and leave an older copy in its place: the
//! copies a folder keeps are not necessarily its newest. The folder ends
//! within its bound only while there are enough copies the bound may remove
//! to make the count up.
//!
//! ## A run that opens the cache adopts the copies that were waiting
//!
//! A copy is published before the run opens the folder's cache, so the
//! copies a run published are the ones it is about to report, and the bound
//! spares them. A run that publishes a copy and never opens the folder's
//! cache leaves that copy waiting: the next run that opens the folder adopts
//! it and spares it.
//!
//! **The open is the boundary.** A run whose open failed did not cross it:
//! the copies keep waiting, and the next run that opens the folder is the
//! one that adopts them. The bound that failed run makes spares them all
//! the same — the waiting list holds the copies this process published
//! since the folder's cache was last opened, and the run cannot tell its
//! own from an earlier run's in the same process — but it does not adopt
//! them.

use anyhow::{Context, Result, bail};
use redb::ReadableTable;
use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use tracing::{info, warn};

#[cfg(test)]
use crate::helpers;
use crate::helpers::ts_now;

use girpr_redb_batch::lock::{SidecarLock as TryLock, try_lock_sidecar};

use super::db::{CacheDb, ReadableDb, redb_builder};
use super::schema::{CACHE_VERSION, FileRec, Meta, PREVIOUS_READABLE_VERSION};
use super::wire::decode_meta;
use super::{META_KEY, META_TBL};

// The copy/flush/publish mechanics now live in `backup`. They are re-exported
// here so the rest of this module — and its tests, which pin the names the
// protocol publishes under — keep speaking in the same vocabulary.
pub(super) use super::backup::copy_aside;

#[cfg(test)]
pub(super) use super::backup::{
    CLAIM_ASIDE_UNAVAILABLE, CLAIM_REMOVAL_UNAVAILABLE, LINKING_UNAVAILABLE, NameClaim,
    REMOVAL_UNAVAILABLE, RENAME_UNAVAILABLE, WORK_PREFIX, arm_publish_gate, candidate_name,
    claim_sibling, drop_the_claim, publish_gate,
};

mod registries;
mod retain;

pub(super) use registries::{Claim, Hold};
use registries::{
    begin_after_a_failed_open, begin_run, discard_hold, keep_hold, release_holds_under,
    remember_published, take_hold,
};
use retain::retain_copies;

/// The cross-process half of a publish, seen by the filesystem mechanics
/// through this narrow interface.
///
/// A record is taken before a published name is claimed, kept while the copy
/// is in use, and given up when the copy did not land. All of that — the
/// records, their OS locks and the process-wide registries they protect —
/// stays here in `open`, beside the rest of the protocol. The publisher only
/// ever sees the opaque [`Claim`] and [`Hold`] values handed across this
/// trait; it never reaches into a registry itself.
pub(super) trait PublishHooks {
    /// Take the record that speaks for `copy_name`, if this filesystem can.
    fn take_record(&self, parent: &Path, copy_name: &str) -> Result<Claim>;
    /// Keep the record until the folder's cache is opened.
    fn keep_record(&self, record: Option<Hold>);
    /// Give the record up: the copy did not land.
    fn discard_record(&self, record: Option<Hold>);
    /// Remember the published copy so this run's bound spares it.
    fn remember(&self, path: &Path);
}

/// The production [`PublishHooks`]: a zero-sized handle for the process-wide
/// record and published registries in [`registries`].
pub(super) struct CacheHooks;

impl PublishHooks for CacheHooks {
    fn take_record(&self, parent: &Path, copy_name: &str) -> Result<Claim> {
        take_hold(parent, copy_name)
    }
    fn keep_record(&self, record: Option<Hold>) {
        keep_hold(record)
    }
    fn discard_record(&self, record: Option<Hold>) {
        discard_hold(record)
    }
    fn remember(&self, path: &Path) {
        remember_published(path)
    }
}

/// The prefix of the copies the tool keeps beside a cache.
///
/// Every sibling carrying this prefix is one of the tool's own, so a bound
/// over them is the tool's business and never the user's files'.
const BACKUP_PREFIX: &str = "girpr-cache-backup-";

/// The prefix of the pre-sync snapshots the tool keeps beside a cache.
const OLD_PREFIX: &str = "girpr-cache-old-";

/// The prefix every name of the tool's own state carries.
///
/// The live cache, its copies, its snapshots and its records all start with
/// `girpr-cache`, which is what keeps them out of a mirror.
const TOOL_PREFIX: &str = "girpr-cache-";

/// The prefix of the record that says a published copy is still in use.
///
/// A record is a file of its own beside the copy it speaks for, and the run
/// that published the copy holds an exclusive OS lock on it until the run
/// opens the folder's cache. The lock is the whole of the record's meaning:
/// the OS releases it when the process ends and when the process is killed,
/// so a record left behind by a dead run is stale rather than a claim that
/// never expires.
///
/// The record is empty. There is no body to it — no pid, no clock — because
/// the lock is what a bound reads, and a body would say nothing that could
/// be acted on: a run that holds the record is alive whatever it wrote down,
/// and a run that is gone cannot be asked about it.
///
/// The name is in the tool's own namespace, so a record is tool state and is
/// never mirrored as content.
const HOLD_PREFIX: &str = "girpr-cache-hold-";

/// How a cache file should be opened.
///
/// A read/write open is a *participant* in the run: it may create the file,
/// back it up, and rewrite `meta`. A read-only open is an *observer*: it
/// requires the file to already be a valid readable-version cache and never
/// opens it for writing, so the file comes out byte-identical.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheOpen {
    /// Create if missing, and optionally back up and/or rebuild first.
    ///
    /// `ignore_cache` backs up (when `backup_first`) and deletes the file so it
    /// is rebuilt from scratch. `backup_first` copies it aside to
    /// `girpr-cache-backup-<ts>` before opening, and `retain` says how many
    /// siblings of each prefix are kept beside it — `None` keeps them all.
    ///
    /// The bound is about the **folder**, not about this open: it is applied
    /// whether or not a copy was made, so a folder with no cache and an open
    /// that copies nothing aside are bounded just the same. It is applied
    /// once the cache is open, so it runs under the cache's sidecar lock.
    ReadWrite {
        ignore_cache: bool,
        backup_first: bool,
        /// How many siblings of each prefix to keep beside the cache.
        retain: Option<NonZeroUsize>,
    },
    /// Open the existing file for reading only: no create-if-missing, no
    /// backup, no `meta` rewrite.
    ///
    /// A read/write open silently rewrites `meta` when the recorded
    /// `case_sensitive` flag disagrees with the mode the run is in. That flag is
    /// documented as informational, so a read-only open cannot act on the
    /// disagreement — it warns and moves on rather than refusing a cache that
    /// is perfectly usable.
    ReadOnly,
}

/// Open (creating if needed) the cache at `db_path`.
///
/// `ignore_cache` backs up (when `backup_first`) and deletes the cache to
/// force a rebuild. A corrupt cache is a hard error; the message points at
/// `--ignore-cache`.
///
/// A read/write open applies the **bound** it was given to the folder the
/// cache lives in: the oldest siblings of each prefix are removed until the
/// folder holds `retain` of them, and so is any copy a live run is still
/// using — so the folder can hold more than `retain` while one is, and the
/// copy the bound takes in its place can be one of the newest. The bound is
/// about the folder rather than about the copy this open made, so it holds
/// for a folder whose cache is absent and for an open that copies nothing
/// aside — the copies already sitting beside a folder are the ones the bound
/// is about.
///
/// The bound runs **after** the cache is open, and the open holds the cache's
/// sidecar lock until the run is done with it. That is what makes
/// the bound safe against another run: while one run holds that lock, no
/// other run is in its run phase for the folder, so the copies another run
/// made and is still using are not the ones the bound can take away. The
/// bound is applied under a lock the tool already holds, rather than under a
/// lock of its own that a filesystem might not support.
///
/// A cache that does **not** open is bounded as well, under the sidecar the
/// open took before trying: a corrupt cache the open refuses must not leave
/// the copies beside it to accumulate until `--ignore-cache` rebuilds the
/// cache. The sidecar is independent of what the cache file can be opened
/// for, so a cache that is not writable is locked too; only a filesystem that
/// cannot lock a file at all has no lock to take.
///
/// That bound spares the copies that are waiting for an open — its own are
/// among them, and it cannot tell them from an earlier run's in the same
/// process, so it spares them all — but the run does not **adopt** them: the
/// open is the boundary, and an open that failed did not cross it, so the next
/// run that opens this folder's cache is the one that adopts them.
///
/// A copy is published **before** that lock is taken, so there is a gap in
/// which the lock does not yet speak for it: another run can be in its run
/// phase for the folder then, and its bound can take the copy away from the
/// run that is about to report it. A published copy therefore carries a
/// **record** of its own — a file the publishing run holds an OS lock on
/// until it opens this cache — and the open releases that record here, where
/// the cache's sidecar lock takes over the protection.
///
/// [`CacheOpen::ReadOnly`] inverts every side effect: the file must exist, is
/// never opened for writing, and is left byte-identical. It still validates the
/// schema version, because a cache this build cannot decode is useless
/// whatever the mode. A `case_sensitive` flag disagreeing with the run's mode
/// only warns — a read/write open would silently rewrite `meta` to match, and
/// that flag is informational (see [`Meta::case_sensitive`]).
#[tracing::instrument(skip_all, fields(db = %db_path.display(), mode = ?mode))]
pub fn open_db(db_path: &Path, case_sensitive: bool, mode: CacheOpen) -> Result<CacheDb> {
    match mode {
        CacheOpen::ReadWrite {
            ignore_cache,
            backup_first,
            retain,
        } => {
            // The sidecar is the run's marker for the folder. Take it before
            // touching the cache: a run that meets another holder is refused
            // at once here, rather than blocking inside redb's byte-range lock
            // (on Windows a whole-file holder covers redb's query byte).
            let lock = match try_lock_sidecar(db_path, false, true)
                .with_context(|| format!("take the lock of cache {}", db_path.display()))?
            {
                TryLock::Held(file) => Some(file),
                TryLock::Taken => bail!(
                    "cache {} is open by another run (its lock is held); \
                     is src or dst the same folder, or another girsync run active?",
                    db_path.display()
                ),
                // A creating acquire never answers Absent; if it somehow
                // did, there is no marker to hold, as with Unsupported.
                TryLock::Unsupported | TryLock::Absent => None,
            };
            if ignore_cache && db_path.exists() {
                if backup_first {
                    backup_db(db_path)?;
                }
                remove_cache_path(db_path)?;
                info!(path = %db_path.display(), "ignore-cache removed");
            } else if backup_first && db_path.exists() {
                backup_db(db_path)?;
            }
            let db = match CacheDb::open_file(db_path) {
                Ok(db) => db,
                Err(e) => {
                    // The cache did not open, so the bound below does not
                    // run — and a corrupt cache the open refuses would leave
                    // the copies beside it to accumulate until
                    // --ignore-cache rebuilt the cache. The folder is bounded
                    // here instead, under the sidecar this run already holds.
                    //
                    // The open is the boundary, and this one did not happen:
                    // the copies waiting for an open keep waiting, and the
                    // next run that opens this folder's cache adopts them.
                    // The bound below spares them all the same: the waiting
                    // list holds the copies this process published since the
                    // folder's cache was last opened, and this run cannot
                    // tell its own from an earlier run's in the same
                    // process, so it spares them all.
                    begin_after_a_failed_open(folder_of(db_path));
                    if let Some(keep) = retain
                        && let Err(bound) = retain_copies(db_path, keep)
                    {
                        warn!(
                            path = %db_path.display(),
                            error = %bound,
                            "the copies beside a cache that did not open could not be bounded"
                        );
                    }
                    drop(lock);
                    return Err(e);
                }
            };
            // The cache's own exclusive lock is now held, so no other run is
            // in its run phase for this folder: from here on, another run's
            // bound cannot take a copy this run published. The records that
            // covered the gap between publishing a copy and taking this lock
            // have done their work.
            let parent = folder_of(db_path);
            release_holds_under(parent);
            // The copies published since the last open of this folder's cache
            // are the ones this run published, and the ones the bound below
            // spares: a copy an earlier run in this process published is an
            // ordinary copy again.
            begin_run(parent);
            CacheDb::init_meta(&db, case_sensitive)?;
            // The bound, applied whether or not a copy was made: it is a
            // statement about the folder, not about this open.
            //
            // It runs here, after the open, and that is the point: the open
            // holds the cache's sidecar lock, so no other run is in
            // its run phase for this folder while the bound runs. A copy
            // another run is still using is therefore not one the bound can
            // take away, and a copy this run made is spared (see
            // [`retain_copies`]).
            if let Some(keep) = retain {
                retain_copies(db_path, keep)?;
            }
            // NOTE: case_sensitive is informational only. The cache stays usable
            // across modes: in insensitive mode a disk/cached casing difference is
            // fixed to the on-disk name (disk always governs), so the same record
            // remains valid for a later sensitive run. Only genuine conflicts
            // (two live/record paths differing only by case in insensitive mode)
            // abort, detected by the callers — never here.
            let mut cache = CacheDb::open_writable_locked(db, lock);
            cache.set_capture_path(db_path);
            Ok(cache)
        }
        CacheOpen::ReadOnly => {
            if !db_path.exists() {
                bail!("cache {} not found", db_path.display());
            }
            // An observer takes the sidecar shared: it coexists with other
            // readers but is refused while a writer holds the cache.
            let lock = match try_lock_sidecar(db_path, true, true)
                .with_context(|| format!("take the lock of cache {}", db_path.display()))?
            {
                TryLock::Held(file) => Some(file),
                TryLock::Taken => bail!(
                    "cache {} is open by another run (its lock is held)",
                    db_path.display()
                ),
                // A creating acquire never answers Absent; if it somehow
                // did, there is no marker to hold, as with Unsupported.
                TryLock::Unsupported | TryLock::Absent => None,
            };
            let db = open_read_only(db_path)?;
            let Some(meta) = read_meta(&db)? else {
                bail!(
                    "cache {} has no meta (corrupt? use --ignore-cache)",
                    db_path.display()
                );
            };
            require_supported_version(meta.version, db_path, "cache")?;
            if meta.case_sensitive != case_sensitive {
                // A read/write open would quietly rewrite meta to match. It is
                // documented as informational, so the disagreement is not a
                // reason to refuse a cache that reads fine.
                warn!(
                    path = %db_path.display(),
                    recorded = meta.case_sensitive,
                    requested = case_sensitive,
                    "cache case mode differs; read-only open leaves meta as recorded"
                );
            }
            let mut cache = CacheDb::open_read_only_locked(db, lock);
            cache.set_capture_path(db_path);
            Ok(cache)
        }
    }
}

/// Remove the cache file at `db_path`, if it is there.
///
/// A path that is already gone is not a failure: two runs bounding one
/// folder can pick the same sibling, and the second one to reach it finds
/// nothing there.
pub fn remove_cache_path(db_path: &Path) -> Result<()> {
    super::backup::remove_cache_path(db_path)
}

/// Copy an existing cache to `<parent>/girpr-cache-backup-<ts>`.
/// Returns the backup path, or `None` when there was nothing to copy.
///
/// The copy is **published**: it is written under a working name and
/// published under its own name once it is complete, so the name never holds
/// half a copy and no bound can select a copy that is still being made.
///
/// How many copies are kept beside the cache is the bound's business: the
/// bound is about the folder, so it is applied by the caller whether or not
/// this call made a copy.
#[tracing::instrument(skip_all, fields(db = %db_path.display()))]
pub fn backup_db(db_path: &Path) -> Result<Option<PathBuf>> {
    copy_aside(db_path, BACKUP_PREFIX, "backup", ts_now)
}

/// Copy an existing cache to `<parent>/girpr-cache-old-<ts>` to record the
/// pre-sync dst state. Returns the snapshot path, or `None` when absent.
///
/// The snapshot is published like a backup is: whole, or not at all.
///
/// The bound is applied here too, for the same reason: it is about the
/// folder, so the caller applies it whether or not this call made a copy.
#[tracing::instrument(skip_all, fields(db = %db_path.display()))]
pub fn snapshot_old(db_path: &Path) -> Result<Option<PathBuf>> {
    copy_aside(db_path, OLD_PREFIX, "snapshot-old", ts_now)
}

/// The folder a path of the tool's own state sits in.
///
/// A path with no directory part sits in the current directory, and that is
/// the folder the copies beside it are counted in.
pub(super) fn folder_of(path: &Path) -> &Path {
    path.parent().unwrap_or(Path::new("."))
}

/// Open an existing cache file for reading, without ever opening it for
/// writing.
///
/// `ReadOnlyDatabase` is the reason a read-only run can promise the file is
/// untouched: the backend has no write path at all, so there is nothing to
/// accidentally commit through, and open-time recovery cannot rewrite pages.
pub(super) fn open_read_only(db_path: &Path) -> Result<redb::ReadOnlyDatabase> {
    redb_builder().open_read_only(db_path).with_context(|| {
        format!(
            "open redb cache {} (corrupt? use --ignore-cache)",
            db_path.display()
        )
    })
}

/// The `meta` row's bytes, or `None` when the table or the key is absent.
///
/// Absence is reported rather than invented: a read-only open cannot create
/// the row a read/write open would, so the caller has to decide what a
/// meta-less cache means.
///
/// The bytes rather than a decoded row, because the two callers word a
/// corrupt row differently: an observer of a cache can only say it is
/// corrupt, while a read/write open can also say that `--ignore-cache`
/// rebuilds it. The decoding is therefore the caller's, and so is the
/// wording.
///
/// The row is read from a transaction the caller already holds, so a caller
/// that needs more than the row (the read/write open needs to know whether
/// the cache is whole as well) reads it from the same snapshot as the rest
/// of what it is checking.
pub(super) fn read_meta_bytes(txn: &redb::ReadTransaction) -> Result<Option<Vec<u8>>> {
    let tbl = match txn.open_table(META_TBL) {
        Ok(t) => t,
        Err(e) if is_table_missing(&e) => return Ok(None),
        Err(e) => bail!("open meta table: {e:#}"),
    };
    let g = tbl.get(META_KEY).context("read meta")?;
    Ok(g.map(|g| g.value().to_vec()))
}

/// The `meta` row, or `None` when the table or the key is absent.
pub(super) fn read_meta(db: &impl ReadableDb) -> Result<Option<Meta>> {
    let txn = db.begin_read().context("begin read (meta)")?;
    match read_meta_bytes(&txn)? {
        None => Ok(None),
        Some(raw) => Ok(Some(
            decode_meta(&raw).context("parse cache meta (corrupt?)")?,
        )),
    }
}

/// Refuse a cache this build cannot interpret, whatever the open mode: a
/// wrong version means every row would be decoded under the wrong
/// assumptions. The previous readable version (see
/// `PREVIOUS_READABLE_VERSION` in [`super::schema`]) is accepted here and
/// left to the caller: a read/write open migrates it, a read-only open
/// simply reads it.
pub(super) fn require_supported_version(version: u32, db_path: &Path, label: &str) -> Result<()> {
    if version != CACHE_VERSION && version != PREVIOUS_READABLE_VERSION {
        bail!(
            "unsupported {label} version {} in {} (want {CACHE_VERSION} or {PREVIOUS_READABLE_VERSION}; use --ignore-cache to rebuild)",
            version,
            db_path.display()
        );
    }
    Ok(())
}

/// A missing table is a *fresh* cache, not a corrupt one — so this is a
/// predicate rather than an error every caller has to write out.
pub(super) fn is_table_missing(e: &redb::TableError) -> bool {
    matches!(e, redb::TableError::TableDoesNotExist(_))
}

/// Every cached path.
pub fn load_all_records(cache: &CacheDb) -> Result<HashMap<String, FileRec>> {
    cache.load_all()
}

/// Upsert one cached path (immediately committed; bulk callers prefer
/// [`CacheWrite`](super::CacheWrite)).
pub fn put_rec(cache: &CacheDb, rel: &str, rec: &FileRec) -> Result<()> {
    cache.put(rel, rec)
}

/// Fetch one cached path.
pub fn get_rec(cache: &CacheDb, rel: &str) -> Result<Option<FileRec>> {
    cache.get(rel)
}

/// Remove one cached path (immediately committed).
pub fn remove_rec(cache: &CacheDb, rel: &str) -> Result<()> {
    cache.remove(rel)
}

#[cfg(test)]
mod tests {
    use super::registries::{LOCKING_UNAVAILABLE, published_under};
    use super::*;

    /// The stamp every claim in these cases asks for: a claim is asked for a
    /// *name*, so the name is the thing under test and the timestamp is
    /// pinned to keep the expectation readable.
    const STAMP: &str = "20240101T000000.000000Z";

    /// A claim steps over a name that is already taken rather than taking it:
    /// the name is claimed, not chosen.
    ///
    /// The family of names is pinned one member at a time — the plain name,
    /// then `_2`, then `_3` — so a change that kept the second spelling and
    /// altered the ones after it fails here: the third claim is asked for by
    /// name, and not merely for "some name that is not the second".
    #[test]
    fn a_claim_steps_over_a_taken_name() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "claim");
        let dir = t.subdir("w");

        let first = claim_sibling(&dir, "girpr-cache-backup-", STAMP).unwrap();
        assert_eq!(
            first.file_name().unwrap().to_string_lossy(),
            format!("girpr-cache-backup-{STAMP}"),
            "the first claim takes the plain name"
        );

        let second = claim_sibling(&dir, "girpr-cache-backup-", STAMP).unwrap();
        assert_eq!(
            second.file_name().unwrap().to_string_lossy(),
            format!("girpr-cache-backup-{STAMP}_2"),
            "the second claim takes the next name"
        );

        let third = claim_sibling(&dir, "girpr-cache-backup-", STAMP).unwrap();
        assert_eq!(
            third.file_name().unwrap().to_string_lossy(),
            format!("girpr-cache-backup-{STAMP}_3"),
            "and the third takes the name after that"
        );

        assert_ne!(first, second, "the two claims are two names");
        assert_ne!(second, third, "and the third is a name of its own");
    }

    /// Concurrent claims of one name each end up with a name of their own.
    /// The timestamp is the same for all of them, so nothing but the claim
    /// itself keeps them apart — which is the whole point of claiming rather
    /// than choosing.
    #[test]
    fn concurrent_claims_get_names_of_their_own() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "claim_race");
        let dir = t.subdir("w");
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let dir = dir.clone();
                std::thread::spawn(move || {
                    claim_sibling(&dir, "girpr-cache-backup-", STAMP).unwrap()
                })
            })
            .collect();
        let names: Vec<PathBuf> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let unique: std::collections::HashSet<&PathBuf> = names.iter().collect();
        assert_eq!(
            unique.len(),
            names.len(),
            "every claim got a name of its own"
        );
    }

    /// A published name holds a whole copy: the working name is gone and the
    /// published one has the bytes.
    #[test]
    fn a_published_copy_is_the_whole_cache() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "publish");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        std::fs::write(&db, b"the cache bytes").unwrap();

        let published = backup_db(&db).unwrap().expect("the cache was copied aside");

        assert_eq!(
            std::fs::read(&published).unwrap(),
            b"the cache bytes",
            "the published copy holds the cache"
        );
        let working: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(WORK_PREFIX))
            .collect();
        assert!(
            working.is_empty(),
            "the working name is gone once the copy is published"
        );
    }

    /// A published name appears with the copy's bytes in it.
    ///
    /// The copy is published by linking it into place, so the name is
    /// created with the copy in it: there is no moment at which the name is
    /// there and empty. The publish is held still for a moment so the folder
    /// can be looked at in the middle of one.
    #[test]
    fn a_published_name_appears_with_the_copy_it_carries() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "publish_whole");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        std::fs::write(&db, b"the cache bytes").unwrap();

        let (rx, reached, mut gate) = publish_gate();
        let handle = std::thread::spawn(move || {
            arm_publish_gate(rx, reached);
            backup_db(&db)
        });

        gate.wait_until_paused();
        let published = published_name(&dir);
        assert_eq!(
            std::fs::read(&published).unwrap(),
            b"the cache bytes",
            "the published name holds the copy from the moment it exists"
        );

        // The publish is still paused at this point; let it finish now that
        // the whole copy under the published name has been observed.
        gate.release();
        let published = handle
            .join()
            .unwrap()
            .unwrap()
            .expect("the cache was copied aside");
        assert_eq!(
            std::fs::read(&published).unwrap(),
            b"the cache bytes",
            "and the copy is whole once the publish is done"
        );
    }

    /// A filesystem that cannot link a file still gets the copy published.
    ///
    /// There is no link to publish with, so the copy is renamed onto a name
    /// it claims first — and the copy is whole either way.
    #[test]
    fn a_copy_is_published_on_a_filesystem_that_cannot_link() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "nolink");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        std::fs::write(&db, b"the cache bytes").unwrap();

        LINKING_UNAVAILABLE.with(|f| f.set(true));
        let published = backup_db(&db).unwrap().expect("the cache was copied aside");
        LINKING_UNAVAILABLE.with(|f| f.set(false));

        assert_eq!(
            std::fs::read(&published).unwrap(),
            b"the cache bytes",
            "the copy is published even though it cannot be linked into place"
        );
        let working: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(WORK_PREFIX))
            .collect();
        assert!(
            working.is_empty(),
            "and the working name is gone once the copy is published"
        );
    }

    /// The published name in `dir`, at a moment the publish is held still.
    ///
    /// Callers wait for the gate's reached signal first
    /// (`wait_until_paused`), so the name is already there
    /// and stays: this is a state assertion, not a poll. A poll with a
    /// wall-clock budget made a merely slow publisher thread read as a
    /// publish that never created its name.
    fn published_name(dir: &Path) -> PathBuf {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .find(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(BACKUP_PREFIX)
            })
            .expect("the paused publish has created its name")
    }

    /// A working copy that cannot be removed is left behind, and the run
    /// carries on.
    ///
    /// The copy is published and whole — it is under its published name — so
    /// the leftover scratch is not worth failing a run over. The run warns
    /// about it, and the working name is left in the folder for a human to
    /// remove.
    #[test]
    fn a_working_copy_that_cannot_be_removed_is_left_behind() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "work_left");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        std::fs::write(&db, b"the cache bytes").unwrap();

        REMOVAL_UNAVAILABLE.with(|f| f.set(true));
        let published = backup_db(&db).unwrap().expect("the cache was copied aside");
        REMOVAL_UNAVAILABLE.with(|f| f.set(false));

        assert_eq!(
            std::fs::read(&published).unwrap(),
            b"the cache bytes",
            "the copy is published and whole"
        );
        let working = working_under(&dir);
        assert_eq!(
            working.len(),
            1,
            "the working name is left behind, and it is the only one: {working:?}"
        );
    }

    /// The names in `dir` that carry the working prefix.
    fn working_under(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(WORK_PREFIX))
            .collect()
    }

    /// A publish whose claim was taken away fails loudly on a filesystem that
    /// cannot link a file either.
    ///
    /// That filesystem has no link to publish with, so the copy is renamed
    /// onto a name it claims first, and the claim is an empty file under a
    /// published name — the same shape a bound cannot tell from a published
    /// copy.
    #[test]
    fn a_publish_whose_claimed_name_was_taken_away_fails_loudly() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "claim_gone_file");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        std::fs::write(&db, b"the cache bytes").unwrap();

        let (rx, reached, mut gate) = publish_gate();
        let handle = std::thread::spawn(move || {
            LINKING_UNAVAILABLE.with(|f| f.set(true));
            LOCKING_UNAVAILABLE.with(|f| f.set(true));
            arm_publish_gate(rx, reached);
            backup_db(&db)
        });

        // The claim: an empty file under a published name. The publish is
        // paused here, so the claim is removed while it is still the
        // publisher's before it is released to check the claim.
        gate.wait_until_paused();
        let claim = published_name(&dir);
        assert!(claim.is_file(), "the claim is an empty file");
        std::fs::remove_file(&claim).unwrap();

        gate.release();
        let err = handle
            .join()
            .unwrap()
            .expect_err("a publish whose claim was taken away fails");
        assert!(
            format!("{err:#}").contains("claimed name"),
            "the failure says the claim was taken away: {err:#}"
        );
        assert!(
            published_under(&dir).is_empty(),
            "and nothing was published under a name the run no longer held"
        );
    }

    /// A publish whose claim was taken over by another run fails loudly, and
    /// leaves that run's copy alone.
    ///
    /// The claim is what keeps two runs off one name, and the name it holds is
    /// empty — the same shape a bound cannot tell from a published copy. So a
    /// bound can take the claim away, and another run can take the name and
    /// publish there. The publish has to notice that the name no longer holds
    /// *its* claim: landing the copy on it would publish over that run's copy
    /// and leave it reporting a backup that is not on disk.
    ///
    /// Only a filesystem that can neither link nor lock a file gets here: with
    /// a link the publish is atomic, and with a lock the record beside the
    /// name keeps a bound off the claim.
    #[test]
    fn a_publish_whose_claim_was_taken_over_by_another_run_fails_loudly() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "claim_taken_over");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        std::fs::write(&db, b"the cache bytes").unwrap();

        let (rx, reached, mut gate) = publish_gate();
        let handle = std::thread::spawn(move || {
            LINKING_UNAVAILABLE.with(|f| f.set(true));
            LOCKING_UNAVAILABLE.with(|f| f.set(true));
            arm_publish_gate(rx, reached);
            backup_db(&db)
        });

        // The claim: an empty file under a published name. The publish is
        // paused here, so the claim is removed and the name taken over while
        // it is still the publisher's before it is released to check.
        gate.wait_until_paused();
        let claim = published_name(&dir);
        assert!(claim.is_file(), "the claim is an empty file");
        std::fs::remove_file(&claim).unwrap();

        // Another run takes the name and publishes its copy there.
        std::fs::write(&claim, b"another run's copy").unwrap();

        gate.release();
        let err = handle
            .join()
            .unwrap()
            .expect_err("a publish whose claim was taken over fails");
        assert!(
            format!("{err:#}").contains("claimed name"),
            "the failure says the claim was taken away: {err:#}"
        );
        assert_eq!(
            std::fs::read(&claim).unwrap(),
            b"another run's copy",
            "and the copy of the run that took the name is left alone"
        );
        assert!(
            published_under(&dir).is_empty(),
            "and nothing of this run's was published under that name"
        );
    }

    /// A publish that does not land on its claim does not drop the copy of
    /// another run either.
    ///
    /// The claim is what keeps two runs off one name, and the name it holds
    /// is empty — the same shape a bound cannot tell from a published copy.
    /// So the claim can be taken away, and another run can take the name and
    /// publish there. A copy that does not land on the claim leaves the claim
    /// to be dropped, so the name is free for the next run — but a name
    /// another run has taken over is not this run's to clear, and the copy
    /// that is there is not this run's to remove.
    #[test]
    fn a_publish_that_does_not_land_does_not_drop_the_copy_of_another_run() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "drop_not_ours_file");
        let dir = t.subdir("w");

        // The claim this run created: an empty file under a published name.
        let cand = dir.join(format!("{BACKUP_PREFIX}{STAMP}"));
        std::fs::write(&cand, b"").unwrap();
        let file = std::fs::File::open(&cand).unwrap();
        let claim = NameClaim {
            id: helpers::identity_owned(file).expect("the claim can be named"),
        };

        // Another run takes the name and publishes its copy there.
        std::fs::remove_file(&cand).unwrap();
        std::fs::write(&cand, b"another run's copy").unwrap();

        assert!(
            !drop_the_claim(&cand, &claim),
            "the claim is gone: the name is another run's"
        );
        assert_eq!(
            std::fs::read(&cand).unwrap(),
            b"another run's copy",
            "and the copy of the run that took the name is left alone"
        );
    }

    /// A publish whose rename does not land fails the run and leaves the name
    /// free.
    ///
    /// The copy did not land on the name, so there is no backup to report:
    /// the run fails rather than say it made one. The claim goes with it, so
    /// the name is left free for the next run and the folder is not left with
    /// an empty name under a published prefix — the removal of the claim
    /// succeeds here.
    #[test]
    fn a_publish_whose_rename_does_not_land_fails_the_run_and_frees_the_name() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "rename_fails");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        std::fs::write(&db, b"the cache bytes").unwrap();

        LINKING_UNAVAILABLE.with(|f| f.set(true));
        RENAME_UNAVAILABLE.with(|f| f.set(true));
        let err = backup_db(&db).expect_err("a publish that does not land fails");
        LINKING_UNAVAILABLE.with(|f| f.set(false));
        RENAME_UNAVAILABLE.with(|f| f.set(false));

        assert!(
            format!("{err:#}").contains("publish"),
            "the failure names the publish: {err:#}"
        );
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(BACKUP_PREFIX))
            .collect();
        assert!(
            names.is_empty(),
            "and the claim is gone, so the name is free for the next run: {names:?}"
        );
        assert!(
            working_under(&dir).is_empty(),
            "and the working copy does not sit there looking like a backup"
        );
    }

    /// A publish whose claim cannot be removed fails, and the empty claim
    /// is renamed aside under the working prefix, where no bound counts it.
    ///
    /// The rename does not land, so the publish fails the run either way;
    /// dropping the claim is the second failure. The removal is retried a
    /// few times and still will not go, so the claim is renamed aside
    /// under the working prefix: the published name is free for the next
    /// run, and the leftover is an empty file no bound ranges over — left
    /// behind by a run that has already reported its failure, so the
    /// leftover is never the run's only word on the matter.
    #[test]
    fn a_publish_whose_claim_cannot_be_removed_fails_and_moves_the_empty_claim_aside() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "claim_stuck");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        std::fs::write(&db, b"the cache bytes").unwrap();

        LINKING_UNAVAILABLE.with(|f| f.set(true));
        RENAME_UNAVAILABLE.with(|f| f.set(true));
        CLAIM_REMOVAL_UNAVAILABLE.with(|f| f.set(true));
        let err = backup_db(&db).expect_err("a publish that does not land fails");
        LINKING_UNAVAILABLE.with(|f| f.set(false));
        RENAME_UNAVAILABLE.with(|f| f.set(false));
        CLAIM_REMOVAL_UNAVAILABLE.with(|f| f.set(false));

        assert!(
            format!("{err:#}").contains("publish"),
            "the failure names the publish: {err:#}"
        );
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(BACKUP_PREFIX))
            .collect();
        assert!(
            names.is_empty(),
            "and the claim that would not drop is not left under the published prefix: {names:?}"
        );
        let working = working_under(&dir);
        assert_eq!(
            working.len(),
            1,
            "the claim is renamed aside under the working prefix, and it is the only working name: {working:?}"
        );
        assert_eq!(
            std::fs::read(dir.join(&working[0])).unwrap(),
            b"",
            "and it is the empty claim, not a copy"
        );
        assert!(
            working[0][WORK_PREFIX.len()..].starts_with(|c: char| c.is_ascii_digit()),
            "and it carries the start stamp like every working name: {}",
            working[0]
        );

        // The bound does not count the claim moved aside. The claim's
        // published stamp would have been the newest name in the folder,
        // so a bound that counted it would keep it and take both whole
        // copies below; keeping the newer whole copy proves the moved
        // claim spent none of the bound.
        let older = dir.join(format!("{BACKUP_PREFIX}20240101T000000.000000Z"));
        let newer = dir.join(format!("{BACKUP_PREFIX}20240102T000000.000000Z"));
        std::fs::write(&older, b"old").unwrap();
        std::fs::write(&newer, b"newer").unwrap();

        retain_copies(&db, NonZeroUsize::new(1).unwrap()).unwrap();

        assert!(!older.exists(), "the oldest whole copy is gone");
        assert!(
            newer.exists(),
            "the newest whole copy is kept: the claim moved aside is not one of the N"
        );
        assert!(
            dir.join(&working[0]).exists(),
            "and the claim moved aside is left alone by the bound"
        );
    }

    /// A publish whose claim can neither be removed nor renamed aside
    /// fails, and the empty claim is left behind under a published name —
    /// warned about, after the retries and the rename aside, rather than
    /// silently.
    ///
    /// The rename does not land, so the publish fails the run either way;
    /// dropping the claim is the second failure, and moving it aside is
    /// the third. With all three out, what remains is the old documented
    /// shape — an empty file under a published prefix, which the bound
    /// reads as a published copy and counts — left behind by a run that
    /// has already reported its failure, so the leftover is never the
    /// run's only word on the matter.
    #[test]
    fn a_publish_whose_claim_cannot_be_disposed_of_fails_and_leaves_the_empty_claim() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "claim_stuck_aside");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        std::fs::write(&db, b"the cache bytes").unwrap();

        LINKING_UNAVAILABLE.with(|f| f.set(true));
        RENAME_UNAVAILABLE.with(|f| f.set(true));
        CLAIM_REMOVAL_UNAVAILABLE.with(|f| f.set(true));
        CLAIM_ASIDE_UNAVAILABLE.with(|f| f.set(true));
        let err = backup_db(&db).expect_err("a publish that does not land fails");
        LINKING_UNAVAILABLE.with(|f| f.set(false));
        RENAME_UNAVAILABLE.with(|f| f.set(false));
        CLAIM_REMOVAL_UNAVAILABLE.with(|f| f.set(false));
        CLAIM_ASIDE_UNAVAILABLE.with(|f| f.set(false));

        assert!(
            format!("{err:#}").contains("publish"),
            "the failure names the publish: {err:#}"
        );
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(BACKUP_PREFIX))
            .collect();
        assert_eq!(
            names.len(),
            1,
            "the claim that would not drop is left under the published prefix: {names:?}"
        );
        assert_eq!(
            std::fs::read(dir.join(&names[0])).unwrap(),
            b"",
            "and it is the empty claim, not a copy"
        );
        assert!(
            working_under(&dir).is_empty(),
            "and the working copy does not sit there looking like a backup"
        );
    }

    /// The folder of a corrupt cache is bounded just the same.
    ///
    /// A cache that cannot be decoded must not leave the copies beside it to
    /// accumulate until `--ignore-cache` rebuilds the cache.
    #[test]
    fn the_folder_of_a_corrupt_cache_is_bounded() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "bound_corrupt");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        std::fs::write(&db, b"this is not a cache").unwrap();

        let older = dir.join(format!("{BACKUP_PREFIX}20240101T000000.000000Z"));
        let newer = dir.join(format!("{BACKUP_PREFIX}20240102T000000.000000Z"));
        std::fs::write(&older, b"old").unwrap();
        std::fs::write(&newer, b"newer").unwrap();

        assert!(
            open_db(
                &db,
                true,
                CacheOpen::ReadWrite {
                    ignore_cache: false,
                    backup_first: false,
                    retain: NonZeroUsize::new(1),
                },
            )
            .is_err(),
            "a corrupt cache is refused"
        );

        assert!(
            !older.exists(),
            "the oldest copy is gone: the folder is bounded even though the cache did not open"
        );
        assert!(newer.exists(), "the newest copy is kept");
    }

    /// The folder of a cache another run holds is left to that run.
    ///
    /// The bound runs under the cache's sidecar lock. A cache another run holds
    /// cannot be opened, so this run must leave the folder alone: the run
    /// that is in its run phase for the folder bounds it, and the copies it
    /// published are protected by the lock it holds.
    #[test]
    fn the_folder_of_a_cache_another_run_holds_is_left_to_it() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "bound_held");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        std::fs::write(&db, b"the cache bytes").unwrap();

        // Another run holds the cache's sidecar lock.
        let TryLock::Held(_held) =
            try_lock_sidecar(&db, false, true).expect("the lock can be taken")
        else {
            panic!("another run took the lock first");
        };

        let older = dir.join(format!("{BACKUP_PREFIX}20240101T000000.000000Z"));
        let newer = dir.join(format!("{BACKUP_PREFIX}20240102T000000.000000Z"));
        std::fs::write(&older, b"old").unwrap();
        std::fs::write(&newer, b"newer").unwrap();

        assert!(
            open_db(
                &db,
                true,
                CacheOpen::ReadWrite {
                    ignore_cache: false,
                    backup_first: false,
                    retain: NonZeroUsize::new(1),
                },
            )
            .is_err(),
            "the cache another run holds cannot be opened"
        );

        assert!(
            older.exists(),
            "the folder is left to the run that holds the cache"
        );
        assert!(newer.exists(), "and nothing in it is touched");
    }

    /// A cache file that cannot be opened for writing is still locked.
    ///
    /// The sidecar is what says that no other run is in its run phase for the
    /// folder, and it is independent of what the cache file can be opened for.
    /// A cache that is not writable is a cache no run has open — a run in its
    /// run phase holds the cache open for writing — but a run that opened it
    /// before the file stopped being writable is still holding its sidecar,
    /// and the lock is what says so.
    #[test]
    fn a_cache_that_cannot_be_opened_for_writing_is_still_locked() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "bound_readonly");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        std::fs::write(&db, b"the cache bytes").unwrap();

        // Another run holds the cache's sidecar, whatever the cache's own
        // permissions say.
        let TryLock::Held(_held) =
            try_lock_sidecar(&db, false, true).expect("the lock can be taken")
        else {
            panic!("another run took the lock first");
        };

        // The cache is not writable, so it cannot be opened for writing.
        let mut perms = std::fs::metadata(&db).unwrap().permissions();
        set_read_only(&mut perms);
        std::fs::set_permissions(&db, perms).unwrap();

        let older = dir.join(format!("{BACKUP_PREFIX}20240101T000000.000000Z"));
        let newer = dir.join(format!("{BACKUP_PREFIX}20240102T000000.000000Z"));
        std::fs::write(&older, b"old").unwrap();
        std::fs::write(&newer, b"newer").unwrap();

        assert!(
            open_db(
                &db,
                true,
                CacheOpen::ReadWrite {
                    ignore_cache: false,
                    backup_first: false,
                    retain: NonZeroUsize::new(1),
                },
            )
            .is_err(),
            "a cache that is not writable does not open"
        );

        assert!(
            older.exists(),
            "the folder is left to the run that holds the cache: the lock was taken"
        );
        assert!(newer.exists(), "and nothing in it is touched");

        // The cache is writable again, so the scratch tree can be removed.
        let mut perms = std::fs::metadata(&db).unwrap().permissions();
        set_writable(&mut perms);
        std::fs::set_permissions(&db, perms).unwrap();
    }

    /// Make a file read-only, whichever way this platform spells it.
    fn set_read_only(perms: &mut std::fs::Permissions) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            perms.set_mode(0o444);
        }
        #[cfg(windows)]
        perms.set_readonly(true);
    }

    /// Make a file writable again, whichever way this platform spells it.
    fn set_writable(perms: &mut std::fs::Permissions) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            perms.set_mode(0o644);
        }
        #[cfg(windows)]
        perms.set_readonly(false);
    }

    /// A copy whose record has been released is safe while the cache is open.
    ///
    /// The record speaks for a copy while its run is between publishing it
    /// and opening the folder's cache. Once the cache is open the record is
    /// released — it goes with the run's hold on it — and the cache's own
    /// exclusive lock is what speaks for the copy: a run that cannot open the
    /// cache is not in its run phase for the folder, so it does not bound the
    /// folder at all.
    ///
    /// The copy here is an ordinary file with no record beside it, because
    /// that is what a released record leaves behind, and nothing in this
    /// process published it: the bound that would take it is the only thing
    /// that can save it.
    ///
    /// The refusal the second run gets is the cache's **exclusive lock**,
    /// and the case says so: the lock is the whole of the protection here,
    /// so a refusal for any other reason would not be this guarantee.
    #[test]
    fn a_copy_whose_record_is_released_is_kept_while_the_cache_is_open() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "released");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");

        // The copy whose record was released, and a newer one: a bound that
        // ran would take the older of the two.
        let copy = dir.join(format!("{BACKUP_PREFIX}20240101T000000.000000Z"));
        std::fs::write(&copy, b"a copy").unwrap();
        let newer = dir.join(format!("{BACKUP_PREFIX}20240102T000000.000000Z"));
        std::fs::write(&newer, b"newer").unwrap();

        // The cache is open, so its own exclusive lock is held.
        let _cache = open_db(
            &db,
            true,
            CacheOpen::ReadWrite {
                ignore_cache: false,
                backup_first: false,
                retain: None,
            },
        )
        .expect("the cache opens");

        // A run that comes along cannot open the cache, so it is not in its
        // run phase for the folder and it does not bound the folder.
        //
        // The failure is the cache's **exclusive lock**, and saying so is the
        // point of the case: the lock is what protects a copy whose record
        // has been released, so the refusal has to be the lock's and not
        // something else that happened to go wrong.
        let err = match open_db(
            &db,
            true,
            CacheOpen::ReadWrite {
                ignore_cache: false,
                backup_first: false,
                retain: NonZeroUsize::new(1),
            },
        ) {
            Ok(_) => panic!("the cache is open, so it cannot be opened again"),
            Err(e) => e,
        };
        assert!(
            format!("{err:#}").contains("open by another run"),
            "the open failed on the cache's exclusive lock: {err:#}"
        );

        assert!(
            copy.exists(),
            "the copy whose record was released is not taken while the cache is open"
        );
        assert!(newer.exists(), "and the folder is left alone");
    }

    /// A copy published by a run that never opened the folder's cache is
    /// adopted by the next run that opens it.
    ///
    /// The registry's boundary is the open: the copies waiting for an open are
    /// the ones the next open adopts. A run that publishes a copy and never
    /// opens the folder's cache leaves that copy waiting, so the next run to
    /// open the folder adopts it and spares it — an older copy kept in place
    /// of a newer one, for one bound cycle.
    #[test]
    fn a_copy_a_run_that_never_opened_the_cache_published_is_adopted_by_the_next_run() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "pending_adopted");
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

        // A run publishes a copy and never opens the folder's cache.
        let published = backup_db(&db).unwrap().expect("the cache was copied aside");

        // Another run published a newer copy.
        let newer = dir.join(format!("{BACKUP_PREFIX}29991231T235959.999999Z"));
        std::fs::write(&newer, b"newer").unwrap();

        // The next run opens the folder's cache: the copy that was waiting is
        // adopted, and the run's bound is the one that must not take it.
        {
            let _run = open_db(
                &db,
                true,
                CacheOpen::ReadWrite {
                    ignore_cache: false,
                    backup_first: false,
                    retain: NonZeroUsize::new(1),
                },
            )
            .expect("the cache opens");
        }

        assert!(
            published.exists(),
            "the copy that was waiting for an open is spared by the run that opened it"
        );
        assert!(
            !newer.exists(),
            "and the newer copy is the one that goes: an older copy is kept in its place"
        );
    }

    /// A run whose open failed does not adopt the copies that are waiting.
    ///
    /// The boundary is the open, and an open that failed did not cross it: the
    /// copies that are waiting for an open keep waiting, and the next run
    /// that opens the folder's cache adopts them. A run that adopted them
    /// would take them off the waiting list, and the run that opens the
    /// folder next would spare nothing — the copy that was waiting would be
    /// an ordinary copy again, and the bound could take it.
    #[test]
    fn a_run_whose_open_failed_does_not_adopt_the_copies_that_are_waiting() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "failed_open_waits");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        // A cache file the open refuses: the bytes are not a cache.
        std::fs::write(&db, b"this is not a cache").unwrap();

        // A run publishes a copy of it and never opens the folder's cache.
        let published = backup_db(&db).unwrap().expect("the cache was copied aside");

        // Another run published a newer copy.
        let newer = dir.join(format!("{BACKUP_PREFIX}29991231T235959.999999Z"));
        std::fs::write(&newer, b"newer").unwrap();

        // The open fails, and the folder is not bounded: the copy that is
        // waiting is still waiting.
        assert!(
            open_db(
                &db,
                true,
                CacheOpen::ReadWrite {
                    ignore_cache: false,
                    backup_first: false,
                    retain: None,
                },
            )
            .is_err(),
            "a corrupt cache is refused"
        );

        // The folder's cache is a cache again, so the next run can open it.
        std::fs::remove_file(&db).unwrap();

        // The next run opens the folder's cache: it adopts the copy that was
        // waiting, and its bound spares it.
        {
            let _run = open_db(
                &db,
                true,
                CacheOpen::ReadWrite {
                    ignore_cache: false,
                    backup_first: false,
                    retain: NonZeroUsize::new(1),
                },
            )
            .expect("the cache opens");
        }

        assert!(
            published.exists(),
            "the copy that was waiting is spared by the run that opened the cache"
        );
        assert!(!newer.exists(), "and the newer copy is the one that goes");
    }

    /// A run whose open failed still spares the copies that are waiting.
    ///
    /// The copies waiting for an open include the ones the run published,
    /// and the run is about to report them; it cannot tell them from the
    /// ones an earlier run in the same process published, so it spares them
    /// all. A folder whose filesystem cannot lock a file has no record to
    /// speak for them — nobody can be holding a lock on a file the
    /// filesystem cannot lock — so the bound this run makes is the only
    /// thing that keeps them.
    #[test]
    fn a_run_whose_open_failed_spares_the_copies_that_are_waiting() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "failed_open_spares");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        // A cache file the open refuses: the bytes are not a cache.
        std::fs::write(&db, b"this is not a cache").unwrap();

        // A filesystem that cannot lock a file: the copy is published without
        // a record, so nothing but the bound speaks for it.
        LOCKING_UNAVAILABLE.with(|f| f.set(true));
        let published = backup_db(&db).unwrap().expect("the cache was copied aside");
        LOCKING_UNAVAILABLE.with(|f| f.set(false));

        // Another run published a newer copy.
        let newer = dir.join(format!("{BACKUP_PREFIX}29991231T235959.999999Z"));
        std::fs::write(&newer, b"newer").unwrap();

        // The open fails, and the folder is bounded all the same.
        assert!(
            open_db(
                &db,
                true,
                CacheOpen::ReadWrite {
                    ignore_cache: false,
                    backup_first: false,
                    retain: NonZeroUsize::new(1),
                },
            )
            .is_err(),
            "a corrupt cache is refused"
        );

        assert!(
            published.exists(),
            "the copy the run published is spared by the bound the failed open made"
        );
        assert!(!newer.exists(), "and the newer copy is the one that goes");
    }

    /// A published copy is named after the time it became whole.
    ///
    /// The bound orders the copies by that name, so a name that said when the
    /// copy *started* would make the copy of a slow run look old the moment
    /// it landed — and the bound would take it away from the run that had
    /// just made it. The two stamps are therefore read at two different
    /// moments, and the published one is the later.
    #[test]
    fn a_published_copy_is_named_after_it_became_whole() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "stamp");
        let dir = t.subdir("w");
        let db = dir.join("girpr-cache");
        std::fs::write(&db, b"the cache bytes").unwrap();

        // The clock answers once per name: the working copy first, the
        // published copy once it is whole.
        let mut stamps = ["20240101T000000.000000Z", "20240102T000000.000000Z"]
            .into_iter()
            .map(String::from);
        let mut clock = move || stamps.next().expect("one stamp per name");

        let published = copy_aside(&db, BACKUP_PREFIX, "backup", &mut clock)
            .unwrap()
            .expect("the cache was copied aside");

        assert_eq!(
            published.file_name().unwrap().to_string_lossy(),
            format!("{BACKUP_PREFIX}20240102T000000.000000Z"),
            "the published name says when the copy became whole"
        );
    }

    /// A sibling another run removed a moment ago is not a failure.
    #[test]
    fn a_sibling_another_run_removed_is_not_a_failure() {
        let t = girpr_tempdir::TempDir::new("girsync_cache", "gone");
        let dir = t.subdir("w");
        let missing = dir.join(format!("{BACKUP_PREFIX}{STAMP}"));

        remove_cache_path(&missing).expect("a copy that is already gone is not a failure");
    }
}
