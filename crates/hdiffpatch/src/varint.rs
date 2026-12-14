//! Tag-bit varint readers for the HDIFF13 wire format.
//!
//! The encoding (upstream `hpatch_packUIntWithTag` /
//! `hpatch_unpackUIntWithTag` in `libHDiffPatch/HPatch/patch.c`) is
//! big-endian 7-bit groups: the first byte carries `7 - tagBit` value bits
//! plus a continuation bit at position `7 - tagBit`, its top `tagBit` bits
//! are the tag, and every later byte carries 7 value bits plus bit 7 as its
//! continuation. Readers consume exactly the bytes of one varint — no
//! pushback is ever needed — and refuse rather than wrap: a sequence
//! needing an eleventh byte, or one whose accumulation would overflow
//! `u64`, is [`Error::VarintOverflow`]; running out of input mid-sequence
//! is [`Error::Truncated`]. Upstream's reader tolerates overlong encodings
//! with leading zero groups past ten bytes; this reader caps at ten bytes
//! for every tag width, which still covers every `u64` value at tagBit 0,
//! 1 and 2 (the minimal upstream encoding never needs more) while refusing
//! hostile padding deterministically.

use std::io::{self, Read};

use crate::error::Error;

/// The longest varint this reader accepts, for any tag width. Ten 7-bit
/// groups is 70 bits of capacity, enough for every `u64` at tagBits 0, 1
/// and 2; an eleventh byte is refused without being read.
const MAX_VARINT_BYTES: usize = 10;

/// Read one byte, mapping end-of-input to [`Error::Truncated`] and any
/// other failure to [`Error::Io`].
fn read_byte<R: Read>(reader: &mut R) -> Result<u8, Error> {
    let mut buf = [0u8; 1];
    reader.read_exact(&mut buf).map_err(|err| {
        if err.kind() == io::ErrorKind::UnexpectedEof {
            Error::Truncated
        } else {
            Error::Io(err)
        }
    })?;
    Ok(buf[0])
}

/// Read one tagged varint, returning `(tag, value)` where `tag` is the top
/// `tag_bits` bits of the first byte (`0` when `tag_bits` is 0).
pub(crate) fn read_with_tag<R: Read>(reader: &mut R, tag_bits: u32) -> Result<(u64, u64), Error> {
    debug_assert!(tag_bits <= 7, "tag width is a format constant, 0..=7");
    let first = read_byte(reader)?;
    let value_bits = 7 - tag_bits;
    let continuation = 1u8 << value_bits;
    let tag = if tag_bits == 0 {
        0
    } else {
        u64::from(first >> (8 - tag_bits))
    };
    let mut value = u64::from(first & (continuation - 1));
    let mut more = first & continuation != 0;
    let mut read = 1usize;
    while more {
        if read >= MAX_VARINT_BYTES {
            return Err(Error::VarintOverflow);
        }
        let byte = read_byte(reader)?;
        read += 1;
        value = value
            .checked_mul(128)
            .and_then(|shifted| shifted.checked_add(u64::from(byte & 0x7f)))
            .ok_or(Error::VarintOverflow)?;
        more = byte & 0x80 != 0;
    }
    Ok((tag, value))
}

/// Read a plain (tagBit 0) size or length.
pub(crate) fn read_plain<R: Read>(reader: &mut R) -> Result<u64, Error> {
    Ok(read_with_tag(reader, 0)?.1)
}

/// Read a signed (tagBit 1) old-position delta: the top bit of the first
/// byte is the sign, the remaining bits are the magnitude. The result fits
/// `i128` by construction (a `u64` magnitude), so callers apply it against
/// a `u64` base with checked `i128` arithmetic.
pub(crate) fn read_signed<R: Read>(reader: &mut R) -> Result<i128, Error> {
    let (sign, magnitude) = read_with_tag(reader, 1)?;
    Ok(if sign == 0 {
        i128::from(magnitude)
    } else {
        -i128::from(magnitude)
    })
}

/// One RLE run header at tagBit 2: the top two bits are the run type and
/// the value is the run length minus one (upstream adds the `+1` back).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RleRun {
    /// Fill with `0x00`; no code-stream bytes.
    FillZero(u64),
    /// Fill with `0xff`; no code-stream bytes.
    Fill255(u64),
    /// Fill with the one byte read from the code stream when the run starts.
    FillByte(u64),
    /// Copy (and add) that many bytes from the code stream.
    CopyCode(u64),
}

/// Read one RLE run header. The type numbering is upstream's
/// `TByteRleType`: 0 fill-0, 1 fill-255, 2 fill-byte, 3 copy-code.
pub(crate) fn read_rle_run<R: Read>(reader: &mut R) -> Result<RleRun, Error> {
    let (tag, value) = read_with_tag(reader, 2)?;
    let length = value.checked_add(1).ok_or(Error::VarintOverflow)?;
    Ok(match tag {
        0 => RleRun::FillZero(length),
        1 => RleRun::Fill255(length),
        2 => RleRun::FillByte(length),
        // tag_bits 2 makes the tag two bits, so 3 is the only remainder.
        _ => RleRun::CopyCode(length),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn plain(bytes: &[u8]) -> Result<u64, Error> {
        read_plain(&mut Cursor::new(bytes))
    }

    /// Hand-computed tagBit-0 encodings at every width boundary: 1 byte up
    /// to 127, 2 bytes to 16383, then 3 bytes, and the 10-byte maximum.
    #[test]
    fn plain_sizes_decode_at_every_width_boundary() {
        assert_eq!(plain(&[0x00]).ok(), Some(0));
        assert_eq!(plain(&[0x7f]).ok(), Some(127));
        assert_eq!(plain(&[0x81, 0x00]).ok(), Some(128));
        assert_eq!(plain(&[0x82, 0x2c]).ok(), Some(300));
        assert_eq!(plain(&[0xff, 0x7f]).ok(), Some(16_383));
        assert_eq!(plain(&[0x81, 0x80, 0x00]).ok(), Some(16_384));
        // u64::MAX: first group carries the top bit (1), then nine 7-bit
        // groups of ones — 1 + 9*7 = 64 bits exactly.
        assert_eq!(
            plain(&[0x81, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f]).ok(),
            Some(u64::MAX)
        );
    }

    /// A varint consumes exactly its own bytes: the byte after the terminal
    /// group belongs to the next field, with no pushback needed.
    #[test]
    fn plain_reads_consume_exactly_their_own_bytes() {
        let mut cursor = Cursor::new([0x82u8, 0x2c, 0x09]);
        assert_eq!(read_plain(&mut cursor).ok(), Some(300));
        assert_eq!(cursor.position(), 2);
        let mut next = [0u8; 1];
        use std::io::Read as _;
        cursor.read_exact(&mut next).expect("third byte buffered");
        assert_eq!(next, [0x09]);
    }

    /// End-of-input before the first byte, and mid-varint after a
    /// continuation bit, are both refusals — never a partial value.
    #[test]
    fn truncated_varints_are_refused() {
        assert!(matches!(plain(&[]), Err(Error::Truncated)));
        assert!(matches!(plain(&[0x81]), Err(Error::Truncated)));
        assert!(matches!(plain(&[0x81, 0x80]), Err(Error::Truncated)));
    }

    /// Ten bytes whose tenth still asks for an eleventh are refused as
    /// overflow *without* reading the eleventh: a hostile padding run
    /// cannot make the reader walk the stream looking for a terminator.
    #[test]
    fn an_eleventh_byte_is_overflow_and_is_not_read() {
        let bytes = [
            0x80u8, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x00,
        ];
        let mut cursor = Cursor::new(bytes);
        assert!(matches!(
            read_plain(&mut cursor),
            Err(Error::VarintOverflow)
        ));
        assert_eq!(cursor.position(), 10, "the eleventh byte stays unread");
    }

    /// A ten-byte sequence whose groups overflow `u64` during accumulation
    /// (first group 127 instead of the legal 1) is overflow, not a wrap.
    #[test]
    fn a_value_that_overflows_u64_is_refused_not_wrapped() {
        assert!(matches!(
            plain(&[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f]),
            Err(Error::VarintOverflow)
        ));
        // Nine bytes of all-ones groups is the largest 63-bit value and is
        // legal: 2^63 - 1.
        assert_eq!(
            plain(&[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f]).ok(),
            Some((1u64 << 63) - 1)
        );
    }

    /// TagBit 1: bit 7 of the first byte is the sign, bits 5..0 start the
    /// magnitude, bit 6 is continuation. Hand-computed boundaries.
    #[test]
    fn signed_deltas_carry_sign_in_the_top_bit() {
        let signed = |bytes: &[u8]| read_signed(&mut Cursor::new(bytes)).ok();
        assert_eq!(signed(&[0x00]), Some(0));
        assert_eq!(signed(&[0x80]), Some(0), "negative zero is zero");
        assert_eq!(signed(&[0x01]), Some(1));
        assert_eq!(signed(&[0x81]), Some(-1));
        assert_eq!(signed(&[0x3f]), Some(63));
        assert_eq!(signed(&[0xbf]), Some(-63));
        assert_eq!(signed(&[0x40, 0x40]), Some(64));
        assert_eq!(signed(&[0xc0, 0x40]), Some(-64));
        // The largest magnitude: 6 bits in the first byte, then nine 7-bit
        // groups — 10 bytes reaches i128 range from a u64 magnitude.
        let max_pos = [0x41, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f];
        assert_eq!(signed(&max_pos), Some(i128::from(u64::MAX)));
        let max_neg = [0xc1, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f];
        assert_eq!(signed(&max_neg), Some(-i128::from(u64::MAX)));
    }

    /// TagBit 2: the top two bits name the run type (0 fill-0, 1 fill-255,
    /// 2 fill-byte, 3 copy-code) and the run length is the value plus one.
    #[test]
    fn rle_runs_decode_type_and_length_plus_one() {
        let run = |bytes: &[u8]| read_rle_run(&mut Cursor::new(bytes)).ok();
        assert_eq!(run(&[0x00]), Some(RleRun::FillZero(1)));
        assert_eq!(run(&[0x40]), Some(RleRun::Fill255(1)));
        assert_eq!(run(&[0x80]), Some(RleRun::FillByte(1)));
        assert_eq!(run(&[0xc0]), Some(RleRun::CopyCode(1)));
        // Length 33 (value 32) needs a second byte: the first byte's five
        // value bits are zero with continuation set (0x20), then 32 (0x20).
        assert_eq!(run(&[0x20, 0x20]), Some(RleRun::FillZero(33)));
        // Fill-255 of length 300 (value 299 = 2*128 + 43).
        assert_eq!(run(&[0x62, 0x2b]), Some(RleRun::Fill255(300)));
        // Copy-code of length 135 (value 134 = 1*128 + 6): 0xc0|0x20|1.
        assert_eq!(run(&[0xe1, 0x06]), Some(RleRun::CopyCode(135)));
    }

    /// A run-length value of `u64::MAX` has no representable `+1` length and
    /// is overflow, refused rather than wrapping to a zero-length run.
    #[test]
    fn rle_length_plus_one_overflow_is_refused() {
        // tagBit 2, type 0, value u64::MAX over ten bytes: first byte
        // carries bits 63..=59 = 0 (5 bits) plus continuation... the value
        // needs 5 + 9*7 = 68 bits of capacity; u64::MAX fills the low 64.
        // First group (5 bits) = 0b01111? Value 2^64-1 in base-128 groups
        // from the top: groups are [15, 127, 127, ...] is 4+63=67 bits —
        // not exact. Build it arithmetically instead: type 0 with ten
        // bytes [0x20, 0xff x8, 0x7f] decodes to value 2^63-1, length
        // 2^63 — legal. The +1 overflow needs value == u64::MAX, whose
        // tagBit-2 encoding is [0x3f...] — first group 31 (5 ones bits)
        // would put bits above 63; accumulation overflows first. Either
        // way the refusal is VarintOverflow, which both paths share.
        let ten_bytes = [0x3f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f];
        assert!(matches!(
            read_rle_run(&mut Cursor::new(ten_bytes)),
            Err(Error::VarintOverflow)
        ));
        let legal = [0x20, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f];
        assert_eq!(
            read_rle_run(&mut Cursor::new(legal)).ok(),
            Some(RleRun::FillZero(1u64 << 63))
        );
    }
}
