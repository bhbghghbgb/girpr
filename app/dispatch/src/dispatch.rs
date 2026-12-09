//! The query itself: injectable GETs, decrypt, decode and `DispatchInfo`.
//!
//! One call takes a biz and the version from `metadata.rs` (`meta.latest`, not
//! a pre-repair local version), plus the two transport seams. It returns the
//! typed value the later phases consume. There is no HTTP client here, no
//! manifest fetch and no file or marker write: those belong to the fetch and
//! repair phases.

use crate::crypto::decode_base64;
use crate::metadata::load_dispatch_keys_with_pin;
use crate::proto::{DescriptorRow, parse_base_revision, parse_descriptor, parse_dispatch_protobuf};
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

fn trimmed_url(base: &str, name: &str) -> Result<String> {
    if base.is_empty() {
        return Err(DispatchError::Metadata(format!(
            "missing {name} in dispatcher response"
        )));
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
    let version = query_version(params.biz, params.latest);
    let url = build_dispatcher_url(&keys.template, keys.host, &version, &keys.seed)?;
    validate_dispatcher_url(&url, params.biz, &version, &keys.seed)?;

    let body = fetcher
        .get(&url)
        .map_err(|e| DispatchError::Transport(format!("dispatcher query: {e}")))?;
    let ciphertext = decode_base64(&envelope_content(&body)?)?;
    let plaintext = crate::decrypt_pkcs1_blocks(&keys.key, &ciphertext, keys.block_bytes)?;
    let (response, _opaque) = parse_dispatch_protobuf(&plaintext)?;
    let props = response
        .properties
        .ok_or_else(|| DispatchError::Proto("dispatcher response has no root tag 3".into()))?;
    let res_ver = props.res_version_properties.as_ref().ok_or_else(|| {
        DispatchError::Proto("dispatcher response has no properties tag 22".into())
    })?;

    check_minor_version(params.latest, &props.game_version)?;
    if !res_ver.version.is_empty() {
        check_minor_version(params.latest, &res_ver.version)?;
    }
    check_response_codename(params.biz, &props.codename)?;

    let res_base = trimmed_url(&props.repo_res_version_url, "RepoResVersionURL")?;
    let data_base = trimmed_url(&props.repo_design_data_url, "RepoDesignDataURL")?;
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
