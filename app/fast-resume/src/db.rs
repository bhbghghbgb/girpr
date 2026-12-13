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

use girpr_redb_batch::ReadableDb;
use redb::{
    Builder, Database, DatabaseError, Durability, ReadOnlyDatabase, ReadOnlyTable, ReadTransaction,
    ReadableTable, StorageError, TableDefinition, TableError, TransactionError,
};
use serde::de::DeserializeOwned;
use std::fmt;
use std::fs::File;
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
            Handle::ReadOnly(db) => db
                .begin_read()
                .map_err(|e| transaction_error("begin state read", e)),
            Handle::Writable(db) => db
                .begin_read()
                .map_err(|e| transaction_error("begin state read", e)),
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

/// What a non-blocking attempt to take the sidecar lock found, from the
/// shared batched-storage leaf.
pub(crate) use girpr_redb_batch::SidecarLock;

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
    girpr_redb_batch::sidecar_path(state_path)
}

/// Whether the state sidecar can be taken exclusively right now.
///
/// A caller deciding whether a discard may proceed asks this first: a sidecar
/// held by another run means that run still owns the state, so the delete must
/// be skipped (with a warning) rather than forced. An I/O error on the probe is
/// also answered `false` — absence of evidence is not a licence to delete.
/// The probe never creates the sidecar: an absent sidecar is simply free, so
/// a read-only run pointing this at a fresh install writes nothing.
pub fn sidecar_is_free(state_path: &Path) -> bool {
    matches!(
        try_lock_sidecar(state_path, false, false),
        Ok(SidecarLock::Held(_)) | Ok(SidecarLock::Unsupported) | Ok(SidecarLock::Absent)
    )
}

/// Remove a record at `state_path` and its sidecar while holding the
/// sidecar lock exclusively, so no other run can open the record between
/// the decision to discard and the delete.
///
/// The database is removed first and the sidecar second, both under the
/// lock: a run that reaches the sidecar afterwards finds no lock to take
/// and no database to open, and a run refused while the lock is held has
/// opened nothing that this delete can unlink under it. A sidecar held by
/// another run answers [`StateError::Busy`] and removes nothing; a delete
/// failure answers the I/O error with whatever could not be removed left
/// in place. A record that is already absent is success and creates
/// nothing. On a filesystem without file locking there is no lock to
/// hold, and the deletes proceed unlocked exactly as before.
pub fn discard_state_record(state_path: &Path) -> crate::Result<()> {
    let sidecar = lock_sidecar_path(state_path);
    if !state_path.exists() && !sidecar.exists() {
        return Ok(());
    }
    let lock = match try_lock_sidecar(state_path, false, true)? {
        SidecarLock::Held(file) => Some(file),
        SidecarLock::Taken => return Err(StateError::Busy),
        SidecarLock::Unsupported | SidecarLock::Absent => None,
    };
    remove_if_exists(state_path)?;
    remove_if_exists(&sidecar)?;
    drop(lock);
    Ok(())
}

/// Try to take the sidecar lock without waiting, through the shared
/// batched-storage leaf. When `create` is set the file is created if
/// absent; a probe that must not write passes `create = false` and gets
/// [`SidecarLock::Absent`] for a missing file instead of creating one.
/// The OS drops the lock when the process ends, including when it is
/// killed. An I/O failure arrives as [`StateError::Io`], as it did when
/// this crate took the lock itself.
pub(crate) fn try_lock_sidecar(
    state_path: &Path,
    shared: bool,
    create: bool,
) -> crate::Result<SidecarLock> {
    girpr_redb_batch::try_lock_sidecar(state_path, shared, create).map_err(StateError::Io)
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

/// Classify a storage failure from a read path. A genuine I/O error (a disk
/// that cannot be read, a permission refusal) stays [`StateError::Io`] so the
/// caller can class it as an environment failure; everything else means the
/// stored bytes cannot be trusted and stays corrupt. The I/O kind still
/// separates the two inside `Io`: the database layer reports a file that is
/// not a database (bad header, truncated) as `InvalidData`/`UnexpectedEof`.
fn storage_error(context: &str, e: StorageError) -> StateError {
    match e {
        StorageError::Io(io) => StateError::Io(io),
        other => StateError::Corrupt(format!("{context}: {other}")),
    }
}

/// [`storage_error`] for a table-open failure: a missing or mistyped table is
/// corruption, a storage failure keeps the classification above.
fn table_error(context: &str, e: TableError) -> StateError {
    match e {
        TableError::Storage(storage) => storage_error(context, storage),
        other => StateError::Corrupt(format!("{context}: {other}")),
    }
}

/// [`storage_error`] for a read-transaction failure.
fn transaction_error(context: &str, e: TransactionError) -> StateError {
    match e {
        TransactionError::Storage(storage) => storage_error(context, storage),
        other => StateError::Corrupt(format!("{context}: {other}")),
    }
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
        .map_err(|e| table_error(&format!("open {name} table"), e))
}

/// One meta row's bytes. Absence is corruption: a record is either whole or
/// unusable, and a reader must not invent a value for a missing field.
fn meta_bytes(
    tbl: &ReadOnlyTable<&'static str, &'static [u8]>,
    key: &str,
) -> crate::Result<Vec<u8>> {
    tbl.get(key)
        .map_err(|e| storage_error(&format!("read meta row {key}"), e))?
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

/// The decoded contents of a record that passed validation at open: the
/// meta rows, every verified file row and every manifest identity, exactly
/// as the validation reads decoded them. A caller that needs the rows takes
/// them from here instead of decoding the record a second time.
pub struct ValidatedRecord {
    pub meta: MetaRows,
    pub files: Vec<(String, crate::VerifiedRow)>,
    pub manifests: Vec<crate::ManifestIdentity>,
}

/// Confirm a record is a whole one this build may read: all three tables
/// exist, the two gates agree, and every `files`/`manifests` row decodes.
/// The table check and the meta read are separate transactions but both
/// happen before the handle is handed to a caller. A v1 record has no
/// `manifests` table, so it is refused here; a record with one undecodable
/// row is refused here too, so the failure surfaces at open — where the
/// caller can discard-and-start-fresh — and not mid-run at snapshot time.
/// The decoded rows are returned, not discarded, so the caller reuses the
/// one decode validation already paid for.
fn validate(db: &StateDb) -> crate::Result<ValidatedRecord> {
    {
        let txn = db.handle.begin_read()?;
        let _ = required_table(&txn, META_TBL, "meta")?;
        let _ = required_table(&txn, FILES_TBL, "files")?;
        let _ = required_table(&txn, MANIFESTS_TBL, "manifests")?;
    }
    Ok(ValidatedRecord {
        meta: read_meta_of(&db.handle)?,
        files: db.snapshot_files()?,
        manifests: db.snapshot_manifests()?,
    })
}

/// Whether all three tables already exist in `db`, from one read transaction.
/// A missing table reports `false` rather than an error — the caller creates
/// it — while any other failure to open a table is corruption, worded and
/// classified exactly as the creating transaction worded it.
fn tables_exist(db: &Database) -> crate::Result<bool> {
    let txn = db
        .begin_read()
        .map_err(|e| StateError::Corrupt(format!("begin state create: {e}")))?;
    for (definition, name) in [
        (META_TBL, "meta"),
        (FILES_TBL, "files"),
        (MANIFESTS_TBL, "manifests"),
    ] {
        match txn.open_table(definition) {
            Ok(_) => {}
            Err(TableError::TableDoesNotExist(_)) => return Ok(false),
            Err(e) => return Err(corrupt(&format!("create {name} table"), e)),
        }
    }
    Ok(true)
}

/// Resolve the durability a relaxed request commits with. Only a build
/// carrying the test-support feature (this crate's own tests included)
/// may lower a commit to [`Durability::None`]; every other build —
/// production included — resolves [`Durability::Immediate`] whatever was
/// requested, so a shipped handle cannot commit undurably through this
/// seam even if a caller asks it to.
fn durability_for(relaxed: bool) -> Durability {
    #[cfg(any(test, feature = "test-support"))]
    if relaxed {
        return Durability::None;
    }
    #[cfg(not(any(test, feature = "test-support")))]
    let _ = relaxed;
    Durability::Immediate
}

impl StateDb {
    /// Open an existing record read-only and validate it, returning the
    /// decoded contents the validation read alongside the handle.
    ///
    /// The sidecar is tried **before** redb: a writer holding it makes this
    /// return [`StateError::Busy`] without ever entering redb's blocking open.
    /// Multiple readers share the sidecar and may open at once. The returned
    /// rows are the snapshot validation decoded under that shared sidecar, so
    /// a caller that needs them does not decode the record again.
    pub fn open_existing_validated(game_dir: &Path) -> crate::Result<(Self, ValidatedRecord)> {
        let path = state_path(game_dir);
        if !path.is_file() {
            return Err(StateError::Io(io::Error::new(
                io::ErrorKind::NotFound,
                format!("resume state {} not found", path.display()),
            )));
        }
        // A read-only open is a probe, not a writer: it must not create the
        // sidecar. An absent sidecar simply means no writer ever created
        // one, so this open proceeds without a shared lock.
        let lock = match try_lock_sidecar(&path, true, false)? {
            SidecarLock::Held(file) => Some(file),
            SidecarLock::Taken => return Err(StateError::Busy),
            SidecarLock::Unsupported | SidecarLock::Absent => None,
        };
        let db = builder()
            .open_read_only(&path)
            .map_err(|e| map_db_error("open resume state", e))?;
        let db = Self {
            handle: Handle::ReadOnly(db),
            lock,
            path,
        };
        let validated = validate(&db)?;
        Ok((db, validated))
    }

    /// Open an existing record read-only and validate it, discarding the
    /// decoded rows. A caller that needs the rows opens with
    /// [`open_existing_validated`](Self::open_existing_validated) instead of
    /// decoding the record twice.
    pub fn open_existing(game_dir: &Path) -> crate::Result<Self> {
        Ok(Self::open_existing_validated(game_dir)?.0)
    }

    /// Open a record for writing, creating all three tables if needed.
    /// Existing rows are preserved, so this is also how a writer reopens a
    /// record it is about to update. The table-creation transaction, when
    /// one is needed, commits durably.
    pub fn open_create(game_dir: &Path) -> crate::Result<Self> {
        Self::open_create_with_durability(game_dir, Durability::Immediate)
    }

    /// Open a record for writing like [`open_create`](Self::open_create),
    /// resolving the table-creation commit's durability from `relaxed`
    /// through the private `durability_for` rule: a test-support build
    /// asked to relax creates the tables without syncing, which is what
    /// a suite arranging a record it is about to fill wants. The
    /// production caller passes `false`, and every shipped build
    /// resolves durable regardless (see the private `durability_for`
    /// rule).
    pub fn open_create_with_relaxation(game_dir: &Path, relaxed: bool) -> crate::Result<Self> {
        Self::open_create_with_durability(game_dir, durability_for(relaxed))
    }

    fn open_create_with_durability(game_dir: &Path, durability: Durability) -> crate::Result<Self> {
        let path = state_path(game_dir);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let lock = match try_lock_sidecar(&path, false, true)? {
            SidecarLock::Held(file) => Some(file),
            SidecarLock::Taken => return Err(StateError::Busy),
            SidecarLock::Unsupported | SidecarLock::Absent => None,
        };
        let db = builder()
            .create(&path)
            .map_err(|e| map_db_error("create resume state", e))?;
        // All three tables are touched in one committed transaction: a fresh
        // file has the same shape as one that has already recorded rows. A
        // file that already has all three tables skips that transaction:
        // opening the existing tables changes nothing, and every commit this
        // crate has ever made is already durable, so there is no committed
        // state an empty commit could flush. Only a file missing a table —
        // fresh, or from before a table existed — takes the creating
        // transaction. The exclusive sidecar is held throughout, so the
        // probe and the transaction cannot interleave with another writer.
        if !tables_exist(&db)? {
            let mut txn = db
                .begin_write()
                .map_err(|e| StateError::Corrupt(format!("begin state create: {e}")))?;
            txn.set_durability(durability)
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
        }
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
        for kv in tbl
            .iter()
            .map_err(|e| storage_error("iterate file rows", e))?
        {
            let (key, value) = kv.map_err(|e| storage_error("read file row", e))?;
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
            .map_err(|e| storage_error("iterate manifest rows", e))?
        {
            let (key, value) = kv.map_err(|e| storage_error("read manifest row", e))?;
            let identity = decode_row(value.value())
                .map_err(|e| StateError::Corrupt(format!("manifest row {:?}: {e}", key.value())))?;
            rows.push(identity);
        }
        Ok(rows)
    }

    /// Close the handle, then remove both files while still holding the
    /// sidecar lock.
    ///
    /// The database handle is dropped first, so nothing outlives the file
    /// on Windows; the sidecar lock is held across both deletes (database
    /// first, sidecar second), so another run cannot open the record in
    /// between and have it unlinked under it. Not-found is success: a
    /// caller that discards a record which another path already removed
    /// has still achieved the goal. A delete failure is reported, with
    /// the sidecar left in place whenever the database could not be
    /// removed.
    pub fn discard(self) -> crate::Result<()> {
        let Self { handle, lock, path } = self;
        drop(handle);
        remove_if_exists(&path)?;
        remove_if_exists(&lock_sidecar_path(&path))?;
        drop(lock);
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

    /// Start a pinned write handle like
    /// [`begin_write_pinned`](Self::begin_write_pinned), resolving its
    /// commit durability from `relaxed` through the private
    /// `durability_for` rule: a test-support build asked to relax holds
    /// the whole batch for its one commit without syncing, which is
    /// what a suite driving whole runs against a record it rebuilds
    /// every time wants. Pinning is unchanged — the batch still lands
    /// together or not at all. The production caller passes `false`,
    /// and every shipped build resolves durable regardless (see the
    /// private `durability_for` rule).
    pub fn begin_write_pinned_with_relaxation(
        &mut self,
        relaxed: bool,
    ) -> crate::Result<StateWrite<'_>> {
        let mut write = StateWrite::new(self.handle.writable()?)?;
        write.pin();
        #[cfg(any(test, feature = "test-support"))]
        match durability_for(relaxed) {
            Durability::Immediate => {}
            durability => write.set_durability(durability)?,
        }
        #[cfg(not(any(test, feature = "test-support")))]
        let _ = relaxed;
        Ok(write)
    }

    /// Start a write handle for arranging fixture state in a test: the
    /// default thresholds, but commits that are not durable
    /// ([`Durability::None`]). The rows exist only so the case under test
    /// can run, they are rebuilt on every run, and no crash is being
    /// exercised through them — so a fixture commit need not pay for a
    /// sync. A handle from [`begin_write`](Self::begin_write) is
    /// unaffected and still resolves the production policy.
    #[cfg(any(test, feature = "test-support"))]
    pub fn begin_write_fixture(&mut self) -> crate::Result<StateWrite<'_>> {
        let mut write = StateWrite::new(self.handle.writable()?)?;
        write.set_durability(Durability::None)?;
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
            update_trusted: false,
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
        let mut w = db.begin_write_fixture().unwrap();
        w.put_meta_schema(STATE_VERSION).unwrap();
        w.put_meta_config_revision(CONFIG_REVISION).unwrap();
        w.put_meta_fingerprint(&fingerprint()).unwrap();
        w.put_meta_target(&target()).unwrap();
        w.put_meta_session_end_ns(123).unwrap();
        w.commit().unwrap();
    }

    /// The fixture handle starts with non-durable commits and lands its
    /// rows, while a production handle opened afterwards resolves the
    /// durable policy again: lowering one fixture never leaks into the
    /// next write.
    #[test]
    fn a_fixture_write_starts_non_durable_and_the_next_write_still_starts_durable() {
        let fixture = Fixture::new("fixture_write");
        let mut db = fixture.db();
        let mut w = db.begin_write_fixture().unwrap();
        assert!(matches!(w.durability(), Durability::None));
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
        w.commit().unwrap();
        assert_eq!(
            db.snapshot_files().unwrap().len(),
            1,
            "the fixture rows land"
        );

        let w = db.begin_write().unwrap();
        assert!(
            matches!(w.durability(), Durability::Immediate),
            "a fresh handle resolves the production policy again"
        );
        w.commit().unwrap();
    }

    /// A relaxed pinned handle starts non-durable where the seam exists
    /// (this crate's tests carry it), an unrelaxed one starts durable,
    /// and the production pinned handle is durable either way: the
    /// request alone never weakens a handle that did not ask.
    #[test]
    fn a_relaxed_pinned_write_starts_non_durable_and_an_unrelaxed_one_durable() {
        let fixture = Fixture::new("relaxed_pinned");
        let mut db = fixture.db();
        let relaxed = db.begin_write_pinned_with_relaxation(true).unwrap();
        assert!(
            matches!(relaxed.durability(), Durability::None),
            "a relaxed pinned handle commits without syncing"
        );
        drop(relaxed);
        let durable = db.begin_write_pinned_with_relaxation(false).unwrap();
        assert!(
            matches!(durable.durability(), Durability::Immediate),
            "an unrelaxed pinned handle commits durably"
        );
        drop(durable);
        let production = db.begin_write_pinned().unwrap();
        assert!(
            matches!(production.durability(), Durability::Immediate),
            "the production pinned handle is durable"
        );
    }

    /// A relaxed open creates the tables exactly like a durable one —
    /// the rows land and validate; only the creation commit's sync is
    /// relaxed, never the record's shape.
    #[test]
    fn a_relaxed_open_create_still_creates_a_valid_record() {
        let fixture = Fixture::new("relaxed_open");
        drop(StateDb::open_create_with_relaxation(&fixture.0, true).unwrap());
        let mut db = StateDb::open_create(&fixture.0).unwrap();
        seed(&mut db);
        drop(db);
        let (_db, validated) = StateDb::open_existing_validated(&fixture.0).unwrap();
        assert_eq!(validated.meta.session_end_ns, 123);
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
        let held = try_lock_sidecar(&state_path(&fixture.0), false, true).unwrap();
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
            let mut w = db.begin_write_fixture().unwrap();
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
            let mut w = db.begin_write_fixture().unwrap();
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

    /// Write one row's bytes directly, bypassing the row codec, so a test can
    /// plant the truncated/garbage row a crashed or torn write would leave.
    fn insert_raw_row(
        dir: &Path,
        definition: TableDefinition<&'static str, &'static [u8]>,
        key: &str,
        bytes: &[u8],
    ) {
        let db = builder().create(state_path(dir)).unwrap();
        let mut txn = db.begin_write().unwrap();
        txn.set_durability(Durability::None).unwrap();
        {
            let mut tbl = txn.open_table(definition).unwrap();
            tbl.insert(key, bytes).unwrap();
        }
        txn.commit().unwrap();
    }

    #[test]
    fn a_corrupt_file_row_is_rejected_at_open() {
        let fixture = Fixture::new("corrupt_file_row");
        let mut db = fixture.db();
        seed(&mut db);
        drop(db);
        insert_raw_row(&fixture.0, FILES_TBL, "bad.dat", b"garbage");
        assert!(
            matches!(
                StateDb::open_existing(&fixture.0),
                Err(StateError::Corrupt(_))
            ),
            "an undecodable file row must refuse the open, not surface later"
        );
    }

    #[test]
    fn a_corrupt_manifest_row_is_rejected_at_open() {
        let fixture = Fixture::new("corrupt_manifest_row");
        let mut db = fixture.db();
        seed(&mut db);
        drop(db);
        insert_raw_row(&fixture.0, MANIFESTS_TBL, "chunk:x", b"garbage");
        assert!(
            matches!(
                StateDb::open_existing(&fixture.0),
                Err(StateError::Corrupt(_))
            ),
            "an undecodable manifest row must refuse the open, not surface later"
        );
    }

    #[test]
    fn a_whole_file_garbage_record_is_invalid_data_io() {
        let fixture = Fixture::new("garbage_file");
        std::fs::write(state_path(&fixture.0), b"not a database").unwrap();
        match StateDb::open_existing(&fixture.0) {
            Err(StateError::Io(e)) => assert!(
                matches!(
                    e.kind(),
                    io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
                ),
                "garbage bytes arrive as corrupt-record I/O, got {e:?}"
            ),
            Err(e) => panic!("expected Io garbage, got {e:?}"),
            Ok(_) => panic!("expected Io garbage, got Ok"),
        }
    }

    #[test]
    fn probing_an_absent_sidecar_creates_no_file() {
        let fixture = Fixture::new("probe_absent");
        let path = state_path(&fixture.0);
        assert!(sidecar_is_free(&path), "an absent sidecar is free");
        assert!(
            !lock_sidecar_path(&path).exists(),
            "the probe must not create the sidecar it only asks about"
        );
    }

    #[test]
    fn a_shared_open_creates_no_sidecar_when_absent() {
        let fixture = Fixture::new("shared_no_create");
        let mut db = fixture.db();
        seed(&mut db);
        drop(db);
        let sidecar = lock_sidecar_path(&state_path(&fixture.0));
        std::fs::remove_file(&sidecar).unwrap();
        let db = StateDb::open_existing(&fixture.0).expect("a shared open needs no sidecar file");
        assert!(
            !sidecar.exists(),
            "a read-only open must not create the sidecar"
        );
        drop(db);
    }

    #[test]
    fn storage_io_survives_the_read_path_classification() {
        let denied = || {
            StorageError::Io(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the disk refused the read",
            ))
        };
        assert!(matches!(
            storage_error("read", denied()),
            StateError::Io(e) if e.kind() == io::ErrorKind::PermissionDenied
        ));
        assert!(matches!(
            table_error("open", TableError::Storage(denied())),
            StateError::Io(e) if e.kind() == io::ErrorKind::PermissionDenied
        ));
        assert!(matches!(
            transaction_error("begin", TransactionError::Storage(denied())),
            StateError::Io(e) if e.kind() == io::ErrorKind::PermissionDenied
        ));
        assert!(matches!(
            storage_error("read", StorageError::Corrupted("bad page".into())),
            StateError::Corrupt(_)
        ));
        assert!(matches!(
            table_error("open", TableError::TableDoesNotExist("files".into())),
            StateError::Corrupt(_)
        ));
    }

    #[test]
    fn discard_state_record_removes_both_files_under_the_lock() {
        let fixture = Fixture::new("discard_record");
        let mut db = fixture.db();
        seed(&mut db);
        drop(db);
        let path = state_path(&fixture.0);
        discard_state_record(&path).unwrap();
        assert!(!path.exists());
        assert!(!lock_sidecar_path(&path).exists());
        // Discarding an absent record is success and creates nothing.
        discard_state_record(&path).unwrap();
        assert!(!lock_sidecar_path(&path).exists());
    }

    #[test]
    fn discard_state_record_refuses_while_another_open_holds_the_sidecar() {
        let fixture = Fixture::new("discard_held");
        let held = fixture.db();
        let path = state_path(&fixture.0);
        assert!(matches!(discard_state_record(&path), Err(StateError::Busy)));
        assert!(path.exists(), "a held record is never forced");
        drop(held);
        discard_state_record(&path).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn discard_state_record_reports_an_undeletable_record() {
        let fixture = Fixture::new("discard_undeletable");
        let path = state_path(&fixture.0);
        std::fs::create_dir(&path).unwrap();
        assert!(
            matches!(discard_state_record(&path), Err(StateError::Io(_))),
            "a record that cannot be removed is an error, not a silent pass"
        );
        assert!(path.is_dir(), "the undeletable record is left in place");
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

    /// The validated open hands back the rows its validation decoded, so a
    /// caller never decodes the record a second time to read them.
    #[test]
    fn a_validated_open_returns_the_rows_it_decoded() {
        let fixture = Fixture::new("validated_open");
        let mut db = fixture.db();
        seed(&mut db);
        {
            let mut w = db.begin_write().unwrap();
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
            w.put_manifest(&crate::ManifestIdentity {
                family: crate::ManifestFamily::Chunk,
                subsystem: "en-us".into(),
                digest: "build=7".into(),
            })
            .unwrap();
            w.commit().unwrap();
        }
        drop(db);

        let (_db, validated) = StateDb::open_existing_validated(&fixture.0).unwrap();
        assert_eq!(validated.meta.schema, STATE_VERSION);
        assert_eq!(validated.meta.config_revision, CONFIG_REVISION);
        assert_eq!(validated.meta.session_end_ns, 123);
        assert_eq!(validated.meta.fingerprint, fingerprint());
        assert_eq!(validated.meta.target, target());
        assert_eq!(
            validated.files,
            vec![(
                "a".into(),
                crate::VerifiedRow {
                    rec: crate::VerifiedRec {
                        size: 1,
                        mtime_ns: -9,
                    },
                    subsystem: "en-us".into(),
                }
            )]
        );
        assert_eq!(
            validated.manifests,
            vec![crate::ManifestIdentity {
                family: crate::ManifestFamily::Chunk,
                subsystem: "en-us".into(),
                digest: "build=7".into(),
            }]
        );
    }

    /// A bare `open_create` on a fresh file creates all three tables, so a
    /// validated open fails on the missing meta rows rather than on a
    /// missing table; reopening the record afterwards preserves its rows.
    #[test]
    fn open_create_creates_the_tables_once_and_reopening_preserves_rows() {
        let fixture = Fixture::new("create_once");
        drop(StateDb::open_create(&fixture.0).unwrap());
        match StateDb::open_existing(&fixture.0) {
            Err(StateError::Corrupt(message)) => {
                assert!(message.contains("no meta row"), "{message}")
            }
            Err(e) => panic!("expected Corrupt on missing meta rows, got {e:?}"),
            Ok(_) => panic!("expected Corrupt on missing meta rows, got Ok"),
        }

        let mut db = StateDb::open_create(&fixture.0).unwrap();
        seed(&mut db);
        {
            let mut w = db.begin_write().unwrap();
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
            w.commit().unwrap();
        }
        drop(db);

        let db = StateDb::open_create(&fixture.0).unwrap();
        assert_eq!(
            db.snapshot_files().unwrap(),
            vec![(
                "a".into(),
                crate::VerifiedRow {
                    rec: crate::VerifiedRec {
                        size: 1,
                        mtime_ns: -9,
                    },
                    subsystem: "en-us".into(),
                }
            )]
        );
        assert!(db.snapshot_manifests().unwrap().is_empty());
        drop(db);
        let (_db, validated) = StateDb::open_existing_validated(&fixture.0).unwrap();
        assert_eq!(validated.meta.session_end_ns, 123);
    }

    /// A record missing one table — the shape from before that table
    /// existed — gains the missing table empty from `open_create`, with its
    /// existing tables untouched.
    #[test]
    fn open_create_adds_a_missing_table_without_touching_rows() {
        let fixture = Fixture::new("missing_manifests");
        {
            let db = builder().create(state_path(&fixture.0)).unwrap();
            let mut txn = db.begin_write().unwrap();
            txn.set_durability(Durability::None).unwrap();
            {
                let _ = txn.open_table(META_TBL).unwrap();
                let _ = txn.open_table(FILES_TBL).unwrap();
            }
            txn.commit().unwrap();
        }

        let mut db = StateDb::open_create(&fixture.0).unwrap();
        assert!(
            db.snapshot_manifests().unwrap().is_empty(),
            "the missing manifests table was created empty"
        );
        seed(&mut db);
        drop(db);
        let (_db, validated) = StateDb::open_existing_validated(&fixture.0).unwrap();
        assert_eq!(validated.meta.session_end_ns, 123);
    }
}
