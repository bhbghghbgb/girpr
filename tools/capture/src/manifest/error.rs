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
    /// The `matching_field` is not one file-name component.
    #[error("manifest field {problem}")]
    InvalidMatchingField {
        /// Why the field was refused.
        problem: String,
    },
    /// The fetched archive does not begin with the zstd magic, though the
    /// API declared compression.
    #[error(
        "{len} bytes do not begin with the zstd magic {magic:?}, though the API \
         declared compression=1"
    )]
    ArchiveNotZstd {
        /// How many bytes arrived.
        len: usize,
        /// The bytes that arrived, quoted for the magic account.
        magic: Vec<u8>,
    },
    /// The archive's declared compressed size is not what arrived.
    #[error("declared compressed_size is {declared} but {arrived} bytes arrived")]
    DeclaredCompressedSizeMismatch {
        /// The size the API declared.
        declared: u64,
        /// How many bytes arrived.
        arrived: u64,
    },
    /// The archive's declared uncompressed size is not what it decompresses to.
    #[error(
        "declared uncompressed_size is {declared} but the archive decompresses \
         to {decompressed} bytes"
    )]
    DeclaredUncompressedSizeMismatch {
        /// The size the API declared.
        declared: u64,
        /// How many bytes the archive decompressed to.
        decompressed: u64,
    },
    /// Decoded manifest entries carry names that cannot be joined onto the
    /// bundle. `message` is the shown head of the list, rendered at
    /// construction (see [`ManifestError::refused_names`]).
    #[error("{total} refused name{suffix}: {message}")]
    RefusedNames {
        /// How many names were refused, in all.
        total: usize,
        /// The plural spelling for `total`: empty for one, `s` otherwise.
        suffix: &'static str,
        /// The shown names and the count of the rest, as one line.
        message: String,
    },
    /// The decompressed MD5 does not match the declared checksum, or the
    /// checksum does not match the manifest id's suffix.
    #[error(
        "decompressed md5 matches checksum: {decompressed_md5_matches}, checksum \
         matches id suffix: {checksum_matches_id_suffix}"
    )]
    ChecksumNotVerified {
        /// Whether the decompressed MD5 matches the declared checksum.
        decompressed_md5_matches: bool,
        /// Whether the checksum matches the manifest id's suffix.
        checksum_matches_id_suffix: bool,
    },
    /// The decoded counts do not reconcile against the declared stats.
    /// `detail` is the joined account, rendered at construction (see
    /// [`ManifestError::reconcile_mismatch`]).
    #[error("{detail}")]
    ReconcileMismatch {
        /// The joined per-field account.
        detail: String,
    },
    /// A manifest pair does not have both builds. `ending` is the plural
    /// spelling for `count` (see [`ManifestError::pair_too_short`]).
    #[error("the pair has {count} entr{ending}; both builds are needed")]
    PairTooShort {
        /// How many entries the pair has.
        count: usize,
        /// The plural spelling for `count`: `y` for one, `ies` otherwise.
        ending: &'static str,
    },
}

impl ManifestError {
    /// The refused-names refusal for `problems`, every offending name: the
    /// message names the first few and counts the rest, since it is for an
    /// operator rather than an archive. The full list, up to the rejection
    /// document's own cap, is recorded separately by the caller.
    pub fn refused_names(problems: Vec<String>) -> Self {
        /// How many refused names the message shows before counting the rest.
        const SHOWN: usize = 8;
        let total = problems.len();
        let mut message = problems
            .iter()
            .take(SHOWN)
            .map(|p| super::brief(p, 240))
            .collect::<Vec<_>>()
            .join("; ");
        if total > SHOWN {
            message.push_str(&format!("; and {} more", total - SHOWN));
        }
        ManifestError::RefusedNames {
            total,
            suffix: if total == 1 { "" } else { "s" },
            message,
        }
    }

    /// The reconcile refusal for `(field, declared, decoded)` mismatches.
    pub fn reconcile_mismatch(mismatches: Vec<(String, Option<u64>, u64)>) -> Self {
        ManifestError::ReconcileMismatch {
            detail: mismatches
                .iter()
                .map(|(n, d, a)| format!("{n}: declared {d:?}, decoded {a}"))
                .collect::<Vec<_>>()
                .join("; "),
        }
    }

    /// The short-pair refusal for a pair with `count` entries.
    pub fn pair_too_short(count: usize) -> Self {
        ManifestError::PairTooShort {
            count,
            ending: if count == 1 { "y" } else { "ies" },
        }
    }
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
            (
                ManifestError::InvalidMatchingField {
                    problem: "is empty".into(),
                }
                .to_string(),
                "manifest field is empty".into(),
            ),
            (
                ManifestError::ArchiveNotZstd {
                    len: 2,
                    magic: vec![0x28, 0x00],
                }
                .to_string(),
                "2 bytes do not begin with the zstd magic [40, 0], though the API \
                 declared compression=1"
                    .into(),
            ),
            (
                ManifestError::DeclaredCompressedSizeMismatch {
                    declared: 10,
                    arrived: 9,
                }
                .to_string(),
                "declared compressed_size is 10 but 9 bytes arrived".into(),
            ),
            (
                ManifestError::DeclaredUncompressedSizeMismatch {
                    declared: 10,
                    decompressed: 9,
                }
                .to_string(),
                "declared uncompressed_size is 10 but the archive decompresses to 9 bytes".into(),
            ),
            (
                ManifestError::refused_names(vec!["entry 0 \"a/b.\"".into()]).to_string(),
                "1 refused name: entry 0 \"a/b.\"".into(),
            ),
            (
                ManifestError::ChecksumNotVerified {
                    decompressed_md5_matches: false,
                    checksum_matches_id_suffix: true,
                }
                .to_string(),
                "decompressed md5 matches checksum: false, checksum matches id suffix: true".into(),
            ),
            (
                ManifestError::reconcile_mismatch(vec![
                    ("file_count".into(), Some(3), 2),
                    ("chunk_count".into(), None, 5),
                ])
                .to_string(),
                "file_count: declared Some(3), decoded 2; chunk_count: declared None, \
                 decoded 5"
                    .into(),
            ),
            (
                ManifestError::pair_too_short(1).to_string(),
                "the pair has 1 entry; both builds are needed".into(),
            ),
            (
                ManifestError::pair_too_short(0).to_string(),
                "the pair has 0 entries; both builds are needed".into(),
            ),
        ];
        for (got, want) in &cases {
            assert_eq!(got, want);
        }
    }
}
