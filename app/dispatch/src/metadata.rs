//! Collapse release metadata: magic blobs, the master key and per-biz keys.
//!
//! The release repo serves `config_master.json` (a Brotli-wrapped RSA-1024
//! PKCS#1 DER key) and a stamp table that resolves the per-biz preset file.
//! That preset carries base64 "Collapse-magic" blobs for the dispatcher key,
//! URL template, seed and channel tuple. Everything here is pure except the
//! injected GET, so a test can feed recorded/injected bytes and never touch
//! the release repo.

use crate::crypto::decode_base64;
use crate::dispatch::{BytesFetcher, parse_numeric_component};
use crate::url::{
    channel_id, channel_prefix, dispatch_host, query_version, region_id, sub_channel_id,
    template_for,
};
use crate::{DispatchError, Result};
use brotli::Decompressor;
use girpr_digest::sha256_hex;
use girpr_model::Region;
use rsa::{
    BoxedUint, PrivateKey,
    pkcs1::{DecodeRsaPrivateKey, EncodeRsaPrivateKey},
    pkcs8::DecodePrivateKey,
    traits::PublicKeyParts,
};
use serde_json::Value;
use std::io::Read;

/// `CollapseLauncher-ReleaseRepo` metadata root used by `fetch_metadata.py`.
pub const METADATA_BASE: &str = "https://raw.githubusercontent.com/CollapseLauncher/CollapseLauncher-ReleaseRepo/main/metadata/v3/stable";
pub const MASTER_URL: &str = "https://raw.githubusercontent.com/CollapseLauncher/CollapseLauncher-ReleaseRepo/main/metadata/v3/stable/config_master.json";
pub const STAMP_URL: &str = "https://raw.githubusercontent.com/CollapseLauncher/CollapseLauncher-ReleaseRepo/main/metadata/v3/stable/stamp.json";

/// Starward's static cutscene collection (second piggyback source). Its
/// per-version `dispatch` map carries the current `dispatchSeed` and an
/// encrypted-PEM `dispatcherKey` for each region+version — the same seed/
/// key material Collapse serves, published through a different pipeline
/// (Starward ships it because its cutscene features query the dispatcher
/// for `Persistent` patching). Language is pinned to `en-us`: the
/// `dispatch` section is identical across languages (only the cutscene
/// list is localized), and `en-us` avoids depending on the caller's locale.
pub const STARWARD_URL: &str =
    "https://starward-static.scighost.com/game-assets/genshin/cutscene/cutscene.en-us.json";

/// Source labels carried by [`SeedCandidate`]s and [`KeyCandidate`]s, so a
/// fallback log line (and a future source) names where a candidate came
/// from without coupling the retry loop to any one publisher.
pub const SOURCE_PINNED: &str = "pinned";
pub const SOURCE_COLLAPSE: &str = "collapse";
pub const SOURCE_STARWARD: &str = "starward";

/// `DataCooker`'s "Collapse-magic" signature, as a signed little-endian i64.
pub const MAGIC_SIGNATURE: i64 = 7310310183885631299;
const HEADER_LEN: usize = 32;

/// Pin for the *raw* `config_master.json` `Key` blob (the decoded base64
/// bytes). From `tests/fixtures/persistent_inputs/samples/metadata_summary.json`;
/// an upstream change must be reviewed rather than silently accepted as a new
/// key.
pub const MASTER_KEY_BLOB_SHA256: &str =
    "d69fe7224adfb8afe1bc8b61fcc2dc1fe5e5f94628c60d26cbb07537753bde09";
pub const MASTER_KEY_BLOB_LEN: usize = 642;

/// Largest decompressed metadata blob accepted from a magic header.
///
/// The header is plaintext, so its claimed size cannot size an allocation:
/// legitimate payloads are the master key DER (606 bytes for the pinned
/// RSA-1024 blob) and small preset fields, the largest being the dispatcher
/// key XML at 1,679 chars for a 256-byte RSA key. One mebibyte leaves orders
/// of magnitude of headroom over any of those shapes while keeping a
/// tampered claim or a decompression bomb a bounded allocation.
pub const MAX_DECOMPRESSED_METADATA_BYTES: usize = 1 << 20;

/// A parsed 32-byte magic header plus the still-compressed/encrypted payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MagicBlob {
    pub flags: i64,
    pub compression: u8,
    pub encryption: u8,
    pub compressed_size: usize,
    pub decompressed_size: usize,
    pub payload: Vec<u8>,
}

fn read_i64_le(bytes: &[u8], offset: usize) -> Result<i64> {
    let slice: [u8; 8] = bytes
        .get(offset..offset + 8)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| DispatchError::Metadata("truncated Collapse-magic header".into()))?;
    Ok(i64::from_le_bytes(slice))
}

/// Parse and validate the magic header before touching the payload.
pub fn parse_magic_blob(raw: &[u8]) -> Result<MagicBlob> {
    if raw.len() < HEADER_LEN {
        return Err(DispatchError::Metadata(format!(
            "Collapse-magic blob is {} bytes, header needs {HEADER_LEN}",
            raw.len()
        )));
    }
    let signature = read_i64_le(raw, 0)?;
    if signature != MAGIC_SIGNATURE {
        return Err(DispatchError::Metadata(format!(
            "not a Collapse-magic blob: signature {signature:#x}"
        )));
    }
    let flags = read_i64_le(raw, 8)?;
    let compressed = read_i64_le(raw, 16)?;
    let decompressed = read_i64_le(raw, 24)?;
    let to_usize = |name: &str, value: i64| -> Result<usize> {
        usize::try_from(value)
            .map_err(|_| DispatchError::Metadata(format!("negative {name} size: {value}")))
    };
    Ok(MagicBlob {
        flags,
        compression: (flags & 0xff) as u8,
        encryption: ((flags >> 8) & 0xff) as u8,
        compressed_size: to_usize("compressed", compressed)?,
        decompressed_size: to_usize("decompressed", decompressed)?,
        payload: raw[HEADER_LEN..].to_vec(),
    })
}

/// Decrypt (optionally) and decompress a magic blob's payload.
///
/// `master` is `None` only for the master key's own flags-`0x1` blob; a flags-
/// `0x101` field without a master key is an error. Both the compressed and the
/// decompressed sizes from the header are verified, and the claimed
/// decompressed size is bounded by `MAX_DECOMPRESSED_METADATA_BYTES`
/// before it can size an allocation or a decompression stream.
pub fn unwrap_magic_blob(
    raw: &[u8],
    master: Option<&PrivateKey>,
    block_bytes: usize,
) -> Result<Vec<u8>> {
    let blob = parse_magic_blob(raw)?;
    if blob.decompressed_size > MAX_DECOMPRESSED_METADATA_BYTES {
        return Err(DispatchError::Metadata(format!(
            "decompressed size {} exceeds maximum {MAX_DECOMPRESSED_METADATA_BYTES}",
            blob.decompressed_size
        )));
    }
    let mut payload = blob.payload;
    if blob.encryption != 0 {
        let key = master.ok_or_else(|| {
            DispatchError::Metadata(format!(
                "encrypted magic blob (flags {:#x}) has no master key",
                blob.flags
            ))
        })?;
        payload = crate::decrypt_pkcs1_blocks(key, &payload, block_bytes)?;
    }
    if payload.len() != blob.compressed_size {
        return Err(DispatchError::Metadata(format!(
            "blob payload {} bytes != compressed size {}",
            payload.len(),
            blob.compressed_size
        )));
    }
    let out = match blob.compression {
        0 => payload,
        1 => {
            // The claimed size was bounded above, so this reserve is at most
            // the ceiling. Cap the stream one byte past the ceiling as well:
            // a stream that expands beyond what the header claimed must stop
            // there instead of allocating its full output first. The exact
            // claimed length is still verified after the stream ends.
            let mut out = Vec::with_capacity(blob.decompressed_size);
            let limit = MAX_DECOMPRESSED_METADATA_BYTES as u64 + 1;
            Decompressor::new(payload.as_slice(), 4096)
                .take(limit)
                .read_to_end(&mut out)
                .map_err(|e| DispatchError::Metadata(format!("Brotli decompress failed: {e}")))?;
            if out.len() > MAX_DECOMPRESSED_METADATA_BYTES {
                return Err(DispatchError::Metadata(format!(
                    "Brotli decompression exceeds maximum {MAX_DECOMPRESSED_METADATA_BYTES} bytes"
                )));
            }
            out
        }
        other => {
            return Err(DispatchError::Metadata(format!(
                "unsupported Collapse compression {other}"
            )));
        }
    };
    if out.len() != blob.decompressed_size {
        return Err(DispatchError::Metadata(format!(
            "blob decompressed to {} bytes, header says {}",
            out.len(),
            blob.decompressed_size
        )));
    }
    Ok(out)
}

fn blob_bytes(value: &Value) -> Result<Vec<u8>> {
    match value {
        Value::String(s) => decode_base64(s),
        Value::Array(items) => items
            .iter()
            .map(|v| {
                v.as_u64()
                    .and_then(|n| u8::try_from(n).ok())
                    .ok_or_else(|| DispatchError::Metadata("Key array has a non-byte".into()))
            })
            .collect(),
        other => Err(DispatchError::Metadata(format!(
            "master Key is neither base64 nor an array: {other}"
        ))),
    }
}

/// Build the metadata master key from `config_master.json`.
///
/// When `pin` is true (the product path), the raw key blob must match the
/// recorded digest and length exactly. Tests with a synthetic master key pass
/// `false` and supply their own expected digest in the test itself.
pub fn master_key_from_json(json: &[u8], pin: bool) -> Result<(PrivateKey, usize)> {
    let value: Value = serde_json::from_slice(json)
        .map_err(|e| DispatchError::Metadata(format!("bad config_master.json: {e}")))?;
    let raw = blob_bytes(
        value
            .get("Key")
            .ok_or_else(|| DispatchError::Metadata("config_master.json has no Key".into()))?,
    )?;
    if pin {
        if raw.len() != MASTER_KEY_BLOB_LEN {
            return Err(DispatchError::Metadata(format!(
                "master key blob is {} bytes, pinned length is {MASTER_KEY_BLOB_LEN}",
                raw.len()
            )));
        }
        let digest = sha256_hex(&raw);
        if digest != MASTER_KEY_BLOB_SHA256 {
            return Err(DispatchError::Metadata(format!(
                "master key blob sha256 {digest} != pinned {MASTER_KEY_BLOB_SHA256}"
            )));
        }
    }
    let bit_size = value
        .get("BitSize")
        .and_then(Value::as_u64)
        .ok_or_else(|| DispatchError::Metadata("config_master.json has no BitSize".into()))?;
    let block_bytes = usize::try_from(bit_size)
        .map_err(|_| DispatchError::Metadata(format!("BitSize {bit_size} does not fit")))?;
    let der = unwrap_magic_blob(&raw, None, block_bytes)?;
    let key = PrivateKey::from_pkcs1_der(&der)
        .map_err(|e| DispatchError::Metadata(format!("bad master PKCS#1 DER: {e}")))?;
    Ok((key, block_bytes))
}

/// A stamp `MetadataPath` must be a plain relative path that stays under
/// the metadata prefix it is later concatenated onto: a non-empty sequence
/// of `/`-separated segments made only of file-name characters, with no
/// empty, `.` or `..` segment. That excludes absolute paths, parent
/// traversal (including a `sub/../` climb), backslash separators, and any
/// character — `:` `?` `#` `%`, whitespace — that could turn the path into
/// a different authority, query or fragment when the URL is fetched.
fn validate_metadata_path(path: &str, want_region: &str, biz: Region) -> Result<()> {
    let valid = !path.is_empty()
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'))
        && path
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..");
    if !valid {
        return Err(DispatchError::Metadata(format!(
            "stamp.json MetadataPath {path:?} for {want_region}/{biz} is not a path under the metadata prefix"
        )));
    }
    Ok(())
}

/// Resolve the per-biz preset file from `stamp.json` (the release table), not
/// by guessing a file name.
///
/// Only rows matching this biz's game, region and preset type are wanted.
/// A wanted row without a string `MetadataPath`, or with a path that escapes
/// the metadata prefix, is an error; rows for other games, regions or types
/// are not wanted and are skipped whatever their `MetadataPath` holds.
/// Repeated wanted rows naming the same path are one entry wherever they
/// appear in the table, so resolution does not depend on whether the
/// duplicates happen to sit next to each other.
pub fn config_file_from_stamp(json: &[u8], biz: Region) -> Result<String> {
    let want_region = match biz {
        Region::Hk4eGlobal => "Global",
        Region::Hk4eCn => "Mainland China",
        Region::Hk4eBilibili => "Bilibili",
    };
    let rows: Vec<Value> = serde_json::from_slice(json)
        .map_err(|e| DispatchError::Metadata(format!("bad stamp.json: {e}")))?;
    let mut matches: Vec<String> = Vec::new();
    for row in rows.iter().filter(|row| {
        row.get("GameName").and_then(Value::as_str) == Some("Genshin Impact")
            && row.get("GameRegion").and_then(Value::as_str) == Some(want_region)
            && row.get("MetadataType").and_then(Value::as_str) == Some("PresetConfigV2")
    }) {
        let path = row
            .get("MetadataPath")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                DispatchError::Metadata(format!(
                    "stamp.json preset entry for {want_region}/{biz} has no string MetadataPath"
                ))
            })?;
        validate_metadata_path(path, want_region, biz)?;
        if !matches.iter().any(|seen| seen == path) {
            matches.push(path.to_owned());
        }
    }
    match matches.len() {
        1 => Ok(matches.remove(0)),
        n => Err(DispatchError::Metadata(format!(
            "stamp.json has {n} preset entries for {want_region}/{biz}"
        ))),
    }
}

/// Unwrap one metadata field. A plain JSON scalar is returned unchanged; only
/// strings beginning with base64("Collapse") are magic blobs.
pub fn unwrap_metadata_field(
    value: &Value,
    master: &PrivateKey,
    block_bytes: usize,
) -> Result<Value> {
    let Some(text) = value.as_str() else {
        return Ok(value.clone());
    };
    if !text.starts_with("Q29sbGFwc2U") {
        return Ok(value.clone());
    }
    let raw = decode_base64(text)?;
    let out = unwrap_magic_blob(&raw, Some(master), block_bytes)?;
    let string = String::from_utf8(out)
        .map_err(|e| DispatchError::Metadata(format!("unwrapped field is not UTF-8: {e}")))?;
    Ok(Value::String(string))
}

/// Load a .NET `RSAKeyValue` as `(n, e, d, p, q)` only.
///
/// .NET's `InverseQ` is `q^-1 mod p`, while a seventh CRT component in several
/// libraries is `p^-1 mod q`. Passing it would fail validation, so DP/DQ and
/// InverseQ are deliberately not read: the key derives its own CRT values from
/// the five components it does need.
pub fn rsa_key_from_xml(xml: &str) -> Result<PrivateKey> {
    /// The five components .NET spells in an `RSAKeyValue`. `InverseQ` and the
    /// other CRT fields are deliberately absent: serde leaves unknown elements
    /// unread, and the key derives its own CRT values from these five.
    #[derive(serde::Deserialize)]
    struct RsaKeyValue {
        #[serde(rename = "Modulus")]
        modulus: String,
        #[serde(rename = "Exponent")]
        exponent: String,
        #[serde(rename = "D")]
        d: String,
        #[serde(rename = "P")]
        p: String,
        #[serde(rename = "Q")]
        q: String,
    }

    fn uint(bytes: &[u8], name: &str) -> Result<BoxedUint> {
        if bytes.is_empty() {
            return Err(DispatchError::Metadata(format!("empty {name} in key XML")));
        }
        let bits = u32::try_from(bytes.len())
            .ok()
            .and_then(|n| n.checked_mul(8))
            .ok_or_else(|| DispatchError::Metadata(format!("{name} is too large")))?;
        BoxedUint::from_be_slice(bytes, bits)
            .map_err(|e| DispatchError::Metadata(format!("bad {name} in key XML: {e}")))
    }

    let values: RsaKeyValue = quick_xml::de::from_str(xml)
        .map_err(|e| DispatchError::Metadata(format!("invalid key XML: {e}")))?;
    let n_bytes = decode_base64(&values.modulus)?;
    let e_bytes = decode_base64(&values.exponent)?;
    let d_bytes = decode_base64(&values.d)?;
    let p_bytes = decode_base64(&values.p)?;
    let q_bytes = decode_base64(&values.q)?;
    let key = PrivateKey::from_components(
        uint(&n_bytes, "Modulus")?,
        uint(&e_bytes, "Exponent")?,
        uint(&d_bytes, "D")?,
        vec![uint(&p_bytes, "P")?, uint(&q_bytes, "Q")?],
    )
    .map_err(|e| DispatchError::Metadata(format!("invalid dispatcher key: {e}")))?;
    Ok(key)
}

/// Load an RSA private key from a password-encrypted PKCS#8 PEM — the
/// shape Starward ships as `dispatcherKey` (PBES2 with
/// PBKDF2-HMAC-SHA256 + AES-256-CBC, password = the entry's
/// `dispatchSeed`, mirroring .NET `RSA.ImportFromEncryptedPem(key, seed)`
/// in Starward's `GenshinDispatchClient`). The decrypted key is the same
/// 2048-bit client key Collapse serves as .NET XML.
pub fn rsa_key_from_encrypted_pkcs8_pem(pem: &str, password: &str) -> Result<PrivateKey> {
    PrivateKey::from_pkcs8_encrypted_pem(pem, password.as_bytes())
        .map_err(|e| DispatchError::Metadata(format!("bad encrypted PKCS#8 dispatcher key: {e}")))
}

/// Strict whole-version shape for a queried version: two or three
/// dot-separated numeric components (`<major>.<minor>[.<patch>]`).
///
/// Every component must be a non-empty run of ASCII digits (leading zeros
/// included, via the shared numeric rule in `dispatch`). An empty component
/// from a leading, trailing or doubled dot, a fourth component, a `_`/`-`
/// separator or suffix such as `_live`, and any other character — `&`, `{`,
/// `#`, `?`, whitespace — makes the version malformed rather than silently
/// reducing it to its first two numeric-looking pieces. The patch, when
/// present, is validated but does not select the seed: the pinned entry
/// is selected per `<major>.<minor>`.
fn pinned_version_minor(version: &str) -> Option<(u64, u64)> {
    let mut parts = version.split('.');
    let major = parse_numeric_component(parts.next()?)?;
    let minor = parse_numeric_component(parts.next()?)?;
    if let Some(patch) = parts.next() {
        parse_numeric_component(patch)?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor))
}

/// The pinned-seed shortcut table, compiled in at build time from
/// `pinned_seeds.txt` beside this crate's `Cargo.toml`. Keeping the entries
/// in a plain text file (instead of constants in this module) means pinning
/// a new seed is a data edit plus rebuild, never a code edit.
///
/// Format, one entry per line: `<biz> <major>.<minor> <seed>`, with `#`
/// comments and blank lines ignored. This is a shortcut, not a security
/// gate: [`load_dispatch_keys_with_pin`] tries the pinned seed first when
/// an entry matches, but falls back to the live Collapse seed (with a
/// warning) when there is no entry or the pinned attempt fails, so an
/// uncovered game version no longer blocks the persistent repair until a
/// new pin is added.
pub const PINNED_SEEDS_TEXT: &str = include_str!("../pinned_seeds.txt");

fn region_from_id(id: &str) -> Option<Region> {
    match id {
        "hk4e_global" => Some(Region::Hk4eGlobal),
        "hk4e_cn" => Some(Region::Hk4eCn),
        "hk4e_bilibili" => Some(Region::Hk4eBilibili),
        _ => None,
    }
}

/// Parse a pinned-seed table: `<biz> <major>.<minor> <seed>` per line, blank
/// lines and `#` comments ignored, first entry wins on a duplicate
/// biz+version. A malformed line is skipped (it simply leaves that
/// version unpinned, and the caller falls back to the live seed), so a
/// typo in the table degrades to the live path instead of a hard failure
/// — but the shipped table is covered by a test that every line parses.
fn parse_pinned_seed_table(text: &str) -> Vec<(Region, (u64, u64), &str)> {
    let mut entries: Vec<(Region, (u64, u64), &str)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split_whitespace();
        let Some(biz) = fields.next().and_then(region_from_id) else {
            continue;
        };
        let Some(minor) = fields.next().and_then(pinned_version_minor) else {
            continue;
        };
        let Some(seed) = fields.next() else {
            continue;
        };
        if fields.next().is_some() || entries.iter().any(|(b, m, _)| *b == biz && *m == minor) {
            continue;
        }
        entries.push((biz, minor, seed));
    }
    entries
}

fn pinned_seed_entry(biz: Region, version: &str) -> Option<&'static str> {
    let minor = pinned_version_minor(version)?;
    parse_pinned_seed_table(PINNED_SEEDS_TEXT)
        .into_iter()
        .find_map(|(entry_biz, entry_minor, seed)| {
            (entry_biz == biz && entry_minor == minor).then_some(seed)
        })
}

/// The pinned shortcut seed for `biz`/`version`, when the compiled-in
/// table has an entry. `Err` means only "no shortcut entry" (or a
/// malformed version): callers are expected to fall back to the live
/// Collapse seed rather than fail, so this is a lookup, not a gate.
pub fn pinned_seed(biz: Region, version: &str) -> Result<&'static str> {
    if pinned_version_minor(version).is_none() {
        return Err(DispatchError::Metadata(format!(
            "malformed version {version:?}: expected <major>.<minor>[.<patch>] numeric components"
        )));
    }
    pinned_seed_entry(biz, version).ok_or_else(|| {
        DispatchError::Metadata(format!(
            "no pinned dispatcher seed for {biz} version {version:?}"
        ))
    })
}

fn valid_seed_token(seed: &str) -> bool {
    !seed.is_empty() && seed.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Best-effort Starward candidates for `(biz, latest)`: the entry keyed by
/// `query_version(biz, latest)` (e.g. `OSRELWin7.3.0` — the *full* version,
/// unlike the per-minor pinned table) in the `dispatch` map. Bilibili
/// needs no special case: it shares the `CNRELWin` prefix, so it hits the
/// CN entry, and girpr's own per-biz host/template stay authoritative.
///
/// Every failure — transport, JSON shape, missing entry, invalid seed,
/// undecryptable key — degrades to `None` for that half with a warning:
/// this source is a fallback tier and must never fail the load on its own.
fn starward_candidates<F: BytesFetcher>(
    biz: Region,
    latest: &str,
    fetcher: &F,
) -> (Option<SeedCandidate>, Option<KeyCandidate>) {
    let key = query_version(biz, latest);
    let body = match fetcher.get(STARWARD_URL) {
        Ok(body) => body,
        Err(e) => {
            tracing::warn!(
                biz = %biz,
                version = %latest,
                error = %e,
                "Starward dispatch metadata fetch failed; continuing without it"
            );
            return (None, None);
        }
    };
    let value: Value = match serde_json::from_slice(&body) {
        Ok(value) => value,
        Err(e) => {
            tracing::warn!(
                biz = %biz,
                version = %latest,
                error = %e,
                "Starward dispatch metadata is not valid JSON; continuing without it"
            );
            return (None, None);
        }
    };
    let Some(entry) = value.get("dispatch").and_then(|d| d.get(&key)) else {
        tracing::warn!(
            biz = %biz,
            version = %latest,
            entry = %key,
            "no Starward dispatch entry for this biz/version; continuing without it"
        );
        return (None, None);
    };
    let seed = entry
        .get("dispatchSeed")
        .and_then(Value::as_str)
        .filter(|s| valid_seed_token(s))
        .map(str::to_owned);
    let seed_candidate = seed.as_ref().map(|seed| SeedCandidate {
        source: SOURCE_STARWARD,
        seed: seed.clone(),
    });
    if seed.is_none() {
        tracing::warn!(
            biz = %biz,
            version = %latest,
            entry = %key,
            "Starward dispatch entry has no usable dispatchSeed; continuing without it"
        );
    }
    let key_candidate = match (
        seed.as_deref(),
        entry.get("dispatcherKey").and_then(Value::as_str),
    ) {
        (Some(password), Some(pem)) => match rsa_key_from_encrypted_pkcs8_pem(pem, password) {
            Ok(key) => {
                let block_bytes = key.size();
                Some(KeyCandidate {
                    source: SOURCE_STARWARD,
                    key,
                    block_bytes,
                })
            }
            Err(e) => {
                tracing::warn!(
                    biz = %biz,
                    version = %latest,
                    entry = %key,
                    error = %e,
                    "Starward dispatcherKey did not decrypt with its dispatchSeed; \
                     continuing without it"
                );
                None
            }
        },
        _ => None,
    };
    (seed_candidate, key_candidate)
}

/// One piggyback seed, labelled with the source it came from. The seed
/// candidates for a query are ordered by source priority — pinned table,
/// then Collapse live, then Starward — and deduplicated by value (the
/// earliest source wins), so adding a future source is one more push
/// into the ordered list in `load_dispatch_keys_with_pin`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeedCandidate {
    pub source: &'static str,
    pub seed: String,
}

/// One piggyback dispatcher key, labelled with its source. Key candidates
/// are ordered Collapse first, then Starward, and deduplicated by key
/// fingerprint (both sources currently serve the same client key, so the
/// Starward entry normally collapses away and only matters when the
/// Collapse key is unusable). Deliberately no `Debug`: a derived impl
/// would print private key material into logs.
#[derive(Clone)]
pub struct KeyCandidate {
    pub source: &'static str,
    pub key: PrivateKey,
    pub block_bytes: usize,
}

impl KeyCandidate {
    /// Dedup identity: SHA-256 of the PKCS#1 DER encoding. Two candidates
    /// with the same fingerprint decrypt identically, so trying both
    /// would only repeat the same failed query.
    fn fingerprint(&self) -> String {
        match self.key.to_pkcs1_der() {
            Ok(der) => sha256_hex(der.as_bytes()),
            Err(_) => format!("unencodable-{}-{}", self.source, self.block_bytes),
        }
    }
}

/// Append `candidate` unless an equal seed is already present (earliest
/// source wins). Returns whether it was appended.
fn push_seed_candidate(candidates: &mut Vec<SeedCandidate>, candidate: SeedCandidate) -> bool {
    if candidates.iter().any(|c| c.seed == candidate.seed) {
        return false;
    }
    candidates.push(candidate);
    true
}

/// Append `candidate` unless an equal key fingerprint is already present.
/// Returns whether it was appended.
fn push_key_candidate(candidates: &mut Vec<KeyCandidate>, candidate: KeyCandidate) -> bool {
    let fingerprint = candidate.fingerprint();
    if candidates.iter().any(|c| c.fingerprint() == fingerprint) {
        return false;
    }
    candidates.push(candidate);
    true
}

/// The unwrapped per-biz key material plus the derived URL/channel values.
pub struct DispatcherKeys {
    pub biz: Region,
    pub host: &'static str,
    pub channel_prefix: &'static str,
    pub region_id: u8,
    pub template: String,
    /// First seed candidate (pinned shortcut when the compiled-in table
    /// has an entry, otherwise the live Collapse seed). Kept as a mirror
    /// of `seed_candidates[0]` for callers that only need the primary.
    pub seed: String,
    /// The `ProtoDispatchKey` unwrapped from the live Collapse preset,
    /// whatever the primary seed is.
    pub live_seed: String,
    /// Ordered, deduplicated seed candidates: pinned → Collapse →
    /// Starward. The query layer tries them in this order.
    pub seed_candidates: Vec<SeedCandidate>,
    /// First key candidate (the Collapse preset key when usable). Kept
    /// as a mirror of `key_candidates[0]`.
    pub key: PrivateKey,
    /// Block size matching [`DispatcherKeys::key`]; each key candidate
    /// carries its own for non-primary attempts.
    pub block_bytes: usize,
    /// Ordered, deduplicated key candidates: Collapse → Starward.
    pub key_candidates: Vec<KeyCandidate>,
    pub exe_stem: String,
}

fn as_u64(value: &Value, name: &str) -> Result<u64> {
    value
        .as_u64()
        .ok_or_else(|| DispatchError::Metadata(format!("{name} is not an integer")))
}

fn as_string(value: &Value, name: &str) -> Result<String> {
    value
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| DispatchError::Metadata(format!("{name} is not a string")))
}

/// Fetch and unwrap the master key, the stamp table and the per-biz preset.
pub fn load_dispatch_keys<F: BytesFetcher>(
    biz: Region,
    latest: &str,
    fetcher: &F,
) -> Result<DispatcherKeys> {
    load_dispatch_keys_with_pin(biz, latest, fetcher, true)
}

/// The injectable seam behind [`load_dispatch_keys`]. `pin` is always true in
/// the product path; offline tests with a synthetic master key pass `false`
/// and pin their own expected digest separately.
pub fn load_dispatch_keys_with_pin<F: BytesFetcher>(
    biz: Region,
    latest: &str,
    fetcher: &F,
    pin: bool,
) -> Result<DispatcherKeys> {
    let master_json = fetcher
        .get(MASTER_URL)
        .map_err(|e| DispatchError::Transport(format!("config_master.json: {e}")))?;
    let stamp_json = fetcher
        .get(STAMP_URL)
        .map_err(|e| DispatchError::Transport(format!("stamp.json: {e}")))?;
    let (master, master_block) = master_key_from_json(&master_json, pin)?;
    let config_file = config_file_from_stamp(&stamp_json, biz)?;
    let config_url = format!("{METADATA_BASE}/{config_file}");
    let config_json = fetcher
        .get(&config_url)
        .map_err(|e| DispatchError::Transport(format!("{config_file}: {e}")))?;
    let config: Value = serde_json::from_slice(&config_json)
        .map_err(|e| DispatchError::Metadata(format!("bad {config_file}: {e}")))?;

    let field = |name: &'static str| -> Result<Value> {
        let raw = config
            .get(name)
            .ok_or_else(|| DispatchError::Metadata(format!("{config_file} has no {name}")))?;
        unwrap_metadata_field(raw, &master, master_block)
    };

    let template = match config.get("GameDispatchURL") {
        Some(raw) => as_string(
            &unwrap_metadata_field(raw, &master, master_block)?,
            "GameDispatchURL",
        )?,
        None => template_for(biz).to_owned(),
    };
    let live_seed = as_string(&field("ProtoDispatchKey")?, "ProtoDispatchKey")?;
    // Ordered seed candidates: pinned shortcut, then the live Collapse
    // seed, then (below, when it can matter) Starward. A pinned entry
    // that disagrees with the live preset is logged and still tried
    // first (it may be a maintainer's manual override ahead of Collapse);
    // no entry at all (new game version, or a malformed version string)
    // logs and relies on Collapse, with Starward consulted on failure.
    // The dedup helpers keep the earliest source for each distinct value,
    // so a future source is one more `push_*_candidate` in priority order.
    let pinned_entry = pinned_seed_entry(biz, latest);
    let mut seed_candidates: Vec<SeedCandidate> = Vec::new();
    match pinned_entry {
        Some(pinned) => {
            if pinned != live_seed {
                tracing::warn!(
                    biz = %biz,
                    version = %latest,
                    pinned_seed = %pinned,
                    live_seed = %live_seed,
                    "pinned dispatcher seed differs from live Collapse seed; \
                     trying pinned first, then Collapse live, then Starward"
                );
            }
            push_seed_candidate(
                &mut seed_candidates,
                SeedCandidate {
                    source: SOURCE_PINNED,
                    seed: pinned.to_owned(),
                },
            );
        }
        None => {
            tracing::warn!(
                biz = %biz,
                version = %latest,
                live_seed = %live_seed,
                "no pinned dispatcher seed for this biz/version; \
                 using the live Collapse seed, with Starward as fallback"
            );
        }
    }
    push_seed_candidate(
        &mut seed_candidates,
        SeedCandidate {
            source: SOURCE_COLLAPSE,
            seed: live_seed.clone(),
        },
    );
    // Ordered key candidates: Collapse first (below), then Starward. A
    // Collapse key that is missing, unparseable, or declares an unexpected
    // block length is logged and skipped rather than fatal, so the
    // Starward key can still serve; only "no usable key anywhere" is an
    // error, reported after the Starward tier below.
    let mut key_candidates: Vec<KeyCandidate> = Vec::new();
    let mut collapse_key_error: Option<String> = None;
    let collapse_key: Result<(PrivateKey, usize)> = (|| {
        let declared = as_u64(&field("DispatcherKeyBitLength")?, "DispatcherKeyBitLength")?;
        let block_bytes = usize::try_from(declared)
            .map_err(|_| DispatchError::Metadata("DispatcherKeyBitLength does not fit".into()))?;
        if block_bytes != 256 {
            return Err(DispatchError::Metadata(format!(
                "dispatcher block length {block_bytes} != 256"
            )));
        }
        let key_xml = as_string(&field("DispatcherKey")?, "DispatcherKey")?;
        Ok((rsa_key_from_xml(&key_xml)?, block_bytes))
    })();
    match collapse_key {
        Ok((key, block_bytes)) => {
            push_key_candidate(
                &mut key_candidates,
                KeyCandidate {
                    source: SOURCE_COLLAPSE,
                    key,
                    block_bytes,
                },
            );
        }
        Err(e) => {
            tracing::warn!(
                biz = %biz,
                version = %latest,
                error = %e,
                "Collapse dispatcher key is unusable; Starward key will be tried"
            );
            collapse_key_error = Some(e.to_string());
        }
    }
    // Starward tier: fetched only when it can matter — no pinned entry,
    // a pinned/live disagreement, or no usable Collapse key — so the
    // happy path (pinned == live, Collapse key fine) never pays for the
    // ~760 KiB cutscene file. Best-effort inside `starward_candidates`:
    // any failure there simply leaves the earlier tiers in place.
    let needs_starward = pinned_entry.is_none()
        || pinned_entry != Some(live_seed.as_str())
        || key_candidates.is_empty();
    if needs_starward {
        let (starward_seed, starward_key) = starward_candidates(biz, latest, fetcher);
        if let Some(candidate) = starward_seed {
            push_seed_candidate(&mut seed_candidates, candidate);
        }
        if let Some(candidate) = starward_key {
            push_key_candidate(&mut key_candidates, candidate);
        }
    }
    if key_candidates.is_empty() {
        return Err(DispatchError::Metadata(format!(
            "no usable dispatcher key from Collapse or Starward for {biz} version \
             {latest:?}: {}",
            collapse_key_error.unwrap_or_else(|| "no key candidate".to_owned())
        )));
    }
    // Both lists are non-empty here by construction (the Collapse seed is
    // always pushed; the key list was just checked), but mirror through
    // `get` + a metadata error rather than panicking if that ever changes.
    let (Some(first_seed), Some(first_key)) = (seed_candidates.first(), key_candidates.first())
    else {
        return Err(DispatchError::Metadata(format!(
            "no dispatcher seed/key candidate for {biz} version {latest:?}"
        )));
    };
    let seed = first_seed.seed.clone();
    let key = first_key.key.clone();
    let block_bytes = first_key.block_bytes;
    let channel = as_u64(&field("ChannelID")?, "ChannelID")?;
    let sub_channel = as_u64(&field("SubChannelID")?, "SubChannelID")?;
    if channel != u64::from(channel_id(biz)) || sub_channel != u64::from(sub_channel_id(biz)) {
        return Err(DispatchError::Metadata(format!(
            "{config_file} channel tuple ({channel}, {sub_channel}) != ({}, {}) for {biz}",
            channel_id(biz),
            sub_channel_id(biz)
        )));
    }
    let exe = as_string(&field("GameExecutableName")?, "GameExecutableName")?;
    let exe_stem = exe
        .strip_suffix(".exe")
        .or_else(|| exe.strip_suffix(".EXE"))
        .unwrap_or(&exe)
        .to_owned();
    // A name that is only the extension (or empty) has no stem to derive a
    // `<stem>_Data` directory from; fail here rather than mirror manifests
    // under a nameless directory.
    if exe_stem.is_empty() {
        return Err(DispatchError::Metadata(format!(
            "GameExecutableName {exe:?} has no executable stem"
        )));
    }
    Ok(DispatcherKeys {
        biz,
        host: dispatch_host(biz),
        channel_prefix: channel_prefix(biz),
        region_id: region_id(biz),
        template,
        seed,
        live_seed,
        seed_candidates,
        key,
        block_bytes,
        key_candidates,
        exe_stem,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magic_header_is_32_little_endian_bytes() {
        let mut raw = vec![0u8; HEADER_LEN + 3];
        raw[0..8].copy_from_slice(&MAGIC_SIGNATURE.to_le_bytes());
        raw[8..16].copy_from_slice(&0x101i64.to_le_bytes());
        raw[16..24].copy_from_slice(&3i64.to_le_bytes());
        raw[24..32].copy_from_slice(&7i64.to_le_bytes());
        raw[32..].copy_from_slice(b"abc");
        let blob = parse_magic_blob(&raw).unwrap();
        assert_eq!(blob.flags, 0x101);
        assert_eq!((blob.compression, blob.encryption), (1, 1));
        assert_eq!((blob.compressed_size, blob.decompressed_size), (3, 7));
        assert_eq!(blob.payload, b"abc");
        let mut bad = raw.clone();
        bad[0] ^= 1;
        assert!(parse_magic_blob(&bad).is_err());
        assert!(parse_magic_blob(&raw[..HEADER_LEN - 1]).is_err());
    }

    #[test]
    fn pinned_seed_table_skips_comments_and_malformed_lines_first_duplicate_wins() {
        let text = "\
# a comment line

hk4e_global 7.2 firstseed
hk4e_global 7.2.0 secondseed
hk4e_cn 7.2 cnseed
not_a_region 7.2 badbiz
hk4e_global notaversion badversion
hk4e_global 7.3
hk4e_global 7.4 seed6 extra-field
hk4e_bilibili 7.2 biliseed
";
        assert_eq!(
            parse_pinned_seed_table(text),
            vec![
                (Region::Hk4eGlobal, (7, 2), "firstseed"),
                (Region::Hk4eCn, (7, 2), "cnseed"),
                (Region::Hk4eBilibili, (7, 2), "biliseed"),
            ]
        );
        // The shipped table must parse cleanly: every data line is an entry.
        let data_lines = PINNED_SEEDS_TEXT
            .lines()
            .filter(|line| {
                let line = line.trim();
                !line.is_empty() && !line.starts_with('#')
            })
            .count();
        assert_eq!(
            parse_pinned_seed_table(PINNED_SEEDS_TEXT).len(),
            data_lines,
            "every line of pinned_seeds.txt must parse: {PINNED_SEEDS_TEXT}"
        );
    }
}
