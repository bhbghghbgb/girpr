//! The fast-resume state leaf: a small redb record of one patching session.
//!
//! The record lives at `<game-dir>/girpr_fast_resume.redb`, with an empty
//! `girpr_fast_resume.redb-lock` sidecar guarding opens. It is binary and
//! internal: no diagnostics, no log text and no second configuration surface.
//! Three tables are created up front — `meta`, one row per independently
//! updatable field, `files`, one [`VerifiedRow`] per verified path, and
//! `manifests`, one [`ManifestIdentity`] per manifest/subsystem — and every
//! row kind carries a format marker through the [`wire`] codec. Whole-record
//! gates (`Fingerprint`, `TargetIdentity`) discard the record when they roll;
//! a per-manifest roll discards only that manifest's rows.
//!
//! This crate is an acyclic leaf: it owns the storage mechanics and the pure
//! identity comparisons, but no CLI flags, no API client and no repair path.
//! An edit to the facade leaves the `girpr-redb-batch` leaf (owner of
//! `redb`/`postcard`) cached, exactly as girsync-cache does for its hash cache.
//!
//! ## Durability contract
//!
//! [`StateWrite`] batches mutations and commits on a count, a byte total or a
//! time interval, whichever comes first. Production commits are durable
//! ([`redb::Durability::Immediate`]); a crash can lose a row and cost one extra
//! verification, but can never record a file whose gate did not pass. A
//! multi-row update that is only correct together — a manifest roll's new
//! digests beside its row drops — is instead written through a
//! [`pin`](StateWrite::pin)ned handle, whose thresholds never fire: the
//! batch commits together at the explicit commit or not at all, so a crash
//! can never leave a new digest beside the stale rows it rolled. Reads
//! use one transaction for a whole stat-validation pass, so every row in that
//! pass comes from the same committed state.
//!
//! ## The submodules
//!
//! | module | what it owns |
//! | --- | --- |
//! | `schema` | the version gates and the [`Fingerprint`] / [`TargetIdentity`] / [`ManifestIdentity`] / [`VerifiedRec`] / [`VerifiedRow`] shapes |
//! | `wire` | the postcard row codec, its marker and its byte contract |
//! | `db` | [`StateDb`], the table definitions, the sidecar lock and the read transactions |
//! | `write` | [`StateWrite`], per-row writes and when they commit |

mod db;
pub mod schema;
pub mod wire;
mod write;

use std::error::Error;
use std::fmt;

pub use db::{
    StateDb, ValidatedRecord, discard_state_record, lock_sidecar_path, sidecar_is_free, state_path,
};
pub use schema::{
    CONFIG_REVISION, DispatchIdentity, Fingerprint, ManifestFamily, ManifestIdentity,
    STATE_VERSION, TargetIdentity, VerifiedRec, VerifiedRow,
};
pub use wire::{FMT_V2, decode_row, encode_row};
pub use write::{COMMIT_BATCH, COMMIT_BYTES, COMMIT_INTERVAL, CommitLimits, StateWrite};

/// The one name of the state file. The writer, the purge keep set and the
/// tests all reach it through this constant so they cannot drift.
pub const STATE_FILE: &str = "girpr_fast_resume.redb";

/// The exact sidecar name. `lock_sidecar_path` derives it from [`STATE_FILE`]
/// at every call site; this spelling is the one the keep set pins.
pub const STATE_LOCK_FILE: &str = "girpr_fast_resume.redb-lock";

/// The five decoded meta rows, read together from one record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetaRows {
    pub schema: u32,
    pub config_revision: u32,
    pub fingerprint: Fingerprint,
    pub target: TargetIdentity,
    pub session_end_ns: i64,
}

/// Every way a state open, read or write can fail.
///
/// The two version gates are distinct variants because they demand different
/// handling: an unknown layout or config revision is discarded with a warning,
/// while a fingerprint or target difference is a normal mismatch the caller
/// describes field by field. `Busy` means the sidecar was already held, so no
/// redb open was attempted.
#[derive(Debug)]
pub enum StateError {
    Io(std::io::Error),
    Corrupt(String),
    VersionMismatch { found: u32, expected: u32 },
    ConfigRevisionMismatch { found: u32, expected: u32 },
    Busy,
}

impl fmt::Display for StateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StateError::Io(e) => write!(f, "resume state I/O error: {e}"),
            StateError::Corrupt(message) => write!(f, "corrupt resume state: {message}"),
            StateError::VersionMismatch { found, expected } => write!(
                f,
                "unsupported resume state version {found} (want {expected})"
            ),
            StateError::ConfigRevisionMismatch { found, expected } => {
                write!(f, "resume state config revision {found} (want {expected})")
            }
            StateError::Busy => write!(f, "resume state is locked by another run"),
        }
    }
}

impl Error for StateError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            StateError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for StateError {
    fn from(e: std::io::Error) -> Self {
        StateError::Io(e)
    }
}

pub(crate) type Result<T> = std::result::Result<T, StateError>;
