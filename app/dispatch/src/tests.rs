//! Offline tests: recorded live summaries plus the synthetic fixture set.
//!
//! No test opens a socket. The few RSA keys here are either the committed
//! test-only `test_key.pem` or a synthetic 1024-bit master generated once and
//! pasted as DER; no production key or ciphertext is in this crate.

use crate::crypto::decode_base64;
use crate::dispatch::{BytesFetcher, DispatchQuery, check_minor_version, check_response_codename};
use crate::metadata::{
    MAGIC_SIGNATURE, MASTER_KEY_BLOB_LEN, MASTER_KEY_BLOB_SHA256, MAX_DECOMPRESSED_METADATA_BYTES,
    config_file_from_stamp, load_dispatch_keys, load_dispatch_keys_with_pin, master_key_from_json,
    pinned_seed, rsa_key_from_xml, unwrap_magic_blob,
};
use crate::proto::{WireValue, parse_descriptor, parse_dispatch_protobuf, walk_fields};
use crate::url::{
    DEFAULT_URL_TEMPLATES, build_dispatcher_url, channel_prefix, dispatch_host, query_version,
    region_id, template_for, validate_dispatcher_url,
};
use crate::{DispatchError, ManifestKind, PrefetchingFetcher};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use girpr_digest::{decode_hex, md5_hex, sha256_hex};
use girpr_model::Region;
use prost::Message as _;
use rsa::{
    PrivateKey, PublicKey, pkcs1::DecodeRsaPrivateKey, pkcs1::EncodeRsaPrivateKey,
    pkcs1v15::Pkcs1v15Encrypt, pkcs8::EncodePublicKey, traits::PublicKeyParts,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::Write;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const SAMPLES: &str = "../../../tests/fixtures/persistent_inputs/samples/";
const FIXTURES: &str = "../../../tests/fixtures/persistent_inputs/samples/fixtures/";

const METADATA_SUMMARY: &str =
    include_str!("../../../tests/fixtures/persistent_inputs/samples/metadata_summary.json");
const GLOBAL_SUMMARY: &str =
    include_str!("../../../tests/fixtures/persistent_inputs/samples/dispatch_summary.json");
const CN_SUMMARY: &str =
    include_str!("../../../tests/fixtures/persistent_inputs/samples/hk4e_cn.dispatch_summary.json");
const BILI_SUMMARY: &str = include_str!(
    "../../../tests/fixtures/persistent_inputs/samples/hk4e_bilibili.dispatch_summary.json"
);
const FIELD_DUMP: &str =
    include_str!("../../../tests/fixtures/persistent_inputs/samples/dispatch_fields.txt");
const FIXTURE_DOC: &str =
    include_str!("../../../tests/fixtures/persistent_inputs/samples/fixtures/fixtures.json");
const TEST_KEY_PEM: &str =
    include_str!("../../../tests/fixtures/persistent_inputs/samples/fixtures/test_key.pem");
const TEST_KEY_XML: &str = include_str!("test_key.xml");
/// The fixture dispatcher key re-encrypted Starward-style (PBES2 /
/// PBKDF2-HMAC-SHA256 / AES-256-CBC, password `aaaabbbbccccdddd`) so the
/// Starward candidate tests run fully offline on a tiny hand-rolled JSON.
const STARWARD_TEST_KEY_PEM: &str = include_str!("test_key_starward.pem");
const STARWARD_FIXTURE_PASSWORD: &str = "aaaabbbbccccdddd";
const DISPATCH_RESPONSE: &str = include_str!(
    "../../../tests/fixtures/persistent_inputs/samples/fixtures/dispatch_response.json"
);
const RES_NDJSON: &str =
    include_str!("../../../tests/fixtures/persistent_inputs/samples/fixtures/res.ndjson");
const DATA_NDJSON: &str =
    include_str!("../../../tests/fixtures/persistent_inputs/samples/fixtures/data.ndjson");
const SILENCE_NDJSON: &str =
    include_str!("../../../tests/fixtures/persistent_inputs/samples/fixtures/silence.ndjson");

// Synthetic RSA-1024 PKCS#1 DER master key (test only), generated once. It is
// not in the release repo and is never used outside these tests.
const SYNTHETIC_MASTER_DER_HEX: &str = "3082025d02010002818100eabdc5013a54eeac1753ebc7ff278343a265b940eb4f91239805f117eb14a266e73ae6512e23da9598d34183cc09ff72d78b1421d6f38a82c78699e24576cdecb28b9f5be384a19135ce94ab5745fdd3326a0616c3b1a34029931d396a7da4083afe9d27eaaaa65e6e935099b4729554958e6e7420247e173a05326f65eb9e1702030100010281800e8e2f9d2260839fba522c86e07c7fd510e24d427b5b339369227ac8b230d541820332d9d0ca4dbf5deddab6044ff6caaee3d0520fa4f07c0ee2947325715089940ac838975407418315a3b35668c6bdfe4fe2d7a5a237adb55801018c407dd796b9856ff085b3140d5f6491db2922e56d6f2afd7e865a84ac0413c753fdd795024100edc9c57aecec0c3a41e6ccf4e6a0c6e01de704a54bc497fa389f32a3a5c81c58240b55710525fdb467e33fcdaef397a77affa97db37277a6b774e3d24058a025024100fcb8424dccb8894c65f3962fa055431f56972132a4ae5c89945728886596791620ab8ab38dd1638dae4002b5322137758849280a3e0feb4c82f1e3b204fce28b024100eaca8b72f8538f334af521354430468eef17b80f9b03d068a2d616c35da37cd14f2dddbcce2f9816356a3f0ad20ff693c9b07de3ff772c4bf2e3b93c568aebfd024100c63f796bf4a3f2b8e6e56e34904f32679c12d46d18f8db08e64075408288c7164faca212f6b682a53b43659c64e5dfcea889d30a2de3690f4d4d99f425ab87bf02406fca8228f6028547f570b1e71a53820cf61dec3aa01e1ca4d158ec259a808046fcc184e74c04345851754c162d8d92354f380703724b2a748cdb30c98dbd1bda";

struct MemoryFetcher(HashMap<String, Vec<u8>>);

impl BytesFetcher for MemoryFetcher {
    fn get(&self, url: &str) -> crate::Result<Vec<u8>> {
        self.0
            .get(url)
            .cloned()
            .ok_or_else(|| DispatchError::Transport(format!("unexpected URL {url:?}")))
    }
}

fn compress(data: &[u8]) -> Vec<u8> {
    let mut writer = brotli::CompressorWriter::new(Vec::new(), 4096, 5, 22);
    writer.write_all(data).expect("compress");
    writer.into_inner()
}

fn magic_sized(
    flags: i64,
    payload: Vec<u8>,
    compressed_size: usize,
    decompressed_size: usize,
) -> Vec<u8> {
    let mut raw = Vec::with_capacity(32 + payload.len());
    raw.extend_from_slice(&MAGIC_SIGNATURE.to_le_bytes());
    raw.extend_from_slice(&flags.to_le_bytes());
    raw.extend_from_slice(&(compressed_size as i64).to_le_bytes());
    raw.extend_from_slice(&(decompressed_size as i64).to_le_bytes());
    raw.extend_from_slice(&payload);
    raw
}

fn magic(flags: i64, payload: Vec<u8>, decompressed_size: usize) -> Vec<u8> {
    let compressed_size = payload.len();
    magic_sized(flags, payload, compressed_size, decompressed_size)
}

/// flags 0x1: Brotli only. Returns the encoded base64 metadata field.
fn wrap_plain(text: &[u8]) -> String {
    let compressed = compress(text);
    STANDARD.encode(magic(1, compressed, text.len()))
}

/// flags 0x101: Brotli + RSA in 128-byte master-key blocks.
fn wrap_encrypted(text: &[u8], master: &PrivateKey, block: usize) -> String {
    let compressed = compress(text);
    let mut ciphertext = Vec::new();
    for chunk in compressed.chunks(block - 11) {
        ciphertext.extend(
            master
                .to_public_key()
                .encrypt(&mut rand::rng(), Pkcs1v15Encrypt, chunk)
                .expect("master encrypt"),
        );
    }
    // Collapse's header records the *compressed* (post-RSA) size, not the
    // ciphertext size: unwrap_magic checks it after decryption.
    STANDARD.encode(magic_sized(0x101, ciphertext, compressed.len(), text.len()))
}

fn synthetic_master() -> PrivateKey {
    PrivateKey::from_pkcs1_der(&decode_hex(SYNTHETIC_MASTER_DER_HEX).expect("hex")).expect("key")
}

fn stamp_json() -> Vec<u8> {
    serde_json::to_vec(&json!([
        {"GameName":"Genshin Impact","GameRegion":"Global","MetadataType":"PresetConfigV2","MetadataPath":"config_GIGlb.json"},
        {"GameName":"Genshin Impact","GameRegion":"Mainland China","MetadataType":"PresetConfigV2","MetadataPath":"config_GICN.json"},
        {"GameName":"Genshin Impact","GameRegion":"Bilibili","MetadataType":"PresetConfigV2","MetadataPath":"config_GICNBilibili.json"},
    ]))
    .expect("stamp")
}

fn master_json(master: &PrivateKey) -> Vec<u8> {
    let der = master.to_pkcs1_der().expect("der").as_bytes().to_vec();
    let blob = magic(1, compress(&der), der.len());
    serde_json::to_vec(&json!({"Key": STANDARD.encode(&blob), "BitSize": 128}))
        .expect("master json")
}

/// Per-biz config with the test dispatcher key and a live-shaped seed.
fn config_json(biz: Region, master: &PrivateKey) -> Vec<u8> {
    let exe = match biz {
        Region::Hk4eGlobal => "GenshinImpact.exe",
        Region::Hk4eCn | Region::Hk4eBilibili => "YuanShen.exe",
    };
    config_json_with_exe(biz, master, exe)
}

/// [`config_json`] with a caller-chosen executable name, for pinning how a
/// degenerate name is refused before any stem is derived from it.
fn config_json_with_exe(biz: Region, master: &PrivateKey, exe: &str) -> Vec<u8> {
    let seed = match biz {
        Region::Hk4eGlobal => "018bc9560abc707f",
        Region::Hk4eCn | Region::Hk4eBilibili => "e17f04ce947d859a",
    };
    config_json_full(biz, master, exe, seed)
}

/// [`config_json`] with a caller-chosen live `ProtoDispatchKey`, for the
/// pinned-shortcut/live-fallback cases where the preset seed deliberately
/// disagrees with (or has no) pinned entry.
fn config_json_with_seed(biz: Region, master: &PrivateKey, seed: &str) -> Vec<u8> {
    let exe = match biz {
        Region::Hk4eGlobal => "GenshinImpact.exe",
        Region::Hk4eCn | Region::Hk4eBilibili => "YuanShen.exe",
    };
    config_json_full(biz, master, exe, seed)
}

/// [`config_json`] with a caller-chosen live seed and dispatcher key XML,
/// for the case where the Collapse key itself is unusable and the
/// Starward key tier must serve.
fn config_json_with_key(biz: Region, master: &PrivateKey, seed: &str, key_xml: &str) -> Vec<u8> {
    let exe = match biz {
        Region::Hk4eGlobal => "GenshinImpact.exe",
        Region::Hk4eCn | Region::Hk4eBilibili => "YuanShen.exe",
    };
    config_json_full_key(biz, master, exe, seed, key_xml)
}

fn config_json_full(biz: Region, master: &PrivateKey, exe: &str, seed: &str) -> Vec<u8> {
    config_json_full_key(biz, master, exe, seed, TEST_KEY_XML)
}

fn config_json_full_key(
    biz: Region,
    master: &PrivateKey,
    exe: &str,
    seed: &str,
    key_xml: &str,
) -> Vec<u8> {
    let (profile, template, channel, sub_channel) = match biz {
        Region::Hk4eGlobal => ("GIGlb", template_for(Region::Hk4eGlobal), 1u64, 0u64),
        Region::Hk4eCn => ("GICN", template_for(Region::Hk4eCn), 1, 1),
        Region::Hk4eBilibili => ("GICNBilibili", template_for(Region::Hk4eBilibili), 14, 0),
    };
    serde_json::to_vec(&json!({
        "ProfileName": profile,
        "GameDispatchURL": wrap_plain(template.as_bytes()),
        "ProtoDispatchKey": wrap_plain(seed.as_bytes()),
        "DispatcherKeyBitLength": 256,
        "DispatcherKey": wrap_encrypted(key_xml.as_bytes(), master, 128),
        "ChannelID": channel,
        "SubChannelID": sub_channel,
        "GameExecutableName": exe,
    }))
    .expect("config json")
}

fn fixture_key() -> PrivateKey {
    PrivateKey::from_pkcs1_pem(TEST_KEY_PEM).expect("test key")
}

fn encrypted_envelope(plaintext: &[u8]) -> Vec<u8> {
    let public: PublicKey = fixture_key().to_public_key();
    let mut ciphertext = Vec::new();
    for chunk in plaintext.chunks(245) {
        ciphertext.extend(
            public
                .encrypt(&mut rand::rng(), Pkcs1v15Encrypt, chunk)
                .expect("encrypt"),
        );
    }
    let content = STANDARD.encode(ciphertext);
    let sign = STANDARD.encode([0u8; 256]);
    format!("{{\"content\":\"{content}\",\"sign\":\"{sign}\"}}").into_bytes()
}

/// The descriptor embedded in the protobuf describes the whole NDJSON body.
fn descriptor_line(remote_name: &str, body: &str) -> String {
    format!(
        "{{\"remoteName\":\"{remote_name}\",\"md5\":\"{}\",\"fileSize\":{}}}",
        md5_hex(body.as_bytes()),
        body.len()
    )
}

fn synthetic_protobuf() -> Vec<u8> {
    synthetic_protobuf_custom(
        "https://mock.girpr.test/client_game_res/test",
        "https://mock.girpr.test/client_design_data/test",
        "aabbccddeeff",
        "112233445566",
        "ffeeddccbbaa",
        "res_versions_external",
        "data_versions",
        "silence_data_versions",
    )
}

/// [`synthetic_protobuf`] with caller-chosen CDN bases, revision hashes and
/// descriptor remote names, for pinning how hostile values are refused.
#[allow(clippy::too_many_arguments)]
fn synthetic_protobuf_custom(
    res_base: &str,
    data_base: &str,
    res_hash: &str,
    data_hash: &str,
    silence_hash: &str,
    res_remote: &str,
    data_remote: &str,
    silence_remote: &str,
) -> Vec<u8> {
    let res = crate::RepoResVersionProperties {
        res_revision: 99_000_001,
        res_descriptor: descriptor_line(res_remote, RES_NDJSON),
        res_hash: res_hash.into(),
        version: "7.2_live".into(),
    };
    let props = crate::GatewayProperties {
        // Live global responses carry both 22101 and 22102 in this field; it is
        // ServerProtoPort, not a channel assertion. Exercise the 22102 case.
        server_proto_port: 22_102,
        server_name: "TEST".into(),
        repo_res_version_url: res_base.into(),
        repo_design_data_url: data_base.into(),
        game_version: "7.2_live".into(),
        data_revision: 99_000_002,
        silence_revision: 99_000_003,
        data_descriptor: descriptor_line(data_remote, DATA_NDJSON),
        silence_descriptor: descriptor_line(silence_remote, SILENCE_NDJSON),
        res_version_properties: Some(res),
        data_hash: data_hash.into(),
        silence_hash: silence_hash.into(),
        codename: "hk4e_global".into(),
    };
    crate::proto::DispatchResponse {
        properties: Some(props),
    }
    .encode_to_vec()
}

#[test]
fn recorded_summaries_pin_the_master_blob_and_all_three_urls() {
    let metadata: Value = serde_json::from_str(METADATA_SUMMARY).expect("metadata summary");
    assert_eq!(
        metadata["master"]["master_key_blob_sha256"].as_str(),
        Some(MASTER_KEY_BLOB_SHA256)
    );
    assert_eq!(
        metadata["master"]["master_key_blob_len"].as_u64(),
        Some(MASTER_KEY_BLOB_LEN as u64)
    );

    for (biz, config_file, summary, seed, region, prefix, host) in [
        (
            Region::Hk4eGlobal,
            "config_GIGlb.json",
            GLOBAL_SUMMARY,
            "018bc9560abc707f",
            0,
            "OSRELWin",
            "osusadispatch",
        ),
        (
            Region::Hk4eCn,
            "config_GICN.json",
            CN_SUMMARY,
            "e17f04ce947d859a",
            4,
            "CNRELWin",
            "cngfdispatch",
        ),
        (
            Region::Hk4eBilibili,
            "config_GICNBilibili.json",
            BILI_SUMMARY,
            "e17f04ce947d859a",
            5,
            "CNRELWin",
            "cnqddispatch",
        ),
    ] {
        let recorded: Value = serde_json::from_str(summary).expect("dispatch summary");
        let per_biz = &metadata["biz"][biz.as_str()];
        assert_eq!(per_biz["config_file"].as_str(), Some(config_file));
        assert_eq!(per_biz["region_id"].as_u64(), Some(region));
        let template = per_biz["fields"]["GameDispatchURL"]
            .as_str()
            .expect("template");
        assert_eq!(template, template_for(biz));
        assert_eq!(per_biz["fields"]["ProtoDispatchKey"].as_str(), Some(seed));
        assert_eq!(pinned_seed(biz, "7.2.0").expect("seed"), seed);
        assert_eq!(region_id(biz), region as u8);
        assert_eq!(channel_prefix(biz), prefix);
        assert_eq!(dispatch_host(biz), host);
        let query = query_version(biz, "7.2.0");
        assert_eq!(query, format!("{prefix}7.2.0"));
        let url = build_dispatcher_url(template, host, &query, seed).expect("url");
        assert_eq!(url, recorded["used"]["url"].as_str().expect("recorded url"));
        validate_dispatcher_url(&url, biz, &query, seed).expect("query parameters");
        assert_eq!(recorded["used"]["seed"].as_str(), Some(seed));
        assert_eq!(recorded["used"]["channel"].as_str(), Some(prefix));
        assert_eq!(
            recorded["values"]["game_version_from_props"].as_str(),
            Some("7.2_live")
        );
        assert_eq!(
            recorded["values"]["res_revision"].as_u64(),
            Some(49_530_578)
        );
        assert_eq!(recorded["values"]["res_hash"].as_str(), Some("62f1ec6cdb"));
        assert_eq!(
            recorded["derived_urls"]["client_game_res_url"].as_str(),
            Some(format!("https://autopatch{}.yuanshen.com/client_game_res/7.2_live/output_49530578_62f1ec6cdb/client", if biz == Region::Hk4eGlobal { "hk" } else { "cn" }).as_str())
        );
    }
}

#[test]
fn dispatcher_url_forces_the_selected_host_and_discards_authority_extras() {
    // A changed metadata blob can pin any authority it likes; the query must
    // still go to the selected host, with no port and no user info.
    let template = "https://user:pw@evil.example:9443/query_cur_region?version={1}&lang=1&platform=3&binary=1&time=260&channel_id=1&sub_channel_id=1&account_type=1&dispatchSeed={2}&key_id=5";
    let url =
        build_dispatcher_url(template, "osusadispatch", "OSRELWin7.2.0", "seed").expect("url");
    assert_eq!(
        url,
        "https://osusadispatch.yuanshen.com/query_cur_region?version=OSRELWin7.2.0&lang=1&platform=3&binary=1&time=260&channel_id=1&sub_channel_id=1&account_type=1&dispatchSeed=seed&key_id=5"
    );
    assert!(!url.contains('@'), "user info must not survive: {url}");
    validate_dispatcher_url(&url, Region::Hk4eGlobal, "OSRELWin7.2.0", "seed")
        .expect("query parameters");
}

#[test]
fn substituted_values_cannot_steal_placeholders_or_inject_parameters() {
    let template = template_for(Region::Hk4eGlobal);

    // A version carrying a later placeholder must not consume the seed that
    // follows it: the seed stays in `dispatchSeed` and the braces are data.
    let url = build_dispatcher_url(template, "osusadispatch", "X{2}Y", "SEEDVAL").expect("url");
    assert_eq!(
        url,
        "https://osusadispatch.yuanshen.com/query_cur_region?version=X%7B2%7DY&lang=1&platform=3&binary=1&time=260&channel_id=1&sub_channel_id=1&account_type=1&dispatchSeed=SEEDVAL&key_id=5"
    );

    // A server-supplied version tag carrying `&key_id=99` is one encoded
    // `version` value, not a second `key_id` alongside the template's own.
    let version = query_version(Region::Hk4eGlobal, "7.2.0&key_id=99");
    let url =
        build_dispatcher_url(template, "osusadispatch", &version, "018bc9560abc707f").expect("url");
    assert_eq!(url.matches("key_id=").count(), 1, "{url}");
    assert!(
        url.contains("version=OSRELWin7.2.0%26key_id%3D99&"),
        "{url}"
    );
    assert!(url.ends_with("&key_id=5"), "{url}");

    // The seed is encoded the same way: delimiters and braces in it cannot
    // add parameters, open a fragment, or re-open the version placeholder.
    let url = build_dispatcher_url(
        template,
        "osusadispatch",
        "OSRELWin7.2.0",
        "a&key_id=99#{1}",
    )
    .expect("url");
    assert_eq!(url.matches("key_id=").count(), 1, "{url}");
    assert!(
        url.contains("dispatchSeed=a%26key_id%3D99%23%7B1%7D&"),
        "{url}"
    );
    assert!(!url.contains('#'), "{url}");

    // A host carrying a placeholder or a path delimiter is not a host at
    // all; it must not be spliced into the authority in the first place.
    assert!(build_dispatcher_url(template, "h{1}h", "OSRELWin7.2.0", "seed").is_err());
    assert!(build_dispatcher_url(template, "osusa/../../evil", "v", "s").is_err());

    // Only the three placeholders may carry braces in a template: a doubled
    // brace is not a sneaky spelling of `{1}`, and a repeated placeholder
    // still fails the count check.
    let doubled = template.replace("version={1}", "version={{1}}");
    assert!(build_dispatcher_url(&doubled, "osusadispatch", "v", "s").is_err());
    let repeated = template.replace("dispatchSeed={2}", "dispatchSeed={2}&again={2}");
    assert!(build_dispatcher_url(&repeated, "osusadispatch", "v", "s").is_err());
}

#[test]
fn validate_dispatcher_url_accepts_only_the_expected_request() {
    let good = "https://osusadispatch.yuanshen.com/query_cur_region?version=OSRELWin7.2.0&lang=1&platform=3&binary=1&time=260&channel_id=1&sub_channel_id=1&account_type=1&dispatchSeed=018bc9560abc707f&key_id=5";
    let version = "OSRELWin7.2.0";
    let seed = "018bc9560abc707f";
    validate_dispatcher_url(good, Region::Hk4eGlobal, version, seed).expect("the recorded URL");

    let cases: Vec<(&str, String)> = vec![
        ("duplicate key_id", format!("{good}&key_id=5")),
        ("duplicate lang, wrong value", format!("{good}&lang=9")),
        (
            "duplicate version, wrong value",
            format!("{good}&version=OSRELWin9.9.9"),
        ),
        ("extra parameter", format!("{good}&evil=1")),
        ("wrong version", good.replace(version, "OSRELWin9.9.9")),
        ("wrong seed", good.replace(seed, "deadbeefdeadbeef")),
        (
            "empty version",
            good.replace("version=OSRELWin7.2.0", "version="),
        ),
        (
            "missing version",
            good.replace("version=OSRELWin7.2.0&", ""),
        ),
        (
            "missing seed",
            good.replace("&dispatchSeed=018bc9560abc707f", ""),
        ),
        ("missing key_id", good.replace("&key_id=5", "")),
        ("wrong lang", good.replace("&lang=1&", "&lang=9&")),
        ("wrong key_id", good.replace("&key_id=5", "&key_id=9")),
        (
            "wrong channel",
            good.replace("&channel_id=1&", "&channel_id=9&"),
        ),
        ("http scheme", good.replace("https://", "http://")),
        (
            "wrong path",
            good.replace("/query_cur_region", "/evil_path"),
        ),
        (
            "version moved to fragment",
            good.replace("version=OSRELWin7.2.0&", "")
                .replace("&key_id=5", "&key_id=5#version=OSRELWin7.2.0"),
        ),
        ("trailing fragment", format!("{good}#frag")),
        (
            "wrong host",
            good.replace("osusadispatch.yuanshen.com", "evil.example"),
        ),
        (
            "explicit port",
            good.replace(".yuanshen.com/", ".yuanshen.com:8443/"),
        ),
        ("user info", good.replace("https://", "https://user:pw@")),
        ("empty user info", good.replace("https://", "https://@")),
        (
            "explicit default port",
            good.replace(".yuanshen.com/", ".yuanshen.com:443/"),
        ),
    ];
    for (name, url) in cases {
        let err = validate_dispatcher_url(&url, Region::Hk4eGlobal, version, seed).expect_err(name);
        assert!(
            matches!(err, DispatchError::Metadata(_)),
            "{name} must be a metadata failure: {err:?}"
        );
    }

    // The right URL under the wrong expectations is still the wrong request:
    // a different region, a different version, or a different seed.
    assert!(validate_dispatcher_url(good, Region::Hk4eCn, version, seed).is_err());
    assert!(validate_dispatcher_url(good, Region::Hk4eGlobal, "OSRELWin9.9.9", seed).is_err());
    assert!(
        validate_dispatcher_url(good, Region::Hk4eGlobal, version, "deadbeefdeadbeef").is_err()
    );
    assert!(validate_dispatcher_url(good, Region::Hk4eGlobal, "", seed).is_err());
    assert!(validate_dispatcher_url(good, Region::Hk4eGlobal, version, "").is_err());
}

#[test]
fn a_changed_template_is_a_loud_error_after_building() {
    let template = template_for(Region::Hk4eGlobal);
    let version = "OSRELWin7.2.0";
    let seed = "018bc9560abc707f";
    let changed: Vec<(&str, String)> = vec![
        ("changed lang", template.replace("&lang=1&", "&lang=9&")),
        ("changed key_id", template.replace("&key_id=5", "&key_id=9")),
        (
            "changed path",
            template.replace("/query_cur_region", "/other_region"),
        ),
        ("http scheme", template.replace("https://", "http://")),
        ("extra parameter", format!("{template}&admin=1")),
        ("duplicated parameter", format!("{template}&key_id=5")),
        ("dropped parameter", template.replace("&key_id=5", "")),
        (
            "version in fragment",
            format!("{}#version={{1}}", template.replace("version={1}&", "")),
        ),
    ];
    for (name, changed_template) in changed {
        let url = build_dispatcher_url(&changed_template, "osusadispatch", version, seed)
            .expect("the changed template still expands");
        assert!(
            validate_dispatcher_url(&url, Region::Hk4eGlobal, version, seed).is_err(),
            "{name} must fail validation: {url}"
        );
    }
}

#[test]
fn synthetic_metadata_blob_unwraps_and_the_production_pin_is_loud() {
    let master = synthetic_master();
    let master_bytes = master_json(&master);
    let (unwrapped, block) = master_key_from_json(&master_bytes, false).expect("master");
    assert_eq!(block, 128);
    assert_eq!(unwrapped.size(), 128);
    // The committed pin belongs to the live blob, not this test key.
    assert!(master_key_from_json(&master_bytes, true).is_err());

    assert!(master_key_from_json(
        &serde_json::to_vec(&json!({
            "Key": STANDARD.encode(magic(1, vec![0u8; MASTER_KEY_BLOB_LEN], MASTER_KEY_BLOB_LEN)),
            "BitSize": 128,
        }))
        .expect("wrong master"),
        true,
    )
    .is_err());

    // Header checks: signature, both sizes, and encryption needs a key.
    let mut wrong_size = magic(1, compress(b"payload"), b"payload".len() + 1);
    wrong_size[16..24].copy_from_slice(&(compress(b"payload").len() as i64).to_le_bytes());
    assert!(unwrap_magic_blob(&wrong_size, None, 0).is_err());
    assert!(unwrap_magic_blob(&magic(0x101, vec![0u8; 128], 10), None, 128).is_err());

    let stamp = stamp_json();
    for (biz, file) in [
        (Region::Hk4eGlobal, "config_GIGlb.json"),
        (Region::Hk4eCn, "config_GICN.json"),
        (Region::Hk4eBilibili, "config_GICNBilibili.json"),
    ] {
        assert_eq!(
            config_file_from_stamp(&stamp, biz).expect("config file"),
            file
        );
    }

    let config = config_json(Region::Hk4eGlobal, &master);
    let mut urls = HashMap::new();
    urls.insert(crate::metadata::MASTER_URL.to_owned(), master_bytes.clone());
    urls.insert(crate::metadata::STAMP_URL.to_owned(), stamp);
    urls.insert(
        format!("{}/config_GIGlb.json", crate::metadata::METADATA_BASE),
        config,
    );
    let fetcher = MemoryFetcher(urls);
    let keys = load_dispatch_keys_with_pin(Region::Hk4eGlobal, "7.2.0", &fetcher, false)
        .expect("unwrapped keys");
    assert_eq!(keys.host, "osusadispatch");
    assert_eq!(keys.channel_prefix, "OSRELWin");
    assert_eq!(keys.region_id, 0);
    assert_eq!(keys.seed, "018bc9560abc707f");
    assert_eq!(keys.live_seed, "018bc9560abc707f");
    assert_eq!(keys.block_bytes, 256);
    assert_eq!(keys.key.size(), 256);
    assert_eq!(keys.exe_stem, "GenshinImpact");
    assert_eq!(keys.template, template_for(Region::Hk4eGlobal));
    // The pinned product path refuses the synthetic key blob.
    assert!(load_dispatch_keys(Region::Hk4eGlobal, "7.2.0", &fetcher).is_err());
}

#[test]
fn oversized_decompressed_claim_is_rejected_without_allocating_it() {
    // The largest claim the i64 header field can carry, over a tiny payload.
    // It must come back as an ordinary error before the claim sizes any
    // allocation, never as a capacity panic or an allocation abort.
    let claimed = magic(1, compress(b"payload"), i64::MAX as usize);
    let err = unwrap_magic_blob(&claimed, None, 0).expect_err("oversized claim");
    assert!(matches!(err, DispatchError::Metadata(_)), "{err:?}");

    // A claim just over the ceiling is rejected the same way.
    let over = magic(1, compress(b"payload"), MAX_DECOMPRESSED_METADATA_BYTES + 1);
    assert!(unwrap_magic_blob(&over, None, 0).is_err());
}

#[test]
fn decompression_past_the_ceiling_is_rejected_while_streaming() {
    // A small compressed stream that expands past the ceiling: a bomb ratio
    // is rejected while streaming, whatever the header claims.
    let expanded = vec![b'a'; MAX_DECOMPRESSED_METADATA_BYTES + 1];
    let compressed = compress(&expanded);
    assert!(compressed.len() < 16 * 1024, "fixture must be a bomb ratio");

    // Honest header claiming the full expanded size.
    let honest = magic(1, compressed.clone(), expanded.len());
    assert!(unwrap_magic_blob(&honest, None, 0).is_err());

    // Lying header claiming a small size: the stream itself crosses the
    // ceiling, so the streaming cap must stop it.
    let lying = magic(1, compressed, b"payload".len());
    let err = unwrap_magic_blob(&lying, None, 0).expect_err("bomb stream");
    assert!(
        format!("{err}").contains("maximum"),
        "expected the ceiling error, got {err}"
    );
}

#[test]
fn decompressed_exactly_at_the_ceiling_still_unwraps() {
    let plain = vec![b'b'; MAX_DECOMPRESSED_METADATA_BYTES];
    let blob = magic(1, compress(&plain), plain.len());
    assert_eq!(
        unwrap_magic_blob(&blob, None, 0).expect("at the ceiling"),
        plain
    );
}

#[test]
fn negative_and_zero_decompressed_claims_are_rejected() {
    // usize::MAX encodes as -1 in the signed header field.
    let compressed = compress(b"x");
    let negative = magic_sized(1, compressed.clone(), compressed.len(), usize::MAX);
    assert!(unwrap_magic_blob(&negative, None, 0).is_err());

    // Zero claimed over a non-empty stream still fails the length check.
    let zero = magic(1, compress(b"abc"), 0);
    assert!(unwrap_magic_blob(&zero, None, 0).is_err());
}

#[test]
fn xml_key_ignores_inverse_q_and_tampered_components_fail() {
    // `TEST_KEY_XML` carries a seventh component that is not q^-1 mod p;
    // loading only (n,e,d,p,q) must still succeed.
    let key = rsa_key_from_xml(TEST_KEY_XML).expect("XML key");
    assert_eq!(key.size(), 256);
    let public_der = key.to_public_key().to_public_key_der().expect("public DER");
    assert_eq!(sha256_hex(public_der.as_bytes()), {
        let doc: Value = serde_json::from_str(FIXTURE_DOC).unwrap();
        doc["test_key"]["sha256_public_der"]
            .as_str()
            .unwrap()
            .to_owned()
    });
    let tampered =
        TEST_KEY_XML.replacen("<Exponent>AQAB</Exponent>", "<Exponent>AQAD</Exponent>", 1);
    assert!(rsa_key_from_xml(&tampered).is_err());
    assert!(rsa_key_from_xml("<RSAKeyValue><Modulus>AA==</Modulus></RSAKeyValue>").is_err());
}

#[test]
fn committed_synthetic_dispatch_response_decrypts() {
    let doc: Value = serde_json::from_str(FIXTURE_DOC).expect("fixtures.json");
    let response: Value = serde_json::from_str(DISPATCH_RESPONSE).expect("dispatch response");
    let mut keys: Vec<&str> = response
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["content", "sign"]);
    let ciphertext = decode_base64(response["content"].as_str().unwrap()).expect("base64");
    assert_eq!(
        ciphertext.len(),
        doc["dispatch_response"]["ciphertext_bytes"]
            .as_u64()
            .unwrap() as usize
    );
    let plaintext = crate::decrypt_pkcs1_blocks(&fixture_key(), &ciphertext, 256).expect("decrypt");
    assert_eq!(plaintext.len(), 633);
    assert_eq!(
        sha256_hex(&plaintext),
        doc["dispatch_response"]["plaintext_sha256"]
            .as_str()
            .unwrap()
    );

    let (decoded, opaque) = parse_dispatch_protobuf(&plaintext).expect("protobuf");
    let props = decoded.properties.expect("properties");
    let res = props
        .res_version_properties
        .expect("res version properties");
    assert_eq!(props.game_version, "9.9_live");
    assert_eq!(props.codename, "hk4e_global");
    // Recorded wire value only: ServerProtoPort is not a channel signal.
    assert_eq!(props.server_proto_port, 22101);
    assert_eq!(res.res_revision, 99_000_001);
    assert_eq!(res.res_hash, "aabbccddeeff");
    assert_eq!(props.data_revision, 99_000_002);
    assert_eq!(props.silence_revision, 99_000_003);
    // Root 11/14 are opaque; field 37 in properties is unknown to the typed
    // schema but must survive the generic walk.
    assert_eq!(opaque.root, vec![(11, 16), (14, 8)]);
    assert!(opaque.properties.is_empty());
    let fields = walk_fields(&plaintext).expect("walk");
    assert!(fields.iter().any(|(tag, _)| *tag == 3));
    let props_bytes = fields.iter().find(|(tag, _)| *tag == 3).unwrap().1;
    let WireValue::Bytes(props_bytes) = props_bytes else {
        panic!("field 3 is bytes")
    };
    let props_fields = walk_fields(props_bytes).expect("walk properties");
    assert!(props_fields.iter().any(|(tag, _)| *tag == 37));
    assert!(crate::decrypt_pkcs1_blocks(&fixture_key(), &ciphertext[..255], 256).is_err());
}

#[test]
fn proto_field_numbers_match_recorded_dump() {
    let section = |header: &str| -> Vec<u32> {
        let start = FIELD_DUMP.find(header).expect("section") + header.len();
        let rest = &FIELD_DUMP[start..];
        let end = rest.find("=== ").unwrap_or(rest.len());
        rest[..end]
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .filter_map(|token| token.parse::<u32>().ok())
            .collect()
    };
    let root = section("=== ROOT (all fields) ===");
    let props = section("=== FIELD 3 GatewayProperties (all fields) ===");
    let resver = section("=== FIELD 22 RepoResVersionProperties (all fields) ===");
    for tag in [3, 11, 12, 14] {
        assert!(root.contains(&tag), "root tag {tag}");
    }
    for tag in [1, 2, 3, 7, 8, 9, 12, 14, 18, 19, 20, 22, 26, 27, 36, 38, 47] {
        assert!(props.contains(&tag), "property tag {tag}");
    }
    for tag in [1, 3, 5, 6] {
        assert!(resver.contains(&tag), "res-version tag {tag}");
    }
    for value in [
        "7.2_live",
        "USA",
        "hk4e_global",
        "49530578",
        "62f1ec6cdb",
        "49419538",
        "604495f667",
        "49291486",
        "c25ba650a6",
        "autopatchhk.yuanshen.com",
    ] {
        assert!(FIELD_DUMP.contains(value), "recorded value {value:?}");
    }
}

#[test]
fn descriptor_and_base_revision_values_match_the_live_samples() {
    let summary: Value = serde_json::from_str(GLOBAL_SUMMARY).expect("summary");
    let res = &summary["manifests"]["res_versions_external"]["sample"][0];
    let rows = format!(
        "{{\"remoteName\":{},\"md5\":{},\"hash\":{},\"fileSize\":{}}}\n",
        res["remoteName"], res["md5"], res["hash"], res["fileSize"]
    );
    let row = parse_descriptor(&rows).expect("descriptor");
    assert_eq!(row.remote_name, "res_versions_external");
    assert_eq!(row.md5, "9a1b5efc2e2b11475e74c88789d0f339");
    assert_eq!(row.file_size, 370_958);

    let fixture: Value = serde_json::from_str(FIXTURE_DOC).expect("fixtures.json");
    for (name, body) in [
        ("res", RES_NDJSON),
        ("data", DATA_NDJSON),
        ("silence", SILENCE_NDJSON),
    ] {
        // The descriptor embedded in the protobuf describes the *whole*
        // manifest body; a manifest's own first row describes a hotfix blob.
        // Both gates are checked here, against the committed digests.
        assert_eq!(
            md5_hex(body.as_bytes()),
            fixture["manifests"][name]["md5"].as_str().unwrap()
        );
        assert_eq!(
            body.len() as u64,
            fixture["manifests"][name]["bytes"].as_u64().unwrap()
        );
        let first = body.lines().find(|line| !line.trim().is_empty()).unwrap();
        let expected: Value = serde_json::from_str(first).expect("first NDJSON row");
        let row = parse_descriptor(body).expect("fixture descriptor");
        assert_eq!(row.md5, expected["md5"].as_str().unwrap());
        assert_eq!(row.file_size, expected["fileSize"].as_u64().unwrap());
    }
    assert_eq!(
        md5_hex(RES_NDJSON.as_bytes()),
        "ce5fe1b283fa2b97929eabb86452429f"
    );
    assert_eq!(
        md5_hex(DATA_NDJSON.as_bytes()),
        "bbc05fb62bbde346e56368bf77b122d3"
    );
    assert_eq!(
        md5_hex(SILENCE_NDJSON.as_bytes()),
        "d8d8b615534bc1c66c7bb042d1b4603c"
    );
    assert!(parse_descriptor("data.ndjson\n").is_err());
    assert_eq!(
        crate::parse_base_revision("49008628 644b3d946e\r\n").expect("base_revision"),
        (49_008_628, "644b3d946e".to_owned())
    );
}

#[test]
fn version_minor_match_and_mismatch() {
    assert_eq!(crate::minor_version("7.2.0"), Some((7, 2)));
    assert_eq!(crate::minor_version("7.2_live"), Some((7, 2)));
    assert_eq!(crate::minor_version("9.9_live"), Some((9, 9)));
    check_minor_version("7.2.0", "7.2_live").expect("same minor");
    check_minor_version("7.2.1", "7.2_live").expect("same minor");
    let err = check_minor_version("7.3.0", "7.2_live").expect_err("real disagreement");
    assert!(matches!(err, DispatchError::Version { .. }));
    assert!(check_minor_version("not-a-version", "7.2_live").is_err());
}

#[test]
fn pinned_seed_accepts_only_well_formed_version_shapes() {
    // Canonical and leading-zero spellings resolve by numeric (major, minor),
    // the same rule `minor_version` applies, for every pinned region.
    for (biz, version, seed) in [
        (Region::Hk4eGlobal, "7.2.0", "018bc9560abc707f"),
        (Region::Hk4eGlobal, "7.2", "018bc9560abc707f"),
        (Region::Hk4eGlobal, "07.02.00", "018bc9560abc707f"),
        (Region::Hk4eGlobal, "07.02", "018bc9560abc707f"),
        (Region::Hk4eGlobal, "7.0.0", "d9f572e5464f160f"),
        (Region::Hk4eGlobal, "007.00.0", "d9f572e5464f160f"),
        (Region::Hk4eCn, "7.2.9", "e17f04ce947d859a"),
        (Region::Hk4eBilibili, "7.2.0", "e17f04ce947d859a"),
        (Region::Hk4eGlobal, "7.3.0", "bb36a1dffbb75756"),
        (Region::Hk4eCn, "7.3.1", "84d849f9e107a4a9"),
        (Region::Hk4eBilibili, "7.3.0", "84d849f9e107a4a9"),
    ] {
        assert_eq!(
            pinned_seed(biz, version).expect("pinned seed"),
            seed,
            "{version}"
        );
        assert_eq!(
            crate::minor_version(version),
            Some(match seed {
                "d9f572e5464f160f" => (7, 0),
                "bb36a1dffbb75756" | "84d849f9e107a4a9" => (7, 3),
                _ => (7, 2),
            }),
            "{version} must mean the same minor to both parsers"
        );
    }

    // Empty components, extra components, non-numeric patches, separators
    // and suffixes, and characters that could smuggle query syntax into the
    // raw version string are malformed, not a seed hit. The server's
    // `7.2_live` spelling is a response shape for `minor_version` only; it
    // is not a queried version shape.
    for version in [
        "",
        "7",
        "7.",
        ".7",
        ".7.2",
        "7..2",
        "7.2.",
        "7.2.0.9",
        "7.2.x",
        "7.2.0&evil=1",
        "7.2.0{2}",
        "7.2.0#frag",
        "7.2.0?x=1",
        "7.2.0 ",
        " 7.2.0",
        "7_2_0",
        "7-2-0",
        "7.2_live",
        "7.2-live",
        "+7.2.0",
        "7.+2.0",
    ] {
        let err = pinned_seed(Region::Hk4eGlobal, version)
            .expect_err("malformed version must not select a seed");
        assert!(
            matches!(err, DispatchError::Metadata(_)),
            "{version:?} must be a metadata failure: {err:?}"
        );
    }
    assert_eq!(crate::minor_version("7.2_live"), Some((7, 2)));
    assert_eq!(crate::minor_version("07.02"), Some((7, 2)));
    assert_eq!(crate::minor_version("+7.2"), None);
    assert_eq!(crate::minor_version("7..2"), None);

    // Well-formed but uncovered versions have no shortcut entry: the
    // lookup itself errors, and the load path falls back to the live seed
    // (covered by the fallback tests below) instead of failing the run.
    for version in ["8.1.0", "07.04.00", "7.1.0"] {
        assert!(
            pinned_seed(Region::Hk4eGlobal, version).is_err(),
            "{version}"
        );
    }
    assert!(pinned_seed(Region::Hk4eCn, "7.0.0").is_err());
}

/// Load dispatch keys for global with a caller-chosen live preset seed.
fn load_keys_with_live_seed(
    live_seed: &str,
    version: &str,
) -> crate::Result<crate::DispatcherKeys> {
    load_keys_custom(Region::Hk4eGlobal, version, None, |master| {
        config_json_with_seed(Region::Hk4eGlobal, master, live_seed)
    })
}

/// Load dispatch keys with a caller-built preset config and an optional
/// Starward body (`None` leaves the URL unmapped, so the best-effort
/// fetch fails exactly as a transport error would).
fn load_keys_custom<F: Fn(&PrivateKey) -> Vec<u8>>(
    biz: Region,
    version: &str,
    starward_body: Option<Vec<u8>>,
    config_for: F,
) -> crate::Result<crate::DispatcherKeys> {
    let master = synthetic_master();
    let config_file = match biz {
        Region::Hk4eGlobal => "config_GIGlb.json",
        Region::Hk4eCn => "config_GICN.json",
        Region::Hk4eBilibili => "config_GICNBilibili.json",
    };
    let mut urls = HashMap::new();
    urls.insert(crate::metadata::MASTER_URL.to_owned(), master_json(&master));
    urls.insert(crate::metadata::STAMP_URL.to_owned(), stamp_json());
    urls.insert(
        format!("{}/{config_file}", crate::metadata::METADATA_BASE),
        config_for(&master),
    );
    if let Some(body) = starward_body {
        urls.insert(crate::metadata::STARWARD_URL.to_owned(), body);
    }
    load_dispatch_keys_with_pin(biz, version, &MemoryFetcher(urls), false)
}

/// A tiny hand-rolled Starward cutscene file: only the `dispatch` map
/// matters here. Entries are `(map key, dispatchSeed, dispatcherKey PEM)`.
fn starward_json(entries: &[(&str, &str, &str)]) -> Vec<u8> {
    let mut dispatch = serde_json::Map::new();
    for (key, seed, pem) in entries {
        dispatch.insert(
            (*key).to_owned(),
            json!({"version": *key, "dispatchSeed": seed, "dispatcherKey": pem}),
        );
    }
    serde_json::to_vec(&json!({"language": "en-us", "dispatch": dispatch})).expect("starward json")
}

fn candidate_sources(keys: &crate::DispatcherKeys) -> Vec<(&'static str, &str)> {
    keys.seed_candidates
        .iter()
        .map(|c| (c.source, c.seed.as_str()))
        .collect()
}

#[test]
fn unpinned_version_falls_back_to_the_live_seed() {
    // Regression for a version roll (the 7.3.0 incident): no pinned entry
    // for (global, 7.4), so the live Collapse seed is used directly
    // instead of erroring with "no pinned dispatcher seed".
    let keys = load_keys_with_live_seed("0123456789abcde0", "7.4.0").expect("live fallback");
    assert_eq!(keys.seed, "0123456789abcde0");
    assert_eq!(keys.live_seed, "0123456789abcde0");
    assert_eq!(
        candidate_sources(&keys),
        vec![(crate::SOURCE_COLLAPSE, "0123456789abcde0")]
    );
}

#[test]
fn pinned_mismatch_keeps_the_pinned_primary_and_the_live_fallback() {
    // Pinned (global, 7.2) is 018bc9560abc707f; a differing live seed is
    // logged as a discrepancy, the pinned seed stays primary, and the
    // live seed is retained for the query layer's fallback retry.
    let keys = load_keys_with_live_seed("aaaabbbbccccdddd", "7.2.0").expect("pinned primary");
    assert_eq!(keys.seed, "018bc9560abc707f");
    assert_eq!(keys.live_seed, "aaaabbbbccccdddd");
    assert_eq!(
        candidate_sources(&keys),
        vec![
            (crate::SOURCE_PINNED, "018bc9560abc707f"),
            (crate::SOURCE_COLLAPSE, "aaaabbbbccccdddd"),
        ]
    );
}

#[test]
fn encrypted_pem_fixture_decrypts_to_the_fixture_key() {
    let key =
        crate::rsa_key_from_encrypted_pkcs8_pem(STARWARD_TEST_KEY_PEM, STARWARD_FIXTURE_PASSWORD)
            .expect("starward fixture decrypts");
    let fingerprint = |k: &PrivateKey| sha256_hex(k.to_pkcs1_der().expect("pkcs1 der").as_bytes());
    assert_eq!(fingerprint(&key), fingerprint(&fixture_key()));
    assert!(
        crate::rsa_key_from_encrypted_pkcs8_pem(STARWARD_TEST_KEY_PEM, "wrongpassword").is_err(),
        "wrong password must not decrypt"
    );
}

#[test]
fn starward_seed_is_the_third_tier_when_unpinned() {
    // Roll-shaped load: no pinned entry, Collapse seed stale, Starward has
    // the current seed. Candidates run Collapse -> Starward; the Starward
    // key is the same material as Collapse's, so dedup leaves it out.
    let starward = starward_json(&[(
        "OSRELWin7.4.0",
        STARWARD_FIXTURE_PASSWORD,
        STARWARD_TEST_KEY_PEM,
    )]);
    let keys = load_keys_custom(Region::Hk4eGlobal, "7.4.0", Some(starward), |master| {
        config_json_with_seed(Region::Hk4eGlobal, master, "0123456789abcde0")
    })
    .expect("starward tier load");
    assert_eq!(
        candidate_sources(&keys),
        vec![
            (crate::SOURCE_COLLAPSE, "0123456789abcde0"),
            (crate::SOURCE_STARWARD, STARWARD_FIXTURE_PASSWORD),
        ]
    );
    assert_eq!(keys.key_candidates.len(), 1);
    assert_eq!(keys.key_candidates[0].source, crate::SOURCE_COLLAPSE);
}

#[test]
fn starward_key_serves_when_the_collapse_key_is_unusable() {
    // Pinned == live seed, so only the broken Collapse key can trigger
    // the Starward fetch; its decrypted key becomes the sole candidate.
    let starward = starward_json(&[(
        "OSRELWin7.2.0",
        STARWARD_FIXTURE_PASSWORD,
        STARWARD_TEST_KEY_PEM,
    )]);
    let keys = load_keys_custom(Region::Hk4eGlobal, "7.2.0", Some(starward), |master| {
        config_json_with_key(
            Region::Hk4eGlobal,
            master,
            "018bc9560abc707f",
            "<RSAKeyValue><Modulus>AA==</Modulus></RSAKeyValue>",
        )
    })
    .expect("starward key load");
    assert_eq!(keys.key_candidates.len(), 1);
    assert_eq!(keys.key_candidates[0].source, crate::SOURCE_STARWARD);
    assert_eq!(keys.key_candidates[0].block_bytes, 256);
    let fingerprint = |k: &PrivateKey| sha256_hex(k.to_pkcs1_der().expect("pkcs1 der").as_bytes());
    assert_eq!(
        fingerprint(&keys.key_candidates[0].key),
        fingerprint(&fixture_key())
    );
    // The Starward seed rides along as a distinct later candidate.
    assert_eq!(
        candidate_sources(&keys),
        vec![
            (crate::SOURCE_PINNED, "018bc9560abc707f"),
            (crate::SOURCE_STARWARD, STARWARD_FIXTURE_PASSWORD),
        ]
    );
}

#[test]
fn starward_failures_degrade_to_the_collapse_tiers() {
    // Malformed JSON, an empty dispatch map, a wrong-version entry and a
    // non-hex seed must each leave the pinned -> Collapse order untouched.
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("malformed json", b"not json".to_vec()),
        ("empty dispatch", starward_json(&[])),
        (
            "wrong version entry",
            starward_json(&[(
                "OSRELWin7.9.0",
                STARWARD_FIXTURE_PASSWORD,
                STARWARD_TEST_KEY_PEM,
            )]),
        ),
        (
            "non-hex seed",
            starward_json(&[("OSRELWin7.2.0", "not-hex-seed!", STARWARD_TEST_KEY_PEM)]),
        ),
    ];
    for (name, body) in cases {
        let keys = load_keys_custom(Region::Hk4eGlobal, "7.2.0", Some(body), |master| {
            config_json_with_seed(Region::Hk4eGlobal, master, "aaaabbbbccccdddd")
        })
        .unwrap_or_else(|e| panic!("{name}: load must not fail: {e:?}"));
        assert_eq!(
            candidate_sources(&keys),
            vec![
                (crate::SOURCE_PINNED, "018bc9560abc707f"),
                (crate::SOURCE_COLLAPSE, "aaaabbbbccccdddd"),
            ],
            "{name}"
        );
        assert_eq!(
            keys.key_candidates[0].source,
            crate::SOURCE_COLLAPSE,
            "{name}"
        );
    }
}

#[test]
fn bilibili_hits_the_cn_starward_entry() {
    // Starward has no Bilibili entry; the shared CNRELWin query-version
    // key must hit the CN entry while girpr keeps its per-biz host.
    let starward = starward_json(&[(
        "CNRELWin7.4.0",
        STARWARD_FIXTURE_PASSWORD,
        STARWARD_TEST_KEY_PEM,
    )]);
    let keys = load_keys_custom(Region::Hk4eBilibili, "7.4.0", Some(starward), |master| {
        config_json_with_seed(Region::Hk4eBilibili, master, "0123456789abcde0")
    })
    .expect("bilibili starward load");
    assert_eq!(
        candidate_sources(&keys),
        vec![
            (crate::SOURCE_COLLAPSE, "0123456789abcde0"),
            (crate::SOURCE_STARWARD, STARWARD_FIXTURE_PASSWORD),
        ]
    );
}

#[test]
fn codename_authority_accepts_bili_cn_codename() {
    check_response_codename(Region::Hk4eGlobal, "hk4e_global").expect("global");
    check_response_codename(Region::Hk4eCn, "hk4e_cn").expect("cn");
    // Bili answers codename hk4e_cn today; a native codename is accepted too.
    check_response_codename(Region::Hk4eBilibili, "hk4e_cn").expect("bili cn codename");
    check_response_codename(Region::Hk4eBilibili, "hk4e_bilibili").expect("bili native codename");
    assert!(check_response_codename(Region::Hk4eBilibili, "hk4e_global").is_err());
    assert!(check_response_codename(Region::Hk4eCn, "hk4e_global").is_err());
    assert!(check_response_codename(Region::Hk4eGlobal, "hk4e_cn").is_err());
}

#[test]
fn stamp_resolution_dedups_by_identity_and_rejects_bad_wanted_rows() {
    fn enforce_stamp(rows: &[Value], biz: Region) -> crate::Result<String> {
        let bytes = serde_json::to_vec(rows).expect("stamp bytes");
        config_file_from_stamp(&bytes, biz)
    }
    fn wanted(region: &str, path: Value) -> Value {
        json!({
            "GameName": "Genshin Impact",
            "GameRegion": region,
            "MetadataType": "PresetConfigV2",
            "MetadataPath": path,
        })
    }
    fn unwanted(region: &str) -> Value {
        // No MetadataPath at all: only a wanted row may be skipped this way
        // when it is not wanted.
        json!({
            "GameName": "Genshin Impact",
            "GameRegion": region,
            "MetadataType": "PresetConfigV2",
        })
    }

    // Legitimate multi-region sets with duplicates scattered through the
    // table (separated by other regions' wanted rows and by rows this
    // resolution does not want) resolve exactly as the plain table does.
    let rows = vec![
        wanted("Global", json!("config_GIGlb.json")),
        wanted("Mainland China", json!("config_GICN.json")),
        wanted("Global", json!("config_GIGlb.json")),
        json!({"GameName":"Other Game","GameRegion":"Global","MetadataType":"PresetConfigV2"}),
        wanted("Bilibili", json!("config_GICNBilibili.json")),
        json!({"GameName":"Genshin Impact","GameRegion":"Global","MetadataType":"OtherType"}),
        wanted("Mainland China", json!("config_GICN.json")),
        wanted("Global", json!("config_GIGlb.json")),
        wanted("Bilibili", json!("config_GICNBilibili.json")),
    ];
    for (biz, file) in [
        (Region::Hk4eGlobal, "config_GIGlb.json"),
        (Region::Hk4eCn, "config_GICN.json"),
        (Region::Hk4eBilibili, "config_GICNBilibili.json"),
    ] {
        assert_eq!(enforce_stamp(&rows, biz).expect("config file"), file);
    }
    // The recorded helper table resolves each biz the same way.
    assert_eq!(
        config_file_from_stamp(&stamp_json(), Region::Hk4eCn).expect("cn config"),
        "config_GICN.json"
    );

    // The same path separated by a *different* wanted path is two entries,
    // not one deduplicated entry and not three raw rows.
    let err = enforce_stamp(
        &[
            wanted("Global", json!("config_GIGlb.json")),
            wanted("Global", json!("other.json")),
            wanted("Global", json!("config_GIGlb.json")),
        ],
        Region::Hk4eGlobal,
    )
    .expect_err("two distinct preset paths");
    assert!(
        format!("{err}").contains("2 preset entries"),
        "distinct count must be reported: {err}"
    );
    // No wanted row at all still fails closed.
    assert!(enforce_stamp(&[unwanted("Mainland China")], Region::Hk4eGlobal).is_err());

    // A wanted row with a missing or non-string MetadataPath is an error,
    // even beside a valid wanted row; unwanted rows may omit it freely.
    for bad in [
        unwanted("Global"),
        wanted("Global", json!(42)),
        wanted("Global", Value::Null),
        wanted("Global", json!(["config_GIGlb.json"])),
    ] {
        let err = enforce_stamp(
            &[wanted("Global", json!("config_GIGlb.json")), bad],
            Region::Hk4eGlobal,
        )
        .expect_err("wanted row without a string MetadataPath");
        assert!(
            matches!(err, DispatchError::Metadata(_)),
            "must be a metadata failure: {err:?}"
        );
        assert!(
            format!("{err}").contains("no string MetadataPath"),
            "missing path must be named, not dropped: {err}"
        );
    }
    assert_eq!(
        enforce_stamp(
            &[
                unwanted("Mainland China"),
                unwanted("Bilibili"),
                wanted("Global", json!("config_GIGlb.json")),
            ],
            Region::Hk4eGlobal,
        )
        .expect("other regions may omit MetadataPath"),
        "config_GIGlb.json"
    );

    // A wanted path must stay under the metadata prefix: traversal, absolute
    // and authority/query/fragment spellings, and empty or dot segments,
    // are all errors rather than a fetched URL outside the prefix.
    for path in [
        "",
        ".",
        "..",
        "../../x.json",
        "../x.json",
        "/abs.json",
        "//abs.json",
        "sub/../../x.json",
        "sub/../x.json",
        "./config.json",
        "sub/./config.json",
        "config.json/",
        "sub//config.json",
        "https://evil.example/x.json",
        "..\\x.json",
        "config.json?x=1",
        "config.json#frag",
        "config%2e%2e.json",
        "config file.json",
    ] {
        let err = enforce_stamp(&[wanted("Global", json!(path))], Region::Hk4eGlobal)
            .expect_err("path escaping the metadata prefix");
        assert!(
            matches!(err, DispatchError::Metadata(_)),
            "{path:?} must be a metadata failure: {err:?}"
        );
    }
    for path in [
        "config_GICN.json",
        "sub/dir/config.json",
        "a-b_c.d/config-1.json",
        ".hidden/config.json",
    ] {
        assert_eq!(
            enforce_stamp(&[wanted("Global", json!(path))], Region::Hk4eGlobal)
                .expect("path under the prefix"),
            path
        );
    }

    // The traversal rejection happens before any config URL is fetched: a
    // fetcher holding only the master and stamp bytes never sees a request
    // for a path outside the prefix.
    let master = synthetic_master();
    let mut urls = HashMap::new();
    urls.insert(crate::metadata::MASTER_URL.to_owned(), master_json(&master));
    urls.insert(
        crate::metadata::STAMP_URL.to_owned(),
        serde_json::to_vec(&[wanted("Global", json!("../../x.json"))]).expect("stamp"),
    );
    let err = load_dispatch_keys_with_pin(Region::Hk4eGlobal, "7.2.0", &MemoryFetcher(urls), false)
        .err()
        .expect("escaping config path");
    assert!(
        matches!(err, DispatchError::Metadata(_)),
        "escaping path must fail as metadata before fetching: {err:?}"
    );
}

/// Run one synthetic dispatcher query end to end (master, stamp, config,
/// encrypted envelope, then the `base_revision` second GET pinned to the
/// legitimate derived URL) and return its result without unwrapping.
fn synthetic_query(plaintext: &[u8]) -> crate::Result<crate::DispatchInfo> {
    synthetic_query_seeds("018bc9560abc707f", plaintext, None)
}

/// [`synthetic_query`] where the preset's live seed differs from the
/// pinned (global, 7.2) entry: the pinned-seed URL serves
/// `pinned_plaintext`, and the live-seed URL (when given) serves
/// `live_plaintext`. A missing live URL makes any live-first attempt
/// fail, which is how the pinned-first test proves its ordering.
fn synthetic_query_seeds(
    live_seed: &str,
    pinned_plaintext: &[u8],
    live_plaintext: Option<&[u8]>,
) -> crate::Result<crate::DispatchInfo> {
    let master = synthetic_master();
    let master_bytes = master_json(&master);
    let config = config_json_with_seed(Region::Hk4eGlobal, &master, live_seed);

    let dispatch_url = build_dispatcher_url(
        template_for(Region::Hk4eGlobal),
        "osusadispatch",
        "OSRELWin7.2.0",
        "018bc9560abc707f",
    )
    .expect("dispatch URL");
    let base_revision_url = "https://mock.girpr.test/client_game_res/test/output_99000001_aabbccddeeff/client/StandaloneWindows64/base_revision";
    let mut urls = HashMap::new();
    urls.insert(crate::metadata::MASTER_URL.to_owned(), master_bytes);
    urls.insert(crate::metadata::STAMP_URL.to_owned(), stamp_json());
    urls.insert(
        format!("{}/config_GIGlb.json", crate::metadata::METADATA_BASE),
        config,
    );
    urls.insert(dispatch_url.clone(), encrypted_envelope(pinned_plaintext));
    if let Some(live_plaintext) = live_plaintext {
        let live_url = build_dispatcher_url(
            template_for(Region::Hk4eGlobal),
            "osusadispatch",
            "OSRELWin7.2.0",
            live_seed,
        )
        .expect("live dispatch URL");
        urls.insert(live_url, encrypted_envelope(live_plaintext));
    }
    let fetcher = MemoryFetcher(urls);
    let revision = |url: &str| -> crate::Result<String> {
        assert_eq!(url, base_revision_url);
        Ok("99000004 aabbccdd\n".to_owned())
    };

    crate::query_dispatch_with_master_pin(
        DispatchQuery {
            biz: Region::Hk4eGlobal,
            latest: "7.2.0",
        },
        &fetcher,
        &revision,
        false,
    )
}

/// Full query where both the pinned seed and the live Collapse seed draw
/// the server's error stub, and only the Starward seed (third tier, key
/// deduplicated against Collapse's) serves region data.
fn synthetic_query_starward_seed() -> crate::Result<crate::DispatchInfo> {
    let master = synthetic_master();
    let live_seed = "0123456789abcde0";
    let config = config_json_with_seed(Region::Hk4eGlobal, &master, live_seed);
    let stub = encrypted_envelope(&[0x08, 0x01]);
    let url_for = |seed: &str| {
        build_dispatcher_url(
            template_for(Region::Hk4eGlobal),
            "osusadispatch",
            "OSRELWin7.2.0",
            seed,
        )
        .expect("dispatch URL")
    };
    let base_revision_url = "https://mock.girpr.test/client_game_res/test/output_99000001_aabbccddeeff/client/StandaloneWindows64/base_revision";
    let mut urls = HashMap::new();
    urls.insert(crate::metadata::MASTER_URL.to_owned(), master_json(&master));
    urls.insert(crate::metadata::STAMP_URL.to_owned(), stamp_json());
    urls.insert(
        format!("{}/config_GIGlb.json", crate::metadata::METADATA_BASE),
        config,
    );
    urls.insert(
        crate::metadata::STARWARD_URL.to_owned(),
        starward_json(&[(
            "OSRELWin7.2.0",
            STARWARD_FIXTURE_PASSWORD,
            STARWARD_TEST_KEY_PEM,
        )]),
    );
    urls.insert(url_for("018bc9560abc707f"), stub.clone());
    urls.insert(url_for(live_seed), stub);
    urls.insert(
        url_for(STARWARD_FIXTURE_PASSWORD),
        encrypted_envelope(&synthetic_protobuf()),
    );
    let fetcher = MemoryFetcher(urls);
    let revision = |url: &str| -> crate::Result<String> {
        assert_eq!(url, base_revision_url);
        Ok("99000004 aabbccdd\n".to_owned())
    };
    crate::query_dispatch_with_master_pin(
        DispatchQuery {
            biz: Region::Hk4eGlobal,
            latest: "7.2.0",
        },
        &fetcher,
        &revision,
        false,
    )
}

#[test]
fn starward_seed_rescues_when_pinned_and_collapse_seeds_stub() {
    let info = synthetic_query_starward_seed().expect("starward-tier dispatch info");
    assert_eq!(info.codename, "hk4e_global");
    assert_eq!(info.res_revision, 99_000_001);
}

#[test]
fn pinned_seed_is_tried_first_when_it_differs_from_live() {
    // The live-seed URL is absent, so a live-first attempt would fail;
    // success proves the pinned seed was used (and sufficient) first.
    let info = synthetic_query_seeds("aaaabbbbccccdddd", &synthetic_protobuf(), None)
        .expect("pinned-first dispatch info");
    assert_eq!(info.codename, "hk4e_global");
    assert_eq!(info.res_revision, 99_000_001);
}

#[test]
fn pinned_seed_failure_falls_back_to_the_live_seed() {
    // The pinned-seed URL serves garbage (the stale-seed symptom: a
    // decryptable envelope whose body is not a dispatcher protobuf);
    // the live-seed URL serves the real response, and the query must
    // recover through the logged fallback instead of failing.
    let info = synthetic_query_seeds(
        "aaaabbbbccccdddd",
        b"not a dispatcher protobuf response",
        Some(&synthetic_protobuf()),
    )
    .expect("live-fallback dispatch info");
    assert_eq!(info.codename, "hk4e_global");
    assert_eq!(info.res_revision, 99_000_001);
}

#[test]
fn pinned_and_live_failure_returns_an_error() {
    let err = synthetic_query_seeds(
        "aaaabbbbccccdddd",
        b"not a dispatcher protobuf response",
        Some(b"also not a dispatcher protobuf"),
    )
    .expect_err("both seeds failing must fail the query");
    assert!(matches!(err, DispatchError::Proto(_)), "{err:?}");
}

/// Build the server's error-stub shape seen live at the 7.3.0 roll: root
/// field 1 (retcode varint), an optional root field 2 message and an
/// empty field 4 — valid protobuf, but no root tag 3 region data.
fn stub_protobuf(retcode: u64, message: Option<&str>) -> Vec<u8> {
    let mut out = vec![0x08, retcode as u8];
    if let Some(message) = message {
        out.push(0x12);
        out.push(message.len() as u8);
        out.extend_from_slice(message.as_bytes());
        out.extend_from_slice(&[0x22, 0x00]);
    }
    out
}

#[test]
fn seed_stub_is_reported_as_an_unrecognized_seed_not_a_schema_change() {
    // Live 7.3.0 symptom: the seed is not recognized for the queried
    // version, so the server returns the 2-byte stub {1: 1} instead of
    // region data. The report must name the stub, the retcode, and the
    // attempted seed/version rather than only "no root tag 3".
    let err = synthetic_query(&stub_protobuf(1, None)).expect_err("stub must fail");
    assert!(matches!(err, DispatchError::Proto(_)), "{err:?}");
    let text = err.to_string();
    assert!(text.contains("error stub"), "{text}");
    assert!(text.contains("retcode) = 1"), "{text}");
    assert!(text.contains("018bc9560abc707f"), "{text}");
    assert!(text.contains("7.2.0"), "{text}");
    assert!(text.contains("no root tag 3"), "{text}");
}

#[test]
fn retired_version_stub_surfaces_the_server_message() {
    // Live retired-version symptom: retcode 20 plus a human-readable
    // "Version update found…" notice in root field 2.
    let notice = "Version update found. Please start the launcher to download the latest version.";
    let err = synthetic_query(&stub_protobuf(20, Some(notice))).expect_err("stub must fail");
    assert!(matches!(err, DispatchError::Proto(_)), "{err:?}");
    let text = err.to_string();
    assert!(text.contains("error stub"), "{text}");
    assert!(text.contains("retcode) = 20"), "{text}");
    assert!(text.contains(notice), "{text}");
}

#[test]
fn non_stub_body_without_root_tag_3_keeps_the_generic_report() {
    // A valid body with neither root field 1 nor 2 (here only an opaque
    // field 11) is not the seed stub: keep the generic wording, enriched
    // with the root fields and sizes actually seen.
    let plaintext = vec![0x5a, 2, b'a', b'b'];
    let err = synthetic_query(&plaintext).expect_err("tag-3-less body must fail");
    assert!(matches!(err, DispatchError::Proto(_)), "{err:?}");
    let text = err.to_string();
    assert!(
        text.contains("dispatcher response has no root tag 3"),
        "{text}"
    );
    assert!(text.contains("root fields [11]"), "{text}");
    assert!(!text.contains("error stub"), "{text}");
}

#[test]
// `synthetic_protobuf` carries ServerProtoPort 22102, a value live global
// responses actually return, so this also guards against re-gating on field 2.
fn full_query_with_injected_transport_returns_dispatch_info() {
    let plaintext = synthetic_protobuf();
    let info = synthetic_query(&plaintext).expect("dispatch info");
    let res_base = "https://mock.girpr.test/client_game_res/test";
    let data_base = "https://mock.girpr.test/client_design_data/test";
    assert_eq!(info.game_version, "7.2_live");
    assert_eq!(info.channel_name, "OSRELWin");
    assert_eq!(info.server_name, "TEST");
    assert_eq!(info.codename, "hk4e_global");
    assert_eq!(
        (info.res_revision, info.data_revision, info.silence_revision),
        (99_000_001, 99_000_002, 99_000_003)
    );
    assert_eq!(
        (info.audio_revision, info.audio_hash.as_str()),
        (99_000_004, "aabbccdd")
    );
    assert_eq!(info.res_hash, "aabbccddeeff");
    assert_eq!(info.data_hash, "112233445566");
    assert_eq!(info.silence_hash, "ffeeddccbbaa");
    assert_eq!(
        info.client_game_res_url,
        format!("{res_base}/output_99000001_aabbccddeeff/client")
    );
    assert_eq!(
        info.client_design_data_url,
        format!("{data_base}/output_99000002_112233445566/client/General")
    );
    assert_eq!(
        info.client_silence_data_url,
        format!("{data_base}/output_99000003_ffeeddccbbaa/client_silence/General")
    );
    assert_eq!(
        info.client_audio_assets_url,
        format!("{res_base}/output_99000004_aabbccdd/client")
    );
    assert_eq!(info.manifest_digests.len(), 3);
    let [res, data, silence] = &info.manifest_digests;
    assert_eq!(res.kind, ManifestKind::Res);
    assert_eq!(
        res.url,
        format!(
            "{}/StandaloneWindows64/res_versions_external",
            info.client_game_res_url
        )
    );
    assert_eq!(res.expected_md5, "ce5fe1b283fa2b97929eabb86452429f");
    assert_eq!(res.expected_size, RES_NDJSON.len() as u64);
    assert_eq!(
        res.mirror_rel,
        "GenshinImpact_Data/Persistent/res_versions_persist"
    );
    assert_eq!(data.kind, ManifestKind::Data);
    assert_eq!(
        data.url,
        format!("{}/AssetBundles/data_versions", info.client_design_data_url)
    );
    assert_eq!(
        data.mirror_rel,
        "GenshinImpact_Data/Persistent/data_versions_persist"
    );
    assert_eq!(silence.kind, ManifestKind::Silence);
    assert_eq!(
        silence.url,
        format!(
            "{}/AssetBundles/silence_data_versions",
            info.client_silence_data_url
        )
    );
    assert_eq!(
        silence.mirror_rel,
        "GenshinImpact_Data/Persistent/silence_data_versions_persist"
    );
    assert_eq!(
        sha256_hex(&decode_base64(&STANDARD.encode(&plaintext)).unwrap()),
        sha256_hex(&plaintext)
    );
}

#[test]
fn query_refuses_non_hex_revision_hashes() {
    // A hash with a separator or dot would split the single
    // `output_<revision>_<hash>` segment the CDN prefixes are built from.
    for hash in [
        "../evil",
        "/../../evil",
        "aa/bb",
        "aa..bb",
        "",
        "zz12",
        "aa?x=1",
    ] {
        let plaintext = synthetic_protobuf_custom(
            "https://mock.girpr.test/client_game_res/test",
            "https://mock.girpr.test/client_design_data/test",
            hash,
            "112233445566",
            "ffeeddccbbaa",
            "res_versions_external",
            "data_versions",
            "silence_data_versions",
        );
        let err = synthetic_query(&plaintext).expect_err("non-hex res hash");
        assert!(
            matches!(err, DispatchError::Proto(_)),
            "{hash:?} must be a protobuf failure: {err:?}"
        );
    }
    // The second and third hashes are held to the same rule.
    for (data_hash, silence_hash) in [("../evil", "ffeeddccbbaa"), ("112233445566", "aa/bb")] {
        let plaintext = synthetic_protobuf_custom(
            "https://mock.girpr.test/client_game_res/test",
            "https://mock.girpr.test/client_design_data/test",
            "aabbccddeeff",
            data_hash,
            silence_hash,
            "res_versions_external",
            "data_versions",
            "silence_data_versions",
        );
        let err = synthetic_query(&plaintext).expect_err("non-hex data/silence hash");
        assert!(
            matches!(err, DispatchError::Proto(_)),
            "hashes ({data_hash:?}, {silence_hash:?}) must fail as protobuf: {err:?}"
        );
    }
}

#[test]
fn query_refuses_descriptor_names_that_escape_their_prefix() {
    for remote in ["../evil", "..", "a//b", "/abs", "a%2fb"] {
        let plaintext = synthetic_protobuf_custom(
            "https://mock.girpr.test/client_game_res/test",
            "https://mock.girpr.test/client_design_data/test",
            "aabbccddeeff",
            "112233445566",
            "ffeeddccbbaa",
            remote,
            "data_versions",
            "silence_data_versions",
        );
        let err = synthetic_query(&plaintext).expect_err("escaping remoteName");
        assert!(
            format!("{err}").contains("remoteName"),
            "{remote:?} refusal must name the remoteName: {err}"
        );
    }
}

#[test]
fn query_refuses_hostile_cdn_bases() {
    let good_res = "https://mock.girpr.test/client_game_res/test";
    let good_data = "https://mock.girpr.test/client_design_data/test";
    for (res_base, data_base) in [
        ("http://mock.girpr.test/client_game_res/test", good_data),
        (
            "https://user:pw@mock.girpr.test/client_game_res/test",
            good_data,
        ),
        (
            "https://mock.girpr.test:8443/client_game_res/test",
            good_data,
        ),
        (
            good_res,
            "https://mock.girpr.test/client_design_data/test?x=1",
        ),
        (
            good_res,
            "https://mock.girpr.test/client_design_data/test#frag",
        ),
        (
            "https://mock.girpr.test/client_game_res/test/../escape",
            good_data,
        ),
        (
            "https://mock.girpr.test/client_game_res/test/%2e%2e/escape",
            good_data,
        ),
    ] {
        let plaintext = synthetic_protobuf_custom(
            res_base,
            data_base,
            "aabbccddeeff",
            "112233445566",
            "ffeeddccbbaa",
            "res_versions_external",
            "data_versions",
            "silence_data_versions",
        );
        let err = synthetic_query(&plaintext).expect_err("hostile CDN base");
        assert!(
            matches!(err, DispatchError::Metadata(_)),
            "bases ({res_base:?}, {data_base:?}) must fail as metadata: {err:?}"
        );
        assert!(
            format!("{err}").contains("CDN base"),
            "refusal must name the CDN base: {err}"
        );
    }
}

#[test]
fn executable_name_with_no_stem_is_refused() {
    let master = synthetic_master();
    for exe in [".exe", ".EXE", ""] {
        let mut urls = HashMap::new();
        urls.insert(crate::metadata::MASTER_URL.to_owned(), master_json(&master));
        urls.insert(crate::metadata::STAMP_URL.to_owned(), stamp_json());
        urls.insert(
            format!("{}/config_GIGlb.json", crate::metadata::METADATA_BASE),
            config_json_with_exe(Region::Hk4eGlobal, &master, exe),
        );
        let err =
            load_dispatch_keys_with_pin(Region::Hk4eGlobal, "7.2.0", &MemoryFetcher(urls), false)
                .err()
                .expect("executable name with no stem");
        assert!(
            matches!(err, DispatchError::Metadata(_)),
            "{exe:?} must be a metadata failure: {err:?}"
        );
        assert!(
            format!("{err}").contains("GameExecutableName"),
            "{exe:?} refusal must name the field: {err}"
        );
    }
}

#[test]
fn every_region_has_its_own_recorded_template() {
    for (region, template) in DEFAULT_URL_TEMPLATES {
        assert_eq!(template_for(region), template, "{region:?}");
    }
    let templates: Vec<&str> = DEFAULT_URL_TEMPLATES.iter().map(|(_, t)| *t).collect();
    for (i, a) in templates.iter().enumerate() {
        for b in &templates[i + 1..] {
            assert_ne!(a, b, "each region's recorded template is its own");
        }
    }
}

#[test]
fn no_network_constants_are_referenced_by_path_only() {
    // A compile-time check that the committed fixtures stay in the tree: the
    // include_str! constants above are the only way tests see sample bytes.
    assert!(METADATA_SUMMARY.len() > 1000);
    assert!(GLOBAL_SUMMARY.len() > 1000);
    assert!(CN_SUMMARY.len() > 1000);
    assert!(BILI_SUMMARY.len() > 1000);
    assert!(SAMPLES.ends_with("samples/"));
    assert!(FIXTURES.ends_with("fixtures/"));
    assert_eq!(DEFAULT_URL_TEMPLATES.len(), 3);
    assert!(pinned_seed(Region::Hk4eGlobal, "8.1.0").is_err());
}

/// A fetcher whose GETs take a known time and can fail per URL. It records the
/// URLs it saw, including the ones the prefetch helper requested.
struct SlowFetcher {
    delay: Duration,
    failures: HashMap<String, String>,
    calls: Mutex<Vec<String>>,
}

impl SlowFetcher {
    fn new(delay: Duration) -> Self {
        Self {
            delay,
            failures: HashMap::new(),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().expect("call journal").clone()
    }
}

impl BytesFetcher for SlowFetcher {
    fn get(&self, url: &str) -> std::result::Result<Vec<u8>, DispatchError> {
        self.calls
            .lock()
            .expect("call journal")
            .push(url.to_owned());
        std::thread::sleep(self.delay);
        if let Some(message) = self.failures.get(url) {
            return Err(DispatchError::Transport(message.clone()));
        }
        Ok(url.as_bytes().to_vec())
    }
}

const MASTER: &str = crate::metadata::MASTER_URL;
const STAMP: &str = crate::metadata::STAMP_URL;

/// A gate GETs wait at until the test has seen the arrivals it expects,
/// so overlap is read from the arrival count instead of elapsed time.
/// Plain std synchronization because the fetcher seam is synchronous; the
/// timeout in `wait_for_arrivals` only guards against a missing arrival
/// hanging the test.
struct FetchGate {
    state: Mutex<FetchGateState>,
    changed: Condvar,
}

struct FetchGateState {
    arrived: usize,
    released: bool,
}

impl FetchGate {
    fn new() -> Self {
        Self {
            state: Mutex::new(FetchGateState {
                arrived: 0,
                released: false,
            }),
            changed: Condvar::new(),
        }
    }

    fn enter(&self) {
        let mut state = self.state.lock().expect("fetch gate");
        state.arrived += 1;
        self.changed.notify_all();
        while !state.released {
            state = self.changed.wait(state).expect("fetch gate");
        }
    }

    fn wait_for_arrivals(&self, want: usize, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self.state.lock().expect("fetch gate");
        loop {
            if state.arrived >= want {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (guard, _) = self
                .changed
                .wait_timeout(state, deadline - now)
                .expect("fetch gate");
            state = guard;
        }
    }

    fn arrived(&self) -> usize {
        self.state.lock().expect("fetch gate").arrived
    }

    fn release(&self) {
        let mut state = self.state.lock().expect("fetch gate");
        state.released = true;
        self.changed.notify_all();
    }
}

/// A fetcher whose GETs wait at the gate before answering. It records the
/// URLs it saw, like `SlowFetcher`.
struct GatedFetcher {
    gate: FetchGate,
    calls: Mutex<Vec<String>>,
}

impl GatedFetcher {
    fn new() -> Self {
        Self {
            gate: FetchGate::new(),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().expect("call journal").clone()
    }
}

impl BytesFetcher for GatedFetcher {
    fn get(&self, url: &str) -> std::result::Result<Vec<u8>, DispatchError> {
        self.calls
            .lock()
            .expect("call journal")
            .push(url.to_owned());
        self.gate.enter();
        Ok(url.as_bytes().to_vec())
    }
}

#[test]
fn prefetching_fetcher_overlaps_master_and_stamp() {
    let inner = Arc::new(GatedFetcher::new());
    let fetcher = Arc::new(PrefetchingFetcher::new(Arc::clone(&inner)));
    let start = Instant::now();
    // The master GET runs on its own thread because it blocks at the gate
    // until the stamp arrival is observed. This thread waits for both
    // arrivals, then releases the gate unconditionally — before joining or
    // asserting — so a missing arrival cannot hang the test. Reaching two
    // arrivals while both GETs are still held is the overlap proof: with
    // no prefetch the master GET would sit at the gate alone and the wait
    // would time out. The wall bound is a loose backstop: gated GETs
    // answer at once after release, so a multi-second total would mean
    // the wrapper serialized or stalled somewhere after arrival.
    let (both_arrived, at_gate, master) = std::thread::scope(|scope| {
        let master_fetcher = Arc::clone(&fetcher);
        let master = scope.spawn(move || master_fetcher.get(MASTER));
        let both_arrived = inner.gate.wait_for_arrivals(2, Duration::from_secs(5));
        let at_gate = inner.gate.arrived();
        inner.gate.release();
        let master = master.join().expect("master thread");
        (both_arrived, at_gate, master)
    });
    let master = master.expect("master bytes");
    let stamp = fetcher.get(STAMP).expect("stamp bytes");
    let wall = start.elapsed();
    assert!(
        both_arrived,
        "both GETs arrived at the gate together (only {at_gate} arrived)"
    );
    assert_eq!(at_gate, 2, "both GETs were held at the gate at once");
    assert_eq!(master, MASTER.as_bytes());
    assert_eq!(stamp, STAMP.as_bytes());
    assert!(
        wall < Duration::from_secs(5),
        "loose backstop only: the released GETs should settle promptly: {wall:?}"
    );
    let mut calls = inner.calls();
    calls.sort_unstable();
    assert_eq!(calls, [MASTER.to_owned(), STAMP.to_owned()]);
}

#[test]
fn prefetching_fetcher_keeps_master_error_ahead_of_stamp_error() {
    let mut inner = SlowFetcher::new(Duration::from_millis(20));
    inner
        .failures
        .insert(MASTER.to_owned(), "master down".to_owned());
    inner
        .failures
        .insert(STAMP.to_owned(), "stamp down".to_owned());
    let inner = Arc::new(inner);
    let fetcher = PrefetchingFetcher::new(Arc::clone(&inner));
    let master_error = fetcher.get(MASTER).expect_err("master fails");
    let stamp_error = fetcher.get(STAMP).expect_err("stamp fails");
    assert!(format!("{master_error}").contains("master down"));
    assert!(format!("{stamp_error}").contains("stamp down"));
    let mut calls = inner.calls();
    calls.sort_unstable();
    assert_eq!(calls, [MASTER.to_owned(), STAMP.to_owned()]);
}

#[test]
fn load_dispatch_keys_reports_the_master_error_first_through_the_wrapper() {
    // No URL is served, so both metadata GETs fail. The wrapper must not turn
    // the stamp's failure into the reported cause.
    let fetcher = PrefetchingFetcher::new(Arc::new(MemoryFetcher(HashMap::new())));
    let err = load_dispatch_keys(Region::Hk4eGlobal, "7.2.0", &fetcher)
        .err()
        .expect("the master key cannot be read");
    let chain = format!("{err}");
    assert!(chain.contains("config_master.json"), "{chain}");
    assert!(!chain.contains("stamp.json"), "{chain}");
}

#[test]
fn prefetching_fetcher_only_prefetches_the_stamp_url() {
    let inner = Arc::new(SlowFetcher::new(Duration::ZERO));
    let fetcher = PrefetchingFetcher::new(Arc::clone(&inner));
    let other = "https://example.test/dispatcher";
    let body = fetcher.get(other).expect("other URL delegates");
    assert_eq!(body, other.as_bytes());
    assert_eq!(inner.calls(), [other.to_owned()]);
}
