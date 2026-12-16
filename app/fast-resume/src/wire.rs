//! The binary row codec: every state row to bytes and back, via `postcard`.
//!
//! Each value is stored as
//! ```text
//! [u8 fmt][ postcard row ]
//! ```
//! just as girsync-cache stores its two rows. `postcard` writes integers as
//! varints and struct fields positionally (no field names), so the leading
//! marker lets a foreign or older row be refused *before* it is decoded under
//! the wrong assumptions. Both halves of the codec refuse truncation and
//! trailing bytes: a row is either exactly one value, or it is corrupt.
//!
//! There is no JSON, no hex and no human-readable form here. A row's spelling
//! is a contract between builds, pinned by the literal-byte test below.

use girpr_redb_batch::RowError;
use serde::{Serialize, de::DeserializeOwned};

use crate::StateError;
#[cfg(test)]
use crate::schema;

/// The row format marker, bumped when the *framing* of a row changes. It is
/// distinct from [`crate::STATE_VERSION`], which guards the database as a
/// whole; a mismatched marker is a corrupt row, not a schema roll.
///
/// Stays at `2` in the v2 layout: the shape `[fmt][postcard row]` is unchanged.
/// New row types (`ManifestIdentity`, `VerifiedRow`) reuse it, and narrowing
/// `TargetIdentity` only changes which values are encoded under it — the
/// layout version, not the marker, discards the old records.
pub use girpr_redb_batch::FORMAT_MARKER as FMT_V2;

/// This crate's wording for a framing failure out of the shared codec.
fn corrupt(e: RowError) -> StateError {
    match e {
        RowError::Empty => StateError::Corrupt("truncated state row (no format marker)".into()),
        RowError::UnsupportedFormat(fmt) => {
            StateError::Corrupt(format!("unsupported state row format {fmt}"))
        }
        RowError::Encode(e) => StateError::Corrupt(format!("encode state row: {e}")),
        RowError::Decode(e) => StateError::Corrupt(format!("decode state row: {e}")),
        RowError::Trailing(n) => StateError::Corrupt(format!("trailing bytes in state row ({n})")),
    }
}

/// Encode one row: the format marker, then the positional fields.
pub fn encode_row<T: Serialize>(value: &T) -> crate::Result<Vec<u8>> {
    girpr_redb_batch::encode_row(value).map_err(corrupt)
}

/// Decode one row, refusing a foreign marker, truncation and trailing bytes.
pub fn decode_row<T: DeserializeOwned>(bytes: &[u8]) -> crate::Result<T> {
    girpr_redb_batch::decode_row(bytes).map_err(corrupt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{
        DispatchIdentity, Fingerprint, ManifestFamily, ManifestIdentity, TargetIdentity,
        VerifiedRow,
    };

    fn fingerprint() -> Fingerprint {
        Fingerprint {
            biz: "hk4e_cn".into(),
            audio: vec!["zh-cn".into()],
            audio_explicit: false,
            include: vec!["**/*.pkg".into()],
            exclude: Vec::new(),
            max_files: Some(7),
            max_delete_bytes: None,
            max_download_bytes: Some(8),
            max_write_bytes: None,
            max_verified_download_bytes: None,
            max_verified_write_bytes: Some(9),
            repair_mode: "inplace".into(),
            repair_mode_explicit: true,
            with_persistent: false,
            check_only: false,
            purge_only: false,
            dry_run: false,
            print_plan: false,
            scan: true,
            purge_before: false,
            purge_after: false,
            fail_fast: false,
            plan_out_requested: false,
            update_trusted: false,
            persistent_dispatch_override: false,
        }
    }

    fn target() -> TargetIdentity {
        TargetIdentity {
            biz: "hk4e_cn".into(),
            branch: "main".into(),
            package_id: "pkg".into(),
            latest_tag: "7.2.0".into(),
            latest_build_tag: "7.2.0".into(),
            diff_tags: vec!["7.1.0".into()],
            exe_file_name: "game.exe".into(),
            default_download_mode: "chunk".into(),
            audio_scan_dir: "sc".into(),
            audio_res_dir: "re".into(),
            audio_cache_dir: "ca".into(),
            audio: vec!["zh-cn".into()],
            ignore: vec!["a".into()],
            blacklist: vec!["b".into()],
            deprecated_list_hash: "deadbeef".into(),
            dispatch: Some(DispatchIdentity {
                game_version: "7.2_live".into(),
                codename: "cn".into(),
            }),
        }
    }

    fn manifest() -> ManifestIdentity {
        ManifestIdentity {
            family: ManifestFamily::Chunk,
            subsystem: "en-us".into(),
            digest: "build=7;md5=abc;size=42".into(),
        }
    }

    fn verified_row() -> VerifiedRow {
        VerifiedRow {
            rec: schema::VerifiedRec {
                size: 42,
                mtime_ns: 1_234_567_890,
            },
            subsystem: "en-us".into(),
        }
    }

    /// Every row type's round trip, including the marker the caller checks on
    /// the wire itself — not just a pair of codecs that agree with each other.
    #[test]
    fn every_row_type_roundtrips_with_the_version_marker() {
        let rec = schema::VerifiedRec {
            size: 42,
            mtime_ns: 1_700_000_000_123_456_789,
        };
        let fp = fingerprint();
        let target = target();

        let encoded = encode_row(&rec).unwrap();
        assert_eq!(encoded[0], FMT_V2);
        assert_eq!(decode_row::<schema::VerifiedRec>(&encoded).unwrap(), rec);

        let encoded = encode_row(&schema::STATE_VERSION).unwrap();
        assert_eq!(encoded[0], FMT_V2);
        assert_eq!(decode_row::<u32>(&encoded).unwrap(), schema::STATE_VERSION);

        let encoded = encode_row(&schema::CONFIG_REVISION).unwrap();
        assert_eq!(encoded[0], FMT_V2);
        assert_eq!(
            decode_row::<u32>(&encoded).unwrap(),
            schema::CONFIG_REVISION
        );

        let encoded = encode_row(&fp).unwrap();
        assert_eq!(encoded[0], FMT_V2);
        assert_eq!(decode_row::<Fingerprint>(&encoded).unwrap(), fp);

        let encoded = encode_row(&target).unwrap();
        assert_eq!(encoded[0], FMT_V2);
        assert_eq!(decode_row::<TargetIdentity>(&encoded).unwrap(), target);

        let manifest = manifest();
        let encoded = encode_row(&manifest).unwrap();
        assert_eq!(encoded[0], FMT_V2);
        assert_eq!(decode_row::<ManifestIdentity>(&encoded).unwrap(), manifest);

        let row = verified_row();
        let encoded = encode_row(&row).unwrap();
        assert_eq!(encoded[0], FMT_V2);
        assert_eq!(decode_row::<VerifiedRow>(&encoded).unwrap(), row);

        let encoded = encode_row(&1_234_567_890i64).unwrap();
        assert_eq!(encoded[0], FMT_V2);
        assert_eq!(decode_row::<i64>(&encoded).unwrap(), 1_234_567_890);
    }

    /// Exact nanoseconds survive the wire: no seconds truncation, no rounding
    /// to a filesystem tick. The stat guard depends on that exactness.
    #[test]
    fn verified_rec_roundtrips_exact_nanoseconds() {
        let rec = schema::VerifiedRec {
            size: 9_007_199_254_740_993,
            mtime_ns: -1_700_000_000_123_456_789,
        };
        assert_eq!(
            decode_row::<schema::VerifiedRec>(&encode_row(&rec).unwrap()).unwrap(),
            rec
        );
    }

    /// **The wire format is a contract between builds**, so it is pinned as
    /// literal bytes rather than as a round trip: a round trip passes for any
    /// two encodings that agree with each other, which is not the property that
    /// matters. The bytes are `[fmt][varint size][zigzag varint mtime_ns]`.
    #[test]
    fn the_wire_format_is_byte_identical_to_literal_bytes() {
        let rec = schema::VerifiedRec {
            size: 42,
            mtime_ns: 1_234_567_890,
        };
        assert_eq!(
            encode_row(&rec).unwrap(),
            vec![0x02, 0x2a, 0xa4, 0x8b, 0xb0, 0x99, 0x09]
        );
    }

    /// The new manifest row is pinned as literal bytes, not just a round trip:
    /// `[fmt][family index][len subsystem][subsystem][len digest][digest]`.
    #[test]
    fn manifest_identity_wire_format_is_byte_identical_to_literal_bytes() {
        assert_eq!(
            encode_row(&manifest()).unwrap(),
            b"\x02\x00\x05en-us\x17build=7;md5=abc;size=42".to_vec()
        );
    }

    /// The fingerprint's layout is pinned as literal bytes because `postcard`
    /// writes fields positionally, with no names: appending `update_trusted`
    /// inserts exactly one `0x00` byte (for `false`) after `plan_out_requested`
    /// and before the trailing `persistent_dispatch_override` byte, and
    /// removing `max_ram_bytes` (revision `3`) takes its `Option` tag out
    /// between `max_verified_write_bytes` and `repair_mode`. The layout
    /// is `[fmt][biz][audio][audio_explicit][include][exclude][max_files]
    /// [max_delete_bytes][max_download_bytes][max_write_bytes]
    /// [max_verified_download_bytes][max_verified_write_bytes]
    /// [repair_mode][repair_mode_explicit][with_persistent][check_only]
    /// [purge_only][dry_run][print_plan][scan][purge_before][purge_after]
    /// [fail_fast][plan_out_requested][update_trusted]
    /// [persistent_dispatch_override]`, each string/vector length-prefixed as a
    /// varint and each `Option` as a `0`/`1` tag before its varint value.
    #[test]
    fn fingerprint_wire_format_is_byte_identical_to_literal_bytes() {
        assert_eq!(
            encode_row(&fingerprint()).unwrap(),
            b"\x02\x07hk4e_cn\x01\x05zh-cn\x00\x01\x08**/*.pkg\x00\x01\x07\x00\x01\x08\x00\x00\x01\x09\x07inplace\x01\x00\x00\x00\x00\x00\x01\x00\x00\x00\x00\x00\x00".to_vec()
        );
    }

    /// The file row now carries its subsystem after the unchanged stat guard:
    /// `[fmt][varint size][zigzag varint mtime_ns][len subsystem][subsystem]`.
    #[test]
    fn verified_row_wire_format_is_byte_identical_to_literal_bytes() {
        assert_eq!(
            encode_row(&verified_row()).unwrap(),
            b"\x02\x2a\xa4\x8b\xb0\x99\x09\x05en-us".to_vec()
        );
    }

    /// Variant indices are positional: a reorder would reinterpret stored
    /// manifests, so the order is a wire contract of its own.
    #[test]
    fn manifest_family_variant_order_is_pinned() {
        for (family, index) in [
            (ManifestFamily::Chunk, 0x00u8),
            (ManifestFamily::Persistent, 0x01),
            (ManifestFamily::Patch, 0x02),
        ] {
            assert_eq!(encode_row(&family).unwrap(), vec![FMT_V2, index]);
            assert_eq!(
                decode_row::<ManifestFamily>(&[FMT_V2, index]).unwrap(),
                family
            );
        }
    }

    /// Both new row types roundtrip and refuse a bad marker, truncation and
    /// trailing bytes, independently of the generic check below.
    #[test]
    fn manifest_rows_roundtrip_and_refuse_truncation_and_trailing_bytes() {
        let manifest_bytes = encode_row(&manifest()).unwrap();
        assert_eq!(
            decode_row::<ManifestIdentity>(&manifest_bytes).unwrap(),
            manifest()
        );
        let row_bytes = encode_row(&verified_row()).unwrap();
        assert_eq!(
            decode_row::<VerifiedRow>(&row_bytes).unwrap(),
            verified_row()
        );

        fn refuse<T: serde::de::DeserializeOwned + std::fmt::Debug>(good: &[u8]) {
            let mut bad_marker = good.to_vec();
            bad_marker[0] = 99;
            assert!(matches!(
                decode_row::<T>(&bad_marker),
                Err(StateError::Corrupt(_))
            ));
            assert!(decode_row::<T>(&[]).is_err());
            assert!(decode_row::<T>(&[FMT_V2]).is_err());
            let mut trailing = good.to_vec();
            trailing.push(0);
            assert!(matches!(
                decode_row::<T>(&trailing),
                Err(StateError::Corrupt(_))
            ));
            for end in 1..good.len() {
                assert!(
                    decode_row::<T>(&good[..end]).is_err(),
                    "truncation at byte {end} is refused"
                );
            }
        }
        refuse::<ManifestIdentity>(&manifest_bytes);
        refuse::<VerifiedRow>(&row_bytes);
    }

    #[test]
    fn codec_rejects_unknown_marker_truncation_and_trailing_bytes() {
        let good = encode_row(&schema::VerifiedRec {
            size: 42,
            mtime_ns: 1_234_567_890,
        })
        .unwrap();

        let mut bad_marker = good.clone();
        bad_marker[0] = 99;
        assert!(matches!(
            decode_row::<schema::VerifiedRec>(&bad_marker),
            Err(StateError::Corrupt(_))
        ));
        assert!(
            decode_row::<schema::VerifiedRec>(&[]).is_err(),
            "a row with no marker is truncated"
        );
        assert!(
            decode_row::<schema::VerifiedRec>(&[FMT_V2]).is_err(),
            "a marker with no payload is truncated"
        );

        let mut trailing = good.clone();
        trailing.push(0);
        assert!(matches!(
            decode_row::<schema::VerifiedRec>(&trailing),
            Err(StateError::Corrupt(_))
        ));
        for end in 1..good.len() {
            assert!(
                decode_row::<schema::VerifiedRec>(&good[..end]).is_err(),
                "truncation at byte {end} is refused"
            );
        }
    }

    #[test]
    fn every_row_type_rejects_truncation_and_trailing_bytes() {
        fn check<T>(value: &T)
        where
            T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug,
        {
            let good = encode_row(value).unwrap();
            assert_eq!(&decode_row::<T>(&good).unwrap(), value);
            assert!(decode_row::<T>(&good[..good.len() - 1]).is_err());
            let mut extra = good;
            extra.push(0);
            assert!(decode_row::<T>(&extra).is_err());
        }

        check(&schema::STATE_VERSION);
        check(&schema::CONFIG_REVISION);
        check(&1_234_567_890i64);
        check(&fingerprint());
        check(&target());
        check(&schema::VerifiedRec {
            size: 42,
            mtime_ns: 1_234_567_890,
        });
        check(&manifest());
        check(&verified_row());
    }
}
