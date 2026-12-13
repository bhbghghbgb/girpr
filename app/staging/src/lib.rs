//! The chunk-staging store leaf: a content-addressed blob store.
//!
//! The store root holds one marker file, the store lock file (taken by the
//! facade, never by this leaf), and a `blobs/` tree keyed by decoded-chunk
//! identity:
//!
//! ```text
//! <staging-dir>/
//!   girpr-staging.json     {"format":1}   marker, written once
//!   girpr.lock             store lock body (see `girpr_lock`)
//!   blobs/
//!     <md5[0..2]>/
//!       <uncompressed_md5>_<uncompressed_size>.zst
//! ```
//!
//! A blob's bytes are the compressed bytes exactly as served (one zstd
//! frame). The key is the chunk's decoded identity — the
//! [`IdentityKey`] `(uncompressed_md5, uncompressed_size)` — so no chunk id,
//! compressed digest, build or version is recorded in the store: a blob
//! staged for one target is just bytes another target may gate against its
//! own manifest. There is no sidecar index and no per-blob metadata; the
//! filename *is* the index, which is what makes enumeration a pure function
//! of the tree spelling ([`StagingStore::enumerate`]).
//!
//! This crate owns storage mechanics only — paths, the marker, enumeration,
//! publish, temp sweep and the overlap predicate. It fetches nothing, decodes
//! nothing and decides no exit codes: the facade gates staged bytes before
//! publishing and again before consuming, and maps [`StagingError`] onto its
//! own refusal classes. Finals are absent-or-complete by construction (a
//! gated temp renamed into place), so readers need no lock; writers take the
//! store lock in the facade and sweep temps ([`StagingStore::sweep_temps`])
//! only under it.
//!
//! Negative sizes are not valid staging keys. A chunk identity can carry a
//! negative decoded length in a corrupt manifest, but no filename can spell
//! it (the size field is decimal digits), so such keys never name a blob:
//! [`StagingStore::present`] reads them absent, [`StagingStore::publish`]
//! refuses them, and enumeration skips every spelling a negative (or an
//! over-`i64`) size would need. See [`StagingStore::blob_path`].

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use std::collections::HashSet;
use std::error::Error;
use std::fmt;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use girpr_chunk_identity::IdentityKey;
use girpr_digest::Md5;
use girpr_lock::LOCK_FILE;
use girpr_util_path::atomic::ClaimedTemp;
use tracing::warn;

/// The marker file at the store root: the file that says "this directory is a
/// staging store", and at which format version.
pub const STAGING_MARKER: &str = "girpr-staging.json";

/// The marker format this build writes and accepts.
pub const STAGING_FORMAT: u32 = 1;

/// The blob tree directory under the store root.
pub const BLOBS_DIR: &str = "blobs";

/// The temp prefix a stage fetch claims inside a shard directory. Paired
/// with [`STAGE_TEMP_SUFFIX`] it names exactly what
/// [`StagingStore::sweep_temps`] is allowed to delete.
pub const STAGE_TEMP_PREFIX: &str = "girpr-stage-";

/// The temp suffix a stage fetch claims inside a shard directory.
pub const STAGE_TEMP_SUFFIX: &str = ".part";

/// The temp prefix the marker write claims at the store root. The marker
/// temp is published at once and never swept here — a leftover is next to
/// the marker it failed to become, and the next writer's no-clobber publish
/// is unaffected by it.
const MARKER_TEMP_PREFIX: &str = "girpr-staging-";

/// The blob filename suffix. Enumeration requires this exact spelling.
const BLOB_SUFFIX: &str = ".zst";

/// The marker body on disk: `{"format":1}` and the format it gates on.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
struct StagingMarker {
    format: u32,
}

/// What a staging root directory is, before the facade decides anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkerState {
    /// No marker, and nothing in the directory a previous girpr run could
    /// have left except the lock file: the store may be created here.
    Absent,
    /// A marker naming this format: the directory is a staging store.
    Owned,
}

/// Every way a staging-root classification or marker write can fail.
///
/// Hand-rolled like `girpr_fast_resume::StateError` rather than derived:
/// the leaf carries no `thiserror` habit. The facade maps `ForeignDir` and
/// `MarkerMismatch` to its usage refusal and `Io` to its write refusal; a
/// held store lock is `girpr_lock`'s own error and never reaches this type.
#[derive(Debug)]
pub enum StagingError {
    /// The directory exists, is non-empty, and carries no marker: somebody
    /// else's directory, refused rather than adopted. A path that is a
    /// regular file (not a directory at all) classifies here too — the user
    /// pointed `--staging-dir` at a file, which is a refusal about the path,
    /// not an I/O failure of the store.
    ForeignDir { path: PathBuf },
    /// The marker file is there but does not name a supported format:
    /// either it parses and says another format (`found` is
    /// `"format <n>"`) or it does not parse at all (`found` starts
    /// `"unparseable: "` and carries the parser's message).
    MarkerMismatch { path: PathBuf, found: String },
    /// Reading the root, its marker or its entries, or publishing the
    /// marker, failed underneath the classification.
    Io(io::Error),
}

impl fmt::Display for StagingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StagingError::ForeignDir { path } => write!(
                f,
                "staging dir {} is not empty and has no {STAGING_MARKER} marker; \
                 refusing to use a foreign directory",
                path.display()
            ),
            StagingError::MarkerMismatch { path, found } => write!(
                f,
                "staging marker {} is unsupported ({found}; want format {STAGING_FORMAT})",
                path.display()
            ),
            StagingError::Io(e) => write!(f, "staging store I/O error: {e}"),
        }
    }
}

impl Error for StagingError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            StagingError::Io(e) => Some(e),
            StagingError::ForeignDir { .. } | StagingError::MarkerMismatch { .. } => None,
        }
    }
}

impl From<io::Error> for StagingError {
    fn from(e: io::Error) -> Self {
        StagingError::Io(e)
    }
}

/// The staging store at one root directory.
///
/// The root is resolved once by the facade (canonicalised, overlap-checked)
/// and handed in ready; this type performs no resolution of its own. Every
/// path it builds hangs off that root spelling.
#[derive(Clone, Debug)]
pub struct StagingStore {
    root: PathBuf,
}

impl StagingStore {
    /// Open the store at `root`. Pure constructor: no I/O, and the root need
    /// not exist (read-only enumeration of an absent store is empty).
    pub fn open(root: PathBuf) -> Self {
        Self { root }
    }

    /// The root this store was opened at.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The marker file's path: `<root>/girpr-staging.json`.
    pub fn marker_path(&self) -> PathBuf {
        self.root.join(STAGING_MARKER)
    }

    /// The shard directory holding every blob whose digest starts `md5`'s
    /// first two hex chars: `<root>/blobs/<xx>`.
    pub fn shard_dir(&self, md5: &Md5) -> PathBuf {
        self.root.join(BLOBS_DIR).join(shard_of(md5))
    }

    /// The blob file for `key`:
    /// `<root>/blobs/<md5[0..2]>/<lowercase-md5>_<size>.zst`.
    ///
    /// The digest spelling is always lowercase hex with decimal size
    /// digits, whatever case the manifest spelled. A key with a negative
    /// size has no blob name (see the crate docs): this returns the shard
    /// directory itself — a path with no file name — and the operations
    /// that act on a blob ([`Self::present`], [`Self::publish`],
    /// [`Self::unlink_corrupt`]) refuse such keys before touching it.
    pub fn blob_path(&self, key: IdentityKey) -> PathBuf {
        match blob_file_name(key) {
            Some(name) => self.shard_dir(&key.digest).join(name),
            None => self.shard_dir(&key.digest),
        }
    }

    /// Is a blob for `key` there? `try_exists` on the final path, with any
    /// error reading as absent: a consume that cannot see the blob falls
    /// back to the network, and a stage that cannot see it fetches and
    /// re-publishes. Finals are absent-or-complete, so a `true` here never
    /// names torn bytes. Negative-size keys are never present.
    pub fn present(&self, key: IdentityKey) -> bool {
        if key.size < 0 {
            return false;
        }
        self.blob_path(key).try_exists().unwrap_or(false)
    }

    /// Every blob key the tree spelling names, best-effort.
    ///
    /// Walks `blobs/<xx>/` and keeps exactly the files matching the blob
    /// grammar (see `parse_blob_name`): a parseable MD5 in either case, a
    /// decimal size that fits the key's `i64`, the `.zst` suffix, and a
    /// shard directory equal (case-folded) to the digest's first two hex
    /// chars. Everything else — foreign names, temp files, shard
    /// mismatches, directories — is silently ignored, never deleted here.
    /// A missing `blobs/` is the empty set; an I/O failure partway warns
    /// and yields the partial set, mirroring the local-reuse map's
    /// contract: enumeration informs estimates, and the per-key
    /// [`Self::present`] check stays authoritative at fetch/consume time.
    pub fn enumerate(&self) -> HashSet<IdentityKey> {
        let mut found = HashSet::new();
        let blobs = self.root.join(BLOBS_DIR);
        let shards = match read_dir_warn(&blobs) {
            Some(entries) => entries,
            None => return found,
        };
        for shard in shards {
            let Ok(shard) = shard else {
                warn!(
                    "staging enumerate: unreadable entry in {}: skipped",
                    blobs.display()
                );
                continue;
            };
            let Some(shard_name) = shard.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !is_shard_name(&shard_name) || !shard.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let files = match read_dir_warn(&shard.path()) {
                Some(entries) => entries,
                None => continue,
            };
            for file in files {
                let Ok(file) = file else {
                    warn!(
                        "staging enumerate: unreadable entry in {}: skipped",
                        shard.path().display()
                    );
                    continue;
                };
                if !file.file_type().is_ok_and(|t| t.is_file()) {
                    continue;
                }
                let Some(name) = file.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if let Some(key) = parse_blob_name(&name, &shard_name) {
                    found.insert(key);
                }
            }
        }
        found
    }

    /// Publish a fully written, synced temp as `key`'s blob: create the
    /// shard directory, then rename over the final path.
    ///
    /// The rename is [`ClaimedTemp::persist`], which *replaces* anything
    /// already at the final path. That is the contract, not an oversight:
    /// the caller gates the temp before calling, and whoever publishes
    /// second has proven its bytes against the same identity, so replacing
    /// a complete blob with another complete blob is harmless (the stage
    /// executor's `present` check is what normally keeps a staged blob
    /// from being fetched twice). A negative-size key is refused with
    /// [`io::ErrorKind::InvalidInput`] and the temp is dropped (removed),
    /// never published.
    pub fn publish(&self, tmp: ClaimedTemp, key: IdentityKey) -> io::Result<()> {
        if key.size < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "staging key has a negative size and names no blob",
            ));
        }
        std::fs::create_dir_all(self.shard_dir(&key.digest))?;
        tmp.persist(&self.blob_path(key))
    }

    /// Remove `key`'s blob after a consume gate proved it corrupt.
    /// Best-effort: an already-absent blob is silence, any other failure
    /// warns. Lock-free by design — finals are absent-or-complete, so a
    /// racing unlink of a blob a reader just opened is harmless (the
    /// reader's handle keeps the inode and its gate decides). A
    /// negative-size key names no blob and is a no-op.
    pub fn unlink_corrupt(&self, key: IdentityKey) {
        if key.size < 0 {
            return;
        }
        let path = self.blob_path(key);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!(
                path = %path.display(),
                error = %e,
                "could not unlink a corrupt staged blob"
            ),
        }
    }

    /// Delete leftover stage temps and count them.
    ///
    /// Only regular files inside valid shard directories whose names match
    /// the claim shape `girpr-stage-*.part`
    /// ([`STAGE_TEMP_PREFIX`]/[`STAGE_TEMP_SUFFIX`] — the shape
    /// `ClaimedTemp::claim(shard, "girpr-stage-", ".part")` generates) are
    /// removed. Blobs, foreign files, the marker temp pattern, temps at the
    /// root and temps in non-shard directories all stay. Called only under
    /// the store lock at stage start, so no live claim is ever swept from
    /// under its writer; a removal that fails warns and is not counted.
    pub fn sweep_temps(&self) -> u64 {
        let mut removed = 0u64;
        let blobs = self.root.join(BLOBS_DIR);
        let Some(shards) = read_dir_warn(&blobs) else {
            return 0;
        };
        for shard in shards {
            let Ok(shard) = shard else {
                warn!(
                    "staging sweep: unreadable entry in {}: skipped",
                    blobs.display()
                );
                continue;
            };
            let Some(shard_name) = shard.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !is_shard_name(&shard_name) || !shard.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let Some(files) = read_dir_warn(&shard.path()) else {
                continue;
            };
            for file in files {
                let Ok(file) = file else {
                    warn!(
                        "staging sweep: unreadable entry in {}: skipped",
                        shard.path().display()
                    );
                    continue;
                };
                if !file.file_type().is_ok_and(|t| t.is_file()) {
                    continue;
                }
                let name = file.file_name();
                let Some(name) = name.to_str() else {
                    continue;
                };
                if !is_stage_temp_name(name) {
                    continue;
                }
                match std::fs::remove_file(file.path()) {
                    Ok(()) => removed += 1,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => tracing::warn!(
                        path = %file.path().display(),
                        error = %e,
                        "could not remove a leftover staging temp"
                    ),
                }
            }
        }
        removed
    }

    /// Make this root a store of the current format, if it is not one yet.
    ///
    /// The caller owns the creation order (root created, store lock held);
    /// this helper owns only the marker step: an already-owned root is left
    /// byte-for-byte alone, an absent root gains
    /// `{"format":1}\n` through a claimed temp published no-clobber, and a
    /// foreign directory or an unsupported marker is refused
    /// ([`check_foreign_or_marker`]) with nothing written — a foreign
    /// marker is never clobbered. Losing the no-clobber race to a writer
    /// outside the lock re-reads and validates the winner instead of
    /// failing, when the winner is a current-format marker.
    pub fn ensure_marker(&self) -> Result<(), StagingError> {
        match check_foreign_or_marker(&self.root)? {
            MarkerState::Owned => Ok(()),
            MarkerState::Absent => self.write_marker(),
        }
    }

    /// The no-clobber atomic marker write behind [`Self::ensure_marker`].
    fn write_marker(&self) -> Result<(), StagingError> {
        std::fs::create_dir_all(&self.root)?;
        let mut tmp = ClaimedTemp::claim(&self.root, MARKER_TEMP_PREFIX, ".part")?;
        let mut body = serde_json::to_vec(&StagingMarker {
            format: STAGING_FORMAT,
        })
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        body.push(b'\n');
        tmp.as_file_mut().write_all(&body)?;
        tmp.as_file().sync_all()?;
        match tmp.persist_noclobber(&self.marker_path()) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                // A writer outside the store lock won the name. Two writers
                // of the same format are benign, so validate the winner
                // rather than failing the run; anything else (a foreign
                // marker, a vanished marker) surfaces as its own error.
                match check_foreign_or_marker(&self.root)? {
                    MarkerState::Owned => Ok(()),
                    MarkerState::Absent => Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "staging marker appeared and vanished while writing it",
                    )
                    .into()),
                }
            }
            Err(e) => Err(e.into()),
        }
    }
}

/// Classify a staging root without creating anything.
///
/// - absent directory, empty directory, or a directory holding only the
///   lock file ([`LOCK_FILE`] — a previous run crashed between lock and
///   marker) ⇒ [`MarkerState::Absent`];
/// - a marker naming [`STAGING_FORMAT`] ⇒ [`MarkerState::Owned`];
/// - a marker that names another format or does not parse (including a
///   non-UTF-8 body) ⇒ [`StagingError::MarkerMismatch`];
/// - a non-empty directory without a marker, or a path that is a regular
///   file rather than a directory ⇒ [`StagingError::ForeignDir`];
/// - any other reading failure (the root or its entries cannot be read,
///   the marker cannot be read for a reason other than absence) ⇒
///   [`StagingError::Io`].
pub fn check_foreign_or_marker(root: &Path) -> Result<MarkerState, StagingError> {
    match std::fs::metadata(root) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(MarkerState::Absent),
        Err(e) => return Err(e.into()),
        Ok(md) if !md.is_dir() => {
            return Err(StagingError::ForeignDir {
                path: root.to_path_buf(),
            });
        }
        Ok(_) => {}
    }
    let marker_path = root.join(STAGING_MARKER);
    match std::fs::read(&marker_path) {
        Ok(bytes) => classify_marker_bytes(&marker_path, &bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // No marker: the directory is ours to adopt only when nothing
            // but a leftover lock file is in it.
            let mut only_lock_or_empty = true;
            for entry in std::fs::read_dir(root)? {
                let entry = entry?;
                if entry.file_name() != LOCK_FILE {
                    only_lock_or_empty = false;
                }
            }
            if only_lock_or_empty {
                Ok(MarkerState::Absent)
            } else {
                Err(StagingError::ForeignDir {
                    path: root.to_path_buf(),
                })
            }
        }
        Err(e) => Err(e.into()),
    }
}

/// Whether the staging tree and the game tree overlap: either path is the
/// other one or sits inside it.
///
/// The test is component-wise — `/a/b` overlaps `/a/b/c` (both directions)
/// and itself, but not `/a/bc` — with component names folded by
/// [`girpr_util_path::path::path_key`]'s rule (ASCII case folded where the
/// host folds: Windows), cited here rather than reimplemented: the overlap
/// question is the same identity question `path_key` answers for one
/// component, asked of every component in turn. Prefix and root components
/// compare by the same fold over their spelling, so a different drive or
/// share never overlaps. Callers pass resolved paths (canonical, or
/// nearest-existing-ancestor plus remainder); an unresolved `..` compares
/// as the literal component it is.
pub fn paths_overlap(game_dir: &Path, staging_dir: &Path) -> bool {
    is_component_prefix(game_dir, staging_dir) || is_component_prefix(staging_dir, game_dir)
}

/// Whether every component of `prefix` matches the leading components of
/// `path`, component by [`component_key`].
fn is_component_prefix(prefix: &Path, path: &Path) -> bool {
    let mut rest = path.components();
    for want in prefix.components() {
        match rest.next() {
            Some(got) if component_key(&got) == component_key(&want) => {}
            _ => return false,
        }
    }
    true
}

/// One component's comparison key: its kind plus, for named components, the
/// `path_key` fold of its lossy spelling. Reusing `path_key` per component
/// keeps this predicate's case rule identical to the plan/purge identity
/// rule instead of a second fold that could drift from it.
fn component_key(component: &Component<'_>) -> (ComponentKind, String) {
    use girpr_util_path::path::path_key;
    match component {
        Component::Prefix(p) => (
            ComponentKind::Prefix,
            path_key(&p.as_os_str().to_string_lossy()),
        ),
        Component::RootDir => (ComponentKind::RootDir, String::new()),
        Component::CurDir => (ComponentKind::CurDir, String::new()),
        Component::ParentDir => (ComponentKind::ParentDir, String::new()),
        Component::Normal(name) => (ComponentKind::Normal, path_key(&name.to_string_lossy())),
    }
}

/// The component kinds a [`component_key`] distinguishes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ComponentKind {
    Prefix,
    RootDir,
    CurDir,
    ParentDir,
    Normal,
}

/// A digest's shard spelling: its first two lowercase hex chars.
fn shard_of(md5: &Md5) -> String {
    md5.to_hex()[..2].to_owned()
}

/// Is `name` a shard directory name: exactly two hex chars (either case)?
fn is_shard_name(name: &str) -> bool {
    name.len() == 2 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The blob file name for `key`, or `None` when the size is negative and no
/// name can spell it. The digest is lowercase hex (`Md5::to_hex`), the size
/// plain decimal digits.
fn blob_file_name(key: IdentityKey) -> Option<String> {
    let size = u64::try_from(key.size).ok()?;
    Some(format!("{}_{size}{BLOB_SUFFIX}", key.digest.to_hex()))
}

/// Parse one blob file name against its shard directory name.
///
/// The whole grammar: `<32 hex>_<digits>.zst`, the MD5 parsed in either
/// case, the size parsed as `u64` digits only and converted into the key's
/// `i64` range (a larger value names no key this store can hold), and the
/// shard equal to the digest's first two hex chars under an ASCII case
/// fold — the same fold the writer's lowercase spelling needs no help
/// from, accepted here so a hand-placed uppercase tree still enumerates.
/// Anything else is `None`: foreign, temp, or corrupt spelling alike.
fn parse_blob_name(name: &str, shard: &str) -> Option<IdentityKey> {
    let stem = name.strip_suffix(BLOB_SUFFIX)?;
    let (md5_text, size_text) = stem.split_once('_')?;
    if size_text.is_empty() || !size_text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let digest = Md5::try_parse_hex(md5_text)?;
    if !shard.eq_ignore_ascii_case(&shard_of(&digest)) {
        return None;
    }
    let size = i64::try_from(size_text.parse::<u64>().ok()?).ok()?;
    Some(IdentityKey::new(digest, size))
}

/// Is `name` a stage temp: the claim shape `girpr-stage-*.part`?
fn is_stage_temp_name(name: &str) -> bool {
    name.starts_with(STAGE_TEMP_PREFIX) && name.ends_with(STAGE_TEMP_SUFFIX)
}

/// Judge a marker's bytes: current format owns the directory, everything
/// parseable-but-other and everything unparseable is a mismatch that names
/// what was found.
fn classify_marker_bytes(marker_path: &Path, bytes: &[u8]) -> Result<MarkerState, StagingError> {
    match serde_json::from_slice::<StagingMarker>(bytes) {
        Ok(marker) if marker.format == STAGING_FORMAT => Ok(MarkerState::Owned),
        Ok(marker) => Err(StagingError::MarkerMismatch {
            path: marker_path.to_path_buf(),
            found: format!("format {}", marker.format),
        }),
        Err(e) => Err(StagingError::MarkerMismatch {
            path: marker_path.to_path_buf(),
            found: format!("unparseable: {e}"),
        }),
    }
}

/// Read a directory for best-effort walks: a missing directory is `None`
/// (the empty answer), any other failure warns and is also `None` — the
/// caller yields what it has instead of failing the walk.
fn read_dir_warn(path: &Path) -> Option<std::fs::ReadDir> {
    match std::fs::read_dir(path) {
        Ok(entries) => Some(entries),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => {
            tracing::warn!(
                path = %path.display(),
                error = %e,
                "could not read a staging directory; treating it as empty"
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use girpr_tempdir::TempDir;

    /// The empty-file MD5 and the RFC 1321 "a" MD5, the suite's two digests.
    const EMPTY_HEX: &str = "d41d8cd98f00b204e9800998ecf8427e";
    const A_HEX: &str = "0cc175b9c0f1b6a831c399e269772661";

    fn key(hex: &str, size: i64) -> IdentityKey {
        IdentityKey::new(Md5::try_parse_hex(hex).expect("a test digest"), size)
    }

    fn write_file(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("create the parent");
        std::fs::write(path, bytes).expect("write the fixture");
    }

    /// Publish `bytes` as `key` exactly as the stage executor does: claim a
    /// temp in the shard, write and sync it, then hand it to the store.
    fn publish_bytes(store: &StagingStore, key: IdentityKey, bytes: &[u8]) {
        let shard = store.shard_dir(&key.digest);
        std::fs::create_dir_all(&shard).expect("create the shard");
        let mut tmp =
            ClaimedTemp::claim(&shard, STAGE_TEMP_PREFIX, STAGE_TEMP_SUFFIX).expect("claim");
        tmp.as_file_mut().write_all(bytes).expect("write the temp");
        tmp.as_file().sync_all().expect("sync the temp");
        store.publish(tmp, key).expect("publish");
    }

    /// The blob path and shard spell the lowercase grammar round-trip: an
    /// uppercase manifest spelling normalises to lowercase hex, the shard
    /// is the digest's first two chars, and the size is plain decimal.
    #[test]
    fn blob_path_and_shard_spell_the_lowercase_grammar() {
        let temp = TempDir::new("girpr_test_staging", "grammar");
        let root = temp.join("store");
        let store = StagingStore::open(root.clone());

        let upper = key(&EMPTY_HEX.to_ascii_uppercase(), 42);
        assert_eq!(
            store.blob_path(upper),
            root.join("blobs")
                .join("d4")
                .join(format!("{EMPTY_HEX}_42.zst"))
        );
        assert_eq!(
            store.shard_dir(&upper.digest),
            root.join("blobs").join("d4")
        );
        // Size zero is a real size (the empty chunk) and spells `0`.
        assert_eq!(
            store
                .blob_path(key(A_HEX, 0))
                .file_name()
                .unwrap()
                .to_string_lossy(),
            format!("{A_HEX}_0.zst")
        );
        assert_eq!(store.root(), root.as_path());
        assert_eq!(store.marker_path(), root.join(STAGING_MARKER));
    }

    /// A negative size names no blob: the path carries no `.zst` file name,
    /// presence is always absent, publish refuses `InvalidInput` and drops
    /// the temp, and unlink is a no-op. Sizes past `i64::MAX` likewise
    /// never enumerate.
    #[test]
    fn a_negative_size_names_no_blob() {
        let temp = TempDir::new("girpr_test_staging", "negative");
        let store = StagingStore::open(temp.join("store"));
        let bad = key(EMPTY_HEX, -1);

        let path = store.blob_path(bad);
        assert_eq!(
            path.file_name().unwrap(),
            "d4",
            "no blob file name is spelled for a negative size: {}",
            path.display()
        );
        assert!(!store.present(bad));

        let shard = store.shard_dir(&bad.digest);
        std::fs::create_dir_all(&shard).unwrap();
        let mut tmp = ClaimedTemp::claim(&shard, STAGE_TEMP_PREFIX, STAGE_TEMP_SUFFIX).unwrap();
        let tmp_path = tmp.path().to_path_buf();
        tmp.as_file_mut().write_all(b"bytes").unwrap();
        let err = store.publish(tmp, bad).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{err}");
        assert!(!tmp_path.exists(), "the refused temp is removed, not left");
        assert!(!store.present(bad));
        store.unlink_corrupt(bad);

        // Hand-placed spellings a negative or oversized size would need are
        // outside the grammar too.
        write_file(&shard.join(format!("{EMPTY_HEX}_-1.zst")), b"x");
        write_file(
            &shard.join(format!("{EMPTY_HEX}_18446744073709551615.zst")),
            b"x",
        );
        assert!(store.enumerate().is_empty(), "neither spelling enumerates");
    }

    /// Enumeration keeps exactly the blob grammar: valid names in either
    /// MD5 case, and nothing else — shard mismatches, foreign shards and
    /// files, temp names, bad digests, bad sizes, wrong suffixes, blob-named
    /// directories and files outside the shards.
    #[test]
    fn enumerate_keeps_only_the_blob_grammar() {
        let temp = TempDir::new("girpr_test_staging", "enumerate");
        let store = StagingStore::open(temp.join("store"));
        let blobs = store.root().join(BLOBS_DIR);
        let d4 = blobs.join("d4");
        let oc = blobs.join("0c");

        // Valid (one in an uppercase MD5 spelling).
        write_file(&d4.join(format!("{EMPTY_HEX}_0.zst")), b"");
        write_file(&oc.join(format!("{A_HEX}_123.zst")), b"x");
        write_file(
            &oc.join(format!("{}_7.zst", A_HEX.to_ascii_uppercase())),
            b"x",
        );
        // Shard mismatch: a d4 digest filed under 0c.
        write_file(&oc.join(format!("{EMPTY_HEX}_5.zst")), b"x");
        // Foreign shard names and a file loose in `blobs/`.
        write_file(&blobs.join("zz").join(format!("{EMPTY_HEX}_5.zst")), b"x");
        write_file(
            &blobs.join("notashard").join(format!("{EMPTY_HEX}_5.zst")),
            b"x",
        );
        write_file(&blobs.join(format!("{EMPTY_HEX}_3.zst")), b"x");
        // Temp names never match the blob grammar.
        write_file(&d4.join("girpr-stage-abc123.part"), b"x");
        // Bad digest, bad sizes, wrong suffixes.
        write_file(&d4.join("notadigest_5.zst"), b"x");
        write_file(&d4.join(format!("{}_5.zst", &EMPTY_HEX[..31])), b"x");
        write_file(&d4.join(format!("{EMPTY_HEX}_abc.zst")), b"x");
        write_file(&d4.join(format!("{EMPTY_HEX}_.zst")), b"x");
        write_file(
            &d4.join(format!("{EMPTY_HEX}_99999999999999999999999.zst")),
            b"x",
        );
        write_file(&d4.join(format!("{EMPTY_HEX}_5.zip")), b"x");
        write_file(&d4.join(format!("{EMPTY_HEX}_5.ZST")), b"x");
        // A directory wearing a blob name is not a blob.
        std::fs::create_dir_all(d4.join(format!("{EMPTY_HEX}_9.zst"))).unwrap();

        let found = store.enumerate();
        let want: HashSet<IdentityKey> = [key(EMPTY_HEX, 0), key(A_HEX, 123), key(A_HEX, 7)]
            .into_iter()
            .collect();
        assert_eq!(found, want);
    }

    /// A store whose `blobs/` (or root) does not exist enumerates empty,
    /// and presence is absent: read-only runs over a never-created store
    /// create nothing and see nothing.
    #[test]
    fn enumerate_and_present_over_an_absent_store_are_empty() {
        let temp = TempDir::new("girpr_test_staging", "absent_store");
        let store = StagingStore::open(temp.join("never-created"));
        assert!(store.enumerate().is_empty());
        assert!(!store.present(key(EMPTY_HEX, 0)));
        assert_eq!(store.sweep_temps(), 0);
        assert!(!store.root().exists(), "reads create nothing");
    }

    /// The marker classification table: absent shapes, owned, both mismatch
    /// shapes, foreign shapes, and the two decided edges (a file at the
    /// root is foreign; a directory at the marker is an I/O classification).
    #[test]
    fn marker_classification_table() {
        let temp = TempDir::new("girpr_test_staging", "marker_table");

        // Absent directory.
        let absent = TempDir::absent("girpr_test_staging", "marker_absent");
        assert_eq!(
            check_foreign_or_marker(&absent.to_path_buf()).ok(),
            Some(MarkerState::Absent)
        );

        let case = |name: &str| temp.subdir(name);

        // Empty directory.
        assert_eq!(
            check_foreign_or_marker(&case("empty")).ok(),
            Some(MarkerState::Absent)
        );
        // Only the lock file: a run crashed between lock and marker.
        let lock_only = case("lock_only");
        write_file(&lock_only.join(LOCK_FILE), b"pid=1\n");
        assert_eq!(
            check_foreign_or_marker(&lock_only).ok(),
            Some(MarkerState::Absent)
        );
        assert_eq!(LOCK_FILE, "girpr.lock");

        // Owned by a current-format marker, whatever else sits beside it.
        let owned = case("owned");
        write_file(&owned.join(STAGING_MARKER), b"{\"format\":1}\n");
        write_file(&owned.join(LOCK_FILE), b"pid=1\n");
        std::fs::create_dir_all(owned.join(BLOBS_DIR)).unwrap();
        assert_eq!(
            check_foreign_or_marker(&owned).ok(),
            Some(MarkerState::Owned)
        );

        // A future format: mismatch naming what was found.
        let future = case("future");
        write_file(&future.join(STAGING_MARKER), b"{\"format\":2}\n");
        match check_foreign_or_marker(&future) {
            Err(StagingError::MarkerMismatch { path, found }) => {
                assert_eq!(path, future.join(STAGING_MARKER));
                assert_eq!(found, "format 2");
            }
            other => panic!("format 2 must mismatch, got {other:?}"),
        }

        // Unparseable markers: junk JSON, a missing field, non-UTF-8 bytes.
        for (name, bytes) in [
            ("junk", &b"not json"[..]),
            ("no_format", &b"{}"[..]),
            ("non_utf8", &b"\xff\xfe"[..]),
        ] {
            let root = case(name);
            write_file(&root.join(STAGING_MARKER), bytes);
            match check_foreign_or_marker(&root) {
                Err(StagingError::MarkerMismatch { path, found }) => {
                    assert_eq!(path, root.join(STAGING_MARKER), "{name}");
                    assert!(found.starts_with("unparseable: "), "{name}: {found:?}");
                }
                other => panic!("{name} must mismatch, got {other:?}"),
            }
        }

        // Foreign: non-empty without a marker, with or without the lock.
        let foreign = case("foreign");
        write_file(&foreign.join("hello.txt"), b"hello");
        match check_foreign_or_marker(&foreign) {
            Err(StagingError::ForeignDir { path }) => assert_eq!(path, foreign),
            other => panic!("foreign dir must refuse, got {other:?}"),
        }
        let foreign_lock = case("foreign_lock");
        write_file(&foreign_lock.join(LOCK_FILE), b"pid=1\n");
        write_file(&foreign_lock.join(BLOBS_DIR).join("x"), b"x");
        assert!(matches!(
            check_foreign_or_marker(&foreign_lock),
            Err(StagingError::ForeignDir { .. })
        ));

        // Decided edge: a regular file at the root is ForeignDir (the path
        // is refused), and a directory at the marker path is Io (the
        // marker cannot be read).
        let a_file = temp.join("a_file");
        std::fs::write(&a_file, b"x").unwrap();
        assert!(matches!(
            check_foreign_or_marker(&a_file),
            Err(StagingError::ForeignDir { .. })
        ));
        let marker_dir = case("marker_dir");
        std::fs::create_dir_all(marker_dir.join(STAGING_MARKER)).unwrap();
        assert!(matches!(
            check_foreign_or_marker(&marker_dir),
            Err(StagingError::Io(_))
        ));
    }

    /// Overlap is component-wise and either-direction: nesting and equality
    /// overlap, a sibling sharing a name prefix does not.
    #[test]
    fn paths_overlap_both_directions_equality_and_sibling_prefix() {
        let a = Path::new("/a/b");
        let nested = Path::new("/a/b/c");
        assert!(paths_overlap(a, nested));
        assert!(paths_overlap(nested, a));
        assert!(paths_overlap(a, a), "equality overlaps");
        assert!(
            paths_overlap(a, Path::new("/a/b/")),
            "a trailing slash is the same path"
        );
        assert!(!paths_overlap(a, Path::new("/a/bc")), "/a/b vs /a/bc");
        assert!(!paths_overlap(Path::new("/a/bc"), a));
        assert!(!paths_overlap(a, Path::new("/a/c")));
        assert!(!paths_overlap(Path::new("/x"), Path::new("/y")));
        assert!(paths_overlap(Path::new("/"), a));
        assert!(paths_overlap(Path::new("game"), Path::new("game/staging")));
        assert!(!paths_overlap(Path::new("game"), Path::new("game2")));
    }

    /// Case folding follows the host, mirroring `path_key`: on Windows the
    /// same letters in another case overlap; elsewhere they are distinct
    /// components and do not.
    #[test]
    fn paths_overlap_folds_case_where_the_host_does() {
        #[cfg(windows)]
        {
            assert!(paths_overlap(
                Path::new(r"C:\Game"),
                Path::new(r"c:\game\staging")
            ));
            assert!(paths_overlap(
                Path::new(r"c:\game\staging"),
                Path::new(r"C:\Game")
            ));
        }
        #[cfg(not(windows))]
        {
            assert!(!paths_overlap(
                Path::new("/Game"),
                Path::new("/game/staging")
            ));
        }
    }

    /// Publish then present round-trips through the shard directory, and
    /// the published bytes are the temp's bytes at the final name.
    #[test]
    fn publish_present_and_enumerate_round_trip() {
        let temp = TempDir::new("girpr_test_staging", "round_trip");
        let store = StagingStore::open(temp.join("store"));
        let k = key(EMPTY_HEX, 4);

        assert!(!store.present(k));
        publish_bytes(&store, k, b"data");
        assert!(store.present(k));
        assert_eq!(std::fs::read(store.blob_path(k)).unwrap(), b"data");
        assert_eq!(store.enumerate(), HashSet::from([k]));
    }

    /// Publish creates the shard directory itself: a temp claimed at the
    /// root lands in a shard that did not exist when the store opened.
    #[test]
    fn publish_creates_the_shard_directory() {
        let temp = TempDir::new("girpr_test_staging", "publish_creates_shard");
        let store = StagingStore::open(temp.join("store"));
        std::fs::create_dir_all(store.root()).unwrap();
        let k = key(A_HEX, 3);
        assert!(!store.shard_dir(&k.digest).exists());

        let mut tmp =
            ClaimedTemp::claim(store.root(), STAGE_TEMP_PREFIX, STAGE_TEMP_SUFFIX).unwrap();
        tmp.as_file_mut().write_all(b"abc").unwrap();
        store.publish(tmp, k).unwrap();

        assert!(store.blob_path(k).is_file());
        assert!(store.present(k));
    }

    /// `ClaimedTemp::persist` replaces: publishing a second gated temp over
    /// a complete blob overwrites it. That is the pinned contract (the
    /// stage executor's present-check keeps it from arising in practice);
    /// the no-clobber refusal belongs to the marker write, tested below.
    #[test]
    fn publish_replaces_an_existing_complete_blob() {
        let temp = TempDir::new("girpr_test_staging", "publish_replaces");
        let store = StagingStore::open(temp.join("store"));
        let k = key(EMPTY_HEX, 3);

        publish_bytes(&store, k, b"old");
        publish_bytes(&store, k, b"new");
        assert_eq!(std::fs::read(store.blob_path(k)).unwrap(), b"new");
        assert!(store.present(k));
    }

    /// `unlink_corrupt` removes the blob, tolerates its absence, and
    /// leaves the shard directory itself standing.
    #[test]
    fn unlink_corrupt_removes_the_blob_best_effort() {
        let temp = TempDir::new("girpr_test_staging", "unlink");
        let store = StagingStore::open(temp.join("store"));
        let k = key(EMPTY_HEX, 3);

        store.unlink_corrupt(k);
        publish_bytes(&store, k, b"bad");
        assert!(store.present(k));
        store.unlink_corrupt(k);
        assert!(!store.present(k));
        assert!(!store.blob_path(k).exists());
        assert!(store.shard_dir(&k.digest).is_dir());
        store.unlink_corrupt(k);
    }

    /// The sweep removes only claim-shaped temps (`girpr-stage-*.part`,
    /// including one a real `ClaimedTemp` claim produced and a crashed run
    /// left behind via `keep`) inside shard directories — never blobs,
    /// foreign files, other patterns, root temps, non-shard temps, or
    /// blob-named directories.
    #[test]
    fn sweep_removes_only_our_temps_inside_shards() {
        let temp = TempDir::new("girpr_test_staging", "sweep");
        let store = StagingStore::open(temp.join("store"));
        let blobs = store.root().join(BLOBS_DIR);
        let d4 = blobs.join("d4");
        std::fs::create_dir_all(&d4).unwrap();

        let blob = d4.join(format!("{EMPTY_HEX}_0.zst"));
        write_file(&blob, b"blob");
        write_file(&d4.join("girpr-stage-abc123.part"), b"t");
        write_file(&d4.join("girpr-stage-.part"), b"t");
        let claimed = ClaimedTemp::claim(&d4, STAGE_TEMP_PREFIX, STAGE_TEMP_SUFFIX).unwrap();
        let claimed_name = claimed
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(
            claimed_name.starts_with(STAGE_TEMP_PREFIX)
                && claimed_name.ends_with(STAGE_TEMP_SUFFIX),
            "the claim shape the sweep must match: {claimed_name}"
        );
        let claimed_path = claimed.keep().unwrap();

        // Everything that must survive: foreign files in the shard, near
        // patterns, a blob-named directory, the marker temp pattern, a temp
        // at the root, and a temp in a non-shard directory.
        write_file(&d4.join("foreign.txt"), b"x");
        write_file(&d4.join("girpr-stage-nosuffix"), b"x");
        write_file(&d4.join("girpr-staging-abc.part"), b"x");
        write_file(&d4.join("other-stage-abc.part"), b"x");
        std::fs::create_dir_all(d4.join("girpr-stage-dir.part")).unwrap();
        write_file(&store.root().join("girpr-stage-root.part"), b"x");
        write_file(&blobs.join("zz").join("girpr-stage-zz.part"), b"x");

        assert_eq!(store.sweep_temps(), 3, "two hand-named + one claimed temp");
        assert!(!claimed_path.exists());
        assert_eq!(std::fs::read(&blob).unwrap(), b"blob");
        for kept in [
            "foreign.txt",
            "girpr-stage-nosuffix",
            "girpr-staging-abc.part",
            "other-stage-abc.part",
        ] {
            assert!(d4.join(kept).is_file(), "kept: {kept}");
        }
        assert!(d4.join("girpr-stage-dir.part").is_dir());
        assert!(store.root().join("girpr-stage-root.part").is_file());
        assert!(blobs.join("zz").join("girpr-stage-zz.part").is_file());
        assert_eq!(store.sweep_temps(), 0, "a second sweep finds none");
    }

    /// `ensure_marker` creates the root and marker when absent, leaves an
    /// owned marker byte-for-byte alone, and refuses — writing nothing —
    /// a foreign directory or a foreign marker.
    #[test]
    fn ensure_marker_writes_once_and_never_clobbers() {
        let temp = TempDir::new("girpr_test_staging", "ensure_marker");

        // Absent root: created, with the exact published bytes.
        let absent = TempDir::absent("girpr_test_staging", "marker_new");
        let store = StagingStore::open(absent.to_path_buf());
        store.ensure_marker().unwrap();
        assert_eq!(
            std::fs::read(store.marker_path()).unwrap(),
            b"{\"format\":1}\n"
        );
        assert_eq!(
            check_foreign_or_marker(store.root()).ok(),
            Some(MarkerState::Owned)
        );
        // A second call is a no-op on an owned root.
        store.ensure_marker().unwrap();
        assert_eq!(
            std::fs::read(store.marker_path()).unwrap(),
            b"{\"format\":1}\n"
        );
        // The temp the write claimed is gone (published, not left behind).
        let root_names: Vec<String> = std::fs::read_dir(store.root())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(root_names, [STAGING_MARKER]);

        // Lock-only root gains a marker; the lock file is untouched.
        let lock_only = temp.subdir("lock_only");
        write_file(&lock_only.join(LOCK_FILE), b"pid=1\n");
        let store = StagingStore::open(lock_only.clone());
        store.ensure_marker().unwrap();
        assert_eq!(
            std::fs::read(lock_only.join(LOCK_FILE)).unwrap(),
            b"pid=1\n"
        );
        assert_eq!(
            check_foreign_or_marker(&lock_only).ok(),
            Some(MarkerState::Owned)
        );

        // An owned marker with foreign spacing is not rewritten.
        let owned = temp.subdir("owned_spaced");
        write_file(&owned.join(STAGING_MARKER), b"{ \"format\": 1 }\n");
        StagingStore::open(owned.clone()).ensure_marker().unwrap();
        assert_eq!(
            std::fs::read(owned.join(STAGING_MARKER)).unwrap(),
            b"{ \"format\": 1 }\n"
        );

        // A foreign marker is refused and byte-for-byte untouched: the
        // no-clobber publish protects it even though the write is atomic.
        let foreign_marker = temp.subdir("foreign_marker");
        write_file(&foreign_marker.join(STAGING_MARKER), b"{\"format\":2}\n");
        match StagingStore::open(foreign_marker.clone()).ensure_marker() {
            Err(StagingError::MarkerMismatch { found, .. }) => assert_eq!(found, "format 2"),
            other => panic!("a foreign marker must refuse, got {other:?}"),
        }
        assert_eq!(
            std::fs::read(foreign_marker.join(STAGING_MARKER)).unwrap(),
            b"{\"format\":2}\n"
        );

        // A foreign directory gains no marker.
        let foreign = temp.subdir("foreign_dir");
        write_file(&foreign.join("hello.txt"), b"hello");
        assert!(matches!(
            StagingStore::open(foreign.clone()).ensure_marker(),
            Err(StagingError::ForeignDir { .. })
        ));
        assert!(!foreign.join(STAGING_MARKER).exists());
    }

    /// The hand-rolled error's display names the path and the finding, and
    /// `Io` sources the wrapped error like `StateError::Io` does.
    #[test]
    fn staging_error_display_and_source() {
        let foreign = StagingError::ForeignDir {
            path: PathBuf::from("/somewhere"),
        };
        let text = foreign.to_string();
        assert!(text.contains("/somewhere"), "{text}");
        assert!(text.contains(STAGING_MARKER), "{text}");
        assert!(foreign.source().is_none());

        let mismatch = StagingError::MarkerMismatch {
            path: PathBuf::from("/somewhere/girpr-staging.json"),
            found: "format 2".to_owned(),
        };
        let text = mismatch.to_string();
        assert!(text.contains("format 2"), "{text}");
        assert!(text.contains(STAGING_MARKER), "{text}");

        let io_err = StagingError::Io(io::Error::new(io::ErrorKind::NotFound, "gone fishing"));
        assert!(io_err.to_string().contains("gone fishing"));
        assert_eq!(
            io_err.source().expect("Io sources its error").to_string(),
            "gone fishing"
        );
    }
}
