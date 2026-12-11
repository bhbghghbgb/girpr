//! Why a manifest could not be decoded, checked, or diffed.

use girpr_proto::EntryCountError;

/// Why a manifest failed to decode, to pass its arithmetic check, or to diff.
///
/// Which condition failed, and the values that decide it, are fields; the
/// `Display` wording is the established one each failure has always carried,
/// so a caller that renders the error — at a failure record, in a log, in a
/// test assertion — keeps byte-identical output.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ManifestError {
    /// The entry count is past its cap, counted on the wire before decoding
    /// or re-checked on the decoded value.
    ///
    /// Transparent: the count walk's own wording is the whole message,
    /// exactly as rendering it carried before.
    #[error(transparent)]
    EntryCount(#[from] EntryCountError),
    /// The bytes are not a decodable chunk manifest.
    #[error("protobuf decode: {detail}")]
    Decode {
        /// The decoder's refusal, as text.
        detail: String,
    },
    /// A chunk's offset is negative.
    #[error("chunk {chunk_index} ({chunk_id}): offset {offset} is negative")]
    NegativeOffset {
        /// The chunk's index in its entry.
        chunk_index: usize,
        /// The chunk whose offset is negative.
        chunk_id: String,
        /// The negative offset.
        offset: i64,
    },
    /// A chunk's compressed size is negative.
    #[error("chunk {chunk_index} ({chunk_id}): compressed_size {compressed_size} is negative")]
    NegativeCompressedSize {
        /// The chunk's index in its entry.
        chunk_index: usize,
        /// The chunk whose compressed size is negative.
        chunk_id: String,
        /// The negative compressed size.
        compressed_size: i64,
    },
    /// A chunk's uncompressed size is negative.
    #[error("chunk {chunk_index} ({chunk_id}): uncompressed_size {uncompressed_size} is negative")]
    NegativeUncompressedSize {
        /// The chunk's index in its entry.
        chunk_index: usize,
        /// The chunk whose uncompressed size is negative.
        chunk_id: String,
        /// The negative uncompressed size.
        uncompressed_size: i64,
    },
    /// A chunk's offset plus its uncompressed size overflows `i64`.
    #[error(
        "chunk {chunk_index} ({chunk_id}): offset {offset} + uncompressed_size {uncompressed_size} overflows i64"
    )]
    OffsetOverflow {
        /// The chunk's index in its entry.
        chunk_index: usize,
        /// The chunk whose end overflows.
        chunk_id: String,
        /// The chunk's offset.
        offset: i64,
        /// The chunk's uncompressed size.
        uncompressed_size: i64,
    },
    /// Two manifests for different matching fields cannot be diffed.
    #[error("cannot diff {old} against {new}: the two manifests are different matching_fields")]
    DifferentMatchingFields {
        /// The old manifest's matching field.
        old: String,
        /// The new manifest's matching field.
        new: String,
    },
}

#[cfg(test)]
mod tests {
    use girpr_proto::{MAX_MANIFEST_CHUNKS, MAX_MANIFEST_FILES};

    use super::ManifestError;

    /// Every typed manifest failure renders the wording it has always carried.
    ///
    /// The producers pin the wordings reachable through their flows; this pins
    /// each variant's own rendering, whole-message, so a rewording in any one
    /// template is a failing test here rather than a changed failure record.
    #[test]
    fn every_manifest_error_renders_its_established_wording() {
        let cases: Vec<(String, String)> = vec![
            (
                ManifestError::EntryCount(girpr_proto::EntryCountError::FilesExceeded {
                    count: MAX_MANIFEST_FILES + 1,
                    max: MAX_MANIFEST_FILES,
                })
                .to_string(),
                "manifest file entry count 262145 exceeds the maximum of 262144".into(),
            ),
            (
                ManifestError::EntryCount(girpr_proto::EntryCountError::ChunksExceeded {
                    count: MAX_MANIFEST_CHUNKS + 1,
                    max: MAX_MANIFEST_CHUNKS,
                })
                .to_string(),
                "manifest chunk entry count 1048577 exceeds the maximum of 1048576".into(),
            ),
            (
                ManifestError::Decode {
                    detail: "invalid wire type".into(),
                }
                .to_string(),
                "protobuf decode: invalid wire type".into(),
            ),
            (
                ManifestError::NegativeOffset {
                    chunk_index: 1,
                    chunk_id: "x".into(),
                    offset: -7,
                }
                .to_string(),
                "chunk 1 (x): offset -7 is negative".into(),
            ),
            (
                ManifestError::NegativeCompressedSize {
                    chunk_index: 0,
                    chunk_id: "x".into(),
                    compressed_size: -1,
                }
                .to_string(),
                "chunk 0 (x): compressed_size -1 is negative".into(),
            ),
            (
                ManifestError::NegativeUncompressedSize {
                    chunk_index: 2,
                    chunk_id: "x".into(),
                    uncompressed_size: -3,
                }
                .to_string(),
                "chunk 2 (x): uncompressed_size -3 is negative".into(),
            ),
            (
                ManifestError::OffsetOverflow {
                    chunk_index: 0,
                    chunk_id: "x".into(),
                    offset: i64::MAX,
                    uncompressed_size: 1,
                }
                .to_string(),
                format!(
                    "chunk 0 (x): offset {MAX} + uncompressed_size 1 overflows i64",
                    MAX = i64::MAX
                ),
            ),
            (
                ManifestError::DifferentMatchingFields {
                    old: "game".into(),
                    new: "ja-jp".into(),
                }
                .to_string(),
                "cannot diff game against ja-jp: the two manifests are different matching_fields"
                    .into(),
            ),
        ];
        for (got, want) in &cases {
            assert_eq!(got, want);
        }
    }
}
