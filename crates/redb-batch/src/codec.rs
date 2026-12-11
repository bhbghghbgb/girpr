//! The marked-row framing: a format marker byte, then the positional
//! `postcard` row.
//!
//! Each value is stored as
//! ```text
//! [u8 marker][ postcard row ]
//! ```
//! `postcard` writes integers as varints and struct fields positionally
//! (no field names), so the leading marker lets a foreign or older row be
//! refused *before* it is decoded under the wrong assumptions. Decoding
//! refuses truncation and trailing bytes: a row is either exactly one
//! value, or it is an error the caller maps into its own taxonomy.
//!
//! The errors are typed ([`RowError`]) rather than worded, because each
//! record that stores rows frames its failures its own way; the bytes a
//! successful encode produces are the whole contract, and they do not
//! depend on the caller.

use serde::{Serialize, de::DeserializeOwned};
use std::fmt;

/// The row format marker, bumped when the *framing* of a row changes. It is
/// distinct from any record's schema version, which guards the database as
/// a whole; a mismatched marker is a corrupt row, not a schema roll.
pub const FORMAT_MARKER: u8 = 2;

/// A framing failure, carrying exactly what the caller's own error wording
/// needs and nothing decided here.
#[derive(Debug)]
pub enum RowError {
    /// The row held no bytes at all — not even a marker.
    Empty,
    /// The marker byte names a framing this build does not read.
    UnsupportedFormat(u8),
    /// The value would not serialize.
    Encode(postcard::Error),
    /// The payload was truncated or otherwise undecodable.
    Decode(postcard::Error),
    /// Bytes remained after the one value the row holds.
    Trailing(usize),
}

impl fmt::Display for RowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RowError::Empty => write!(f, "no format marker"),
            RowError::UnsupportedFormat(marker) => {
                write!(f, "unsupported row format {marker}")
            }
            RowError::Encode(e) => write!(f, "encode row: {e}"),
            RowError::Decode(e) => write!(f, "decode row: {e}"),
            RowError::Trailing(n) => write!(f, "{n} trailing bytes in row"),
        }
    }
}

impl std::error::Error for RowError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            RowError::Encode(e) | RowError::Decode(e) => Some(e),
            RowError::Empty | RowError::UnsupportedFormat(_) | RowError::Trailing(_) => None,
        }
    }
}

/// Encode one row: the format marker, then the positional fields.
pub fn encode_row<T: Serialize>(value: &T) -> Result<Vec<u8>, RowError> {
    encode_row_with_capacity(value, 0)
}

/// Encode one row into a buffer pre-sized to `capacity` (before the marker
/// is pushed). The capacity is a performance hint only; the bytes are the
/// same whatever it is.
pub fn encode_row_with_capacity<T: Serialize>(
    value: &T,
    capacity: usize,
) -> Result<Vec<u8>, RowError> {
    let mut bytes = Vec::with_capacity(capacity);
    bytes.push(FORMAT_MARKER);
    // `to_extend` appends, so the marker stays at byte zero and the serde
    // fields follow in declaration order.
    postcard::to_extend(value, bytes).map_err(RowError::Encode)
}

/// Decode one marked row, refusing a foreign marker, truncation and
/// trailing bytes.
pub fn decode_row<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, RowError> {
    let (marker, rest) = bytes.split_first().ok_or(RowError::Empty)?;
    if *marker != FORMAT_MARKER {
        return Err(RowError::UnsupportedFormat(*marker));
    }
    decode_body(rest)
}

/// Decode a row that may be the legacy bare shape: a marked row is read
/// past its marker, and a row whose first byte is not the marker is read
/// whole. Which shape a row is in stays the caller's distinction to make;
/// this only hands back the fields and refuses truncation and trailing
/// bytes either way.
pub fn decode_row_or_bare<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, RowError> {
    let (marker, rest) = bytes.split_first().ok_or(RowError::Empty)?;
    if *marker == FORMAT_MARKER {
        decode_body(rest)
    } else {
        decode_body(bytes)
    }
}

/// Decode one bare payload — a marked row's body, and the whole of a
/// legacy bare row — refusing truncation and trailing bytes.
fn decode_body<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, RowError> {
    let (value, trailing) = postcard::take_from_bytes(bytes).map_err(RowError::Decode)?;
    if !trailing.is_empty() {
        return Err(RowError::Trailing(trailing.len()));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The framing is pinned as literal bytes, not as a round trip: a
    /// round trip passes for any two encodings that agree with each other,
    /// which is not the property that matters. The bytes are
    /// `[marker][varint size][zigzag varint mtime_ns]`.
    #[test]
    fn the_framing_is_byte_identical_to_literal_bytes() {
        #[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
        struct Rec {
            size: u64,
            mtime_ns: i64,
        }
        let rec = Rec {
            size: 42,
            mtime_ns: 1_234_567_890,
        };
        assert_eq!(
            encode_row(&rec).unwrap(),
            vec![0x02, 0x2a, 0xa4, 0x8b, 0xb0, 0x99, 0x09]
        );
        assert_eq!(
            decode_row::<Rec>(&[0x02, 0x2a, 0xa4, 0x8b, 0xb0, 0x99, 0x09]).unwrap(),
            rec
        );
        // The capacity hint changes the allocation, never the bytes.
        assert_eq!(
            encode_row_with_capacity(&rec, 64).unwrap(),
            encode_row(&rec).unwrap()
        );
    }

    #[test]
    fn decoding_refuses_a_foreign_marker_truncation_and_trailing_bytes() {
        let good = encode_row(&42_u64).unwrap();
        let mut bad_marker = good.clone();
        bad_marker[0] = 99;
        assert!(matches!(
            decode_row::<u64>(&bad_marker),
            Err(RowError::UnsupportedFormat(99))
        ));
        assert!(matches!(decode_row::<u64>(&[]), Err(RowError::Empty)));
        assert!(matches!(
            decode_row::<u64>(&[FORMAT_MARKER]),
            Err(RowError::Decode(_))
        ));
        let mut trailing = good.clone();
        trailing.push(0);
        assert!(matches!(
            decode_row::<u64>(&trailing),
            Err(RowError::Trailing(1))
        ));
        for end in 1..good.len() {
            assert!(
                decode_row::<u64>(&good[..end]).is_err(),
                "truncation at byte {end} is refused"
            );
        }
    }

    /// The bare shape decodes whole, the marked shape past its marker, and
    /// both refuse trailing bytes.
    #[test]
    fn the_bare_shape_decodes_whole_and_the_marked_shape_past_its_marker() {
        #[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
        struct Meta {
            version: u32,
            case_sensitive: bool,
        }
        let meta = Meta {
            version: 4,
            case_sensitive: true,
        };
        assert_eq!(decode_row_or_bare::<Meta>(&[0x04, 0x01]).unwrap(), meta);
        assert_eq!(
            decode_row_or_bare::<Meta>(&[0x02, 0x04, 0x01]).unwrap(),
            meta
        );
        assert!(matches!(
            decode_row_or_bare::<Meta>(&[]),
            Err(RowError::Empty)
        ));
        assert!(decode_row_or_bare::<Meta>(&[0x02, 0x04, 0x01, 0x00]).is_err());
        assert!(decode_row_or_bare::<Meta>(&[0x04]).is_err());
    }
}
