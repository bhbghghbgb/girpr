//! The `GenshinGateway` protobuf, typed where it is consumed and generic where
//! it is merely observed.
//!
//! `prost` decodes the fields that become `DispatchInfo`. A small wire walker
//! additionally sees the fields the checked-in `.proto` omits (root 11/12/14
//! and properties 38–47). Those are collected as opaque lengths and logged;
//! no file placement decision can read them.

use crate::{DispatchError, Result};
use girpr_digest::Md5;
use girpr_line_reader::{BomPolicy, non_blank_lines};
use prost::Message as _;
use prost::encoding::{WireType, decode_key, decode_varint};

/// Root of the dispatcher protobuf. Only tag 3 is consumed; the other root
/// tags are opaque to this crate.
#[derive(Clone, PartialEq, prost::Message)]
pub struct DispatchResponse {
    #[prost(message, optional, tag = "3")]
    pub properties: Option<GatewayProperties>,
}

/// `GatewayProperties` (root tag 3). The tags and names mirror
/// `GenshinGateway.proto`.
#[derive(Clone, PartialEq, prost::Message)]
pub struct GatewayProperties {
    /// `ServerProtoPort` in Collapse's `GenshinGateway.proto`, paired with
    /// `ServerProtoIP` at tag 1. It is a per-backend server port, not a channel
    /// identity: identical queries to `osusadispatch` have returned both 22101
    /// and 22102 while the codename stayed `hk4e_global`. Kept for wire
    /// observability only; no channel or placement decision reads it.
    #[prost(uint64, tag = "2")]
    pub server_proto_port: u64,
    #[prost(string, tag = "7")]
    pub server_name: String,
    #[prost(string, tag = "8")]
    pub repo_res_version_url: String,
    #[prost(string, tag = "9")]
    pub repo_design_data_url: String,
    /// `7.2_live` — compared by minor version, not literal equality.
    #[prost(string, tag = "12")]
    pub game_version: String,
    #[prost(uint64, tag = "14")]
    pub data_revision: u64,
    #[prost(uint64, tag = "18")]
    pub silence_revision: u64,
    #[prost(string, tag = "19")]
    pub data_descriptor: String,
    #[prost(string, tag = "20")]
    pub silence_descriptor: String,
    #[prost(message, optional, tag = "22")]
    pub res_version_properties: Option<RepoResVersionProperties>,
    #[prost(string, tag = "26")]
    pub data_hash: String,
    #[prost(string, tag = "27")]
    pub silence_hash: String,
    #[prost(string, tag = "36")]
    pub codename: String,
}

/// `RepoResVersionProperties` (properties tag 22).
#[derive(Clone, PartialEq, prost::Message)]
pub struct RepoResVersionProperties {
    #[prost(uint64, tag = "1")]
    pub res_revision: u64,
    #[prost(string, tag = "3")]
    pub res_descriptor: String,
    #[prost(string, tag = "5")]
    pub res_hash: String,
    #[prost(string, tag = "6")]
    pub version: String,
}

/// A protobuf scalar as seen by the generic walker. Only `Bytes` values are
/// interpreted; varints are kept for the channel discriminator check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireValue<'a> {
    Varint(u64),
    Fixed64(u64),
    Bytes(&'a [u8]),
    Fixed32(u32),
}

impl WireValue<'_> {
    fn opaque_len(&self) -> usize {
        match self {
            Self::Varint(_) => 1,
            Self::Fixed64(_) => 8,
            Self::Bytes(bytes) => bytes.len(),
            Self::Fixed32(_) => 4,
        }
    }
}

/// Walk every field in a message without a schema. prost's `decode_key` and
/// `decode_varint` own the primitive decoding (including overlong-encoding
/// rejection); groups are rejected here so a corrupt body cannot be silently
/// "decoded" into a wrong revision. Values are only ever logged as opaque
/// lengths — see `OpaqueFields`.
pub fn walk_fields(mut bytes: &[u8]) -> Result<Vec<(u32, WireValue<'_>)>> {
    let mut out = Vec::new();
    while !bytes.is_empty() {
        let (field, wire_type) = decode_key(&mut bytes)
            .map_err(|e| DispatchError::Proto(format!("bad protobuf key: {e}")))?;
        match wire_type {
            WireType::Varint => {
                let value = decode_varint(&mut bytes)
                    .map_err(|e| DispatchError::Proto(format!("bad protobuf varint: {e}")))?;
                out.push((field, WireValue::Varint(value)));
            }
            WireType::SixtyFourBit => {
                let (lo, rest) = bytes.split_at_checked(8).ok_or_else(|| {
                    DispatchError::Proto(format!("truncated fixed64 for field {field}"))
                })?;
                let value =
                    u64::from_le_bytes(lo.try_into().map_err(|_| {
                        DispatchError::Proto(format!("bad fixed64 for field {field}"))
                    })?);
                out.push((field, WireValue::Fixed64(value)));
                bytes = rest;
            }
            WireType::LengthDelimited => {
                let len = decode_varint(&mut bytes)
                    .map_err(|e| DispatchError::Proto(format!("bad protobuf length: {e}")))?;
                let len = usize::try_from(len)
                    .map_err(|_| DispatchError::Proto(format!("field {field} length overflow")))?;
                let (payload, rest) = bytes.split_at_checked(len).ok_or_else(|| {
                    DispatchError::Proto(format!("field {field} is truncated ({len} bytes)"))
                })?;
                out.push((field, WireValue::Bytes(payload)));
                bytes = rest;
            }
            WireType::ThirtyTwoBit => {
                let (lo, rest) = bytes.split_at_checked(4).ok_or_else(|| {
                    DispatchError::Proto(format!("truncated fixed32 for field {field}"))
                })?;
                let value =
                    u32::from_le_bytes(lo.try_into().map_err(|_| {
                        DispatchError::Proto(format!("bad fixed32 for field {field}"))
                    })?);
                out.push((field, WireValue::Fixed32(value)));
                bytes = rest;
            }
            WireType::StartGroup | WireType::EndGroup => {
                return Err(DispatchError::Proto(format!(
                    "unsupported protobuf wire type {} on field {field}",
                    wire_type as u8
                )));
            }
        }
    }
    Ok(out)
}

/// The fields the checked-in `.proto` does not name. Kept as `(tag, byte len)`
/// so they can be logged but never used for placement.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct OpaqueFields {
    pub root: Vec<(u32, usize)>,
    pub properties: Vec<(u32, usize)>,
}

/// Decode the typed messages and collect the opaque fields.
pub fn parse_dispatch_protobuf(bytes: &[u8]) -> Result<(DispatchResponse, OpaqueFields)> {
    let response = DispatchResponse::decode(bytes)
        .map_err(|e| DispatchError::Proto(format!("gateway protobuf: {e}")))?;
    let root = walk_fields(bytes)?;
    let mut opaque = OpaqueFields::default();
    for (field, value) in &root {
        if matches!(field, 11 | 12 | 14) {
            opaque.root.push((*field, value.opaque_len()));
        }
    }
    if let Some((_, WireValue::Bytes(props))) = root.iter().find(|(field, _)| *field == 3) {
        let fields = walk_fields(props)?;
        for (field, value) in &fields {
            if (38..=47).contains(field) {
                opaque.properties.push((*field, value.opaque_len()));
            }
        }
    }
    if !opaque.root.is_empty() || !opaque.properties.is_empty() {
        tracing::debug!(
            ?opaque,
            "opaque dispatcher fields (never used for placement)"
        );
    }
    Ok((response, opaque))
}

/// One recognised line of a descriptor NDJSON body. Extra keys (`isPatch`,
/// `category`, `localName`, `hash`) are parsed-but-ignored rather than fatal.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct DescriptorRow {
    #[serde(rename = "remoteName")]
    pub remote_name: String,
    pub md5: String,
    #[serde(rename = "fileSize")]
    pub file_size: u64,
    #[serde(default)]
    pub hash: Option<String>,
}

/// A descriptor `remoteName` becomes a path suffix appended under a CDN
/// prefix, so it must be a plain relative path: a non-empty sequence of
/// `/`-separated segments with no empty, `.` or `..` segment and no
/// character that could re-split it (`\`, `%`) or turn it into a query or
/// fragment (`?`, `#`) once appended. A name carrying a traversal segment
/// is refused loudly rather than silently rewritten by the URL layer.
fn validate_remote_name(name: &str) -> Result<()> {
    let valid = !name.is_empty()
        && !name
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '%' | '?' | '#'))
        && name
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..");
    if !valid {
        return Err(DispatchError::Proto(format!(
            "descriptor remoteName {name:?} is not a plain relative path"
        )));
    }
    Ok(())
}

/// The descriptor bodies carry several rows; the first non-blank row is the
/// full manifest the query path mirrors. A blank line is skipped (Collapse's
/// own parser throws on it).
pub fn parse_descriptor(text: &str) -> Result<DescriptorRow> {
    // The descriptor body has no BOM convention (`Keep`) and no line number in
    // the error; only the first non-blank row matters.
    if let Some((_, line)) = non_blank_lines(text, BomPolicy::Keep).next() {
        let row: DescriptorRow = serde_json::from_str(line.trim())
            .map_err(|e| DispatchError::Proto(format!("bad descriptor row: {e}")))?;
        if Md5::try_parse_hex(&row.md5).is_none() {
            return Err(DispatchError::Proto(format!(
                "descriptor md5 is not 32 hex digits: {:?}",
                row.md5
            )));
        }
        validate_remote_name(&row.remote_name)?;
        if row.file_size == 0 {
            return Err(DispatchError::Proto("descriptor has no fileSize".into()));
        }
        return Ok(row);
    }
    Err(DispatchError::Proto("empty descriptor body".into()))
}

/// Parse the second GET's `"<revision> <hash>"` body.
pub fn parse_base_revision(body: &str) -> Result<(u64, String)> {
    let body = body.trim();
    let (revision, hash) = body
        .split_once(' ')
        .ok_or_else(|| DispatchError::Metadata(format!("base_revision has no space: {body:?}")))?;
    let revision = revision.parse::<u64>().map_err(|_| {
        DispatchError::Metadata(format!("base_revision is not an integer: {revision:?}"))
    })?;
    if hash.is_empty()
        || hash.contains(char::is_whitespace)
        || !hash.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(DispatchError::Metadata(format!(
            "base_revision hash is not a hex token: {hash:?}"
        )));
    }
    Ok((revision, hash.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walker_reads_every_wire_type_and_rejects_a_group() {
        let bytes = [
            0x08, 0x96, 0x01, // 1 varint 150
            0x11, 1, 0, 0, 0, 0, 0, 0, 0, // 2 fixed64 1
            0x1a, 0x03, b'a', b'b', b'c', // 3 bytes
            0x25, 7, 0, 0, 0, // 4 fixed32 7
        ];
        let fields = walk_fields(&bytes).unwrap();
        assert_eq!(fields.len(), 4);
        assert_eq!(fields[0], (1, WireValue::Varint(150)));
        assert_eq!(fields[1], (2, WireValue::Fixed64(1)));
        assert_eq!(fields[2], (3, WireValue::Bytes(b"abc")));
        assert_eq!(fields[3], (4, WireValue::Fixed32(7)));
        assert!(walk_fields(&[0x0b]).is_err()); // wire type 3 (group)
        assert!(walk_fields(&[0x80]).is_err()); // unterminated varint
        assert!(walk_fields(&[0x1a, 0x05, b'a']).is_err()); // truncated bytes
    }

    #[test]
    fn descriptor_skips_blank_lines_and_checks_md5() {
        let text = "\n{\"remoteName\":\"data_versions\",\"md5\":\"09f2c36615dc806f67f55e3d2c8a0c8d\",\"fileSize\":71416,\"hash\":\"a5c0e5e8d7899cd3\"}\n\n";
        let row = parse_descriptor(text).unwrap();
        assert_eq!(row.remote_name, "data_versions");
        assert_eq!(row.file_size, 71416);
        assert_eq!(row.hash.as_deref(), Some("a5c0e5e8d7899cd3"));
        assert!(parse_descriptor("\n\n").is_err());
        assert!(parse_descriptor("{\"remoteName\":\"x\",\"md5\":\"zz\",\"fileSize\":1}").is_err());
    }

    #[test]
    fn descriptor_remote_name_must_stay_under_its_prefix() {
        let row = |name: &str| {
            format!(
                "{{\"remoteName\":{name:?},\"md5\":\"09f2c36615dc806f67f55e3d2c8a0c8d\",\"fileSize\":1}}"
            )
        };
        // Plain names and slash-separated subpaths are the recorded shapes.
        for name in ["data_versions", "sub/dir/file.bin", "a.b", ".hidden"] {
            assert!(parse_descriptor(&row(name)).is_ok(), "{name:?}");
        }
        // Traversal, empty-segment, separator-smuggling and
        // query/fragment spellings would climb out of (or rewrite) the
        // prefix the name is appended under.
        for name in [
            "",
            ".",
            "..",
            "../evil",
            "../../evil",
            "a/../b",
            "a/./b",
            "/abs",
            "a/",
            "a//b",
            "a\\b",
            "..\\evil",
            "a%2fb",
            "%2e%2e/evil",
            "a?x=1",
            "a#frag",
            "a b",
        ] {
            let err = parse_descriptor(&row(name)).expect_err("hostile remoteName");
            assert!(
                matches!(err, DispatchError::Proto(_)),
                "{name:?} must be a protobuf failure: {err:?}"
            );
        }
    }

    #[test]
    fn descriptor_with_a_bom_fails_closed() {
        // The descriptor body has no BOM convention, so a BOM'd body is an
        // error rather than a silently resynchronized parse.
        let text = "\u{feff}{\"remoteName\":\"data_versions\",\"md5\":\"09f2c36615dc806f67f55e3d2c8a0c8d\",\"fileSize\":1}";
        assert!(parse_descriptor(text).is_err());
    }

    #[test]
    fn base_revision_body_is_two_tokens() {
        assert_eq!(
            parse_base_revision("49008628 644b3d946e\n").unwrap(),
            (49_008_628, "644b3d946e".to_owned())
        );
        assert!(parse_base_revision("49008628").is_err());
        assert!(parse_base_revision("49a 644b").is_err());
        assert!(parse_base_revision("49008628 644b3d946e extra").is_err());
    }
}
