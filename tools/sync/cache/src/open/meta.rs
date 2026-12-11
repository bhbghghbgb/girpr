//! Reading the cache's meta row, and refusing a version this build cannot
//! interpret.

use anyhow::{Context, Result, bail};
use redb::ReadableTable;
use std::path::Path;

use super::super::db::ReadableDb;
use super::super::schema::{CACHE_VERSION, Meta, PREVIOUS_READABLE_VERSION};
use super::super::wire::decode_meta;
use super::super::{META_KEY, META_TBL};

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
pub(crate) fn read_meta_bytes(txn: &redb::ReadTransaction) -> Result<Option<Vec<u8>>> {
    let tbl = match txn.open_table(META_TBL) {
        Ok(t) => t,
        Err(e) if is_table_missing(&e) => return Ok(None),
        Err(e) => bail!("open meta table: {e:#}"),
    };
    let g = tbl.get(META_KEY).context("read meta")?;
    Ok(g.map(|g| g.value().to_vec()))
}

/// The `meta` row, or `None` when the table or the key is absent.
pub(crate) fn read_meta(db: &impl ReadableDb) -> Result<Option<Meta>> {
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
/// `PREVIOUS_READABLE_VERSION` in [`super::super::schema`]) is accepted here and
/// left to the caller: a read/write open migrates it, a read-only open
/// simply reads it.
pub(crate) fn require_supported_version(version: u32, db_path: &Path, label: &str) -> Result<()> {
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
pub(crate) fn is_table_missing(e: &redb::TableError) -> bool {
    matches!(e, redb::TableError::TableDoesNotExist(_))
}
