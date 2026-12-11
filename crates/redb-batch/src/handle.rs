//! The `begin_read` dispatch over redb's read handles.
//!
//! redb 5 sealed `ReadableDatabase`, so a type outside the crate can no
//! longer implement it. This local trait keeps the same read-only surface
//! over the two redb handle types a record opens: a writable [`Database`]
//! and a [`redb::ReadOnlyDatabase`] — each delegating to its sealed-trait
//! method. A record's own read/write-or-read-only enum dispatches to
//! whichever variant it holds, exactly as this trait dispatches here.

use redb::{Database, ReadTransaction, ReadableDatabase, TransactionError};

/// Begin a read transaction over either redb handle.
pub trait ReadableDb {
    fn begin_read(&self) -> Result<ReadTransaction, TransactionError>;
}

impl ReadableDb for Database {
    fn begin_read(&self) -> Result<ReadTransaction, TransactionError> {
        ReadableDatabase::begin_read(self)
    }
}

impl ReadableDb for redb::ReadOnlyDatabase {
    fn begin_read(&self) -> Result<ReadTransaction, TransactionError> {
        ReadableDatabase::begin_read(self)
    }
}
