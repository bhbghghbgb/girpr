//! The storage mechanics the workspace's redb records share: batched
//! commits, the marked postcard row framing, the sidecar lock and the
//! read-transaction dispatch.
//!
//! Two records sit on this leaf — one patching session's resume state and
//! the sync hash cache — and each keeps what is genuinely its own: its
//! schema and tables, its row types, its error taxonomy and wording, its
//! commit-limit values, and every byte it publishes. What lives here is
//! the part that was written twice: holding mutations in one write
//! transaction and committing on a count, a byte total or a time interval
//! (always [`redb::Durability::Immediate`]); framing a row as
//! `[marker][postcard value]` and refusing a foreign marker, truncation
//! and trailing bytes; and taking a non-blocking lock on a `"-lock"`
//! sidecar so a second open is refused at once instead of blocking inside
//! redb.
//!
//! This crate is an acyclic leaf below both records: it holds `redb`,
//! `postcard` and `tracing` so an edit to either record — or to the
//! programs above them — leaves those dependencies compiled. It owns no
//! schema, no table name and no published byte of either record.
//!
//! ## The modules
//!
//! | module | what it owns |
//! | --- | --- |
//! | `batch` | [`BatchWrite`]: the batched-write state machine, its [`CommitLimits`] and [`CommitPolicy`] |
//! | `codec` | the marked-row framing: [`encode_row`], [`decode_row`], [`decode_row_or_bare`] and [`FORMAT_MARKER`] |
//! | `lock` | [`sidecar_path`], [`try_lock_sidecar`] and the [`SidecarLock`] outcome |
//! | `handle` | [`ReadableDb`]: `begin_read` over redb's sealed read handles |

pub mod batch;
pub mod codec;
pub mod handle;
pub mod lock;

pub use batch::{
    BatchError, BatchWrite, COMMIT_BATCH, COMMIT_BYTES, COMMIT_INTERVAL, CommitLimits, CommitPolicy,
};
pub use codec::{
    FORMAT_MARKER, RowError, decode_row, decode_row_or_bare, encode_row, encode_row_with_capacity,
};
pub use handle::ReadableDb;
pub use lock::{LOCK_SUFFIX, SidecarLock, sidecar_path, try_lock_sidecar};
