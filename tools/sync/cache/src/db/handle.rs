//! The [`Handle`] enum: the redb handle a [`super::CacheDb`] wraps,
//! read/write or read-only.

use girpr_redb_batch::ReadableDb;
use redb::{Database, ReadTransaction, TransactionError};
use std::sync::Arc;

/// The redb handle a [`super::CacheDb`] wraps.
///
/// `ReadOnlyDatabase` is a distinct type rather than a flag on `Database`, so
/// the two have to be matched on. Read-only handles *share* the file with each
/// other; only a read/write handle excludes everyone, which is what makes the
/// one-handle-per-file rule below about writers.
pub(crate) enum Handle {
    /// `Arc` because a test memory cache is shared between the commands that open
    /// it by the same path; a file cache has exactly one owner and the extra
    /// indirection costs nothing measurable.
    Writable(Arc<Database>),
    ReadOnly(redb::ReadOnlyDatabase),
}

impl Handle {
    pub(super) fn writable(&self) -> Option<&Database> {
        match self {
            Handle::Writable(d) => Some(d.as_ref()),
            Handle::ReadOnly(_) => None,
        }
    }
}

impl ReadableDb for Handle {
    fn begin_read(&self) -> Result<ReadTransaction, TransactionError> {
        match self {
            Handle::Writable(d) => ReadableDb::begin_read(d.as_ref()),
            Handle::ReadOnly(d) => ReadableDb::begin_read(d),
        }
    }
}
