//! Why a bundle could not be opened, a root could not be listed, or a file
//! could not be rebuilt from its retained blobs.

use crate::assemble::AssemblyError;
use crate::blobs::BlobError;
use crate::blobs::chunks::Set;

/// Why a bundle directory could not be read as a bundle.
///
/// Which document or field failed, and the values that decide it, are fields;
/// the `Display` wording is the established one each failure has always
/// carried, so a caller that renders the error — at a failure record, in a
/// log, in a test assertion — keeps byte-identical output.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BundleError {
    /// The path given is not a directory at all.
    #[error(
        "{root} is not a directory; --artifact takes the bundle root, the directory \
         holding MANIFEST.json"
    )]
    NotADirectory {
        /// The path that is not a directory, as displayed to the reader.
        root: String,
    },
    /// The directory holds no `MANIFEST.json`.
    #[error("{path}: not found; a bundle root holds a MANIFEST.json")]
    ManifestNotFound {
        /// The manifest that was not found.
        path: String,
    },
    /// The manifest declares a schema version this build does not read.
    #[error(
        "{path}: schema version {version} is not the current {current}; this bundle was \
         written by an older gircap and its patchmaps carry a different shape.\n\
         \x20   capture a current bundle with:  cargo run -p gircap -- capture --out {root}"
    )]
    UnsupportedManifestVersion {
        /// The manifest whose version was refused.
        path: String,
        /// The schema version the manifest declares.
        version: u32,
        /// The schema version this build reads.
        current: u32,
        /// The bundle root, named in the command that makes a current bundle.
        root: String,
    },
    /// The document's bytes are not the JSON its type expects.
    #[error("{path}: {detail}")]
    InvalidJson {
        /// The document that did not parse.
        path: String,
        /// The parser's refusal, as text.
        detail: String,
    },
    /// The document could not be read from disk.
    #[error("{path}: {detail}")]
    ReadFailed {
        /// The document that could not be read.
        path: String,
        /// The operating system's refusal, as text.
        detail: String,
    },
    /// A document other than `MANIFEST.json` declares another schema version.
    #[error(
        "{path}: schema version {version} is not the current {current}; this document was \
         written by a different gircap schema and cannot be read safely"
    )]
    UnsupportedDocumentVersion {
        /// The document whose version was refused.
        path: String,
        /// The schema version the document declares.
        version: u64,
        /// The schema version this build reads.
        current: u32,
    },
    /// A required document carries no schema version at all.
    #[error(
        "{path}: no schema_version; this document was not written by a gircap \
         build this reader understands"
    )]
    DocumentWithoutVersion {
        /// The document with no version.
        path: String,
    },
    /// A path the reader had to open could not be read.
    #[error("cannot read {path}: {detail}")]
    CannotRead {
        /// The path that could not be read.
        path: String,
        /// Why it could not be read, as text.
        detail: String,
    },
    /// An entry of a directory that had to be enumerated could not be read.
    #[error("cannot read an entry of {dir}: {detail}")]
    CannotReadEntry {
        /// The directory whose entry could not be read.
        dir: String,
        /// Why it could not be read, as text.
        detail: String,
    },
    /// Two patchmap documents declare the same capture.
    #[error("two patchmaps declare capture_id {capture_id:?}: {first} and {second}")]
    DuplicatePatchmap {
        /// The capture id both documents declare.
        capture_id: String,
        /// The first document, as displayed to the reader.
        first: String,
        /// The second document, as displayed to the reader.
        second: String,
    },
    /// The chunk index's arithmetic does not hold.
    ///
    /// Transparent: the index check's own wording is the whole message,
    /// exactly as propagation carried it before.
    #[error(transparent)]
    Index(#[from] BlobError),
    /// A `MANIFEST.json` resolves outside the bundle root that holds it.
    #[error("{path}: MANIFEST.json resolves outside the bundle root; refused")]
    ManifestOutsideRoot {
        /// The manifest that resolves outside its root.
        path: String,
    },
    /// A `MANIFEST.json` declares no schema version this build can read.
    #[error("{path}: no schema_version; this is not a bundle gircap wrote")]
    ManifestWithoutVersion {
        /// The manifest with no readable version.
        path: String,
    },
    /// The manifest's capture id is not one file-name component.
    #[error("MANIFEST.json capture.id {problem}")]
    CaptureIdProblem {
        /// Why the capture id cannot be a component.
        problem: String,
    },
    /// A blob's stored path leaves the bundle.
    #[error("chunks/index.json blob {chunk_id} stored_path {problem}")]
    BlobStoredPathProblem {
        /// The blob whose stored path was refused.
        chunk_id: String,
        /// Why the stored path was refused.
        problem: String,
    },
    /// A blob's reference path leaves the bundle.
    #[error("chunks/index.json blob {chunk_id} referenced_by path {problem}")]
    BlobReferencePathProblem {
        /// The blob whose reference path was refused.
        chunk_id: String,
        /// Why the reference path was refused.
        problem: String,
    },
    /// A patchmap's path leaves the bundle.
    #[error("patchmaps/{capture_id}.json path {problem}")]
    PatchmapPathProblem {
        /// The capture whose patchmap path was refused.
        capture_id: String,
        /// Why the path was refused.
        problem: String,
    },
    /// A patchmap's result path leaves the bundle.
    #[error("patchmaps/{capture_id}.json expectations.result_path {problem}")]
    PatchmapResultPathProblem {
        /// The capture whose result path was refused.
        capture_id: String,
        /// Why the result path was refused.
        problem: String,
    },
    /// An error response's stored path leaves the bundle.
    #[error("api/error_responses.json seq {seq} stored_path {problem}")]
    ErrorResponseStoredPathProblem {
        /// The recorded response whose stored path was refused.
        seq: u64,
        /// Why the stored path was refused.
        problem: String,
    },
    /// A path-map entry's logical path leaves the bundle.
    #[error("diagnostics/path_map.json logical path {problem}")]
    PathMapLogicalPathProblem {
        /// Why the logical path was refused.
        problem: String,
    },
    /// A path-map entry's on-disk path leaves the bundle.
    #[error("diagnostics/path_map.json on_disk path {problem}")]
    PathMapOnDiskPathProblem {
        /// Why the on-disk path was refused.
        problem: String,
    },
    /// A path-map entry does not give the escaped spelling the rule gives.
    #[error(
        "diagnostics/path_map.json maps {logical:?} to {on_disk:?}, but the rule gives {expected:?}"
    )]
    PathMapMappingMismatch {
        /// The entry's logical path.
        logical: String,
        /// The entry's on-disk path.
        on_disk: String,
        /// The on-disk path the escape rule gives for the logical one.
        expected: String,
    },
}

/// Why a root could not be inventoried as a list of bundles.
///
/// Which path could not be read, and why, are fields; the `Display` wording
/// is the established one each failure has always carried, so a caller that
/// renders the error keeps byte-identical output.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ListError {
    /// The root given is not a directory at all.
    #[error("{root} is not a directory")]
    NotADirectory {
        /// The root that is not a directory, as displayed to the reader.
        root: String,
    },
    /// A directory, entry or manifest the walk had to read could not be read.
    #[error("cannot read {path}: {detail}")]
    CannotRead {
        /// The path that could not be read.
        path: String,
        /// Why it could not be read, as text.
        detail: String,
    },
    /// A bundle's manifest could not be read while probing it.
    ///
    /// Transparent: the probe's own wording is the whole message, exactly as
    /// propagation carried it before.
    #[error(transparent)]
    ManifestRead(#[from] BundleError),
}

/// Why a file could not be rebuilt from the retained blobs, or rebuilt bytes
/// do not match the bytes the bundle shipped.
///
/// Which condition failed, and the values that decide it, are fields; the
/// `Display` wording is the established one each failure has always carried,
/// so a caller that renders the error — at a failure record, in a log, in a
/// test assertion — keeps byte-identical output.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RebuildError {
    /// The side's declared size is negative.
    #[error("{label}: declares a negative size {declared_size} B")]
    NegativeDeclaredSize {
        /// Which side of which file was being rebuilt.
        label: String,
        /// The negative declared size.
        declared_size: i64,
    },
    /// The index references no chunks for the side being rebuilt.
    #[error("{label}: the index references no chunks for it")]
    NoReferences {
        /// Which side of which file was being rebuilt.
        label: String,
    },
    /// A chunk is placed at a negative offset.
    #[error("{label}: chunk {chunk_id} declares offset {offset}, which is negative")]
    NegativeOffset {
        /// Which side of which file was being rebuilt.
        label: String,
        /// The chunk placed at a negative offset.
        chunk_id: String,
        /// The negative offset.
        offset: i64,
    },
    /// A chunk's decompressed length does not fit in an `i64`.
    #[error("{label}: chunk {chunk_id} declares length {length}, which does not fit i64")]
    LengthDoesNotFit {
        /// Which side of which file was being rebuilt.
        label: String,
        /// The chunk whose length does not fit.
        chunk_id: String,
        /// The length that does not fit, as the cast recorded it.
        length: i64,
    },
    /// A chunk's offset plus its length overflows `i64`.
    #[error("{label}: chunk {chunk_id} at offset {offset} + length {length} overflows i64")]
    OffsetLengthOverflow {
        /// Which side of which file was being rebuilt.
        label: String,
        /// The chunk whose end overflows.
        chunk_id: String,
        /// The chunk's offset.
        offset: i64,
        /// The chunk's length.
        length: i64,
    },
    /// The chunk lengths together overflow `i64`.
    #[error(
        "{label}: the chunk lengths overflow i64 at chunk {chunk_id} \
         (length {length}, running total {running_total} B)"
    )]
    ChunkLengthsOverflow {
        /// Which side of which file was being rebuilt.
        label: String,
        /// The chunk at which the total overflowed.
        chunk_id: String,
        /// That chunk's length.
        length: i64,
        /// The running total before that chunk.
        running_total: i64,
    },
    /// The chunks could not be tiled into the file.
    ///
    /// Transparent: the tiling's own wording is the whole message, exactly as
    /// propagation carried it before.
    #[error(transparent)]
    Assembly(#[from] AssemblyError),
    /// The index and the patchmap disagree about a side's chunk count.
    #[error("{capture_id}: the index names {named} {role} chunks, the patchmap says {declared}")]
    SideChunkCountMismatch {
        /// The capture whose side counts disagree.
        capture_id: String,
        /// How many chunks the index names for the side.
        named: usize,
        /// The role the side is retained for.
        role: Set,
        /// How many chunks the patchmap says the side has.
        declared: usize,
    },
    /// Rebuilt bytes differ from the bytes the bundle shipped.
    #[error(
        "{label}: {rebuilt_len} B rebuilt vs {shipped_len} B shipped, first difference at \
         offset {first_difference}"
    )]
    ShippedBytesMismatch {
        /// What was compared, usually the tree and file being rebuilt.
        label: String,
        /// How many bytes were rebuilt.
        rebuilt_len: usize,
        /// How many bytes were shipped.
        shipped_len: usize,
        /// The offset of the first differing byte.
        first_difference: usize,
    },
}

#[cfg(test)]
mod tests {
    use crate::assemble::AssemblyError;
    use crate::blobs::BlobError;
    use crate::blobs::chunks::Set;

    use super::{BundleError, ListError, RebuildError};

    /// Every typed bundle failure renders the wording it has always carried.
    ///
    /// The producers pin the wordings reachable through their flows; this pins
    /// each variant's own rendering, whole-message, so a rewording in any one
    /// template is a failing test here rather than a changed failure record.
    #[test]
    fn every_bundle_error_renders_its_established_wording() {
        let cases: Vec<(String, String)> = vec![
            (
                BundleError::NotADirectory {
                    root: "root".into(),
                }
                .to_string(),
                "root is not a directory; --artifact takes the bundle root, the directory \
                 holding MANIFEST.json"
                    .into(),
            ),
            (
                BundleError::ManifestNotFound {
                    path: "root/MANIFEST.json".into(),
                }
                .to_string(),
                "root/MANIFEST.json: not found; a bundle root holds a MANIFEST.json".into(),
            ),
            (
                BundleError::UnsupportedManifestVersion {
                    path: "root/MANIFEST.json".into(),
                    version: 1,
                    current: 3,
                    root: "root".into(),
                }
                .to_string(),
                "root/MANIFEST.json: schema version 1 is not the current 3; this bundle was \
                 written by an older gircap and its patchmaps carry a different shape.\n\
                 \x20   capture a current bundle with:  cargo run -p gircap -- capture --out root"
                    .into(),
            ),
            (
                BundleError::InvalidJson {
                    path: "root/MANIFEST.json".into(),
                    detail: "expected value at line 1 column 2".into(),
                }
                .to_string(),
                "root/MANIFEST.json: expected value at line 1 column 2".into(),
            ),
            (
                BundleError::ReadFailed {
                    path: "root/chunks/index.json".into(),
                    detail: "permission denied".into(),
                }
                .to_string(),
                "root/chunks/index.json: permission denied".into(),
            ),
            (
                BundleError::UnsupportedDocumentVersion {
                    path: "root/chunks/index.json".into(),
                    version: 1,
                    current: 3,
                }
                .to_string(),
                "root/chunks/index.json: schema version 1 is not the current 3; this \
                 document was written by a different gircap schema and cannot be read safely"
                    .into(),
            ),
            (
                BundleError::DocumentWithoutVersion {
                    path: "root/chunks/index.json".into(),
                }
                .to_string(),
                "root/chunks/index.json: no schema_version; this document was not written \
                 by a gircap build this reader understands"
                    .into(),
            ),
            (
                BundleError::CannotRead {
                    path: "root/MANIFEST.json".into(),
                    detail: "permission denied".into(),
                }
                .to_string(),
                "cannot read root/MANIFEST.json: permission denied".into(),
            ),
            (
                BundleError::CannotReadEntry {
                    dir: "root/patchmaps".into(),
                    detail: "permission denied".into(),
                }
                .to_string(),
                "cannot read an entry of root/patchmaps: permission denied".into(),
            ),
            (
                BundleError::DuplicatePatchmap {
                    capture_id: "cap".into(),
                    first: "root/patchmaps/cap.json".into(),
                    second: "root/patchmaps/added+1.json".into(),
                }
                .to_string(),
                "two patchmaps declare capture_id \"cap\": root/patchmaps/cap.json and \
                 root/patchmaps/added+1.json"
                    .into(),
            ),
            (
                BundleError::Index(BlobError::NoStoredPath {
                    chunk_id: "x".into(),
                })
                .to_string(),
                "chunk x has no stored blob".into(),
            ),
            (
                BundleError::ManifestOutsideRoot {
                    path: "root/MANIFEST.json".into(),
                }
                .to_string(),
                "root/MANIFEST.json: MANIFEST.json resolves outside the bundle root; refused"
                    .into(),
            ),
            (
                BundleError::ManifestWithoutVersion {
                    path: "root/MANIFEST.json".into(),
                }
                .to_string(),
                "root/MANIFEST.json: no schema_version; this is not a bundle gircap wrote".into(),
            ),
            (
                BundleError::CaptureIdProblem {
                    problem: "\"../../escape\" escapes the bundle root".into(),
                }
                .to_string(),
                "MANIFEST.json capture.id \"../../escape\" escapes the bundle root".into(),
            ),
            (
                BundleError::BlobStoredPathProblem {
                    chunk_id: "x".into(),
                    problem: "\"../escape\" escapes the bundle root".into(),
                }
                .to_string(),
                "chunks/index.json blob x stored_path \"../escape\" escapes the bundle root".into(),
            ),
            (
                BundleError::BlobReferencePathProblem {
                    chunk_id: "x".into(),
                    problem: "\"../escape\" escapes the bundle root".into(),
                }
                .to_string(),
                "chunks/index.json blob x referenced_by path \"../escape\" escapes the \
                 bundle root"
                    .into(),
            ),
            (
                BundleError::PatchmapPathProblem {
                    capture_id: "cap".into(),
                    problem: "\"../escape\" escapes the bundle root".into(),
                }
                .to_string(),
                "patchmaps/cap.json path \"../escape\" escapes the bundle root".into(),
            ),
            (
                BundleError::PatchmapResultPathProblem {
                    capture_id: "cap".into(),
                    problem: "\"../escape\" escapes the bundle root".into(),
                }
                .to_string(),
                "patchmaps/cap.json expectations.result_path \"../escape\" escapes the \
                 bundle root"
                    .into(),
            ),
            (
                BundleError::ErrorResponseStoredPathProblem {
                    seq: 7,
                    problem: "\"../escape\" escapes the bundle root".into(),
                }
                .to_string(),
                "api/error_responses.json seq 7 stored_path \"../escape\" escapes the \
                 bundle root"
                    .into(),
            ),
            (
                BundleError::PathMapLogicalPathProblem {
                    problem: "\"../escape\" escapes the bundle root".into(),
                }
                .to_string(),
                "diagnostics/path_map.json logical path \"../escape\" escapes the bundle \
                 root"
                    .into(),
            ),
            (
                BundleError::PathMapOnDiskPathProblem {
                    problem: "\"../escape\" escapes the bundle root".into(),
                }
                .to_string(),
                "diagnostics/path_map.json on_disk path \"../escape\" escapes the bundle \
                 root"
                    .into(),
            ),
            (
                BundleError::PathMapMappingMismatch {
                    logical: "a/CON".into(),
                    on_disk: "a/b".into(),
                    expected: "a/%CON".into(),
                }
                .to_string(),
                "diagnostics/path_map.json maps \"a/CON\" to \"a/b\", but the rule gives \
                 \"a/%CON\""
                    .into(),
            ),
        ];
        for (got, want) in &cases {
            assert_eq!(got, want);
        }
    }

    /// Every typed list failure renders the wording it has always carried.
    #[test]
    fn every_list_error_renders_its_established_wording() {
        let cases: Vec<(String, String)> = vec![
            (
                ListError::NotADirectory {
                    root: "root".into(),
                }
                .to_string(),
                "root is not a directory".into(),
            ),
            (
                ListError::CannotRead {
                    path: "root/sub".into(),
                    detail: "permission denied".into(),
                }
                .to_string(),
                "cannot read root/sub: permission denied".into(),
            ),
            (
                ListError::ManifestRead(BundleError::CannotRead {
                    path: "root/MANIFEST.json".into(),
                    detail: "permission denied".into(),
                })
                .to_string(),
                "cannot read root/MANIFEST.json: permission denied".into(),
            ),
        ];
        for (got, want) in &cases {
            assert_eq!(got, want);
        }
    }

    /// Every typed rebuild failure renders the wording it has always carried.
    #[test]
    fn every_rebuild_error_renders_its_established_wording() {
        let label = "7.0.0 dll (materialize_old)";
        let cases: Vec<(String, String)> = vec![
            (
                RebuildError::NegativeDeclaredSize {
                    label: label.into(),
                    declared_size: -1,
                }
                .to_string(),
                "7.0.0 dll (materialize_old): declares a negative size -1 B".into(),
            ),
            (
                RebuildError::NoReferences {
                    label: label.into(),
                }
                .to_string(),
                "7.0.0 dll (materialize_old): the index references no chunks for it".into(),
            ),
            (
                RebuildError::NegativeOffset {
                    label: label.into(),
                    chunk_id: "x".into(),
                    offset: -2,
                }
                .to_string(),
                "7.0.0 dll (materialize_old): chunk x declares offset -2, which is negative".into(),
            ),
            (
                RebuildError::LengthDoesNotFit {
                    label: label.into(),
                    chunk_id: "x".into(),
                    length: -1,
                }
                .to_string(),
                "7.0.0 dll (materialize_old): chunk x declares length -1, which does not \
                 fit i64"
                    .into(),
            ),
            (
                RebuildError::OffsetLengthOverflow {
                    label: label.into(),
                    chunk_id: "x".into(),
                    offset: i64::MAX,
                    length: 1,
                }
                .to_string(),
                format!(
                    "7.0.0 dll (materialize_old): chunk x at offset {MAX} + length 1 \
                     overflows i64",
                    MAX = i64::MAX
                ),
            ),
            (
                RebuildError::ChunkLengthsOverflow {
                    label: label.into(),
                    chunk_id: "x".into(),
                    length: 3,
                    running_total: i64::MAX - 1,
                }
                .to_string(),
                format!(
                    "7.0.0 dll (materialize_old): the chunk lengths overflow i64 at chunk x \
                     (length 3, running total {TOTAL} B)",
                    TOTAL = i64::MAX - 1
                ),
            ),
            (
                RebuildError::Assembly(AssemblyError::NoOldEntry { path: "dll".into() })
                    .to_string(),
                "dll: no old entry to reuse from".into(),
            ),
            (
                RebuildError::SideChunkCountMismatch {
                    capture_id: "cap".into(),
                    named: 3,
                    role: Set::MaterializeOld,
                    declared: 2,
                }
                .to_string(),
                "cap: the index names 3 materialize_old chunks, the patchmap says 2".into(),
            ),
            (
                RebuildError::ShippedBytesMismatch {
                    label: "game/dll".into(),
                    rebuilt_len: 4,
                    shipped_len: 3,
                    first_difference: 2,
                }
                .to_string(),
                "game/dll: 4 B rebuilt vs 3 B shipped, first difference at offset 2".into(),
            ),
        ];
        for (got, want) in &cases {
            assert_eq!(got, want);
        }
    }
}
