//! The shared redb-backed hash cache that girsync reads and writes with:
//! schema, open/rebuild, and backup snapshots.
//!
//! This is its own crate so the cache, its byte codec and its native dependency
//! tree are an acyclic leaf below girsync. An edit to girsync's planner,
//! commands or other subsystems rebuilds only that lib; this crate and `redb`
//! and `postcard` stay cached. The hash vocabulary lives here too —
//! `FileRec` embeds a [`hash::DigestSet`] and its serde impl *is* the wire
//! format — so the cache never has to depend back on girsync's lib.
//!
//! A cache is `<root>/girpr-cache`, a redb **file** (backups and `old-*`
//! snapshots are files too). Keys are `/`-separated relative paths (UTF-8,
//! casing as stored) in the `entries` table; values are [`FileRec`] encoded
//! with the binary codec in `wire`. The `meta` table holds a single `meta` key
//! with the schema [`Meta`]. The text-only NDJSON view of these rows is a
//! separate format owned by `tools/sync/cache-json/README.md`.
//!
//! ## Durability / resumability contract
//!
//! redb persists on transaction commit, so `commit()` is the analogue of the
//! old `flush()`. Bulk phases (scan, mkdir, copy-insert, prune) batch writes
//! in a [`CacheWrite`] handle that commits periodically — every
//! [`COMMIT_BATCH`] operations, every [`COMMIT_BYTES`] of file content, or
//! every [`COMMIT_INTERVAL`], whichever comes first — so an interrupted run
//! keeps most of its progress. The byte and time triggers matter for large
//! game files, where a single hash can take longer than hundreds of small
//! puts. Crash-safety points commit unconditionally *before* the
//! corresponding filesystem change (notably the apply pre-drop), so a killed
//! run re-copies rather than trusting a half-written file.
//!
//! Production commits are durable (`Durability::Immediate`), always: no
//! environment variable lowers a write's durability or moves its batch
//! thresholds. A caller that needs a threshold to trip in a small fixture
//! passes it explicitly through `begin_write_with`; the durability half of a
//! write's **commit policy** is fixed, and the policy is resolved once, when
//! the write starts (see `write::CommitPolicy`).
//!
//! ## The submodules
//!
//! | module | what it owns |
//! | --- | --- |
//! | `schema` | [`Meta`] and [`FileRec`]: what a row *is* |
//! | `wire` | the binary encoding of both, and its tests |
//! | `db` | [`CacheDb`]: the read/write-or-read-only handle; `db/` now holds the
//!   `backend`, `cachedb` and `handle` leaves |
//! | `write` | [`CacheWrite`]: batched mutations and when they commit |
//! | `open` | [`open_db`], the backups and snapshots, and the free functions over a handle |
//! | `backup` | the partial-write/link/claim mechanics behind the backups and snapshots |
//! | `lock` | the sidecar lock that marks a run in progress for a folder |
//! | `hash` | the digest vocabulary (algorithm names and row storage) the wire format pins |
//! | `helpers` | the timestamp, copy and file-identity helpers the subsystems share |

mod backup;
mod db;
pub mod hash;
mod helpers;
mod lock;
mod open;
mod schema;
mod wire;
mod write;

use redb::TableDefinition;
use std::path::Path;

/// Keys are `/`-separated relative paths; values are the [`wire`]'d
/// [`FileRec`]. Both tables are touched on create so a fresh file has both.
const ENTRIES: TableDefinition<&str, &[u8]> = TableDefinition::new("entries");
const META_TBL: TableDefinition<&str, &[u8]> = TableDefinition::new("meta");
const META_KEY: &str = "meta";

pub use db::{CacheDb, EntriesSnapshot, TestCacheBackend, begin_row_capture, take_row_capture};
// Test-only seams: `open_memory_cache` is the shared (path-keyed) variant of
// `CacheDb::open_temp`, and `memory_cache_at` lets a test read what a run left
// there. Both are reached only through an explicit `TestCacheBackend::Memory`
// in the caller's options.
pub use open::{
    CacheOpen, backup_db, get_rec, load_all_records, open_db, put_rec, remove_cache_path,
    remove_rec, snapshot_old,
};
pub use schema::{CACHE_PREFIX, CACHE_VERSION, FileRec, Meta};
pub use write::{COMMIT_BATCH, COMMIT_BYTES, COMMIT_INTERVAL, CacheWrite, CommitLimits};

/// Remove the lock sidecar of the cache at `db_path`, if it is there.
///
/// A caller that moves or deletes a cache file must take its sidecar with it:
/// the sidecar is named after the path, so a new cache at that path creates a
/// fresh one, and a sidecar left from the old one would be an orphan in the
/// user's tree. This is only for a cache path that is private to the caller —
/// a caller-private temporary — never for a live cache another run may lock.
pub fn remove_lock_sidecar(db_path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(lock::path_for(db_path)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}
