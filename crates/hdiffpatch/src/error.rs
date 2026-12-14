//! The refusal vocabulary for a malformed or unsupported diff slice.
//!
//! Every way [`apply`](crate::apply) can refuse a slice is one variant here;
//! there is no other failure channel (no panic, no partial success). The
//! variants are deliberately split where a caller would want to log
//! differently: an unsupported compression *type* names the header string,
//! an unsupported compressed *section* names which of the four sections
//! carried compressed bytes. No variant carries a `Vec`; the one string it
//! can carry is the header compress-type name, already bounded to 64 bytes
//! by the header reader before it gets here.

use std::fmt;
use std::io;

/// Everything that can refuse a diff slice, plus the underlying I/O failure
/// when the streams themselves fail.
#[derive(Debug)]
pub enum Error {
    /// The slice does not start with the `HDIFF13&` magic (this includes a
    /// future format's magic such as `HDIFFSF20`).
    BadMagic,
    /// A stream ended before the format required bytes were read: a
    /// truncated header, a section that ended early, a varint cut off
    /// mid-sequence, or old data shorter than a cover claims.
    Truncated,
    /// A varint ran past ten bytes, overflowed `u64` while accumulating, or
    /// (for an RLE run) named a length whose `+1` itself overflows.
    VarintOverflow,
    /// The compress-type cstring was not NUL-terminated within the 64-byte
    /// bound (unterminated, or longer than the bound).
    BadCompressType,
    /// The header named a non-empty compress type. This build applies raw
    /// sections only, so any named type is refused whole-slice, before any
    /// output byte is written.
    UnsupportedCompression {
        /// The header's compress-type name (lossy UTF-8, at most 64 bytes).
        compress_type: String,
    },
    /// One section declared a non-zero compressed size. Refused whole-slice
    /// with the header, before any output byte, even when the other three
    /// sections are raw.
    UnsupportedCompressedSection {
        /// Section index in wire order: 0 covers, 1 RLE control, 2 RLE code,
        /// 3 new-data literals.
        index: usize,
    },
    /// A section was not consumed to exactly its declared size: bytes were
    /// left over in it, or a run/cover count disagrees with the bytes.
    SectionSizeMismatch,
    /// A cover's `[oldPos, oldPos + coverLength)` range falls outside the
    /// declared (and verified) old size, via a delta that underflows below
    /// zero or a length that overruns the end.
    CoverOutOfBounds,
    /// A cover's literal-plus-cover output would exceed the declared new
    /// size.
    OutputOverrun,
    /// The declared old size does not equal the old stream's actual length.
    OldSizeMismatch {
        /// The size the header declares.
        declared: u64,
        /// The length the old stream reports.
        actual: u64,
    },
    /// Bytes remain in the diff slice after every section was consumed
    /// exactly. The executor hands over one bounded slice, so anything past
    /// the slice's own end is framing the caller owns, not this error.
    TrailingBytes,
    /// The underlying reader or writer failed.
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BadMagic => write!(f, "diff slice does not start with HDIFF13& magic"),
            Error::Truncated => write!(f, "diff slice ended before the format required"),
            Error::VarintOverflow => write!(f, "varint overflows u64 or exceeds 10 bytes"),
            Error::BadCompressType => {
                write!(f, "compress type is unterminated or exceeds 64 bytes")
            }
            Error::UnsupportedCompression { compress_type } => {
                write!(
                    f,
                    "unsupported compress type {compress_type:?} (raw sections only)"
                )
            }
            Error::UnsupportedCompressedSection { index } => {
                write!(f, "section {index} is compressed (raw sections only)")
            }
            Error::SectionSizeMismatch => {
                write!(f, "a section was not consumed to exactly its declared size")
            }
            Error::CoverOutOfBounds => write!(f, "a cover reads outside the old data"),
            Error::OutputOverrun => {
                write!(f, "a cover would produce more than the declared new size")
            }
            Error::OldSizeMismatch { declared, actual } => {
                write!(
                    f,
                    "header declares old size {declared}, old stream is {actual}"
                )
            }
            Error::TrailingBytes => write!(f, "bytes remain after the diff slice's exact end"),
            Error::Io(err) => write!(f, "stream I/O failed: {err}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Error {
        Error::Io(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error as _;

    /// Every variant renders a non-empty message, and only the I/O variant
    /// exposes a source — the executor logs these verbatim, so an empty
    /// rendering would be a silent refusal.
    #[test]
    fn every_variant_renders_and_only_io_carries_a_source() {
        let variants = [
            Error::BadMagic,
            Error::Truncated,
            Error::VarintOverflow,
            Error::BadCompressType,
            Error::UnsupportedCompression {
                compress_type: "zstd".to_string(),
            },
            Error::UnsupportedCompressedSection { index: 3 },
            Error::SectionSizeMismatch,
            Error::CoverOutOfBounds,
            Error::OutputOverrun,
            Error::OldSizeMismatch {
                declared: 10,
                actual: 9,
            },
            Error::TrailingBytes,
            Error::Io(io::Error::new(io::ErrorKind::BrokenPipe, "closed")),
        ];
        for variant in &variants {
            assert!(
                !variant.to_string().is_empty(),
                "variant {variant:?} renders an empty message"
            );
            assert_eq!(
                variant.source().is_some(),
                matches!(variant, Error::Io(_)),
                "variant {variant:?} source exposure changed"
            );
        }
        let wrapped: Error = io::Error::other("disk").into();
        assert!(matches!(wrapped, Error::Io(_)));
    }
}
