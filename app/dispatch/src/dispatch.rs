//! The query itself: injectable GETs, decrypt, decode and `DispatchInfo`.
//!
//! One call takes a biz and the version from `metadata.rs` (`meta.latest`, not
//! a pre-repair local version), plus the two transport seams. It returns the
//! typed value the later phases consume. There is no HTTP client here, no
//! manifest fetch and no file or marker write: those belong to the fetch and
//! repair phases.

use crate::crypto::decode_base64;
use crate::metadata::{DispatcherKeys, KeyCandidate, SeedCandidate, load_dispatch_keys_with_pin};
use crate::proto::{
    DescriptorRow, WireValue, parse_base_revision, parse_descriptor, parse_dispatch_protobuf,
    walk_fields,
};
use crate::url::{build_dispatcher_url, query_version, validate_dispatcher_url};
use crate::{DispatchError, Result};
use girpr_model::Region;
use girpr_request_url::{AppendPathError, append_path_segments};
use serde_json::Value;

/// Plain GET of a metadata or dispatcher URL. Implemented by the caller; tests
/// supply recorded/injected bytes and never open a socket.
pub trait BytesFetcher {
    fn get(&self, url: &str) -> Result<Vec<u8>>;
}

impl<F> BytesFetcher for F
where
    F: Fn(&str) -> Result<Vec<u8>>,
{
    fn get(&self, url: &str) -> Result<Vec<u8>> {
        self(url)
    }
}

/// The second GET of `{client_game_res_url}/StandaloneWindows64/base_revision`.
pub trait BaseRevisionFetcher {
    fn get(&self, url: &str) -> Result<String>;
}

impl<F> BaseRevisionFetcher for F
where
    F: Fn(&str) -> Result<String>,
{
    fn get(&self, url: &str) -> Result<String> {
        self(url)
    }
}

/// Which manifest a [`ManifestDescriptor`] mirrors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestKind {
    Res,
    Data,
    Silence,
}

impl ManifestKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Res => "res",
            Self::Data => "data",
            Self::Silence => "silence_data",
        }
    }
}

/// One mirrored manifest: its fetch URL and the MD5/size gate from the
/// descriptor NDJSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestDescriptor {
    pub kind: ManifestKind,
    pub url: String,
    pub expected_md5: String,
    pub expected_size: u64,
    pub mirror_rel: String,
}

/// The public result of a successful dispatcher query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchInfo {
    pub game_version: String,
    pub channel_name: String,
    pub server_name: String,
    pub codename: String,
    pub res_revision: u64,
    pub data_revision: u64,
    pub silence_revision: u64,
    pub audio_revision: u64,
    pub res_hash: String,
    pub data_hash: String,
    pub silence_hash: String,
    pub audio_hash: String,
    pub client_game_res_url: String,
    pub client_design_data_url: String,
    pub client_silence_data_url: String,
    pub client_audio_assets_url: String,
    pub manifest_digests: [ManifestDescriptor; 3],
}

/// The two inputs that are not values from the metadata leaf.
pub struct DispatchQuery<'a> {
    pub biz: Region,
    /// `meta.latest`, e.g. `7.2.0`. Never the pre-repair local version.
    pub latest: &'a str,
}

/// Parse a version component that is a non-empty run of ASCII digits.
///
/// Leading zeros are accepted (`"07"` is seven), matching ordinary integer
/// parsing; an empty component, a sign, or any non-digit is not a numeric
/// component. This is the one numeric rule shared by [`minor_version`] and
/// the pinned-seed lookup, so the two never disagree about what a component
/// means.
pub(crate) fn parse_numeric_component(component: &str) -> Option<u64> {
    if component.is_empty() || !component.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    component.parse::<u64>().ok()
}

/// Split off the numeric `<major>.<minor>` part of a version string.
///
/// The server spells the same version `7.2_live`, so comparing the whole string
/// to a query's `7.2.0` would be a false disagreement. A suffix after the
/// minor digits is therefore ignored here; the queried version that feeds
/// the seed lookup is held to the stricter whole-string shape there.
pub fn minor_version(version: &str) -> Option<(u64, u64)> {
    let mut parts = version.split('.');
    let major = parse_numeric_component(parts.next()?)?;
    let minor_field = parts.next()?;
    let leading: String = minor_field
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    let minor = parse_numeric_component(&leading)?;
    Some((major, minor))
}

/// A real minor-version disagreement is a metadata failure.
pub fn check_minor_version(queried: &str, response: &str) -> Result<()> {
    let want = minor_version(queried).ok_or_else(|| {
        DispatchError::Metadata(format!("queried version {queried:?} has no minor number"))
    })?;
    let got = minor_version(response).ok_or_else(|| {
        DispatchError::Metadata(format!("response version {response:?} has no minor number"))
    })?;
    if want != got {
        return Err(DispatchError::Version {
            queried: queried.to_owned(),
            response: response.to_owned(),
        });
    }
    Ok(())
}

/// Codename authority.
///
/// The response's codename is the channel identity the response carries:
/// `hk4e_global` for global, `hk4e_cn` for CN and (currently) also for
/// Bilibili. Field 2 is deliberately *not* consulted: Collapse's
/// `GenshinGateway.proto` names it `ServerProtoPort`, and live probes show it
/// changing between identical global queries while the codename, version and
/// revisions stay fixed. The request host and query tuple are pinned by
/// `metadata.rs`/`url.rs`; they are inputs, not signals read back from the
/// response, so there is no second channel assertion to make here.
pub fn check_response_codename(biz: Region, codename: &str) -> Result<()> {
    let accepted = match biz {
        Region::Hk4eGlobal => codename == "hk4e_global",
        Region::Hk4eCn => codename == "hk4e_cn",
        Region::Hk4eBilibili => codename == "hk4e_cn" || codename == "hk4e_bilibili",
    };
    if !accepted {
        return Err(DispatchError::Channel(format!(
            "codename {codename:?} does not match {biz}"
        )));
    }
    Ok(())
}

/// A revision hash becomes part of one `output_<revision>_<hash>` path
/// segment, so it must be a single non-empty hex token: no fixed length is
/// imposed (recorded hashes vary), but a separator or dot in it would split
/// that segment and move the derived prefix elsewhere on the CDN host.
fn validate_revision_hash(hash: &str, name: &str) -> Result<()> {
    if hash.is_empty() || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(DispatchError::Proto(format!(
            "{name} is not a non-empty hex token: {hash:?}"
        )));
    }
    Ok(())
}

/// Validate a CDN base taken from the dispatcher response with the same
/// hygiene the hand-built dispatcher URL gets: `https` only, a real host,
/// and no user info, port, query or fragment in either the parsed URL or
/// the raw authority (URL normalization drops an empty user name and an
/// explicit default port, so the raw spelling is checked too). The raw
/// path must also carry no `.`/`..` segment — including the percent-encoded
/// and backslash spellings — because parsing would silently normalize one
/// away and move every derived URL to a different prefix. Returns the base
/// with trailing slashes trimmed, as before.
fn validated_cdn_base(base: &str, name: &str) -> Result<String> {
    let reject = |why: String| DispatchError::Metadata(format!("{name} CDN base {why}: {base:?}"));
    if base.is_empty() {
        return Err(DispatchError::Metadata(format!(
            "missing {name} in dispatcher response"
        )));
    }
    if base
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return Err(reject(
            "contains whitespace, a control or a backslash".into(),
        ));
    }
    let parsed = url::Url::parse(base).map_err(|e| reject(format!("is not absolute: {e}")))?;
    if parsed.scheme() != "https" {
        return Err(reject("is not https".into()));
    }
    if parsed.host_str().is_none_or(str::is_empty) || parsed.path_segments().is_none() {
        return Err(reject("has no host".into()));
    }
    let authority = base
        .split_once("://")
        .map(|(_, rest)| {
            let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            &rest[..end]
        })
        .ok_or_else(|| reject("has no authority".into()))?;
    if authority.contains('@') || authority.contains(':') {
        return Err(reject("carries user info or a port".into()));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.port().is_some() {
        return Err(reject("carries user info or a port".into()));
    }
    if parsed.query().is_some() {
        return Err(reject("carries a query".into()));
    }
    if parsed.fragment().is_some() {
        return Err(reject("carries a fragment".into()));
    }
    // The path as spelled, before parsing normalizes dot segments away:
    // reject a `.`/`..` segment in any spelling, and an encoded separator
    // that a downstream decoder could turn back into one.
    let raw_path = base
        .split_once("://")
        .map(|(_, rest)| {
            let start = rest.find('/').unwrap_or(rest.len());
            &rest[start..]
        })
        .unwrap_or_default();
    for segment in raw_path.split('/') {
        if segment.is_empty() {
            continue;
        }
        let lowered = segment.to_ascii_lowercase();
        let folded = lowered.replace("%2e", ".");
        if folded == "." || folded == ".." || lowered.contains("%2f") || lowered.contains("%5c") {
            return Err(reject("contains a dot or encoded-separator segment".into()));
        }
    }
    Ok(base.trim_end_matches('/').to_owned())
}

/// Append path segments to a CDN base through the shared leaf, so separators
/// and escaping stay the library's job rather than a second string URL grammar.
/// This call site keeps its own `DispatchError` wording.
fn cdn_url<'a>(base: &str, segments: impl IntoIterator<Item = &'a str>) -> Result<String> {
    append_path_segments(base, segments).map_err(|e| match e {
        AppendPathError::Parse(err) => {
            DispatchError::Metadata(format!("CDN base URL is not absolute: {base:?}: {err}"))
        }
        AppendPathError::OpaquePath => {
            DispatchError::Metadata(format!("CDN base URL has an opaque path: {base:?}"))
        }
    })
}

fn descriptor(
    kind: ManifestKind,
    row: DescriptorRow,
    url: String,
    exe_stem: &str,
) -> ManifestDescriptor {
    ManifestDescriptor {
        kind,
        url,
        expected_md5: row.md5,
        expected_size: row.file_size,
        mirror_rel: format!(
            "{exe_stem}_Data/Persistent/{}_versions_persist",
            kind.as_str()
        ),
    }
}

/// Unwrap the dispatcher envelope's `content` string.
///
/// The envelope must also carry a `sign` string: it is required to be a
/// non-empty base64 value, but its value is *not* verified. No server
/// verification key and no signed-bytes definition exist in this crate (the
/// reference dispatcher handling models only `content`), so a mismatch
/// cannot be detected here; presence must not be read as authenticity. The
/// gates that do apply to the decrypted body are the PKCS#1 block checks,
/// the minor-version comparison and the codename authority.
fn envelope_content(body: &[u8]) -> Result<String> {
    let value: Value = serde_json::from_slice(body)
        .map_err(|e| DispatchError::Proto(format!("bad dispatcher envelope JSON: {e}")))?;
    let mut keys = value
        .as_object()
        .ok_or_else(|| DispatchError::Proto("dispatcher envelope is not an object".into()))?
        .keys()
        .collect::<Vec<_>>();
    keys.sort_unstable();
    if keys != ["content", "sign"] {
        return Err(DispatchError::Proto(format!(
            "dispatcher envelope keys are {keys:?}, expected content and sign"
        )));
    }
    // Shape only (see the doc above): the key is already required by the
    // exact-key check, so a missing, non-string, empty or non-base64 value
    // is a malformed envelope rather than an unverifiable one.
    let sign = value
        .get("sign")
        .and_then(Value::as_str)
        .filter(|sign| !sign.is_empty())
        .ok_or_else(|| DispatchError::Proto("dispatcher envelope has no sign string".into()))?;
    decode_base64(sign)
        .map_err(|_| DispatchError::Proto("dispatcher envelope sign is not base64".into()))?;
    value
        .get("content")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| DispatchError::Proto("dispatcher envelope has no content string".into()))
}

/// Full dispatcher query: unwrap keys, build the URL, decrypt, decode, check
/// version/channel, derive the four CDN prefixes and the three descriptors.
pub fn query_dispatch<F, B>(
    params: DispatchQuery<'_>,
    fetcher: &F,
    base_revision: &B,
) -> Result<DispatchInfo>
where
    F: BytesFetcher,
    B: BaseRevisionFetcher,
{
    query_dispatch_with_master_pin(params, fetcher, base_revision, true)
}

/// The offline-test seam behind [`query_dispatch`]. `pin` is always true in
/// the product path; tests with a synthetic master key pass `false`.
pub fn query_dispatch_with_master_pin<F, B>(
    params: DispatchQuery<'_>,
    fetcher: &F,
    base_revision: &B,
    pin: bool,
) -> Result<DispatchInfo>
where
    F: BytesFetcher,
    B: BaseRevisionFetcher,
{
    let keys = load_dispatch_keys_with_pin(params.biz, params.latest, fetcher, pin)?;
    // Try the piggyback candidates generically: seed-major (pinned →
    // Collapse → Starward), key-minor (Collapse → Starward), each
    // candidate already deduplicated at load, so the common case
    // (pinned == live seed, one distinct key) is exactly one attempt as
    // before, while a stale tier degrades to the next with a logged
    // warning instead of failing the run. A new source joins the order
    // by appending its candidates at load; this loop needs no change.
    // If every combination fails, the last attempt's error — which names
    // the final seed tried — is the one returned.
    let attempts: Vec<(&SeedCandidate, &KeyCandidate)> = keys
        .seed_candidates
        .iter()
        .flat_map(|seed| keys.key_candidates.iter().map(move |key| (seed, key)))
        .collect();
    let last_index = attempts.len().saturating_sub(1);
    let mut last_err: Option<DispatchError> = None;
    for (index, (seed_candidate, key_candidate)) in attempts.into_iter().enumerate() {
        match query_with_seed(
            &params,
            fetcher,
            base_revision,
            &keys,
            seed_candidate,
            key_candidate,
        ) {
            Ok(info) => return Ok(info),
            Err(err) => {
                if index < last_index {
                    tracing::warn!(
                        biz = %params.biz,
                        version = %params.latest,
                        seed_source = %seed_candidate.source,
                        seed = %seed_candidate.seed,
                        key_source = %key_candidate.source,
                        error = %err,
                        "dispatcher attempt failed; trying next seed/key candidate"
                    );
                }
                last_err = Some(err);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| {
        DispatchError::Metadata(format!(
            "no dispatcher seed/key candidates for {} version {:?}",
            params.biz, params.latest
        ))
    }))
}

/// Build the failure for a decrypted response with no root tag 3
/// (`GatewayProperties`), distinguishing the server's error stub from a
/// merely unexpected body.
///
/// Live evidence (game 7.3.0 roll): for a `(version, dispatchSeed)` pair
/// the server does not recognize — a stale seed after a game-version
/// roll, before any publisher has pushed the new seed — `query_cur_region`
/// still answers HTTP 200 with a single RSA block that decrypts cleanly
/// to a tiny stub instead of region data: root field 1 (a retcode-shaped
/// varint; `1` for an unrecognized seed) and, for a retired version,
/// root field 2 carrying a human-readable notice ("Version update
/// found. Please start the launcher…"). Neither stub carries field 3,
/// so the bare "no root tag 3" wording reads like a schema change when
/// it is really a seed-coverage problem. Detecting root fields 1/2 here
/// names that cause (and echoes the server's own message when it sends
/// one) while keeping the attempted biz/version/seed in the report; any
/// other field shape keeps the generic wording with the root field list
/// and sizes, so a genuinely changed or garbled payload stays visible
/// as such.
fn missing_root_properties_error(
    plaintext: &[u8],
    ciphertext_len: usize,
    biz: Region,
    latest: &str,
    seed: &str,
) -> DispatchError {
    let fields = walk_fields(plaintext).unwrap_or_default();
    let mut retcode: Option<u64> = None;
    let mut server_message: Option<String> = None;
    let mut root_fields: Vec<u32> = Vec::new();
    for (field, value) in &fields {
        if !root_fields.contains(field) {
            root_fields.push(*field);
        }
        match (field, value) {
            (1, WireValue::Varint(code)) if retcode.is_none() => retcode = Some(*code),
            (2, WireValue::Bytes(bytes)) if server_message.is_none() => {
                let text: String = String::from_utf8_lossy(bytes)
                    .chars()
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .take(200)
                    .collect();
                let text = text.trim().to_owned();
                if !text.is_empty() {
                    server_message = Some(text);
                }
            }
            _ => {}
        }
    }
    if retcode.is_some() || server_message.is_some() {
        let mut detail = String::new();
        if let Some(code) = retcode {
            detail.push_str(&format!("root field 1 (retcode) = {code}"));
        }
        if let Some(message) = &server_message {
            if !detail.is_empty() {
                detail.push_str("; ");
            }
            detail.push_str(&format!("root field 2 message = {message:?}"));
        }
        return DispatchError::Proto(format!(
            "dispatcher returned an error stub instead of region data for {biz} \
             version {latest:?} with dispatchSeed {seed:?}: {detail}; the seed is \
             not recognized for this version (stale or missing seed after a \
             game-version roll) and the response has no root tag 3"
        ));
    }
    DispatchError::Proto(format!(
        "dispatcher response has no root tag 3 for {biz} version {latest:?} \
         with dispatchSeed {seed:?} (root fields {root_fields:?}, plaintext \
         {} bytes, ciphertext {ciphertext_len} bytes)",
        plaintext.len()
    ))
}

/// One dispatcher attempt with an explicit seed/key candidate pair: build
/// and validate the URL, query, decrypt, decode, check version/channel
/// and derive the CDN prefixes and manifest descriptors. The caller
/// decides which candidate pair an attempt uses, in priority order.
fn query_with_seed<F, B>(
    params: &DispatchQuery<'_>,
    fetcher: &F,
    base_revision: &B,
    keys: &DispatcherKeys,
    seed_candidate: &SeedCandidate,
    key_candidate: &KeyCandidate,
) -> Result<DispatchInfo>
where
    F: BytesFetcher,
    B: BaseRevisionFetcher,
{
    let version = query_version(params.biz, params.latest);
    let url = build_dispatcher_url(&keys.template, keys.host, &version, &seed_candidate.seed)?;
    validate_dispatcher_url(&url, params.biz, &version, &seed_candidate.seed)?;

    let body = fetcher
        .get(&url)
        .map_err(|e| DispatchError::Transport(format!("dispatcher query: {e}")))?;
    let ciphertext = decode_base64(&envelope_content(&body)?)?;
    let plaintext =
        crate::decrypt_pkcs1_blocks(&key_candidate.key, &ciphertext, key_candidate.block_bytes)?;
    let (response, _opaque) = parse_dispatch_protobuf(&plaintext)?;
    let Some(props) = response.properties else {
        return Err(missing_root_properties_error(
            &plaintext,
            ciphertext.len(),
            params.biz,
            params.latest,
            &seed_candidate.seed,
        ));
    };
    let res_ver = props.res_version_properties.as_ref().ok_or_else(|| {
        DispatchError::Proto("dispatcher response has no properties tag 22".into())
    })?;

    check_minor_version(params.latest, &props.game_version)?;
    if !res_ver.version.is_empty() {
        check_minor_version(params.latest, &res_ver.version)?;
    }
    check_response_codename(params.biz, &props.codename)?;

    let res_base = validated_cdn_base(&props.repo_res_version_url, "RepoResVersionURL")?;
    let data_base = validated_cdn_base(&props.repo_design_data_url, "RepoDesignDataURL")?;
    validate_revision_hash(&res_ver.res_hash, "RepoResVersion hash")?;
    validate_revision_hash(&props.data_hash, "RepoDesignData hash")?;
    validate_revision_hash(&props.silence_hash, "RepoDesignDataSilence hash")?;
    let res_out = format!("output_{}_{}", res_ver.res_revision, res_ver.res_hash);
    let client_game_res_url = cdn_url(&res_base, [res_out.as_str(), "client"])?;
    let data_out = format!("output_{}_{}", props.data_revision, props.data_hash);
    let client_design_data_url = cdn_url(&data_base, [data_out.as_str(), "client", "General"])?;
    let silence_out = format!("output_{}_{}", props.silence_revision, props.silence_hash);
    let client_silence_data_url = cdn_url(
        &data_base,
        [silence_out.as_str(), "client_silence", "General"],
    )?;

    let base_revision_url = cdn_url(
        &client_game_res_url,
        ["StandaloneWindows64", "base_revision"],
    )?;
    let revision_body = base_revision.get(&base_revision_url).map_err(|e| {
        DispatchError::Transport(format!("base_revision GET {base_revision_url}: {e}"))
    })?;
    let (audio_revision, audio_hash) = parse_base_revision(&revision_body)?;
    let audio_out = format!("output_{audio_revision}_{audio_hash}");
    let client_audio_assets_url = cdn_url(&res_base, [audio_out.as_str(), "client"])?;

    let res_row = parse_descriptor(&res_ver.res_descriptor)?;
    let data_row = parse_descriptor(&props.data_descriptor)?;
    let silence_row = parse_descriptor(&props.silence_descriptor)?;
    let res_url = cdn_url(
        &client_game_res_url,
        ["StandaloneWindows64", res_row.remote_name.as_str()],
    )?;
    let data_url = cdn_url(
        &client_design_data_url,
        ["AssetBundles", data_row.remote_name.as_str()],
    )?;
    let silence_url = cdn_url(
        &client_silence_data_url,
        ["AssetBundles", silence_row.remote_name.as_str()],
    )?;
    let manifest_digests = [
        descriptor(ManifestKind::Res, res_row, res_url, &keys.exe_stem),
        descriptor(ManifestKind::Data, data_row, data_url, &keys.exe_stem),
        descriptor(
            ManifestKind::Silence,
            silence_row,
            silence_url,
            &keys.exe_stem,
        ),
    ];

    Ok(DispatchInfo {
        game_version: props.game_version,
        channel_name: keys.channel_prefix.to_owned(),
        server_name: props.server_name,
        codename: props.codename,
        res_revision: res_ver.res_revision,
        data_revision: props.data_revision,
        silence_revision: props.silence_revision,
        audio_revision,
        res_hash: res_ver.res_hash.clone(),
        data_hash: props.data_hash.clone(),
        silence_hash: props.silence_hash.clone(),
        audio_hash,
        client_game_res_url,
        client_design_data_url,
        client_silence_data_url,
        client_audio_assets_url,
        manifest_digests,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cdn_base_accepts_the_recorded_shapes() {
        for (base, trimmed) in [
            (
                "https://autopatchhk.yuanshen.com/client_game_res/7.2_live",
                "https://autopatchhk.yuanshen.com/client_game_res/7.2_live",
            ),
            ("https://cdn.test/base/", "https://cdn.test/base"),
            ("https://cdn.test", "https://cdn.test"),
        ] {
            assert_eq!(
                validated_cdn_base(base, "RepoResVersionURL").expect("legitimate base"),
                trimmed,
                "{base:?}"
            );
        }
    }

    #[test]
    fn cdn_base_refuses_hostile_spellings() {
        for base in [
            "",
            "http://cdn.test/base",
            "https://user:pw@cdn.test/base",
            "https://@cdn.test/base",
            "https://cdn.test:8443/base",
            "https://cdn.test:443/base",
            "https://cdn.test/base?x=1",
            "https://cdn.test/base#frag",
            "https://cdn.test/base/../escape",
            "https://cdn.test/base/./escape",
            "https://cdn.test/base/%2e%2e/escape",
            "https://cdn.test/base/%2E%2E/escape",
            "https://cdn.test/base/%2e/escape",
            "https://cdn.test/base%2fescape",
            "https://cdn.test/base%5cescape",
            "https://cdn.test\\base",
            " https://cdn.test/base",
            "//cdn.test/base",
        ] {
            let err = validated_cdn_base(base, "RepoResVersionURL").expect_err("hostile CDN base");
            assert!(
                matches!(err, DispatchError::Metadata(_)),
                "{base:?} must be a metadata failure: {err:?}"
            );
        }
    }

    #[test]
    fn envelope_sign_is_shape_checked_only() {
        let good = br#"{"content":"eA==","sign":"AAAA"}"#;
        assert_eq!(
            envelope_content(&good[..]).expect("well-shaped envelope"),
            "eA=="
        );
        for body in [
            br#"{"content":"eA=="}"#.as_slice(),
            br#"{"content":"eA==","sign":42}"#.as_slice(),
            br#"{"content":"eA==","sign":""}"#.as_slice(),
            br#"{"content":"eA==","sign":"not base64!"}"#.as_slice(),
        ] {
            let err = envelope_content(body).expect_err("malformed sign shape");
            assert!(
                matches!(err, DispatchError::Proto(_)),
                "{body:?} must be a protobuf failure: {err:?}"
            );
        }
    }
}
