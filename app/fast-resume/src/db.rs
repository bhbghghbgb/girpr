//! The redb handle: table definitions, fail-fast sidecar lock, opens, and the
//! read transactions.
//!
//! Like girsync-cache, this crate holds an OS lock on a small **sidecar** for
//! as long as the database is open, not on the database file itself. redb 4.3+
//! takes a blocking byte-range lock on Windows, so a whole-file lock on the
//! database would make a second open wait instead of refusing it. The sidecar
//! is tried non-blockingly *before* redb is opened: a second writer (or a
//! reader while a writer is held) is refused at once with
//! [`StateError::Busy`]. On a filesystem that cannot lock a file, neither the
//! sidecar nor redb locks, and the open proceeds without a marker.

use redb::{
    Builder, Database, DatabaseError, Durability, ReadOnlyDatabase, ReadOnlyTable, ReadTransaction,
    ReadableDatabase, ReadableTable, StorageError, TableDefinition,
};
use serde::de::DeserializeOwned;
use std::fmt;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

use crate::write::{CommitLimits, StateWrite};
use crate::{CONFIG_REVISION, MetaRows, STATE_FILE, STATE_VERSION, StateError, decode_row};

/// The three tables are created together, so a fresh file has a predictable
/// shape whether the writer has recorded a row yet or not. `manifests` is new
/// in state version 2; its absence makes an existing record unreadable.
pub(crate) const META_TBL: TableDefinition<&str, &[u8]> = TableDefinition::new("meta");
pub(crate) const FILES_TBL: TableDefinition<&str, &[u8]> = TableDefinition::new("files");
pub(crate) const MANIFESTS_TBL: TableDefinition<&str, &[u8]> = TableDefinition::new("manifests");

/// One row per independently updatable field. Keys are literal spellings so a
/// writer and a reader cannot drift apart by accident.
pub(crate) const META_SCHEMA: &str = "schema";
pub(crate) const META_CONFIG_REVISION: &str = "config_revision";
pub(crate) const META_FINGERPRINT: &str = "fingerprint";
pub(crate) const META_TARGET: &str = "target";
pub(crate) const META_SESSION_END: &str = "session_end";

/// A deliberately small page cache: the state file holds one row per verified
/// file, and a test run opens one handle per case. The default GiB budget per
/// handle is needless here, and costly when many test processes start at once.
const CACHE_BYTES: usize = 16 * 1024 * 1024;

/// The database handle under [`StateDb`]. A read-only open cannot write, even
/// by accident; a writable one can. `ReadableDatabase` is sealed in redb 5, so
/// both types are dispatched by calling its method explicitly.
pub(crate) enum Handle {
    ReadOnly(ReadOnlyDatabase),
    Writable(Database),
}

impl Handle {
    fn begin_read(&self) -> crate::Result<ReadTransaction> {
        match self {
            Handle::ReadOnly(db) => ReadableDatabase::begin_read(db)
                .map_err(|e| StateError::Corrupt(format!("begin state read: {e}"))),
            Handle::Writable(db) => ReadableDatabase::begin_read(db)
                .map_err(|e| StateError::Corrupt(format!("begin state read: {e}"))),
        }
    }

    fn writable(&self) -> crate::Result<&Database> {
        match self {
            Handle::ReadOnly(_) => Err(StateError::Io(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the resume state was opened read-only",
            ))),
            Handle::Writable(db) => Ok(db),
        }
    }
}

/// What a non-blocking attempt to take the sidecar lock found.
pub(crate) enum SidecarLock {
    /// The lock is ours, held while the guard is alive.
    Held(File),
    /// Another open holds it: the caller must refuse immediately.
    Taken,
    /// This filesystem has no file locking, so there is no marker to take.
    Unsupported,
}

/// An open state database: the redb handle, the guard that keeps its sidecar
/// lock for as long as the handle lives, and the path needed by `discard`.
pub struct StateDb {
    pub(crate) handle: Handle,
    /// Held for its `Drop` alone — nothing reads it. `None` on a filesystem
    /// that cannot lock a file.
    lock: Option<File>,
    path: PathBuf,
}

/// Path of `<game-dir>/girpr_fast_resume.redb`.
pub fn state_path(game_dir: &Path) -> PathBuf {
    game_dir.join(STATE_FILE)
}

/// Path of the sidecar for the state file at `state_path`.
///
/// The suffix is what makes the name in the plan exact:
/// `girpr_fast_resume.redb-lock`. Like the database itself it is a tool-owned
/// root artifact, so the purge keep set names it directly.
pub fn lock_sidecar_path(state_path: &Path) -> PathBuf {
    let mut name = state_path.file_name().unwrap_or_default().to_os_string();
    name.push("-lock");
    state_path.with_file_name(name)
}

/// Whether the state sidecar can be taken exclusively right now.
///
/// The facade's deferred discard asks this before removing a record: a sidecar
/// held by another run means that run still owns the state, so the delete must
/// be skipped (with a warning) rather than forced. An I/O error on the probe is
/// also answered `false` — absence of evidence is not a licence to delete.
pub fn sidecar_is_free(state_path: &Path) -> bool {
    matches!(
        try_lock_sidecar(state_path, false),
        Ok(SidecarLock::Held(_)) | Ok(SidecarLock::Unsupported)
    )
}

/// Try to take the sidecar lock without waiting. The file is created if
/// absent; an empty sidecar leaves nothing in it that could go stale. The OS
/// drops the lock when the process ends, including when it is killed.
pub(crate) fn try_lock_sidecar(state_path: &Path, shared: bool) -> crate::Result<SidecarLock> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_sidecar_path(state_path))?;
    match if shared {
        file.try_lock_shared()
    } else {
        file.try_lock()
    } {
        Ok(()) => Ok(SidecarLock::Held(file)),
        Err(TryLockError::WouldBlock) => Ok(SidecarLock::Taken),
        Err(TryLockError::Error(e)) if e.kind() == io::ErrorKind::Unsupported => {
            Ok(SidecarLock::Unsupported)
        }
        Err(TryLockError::Error(e)) => Err(StateError::Io(e)),
    }
}

fn builder() -> Builder {
    let mut b = Database::builder();
    b.set_cache_size(CACHE_BYTES);
    b
}

/// Classify a redb open failure. An I/O failure is still I/O; another holder
/// of the file is busy; anything else means the bytes cannot be trusted.
fn map_db_error(context: &str, e: DatabaseError) -> StateError {
    match e {
        DatabaseError::Storage(StorageError::Io(io)) => StateError::Io(io),
        DatabaseError::DatabaseAlreadyOpen => StateError::Busy,
        other => StateError::Corrupt(format!("{context}: {other:?}")),
    }
}

fn corrupt<E: fmt::Display>(context: &str, e: E) -> StateError {
    StateError::Corrupt(format!("{context}: {e}"))
}

/// Open a table that must exist. A missing table in an existing record is
/// corruption, not a fresh database — only `open_create` is allowed to create
/// one.
fn required_table(
    txn: &ReadTransaction,
    definition: TableDefinition<&'static str, &'static [u8]>,
    name: &str,
) -> crate::Result<ReadOnlyTable<&'static str, &'static [u8]>> {
    txn.open_table(definition)
        .map_err(|e| corrupt(&format!("open {name} table"), e))
}

/// One meta row's bytes. Absence is corruption: a record is either whole or
/// unusable, and a reader must not invent a value for a missing field.
fn meta_bytes(
    tbl: &ReadOnlyTable<&'static str, &'static [u8]>,
    key: &str,
) -> crate::Result<Vec<u8>> {
    tbl.get(key)
        .map_err(|e| corrupt(&format!("read meta row {key}"), e))?
        .ok_or_else(|| StateError::Corrupt(format!("state has no meta row {key:?}")))
        .map(|raw| raw.value().to_vec())
}

/// Decode a row from bytes the table handed us.
fn row<T: DeserializeOwned>(key: &str, bytes: &[u8]) -> crate::Result<T> {
    decode_row(bytes).map_err(|e| StateError::Corrupt(format!("meta row {key:?}: {e}")))
}

/// Decode and validate all five meta rows from one read transaction.
fn read_meta_of(handle: &Handle) -> crate::Result<MetaRows> {
    let txn = handle.begin_read()?;
    let tbl = required_table(&txn, META_TBL, "meta")?;

    let schema = row(META_SCHEMA, &meta_bytes(&tbl, META_SCHEMA)?)?;
    if schema != STATE_VERSION {
        return Err(StateError::VersionMismatch {
            found: schema,
            expected: STATE_VERSION,
        });
    }
    let config_revision = row(
        META_CONFIG_REVISION,
        &meta_bytes(&tbl, META_CONFIG_REVISION)?,
    )?;
    if config_revision != CONFIG_REVISION {
        return Err(StateError::ConfigRevisionMismatch {
            found: config_revision,
            expected: CONFIG_REVISION,
        });
    }

    Ok(MetaRows {
        schema,
        config_revision,
        fingerprint: row(META_FINGERPRINT, &meta_bytes(&tbl, META_FINGERPRINT)?)?,
        target: row(META_TARGET, &meta_bytes(&tbl, META_TARGET)?)?,
        session_end_ns: row(META_SESSION_END, &meta_bytes(&tbl, META_SESSION_END)?)?,
    })
}

/// Confirm a record is a whole one this build may read: all three tables
/// exist and the two gates agree. The table check and the meta read are
/// separate transactions but both happen before the handle is handed to a
/// caller. A v1 record has no `manifests` table, so it is refused here.
fn validate(handle: &Handle) -> crate::Result<()> {
    {
        let txn = handle.begin_read()?;
        let _ = required_table(&txn, META_TBL, "meta")?;
        let _ = required_table(&txn, FILES_TBL, "files")?;
        let _ = required_table(&txn, MANIFESTS_TBL, "manifests")?;
    }
    let _ = read_meta_of(handle)?;
    Ok(())
}

impl StateDb {
    /// Open an existing record read-only and validate it.
    ///
    /// The sidecar is tried **before** redb: a writer holding it makes this
    /// return [`StateError::Busy`] without ever entering redb's blocking open.
    /// Multiple readers share the sidecar and may open at once.
    pub fn open_existing(game_dir: &Path) -> crate::Result<Self> {
        let path = state_path(game_dir);
        if !path.is_file() {
            return Err(StateError::Io(io::Error::new(
                io::ErrorKind::NotFound,
                format!("resume state {} not found", path.display()),
            )));
        }
        let lock = match try_lock_sidecar(&path, true)? {
            SidecarLock::Held(file) => Some(file),
            SidecarLock::Taken => return Err(StateError::Busy),
            SidecarLock::Unsupported => None,
        };
        let db = builder()
            .open_read_only(&path)
            .map_err(|e| map_db_error("open resume state", e))?;
        let db = Self {
            handle: Handle::ReadOnly(db),
            lock,
            path,
        };
        validate(&db.handle)?;
        Ok(db)
    }

    /// Open a record for writing, creating all three tables if needed.
    /// Existing rows are preserved, so this is also how a writer reopens a
    /// record it is about to update.
    pub fn open_create(game_dir: &Path) -> crate::Result<Self> {
        let path = state_path(game_dir);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let lock = match try_lock_sidecar(&path, false)? {
            SidecarLock::Held(file) => Some(file),
            SidecarLock::Taken => return Err(StateError::Busy),
            SidecarLock::Unsupported => None,
        };
        let db = builder()
            .create(&path)
            .map_err(|e| map_db_error("create resume state", e))?;
        // All three tables are touched in one committed transaction: a fresh
        // file has the same shape as one that has already recorded rows.
        let mut txn = db
            .begin_write()
            .map_err(|e| StateError::Corrupt(format!("begin state create: {e}")))?;
        txn.set_durability(Durability::Immediate)
            .map_err(|e| StateError::Corrupt(format!("set state durability: {e}")))?;
        {
            let _ = txn
                .open_table(META_TBL)
                .map_err(|e| corrupt("create meta table", e))?;
            let _ = txn
                .open_table(FILES_TBL)
                .map_err(|e| corrupt("create files table", e))?;
            let _ = txn
                .open_table(MANIFESTS_TBL)
                .map_err(|e| corrupt("create manifests table", e))?;
        }
        txn.commit()
            .map_err(|e| StateError::Corrupt(format!("commit state create: {e}")))?;
        Ok(Self {
            handle: Handle::Writable(db),
            lock,
            path,
        })
    }

    /// The decoded meta row, after both gates have been checked.
    pub fn read_meta(&self) -> crate::Result<MetaRows> {
        read_meta_of(&self.handle)
    }

    /// Every verified row, from **one** read transaction.
    ///
    /// A stat-guard pass over hundreds of files must not open a transaction
    /// per file: one snapshot gives every answer from the same committed state,
    /// exactly as girsync's `EntriesSnapshot` does.
    pub fn snapshot_files(&self) -> crate::Result<Vec<(String, crate::VerifiedRow)>> {
        let txn = self.handle.begin_read()?;
        let tbl = required_table(&txn, FILES_TBL, "files")?;
        let mut rows = Vec::new();
        for kv in tbl.iter().map_err(|e| corrupt("iterate file rows", e))? {
            let (key, value) = kv.map_err(|e| corrupt("read file row", e))?;
            let row = decode_row(value.value())
                .map_err(|e| StateError::Corrupt(format!("file row {:?}: {e}", key.value())))?;
            rows.push((key.value().to_string(), row));
        }
        Ok(rows)
    }

    /// Every recorded manifest identity, from one read transaction.
    ///
    /// Keys are `"<family>:<subsystem>"`; the family and subsystem are also
    /// carried inside each decoded value, so a reader can gate rows by the
    /// same identity the writer stored without re-parsing the key.
    pub fn snapshot_manifests(&self) -> crate::Result<Vec<crate::ManifestIdentity>> {
        let txn = self.handle.begin_read()?;
        let tbl = required_table(&txn, MANIFESTS_TBL, "manifests")?;
        let mut rows = Vec::new();
        for kv in tbl
            .iter()
            .map_err(|e| corrupt("iterate manifest rows", e))?
        {
            let (key, value) = kv.map_err(|e| corrupt("read manifest row", e))?;
            let identity = decode_row(value.value())
                .map_err(|e| StateError::Corrupt(format!("manifest row {:?}: {e}", key.value())))?;
            rows.push(identity);
        }
        Ok(rows)
    }

    /// Close the handle and sidecar, then remove both files.
    ///
    /// A record is discarded only after the handle is dropped, so nothing
    /// outlives the file on Windows. Not-found is success: a caller that
    /// discards a record which another path already removed has still achieved
    /// the goal. Delete failures are best-effort at the call site by contract.
    pub fn discard(self) -> crate::Result<()> {
        let Self { handle, lock, path } = self;
        drop(handle);
        drop(lock);
        remove_if_exists(&path)?;
        remove_if_exists(&lock_sidecar_path(&path))?;
        Ok(())
    }

    /// Start a batched write handle with the default commit policy.
    pub fn begin_write(&mut self) -> crate::Result<StateWrite<'_>> {
        StateWrite::new(self.handle.writable()?)
    }

    /// Start a batched write handle with explicit thresholds. The durability
    /// is always [`Durability::Immediate`]; only the thresholds vary.
    pub fn begin_write_with(&mut self, limits: CommitLimits) -> crate::Result<StateWrite<'_>> {
        StateWrite::with_limits(self.handle.writable()?, limits)
    }

    /// Start a pinned write handle with the default thresholds: no batch
    /// threshold commits anything, so every mutation waits for the explicit
    /// [`commit`](StateWrite::commit) and the batch is all-or-nothing. This
    /// is the handle a roll is stored through — new manifest digests and
    /// the row removals they invalidate in one transaction.
    pub fn begin_write_pinned(&mut self) -> crate::Result<StateWrite<'_>> {
        let mut write = StateWrite::new(self.handle.writable()?)?;
        write.pin();
        Ok(write)
    }
}

fn remove_if_exists(path: &Path) -> crate::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(StateError::Io(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::write::CommitLimits;
    use crate::{Fingerprint, TargetIdentity};

    fn temp_dir(name: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "girpr-fast-resume-db-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    struct Fixture(PathBuf);

    impl Fixture {
        fn new(name: &str) -> Self {
            Self(temp_dir(name))
        }

        fn db(&self) -> StateDb {
            StateDb::open_create(&self.0).unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fingerprint() -> Fingerprint {
        Fingerprint {
            biz: "biz".into(),
            audio: Vec::new(),
            audio_explicit: false,
            include: Vec::new(),
            exclude: Vec::new(),
            max_files: None,
            max_delete_bytes: None,
            max_download_bytes: None,
            max_write_bytes: None,
            max_verified_download_bytes: None,
            max_verified_write_bytes: None,
            max_ram_bytes: None,
            repair_mode: "inplace".into(),
            repair_mode_explicit: false,
            with_persistent: false,
            check_only: false,
            purge_only: false,
            dry_run: false,
            print_plan: false,
            scan: false,
            purge_before: false,
            purge_after: false,
            fail_fast: false,
            plan_out_requested: false,
            persistent_dispatch_override: false,
        }
    }

    fn target() -> TargetIdentity {
        TargetIdentity {
            biz: "biz".into(),
            branch: "main".into(),
            package_id: "p".into(),
            latest_tag: "t".into(),
            latest_build_tag: "t".into(),
            diff_tags: Vec::new(),
            exe_file_name: "g.exe".into(),
            default_download_mode: "mode".into(),
            audio_scan_dir: String::new(),
            audio_res_dir: String::new(),
            audio_cache_dir: String::new(),
            audio: Vec::new(),
            ignore: Vec::new(),
            blacklist: Vec::new(),
            deprecated_list_hash: String::new(),
            dispatch: None,
        }
    }

    fn seed(db: &mut StateDb) {
        let mut w = db.begin_write().unwrap();
        w.put_meta_schema(STATE_VERSION).unwrap();
        w.put_meta_config_revision(CONFIG_REVISION).unwrap();
        w.put_meta_fingerprint(&fingerprint()).unwrap();
        w.put_meta_target(&target()).unwrap();
        w.put_meta_session_end_ns(123).unwrap();
        w.commit().unwrap();
    }

    #[test]
    fn the_sidecar_name_is_exactly_the_one_in_the_plan() {
        assert_eq!(
            lock_sidecar_path(Path::new("root/sub/girpr_fast_resume.redb")),
            PathBuf::from("root/sub/girpr_fast_resume.redb-lock")
        );
        assert_eq!(
            lock_sidecar_path(&state_path(Path::new("root"))),
            PathBuf::from("root/girpr_fast_resume.redb-lock")
        );
    }

    #[test]
    fn a_second_exclusive_open_is_refused_without_blocking() {
        let fixture = Fixture::new("busy");
        let mut db = fixture.db();
        seed(&mut db);
        drop(db);
        let held = try_lock_sidecar(&state_path(&fixture.0), false).unwrap();
        assert!(matches!(held, SidecarLock::Held(_)));
        assert!(matches!(
            StateDb::open_existing(&fixture.0),
            Err(StateError::Busy)
        ));
        assert!(matches!(
            StateDb::open_create(&fixture.0),
            Err(StateError::Busy)
        ));
        drop(held);
        assert!(StateDb::open_existing(&fixture.0).is_ok());
    }

    #[test]
    fn a_missing_record_is_an_io_not_found() {
        let fixture = Fixture::new("missing");
        assert!(matches!(
            StateDb::open_existing(&fixture.0),
            Err(StateError::Io(e)) if e.kind() == io::ErrorKind::NotFound
        ));
    }

    #[test]
    fn an_unknown_state_version_is_rejected_separately() {
        let fixture = Fixture::new("version");
        let mut db = fixture.db();
        seed(&mut db);
        {
            let mut w = db.begin_write().unwrap();
            w.put_meta_schema(STATE_VERSION + 1).unwrap();
            w.commit().unwrap();
        }
        drop(db);
        match StateDb::open_existing(&fixture.0) {
            Err(StateError::VersionMismatch { found, expected }) => {
                assert_eq!(found, STATE_VERSION + 1);
                assert_eq!(expected, STATE_VERSION);
            }
            Err(e) => panic!("expected VersionMismatch, got {e:?}"),
            Ok(_) => panic!("expected VersionMismatch, got Ok"),
        }
    }

    #[test]
    fn a_config_revision_mismatch_is_reported_separately() {
        let fixture = Fixture::new("revision");
        let mut db = fixture.db();
        seed(&mut db);
        {
            let mut w = db.begin_write().unwrap();
            w.put_meta_config_revision(CONFIG_REVISION + 7).unwrap();
            w.commit().unwrap();
        }
        drop(db);
        match StateDb::open_existing(&fixture.0) {
            Err(StateError::ConfigRevisionMismatch { found, expected }) => {
                assert_eq!(found, CONFIG_REVISION + 7);
                assert_eq!(expected, CONFIG_REVISION);
            }
            Err(e) => panic!("expected ConfigRevisionMismatch, got {e:?}"),
            Ok(_) => panic!("expected ConfigRevisionMismatch, got Ok"),
        }
    }

    #[test]
    fn reading_meta_files_and_manifests_roundtrips_through_disk() {
        let fixture = Fixture::new("roundtrip");
        let mut db = fixture.db();
        seed(&mut db);
        {
            let mut w = db
                .begin_write_with(CommitLimits {
                    max_ops: 4,
                    ..CommitLimits::quiet()
                })
                .unwrap();
            w.put_file(
                "a",
                crate::VerifiedRow {
                    rec: crate::VerifiedRec {
                        size: 1,
                        mtime_ns: -9,
                    },
                    subsystem: "en-us".into(),
                },
            )
            .unwrap();
            w.put_file(
                "b",
                crate::VerifiedRow {
                    rec: crate::VerifiedRec {
                        size: 2,
                        mtime_ns: 9,
                    },
                    subsystem: "patch".into(),
                },
            )
            .unwrap();
            w.put_manifest(&crate::ManifestIdentity {
                family: crate::ManifestFamily::Chunk,
                subsystem: "en-us".into(),
                digest: "build=7".into(),
            })
            .unwrap();
            w.put_manifest(&crate::ManifestIdentity {
                family: crate::ManifestFamily::Patch,
                subsystem: "patch".into(),
                digest: "patch=9".into(),
            })
            .unwrap();
            w.commit().unwrap();
        }
        drop(db);
        let db = StateDb::open_existing(&fixture.0).unwrap();
        let meta = db.read_meta().unwrap();
        assert_eq!(meta.schema, STATE_VERSION);
        assert_eq!(meta.config_revision, CONFIG_REVISION);
        assert_eq!(meta.session_end_ns, 123);
        assert_eq!(meta.fingerprint, fingerprint());
        assert_eq!(meta.target, target());

        let mut rows = db.snapshot_files().unwrap();
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            rows,
            vec![
                (
                    "a".into(),
                    crate::VerifiedRow {
                        rec: crate::VerifiedRec {
                            size: 1,
                            mtime_ns: -9
                        },
                        subsystem: "en-us".into(),
                    }
                ),
                (
                    "b".into(),
                    crate::VerifiedRow {
                        rec: crate::VerifiedRec {
                            size: 2,
                            mtime_ns: 9
                        },
                        subsystem: "patch".into(),
                    }
                ),
            ]
        );

        let mut manifests = db.snapshot_manifests().unwrap();
        manifests.sort_by_key(|identity| identity.key());
        assert_eq!(
            manifests,
            vec![
                crate::ManifestIdentity {
                    family: crate::ManifestFamily::Chunk,
                    subsystem: "en-us".into(),
                    digest: "build=7".into(),
                },
                crate::ManifestIdentity {
                    family: crate::ManifestFamily::Patch,
                    subsystem: "patch".into(),
                    digest: "patch=9".into(),
                },
            ]
        );
    }

    #[test]
    fn discard_closes_and_removes_both_files() {
        let fixture = Fixture::new("discard");
        let mut db = fixture.db();
        seed(&mut db);
        let path = state_path(&fixture.0);
        let lock_path = lock_sidecar_path(&path);
        assert!(path.exists());
        assert!(lock_path.exists());
        db.discard().unwrap();
        assert!(!path.exists());
        assert!(!lock_path.exists());
    }
}
