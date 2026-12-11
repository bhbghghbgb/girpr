//! The binary wire codec: [`FileRec`] and [`Meta`] to bytes and back, via
//! `postcard`.
//!
//! No JSON, no hex, and no fixed id registry for algorithm names — so the bytes
//! are small, deterministic, and forward compatible.
//!
//! Entry value layout:
//! ```text
//! [u8 fmt][ postcard FileRec: kind, size, mtime_ns, hashes ]
//! ```
//!
//! Meta row layout:
//! ```text
//! [u8 fmt][ postcard Meta: version, case_sensitive ]
//! ```
//! `postcard` writes integers as varints and struct fields positionally (no
//! field names), and [`crate::hash::DigestSet`]'s serde impl writes `hashes` as
//! a sequence of inline `(name, digest)` pairs — known algorithms in canonical
//! order, then foreign names sorted by name. The format marker lets a foreign
//! or older record be refused before decoding.
//!
//! Algorithm names stay inline rather than behind an id registry, so a cache
//! written with a new algorithm stays readable by older binaries: an unknown
//! name decodes into the set and is carried, not dropped.
//!
//! ## The meta row's legacy shape
//!
//! A `meta` row written before the marker was added to it has no marker byte:
//! it is the bare `[version][case_sensitive]` pair. Decoding still accepts
//! that shape, and the split is unambiguous for every version this build can
//! be handed: a bare row's first byte is its version varint, and the versions
//! that ever carried a bare row are single-byte varints that are not the
//! marker value, while a marked row's first byte is the marker. A bare row
//! claiming version `2` would be read as a marked row instead — and refused,
//! because what follows it cannot be a whole `Meta` — rather than decoded
//! under the wrong framing. Encoding always writes the marked shape, so a
//! cache's meta row becomes marked the first time an open rewrites it; an
//! open that finds nothing to rewrite leaves the bare row as it was, and
//! reading it back keeps working.

use anyhow::Result;
use girpr_redb_batch::RowError;

use super::schema::{FileRec, Meta};

/// The record format marker, bumped when the `postcard` layout changes. A
/// different value is refused rather than decoded under the wrong assumptions.
/// Only the tests name it now; production reads it through the leaf.
#[cfg(test)]
const FMT_V2: u8 = girpr_redb_batch::FORMAT_MARKER;

/// Encode one record: the format marker, then the positional fields.
pub(super) fn encode_rec(rec: &FileRec) -> Result<Vec<u8>> {
    girpr_redb_batch::encode_row_with_capacity(rec, 19 + rec.hashes.len() * 24).map_err(|e| {
        match e {
            RowError::Encode(e) => anyhow::Error::new(e).context("encode cache record"),
            // The encoder above only ever fails by failing to serialize.
            other => anyhow::anyhow!("encode cache record: {other}"),
        }
    })
}

/// Decode one record, refusing a foreign format, truncation and trailing bytes.
pub(super) fn decode_rec(bytes: &[u8]) -> Result<FileRec> {
    girpr_redb_batch::decode_row(bytes).map_err(|e| match e {
        RowError::Empty => anyhow::anyhow!("truncated cache entry"),
        RowError::UnsupportedFormat(fmt) => anyhow::anyhow!("unsupported entry format {fmt}"),
        RowError::Decode(e) => anyhow::Error::new(e).context("decode cache record"),
        RowError::Trailing(_) => anyhow::anyhow!("trailing bytes in cache entry"),
        RowError::Encode(_) => anyhow::anyhow!("decode cache record"),
    })
}

/// Encode the `meta` row: the format marker, then the positional fields.
/// Serializing these two fixed fields into a growable `Vec` cannot fail.
pub(super) fn encode_meta(m: &Meta) -> Vec<u8> {
    match girpr_redb_batch::encode_row_with_capacity(m, 8) {
        Ok(bytes) => bytes,
        Err(RowError::Encode(e)) => panic!("serialize cache meta: {e:?}"),
        Err(e) => panic!("serialize cache meta: {e:?}"),
    }
}

/// Decode the `meta` row, refusing truncation and trailing bytes.
///
/// A marked row is the shape encoding writes. A row whose first byte is not
/// the marker is read as the legacy bare shape (see the module docs): the
/// version gate above this decoder is what then decides whether the version
/// it claims is one this build accepts.
pub(super) fn decode_meta(bytes: &[u8]) -> Result<Meta> {
    girpr_redb_batch::decode_row_or_bare(bytes).map_err(|e| match e {
        RowError::Empty => anyhow::anyhow!("truncated cache meta"),
        RowError::Decode(e) => anyhow::Error::new(e).context("decode cache meta"),
        RowError::Trailing(n) => anyhow::anyhow!("corrupt cache meta ({n} trailing bytes)"),
        RowError::UnsupportedFormat(fmt) => {
            anyhow::anyhow!("unsupported cache meta format {fmt}")
        }
        RowError::Encode(_) => anyhow::anyhow!("decode cache meta"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::{DigestSet, HashAlg};
    use crate::schema::CACHE_VERSION;

    /// One digest per name: `byte` repeated to that algorithm's length, or to 32
    /// for a name this build does not know.
    fn digests(pairs: &[(&str, u8)]) -> DigestSet {
        let mut set = DigestSet::default();
        for (name, byte) in pairs {
            let n = name
                .parse::<HashAlg>()
                .map(|a| a.digest_len())
                .unwrap_or(32);
            set.insert_named(name, &vec![*byte; n]);
        }
        set
    }

    fn file_rec() -> FileRec {
        FileRec {
            kind: "file".into(),
            size: 42,
            mtime_ns: 123456789,
            hashes: digests(&[("md5", 1), ("sha256", 2)]),
        }
    }

    /// Byte offset of the first occurrence of `needle` in `hay`.
    fn find(hay: &[u8], needle: &[u8]) -> usize {
        hay.windows(needle.len())
            .position(|w| w == needle)
            .unwrap_or_else(|| panic!("{needle:?} not found"))
    }

    #[test]
    fn codec_roundtrips_file_with_hashes() {
        let rec = file_rec();
        let back = decode_rec(&encode_rec(&rec).unwrap()).unwrap();
        assert_eq!(rec, back);
    }

    #[test]
    fn codec_roundtrips_dir_without_hashes() {
        let rec = FileRec::dir();
        let back = decode_rec(&encode_rec(&rec).unwrap()).unwrap();
        assert_eq!(rec, back);
    }

    /// **The wire format is a contract between builds**, so it is pinned as
    /// literal bytes rather than as a round trip — a round trip passes for any
    /// two encodings that agree with each other, which is not the property that
    /// matters here. The expected bytes are written out byte by byte: the
    /// marker, `kind` as a length-prefixed string, `size` as a varint,
    /// `mtime_ns` as a zigzag varint, then the pair count and each
    /// `(name, digest)` pair as a length-prefixed name and a length-prefixed
    /// digest. Building the expectation with the codec under test would let a
    /// codec change move the producer and the expectation together.
    #[test]
    fn the_wire_format_is_byte_identical_to_literal_bytes() {
        // [fmt][len "file"]["file"][size 42][zigzag 123456789]
        // [2 pairs][len "md5"]["md5"][len 16][16 x 0x01]
        // [len "sha256"]["sha256"][len 32][32 x 0x02]
        let mut want = vec![
            0x02, 0x04, b'f', b'i', b'l', b'e', 0x2a, 0xaa, 0xb4, 0xde, 0x75, 0x02, 0x03, b'm',
            b'd', b'5', 0x10,
        ];
        want.extend_from_slice(&[1u8; 16]);
        want.extend_from_slice(&[0x06, b's', b'h', b'a', b'2', b'5', b'6', 0x20]);
        want.extend_from_slice(&[2u8; 32]);

        assert_eq!(encode_rec(&file_rec()).unwrap(), want);
        assert_eq!(
            decode_rec(&want).unwrap(),
            file_rec(),
            "and the literal bytes decode back to the same record"
        );
    }

    /// A row with exactly one foreign name writes straight from the arm rather
    /// than through the sorted scratch vector. The bytes must still be the ones
    /// the collect-and-sort path produced: known entries in canonical order,
    /// then the single foreign entry, all counted by the same varint. Pinned
    /// as literal bytes, like the known-only row above.
    #[test]
    fn a_single_foreign_name_is_wire_identical_to_sorted_literal_bytes() {
        let mut rec = file_rec();
        rec.hashes.insert_named("blake3", &[7u8; 32]);

        // As above, with the count at 3 and a trailing
        // [len "blake3"]["blake3"][len 32][32 x 0x07] pair.
        let mut want = vec![
            0x02, 0x04, b'f', b'i', b'l', b'e', 0x2a, 0xaa, 0xb4, 0xde, 0x75, 0x03, 0x03, b'm',
            b'd', b'5', 0x10,
        ];
        want.extend_from_slice(&[1u8; 16]);
        want.extend_from_slice(&[0x06, b's', b'h', b'a', b'2', b'5', b'6', 0x20]);
        want.extend_from_slice(&[2u8; 32]);
        want.extend_from_slice(&[0x06, b'b', b'l', b'a', b'k', b'e', b'3', 0x20]);
        want.extend_from_slice(&[7u8; 32]);

        assert_eq!(encode_rec(&rec).unwrap(), want);
        assert_eq!(decode_rec(&want).unwrap(), rec);
    }

    /// An unknown name is carried, and it lands **after** the known ones rather
    /// than interleaving them — the one place this layout reorders entries. The
    /// meaning does not change, the bytes stay deterministic, and nothing
    /// compares encoded values for equality; this says so out loud rather than
    /// leaving a reader to wonder whether the reordering was intended.
    #[test]
    fn an_unknown_name_is_carried_and_lands_after_the_known_ones() {
        let mut rec = file_rec();
        rec.hashes.insert_named("blake3", &[7u8; 32]);
        let bytes = encode_rec(&rec).unwrap();

        // The pair-count varint sits right after the fixed fields and counts
        // every digest, foreign ones included: marker, length-prefixed
        // "file", the size varint and the four-byte zigzag mtime.
        let prefix = [
            0x02, 0x04, b'f', b'i', b'l', b'e', 0x2a, 0xaa, 0xb4, 0xde, 0x75,
        ];
        assert_eq!(&bytes[..prefix.len()], &prefix[..]);
        assert_eq!(
            bytes[prefix.len()],
            3,
            "the count is every digest, foreign included"
        );

        let back = decode_rec(&bytes).unwrap();
        assert_eq!(back.hashes.get_named("blake3"), Some(&[7u8; 32][..]));
        assert_eq!(
            back.hashes.get(HashAlg::Md5),
            Some(&[1u8; 16][..]),
            "and the known ones are still known ones"
        );

        let (md5_at, sha_at, blake_at) = (
            find(&bytes, b"md5"),
            find(&bytes, b"sha256"),
            find(&bytes, b"blake3"),
        );
        assert!(
            md5_at < sha_at && sha_at < blake_at,
            "canonical order first, then foreign: {md5_at} {sha_at} {blake_at}"
        );
    }

    /// XXH64 is a known, eight-byte slot: it round-trips in canonical order —
    /// after the two older algorithms, before any foreign name — and does not
    /// take a foreign entry's place.
    #[test]
    fn xxhash64_roundtrips_as_a_known_eight_byte_digest() {
        let mut rec = file_rec();
        rec.hashes.insert_named("xxhash64", &[3u8; 8]);
        rec.hashes.insert_named("blake3", &[7u8; 32]);
        let bytes = encode_rec(&rec).unwrap();
        let back = decode_rec(&bytes).unwrap();

        assert_eq!(back, rec);
        assert_eq!(back.hashes.get(HashAlg::Xxhash64), Some(&[3u8; 8][..]));
        let (sha_at, xx_at, foreign_at) = (
            find(&bytes, b"sha256"),
            find(&bytes, b"xxhash64"),
            find(&bytes, b"blake3"),
        );
        assert!(
            sha_at < xx_at && xx_at < foreign_at,
            "canonical order first, then foreign: {sha_at} {xx_at} {foreign_at}"
        );
    }

    /// **A decoded row holds no room beyond its entries.** A vector grows in
    /// steps, so a row that carries one unknown name would hold room for
    /// four — and the rows a record keeps are decoded rows, so the room is
    /// worth giving back where the row is finished.
    #[test]
    fn a_decoded_row_holds_no_spare_capacity() {
        let mut rec = file_rec();
        rec.hashes.insert_named("blake3", &[7u8; 32]);
        let back = decode_rec(&encode_rec(&rec).unwrap()).unwrap();
        assert_eq!(
            back.hashes.foreign_capacity(),
            back.hashes.foreign_iter().count(),
            "the decoded row holds no room beyond its entries"
        );
        assert_eq!(
            back.hashes.get_named("blake3"),
            Some(&[7u8; 32][..]),
            "and the name it was carried under is still there"
        );
    }

    #[test]
    fn codec_preserves_unknown_algorithms() {
        // Forward compat: a future `--hash-all-of blake3` row must survive a
        // roundtrip through this binary, which never drops opaque entries.
        let mut rec = FileRec {
            kind: "file".into(),
            size: 7,
            mtime_ns: 9,
            hashes: digests(&[("blake3", 7)]),
        };
        rec.hashes.insert_named("md5", &[3u8; 16]);
        let back = decode_rec(&encode_rec(&rec).unwrap()).unwrap();
        assert_eq!(rec, back);
    }

    /// The record's `kind` is a closed registry: an unknown spelling is refused,
    /// the opposite of an algorithm name. This pins that asymmetry across the
    /// switch to a serde-derived record.
    #[test]
    fn a_closed_record_kind_is_rejected() {
        // [fmt][len "other"]["other"][size 0][mtime 0][0 pairs]
        let bytes = [0x02, 0x05, b'o', b't', b'h', b'e', b'r', 0x00, 0x00, 0x00];
        assert!(decode_rec(&bytes).is_err());
    }

    #[test]
    fn codec_rejects_truncated_and_bad_version() {
        let good = encode_rec(&file_rec()).unwrap();
        assert!(decode_rec(&good[..good.len() - 2]).is_err());
        let mut bad = good.clone();
        bad[0] = 99;
        assert!(decode_rec(&bad).is_err());
        // A record with no payload, or a marker left over from an older format,
        // is refused rather than decoded under the new assumptions.
        assert!(decode_rec(&[FMT_V2]).is_err());
        assert!(decode_rec(&[1u8]).is_err());
    }

    #[test]
    fn meta_codec_roundtrips() {
        for cs in [true, false] {
            let m = Meta {
                version: CACHE_VERSION,
                case_sensitive: cs,
            };
            let back = decode_meta(&encode_meta(&m)).unwrap();
            assert_eq!(back.version, CACHE_VERSION);
            assert_eq!(back.case_sensitive, cs);
        }
    }

    /// The meta row is pinned as literal bytes like the entry rows:
    /// `[fmt][varint version][case_sensitive]`. The version is a small
    /// single-byte varint at the current schema, so the whole row is three
    /// bytes — and a codec change cannot move this expectation with it.
    #[test]
    fn the_meta_row_is_byte_identical_to_literal_bytes() {
        assert_eq!(
            encode_meta(&Meta {
                version: CACHE_VERSION,
                case_sensitive: true,
            }),
            vec![0x02, 0x04, 0x01]
        );
        assert_eq!(
            encode_meta(&Meta {
                version: CACHE_VERSION,
                case_sensitive: false,
            }),
            vec![0x02, 0x04, 0x00]
        );
        assert_eq!(
            decode_meta(&[0x02, 0x04, 0x01]).unwrap(),
            Meta {
                version: CACHE_VERSION,
                case_sensitive: true,
            }
        );
    }

    /// A meta row written before the marker existed is the bare
    /// `[version][case_sensitive]` pair, with no marker byte. It still
    /// decodes — under both versions that ever carried the bare shape — so
    /// adding the marker does not strand a cache written by an older build;
    /// the version gate above the decoder decides which versions are
    /// accepted, and this decoder only hands it the fields.
    #[test]
    fn a_meta_row_without_the_marker_still_decodes() {
        assert_eq!(
            decode_meta(&[0x04, 0x01]).unwrap(),
            Meta {
                version: CACHE_VERSION,
                case_sensitive: true,
            },
            "a bare current-version row"
        );
        assert_eq!(
            decode_meta(&[0x03, 0x00]).unwrap(),
            Meta {
                version: 3,
                case_sensitive: false,
            },
            "a bare previous-version row decodes to the version it claims"
        );
    }

    /// A marked row whose marker is not the marker is refused rather than
    /// decoded under the bare framing: `[0x63][4][1]` would be version 99
    /// with a trailing byte under the bare reading, and either way it is not
    /// a whole meta row.
    #[test]
    fn meta_codec_refuses_a_foreign_marker() {
        assert!(decode_meta(&[99, 0x04, 0x01]).is_err());
        assert!(decode_meta(&[]).is_err(), "no bytes at all is truncated");
        assert!(
            decode_meta(&[FMT_V2]).is_err(),
            "a marker with no payload is truncated"
        );
    }

    /// **A known name with an unexpected digest length is carried, not
    /// refused.** It lands in the foreign arm under its name, the typed
    /// lookup for that algorithm finds nothing, the by-name lookup finds the
    /// carried bytes, and re-encoding the row reproduces the literal bytes —
    /// so the row surfaces downstream as a difference to report, never as a
    /// decode failure. Pinned against literal bytes: marker, "file", 42,
    /// the zigzag mtime, one pair, "md5", a five-byte digest of 0x09.
    #[test]
    fn a_known_name_with_the_wrong_digest_length_is_carried_not_refused() {
        let mut want = vec![
            0x02, 0x04, b'f', b'i', b'l', b'e', 0x2a, 0xaa, 0xb4, 0xde, 0x75, 0x01, 0x03, b'm',
            b'd', b'5', 0x05,
        ];
        want.extend_from_slice(&[9u8; 5]);

        let back = decode_rec(&want).unwrap();
        assert_eq!(
            back.hashes.get(HashAlg::Md5),
            None,
            "the typed slot stays empty: five bytes are not an md5"
        );
        assert_eq!(
            back.hashes.get_named("md5"),
            Some(&[9u8; 5][..]),
            "and the by-name lookup finds the carried digest"
        );
        assert_eq!(
            encode_rec(&back).unwrap(),
            want,
            "and re-encoding carries it back out verbatim"
        );
    }

    #[test]
    fn meta_codec_rejects_truncation_and_trailing_bytes() {
        let good = encode_meta(&Meta {
            version: CACHE_VERSION,
            case_sensitive: true,
        });
        assert!(decode_meta(&good[..good.len() - 1]).is_err());
        let mut extra = good.clone();
        extra.push(0);
        assert!(decode_meta(&extra).is_err());
    }
}
