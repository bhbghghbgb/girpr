//! Why a blob row or the chunk index could not be used as recorded.

/// Why the chunk index's arithmetic does not hold, or a blob row cannot give
/// up what it was asked for.
///
/// Which condition failed, and the values that decide it, are fields; the
/// `Display` wording is the established one each failure has always carried,
/// so a caller that renders the error — at a failure record, in a log, in a
/// test assertion — keeps byte-identical output.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BlobError {
    /// A blob's recorded decompressed size does not fit in an `i64`.
    #[error("chunks/index.json blob {chunk_id}: uncompressed_size {size} does not fit i64")]
    IndexSizeDoesNotFit {
        /// The blob whose size does not fit.
        chunk_id: String,
        /// The recorded size that does not fit.
        size: u64,
    },
    /// A blob's reference places it at a negative offset.
    #[error("chunks/index.json blob {chunk_id} referenced_by {path}: offset {offset} is negative")]
    NegativeReferenceOffset {
        /// The blob whose reference is negative.
        chunk_id: String,
        /// The file the reference places the blob in.
        path: String,
        /// The negative offset.
        offset: i64,
    },
    /// A blob's reference offset plus its decompressed size overflows `i64`.
    #[error(
        "chunks/index.json blob {chunk_id} referenced_by {path}: offset {offset} + \
         uncompressed_size {size} overflows i64"
    )]
    ReferenceOffsetOverflow {
        /// The blob whose reference overflows.
        chunk_id: String,
        /// The file the reference places the blob in.
        path: String,
        /// The offset that does not fit with the size added.
        offset: i64,
        /// The blob's decompressed size, as an `i64`.
        size: i64,
    },
    /// A blob row records no stored path.
    #[error("chunk {chunk_id} has no stored blob")]
    NoStoredPath {
        /// The chunk with no stored blob.
        chunk_id: String,
    },
    /// A blob row was never measured, so it has no decoded digest.
    #[error("chunk {chunk_id} was never measured")]
    NeverMeasured {
        /// The chunk that was never measured.
        chunk_id: String,
    },
    /// The directory every blob is written into could not be created.
    #[error("{dir}: {detail}")]
    CreateBlobDir {
        /// The directory that could not be created, as displayed to the reader.
        dir: String,
        /// The operating system's refusal, as text.
        detail: String,
    },
}

#[cfg(test)]
mod tests {
    use super::BlobError;

    /// Every typed blob failure renders the wording it has always carried.
    ///
    /// The producers pin the wordings reachable through their flows; this pins
    /// each variant's own rendering, whole-message, so a rewording in any one
    /// template is a failing test here rather than a changed failure record.
    #[test]
    fn every_blob_error_renders_its_established_wording() {
        let cases: Vec<(String, String)> = vec![
            (
                BlobError::IndexSizeDoesNotFit {
                    chunk_id: "x".into(),
                    size: u64::MAX,
                }
                .to_string(),
                format!(
                    "chunks/index.json blob x: uncompressed_size {MAX} does not fit i64",
                    MAX = u64::MAX
                ),
            ),
            (
                BlobError::NegativeReferenceOffset {
                    chunk_id: "x".into(),
                    path: "dll".into(),
                    offset: -1,
                }
                .to_string(),
                "chunks/index.json blob x referenced_by dll: offset -1 is negative".into(),
            ),
            (
                BlobError::ReferenceOffsetOverflow {
                    chunk_id: "x".into(),
                    path: "dll".into(),
                    offset: i64::MAX,
                    size: 1,
                }
                .to_string(),
                format!(
                    "chunks/index.json blob x referenced_by dll: offset {MAX} + \
                     uncompressed_size 1 overflows i64",
                    MAX = i64::MAX
                ),
            ),
            (
                BlobError::NoStoredPath {
                    chunk_id: "x".into(),
                }
                .to_string(),
                "chunk x has no stored blob".into(),
            ),
            (
                BlobError::NeverMeasured {
                    chunk_id: "x".into(),
                }
                .to_string(),
                "chunk x was never measured".into(),
            ),
            (
                BlobError::CreateBlobDir {
                    dir: "chunks/blobs".into(),
                    detail: "permission denied".into(),
                }
                .to_string(),
                "chunks/blobs: permission denied".into(),
            ),
        ];
        for (got, want) in &cases {
            assert_eq!(got, want);
        }
    }
}
