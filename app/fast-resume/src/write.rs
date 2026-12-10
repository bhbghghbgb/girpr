//! [`StateWrite`]: batched per-row mutations, and when they become durable.
//!
//! One write transaction per handle, committed on whichever of the three
//! thresholds in [`CommitLimits`] trips first, plus once more at
//! [`commit`](StateWrite::commit) — unless the handle is
//! [`pin`](StateWrite::pin)ned, in which case no threshold commits anything
//! and only an explicit commit makes the batch visible. A pinned batch is
//! how a multi-row update that must land together (a new manifest digest
//! beside the row drops it invalidates) is kept all-or-nothing: a crash
//! leaves the old digest and the old rows, never the new digest beside
//! stale rows. The thresholds are modelled on girsync's
//! cache write: a file is a row, so a large repair session can record hundreds
//! of rows without an fsync per file. Every commit is durable in production,
//! so a crash between a file's gate and a commit loses a row — one extra
//! verification next time — and can never record an unverified file.
//!
//! Reads through a handle see its own pending writes: a `put_file` followed by
//! `get_file`, or a `put_manifest` followed by `get_manifest`, answers with the
//! row this handle holds, not the last committed state.

use redb::{Database, Durability, ReadableTable, WriteTransaction};
use serde::{Serialize, de::DeserializeOwned};
use std::time::{Duration, Instant};
use tracing::trace;

use crate::db::{
    FILES_TBL, MANIFESTS_TBL, META_CONFIG_REVISION, META_FINGERPRINT, META_SCHEMA,
    META_SESSION_END, META_TARGET, META_TBL,
};
use crate::schema::{Fingerprint, ManifestFamily, ManifestIdentity, TargetIdentity, VerifiedRow};
use crate::{StateError, decode_row, encode_row};

/// How many mutations a [`StateWrite`] batches before committing.
pub const COMMIT_BATCH: usize = 50;

/// How much verified file content a [`StateWrite`] batches before committing.
/// Only `put_file` accumulates bytes; meta rows and removals count toward
/// [`COMMIT_BATCH`] alone.
pub const COMMIT_BYTES: u64 = 256 * 1024 * 1024;

/// How long a [`StateWrite`] goes between commits at most. Bounds progress
/// lost when verification is slow and mutations are infrequent.
pub const COMMIT_INTERVAL: Duration = Duration::from_secs(5);

/// Periodic-commit thresholds for [`StateWrite`]; see the `COMMIT_*` constants.
#[derive(Clone, Copy, Debug)]
pub struct CommitLimits {
    pub max_ops: usize,
    pub max_bytes: u64,
    pub max_interval: Duration,
}

impl Default for CommitLimits {
    fn default() -> Self {
        Self {
            max_ops: COMMIT_BATCH,
            max_bytes: COMMIT_BYTES,
            max_interval: COMMIT_INTERVAL,
        }
    }
}

impl CommitLimits {
    /// [`Default`] with all three thresholds disabled. Used by the crate's
    /// tests when they want to observe a batch without an accidental commit.
    /// Test-only construction like this is the seam tests use to make a
    /// commit observable; no environment variable changes the thresholds a
    /// production handle runs with.
    #[cfg(test)]
    pub(crate) fn quiet() -> Self {
        Self {
            max_ops: usize::MAX,
            max_bytes: u64::MAX,
            max_interval: Duration::from_secs(3600),
        }
    }
}

/// A write's commit policy: the thresholds it batches to and the durability
/// every one of its transactions commits with. The thresholds are chosen
/// once, when the handle opens; the durability is always
/// [`Durability::Immediate`] in production, so no environment or caller
/// choice can turn a production commit into an undurable one.
struct CommitPolicy {
    limits: CommitLimits,
    durability: Durability,
}

impl CommitPolicy {
    fn with_limits(limits: CommitLimits) -> Self {
        Self {
            limits,
            durability: Durability::Immediate,
        }
    }
}

/// Batched writes over one state database. Mutations accumulate in a single
/// write transaction and are committed periodically — every `max_ops`
/// operations, every `max_bytes` of verified content, or every `max_interval`
/// of wall time — plus once more at [`commit`](StateWrite::commit). A
/// [`pin`](StateWrite::pin)ned handle never commits automatically, so its
/// whole batch lands at the explicit commit or not at all.
///
/// A handle that is dropped without committing leaves no rows: the uncommitted
/// transaction is rolled back. Callers that reach a successful gate commit
/// explicitly while the install lock is held.
pub struct StateWrite<'a> {
    db: &'a Database,
    txn: Option<WriteTransaction>,
    policy: CommitPolicy,
    dirty: usize,
    bytes_since_commit: u64,
    last_commit: Instant,
    /// While true, [`note_op`](StateWrite::note_op) never auto-commits: the
    /// whole batch waits for an explicit [`flush`](StateWrite::flush) or
    /// [`commit`](StateWrite::commit).
    pinned: bool,
}

impl<'a> StateWrite<'a> {
    pub(crate) fn new(db: &'a Database) -> crate::Result<Self> {
        Self::with_policy(db, CommitPolicy::with_limits(CommitLimits::default()))
    }

    pub(crate) fn with_limits(db: &'a Database, limits: CommitLimits) -> crate::Result<Self> {
        Self::with_policy(db, CommitPolicy::with_limits(limits))
    }

    fn with_policy(db: &'a Database, policy: CommitPolicy) -> crate::Result<Self> {
        let mut write = Self {
            db,
            txn: None,
            policy,
            dirty: 0,
            bytes_since_commit: 0,
            last_commit: Instant::now(),
            pinned: false,
        };
        write.txn = Some(write.begin_txn()?);
        Ok(write)
    }

    /// Every transaction a handle opens goes through here, so the policy is
    /// applied once and cannot be re-read by accident.
    fn begin_txn(&mut self) -> crate::Result<WriteTransaction> {
        let mut txn = self
            .db
            .begin_write()
            .map_err(|e| StateError::Corrupt(format!("begin state write: {e}")))?;
        txn.set_durability(self.policy.durability)
            .map_err(|e| StateError::Corrupt(format!("set state durability: {e}")))?;
        Ok(txn)
    }

    fn txn(&self) -> crate::Result<&WriteTransaction> {
        self.txn
            .as_ref()
            .ok_or_else(|| StateError::Corrupt("state write transaction is gone".into()))
    }

    fn txn_mut(&mut self) -> crate::Result<&mut WriteTransaction> {
        self.txn
            .as_mut()
            .ok_or_else(|| StateError::Corrupt("state write transaction is gone".into()))
    }

    /// One meta row's bytes from this handle's own transaction, or `None`.
    pub fn get_meta<T: DeserializeOwned>(&self, key: &str) -> crate::Result<Option<T>> {
        let tbl = self
            .txn()?
            .open_table(META_TBL)
            .map_err(|e| StateError::Corrupt(format!("open meta table: {e}")))?;
        match tbl
            .get(key)
            .map_err(|e| StateError::Corrupt(format!("read meta row {key}: {e}")))?
        {
            Some(raw) => decode_row(raw.value()).map(Some),
            None => Ok(None),
        }
    }

    /// One meta row as raw bytes. Useful for a caller that only wants to check
    /// presence without choosing a row type.
    pub fn get_meta_bytes(&self, key: &str) -> crate::Result<Option<Vec<u8>>> {
        let tbl = self
            .txn()?
            .open_table(META_TBL)
            .map_err(|e| StateError::Corrupt(format!("open meta table: {e}")))?;
        Ok(tbl
            .get(key)
            .map_err(|e| StateError::Corrupt(format!("read meta row {key}: {e}")))?
            .map(|raw| raw.value().to_vec()))
    }

    /// Write one meta row, leaving every other row untouched, then apply the
    /// batch thresholds (skipped while pinned).
    pub fn put_meta<T: Serialize>(&mut self, key: &str, value: &T) -> crate::Result<()> {
        let bytes = encode_row(value)?;
        {
            let mut tbl = self
                .txn_mut()?
                .open_table(META_TBL)
                .map_err(|e| StateError::Corrupt(format!("open meta table: {e}")))?;
            tbl.insert(key, bytes.as_slice())
                .map_err(|e| StateError::Corrupt(format!("write meta row {key}: {e}")))?;
        }
        self.note_op(0)
    }

    /// Store `schema` — [`STATE_VERSION`](crate::STATE_VERSION) in production.
    pub fn put_meta_schema(&mut self, schema: u32) -> crate::Result<()> {
        self.put_meta(META_SCHEMA, &schema)
    }

    /// Store `config_revision` — [`CONFIG_REVISION`](crate::CONFIG_REVISION).
    pub fn put_meta_config_revision(&mut self, revision: u32) -> crate::Result<()> {
        self.put_meta(META_CONFIG_REVISION, &revision)
    }

    pub fn put_meta_fingerprint(&mut self, fingerprint: &Fingerprint) -> crate::Result<()> {
        self.put_meta(META_FINGERPRINT, fingerprint)
    }

    pub fn put_meta_target(&mut self, target: &TargetIdentity) -> crate::Result<()> {
        self.put_meta(META_TARGET, target)
    }

    pub fn put_meta_session_end_ns(&mut self, session_end_ns: i64) -> crate::Result<()> {
        self.put_meta(META_SESSION_END, &session_end_ns)
    }

    /// Read one verified file from this handle's own transaction.
    pub fn get_file(&self, rel: &str) -> crate::Result<Option<VerifiedRow>> {
        let tbl = self
            .txn()?
            .open_table(FILES_TBL)
            .map_err(|e| StateError::Corrupt(format!("open files table: {e}")))?;
        match tbl
            .get(rel)
            .map_err(|e| StateError::Corrupt(format!("read file row {rel}: {e}")))?
        {
            Some(raw) => decode_row(raw.value()).map(Some),
            None => Ok(None),
        }
    }

    /// Record a file that passed its whole-file gate in this session. The row
    /// names the manifest/subsystem that proved it, so a later run can
    /// invalidate just that manifest's rows. Callers must only reach this
    /// after the gate: a row is a claim of verified bytes.
    pub fn put_file(&mut self, rel: &str, row: VerifiedRow) -> crate::Result<()> {
        let bytes = encode_row(&row)?;
        {
            let mut tbl = self
                .txn_mut()?
                .open_table(FILES_TBL)
                .map_err(|e| StateError::Corrupt(format!("open files table: {e}")))?;
            tbl.insert(rel, bytes.as_slice())
                .map_err(|e| StateError::Corrupt(format!("write file row {rel}: {e}")))?;
        }
        self.note_op(row.rec.size)
    }

    /// Drop one file row. Used when a stat guard finds its file changed.
    pub fn remove_file(&mut self, rel: &str) -> crate::Result<()> {
        {
            let mut tbl = self
                .txn_mut()?
                .open_table(FILES_TBL)
                .map_err(|e| StateError::Corrupt(format!("open files table: {e}")))?;
            tbl.remove(rel)
                .map_err(|e| StateError::Corrupt(format!("remove file row {rel}: {e}")))?;
        }
        self.note_op(0)
    }

    /// Read one manifest identity from this handle's own transaction.
    pub fn get_manifest(
        &self,
        family: ManifestFamily,
        subsystem: &str,
    ) -> crate::Result<Option<ManifestIdentity>> {
        let key = family.key(subsystem);
        let tbl = self
            .txn()?
            .open_table(MANIFESTS_TBL)
            .map_err(|e| StateError::Corrupt(format!("open manifests table: {e}")))?;
        match tbl
            .get(key.as_str())
            .map_err(|e| StateError::Corrupt(format!("read manifest row {key}: {e}")))?
        {
            Some(raw) => decode_row(raw.value()).map(Some),
            None => Ok(None),
        }
    }

    /// Every manifest identity this handle has seen, from its own transaction.
    pub fn snapshot_manifests(&self) -> crate::Result<Vec<ManifestIdentity>> {
        let tbl = self
            .txn()?
            .open_table(MANIFESTS_TBL)
            .map_err(|e| StateError::Corrupt(format!("open manifests table: {e}")))?;
        let mut rows = Vec::new();
        for kv in tbl
            .iter()
            .map_err(|e| StateError::Corrupt(format!("iterate manifest rows: {e}")))?
        {
            let (key, value) =
                kv.map_err(|e| StateError::Corrupt(format!("read manifest row: {e}")))?;
            let identity = decode_row(value.value())
                .map_err(|e| StateError::Corrupt(format!("manifest row {:?}: {e}", key.value())))?;
            rows.push(identity);
        }
        Ok(rows)
    }

    /// Record the identity of one manifest/subsystem. The key is derived from
    /// the value itself (`"<family>:<subsystem>"`), so a writer cannot drift
    /// from a reader by spelling it differently. No API response is stored.
    pub fn put_manifest(&mut self, identity: &ManifestIdentity) -> crate::Result<()> {
        let key = identity.key();
        let bytes = encode_row(identity)?;
        {
            let mut tbl = self
                .txn_mut()?
                .open_table(MANIFESTS_TBL)
                .map_err(|e| StateError::Corrupt(format!("open manifests table: {e}")))?;
            tbl.insert(key.as_str(), bytes.as_slice())
                .map_err(|e| StateError::Corrupt(format!("write manifest row {key}: {e}")))?;
        }
        self.note_op(0)
    }

    /// Drop one manifest identity, used when a best-effort observation is
    /// absent and the rows it proved must no longer be claimed.
    pub fn remove_manifest(
        &mut self,
        family: ManifestFamily,
        subsystem: &str,
    ) -> crate::Result<()> {
        let key = family.key(subsystem);
        {
            let mut tbl = self
                .txn_mut()?
                .open_table(MANIFESTS_TBL)
                .map_err(|e| StateError::Corrupt(format!("open manifests table: {e}")))?;
            tbl.remove(key.as_str())
                .map_err(|e| StateError::Corrupt(format!("remove manifest row {key}: {e}")))?;
        }
        self.note_op(0)
    }

    /// Hold every following mutation in this handle's transaction until an
    /// explicit [`flush`](StateWrite::flush) or
    /// [`commit`](StateWrite::commit): the batch thresholds stop applying.
    ///
    /// Use this for an update whose rows are only correct together — for
    /// example a manifest's new digest beside the row removals it
    /// invalidates. An automatic commit landing between those writes would
    /// leave the new digest committed beside stale rows, and a later run
    /// comparing digests would trust them. Pinned, the batch commits
    /// together or not at all: dropping the handle without committing
    /// rolls the whole batch back. Pinning is sticky — an explicit
    /// `flush` commits the pending batch (the caller's choice) and the
    /// next transaction stays pinned until the handle ends.
    pub fn pin(&mut self) {
        self.pinned = true;
    }

    fn note_op(&mut self, bytes: u64) -> crate::Result<()> {
        self.dirty += 1;
        self.bytes_since_commit = self.bytes_since_commit.saturating_add(bytes);
        // The interval check runs on mutation, right after the (possibly long)
        // verification that produced the put — when the backlog is largest.
        // A pinned handle skips the thresholds entirely: its caller asked
        // for one all-or-nothing batch, so no count, byte total or elapsed
        // interval may split it.
        if !self.pinned
            && (self.dirty >= self.policy.limits.max_ops
                || self.bytes_since_commit >= self.policy.limits.max_bytes
                || self.last_commit.elapsed() >= self.policy.limits.max_interval)
        {
            self.flush()?;
        }
        Ok(())
    }

    /// Commit all pending mutations and open the next transaction under the
    /// same policy. After this returns the rows survive a crash. An explicit
    /// flush commits even a pinned batch so far; pinning only stops the
    /// automatic thresholds.
    pub fn flush(&mut self) -> crate::Result<()> {
        let ops = self.dirty;
        let bytes = self.bytes_since_commit;
        let elapsed = self.last_commit.elapsed();
        let txn = self
            .txn
            .take()
            .ok_or_else(|| StateError::Corrupt("state write transaction is gone".into()))?;
        txn.commit()
            .map_err(|e| StateError::Corrupt(format!("commit state batch: {e}")))?;
        self.txn = Some(self.begin_txn()?);
        self.dirty = 0;
        self.bytes_since_commit = 0;
        self.last_commit = Instant::now();
        trace!(
            ops,
            bytes,
            elapsed_s = elapsed.as_secs_f64(),
            "state batch committed"
        );
        Ok(())
    }

    /// Commit all pending mutations and finish this handle. This is the point
    /// at which a recorded file becomes durable. For a pinned handle this
    /// is the single commit the whole batch was held for.
    pub fn commit(mut self) -> crate::Result<()> {
        let txn = self
            .txn
            .take()
            .ok_or_else(|| StateError::Corrupt("state write transaction is gone".into()))?;
        txn.commit()
            .map_err(|e| StateError::Corrupt(format!("commit state: {e}")))
    }

    /// The durability this handle commits with. Production is always
    /// [`Durability::Immediate`]; the test seam is below.
    #[cfg(test)]
    pub(crate) fn durability(&self) -> Durability {
        self.policy.durability
    }

    /// Test seam: lower the durability of this handle and its current
    /// transaction without touching the process environment.
    #[cfg(test)]
    pub(crate) fn set_durability(&mut self, durability: Durability) -> crate::Result<()> {
        self.policy.durability = durability;
        self.txn_mut()?
            .set_durability(durability)
            .map_err(|e| StateError::Corrupt(format!("set state durability: {e}")))
    }

    /// Test seam: pretend the last commit happened `by` earlier, so an
    /// interval-trigger test needs no wall-clock sleep.
    #[cfg(test)]
    pub(crate) fn backdate_last_commit(&mut self, by: Duration) {
        self.last_commit -= by;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MetaRows, StateDb, VerifiedRec};
    use std::path::Path;

    fn rec(size: u64) -> VerifiedRow {
        VerifiedRow {
            rec: VerifiedRec {
                size,
                mtime_ns: 1_700_000_000_123_456_789,
            },
            subsystem: "en-us".into(),
        }
    }

    fn manifest(subsystem: &str, digest: &str) -> ManifestIdentity {
        ManifestIdentity {
            family: ManifestFamily::Chunk,
            subsystem: subsystem.into(),
            digest: digest.into(),
        }
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "girpr-fast-resume-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    struct Fixture(std::path::PathBuf);

    impl Fixture {
        fn new(name: &str) -> Self {
            Self(temp_dir(name))
        }

        fn db(&self) -> StateDb {
            StateDb::open_create(&self.0).unwrap()
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn meta(db: &mut StateDb) -> MetaRows {
        {
            let mut w = db.begin_write().unwrap();
            w.put_meta_schema(crate::STATE_VERSION).unwrap();
            w.put_meta_config_revision(crate::CONFIG_REVISION).unwrap();
            w.put_meta_fingerprint(&crate::Fingerprint {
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
            })
            .unwrap();
            w.put_meta_target(&crate::TargetIdentity {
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
            })
            .unwrap();
            w.put_meta_session_end_ns(123).unwrap();
            w.commit().unwrap();
        }
        db.read_meta().unwrap()
    }

    #[test]
    fn a_write_sees_its_own_pending_rows() {
        let fixture = Fixture::new("own-writes");
        let mut db = fixture.db();
        {
            let mut w = db.begin_write().unwrap();
            assert!(w.get_file("a").unwrap().is_none());
            w.put_file("a", rec(42)).unwrap();
            assert_eq!(w.get_file("a").unwrap(), Some(rec(42)));
            w.remove_file("a").unwrap();
            assert!(w.get_file("a").unwrap().is_none());
            w.put_file("b", rec(7)).unwrap();
            w.commit().unwrap();
        }
        let rows = db.snapshot_files().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0], ("b".into(), rec(7)));
    }

    #[test]
    fn a_write_sees_its_own_pending_manifest_rows() {
        let fixture = Fixture::new("own-manifests");
        let mut db = fixture.db();
        {
            let mut w = db.begin_write().unwrap();
            assert!(w.snapshot_manifests().unwrap().is_empty());
            assert!(
                w.get_manifest(ManifestFamily::Chunk, "en-us")
                    .unwrap()
                    .is_none()
            );

            w.put_manifest(&manifest("en-us", "build=7")).unwrap();
            assert_eq!(
                w.get_manifest(ManifestFamily::Chunk, "en-us").unwrap(),
                Some(manifest("en-us", "build=7"))
            );
            assert_eq!(
                w.snapshot_manifests().unwrap(),
                vec![manifest("en-us", "build=7")]
            );

            w.remove_manifest(ManifestFamily::Chunk, "en-us").unwrap();
            assert!(
                w.get_manifest(ManifestFamily::Chunk, "en-us")
                    .unwrap()
                    .is_none()
            );

            w.put_manifest(&manifest("zh-cn", "build=8")).unwrap();
            w.commit().unwrap();
        }
        assert_eq!(
            db.snapshot_manifests().unwrap(),
            vec![manifest("zh-cn", "build=8")]
        );
        assert!(
            db.snapshot_files().unwrap().is_empty(),
            "manifests and files are independent tables"
        );
    }

    #[test]
    fn commits_on_op_byte_and_interval_thresholds() {
        let fixture = Fixture::new("thresholds");
        let mut db = fixture.db();

        let mut w = db
            .begin_write_with(CommitLimits {
                max_ops: 2,
                ..CommitLimits::quiet()
            })
            .unwrap();
        w.put_file("a", rec(1)).unwrap();
        assert_eq!(w.dirty, 1);
        w.put_file("b", rec(1)).unwrap();
        assert_eq!(w.dirty, 0, "op threshold committed");
        assert_eq!(w.get_file("a").unwrap(), Some(rec(1)));
        w.commit().unwrap();

        let mut w = db
            .begin_write_with(CommitLimits {
                max_bytes: 10,
                ..CommitLimits::quiet()
            })
            .unwrap();
        w.put_file("c", rec(6)).unwrap();
        assert_eq!(w.bytes_since_commit, 6);
        w.put_file("d", rec(5)).unwrap();
        assert_eq!(w.bytes_since_commit, 0, "byte threshold committed");
        w.commit().unwrap();

        let mut w = db
            .begin_write_with(CommitLimits {
                max_interval: Duration::from_millis(50),
                ..CommitLimits::quiet()
            })
            .unwrap();
        w.put_file("e", rec(1)).unwrap();
        assert_eq!(w.dirty, 1);
        w.backdate_last_commit(Duration::from_secs(1));
        w.put_file("f", rec(1)).unwrap();
        assert_eq!(w.dirty, 0, "interval threshold committed");
        w.commit().unwrap();

        let names: Vec<_> = db
            .snapshot_files()
            .unwrap()
            .into_iter()
            .map(|(rel, _)| rel)
            .collect();
        assert_eq!(names, vec!["a", "b", "c", "d", "e", "f"]);
        assert!(fixture.path().join(crate::STATE_FILE).exists());
    }

    /// A roll-shaped batch — a new manifest digest, then the row drop it
    /// invalidates — written through a pinned handle with thresholds small
    /// enough to flush mid-batch when unpinned. Dropped without committing
    /// (the crash equivalent), the whole batch rolls back: the old digest
    /// and the row it proved survive together. Committed, they change
    /// together.
    #[test]
    fn a_pinned_write_keeps_a_roll_batch_all_or_nothing() {
        let fixture = Fixture::new("pinned-roll");
        let mut db = fixture.db();
        {
            let mut w = db.begin_write().unwrap();
            w.put_manifest(&manifest("en-us", "old-digest")).unwrap();
            w.put_file("a", rec(1)).unwrap();
            w.commit().unwrap();
        }

        let tiny = CommitLimits {
            max_ops: 2,
            max_bytes: 1,
            // An already-elapsed interval must not flush a pinned batch
            // either; the backdate seam below makes it trip on every op.
            max_interval: Duration::from_millis(1),
        };
        {
            let mut w = db.begin_write_with(tiny).unwrap();
            w.pin();
            w.backdate_last_commit(Duration::from_secs(1));
            w.put_meta_session_end_ns(456).unwrap();
            w.put_manifest(&manifest("en-us", "new-digest")).unwrap();
            w.remove_file("a").unwrap();
            assert_eq!(w.dirty, 3, "no threshold split the pinned batch");
            // No commit: dropping the handle is the crash.
        }
        assert_eq!(
            db.snapshot_manifests().unwrap(),
            vec![manifest("en-us", "old-digest")],
            "the uncommitted digest did not survive"
        );
        assert_eq!(
            db.snapshot_files().unwrap(),
            vec![("a".to_string(), rec(1))],
            "nor did its row drop commit without it"
        );

        let mut w = db.begin_write_with(tiny).unwrap();
        w.pin();
        w.put_manifest(&manifest("en-us", "new-digest")).unwrap();
        w.remove_file("a").unwrap();
        w.commit().unwrap();
        assert_eq!(
            db.snapshot_manifests().unwrap(),
            vec![manifest("en-us", "new-digest")]
        );
        assert!(
            db.snapshot_files().unwrap().is_empty(),
            "the digest and its drop committed together"
        );

        // An explicit flush is the caller's own commit point even while
        // pinned; the handle stays pinned for the next transaction.
        let mut w = db.begin_write_with(tiny).unwrap();
        w.pin();
        w.put_file("b", rec(1)).unwrap();
        w.flush().unwrap();
        assert_eq!(w.dirty, 0, "the explicit flush committed");
        w.put_file("c", rec(1)).unwrap();
        w.put_file("d", rec(1)).unwrap();
        assert_eq!(w.dirty, 2, "still pinned after the flush");
        w.commit().unwrap();
        let names: Vec<_> = db
            .snapshot_files()
            .unwrap()
            .into_iter()
            .map(|(rel, _)| rel)
            .collect();
        assert_eq!(names, vec!["b", "c", "d"]);
    }

    #[test]
    fn production_durability_is_immediate_and_the_test_seam_can_lower_it() {
        let fixture = Fixture::new("durability");
        let mut db = fixture.db();
        let mut w = db.begin_write().unwrap();
        assert!(matches!(w.durability(), Durability::Immediate));
        w.set_durability(Durability::None).unwrap();
        assert!(matches!(w.durability(), Durability::None));
        w.put_file("a", rec(1)).unwrap();
        w.commit().unwrap();
        assert_eq!(db.snapshot_files().unwrap()[0].1, rec(1));
        // A fresh handle resolves the policy again: the seam did not leak
        // into later writes.
        let w = db.begin_write().unwrap();
        assert!(matches!(w.durability(), Durability::Immediate));
        w.commit().unwrap();
    }

    /// Restores the variables it sets on drop, so a case that pins
    /// environment behaviour cannot leak its values to another case.
    struct EnvGuard(Vec<(&'static str, Option<std::ffi::OsString>)>);

    impl EnvGuard {
        #[allow(unsafe_code)] // `set_var` is unsafe in edition 2024; the guard bounds it
        fn set(pairs: &[(&'static str, &'static str)]) -> Self {
            let saved = pairs
                .iter()
                .map(|(name, value)| {
                    let previous = std::env::var_os(name);
                    // SAFETY: each nextest case runs in its own process,
                    // and the guard restores every value on drop.
                    unsafe { std::env::set_var(name, value) };
                    (*name, previous)
                })
                .collect();
            Self(saved)
        }
    }

    impl Drop for EnvGuard {
        #[allow(unsafe_code)] // `set_var`/`remove_var` are unsafe in edition 2024
        fn drop(&mut self) {
            for (name, previous) in &self.0 {
                match previous {
                    // SAFETY: same bounds as `set`.
                    Some(value) => unsafe { std::env::set_var(name, value) },
                    None => unsafe { std::env::remove_var(name) },
                }
            }
        }
    }

    /// The commit policy is not an environment surface: variables that a
    /// stray CI environment might carry must not lower the durability or
    /// move the batch thresholds of a production handle. Tests that need
    /// small thresholds pass them explicitly instead.
    #[test]
    fn environment_variables_do_not_alter_the_commit_policy() {
        let _guard = EnvGuard::set(&[
            ("GIRPR_FAST_RESUME_TEST_COMMIT_OPS", "1"),
            ("GIRPR_FAST_RESUME_TEST_COMMIT_BYTES", "1"),
            ("GIRPR_FAST_RESUME_TEST_COMMIT_INTERVAL_MS", "0"),
            ("GIRPR_FAST_RESUME_TEST_DURABILITY", "none"),
        ]);
        let fixture = Fixture::new("env-inert");
        let mut db = fixture.db();

        let mut w = db.begin_write().unwrap();
        assert!(matches!(w.durability(), Durability::Immediate));
        assert_eq!(w.policy.limits.max_ops, COMMIT_BATCH);
        assert_eq!(w.policy.limits.max_bytes, COMMIT_BYTES);
        assert_eq!(w.policy.limits.max_interval, COMMIT_INTERVAL);
        w.put_file("a", rec(1)).unwrap();
        w.put_file("b", rec(1)).unwrap();
        assert_eq!(w.dirty, 2, "no threshold flushed the batch early");
        // Dropped without committing, the batch rolls back: the variables
        // did not turn it into a commit-per-row policy either.
        drop(w);
        assert!(db.snapshot_files().unwrap().is_empty());
    }

    #[test]
    fn writing_one_meta_field_leaves_the_others_intact() {
        let fixture = Fixture::new("one-field");
        let mut db = fixture.db();
        let before = meta(&mut db);

        {
            let mut w = db.begin_write().unwrap();
            w.put_meta_session_end_ns(987_654_321).unwrap();
            w.commit().unwrap();
        }
        let after = db.read_meta().unwrap();
        assert_eq!(after.session_end_ns, 987_654_321);
        assert_eq!(after.schema, before.schema);
        assert_eq!(after.config_revision, before.config_revision);
        assert_eq!(after.fingerprint, before.fingerprint);
        assert_eq!(after.target, before.target);
    }
}
