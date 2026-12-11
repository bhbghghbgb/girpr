//! [`BatchWrite`]: batched mutations, and when they become durable.
//!
//! One write transaction per handle, committed on whichever of the three
//! thresholds in [`CommitLimits`] trips first, plus once more at
//! [`commit`](BatchWrite::commit) — unless the handle is
//! [`pin`](BatchWrite::pin)ned, in which case no threshold commits anything
//! and only an explicit commit makes the batch visible. A pinned batch is
//! how a multi-row update that must land together is kept all-or-nothing:
//! a crash leaves the old rows, never a new row beside the stale ones it
//! invalidates.
//!
//! Commit *timing* is observable — the thresholds and the durability
//! placement decide what survives a kill and what the next run re-reads.
//! The thresholds are therefore parameters the caller chooses once, when
//! the handle opens, and the durability is fixed [`redb::Durability::Immediate`]
//! by [`CommitPolicy::with_limits`]: no environment variable and no
//! caller choice can turn a production commit into an undurable one. The
//! defaults are [`COMMIT_BATCH`], [`COMMIT_BYTES`] and [`COMMIT_INTERVAL`].
//!
//! Reads through a handle see its own pending writes: the caller reads
//! from the handle's transaction ([`txn`](BatchWrite::txn)) and answers
//! with the row this handle holds, not the last committed state. A handle
//! dropped without committing leaves no rows: the uncommitted transaction
//! is rolled back.

use redb::{
    CommitError, Database, Durability, SetDurabilityError, TransactionError, WriteTransaction,
};
use std::fmt;
use std::time::{Duration, Instant};
use tracing::trace;

/// How many mutations a [`BatchWrite`] batches before committing.
pub const COMMIT_BATCH: usize = 50;

/// How much content a [`BatchWrite`] batches before committing. Only a
/// caller's `put` of file content accumulates bytes (via
/// [`note_op`](BatchWrite::note_op)); meta rows and removals count toward
/// [`COMMIT_BATCH`] alone.
pub const COMMIT_BYTES: u64 = 256 * 1024 * 1024;

/// How long a [`BatchWrite`] goes between commits at most. Bounds progress
/// lost when the work behind each mutation is slow and mutations are
/// infrequent.
pub const COMMIT_INTERVAL: Duration = Duration::from_secs(5);

/// Periodic-commit thresholds for [`BatchWrite`]; see the `COMMIT_*`
/// constants for the defaults.
#[derive(Clone, Copy, Debug)]
pub struct CommitLimits {
    /// Commit after this many mutations.
    pub max_ops: usize,
    /// Commit after this many bytes accounted by the caller.
    pub max_bytes: u64,
    /// Commit if this much wall time passed since the last commit.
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
    /// Every threshold effectively disabled. The seam tests use to observe
    /// a batch without an accidental commit; no environment variable
    /// changes the thresholds a production handle runs with.
    #[cfg(any(test, feature = "test-support"))]
    pub fn quiet() -> Self {
        Self {
            max_ops: usize::MAX,
            max_bytes: u64::MAX,
            max_interval: Duration::from_secs(3600),
        }
    }
}

/// A write's commit policy: the thresholds it batches to and the durability
/// every one of its transactions commits with. The policy is resolved
/// **once, when the write starts**, and it does not change while the write
/// runs, so a run's record is never half durable and half not.
#[derive(Clone, Copy, Debug)]
pub struct CommitPolicy {
    limits: CommitLimits,
    durability: Durability,
}

impl CommitPolicy {
    /// The policy of a write whose thresholds the caller chose. The
    /// durability is always [`Durability::Immediate`]; it is fixed here,
    /// with the thresholds, so a write's whole policy is decided in one
    /// place.
    pub fn with_limits(limits: CommitLimits) -> Self {
        Self {
            limits,
            durability: Durability::Immediate,
        }
    }

    /// The thresholds a batched write commits on.
    pub fn limits(&self) -> CommitLimits {
        self.limits
    }

    /// The durability every transaction of this write commits with.
    pub fn durability(&self) -> Durability {
        self.durability
    }
}

/// A batched-write failure, carrying what the caller's own error wording
/// needs. Which operation a commit failure came from — an automatic
/// threshold flush or the final commit — is known at the call site that
/// maps it, because the call site chose the operation.
#[derive(Debug)]
pub enum BatchError {
    /// Opening a write transaction failed.
    BeginWrite(TransactionError),
    /// Applying the policy's durability to a transaction failed.
    SetDurability(SetDurabilityError),
    /// Committing a transaction failed.
    Commit(CommitError),
    /// The handle's transaction is gone: it was committed or taken already.
    TxnGone,
}

impl fmt::Display for BatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BatchError::BeginWrite(e) => write!(f, "begin write transaction: {e}"),
            BatchError::SetDurability(e) => write!(f, "set write durability: {e}"),
            BatchError::Commit(e) => write!(f, "commit batch: {e}"),
            BatchError::TxnGone => write!(f, "write transaction is gone"),
        }
    }
}

impl std::error::Error for BatchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            BatchError::BeginWrite(e) => Some(e),
            BatchError::SetDurability(e) => Some(e),
            BatchError::Commit(e) => Some(e),
            BatchError::TxnGone => None,
        }
    }
}

/// Batched writes over one database. Mutations accumulate in a single
/// write transaction and are committed periodically — every `max_ops`
/// operations, every `max_bytes` the caller accounted, or every
/// `max_interval` of wall time — plus once more at
/// [`commit`](BatchWrite::commit). A [`pin`](BatchWrite::pin)ned handle
/// never commits automatically, so its whole batch lands at the explicit
/// commit or not at all.
///
/// The caller owns the table operations themselves: it writes through
/// [`txn_mut`](BatchWrite::txn_mut) (or reads through
/// [`txn`](BatchWrite::txn), so it sees its own pending writes) and calls
/// [`note_op`](BatchWrite::note_op) after each mutation, accounting the
/// mutation's bytes — `0` for a row with no content size to charge. The
/// threshold check runs inside `note_op`, right after the (possibly long)
/// work that produced the mutation, when the backlog is largest.
pub struct BatchWrite<'a> {
    db: &'a Database,
    txn: Option<WriteTransaction>,
    policy: CommitPolicy,
    dirty: usize,
    bytes_since_commit: u64,
    last_commit: Instant,
    /// While true, [`note_op`](BatchWrite::note_op) never auto-commits: the
    /// whole batch waits for an explicit [`flush`](BatchWrite::flush) or
    /// [`commit`](BatchWrite::commit).
    pinned: bool,
    /// The caller's name for a committed batch in the trace log. The
    /// counters in the event are the same either way; the words are
    /// whichever record is narrating.
    trace_message: &'static str,
}

impl<'a> BatchWrite<'a> {
    /// A handle with the default thresholds.
    pub fn new(db: &'a Database) -> Result<Self, BatchError> {
        Self::with_limits(db, CommitLimits::default())
    }

    /// A handle with the caller's thresholds.
    pub fn with_limits(db: &'a Database, limits: CommitLimits) -> Result<Self, BatchError> {
        Self::with_limits_and_trace(db, limits, "batch committed")
    }

    /// A handle with the caller's thresholds and its own name for a
    /// committed batch in the trace log.
    pub fn with_limits_and_trace(
        db: &'a Database,
        limits: CommitLimits,
        trace_message: &'static str,
    ) -> Result<Self, BatchError> {
        Self::with_policy(db, CommitPolicy::with_limits(limits), trace_message)
    }

    fn with_policy(
        db: &'a Database,
        policy: CommitPolicy,
        trace_message: &'static str,
    ) -> Result<Self, BatchError> {
        let mut write = Self {
            db,
            txn: None,
            policy,
            dirty: 0,
            bytes_since_commit: 0,
            last_commit: Instant::now(),
            pinned: false,
            trace_message,
        };
        write.txn = Some(write.begin_txn()?);
        Ok(write)
    }

    /// Every transaction a handle opens goes through here, so the policy is
    /// applied once and cannot be re-read by accident.
    fn begin_txn(&mut self) -> Result<WriteTransaction, BatchError> {
        let mut txn = self.db.begin_write().map_err(BatchError::BeginWrite)?;
        txn.set_durability(self.policy.durability)
            .map_err(BatchError::SetDurability)?;
        Ok(txn)
    }

    /// This handle's own transaction, for the caller's table reads. Reads
    /// through it see the handle's pending writes.
    pub fn txn(&self) -> Result<&WriteTransaction, BatchError> {
        self.txn.as_ref().ok_or(BatchError::TxnGone)
    }

    /// This handle's own transaction, for the caller's table writes.
    pub fn txn_mut(&mut self) -> Result<&mut WriteTransaction, BatchError> {
        self.txn.as_mut().ok_or(BatchError::TxnGone)
    }

    /// Hold every following mutation in this handle's transaction until an
    /// explicit [`flush`](BatchWrite::flush) or
    /// [`commit`](BatchWrite::commit): the batch thresholds stop applying.
    ///
    /// Use this for an update whose rows are only correct together. An
    /// automatic commit landing between those writes would commit the
    /// first rows without the rest. Pinned, the batch commits together or
    /// not at all: dropping the handle without committing rolls the whole
    /// batch back. Pinning is sticky — an explicit `flush` commits the
    /// pending batch (the caller's choice) and the next transaction stays
    /// pinned until the handle ends.
    pub fn pin(&mut self) {
        self.pinned = true;
    }

    /// Account one mutation of `bytes` accounted content, and commit the
    /// batch if a threshold trips — unless the handle is pinned. The
    /// interval check runs on mutation, right after the (possibly long)
    /// work that produced it, when the backlog is largest.
    pub fn note_op(&mut self, bytes: u64) -> Result<(), BatchError> {
        self.dirty += 1;
        self.bytes_since_commit = self.bytes_since_commit.saturating_add(bytes);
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
    /// same policy. After this returns the rows survive a crash. An
    /// explicit flush commits even a pinned batch so far; pinning only
    /// stops the automatic thresholds.
    pub fn flush(&mut self) -> Result<(), BatchError> {
        let ops = self.dirty;
        let bytes = self.bytes_since_commit;
        let elapsed = self.last_commit.elapsed();
        let txn = self.txn.take().ok_or(BatchError::TxnGone)?;
        txn.commit().map_err(BatchError::Commit)?;
        self.txn = Some(self.begin_txn()?);
        self.dirty = 0;
        self.bytes_since_commit = 0;
        self.last_commit = Instant::now();
        trace!(
            ops,
            bytes,
            elapsed_s = elapsed.as_secs_f64(),
            "{}",
            self.trace_message
        );
        Ok(())
    }

    /// Commit all pending mutations and finish this handle. This is the
    /// point at which the batch becomes durable. For a pinned handle this
    /// is the single commit the whole batch was held for.
    pub fn commit(mut self) -> Result<(), BatchError> {
        let txn = self.txn.take().ok_or(BatchError::TxnGone)?;
        txn.commit().map_err(BatchError::Commit)
    }

    /// Mutations accounted since the last commit.
    pub fn dirty(&self) -> usize {
        self.dirty
    }

    /// Bytes accounted since the last commit.
    pub fn bytes_since_commit(&self) -> u64 {
        self.bytes_since_commit
    }

    /// The policy this handle opened with.
    pub fn policy(&self) -> &CommitPolicy {
        &self.policy
    }

    /// The durability this handle commits with. Production is always
    /// [`Durability::Immediate`]; the setter below is the test seam.
    pub fn durability(&self) -> Durability {
        self.policy.durability
    }

    /// Test seam: lower the durability of this handle and its current
    /// transaction.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_durability(&mut self, durability: Durability) -> Result<(), BatchError> {
        self.policy.durability = durability;
        self.txn_mut()?
            .set_durability(durability)
            .map_err(BatchError::SetDurability)
    }

    /// Test seam: pretend the last commit happened `by` earlier, so an
    /// interval-trigger test needs no wall-clock sleep.
    #[cfg(any(test, feature = "test-support"))]
    pub fn backdate_last_commit(&mut self, by: Duration) {
        self.last_commit -= by;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ReadableDb;
    use redb::{ReadableTable, TableDefinition, backends::InMemoryBackend};

    const TBL: TableDefinition<&str, &[u8]> = TableDefinition::new("rows");

    fn db() -> Database {
        Database::builder()
            .create_with_backend(InMemoryBackend::new())
            .unwrap()
    }

    fn put(w: &mut BatchWrite<'_>, key: &str, bytes: u64) {
        {
            let mut tbl = w.txn_mut().unwrap().open_table(TBL).unwrap();
            tbl.insert(key, b"v".as_slice()).unwrap();
        }
        w.note_op(bytes).unwrap();
    }

    fn has(database: &Database, key: &str) -> bool {
        let txn = database.begin_read().unwrap();
        // A rolled-back batch may have taken the table itself with it.
        match txn.open_table(TBL) {
            Ok(tbl) => tbl.get(key).unwrap().is_some(),
            Err(redb::TableError::TableDoesNotExist(_)) => false,
            Err(e) => panic!("open rows table: {e}"),
        }
    }

    /// **A production handle runs with the `COMMIT_*` constants and durable
    /// commits.** The literals are the pin: a change to a default moves
    /// this test, not just the constant it reads.
    #[test]
    fn a_production_handle_uses_the_commit_constants() {
        assert_eq!(COMMIT_BATCH, 50);
        assert_eq!(COMMIT_BYTES, 256 * 1024 * 1024);
        assert_eq!(COMMIT_INTERVAL, Duration::from_secs(5));
        let database = db();
        let w = BatchWrite::new(&database).unwrap();
        assert_eq!(w.policy().limits().max_ops, COMMIT_BATCH);
        assert_eq!(w.policy().limits().max_bytes, COMMIT_BYTES);
        assert_eq!(w.policy().limits().max_interval, COMMIT_INTERVAL);
        assert!(matches!(w.durability(), Durability::Immediate));
        w.commit().unwrap();
    }

    #[test]
    fn commits_on_op_byte_and_interval_thresholds() {
        let database = db();

        let mut w = BatchWrite::with_limits(
            &database,
            CommitLimits {
                max_ops: 2,
                ..CommitLimits::quiet()
            },
        )
        .unwrap();
        put(&mut w, "a", 1);
        assert_eq!(w.dirty(), 1);
        put(&mut w, "b", 1);
        assert_eq!(w.dirty(), 0, "op threshold committed");
        put(&mut w, "c", 1);
        assert_eq!(w.dirty(), 1, "the batch reopened underneath");
        w.commit().unwrap();

        let mut w = BatchWrite::with_limits(
            &database,
            CommitLimits {
                max_bytes: 10,
                ..CommitLimits::quiet()
            },
        )
        .unwrap();
        put(&mut w, "d", 6);
        assert_eq!(w.bytes_since_commit(), 6);
        put(&mut w, "e", 5);
        assert_eq!(w.bytes_since_commit(), 0, "byte threshold committed");
        w.commit().unwrap();

        let mut w = BatchWrite::with_limits(
            &database,
            CommitLimits {
                max_interval: Duration::from_millis(50),
                ..CommitLimits::quiet()
            },
        )
        .unwrap();
        put(&mut w, "f", 1);
        assert_eq!(w.dirty(), 1);
        w.backdate_last_commit(Duration::from_secs(1));
        put(&mut w, "g", 1);
        assert_eq!(w.dirty(), 0, "interval threshold committed");
        w.commit().unwrap();

        for key in ["a", "b", "c", "d", "e", "f", "g"] {
            assert!(has(&database, key), "{key} is committed");
        }
    }

    /// A handle dropped without committing leaves no rows: the uncommitted
    /// transaction is rolled back. Committed at an automatic threshold,
    /// the batch survives.
    #[test]
    fn an_uncommitted_batch_rolls_back_and_a_committed_one_survives() {
        let database = db();
        {
            let mut w = BatchWrite::with_limits(&database, CommitLimits::quiet()).unwrap();
            put(&mut w, "lost", 1);
        }
        assert!(!has(&database, "lost"), "dropped without committing");

        let mut w = BatchWrite::with_limits(
            &database,
            CommitLimits {
                max_ops: 2,
                ..CommitLimits::quiet()
            },
        )
        .unwrap();
        put(&mut w, "kept", 1);
        put(&mut w, "kept-too", 1);
        assert_eq!(w.dirty(), 0, "the threshold committed");
        drop(w);
        assert!(has(&database, "kept"), "committed at the threshold");
        assert!(has(&database, "kept-too"));
    }

    /// A pinned handle's thresholds never fire, however small they are:
    /// dropped without committing, the whole batch rolls back; committed,
    /// it lands together. An explicit flush is the caller's own commit
    /// point even while pinned, and the handle stays pinned afterwards.
    #[test]
    fn a_pinned_write_keeps_its_batch_all_or_nothing() {
        let database = db();
        let tiny = CommitLimits {
            max_ops: 2,
            max_bytes: 1,
            max_interval: Duration::from_millis(1),
        };
        {
            let mut w = BatchWrite::with_limits(&database, tiny).unwrap();
            w.pin();
            w.backdate_last_commit(Duration::from_secs(1));
            put(&mut w, "a", 1);
            put(&mut w, "b", 1);
            put(&mut w, "c", 1);
            assert_eq!(w.dirty(), 3, "no threshold split the pinned batch");
            // No commit: dropping the handle is the crash.
        }
        assert!(
            !has(&database, "a"),
            "the uncommitted batch did not survive"
        );

        let mut w = BatchWrite::with_limits(&database, tiny).unwrap();
        w.pin();
        put(&mut w, "b", 1);
        w.flush().unwrap();
        assert_eq!(w.dirty(), 0, "the explicit flush committed");
        assert!(has(&database, "b"));
        put(&mut w, "c", 1);
        put(&mut w, "d", 1);
        assert_eq!(w.dirty(), 2, "still pinned after the flush");
        w.commit().unwrap();
        assert!(has(&database, "c") && has(&database, "d"));
    }

    /// The durability seam lowers this handle only: a fresh handle resolves
    /// the production policy again.
    #[test]
    fn production_durability_is_immediate_and_the_test_seam_can_lower_it() {
        let database = db();
        let mut w = BatchWrite::new(&database).unwrap();
        assert!(matches!(w.durability(), Durability::Immediate));
        w.set_durability(Durability::None).unwrap();
        assert!(matches!(w.durability(), Durability::None));
        put(&mut w, "a", 1);
        w.commit().unwrap();
        assert!(has(&database, "a"));

        let w = BatchWrite::new(&database).unwrap();
        assert!(matches!(w.durability(), Durability::Immediate));
        w.commit().unwrap();
    }

    /// Reads through the handle see its own pending writes, before any
    /// commit, and equally after the transaction reopens underneath.
    #[test]
    fn a_write_sees_its_own_pending_rows() {
        let database = db();
        let mut w = BatchWrite::with_limits(
            &database,
            CommitLimits {
                max_ops: 2,
                ..CommitLimits::quiet()
            },
        )
        .unwrap();
        // An empty database can still be read through the handle.
        put(&mut w, "a", 1);
        {
            let tbl = w.txn().unwrap().open_table(TBL).unwrap();
            assert!(tbl.get("a").unwrap().is_some(), "uncommitted, and visible");
        }
        put(&mut w, "b", 1);
        assert_eq!(w.dirty(), 0, "the threshold committed and reopened");
        {
            let tbl = w.txn().unwrap().open_table(TBL).unwrap();
            assert!(
                tbl.get("a").unwrap().is_some(),
                "still visible after the reopen"
            );
            assert!(tbl.get("b").unwrap().is_some());
        }
        w.commit().unwrap();
    }
}
