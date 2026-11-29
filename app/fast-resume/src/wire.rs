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

use serde::{Serialize, de::DeserializeOwned};

use crate::StateError;
#[cfg(test)]
use crate::schema;

/// The row format marker, bumped when any `postcard` layout changes. It is
/// distinct from [`schema::STATE_VERSION`], which guards the database as a
/// whole; a mismatched marker is a corrupt row, not a schema roll.
pub const FMT_V2: u8 = 2;

/// Encode one row: the format marker, then the positional fields.
pub fn encode_row<T: Serialize>(value: &T) -> crate::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes.push(FMT_V2);
    // `to_extend` appends, so the marker stays at byte zero and the serde
    // fields follow in declaration order.
    postcard::to_extend(value, bytes)
        .map_err(|e| StateError::Corrupt(format!("encode state row: {e}")))
}

/// Decode one row, refusing a foreign marker, truncation and trailing bytes.
pub fn decode_row<T: DeserializeOwned>(bytes: &[u8]) -> crate::Result<T> {
    let (fmt, rest) = bytes
        .split_first()
        .ok_or_else(|| StateError::Corrupt("truncated state row (no format marker)".into()))?;
    if *fmt != FMT_V2 {
        return Err(StateError::Corrupt(format!(
            "unsupported state row format {fmt}"
        )));
    }
    let (value, trailing) = postcard::take_from_bytes(rest)
        .map_err(|e| StateError::Corrupt(format!("decode state row: {e}")))?;
    if !trailing.is_empty() {
        return Err(StateError::Corrupt(format!(
            "trailing bytes in state row ({})",
            trailing.len()
        )));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{DispatchIdentity, Fingerprint, ManifestDigestIdentity, TargetIdentity};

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
            max_ram_bytes: None,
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
            persistent_dispatch_override: false,
        }
    }

    fn target() -> TargetIdentity {
        TargetIdentity {
            biz: "hk4e_cn".into(),
            branch: "main".into(),
            package_id: "pkg".into(),
            latest_tag: "7.2.0".into(),
            latest_build_id: "build".into(),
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
            patch_build_id: None,
            patch_id: Some("patch".into()),
            patch_tag: None,
            dispatch: Some(DispatchIdentity {
                game_version: "7.2_live".into(),
                codename: "cn".into(),
                res_revision: "1".into(),
                data_revision: "2".into(),
                silence_revision: "3".into(),
                audio_revision: "4".into(),
                res_hash: "rh".into(),
                data_hash: "dh".into(),
                silence_hash: "sh".into(),
                audio_hash: "ah".into(),
                manifest_digests: vec![ManifestDigestIdentity {
                    expected_md5: "md5".into(),
                    expected_size: 100,
                    mirror_rel: "res/cn".into(),
                }],
            }),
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
    }
}
