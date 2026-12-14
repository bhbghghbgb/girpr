use std::time::Duration;

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use girpr_hyp_wire::{USER_AGENT, deserialize_number_from_string};
// The same 408/429/5xx rule the blob and persistent paths already use. JSON
// routes keep their own call-site policy for what it means to retry one: the
// existing five-attempt loop is the whole budget.
use girpr_retry::should_retry_status;
// Kept public at this path: the repair facade and its fixtures import the
// classifier from `hyp`, even though the definition lives in the wire leaf.
pub use girpr_hyp_wire::terminal_retcode;

use crate::bounded::{CappedReadError, HeaderWaitError, await_response_headers, read_capped_body};
use crate::retry::{
    BackoffPolicy, Retry, retry, retry_after, retry_with, send_failure, status_failure,
};
use girpr_model::region::Region as Biz;
use girpr_model::region::{CHANNEL_ENDPOINT, Host};
use girpr_request_url::build_query_url;

/// How long to wait for a TCP/TLS connection to a HYP or Sophon endpoint.
///
/// A connection that cannot be established must yield to the retry loop instead
/// of stalling until the OS TCP timeout (minutes). Captured requests complete
/// end to end in a few seconds, so ten seconds just for the handshake is
/// generous.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Hard ceiling on a buffered JSON wrapper body.
///
/// Wrapper answers are small — config and branch lists, build descriptors
/// naming a handful of manifests, a deprecated-path list — a few KiB in
/// practice. One mebibyte leaves orders of magnitude of headroom over that
/// shape while keeping a hostile or broken origin's body a bounded
/// allocation: the capped read refuses the piece that crosses the ceiling as
/// the bytes arrive, where the time bound alone would let a fast origin
/// stream far past it inside the deadline window.
const MAX_JSON_BODY_BYTES: usize = 1 << 20;

/// Bounded deadline for a buffered JSON wrapper body read.
///
/// `tokio::time::timeout` wraps the whole capped read once: this is a
/// **deadline on these small buffered bodies**, not a resetting per-byte idle
/// timer and not a client-wide total request timeout. A body that trickles one
/// byte every 29 s still hits it. That is intended — HYP/Sophon wrapper answers
/// are a few KiB and must resolve inside the retry budget — while large chunk
/// and manifest bodies go through `sophon::stream`, where the streamed-body
/// deadlines scale with each body's own wire cap instead of this fixed
/// window. The name is kept for continuity; the bound here is a fixed window
/// from the start of the read. The same window also bounds the wait for
/// response headers at each `send()` (see
/// [`crate::bounded::await_response_headers`]), so an origin that accepts the
/// connection and never answers ends the attempt at the same bound instead
/// of holding it open.
const JSON_BODY_IDLE: Duration = Duration::from_secs(30);

/// Kept-alive connections per host when the caller has no concurrency to size
/// against. One client serves the API, the manifests and the chunk host; a
/// caller with many files in flight passes its own cap instead.
pub const DEFAULT_MAX_IDLE_PER_HOST: usize = 16;

/// Minimal HYP client (Starward parity): getGameConfigs / getGameBranches /
/// getBuild (latest + local) / getPatchBuild / getGameDeprecatedFileConfigs.
/// Endpoint shapes follow `HoYoPlayClient` (hyp vs sophon bases, `launcher_id` +
/// `language` query): `BuildHypUrl` / `BuildSophonUrl` and the
/// `GetGameSophon*BuildAsync` builders in
/// `reference-projects/Starward/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs`
/// @ `ae5fcf9759289d86950ec486cf0daeb9a73616cc`.
/// Request URLs are logged verbatim at debug.
pub struct HypClient {
    client: reqwest::Client,
    hyp_base: reqwest::Url,
    sophon_base: reqwest::Url,
    launcher_id: &'static str,
    game_id: &'static str,
    /// Per-launcher `channel`/`sub_channel` query values, from
    /// [`Biz::channel_tuple`]. Only `getGameDeprecatedFileConfigs` uses them.
    channel: &'static str,
    sub_channel: &'static str,
    /// Retry wait policy: production uses exponential backoff with jitter,
    /// tests use [`BackoffPolicy::none`] so retries are instant.
    backoff: BackoffPolicy,
    /// Deadline for the two buffered JSON body reads and for the wait for
    /// response headers at each send. Production uses [`JSON_BODY_IDLE`];
    /// the field exists so a test can stall a loopback body or headers and
    /// exercise the deadline in milliseconds. It bounds the small buffered
    /// bodies only; streamed downloads carry their own size-scaled deadlines.
    json_body_idle: Duration,
    /// Byte ceiling for the two buffered JSON body reads, enforced as the
    /// pieces arrive by [`crate::bounded::read_capped_body`]. Production uses
    /// [`MAX_JSON_BODY_BYTES`]; the field exists so a test can shrink the
    /// ceiling instead of streaming a mebibyte to cross it. It bounds the
    /// small buffered bodies only — never a streamed download.
    json_body_max: usize,
}

/// The generic JSON envelope, with the payload kept as an untyped value.
///
/// Both JSON routes read `retcode` from this shape first: a non-zero retcode
/// is classified — terminal, `-202` not-found, or worth another attempt —
/// without the payload agreeing with the caller's `T` first, exactly as the
/// HYP node route below already did. `data` is optional here: a `retcode:0`
/// body with no data is the API's "nothing here" answer, mapped by the Sophon
/// caller to its not-found marker, and only a `retcode:0` payload is ever
/// deserialized into `T`.
type NodeWrapper = girpr_hyp_wire::Envelope<Option<serde_json::Value>>;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GameIdRef {
    pub id: String,
    pub biz: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GameConfig {
    #[serde(default)]
    pub exe_file_name: String,
    #[serde(default)]
    pub audio_pkg_scan_dir: String,
    #[serde(default)]
    pub audio_pkg_res_dir: String,
    #[serde(default)]
    pub audio_pkg_cache_dir: String,
    #[serde(default)]
    pub default_download_mode: String,
    #[serde(default)]
    pub res_category_dir: String,
    #[serde(default)]
    pub blacklist_dir: String,
    #[serde(default)]
    pub enable_resource_blacklist: bool,
    #[serde(default)]
    pub game: Option<GameIdRef>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GameBranch {
    #[serde(default)]
    pub main: GameBranchPackage,
    // Read by the repair facade's metadata phase to resolve the
    // `--predownload` stage target (Phases 1-2); `None` publishes no
    // pre-download package.
    #[serde(default)]
    pub pre_download: Option<GameBranchPackage>,
}

/// Deserialize a list field that reads a JSON `null` exactly like an
/// absent list: `null` maps to the empty `Vec` (see the `categories`
/// field of [`GameBranchPackage`] for why only that field forgives it).
fn deserialize_null_as_empty<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct GameBranchPackage {
    #[serde(default)]
    pub package_id: String,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub diff_tags: Vec<String>,
    /// The package's manifest categories, when the branch payload carries
    /// them. A JSON `null`, an absent field, and `[]` all collapse to the
    /// empty list here (the manifest selection fallback trigger, see
    /// `sophon::filter`): `null` is forgiven for this field only. That
    /// supersedes the earlier parse-error decision (2026-12-15).
    /// Upstream parses `null` fine (a non-nullable `List` under STJ
    /// defaults) and then throws a `NullReferenceException` in
    /// `GetMatchedCategoryIds` (`foreach package.Categories`,
    /// `item.Scenarios.Contains`, no null guards) — a crash unlikely to
    /// be intended, deviated from deliberately. Starward
    /// `GameBranch.GameBranchPackage.Categories` in
    /// `reference-projects/Starward/src/Starward.Core/HoYoPlay/GameBranch.cs`
    /// and `GameConfigService.GetMatchedCategoryIds` in
    /// `reference-projects/Starward/src/Starward.GameInstall/GameConfigService.cs`
    /// @ `ae5fcf9759289d86950ec486cf0daeb9a73616cc`.
    #[serde(default, deserialize_with = "deserialize_null_as_empty")]
    pub categories: Vec<GameBranchCategory>,
}

/// One manifest category of a [`GameBranchPackage`]: which manifest id it
/// selects (`category_id`), the res-category field it answers to
/// (`matching_field`), its kind (`type`), and the scenarios it belongs to.
///
/// `scenarios` is an `Option` *inside* the category: upstream carries a
/// list, and girpr deliberately tolerates a JSON `null` or an absent list
/// inside one category (both read as the FULL scenario in the selection).
/// That inner tolerance is unchanged; the top-level `categories: null`
/// collapse lives on [`GameBranchPackage::categories`].
///
/// Shape and wire const spellings: `GameBranchPackageCategory` and
/// `CategoryType` / `CategoryScenario` in
/// `reference-projects/Starward/src/Starward.Core/HoYoPlay/GameBranch.cs`
/// @ `ae5fcf9759289d86950ec486cf0daeb9a73616cc`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct GameBranchCategory {
    #[serde(default)]
    pub category_id: String,
    #[serde(default)]
    pub matching_field: String,
    #[serde(rename = "type", default)]
    pub category_type: String,
    #[serde(default)]
    pub scenarios: Option<Vec<String>>,
}

/// Wire spelling of a resource category's `type`.
pub const CATEGORY_TYPE_RESOURCE: &str = "CATEGORY_TYPE_RESOURCE";
/// Wire spelling of an audio category's `type`.
pub const CATEGORY_TYPE_AUDIO: &str = "CATEGORY_TYPE_AUDIO";
/// Wire spelling of the full-install scenario.
pub const CATEGORY_SCENARIO_FULL: &str = "CATEGORY_SCENARIO_FULL";
/// Wire spelling of the base-install scenario.
pub const CATEGORY_SCENARIO_BASE: &str = "CATEGORY_SCENARIO_BASE";

#[derive(Debug, Clone, Deserialize)]
pub struct ChunkBuild {
    #[serde(default)]
    pub build_id: String,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub manifests: Vec<ChunkManifestMeta>,
}

/// The identity a response declares for itself, if any.
///
/// An absent or empty field carries no identity, so there is nothing it can
/// disagree with. Callers treat that as "unchecked", not as a match.
fn declared_identity(value: Option<&str>) -> Option<&str> {
    value.filter(|v| !v.is_empty())
}

/// Return the declared identity when it is present and names something other
/// than the one the request asked for.
///
/// `requested` is the identity the run resolved for the request. An empty
/// `requested` is not an identity either (for example a branch tag the API
/// omitted), so it is not checked.
fn identity_mismatch<'a>(declared: Option<&'a str>, requested: &str) -> Option<&'a str> {
    if requested.is_empty() {
        return None;
    }
    declared_identity(declared).filter(|d| *d != requested)
}

impl GameConfig {
    /// The `game.biz` this response declares, when it disagrees with `biz`.
    ///
    /// The field is optional and may be empty; either way there is no identity
    /// to refuse.
    pub fn biz_mismatch(&self, biz: &str) -> Option<&str> {
        identity_mismatch(self.game.as_ref().map(|g| g.biz.as_str()), biz)
    }
}

impl ChunkBuild {
    /// The `tag` this response declares, when it disagrees with `tag`.
    ///
    /// An empty response tag carries no identity.
    pub fn tag_mismatch(&self, tag: &str) -> Option<&str> {
        identity_mismatch(Some(self.tag.as_str()), tag)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ChunkManifestMeta {
    #[serde(default)]
    pub category_id: String,
    // Deserialized for completeness; the manifest is selected by category id.
    #[allow(dead_code)]
    #[serde(default)]
    pub category_name: String,
    #[serde(default)]
    pub matching_field: String,
    #[serde(default)]
    pub manifest: ManifestFile,
    #[serde(default)]
    pub chunk_download: ManifestUrl,
    #[serde(default)]
    pub manifest_download: ManifestUrl,
}

/// `getPatchBuild` response: one build identity plus its patch-manifest
/// descriptors. Every field defaults so an upstream field added later cannot
/// break a client that only knows today's shape.
#[derive(Debug, Clone, Deserialize)]
pub struct PatchBuild {
    #[serde(default)]
    pub build_id: String,
    #[serde(default)]
    pub patch_id: String,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub manifests: Vec<PatchManifestMeta>,
}

/// The identity fields of a `getPatchBuild` response.
///
/// Kept separate from [`PatchBuild`] so a caller can carry the identity out of
/// one response without cloning its manifest descriptors. Every field defaults
/// upstream, so an empty string means "the server omitted it" — consumers treat
/// that as absent rather than as evidence of a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchBuildIdentity {
    pub build_id: String,
    pub patch_id: String,
    pub tag: String,
}

impl From<&PatchBuild> for PatchBuildIdentity {
    fn from(build: &PatchBuild) -> Self {
        Self {
            build_id: build.build_id.clone(),
            patch_id: build.patch_id.clone(),
            tag: build.tag.clone(),
        }
    }
}

/// One patch-manifest descriptor in a `getPatchBuild` response.
///
/// NOTE(starward-parity): the shape matches [`ChunkManifestMeta`] except for
/// `diff_download` (the patch bundle) in place of `chunk_download`. `stats` is
/// a per-tag object this tool never reads, so it is left out of the DTO and
/// ignored by serde rather than modelled — the same treatment given to the
/// download-descriptor keys this tool does not use.
#[derive(Debug, Clone, Deserialize)]
pub struct PatchManifestMeta {
    #[serde(default)]
    pub category_id: String,
    // Deserialized for completeness; the manifest is selected by category id.
    #[allow(dead_code)]
    #[serde(default)]
    pub category_name: String,
    #[serde(default)]
    pub matching_field: String,
    #[serde(default)]
    pub manifest: ManifestFile,
    #[serde(default)]
    pub diff_download: ManifestUrl,
    #[serde(default)]
    pub manifest_download: ManifestUrl,
}

/// A manifest's sizes as the API reports them.
///
/// Both sizes are hints, not promises. `uncompressed_size` is read (it sizes
/// the decode buffer) and a negative value is clamped to zero where it is used,
/// so a bogus field costs a skipped estimate or reallocation, not a failed
/// build. `compressed_size` is only deserialized; no phase reads it.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ManifestFile {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub checksum: String,
    // Deserialized for completeness; the manifest fetch uses `uncompressed_size`.
    #[allow(dead_code)]
    #[serde(default, deserialize_with = "deserialize_number_from_string")]
    pub compressed_size: i64,
    #[serde(default, deserialize_with = "deserialize_number_from_string")]
    pub uncompressed_size: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ManifestUrl {
    #[serde(default)]
    pub url_prefix: String,
    // Deserialized for completeness; only the prefix is joined with the id.
    #[allow(dead_code)]
    #[serde(default)]
    pub url_suffix: String,
    /// The download's compression declaration, normalised to a string:
    /// the API spells it as a number (`0`/`1`) in some builds and as a
    /// word (`"zstd"`) in others, and the number-or-string decoder the
    /// size fields use reads both. Empty means absent. Only the patch
    /// executor's gates read this (`diff_download`); chunk and manifest
    /// downloads ignore it exactly as they ignored the key before.
    #[serde(default, deserialize_with = "deserialize_number_from_string")]
    pub compression: String,
    /// The download's encryption declaration, same tolerant spelling and
    /// normalisation as [`Self::compression`]; empty means absent.
    #[serde(default, deserialize_with = "deserialize_number_from_string")]
    pub encryption: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DeprecatedConfig {
    #[serde(default)]
    pub deprecated_files: Vec<DeprecatedFile>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DeprecatedFile {
    #[serde(default)]
    pub name: String,
}

impl HypClient {
    /// The default constructor, kept for callers that do not override the
    /// bases.
    #[allow(dead_code)]
    pub fn new(biz: Biz) -> Result<Self> {
        let (host, _, _) = biz.endpoints();
        let (hyp_base, sophon_base) = production_bases(host)?;
        Self::new_with_bases(biz, hyp_base, sophon_base, BackoffPolicy::real())
    }

    /// Test/offline constructor: point the HYP + Sophon APIs at a mock
    /// server (e.g. `http://127.0.0.1:<port>/hyp/hyp-connect/api`). Production
    /// code must use [`HypClient::new`].
    pub fn new_with_bases(
        biz: Biz,
        hyp_base: String,
        sophon_base: String,
        backoff: BackoffPolicy,
    ) -> Result<Self> {
        Self::new_with_bases_and_idle(
            biz,
            hyp_base,
            sophon_base,
            backoff,
            DEFAULT_MAX_IDLE_PER_HOST,
        )
    }

    /// Same endpoints, with an explicit idle-pool cap. The repair pipeline
    /// derives the cap from its file concurrency so a surplus connection is
    /// returned to the pool instead of closed at high `--jobs`. This changes
    /// only the *idle* pool: the number of in-flight requests is still bounded
    /// by the caller's file/chunk windows.
    pub fn new_with_bases_and_idle(
        biz: Biz,
        hyp_base: String,
        sophon_base: String,
        backoff: BackoffPolicy,
        max_idle_per_host: usize,
    ) -> Result<Self> {
        let (_, launcher_id, game_id) = biz.endpoints();
        let (channel, sub_channel) = biz.channel_tuple();
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .pool_max_idle_per_host(max_idle_per_host)
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .context("build http client")?;
        let hyp_base = reqwest::Url::parse(&hyp_base).context("parse HYP base URL")?;
        let sophon_base = reqwest::Url::parse(&sophon_base).context("parse Sophon base URL")?;
        Ok(Self {
            client,
            hyp_base,
            sophon_base,
            launcher_id,
            game_id,
            channel,
            sub_channel,
            backoff,
            json_body_idle: JSON_BODY_IDLE,
            json_body_max: MAX_JSON_BODY_BYTES,
        })
    }

    fn hyp_base(&self) -> &str {
        // `Url` adds a trailing slash to an origin-only base; the recorded
        // endpoint spelling appends its own, so drop it here rather than
        // emitting a double slash.
        self.hyp_base.as_str().trim_end_matches('/')
    }

    fn sophon_base(&self) -> &str {
        self.sophon_base.as_str().trim_end_matches('/')
    }

    /// Build a HYP API URL.
    ///
    /// NOTE(starward-parity): `with_channel` appends the **per-launcher**
    /// `channel`/`sub_channel` (`Biz::channel_tuple`: CN `1/1`, global `1/0`,
    /// bilibili `14/0`), not a fixed pair. Only `getGameDeprecatedFileConfigs`
    /// passes it; `getGameConfigs` and `getGameBranches` do not.
    /// Starward parity: `HoYoPlayClient.BuildHypUrl` builds those URLs and
    /// `GetGameDeprecatedFileConfigAsync` appends the pair, both in
    /// `reference-projects/Starward/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs`
    /// @ `ae5fcf9759289d86950ec486cf0daeb9a73616cc`. The pair values are the
    /// `LauncherConfigModel` defaults in the same checkout
    /// (`src/Starward/Features/GameSelector/LauncherConfigModel.cs` lines
    /// 223-227 @ the same hash: miHoYo `1/1`, HoYoverse `1/0`, BiliGI
    /// `14/0`), so girpr's global `1/0` matches the new pin; there is no
    /// third `cps` element to send or discard.
    fn hyp_url(&self, api: &str, with_channel: bool) -> String {
        let mut u = format!(
            "{}/{}?launcher_id={}&language=en-us&game_ids[]={}",
            self.hyp_base(),
            api,
            self.launcher_id,
            self.game_id
        );
        if with_channel {
            u.push_str(&format!(
                "&channel={}&sub_channel={}",
                self.channel, self.sub_channel
            ));
        }
        u
    }

    async fn get_node<T: DeserializeOwned>(&self, url: &str, node: &str) -> Result<T> {
        tracing::debug!(api = "hyp", url = %url, "GET");
        let deadline = self.json_body_idle;
        let max_body = self.json_body_max;
        retry(5, &self.backoff, |attempt| async move {
            // The send waits for response headers, so it runs under the same
            // bound as the body read below: a headerless stall is a
            // transport-class retry, exactly like a body timeout.
            let sent = await_response_headers(deadline, self.client.get(url).send()).await;
            match sent {
                Ok(resp) => {
                    let status = resp.status();
                    // Read the bounded server wait before the body is consumed.
                    // It replaces only this attempt's backoff when the answer
                    // turns out to be transient.
                    let delay = retry_after(&resp);
                    // These JSON routes answer 200 and put failures in `retcode`;
                    // only a 2xx is a usable wrapper. Refuse every other status
                    // before touching the body — including a 3xx with no
                    // `Location`, which is not a wrapper either — so a 503 with
                    // `{"retcode":0}` cannot be mistaken for success. A status
                    // the shared classifier calls transient is retried inside
                    // the existing five-attempt loop — that is the whole
                    // budget, no second knob. Everything else is decided and
                    // stops here.
                    if let Some(e) =
                        status_failure(&resp, format!("hyp api status {status} url={url}"))
                    {
                        return if should_retry_status(status.as_u16()) {
                            retry_with(e, delay)
                        } else {
                            Retry::Fatal(e)
                        };
                    }
                    // A stalled body read must feed the retry loop. The bound is
                    // a deadline on these small buffered bodies (see
                    // `JSON_BODY_IDLE`), not a total request timeout, so large
                    // streamed downloads are untouched. The read is also capped
                    // in bytes as the pieces arrive, so a fast origin cannot
                    // buffer past the ceiling inside the deadline window.
                    let body = match tokio::time::timeout(
                        deadline,
                        read_capped_body(resp.bytes_stream(), max_body),
                    )
                    .await
                    {
                        Ok(Ok(body)) => body,
                        Ok(Err(CappedReadError::TooLarge { cap })) => {
                            // Deterministic for these bytes, like the parse
                            // failure below: a fresh request would cross the
                            // same ceiling, so this is final on the first attempt.
                            return Retry::Fatal(anyhow::anyhow!(
                                "response body {url} exceeds {cap} bytes"
                            ));
                        }
                        Ok(Err(CappedReadError::Source(e))) => {
                            return retry_with(
                                anyhow::Error::from(e).context("read body"),
                                delay,
                            );
                        }
                        Err(_) => {
                            return retry_with(
                                anyhow::anyhow!(
                                    "read body timed out after {deadline:?} url={url}"
                                ),
                                delay,
                            );
                        }
                    };
                    // `%` fields take their value by value, so the full-body
                    // lossy conversion would run on every response even with
                    // trace off. Render it only when a subscriber is listening.
                    if tracing::enabled!(tracing::Level::TRACE) {
                        tracing::trace!(api = "hyp", url = %url, status = %status, bytes = body.len(), body = %String::from_utf8_lossy(&body), "response");
                    }
                    let mut w: NodeWrapper = match serde_json::from_slice(&body) {
                        Ok(w) => w,
                        Err(e) => {
                            return Retry::Fatal(
                                anyhow::Error::from(e).context("parse hyp wrapper"),
                            );
                        }
                    };
                    if w.retcode != 0 {
                        tracing::debug!(api = "hyp", url = %url, retcode = w.retcode, msg = ?w.message, attempt, "retcode != 0");
                        let err = anyhow::anyhow!(
                            "hyp api retcode={} msg={:?} url={}",
                            w.retcode,
                            w.message,
                            url
                        );
                        if terminal_retcode(w.retcode) {
                            return Retry::Fatal(err);
                        }
                        retry_with(err, delay)
                    } else {
                        // Consume the node out of the owned wrapper: cloning a
                        // potentially large node just to deserialize it costs a
                        // full deep copy that is immediately dropped.
                        let node_val = w
                            .data
                            .as_mut()
                            .and_then(|d| d.as_object_mut())
                            .and_then(|o| o.remove(node))
                            .unwrap_or(serde_json::Value::Null);
                        tracing::debug!(api = "hyp", url = %url, node, attempt, "ok");
                        match serde_json::from_value(node_val) {
                            Ok(v) => Retry::Done(v),
                            Err(e) => Retry::Fatal(
                                anyhow::Error::from(e).context("parse hyp node"),
                            ),
                        }
                    }
                }
                Err(HeaderWaitError::TimedOut(d)) => {
                    tracing::debug!(api = "hyp", url = %url, attempt, "http error: timed out after {d:?} waiting for response headers");
                    Retry::Retry(anyhow::anyhow!(
                        "send timed out after {d:?} waiting for response headers url={url}"
                    ))
                }
                Err(HeaderWaitError::Send(e)) => {
                    tracing::debug!(api = "hyp", url = %url, attempt, "http error: {}", e);
                    let (err, retryable) = send_failure(e, format!("http {url}"));
                    if retryable {
                        Retry::Retry(err)
                    } else {
                        Retry::Fatal(err)
                    }
                }
            }
        })
        .await
    }

    /// The JSON-wrapper exchange shared by both Sophon routes. `getBuild` is a
    /// GET; `getPatchBuild` is a POST with all its arguments in the query
    /// string (no body). Only the verb differs: the status gate, bounded body
    /// read, the retcode policy (read from the generic envelope before the
    /// payload is deserialized into `T`) and `-202` → [`SophonNotFound`]
    /// mapping are identical, so one implementation owns them and the two
    /// callers just pick a method.
    async fn json_wrapper<T: DeserializeOwned>(
        &self,
        method: reqwest::Method,
        url: &str,
    ) -> Result<T> {
        tracing::debug!(api = "sophon", url = %url, method = %method, "request");
        let deadline = self.json_body_idle;
        let max_body = self.json_body_max;
        retry(5, &self.backoff, |attempt| {
            // `request` consumes the method. Clone it per attempt so the retry
            // closure stays `FnMut` and every retry sends the same verb.
            let method = method.clone();
            async move {
                // Same header bound as the HYP route above: the send waits
                // for response headers, so it runs under the same window as
                // the body read, and a headerless stall retries like one.
                let sent =
                    await_response_headers(deadline, self.client.request(method, url).send())
                        .await;
                match sent {
                    Ok(r) => {
                        let status = r.status();
                        let delay = retry_after(&r);
                        // Same route-family rule as `get_node` and the blob path:
                        // the body is not a wrapper to trust on anything but a
                        // 2xx (a 3xx with no `Location` included), and the
                        // shared classifier decides whether the status is
                        // transient. No new budget: the five attempts below
                        // bound the waits.
                        if let Some(e) =
                            status_failure(&r, format!("sophon api status {status} url={url}"))
                        {
                            return if should_retry_status(status.as_u16()) {
                                retry_with(e, delay)
                            } else {
                                Retry::Fatal(e)
                            };
                        }
                        // Same two bounds as the HYP route: the fixed deadline
                        // on the whole read, and the byte ceiling enforced as
                        // the pieces arrive. Over-ceiling is deterministic for
                        // these bytes, so it is final like a parse failure.
                        let body = match tokio::time::timeout(
                            deadline,
                            read_capped_body(r.bytes_stream(), max_body),
                        )
                        .await
                        {
                            Ok(Ok(body)) => body,
                            Ok(Err(CappedReadError::TooLarge { cap })) => {
                                return Retry::Fatal(anyhow::anyhow!(
                                    "response body {url} exceeds {cap} bytes"
                                ));
                            }
                            Ok(Err(CappedReadError::Source(e))) => {
                                return retry_with(
                                    anyhow::Error::from(e).context("read body"),
                                    delay,
                                );
                            }
                            Err(_) => {
                                return retry_with(
                                    anyhow::anyhow!(
                                        "read body timed out after {deadline:?} url={url}"
                                    ),
                                    delay,
                                );
                            }
                        };
                        // Same lazy-body rule as the HYP response line above.
                        if tracing::enabled!(tracing::Level::TRACE) {
                            tracing::trace!(api = "sophon", url = %url, status = %status, bytes = body.len(), body = %String::from_utf8_lossy(&body), "response");
                        }
                        // The whole body is buffered, so a parse error is
                        // deterministic for these bytes: five backoffs cannot change
                        // it. Report it as a malformed response on the first attempt.
                        // The envelope is read generically first (`data` as a
                        // plain value): a non-zero retcode keeps its own
                        // classification below even when its payload is not
                        // shaped like `T`, and only a `retcode:0` payload is
                        // deserialized into `T`.
                        let w: NodeWrapper = match serde_json::from_slice(&body) {
                            Ok(w) => w,
                            Err(e) => {
                                tracing::debug!(api = "sophon", url = %url, attempt, "parse error: {}", e);
                                return Retry::Fatal(
                                    anyhow::Error::from(e).context("parse sophon wrapper"),
                                );
                            }
                        };
                        if w.retcode != 0 {
                            tracing::debug!(api = "sophon", url = %url, retcode = w.retcode, msg = ?w.message, attempt, "retcode != 0");
                            let err = anyhow::anyhow!(
                                "sophon api retcode={} msg={:?} url={}",
                                w.retcode,
                                w.message,
                                url
                            );
                            if w.retcode == -202 {
                                // Distinct from the other terminal codes: the caller
                                // maps this one to "no local manifest" and falls back,
                                // where an invalid-params code is a hard stop.
                                return Retry::Fatal(SophonNotFound.into());
                            }
                            if terminal_retcode(w.retcode) {
                                return Retry::Fatal(err);
                            }
                            retry_with(err, delay)
                        } else {
                            // `retcode:0` with no data is the same "nothing here"
                            // answer as `-202`; give the caller its not-found marker
                            // instead of spending the retry budget on fixed bytes.
                            // A JSON `null` payload is already `None` in the
                            // generic envelope; the explicit check covers a
                            // payload that arrived as a value.
                            match w.data {
                                Some(data) if !data.is_null() => {
                                    tracing::debug!(api = "sophon", url = %url, attempt, "ok");
                                    // The bytes are fixed, so a payload that does
                                    // not deserialize into `T` is final on this
                                    // attempt, like the wrapper parse above.
                                    match serde_json::from_value::<T>(data) {
                                        Ok(d) => Retry::Done(d),
                                        Err(e) => Retry::Fatal(
                                            anyhow::Error::from(e)
                                                .context("parse sophon wrapper"),
                                        ),
                                    }
                                }
                                _ => Retry::Fatal(SophonNotFound.into()),
                            }
                        }
                    }
                    Err(HeaderWaitError::TimedOut(d)) => {
                        tracing::debug!(api = "sophon", url = %url, attempt, "http error: timed out after {d:?} waiting for response headers");
                        Retry::Retry(anyhow::anyhow!(
                            "send timed out after {d:?} waiting for response headers url={url}"
                        ))
                    }
                    Err(HeaderWaitError::Send(e)) => {
                        tracing::debug!(api = "sophon", url = %url, attempt, "http error: {}", e);
                        let (err, retryable) = send_failure(e, format!("http {url}"));
                        if retryable {
                            Retry::Retry(err)
                        } else {
                            Retry::Fatal(err)
                        }
                    }
                }
            }
        })
        .await
    }

    // Sophon getBuild: data IS the object (Starward's no-node `CommonGetAsync`
    // in `reference-projects/Starward/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs`
    // @ `ae5fcf9759289d86950ec486cf0daeb9a73616cc`, lines 27-41: returns `data`
    // directly and throws on any non-zero retcode). Girpr alone maps its
    // explicit retcode -202 here to `SophonNotFound` (caller: no local build);
    // upstream never retcode-checks -202 (findings §1).
    async fn get_direct<T: DeserializeOwned>(&self, url: &str) -> Result<T> {
        self.json_wrapper::<T>(reqwest::Method::GET, url).await
    }

    async fn post_direct<T: DeserializeOwned>(&self, url: &str) -> Result<T> {
        self.json_wrapper::<T>(reqwest::Method::POST, url).await
    }

    /// The config for the one game this client is built for.
    ///
    /// The request names exactly one `game_id`, and the measured answer
    /// carries that game's entry first, so the first entry is the config and
    /// any further entries are ignored. An answer with no entry at all is an
    /// error rather than a defaulted config: without the server's paths and
    /// download mode there is nothing truthful to work from.
    pub async fn game_config(&self) -> Result<GameConfig> {
        let url = self.hyp_url("getGameConfigs", false);
        let list: Vec<GameConfig> = self.get_node(&url, "launch_configs").await?;
        list.into_iter()
            .next()
            .context("empty launch_configs for this game")
    }

    /// The branches for the one game this client is built for, under the
    /// same first-entry rule as [`Self::game_config`]: the request names one
    /// game id, the first entry is that game's, and an entry-less answer is
    /// an error rather than an invented branch.
    pub async fn game_branch(&self) -> Result<GameBranch> {
        let url = self.hyp_url("getGameBranches", false);
        let list: Vec<GameBranch> = self.get_node(&url, "game_branches").await?;
        list.into_iter().next().context("empty game_branches")
    }

    pub async fn chunk_build(
        &self,
        pkg: &GameBranchPackage,
        tag: Option<&str>,
    ) -> Result<ChunkBuild> {
        self.get_direct(&sophon_build_url(self.sophon_base(), pkg, tag))
            .await
    }

    /// POST `getPatchBuild`: the patch build a branch package resolves to.
    ///
    /// NOTE(starward-parity): unlike `getBuild`, this route selects nothing by
    /// tag — the server ignores a `tag` query — so only the branch package's
    /// identity is sent, and all of it in the query string (no body).
    pub async fn get_patch_build(&self, pkg: &GameBranchPackage) -> Result<PatchBuild> {
        self.post_direct(&patch_build_url(self.sophon_base(), pkg))
            .await
    }

    pub async fn deprecated_files(&self) -> Result<Vec<String>> {
        let url = self.hyp_url(CHANNEL_ENDPOINT, true);
        let list: Vec<DeprecatedConfig> = self.get_node(&url, "deprecated_file_configs").await?;
        Ok(list
            .into_iter()
            .flat_map(|c| c.deprecated_files.into_iter().map(|f| f.name))
            .filter(|s| !s.is_empty())
            .collect())
    }

    pub fn http(&self) -> reqwest::Client {
        self.client.clone()
    }
}

#[derive(Debug)]
pub struct SophonNotFound;
impl std::fmt::Display for SophonNotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "sophon build not found (-202)")
    }
}
impl std::error::Error for SophonNotFound {}

/// Build the Sophon `getBuild` URL. `tag = None` asks for the latest build;
/// `Some(tag)` asks for that exact version (the server answers `retcode -202`
/// for a tag it no longer serves, which the caller treats as "no local build").
fn sophon_build_url(base: &str, pkg: &GameBranchPackage, tag: Option<&str>) -> String {
    let mut pairs = vec![
        ("branch", pkg.branch.as_str()),
        ("package_id", pkg.package_id.as_str()),
        ("password", pkg.password.as_str()),
    ];
    if let Some(t) = tag {
        pairs.push(("tag", t));
    }
    build_query_url(base, "getBuild", &pairs)
}

/// Build the Sophon `getPatchBuild` URL. Query-only, like `getBuild`, but with
/// no tag: the server ignores one, so sending `pkg.tag` would imply a version
/// selection this endpoint does not make. Percent-encoding is the same as for
/// `getBuild`, so a package id or password with spaces/special chars survives.
fn patch_build_url(base: &str, pkg: &GameBranchPackage) -> String {
    build_query_url(
        base,
        "getPatchBuild",
        &[
            ("branch", pkg.branch.as_str()),
            ("package_id", pkg.package_id.as_str()),
            ("password", pkg.password.as_str()),
        ],
    )
}

/// The only `default_download_mode` this tool can patch. GI reports
/// `DOWNLOAD_MODE_CHUNK`; the other two (`DOWNLOAD_MODE_FILE`,
/// `DOWNLOAD_MODE_LDIFF`) need the 7z/hdiff paths that v1 does not implement.
/// See `DownloadMode` in
/// `reference-projects/Starward/src/Starward.Core/HoYoPlay/GameConfig.cs`
/// @ `ae5fcf9759289d86950ec486cf0daeb9a73616cc` (lines 213-220).
pub use girpr_model::region::DOWNLOAD_MODE_CHUNK;

/// Production API bases for a host key (`mihoyo` vs overseas).
/// Split out so [`HypClient::new`] and the repair pipeline share one mapping.
/// The base strings come from `girpr-model`; the key-to-family mapping stays
/// here, so this binary keeps its own resolve policy for the host key.
///
/// Only the two keys a [`Biz`] region produces are known. Any other key is
/// an error rather than a silent overseas default: sending a run's requests
/// to the wrong region's servers on the strength of a mistyped or future
/// key would be a worse failure than refusing to resolve it.
pub fn production_bases(host: &str) -> Result<(String, String)> {
    let family = match host {
        "mihoyo" => Host::Mhy,
        "hoyoverse" => Host::Hyv,
        other => anyhow::bail!("unknown production host region {other:?}"),
    };
    Ok((
        family.hyp_base().to_string(),
        family.sophon_base().to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_http::{
        gated_reply_origin, serve_bodies, serve_with_status, stalled_headers_origin,
    };
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// The measured `retcode`s are terminal; everything else is not. `0` is the
    /// important negative: it is a *success*, and `getGameBranches` returns it
    /// with an empty node for a game id it does not know, which is a real answer
    /// the caller handles rather than a failure to retry.
    fn the_measured_terminal_retcodes_are_terminal_and_nothing_else_is() {
        for r in [-202, -201, -1001] {
            assert!(terminal_retcode(r), "{r} is invalid-params/not-found");
        }
        for r in [0, -1, -200, -2000] {
            assert!(!terminal_retcode(r), "{r} must not be treated as terminal");
        }
    }

    fn wrapper_node_parse() {
        let body = r#"{"retcode":0,"message":"OK","data":{"game_branches":[{"main":{"package_id":"p","branch":"main","password":"","tag":"5.0.0","diff_tags":[]}}]}}"#;
        let w: NodeWrapper = serde_json::from_slice(body.as_bytes()).unwrap();
        let v: Vec<GameBranch> =
            serde_json::from_value(w.data.unwrap().get("game_branches").cloned().unwrap()).unwrap();
        assert_eq!(v[0].main.tag, "5.0.0");
    }

    #[derive(Debug, Deserialize)]
    struct Size {
        #[serde(deserialize_with = "deserialize_number_from_string")]
        n: i64,
    }

    fn parse(json: &str) -> std::result::Result<Size, serde_json::Error> {
        serde_json::from_str(json)
    }

    fn number_or_string_sizes_keep_the_full_i64_range() {
        let a = parse(r#"{"n":12}"#).unwrap();
        let b = parse(r#"{"n":"34"}"#).unwrap();
        assert_eq!((a.n, b.n), (12, 34));

        // The largest representable size is accepted in both shapes.
        let max_num = parse(r#"{"n":9223372036854775807}"#).unwrap();
        let max_str = parse(r#"{"n":"9223372036854775807"}"#).unwrap();
        assert_eq!((max_num.n, max_str.n), (i64::MAX, i64::MAX));

        // One past the top of the range, and a string that is not a number,
        // are rejected rather than wrapped into a negative size. The exact
        // serde error wording is the library's, not an output contract.
        assert!(parse(r#"{"n":9223372036854775808}"#).is_err());
        assert!(parse(r#"{"n":18446744073709551615}"#).is_err());
        assert!(parse(r#"{"n":"9223372036854775808"}"#).is_err());
        assert!(parse(r#"{"n":"abc"}"#).is_err());
    }

    /// The manifest size fields read through the same decoder, so a padded
    /// string spelling in a manifest file parses instead of failing the
    /// whole response over a hint.
    fn manifest_file_sizes_tolerate_padded_string_spellings() {
        let manifest: ManifestFile =
            serde_json::from_str(r#"{"compressed_size":" 12 ","uncompressed_size":" 34 "}"#)
                .unwrap();
        assert_eq!(
            (manifest.compressed_size, manifest.uncompressed_size),
            (12, 34)
        );
    }

    /// The download descriptors read string and number spellings into one
    /// string form, and an absent key stays empty (absent): the patch
    /// executor's gates compare against `""`/`"0"`/`"none"`, so every
    /// spelling of "nothing declared" must land on one of those.
    fn manifest_url_descriptors_tolerate_string_number_and_absent_spellings() {
        let words: ManifestUrl =
            serde_json::from_str(r#"{"url_prefix":"p","compression":"zstd","encryption":"none"}"#)
                .unwrap();
        assert_eq!(words.compression, "zstd");
        assert_eq!(words.encryption, "none");
        assert_eq!(words.url_prefix, "p");

        let numbers: ManifestUrl =
            serde_json::from_str(r#"{"compression":1,"encryption":0}"#).unwrap();
        assert_eq!(numbers.compression, "1");
        assert_eq!(numbers.encryption, "0");

        let numeric_strings: ManifestUrl =
            serde_json::from_str(r#"{"compression":"1","encryption":"0"}"#).unwrap();
        assert_eq!(numeric_strings.compression, "1");
        assert_eq!(numeric_strings.encryption, "0");

        // Absent keys, and keys this client has never heard of, are the
        // ordinary case: empty descriptors, no error.
        let absent: ManifestUrl =
            serde_json::from_str(r#"{"url_prefix":"p","future_key":true}"#).unwrap();
        assert_eq!(absent.compression, "");
        assert_eq!(absent.encryption, "");
        assert_eq!(absent.url_prefix, "p");
    }

    /// A negative size is accepted rather than rejected: it is a hint, and the
    /// consumers clamp it to zero where they use it.
    fn negative_sizes_are_kept_for_the_consumer_to_clamp() {
        let num = parse(r#"{"n":-1}"#).unwrap();
        let string = parse(r#"{"n":"-1"}"#).unwrap();
        assert_eq!((num.n, string.n), (-1, -1));
    }

    fn client_for(biz: Biz) -> HypClient {
        HypClient::new_with_bases(
            biz,
            "http://hyp.test/api".into(),
            "http://sophon.test/api".into(),
            BackoffPolicy::none(),
        )
        .unwrap()
    }

    /// A loopback origin that announces a longer body than it writes and then
    /// holds the connection open. A JSON client can only finish the body read
    /// by hitting its deadline. Each connection gets its own task so retries
    /// open fresh sockets while an earlier stalled one is still held; the task
    /// ends when the timed-out client closes its side, so no sleep or manual
    /// shutdown is needed.
    async fn stalled_body_origin() -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let uri = format!("http://{}", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let accepted = Arc::clone(&hits);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                // Count at accept, before the handler task runs: the hit is
                // recorded as soon as the connection lands, not whenever the
                // handler happens to be scheduled.
                accepted.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut request = [0u8; 1024];
                    let _ = socket.read(&mut request).await;
                    // Announce 16 body bytes but write two. The body read waits
                    // for the remaining bytes, which never arrive.
                    let _ = socket
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 16\r\nConnection: close\r\n\r\nok",
                        )
                        .await;
                    let _ = socket.flush().await;
                    // A read on a quiet connection is the stall: it returns only
                    // when the timed-out client drops the body and closes.
                    let mut probe = [0u8; 1];
                    let _ = socket.read(&mut probe).await;
                });
            }
        });
        (uri, hits)
    }

    /// A loopback origin that never completes its body but keeps it *arriving*:
    /// it announces a 4 KiB body, then sends one byte every `gap` — far inside
    /// the injected deadline — and stops after `cap` bytes. A resetting per-byte
    /// idle timer would keep pushing its deadline out while these arrive; only a
    /// fixed window from the start of the read still fires. Each connection gets
    /// its own task so retries open fresh sockets. A task exits as soon as the
    /// timed-out client closes its socket (the next write fails), with `cap` as
    /// a backstop so no task outlives the test.
    async fn dribbling_body_origin(gap: Duration, cap: usize) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let uri = format!("http://{}", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let accepted = Arc::clone(&hits);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                // Count at accept, before the handler task runs: the hit is
                // recorded as soon as the connection lands, not whenever the
                // handler happens to be scheduled.
                accepted.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut request = [0u8; 1024];
                    let _ = socket.read(&mut request).await;
                    let _ = socket
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n",
                        )
                        .await;
                    let _ = socket.flush().await;
                    for _ in 0..cap {
                        tokio::time::sleep(gap).await;
                        // One byte per gap, each far inside the deadline. A
                        // per-byte idle reset would never reach zero here.
                        if socket.write_all(b"x").await.is_err() {
                            break;
                        }
                        let _ = socket.flush().await;
                    }
                    // Quiet from here; a fixed deadline fired long before cap.
                    let mut probe = [0u8; 1];
                    let _ = socket.read(&mut probe).await;
                });
            }
        });
        (uri, hits)
    }

    /// A body that never completes must hit the injected deadline in both JSON
    /// paths. The origin announces 16 body bytes, sends two, then goes quiet,
    /// so the body read can only finish by hitting the bound. That proves the
    /// buffered read is bounded; pinning the non-resetting property needs a
    /// separate fixture that keeps arriving in sub-deadline gaps (the fixed
    /// window itself is specified on `JSON_BODY_IDLE` above). The failure is
    /// transport-class, so it is retried with the zero-wait test policy and
    /// finally reported with the deadline in the error, not as a parse failure
    /// or a silent success.
    #[tokio::test(start_paused = true)]
    async fn both_json_paths_time_out_a_stalled_body() {
        let deadline = Duration::from_millis(20);
        let (uri, hits) = stalled_body_origin().await;
        let mut client = client_for(Biz::Hk4eGlobal);
        client.json_body_idle = deadline;

        let node_err = tokio::time::timeout(Duration::from_secs(5), async {
            client
                .get_node::<Vec<GameConfig>>(&uri, "launch_configs")
                .await
        })
        .await
        .expect("the stalled body must hit the injected deadline")
        .expect_err("a body that never completes cannot succeed");
        assert!(
            format!("{node_err:#}").contains("read body timed out"),
            "the deadline must be the reported cause: {node_err:#}"
        );

        let direct_err = tokio::time::timeout(Duration::from_secs(5), async {
            client.get_direct::<ChunkBuild>(&uri).await
        })
        .await
        .expect("the stalled body must hit the injected deadline")
        .expect_err("a body that never completes cannot succeed");
        assert!(
            format!("{direct_err:#}").contains("read body timed out"),
            "the deadline must be the reported cause: {direct_err:#}"
        );
        assert!(
            hits.load(Ordering::SeqCst) >= 1,
            "the loopback origin must have seen a request"
        );
    }

    /// An origin that accepts the connection but never sends response headers
    /// ends each attempt at the same injected bound the body read uses, in
    /// both JSON paths: the failure is transport-class, so it is retried
    /// through the whole five-attempt loop and reported with the bound, not
    /// held open indefinitely. Nothing ever arrives in this half, so it
    /// runs on a paused clock: the bound is the only timer in play.
    #[tokio::test(start_paused = true)]
    async fn both_json_paths_time_out_waiting_for_response_headers() {
        let deadline = Duration::from_millis(20);

        let (node_uri, node_hits) = stalled_headers_origin().await;
        let mut client = client_for(Biz::Hk4eGlobal);
        client.json_body_idle = deadline;
        let node_err = tokio::time::timeout(Duration::from_secs(5), async {
            client
                .get_node::<Vec<GameConfig>>(&node_uri, "launch_configs")
                .await
        })
        .await
        .expect("the stalled headers must hit the injected deadline")
        .expect_err("a headerless response cannot succeed");
        let chain = format!("{node_err:#}");
        assert!(
            chain.contains("waiting for response headers"),
            "the header wait must be the reported cause: {chain}"
        );
        assert!(
            chain.contains("timed out after 20ms"),
            "the attempt must end at the bound: {chain}"
        );
        assert!(
            chain.contains("after 5 attempts"),
            "a header timeout is retried, not fatal: {chain}"
        );
        assert_eq!(
            node_hits.load(Ordering::SeqCst),
            5,
            "one fresh connection per attempt"
        );

        let (direct_uri, direct_hits) = stalled_headers_origin().await;
        let mut client = client_for(Biz::Hk4eGlobal);
        client.json_body_idle = deadline;
        let direct_err = tokio::time::timeout(Duration::from_secs(5), async {
            client.get_direct::<ChunkBuild>(&direct_uri).await
        })
        .await
        .expect("the stalled headers must hit the injected deadline")
        .expect_err("a headerless response cannot succeed");
        let chain = format!("{direct_err:#}");
        assert!(
            chain.contains("waiting for response headers"),
            "the header wait must be the reported cause: {chain}"
        );
        assert!(
            chain.contains("after 5 attempts"),
            "a header timeout is retried, not fatal: {chain}"
        );
        assert_eq!(
            direct_hits.load(Ordering::SeqCst),
            5,
            "one fresh connection per attempt"
        );
    }

    /// The other side of the header bound: headers that arrive inside it —
    /// here, held at a gate the test opens once the request is observed
    /// there, against a two-second bound — still succeed on the first
    /// attempt in both JSON paths. This half stays on a real clock: the
    /// bound has to race a real arrival and release.
    #[tokio::test]
    async fn headers_inside_the_bound_still_succeed_on_both_json_paths() {
        // Headers that arrive inside the bound are unchanged: each reply is
        // held at its gate until the request is observed there, then let
        // through well inside the two-second bound, so both paths succeed
        // on the first attempt without a timed delay.
        let mut gated = gated_reply_origin(
            r#"{"retcode":0,"message":"OK","data":{"launch_configs":[]}}"#
                .as_bytes()
                .to_vec(),
        )
        .await;
        let mut client = client_for(Biz::Hk4eGlobal);
        client.json_body_idle = Duration::from_secs(2);
        let uri = gated.uri.clone();
        let fetch = tokio::spawn(async move {
            client
                .get_node::<Vec<GameConfig>>(&uri, "launch_configs")
                .await
        });
        let arrived = tokio::time::timeout(Duration::from_secs(5), gated.arrivals.recv())
            .await
            .map(|received| received.is_some())
            .unwrap_or(false);
        // Release before asserting, so a failed wait cannot strand the
        // fetch behind a gate nobody opens.
        let _ = gated.release.send(true);
        assert!(arrived, "the request reaches the gated origin");
        let list: Vec<GameConfig> = tokio::time::timeout(Duration::from_secs(5), fetch)
            .await
            .expect("the released fetch finishes")
            .expect("the fetch task stays joined")
            .expect("headers inside the bound still succeed");
        assert!(list.is_empty());
        assert_eq!(gated.hits.load(Ordering::SeqCst), 1, "no retry was spent");

        let mut gated =
            gated_reply_origin(r#"{"retcode":0,"message":"OK","data":{}}"#.as_bytes().to_vec())
                .await;
        let mut client = client_for(Biz::Hk4eGlobal);
        client.json_body_idle = Duration::from_secs(2);
        let uri = gated.uri.clone();
        let fetch = tokio::spawn(async move { client.get_direct::<ChunkBuild>(&uri).await });
        let arrived = tokio::time::timeout(Duration::from_secs(5), gated.arrivals.recv())
            .await
            .map(|received| received.is_some())
            .unwrap_or(false);
        let _ = gated.release.send(true);
        assert!(arrived, "the request reaches the gated origin");
        tokio::time::timeout(Duration::from_secs(5), fetch)
            .await
            .expect("the released fetch finishes")
            .expect("the fetch task stays joined")
            .expect("headers inside the bound still succeed");
        assert_eq!(gated.hits.load(Ordering::SeqCst), 1, "no retry was spent");
    }

    /// `JSON_BODY_IDLE` is a fixed deadline on the buffered body, not a
    /// per-byte resetting idle timer. The origin above goes quiet after two
    /// bytes, so it proves only that the read is bounded — either deadline
    /// semantic would satisfy it. This fixture is the one that distinguishes
    /// them: a byte arrives every 20 ms (five times inside the 100 ms injected
    /// deadline), so a resetting idle timer would never fire while they keep
    /// coming. Both JSON paths must still report the fixed deadline, and the
    /// call must finish inside the outer guard rather than tracking the
    /// origin's multi-second dribble. Blob streams carry their own
    /// size-scaled total deadline instead (see
    /// [`crate::bounded::BodyDeadlines`]); this fixed window is the buffered
    /// bodies' bound.
    #[tokio::test]
    async fn a_sub_deadline_byte_dribble_still_hits_the_fixed_body_deadline() {
        let deadline = Duration::from_millis(100);
        // Keep the window wide: a 5 ms sleep still waits ~25 ms on Windows
        // (timer quantum), so a 25 ms window would leave no margin between the
        // actual gaps and the deadline a resetting timer would need to miss.
        // 20 ms gaps and 400 bytes (8 s of dribbling) give a resetting timer no
        // gap to expire in and outlast the 6 s outer guard; a fixed window fires
        // after ~5 * 100 ms of retries and closes each socket early.
        let (uri, hits) = dribbling_body_origin(Duration::from_millis(20), 400).await;
        let mut client = client_for(Biz::Hk4eGlobal);
        client.json_body_idle = deadline;

        let node_err = tokio::time::timeout(Duration::from_secs(6), async {
            client
                .get_node::<Vec<GameConfig>>(&uri, "launch_configs")
                .await
        })
        .await
        .expect("a continuous sub-deadline dribble must still hit the fixed deadline")
        .expect_err("an incomplete body cannot succeed");
        assert!(
            format!("{node_err:#}").contains("read body timed out"),
            "the fixed deadline must be the reported cause: {node_err:#}"
        );

        let direct_err = tokio::time::timeout(Duration::from_secs(6), async {
            client.get_direct::<ChunkBuild>(&uri).await
        })
        .await
        .expect("a continuous sub-deadline dribble must still hit the fixed deadline")
        .expect_err("an incomplete body cannot succeed");
        assert!(
            format!("{direct_err:#}").contains("read body timed out"),
            "the fixed deadline must be the reported cause: {direct_err:#}"
        );

        assert!(
            hits.load(Ordering::SeqCst) >= 2,
            "both JSON paths must have reached the origin on fresh connections"
        );
    }

    /// A body past the byte ceiling is refused as it arrives — in both JSON
    /// paths — instead of being buffered whole inside the time bound. The
    /// ceiling is deterministic for these bytes, so each path reports it on
    /// the first attempt: one request, the ceiling in the error, and no
    /// retry-exhaustion dressing.
    #[tokio::test]
    async fn both_json_paths_refuse_a_body_past_the_byte_cap_on_the_first_attempt() {
        use girpr_loopback_mock::{Reply, ScriptedServer};

        let cap = 16;
        let body = r#"{"retcode":0,"message":"OK","data":{}}"#;
        assert!(body.len() > cap, "the fixture must cross the injected cap");

        let node_server = ScriptedServer::start(vec![Reply::new(200, body)]);
        let mut client = client_for(Biz::Hk4eGlobal);
        client.json_body_max = cap;
        let node_err = client
            .get_node::<Vec<GameConfig>>(&node_server.uri(), "launch_configs")
            .await
            .expect_err("a body past the ceiling cannot be a wrapper");
        assert_eq!(node_server.hits(), 1, "over-ceiling is final, not retried");
        let chain = format!("{node_err:#}");
        assert!(chain.contains(&format!("exceeds {cap} bytes")), "{chain}");
        assert!(
            !chain.contains("after 5 attempts"),
            "a fatal answer must not be dressed up as exhaustion: {chain}"
        );

        let direct_server = ScriptedServer::start(vec![Reply::new(200, body)]);
        let mut client = client_for(Biz::Hk4eGlobal);
        client.json_body_max = cap;
        let direct_err = client
            .get_direct::<ChunkBuild>(&direct_server.uri())
            .await
            .expect_err("a body past the ceiling cannot be a wrapper");
        assert_eq!(
            direct_server.hits(),
            1,
            "over-ceiling is final, not retried"
        );
        let chain = format!("{direct_err:#}");
        assert!(chain.contains(&format!("exceeds {cap} bytes")), "{chain}");
        assert!(
            !chain.contains("after 5 attempts"),
            "a fatal answer must not be dressed up as exhaustion: {chain}"
        );
    }

    /// A body of exactly the ceiling is accepted in both JSON paths: the
    /// refusal is for the piece that crosses the line, not the one that
    /// reaches it. Trailing whitespace pads each valid wrapper to the exact
    /// length without changing what it parses to.
    #[tokio::test]
    async fn both_json_paths_accept_a_body_at_exactly_the_byte_cap() {
        use girpr_loopback_mock::{Reply, ScriptedServer};

        let cap = 128;
        let pad_to_cap = |body: &str| -> String {
            assert!(body.len() <= cap, "the fixture must fit under the cap");
            let mut padded = body.to_owned();
            padded.push_str(&" ".repeat(cap - padded.len()));
            assert_eq!(padded.len(), cap);
            padded
        };

        let node_body = pad_to_cap(
            r#"{"retcode":0,"message":"OK","data":{"launch_configs":[{"exe_file_name":"GenshinImpact.exe"}]}}"#,
        );
        let node_server = ScriptedServer::start(vec![Reply::new(200, node_body)]);
        let mut client = client_for(Biz::Hk4eGlobal);
        client.json_body_max = cap;
        let list: Vec<GameConfig> = client
            .get_node(&node_server.uri(), "launch_configs")
            .await
            .expect("a body at exactly the cap is accepted");
        assert_eq!(list[0].exe_file_name, "GenshinImpact.exe");
        assert_eq!(node_server.hits(), 1);

        let direct_body =
            pad_to_cap(r#"{"retcode":0,"message":"OK","data":{"build_id":"build_test"}}"#);
        let direct_server = ScriptedServer::start(vec![Reply::new(200, direct_body)]);
        let mut client = client_for(Biz::Hk4eGlobal);
        client.json_body_max = cap;
        let build: ChunkBuild = client
            .get_direct(&direct_server.uri())
            .await
            .expect("a body at exactly the cap is accepted");
        assert_eq!(build.build_id, "build_test");
        assert_eq!(direct_server.hits(), 1);
    }

    /// A retryable retcode on the first call and a real node on the second: the
    /// caller must see the second answer, and the server both requests.
    #[tokio::test]
    async fn get_node_retries_a_retryable_retcode_and_takes_the_next_answer() {
        let server = serve_bodies(vec![
            r#"{"retcode":-1,"message":"busy","data":null}"#,
            r#"{"retcode":0,"message":"OK","data":{"launch_configs":[{"exe_file_name":"GenshinImpact.exe"}]}}"#,
        ])
        .await;
        let list: Vec<GameConfig> = client_for(Biz::Hk4eGlobal)
            .get_node(&server.uri(), "launch_configs")
            .await
            .expect("the second attempt answers");
        assert_eq!(server.hits().await, 2);
        assert_eq!(list[0].exe_file_name, "GenshinImpact.exe");
    }

    /// An invalid-params retcode is answered identically every time, so the
    /// first answer must end the call.
    #[tokio::test]
    async fn get_node_stops_on_a_terminal_retcode() {
        let server = serve_bodies(vec![
            r#"{"retcode":-1001,"message":"invalid params","data":null}"#,
        ])
        .await;
        let err = client_for(Biz::Hk4eGlobal)
            .get_node::<Vec<GameConfig>>(&server.uri(), "launch_configs")
            .await
            .expect_err("invalid params is final");
        assert_eq!(
            server.hits().await,
            1,
            "a terminal retcode must not be retried"
        );
        let chain = format!("{err:#}");
        assert!(chain.contains("-1001"), "{chain}");
        assert!(
            !chain.contains("after 5 attempts"),
            "a fatal answer must not be dressed up as exhaustion: {chain}"
        );
    }

    /// `get_direct` uses the same retry rule: a transient failure is retried,
    /// and the successful body is returned as the node itself.
    #[tokio::test]
    async fn get_direct_retries_a_retryable_retcode_and_takes_the_next_answer() {
        let server = serve_bodies(vec![
            r#"{"retcode":-1,"message":"busy","data":null}"#,
            r#"{"retcode":0,"message":"OK","data":{"build_id":"build_test"}}"#,
        ])
        .await;
        let build: ChunkBuild = client_for(Biz::Hk4eGlobal)
            .get_direct(&server.uri())
            .await
            .expect("the second attempt answers");
        assert_eq!(server.hits().await, 2);
        assert_eq!(build.build_id, "build_test");
    }

    /// `-202` is terminal *and* has its own meaning: the caller must get
    /// [`SophonNotFound`] after one request, not a retried generic error.
    #[tokio::test]
    async fn get_direct_stops_on_a_fatal_retcode() {
        let server = serve_bodies(vec![
            r#"{"retcode":-202,"message":"not found","data":null}"#,
        ])
        .await;
        let err = client_for(Biz::Hk4eGlobal)
            .get_direct::<ChunkBuild>(&server.uri())
            .await
            .expect_err("an unknown tag is final");
        assert_eq!(
            server.hits().await,
            1,
            "a fatal retcode must not be retried"
        );
        assert!(
            err.downcast_ref::<SophonNotFound>().is_some(),
            "the caller needs the not-found marker: {err:#}"
        );
    }

    /// A decided non-2xx status is refused before the body: a `404` carrying a
    /// wrapper that looks like success must not be accepted, in either JSON
    /// path, and must not spend a retry. The status text is unchanged.
    #[tokio::test]
    async fn both_json_paths_refuse_a_decided_status_before_reading_the_body() {
        let ok_node = r#"{"retcode":0,"message":"OK","data":{"launch_configs":[{"exe_file_name":"GenshinImpact.exe"}]}}"#;
        let node_server = serve_with_status(404, vec![ok_node]).await;
        let node_err = client_for(Biz::Hk4eGlobal)
            .get_node::<Vec<GameConfig>>(&node_server.uri(), "launch_configs")
            .await
            .expect_err("a 404 is not a successful wrapper");
        assert_eq!(node_server.hits().await, 1, "a decided status is final");
        assert!(format!("{node_err:#}").contains("404"), "{node_err:#}");
        assert!(
            !format!("{node_err:#}").contains("after 5 attempts"),
            "a fatal answer must not be dressed up as exhaustion"
        );

        let ok_build = r#"{"retcode":0,"message":"OK","data":{"build_id":"build_test"}}"#;
        let direct_server = serve_with_status(404, vec![ok_build]).await;
        let direct_err = client_for(Biz::Hk4eGlobal)
            .get_direct::<ChunkBuild>(&direct_server.uri())
            .await
            .expect_err("a 404 is not a successful wrapper");
        assert_eq!(direct_server.hits().await, 1, "a decided status is final");
        assert!(format!("{direct_err:#}").contains("404"), "{direct_err:#}");
    }

    /// A `3xx` with no `Location` to follow is not a success either: both
    /// JSON paths refuse it before the body on the first attempt, carrying a
    /// success-looking wrapper or not, exactly as the persistent paths do.
    #[tokio::test]
    async fn both_json_paths_refuse_a_redirect_without_a_location() {
        let ok_node = r#"{"retcode":0,"message":"OK","data":{"launch_configs":[{"exe_file_name":"GenshinImpact.exe"}]}}"#;
        let node_server = serve_with_status(302, vec![ok_node]).await;
        let node_err = client_for(Biz::Hk4eGlobal)
            .get_node::<Vec<GameConfig>>(&node_server.uri(), "launch_configs")
            .await
            .expect_err("a bare redirect is not a successful wrapper");
        assert_eq!(node_server.hits().await, 1, "a decided status is final");
        let chain = format!("{node_err:#}");
        assert!(chain.contains("302"), "{chain}");
        assert!(
            !chain.contains("after 5 attempts"),
            "a fatal answer must not be dressed up as exhaustion: {chain}"
        );

        let ok_build = r#"{"retcode":0,"message":"OK","data":{"build_id":"build_test"}}"#;
        let direct_server = serve_with_status(302, vec![ok_build]).await;
        let direct_err = client_for(Biz::Hk4eGlobal)
            .get_direct::<ChunkBuild>(&direct_server.uri())
            .await
            .expect_err("a bare redirect is not a successful wrapper");
        assert_eq!(direct_server.hits().await, 1, "a decided status is final");
        let chain = format!("{direct_err:#}");
        assert!(chain.contains("302"), "{chain}");
        assert!(!chain.contains("after 5 attempts"), "{chain}");
    }

    /// A `503` is transient in both JSON paths: the same classifier the blob
    /// routes use makes it retryable, and the existing five-attempt loop is the
    /// bound. The body still carries a success-looking wrapper, so success
    /// would mean the status gate was bypassed rather than the retry working.
    #[tokio::test]
    async fn a_transient_json_status_is_retried_to_the_cap_and_then_reported() {
        let ok_node = r#"{"retcode":0,"message":"OK","data":{"launch_configs":[{"exe_file_name":"GenshinImpact.exe"}]}}"#;
        let node_server = serve_with_status(503, vec![ok_node]).await;
        let node_err = client_for(Biz::Hk4eGlobal)
            .get_node::<Vec<GameConfig>>(&node_server.uri(), "launch_configs")
            .await
            .expect_err("a permanent 503 eventually fails");
        assert_eq!(node_server.hits().await, 5, "bounded to five attempts");
        let chain = format!("{node_err:#}");
        assert!(chain.contains("503"), "{chain}");
        assert!(chain.contains("after 5 attempts"), "{chain}");

        let ok_build = r#"{"retcode":0,"message":"OK","data":{"build_id":"build_test"}}"#;
        let direct_server = serve_with_status(503, vec![ok_build]).await;
        let direct_err = client_for(Biz::Hk4eGlobal)
            .get_direct::<ChunkBuild>(&direct_server.uri())
            .await
            .expect_err("a permanent 503 eventually fails");
        assert_eq!(direct_server.hits().await, 5, "bounded to five attempts");
        let chain = format!("{direct_err:#}");
        assert!(chain.contains("503"), "{chain}");
        assert!(chain.contains("after 5 attempts"), "{chain}");
    }

    /// The availability case: a single transient status followed by a good
    /// answer must be recovered in both JSON paths, with only those two
    /// requests sent. `get_direct` is the `getBuild` route; `get_patch_build`
    /// goes through the same wrapper with POST (pinned in its own test).
    #[tokio::test]
    async fn a_single_transient_json_status_is_recovered_on_the_next_attempt() {
        use girpr_loopback_mock::{Reply, ScriptedServer};

        let ok_node = r#"{"retcode":0,"message":"OK","data":{"launch_configs":[{"exe_file_name":"GenshinImpact.exe"}]}}"#;
        let node_server =
            ScriptedServer::start(vec![Reply::new(503, "busy"), Reply::new(200, ok_node)]);
        let list: Vec<GameConfig> = client_for(Biz::Hk4eGlobal)
            .get_node(&node_server.uri(), "launch_configs")
            .await
            .expect("the second attempt answers");
        assert_eq!(node_server.hits(), 2);
        assert_eq!(list[0].exe_file_name, "GenshinImpact.exe");

        let ok_build = r#"{"retcode":0,"message":"OK","data":{"build_id":"build_test"}}"#;
        let direct_server =
            ScriptedServer::start(vec![Reply::new(503, "busy"), Reply::new(200, ok_build)]);
        let build: ChunkBuild = client_for(Biz::Hk4eGlobal)
            .get_direct(&direct_server.uri())
            .await
            .expect("the second attempt answers");
        assert_eq!(direct_server.hits(), 2);
        assert_eq!(build.build_id, "build_test");
    }

    /// A 429 with a parseable `Retry-After` must not be retried before the
    /// stated delay; a malformed header falls back to the local schedule. The
    /// zero schedule makes the second case immediate, so the two are tellable
    /// apart on one host without a long test.
    ///
    /// The sleeper underneath records each wait the driver asks for instead
    /// of spending it, so the wait taken before the retry is asserted
    /// exactly — the stated second for a parseable header, the zero
    /// schedule's nothing for a malformed one — without spending a real
    /// second to prove it. Production waits through the real sleeper at the
    /// same seam; the multi-second timeouts stay as hang guards.
    #[tokio::test]
    async fn a_429_retry_after_sets_the_next_wait_and_a_bad_header_uses_backoff() {
        use girpr_loopback_mock::{Reply, ScriptedServer};
        use girpr_retry::{RecordingSleep, Schedule, Sleep};

        let ok_node = r#"{"retcode":0,"message":"OK","data":{"launch_configs":[{"exe_file_name":"GenshinImpact.exe"}]}}"#;
        let mut client = client_for(Biz::Hk4eGlobal);
        let waits = Arc::new(RecordingSleep::default());
        client.backoff =
            BackoffPolicy::with_parts(Schedule::zero(), waits.clone() as Arc<dyn Sleep>);

        let honored = ScriptedServer::start(vec![
            Reply::new(429, "slow down").header("retry-after", "1"),
            Reply::new(200, ok_node),
        ]);
        let list: Vec<GameConfig> = tokio::time::timeout(
            Duration::from_secs(5),
            client.get_node(&honored.uri(), "launch_configs"),
        )
        .await
        .expect("the retry must finish inside the harness guard")
        .expect("the second attempt answers");
        assert_eq!(honored.hits(), 2, "the 429 was retried exactly once");
        assert_eq!(list[0].exe_file_name, "GenshinImpact.exe");
        assert_eq!(
            waits.delays(),
            vec![Duration::from_secs(1)],
            "the wait before the retry is the stated Retry-After"
        );
        println!("429 Retry-After=1s: requested waits={:?}", waits.delays());

        let waits = Arc::new(RecordingSleep::default());
        client.backoff =
            BackoffPolicy::with_parts(Schedule::zero(), waits.clone() as Arc<dyn Sleep>);
        let fallback = ScriptedServer::start(vec![
            Reply::new(429, "slow down").header("retry-after", "not-a-number"),
            Reply::new(200, ok_node),
        ]);
        let list: Vec<GameConfig> = tokio::time::timeout(
            Duration::from_secs(5),
            client.get_node(&fallback.uri(), "launch_configs"),
        )
        .await
        .expect("the retry must finish inside the harness guard")
        .expect("the second attempt answers");
        assert_eq!(fallback.hits(), 2);
        assert_eq!(list[0].exe_file_name, "GenshinImpact.exe");
        assert_eq!(
            waits.delays(),
            vec![Duration::ZERO],
            "a malformed header must use the zero schedule"
        );
        println!(
            "429 malformed Retry-After: requested waits={:?}",
            waits.delays()
        );
    }

    /// Malformed wrapper bytes are deterministic, so `get_direct` must report
    /// them on the first attempt instead of spending five backoffs.
    #[tokio::test]
    async fn get_direct_treats_a_malformed_body_as_fatal() {
        let server = serve_bodies(vec!["<html>not json</html>"]).await;
        let err = client_for(Biz::Hk4eGlobal)
            .get_direct::<ChunkBuild>(&server.uri())
            .await
            .expect_err("a malformed wrapper is fatal");
        assert_eq!(
            server.hits().await,
            1,
            "identical bytes cannot parse better"
        );
        let chain = format!("{err:#}");
        assert!(chain.contains("parse sophon wrapper"), "{chain}");
        assert!(!chain.contains("after 5 attempts"), "{chain}");
    }

    /// `retcode:0` with no data is a clean not-found, not five retries ending
    /// in a generic "empty data" error.
    #[tokio::test]
    async fn get_direct_maps_data_null_to_a_clean_not_found() {
        let server = serve_bodies(vec![r#"{"retcode":0,"message":"OK","data":null}"#]).await;
        let err = client_for(Biz::Hk4eGlobal)
            .get_direct::<ChunkBuild>(&server.uri())
            .await
            .expect_err("no data is a not-found");
        assert_eq!(server.hits().await, 1, "the answer is final");
        assert!(
            err.downcast_ref::<SophonNotFound>().is_some(),
            "the caller needs the not-found marker: {err:#}"
        );
    }

    /// A `-202` whose payload is not shaped like the caller's build is still
    /// the not-found answer: the retcode is read before the payload is
    /// deserialized, so the caller gets its marker after one request.
    #[tokio::test]
    async fn get_direct_maps_a_not_found_retcode_with_a_foreign_payload_to_not_found() {
        let server = serve_bodies(vec![
            r#"{"retcode":-202,"message":"not found","data":"not a build object"}"#,
        ])
        .await;
        let err = client_for(Biz::Hk4eGlobal)
            .get_direct::<ChunkBuild>(&server.uri())
            .await
            .expect_err("an unknown tag is final");
        assert_eq!(server.hits().await, 1, "the answer is final");
        assert!(
            err.downcast_ref::<SophonNotFound>().is_some(),
            "the caller needs the not-found marker: {err:#}"
        );
    }

    /// The same decoupling for the other terminal codes and for a retryable
    /// one: an invalid-params retcode carrying a payload of the wrong shape
    /// stops at once with its retcode in the error, and a transient retcode
    /// carrying a wrong-shaped payload is retried into the next answer.
    #[tokio::test]
    async fn get_direct_classifies_retcodes_whose_payload_is_not_the_build_shape() {
        let terminal = serve_bodies(vec![
            r#"{"retcode":-201,"message":"invalid params","data":[1,2,3]}"#,
        ])
        .await;
        let err = client_for(Biz::Hk4eGlobal)
            .get_direct::<ChunkBuild>(&terminal.uri())
            .await
            .expect_err("invalid params is final");
        assert_eq!(terminal.hits().await, 1, "a terminal retcode stops at once");
        let chain = format!("{err:#}");
        assert!(chain.contains("sophon api retcode=-201"), "{chain}");
        assert!(
            !chain.contains("after 5 attempts"),
            "a fatal answer must not be dressed up as exhaustion: {chain}"
        );

        let transient = serve_bodies(vec![
            r#"{"retcode":-1,"message":"busy","data":[1,2,3]}"#,
            r#"{"retcode":0,"message":"OK","data":{"build_id":"build_test"}}"#,
        ])
        .await;
        let build: ChunkBuild = client_for(Biz::Hk4eGlobal)
            .get_direct(&transient.uri())
            .await
            .expect("the transient retcode is retried into the next answer");
        assert_eq!(transient.hits().await, 2);
        assert_eq!(build.build_id, "build_test");
    }

    /// The success path still requires the payload: a `retcode:0` body whose
    /// data is not shaped like the caller's type is a malformed wrapper,
    /// final on the first attempt.
    #[tokio::test]
    async fn get_direct_treats_a_success_retcode_with_a_foreign_payload_as_malformed() {
        let server = serve_bodies(vec![
            r#"{"retcode":0,"message":"OK","data":"not a build object"}"#,
        ])
        .await;
        let err = client_for(Biz::Hk4eGlobal)
            .get_direct::<ChunkBuild>(&server.uri())
            .await
            .expect_err("a success payload of the wrong shape cannot be used");
        assert_eq!(
            server.hits().await,
            1,
            "identical bytes cannot parse better"
        );
        let chain = format!("{err:#}");
        assert!(chain.contains("parse sophon wrapper"), "{chain}");
        assert!(
            err.downcast_ref::<SophonNotFound>().is_none(),
            "a malformed success is not the not-found answer: {chain}"
        );
        assert!(!chain.contains("after 5 attempts"), "{chain}");
    }

    /// A request that cannot even be built — an unparseable URL here — is
    /// decided by its own spelling, so both JSON paths report it on the first
    /// attempt instead of spending five identical ones. The failure keeps the
    /// transport error under its context rather than flattening it to text.
    #[tokio::test]
    async fn an_unbuildable_url_is_fatal_on_both_json_paths_and_keeps_its_chain() {
        let bad = "http://[::1";
        let client = client_for(Biz::Hk4eGlobal);

        let node_err = client
            .get_node::<Vec<GameConfig>>(bad, "launch_configs")
            .await
            .expect_err("an unparseable url cannot be sent");
        let chain = format!("{node_err:#}");
        assert!(chain.contains(&format!("http {bad}")), "{chain}");
        assert!(
            !chain.contains("after 5 attempts"),
            "a decided request must not spend the retry budget: {chain}"
        );
        assert!(
            node_err.chain().count() >= 2,
            "the transport cause stays under the context: {chain}"
        );

        let direct_err = client
            .get_direct::<ChunkBuild>(bad)
            .await
            .expect_err("an unparseable url cannot be sent");
        let chain = format!("{direct_err:#}");
        assert!(chain.contains(&format!("http {bad}")), "{chain}");
        assert!(
            !chain.contains("after 5 attempts"),
            "a decided request must not spend the retry budget: {chain}"
        );
        assert!(
            direct_err.chain().count() >= 2,
            "the transport cause stays under the context: {chain}"
        );
    }

    /// A redirect chain that never settles is decided by the client's
    /// redirect policy, so retrying the whole exchange only replays the same
    /// loop. One attempt runs the bounded redirect chain once — the origin
    /// sees the initial request plus the policy's follow limit — and then
    /// stops with the transport error still chained.
    #[tokio::test]
    async fn a_redirect_loop_is_fatal_after_one_attempt_and_keeps_its_chain() {
        use girpr_loopback_mock::{Reply, ScriptedServer};

        let server =
            ScriptedServer::start(vec![Reply::new(302, "loop").header("location", "/loop")]);
        let url = format!("{}/loop", server.base());
        let err = client_for(Biz::Hk4eGlobal)
            .get_node::<Vec<GameConfig>>(&url, "launch_configs")
            .await
            .expect_err("a redirect loop never settles");
        let chain = format!("{err:#}");
        assert!(chain.contains(&format!("http {url}")), "{chain}");
        assert!(
            !chain.contains("after 5 attempts"),
            "one policy refusal must not be replayed five times: {chain}"
        );
        assert!(
            err.chain().count() >= 2,
            "the transport cause stays under the context: {chain}"
        );
        let hits = server.hits();
        assert!(
            (2..=11).contains(&hits),
            "one attempt follows the bounded chain once, not five times: {hits} hits"
        );
    }

    /// The channel query is per-launcher (`LauncherConfig.Channel/SubChannel`),
    /// not a fixed pair: bilibili must not be sent the global `1/0`.
    fn hyp_url_carries_the_per_launcher_channel() {
        for (biz, launcher, game, ch, sub) in [
            (Biz::Hk4eCn, "jGHBHlcOq1", "1Z8W5NHUQb", "1", "1"),
            (Biz::Hk4eGlobal, "VYTpXlbWo8", "gopR6Cufr3", "1", "0"),
            (Biz::Hk4eBilibili, "umfgRO5gh5", "T2S0Gz4Dr2", "14", "0"),
        ] {
            let c = client_for(biz);
            let url = c.hyp_url(CHANNEL_ENDPOINT, true);
            assert_eq!(
                url,
                format!(
                    "http://hyp.test/api/getGameDeprecatedFileConfigs?launcher_id={launcher}&language=en-us&game_ids[]={game}&channel={ch}&sub_channel={sub}"
                ),
                "{biz:?}"
            );
            // Channel-less APIs must not carry the params at all.
            let plain = c.hyp_url("getGameConfigs", false);
            assert!(!plain.contains("channel="), "{plain}");
            assert!(!plain.contains("sub_channel="), "{plain}");
        }
    }

    fn sophon_build_url_joins_branch_and_omits_tag_for_latest() {
        let pkg = GameBranchPackage {
            package_id: "pkg id".into(),
            branch: "main".into(),
            password: "p@ss/word".into(),
            tag: "5.1.0".into(),
            diff_tags: vec![],
            categories: vec![],
        };
        let base = "http://sophon.test/api";
        assert_eq!(
            sophon_build_url(base, &pkg, None),
            "http://sophon.test/api/getBuild?branch=main&package_id=pkg%20id&password=p%40ss%2Fword"
        );
        assert_eq!(
            sophon_build_url(base, &pkg, Some("5.0.0")),
            "http://sophon.test/api/getBuild?branch=main&package_id=pkg%20id&password=p%40ss%2Fword&tag=5.0.0"
        );
    }

    /// `getPatchBuild` takes branch/package/password in the query and no tag.
    /// The server ignores `tag` here, so the client must not send one —
    /// including a `pkg.tag` that happens to be populated.
    fn patch_build_url_is_query_only_and_has_no_tag() {
        let pkg = GameBranchPackage {
            package_id: "pkg id".into(),
            branch: "main".into(),
            password: "p@ss/word".into(),
            tag: "5.1.0".into(),
            diff_tags: vec![],
            categories: vec![],
        };
        let url = patch_build_url("http://sophon.test/api", &pkg);
        assert_eq!(
            url,
            "http://sophon.test/api/getPatchBuild?branch=main&package_id=pkg%20id&password=p%40ss%2Fword"
        );
        assert!(!url.contains("tag="), "{url}");
    }

    /// Patch-manifest sizes arrive as JSON strings as well as numbers; the
    /// download descriptors' unused keys and the per-tag `stats` object are
    /// unknown to the DTO and must not fail the parse.
    fn patch_build_deserialises_string_sizes_and_ignores_unused_keys() {
        let body = r#"{
            "build_id":"b","patch_id":"p","tag":"5.1.0",
            "manifests":[{
                "category_id":"1","category_name":"res","matching_field":"",
                "manifest":{"id":"m","checksum":"c","compressed_size":"12","uncompressed_size":34},
                "diff_download":{"encryption":"none","password":"","compression":"zstd","url_prefix":"https://diff/","url_suffix":"?x=1"},
                "manifest_download":{"url_prefix":"https://manifest/"},
                "stats":{"5.0.0":{"count":1}}
            }]
        }"#;
        let build: PatchBuild = serde_json::from_str(body).unwrap();
        assert_eq!(build.build_id, "b");
        assert_eq!(build.patch_id, "p");
        assert_eq!(build.tag, "5.1.0");
        assert_eq!(build.manifests.len(), 1);
        let meta = &build.manifests[0];
        assert_eq!(meta.category_id, "1");
        assert_eq!(meta.manifest.compressed_size, 12);
        assert_eq!(meta.manifest.uncompressed_size, 34);
        assert_eq!(meta.diff_download.url_prefix, "https://diff/");
        assert_eq!(meta.manifest_download.url_prefix, "https://manifest/");
    }

    /// `categories` absent, `[]`, and `null` all collapse to the empty
    /// list — the manifest-selection fallback trigger — while the field
    /// stays forgiving for every other absent key on the package. The
    /// `null` collapse supersedes the earlier parse-error decision
    /// (2026-12-15); `null` is forgiven nowhere else, so an inner
    /// `category_id: null` still fails to parse.
    fn branch_categories_absent_empty_and_null_collapse_to_empty() {
        let absent: GameBranchPackage =
            serde_json::from_str(r#"{"package_id":"p","branch":"main"}"#).unwrap();
        assert!(absent.categories.is_empty(), "absent categories");
        let empty: GameBranchPackage =
            serde_json::from_str(r#"{"package_id":"p","categories":[]}"#).unwrap();
        assert!(empty.categories.is_empty(), "empty categories");
        let null: GameBranchPackage =
            serde_json::from_str(r#"{"package_id":"p","categories":null}"#).unwrap();
        assert!(null.categories.is_empty(), "null categories");
        assert!(
            serde_json::from_str::<GameBranchPackage>(r#"{"categories":[{"category_id":null}]}"#)
                .is_err(),
            "only the top-level categories null is forgiven"
        );
    }

    /// Inside one category, `scenarios: null` and an absent list are
    /// tolerated as `None`, and `[]` stays an explicit empty list; the
    /// selection reads all three as FULL. The tolerance is girpr-side
    /// and unchanged by the top-level `categories: null` collapse.
    fn branch_category_scenarios_null_is_tolerated_inside_a_category() {
        let null_scenarios: GameBranchPackage = serde_json::from_str(
            r#"{"categories":[{"category_id":"1","matching_field":"game","type":"CATEGORY_TYPE_RESOURCE","scenarios":null}]}"#,
        )
        .unwrap();
        assert_eq!(null_scenarios.categories[0].scenarios, None);
        let absent: GameBranchPackage = serde_json::from_str(
            r#"{"categories":[{"category_id":"1","matching_field":"game","type":"CATEGORY_TYPE_RESOURCE"}]}"#,
        )
        .unwrap();
        assert_eq!(absent.categories[0].scenarios, None);
        let empty: GameBranchPackage = serde_json::from_str(
            r#"{"categories":[{"category_id":"1","matching_field":"game","type":"CATEGORY_TYPE_RESOURCE","scenarios":[]}]}"#,
        )
        .unwrap();
        assert_eq!(empty.categories[0].scenarios, Some(Vec::new()));
    }

    /// A live-shaped branch payload parses with the full const-name wire
    /// strings, and the DTO constants spell exactly those strings.
    fn branch_categories_carry_the_live_wire_const_spellings() {
        assert_eq!(CATEGORY_TYPE_RESOURCE, "CATEGORY_TYPE_RESOURCE");
        assert_eq!(CATEGORY_TYPE_AUDIO, "CATEGORY_TYPE_AUDIO");
        assert_eq!(CATEGORY_SCENARIO_FULL, "CATEGORY_SCENARIO_FULL");
        assert_eq!(CATEGORY_SCENARIO_BASE, "CATEGORY_SCENARIO_BASE");
        let pkg: GameBranchPackage = serde_json::from_str(
            r#"{"package_id":"p","branch":"main","tag":"7.2.0","categories":[
                {"category_id":"10016","matching_field":"game","type":"CATEGORY_TYPE_RESOURCE","scenarios":["CATEGORY_SCENARIO_FULL"]},
                {"category_id":"10018","matching_field":"en-us","type":"CATEGORY_TYPE_AUDIO","scenarios":["CATEGORY_SCENARIO_FULL","CATEGORY_SCENARIO_BASE"]}
            ]}"#,
        )
        .unwrap();
        assert_eq!(pkg.categories.len(), 2);
        assert_eq!(pkg.categories[0].category_id, "10016");
        assert_eq!(pkg.categories[0].matching_field, "game");
        assert_eq!(pkg.categories[0].category_type, "CATEGORY_TYPE_RESOURCE");
        assert_eq!(
            pkg.categories[0].scenarios,
            Some(vec!["CATEGORY_SCENARIO_FULL".to_string()])
        );
        assert_eq!(pkg.categories[1].category_id, "10018");
        assert_eq!(pkg.categories[1].category_type, "CATEGORY_TYPE_AUDIO");
    }

    /// `get_patch_build` goes through the shared wrapper rules but with the
    /// POST verb; the whole request is the query string, with no body or tag.
    #[tokio::test]
    async fn get_patch_build_posts_the_query_and_decodes_the_wrapper() {
        use girpr_loopback_mock::{Reply, ScriptedServer};

        let server = ScriptedServer::start(vec![Reply::new(
            200,
            r#"{"retcode":0,"message":"OK","data":{"build_id":"b","patch_id":"p","tag":"5.1.0","manifests":[]}}"#,
        )]);
        let client = HypClient::new_with_bases(
            Biz::Hk4eGlobal,
            "http://hyp.test/api".into(),
            server.uri(),
            BackoffPolicy::none(),
        )
        .unwrap();
        let pkg = GameBranchPackage {
            package_id: "pkg id".into(),
            branch: "main".into(),
            password: "p@ss/word".into(),
            tag: "5.1.0".into(),
            diff_tags: vec![],
            categories: vec![],
        };

        let build = client.get_patch_build(&pkg).await.unwrap();
        assert_eq!(build.build_id, "b");

        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "POST");
        assert_eq!(
            requests[0].target,
            "/getPatchBuild?branch=main&package_id=pkg%20id&password=p%40ss%2Fword"
        );
    }

    /// Only a present, non-empty identity that names something else is a
    /// mismatch; absence and an empty value carry nothing to check, and an
    /// empty request has no identity to compare against.
    fn identity_mismatch_checks_only_a_present_different_value() {
        assert_eq!(identity_mismatch(None, "5.1.0"), None);
        assert_eq!(identity_mismatch(Some(""), "5.1.0"), None);
        assert_eq!(identity_mismatch(Some("5.1.0"), "5.1.0"), None);
        assert_eq!(identity_mismatch(Some("5.0.0"), "5.1.0"), Some("5.0.0"));
        assert_eq!(identity_mismatch(Some("5.0.0"), ""), None);
    }

    fn config_with_game(game: Option<GameIdRef>) -> GameConfig {
        GameConfig {
            exe_file_name: String::new(),
            audio_pkg_scan_dir: String::new(),
            audio_pkg_res_dir: String::new(),
            audio_pkg_cache_dir: String::new(),
            default_download_mode: String::new(),
            res_category_dir: String::new(),
            blacklist_dir: String::new(),
            enable_resource_blacklist: false,
            game,
        }
    }

    fn game_config_biz_mismatch_is_reported_only_when_declared() {
        let absent = config_with_game(None);
        assert_eq!(absent.biz_mismatch("hk4e_global"), None);

        let empty = config_with_game(Some(GameIdRef {
            id: "gopR6Cufr3".into(),
            biz: String::new(),
        }));
        assert_eq!(empty.biz_mismatch("hk4e_global"), None);

        let matching = config_with_game(Some(GameIdRef {
            id: "gopR6Cufr3".into(),
            biz: "hk4e_global".into(),
        }));
        assert_eq!(matching.biz_mismatch("hk4e_global"), None);

        let different = config_with_game(Some(GameIdRef {
            id: "1Z8W5NHUQb".into(),
            biz: "hk4e_cn".into(),
        }));
        assert_eq!(
            different.biz_mismatch("hk4e_global"),
            Some("hk4e_cn"),
            "a present biz for another launcher is a mismatch"
        );
    }

    /// Only the two host keys a region can produce resolve to production
    /// bases; every region's own key resolves to its family's bases, and
    /// any other key — empty, mis-cased, padded, or simply unknown — is an
    /// explicit error instead of a silent overseas mapping.
    fn production_bases_map_only_the_two_known_host_keys() {
        for (key, host) in [("mihoyo", Host::Mhy), ("hoyoverse", Host::Hyv)] {
            assert_eq!(
                production_bases(key).expect("a known host key resolves"),
                (host.hyp_base().to_string(), host.sophon_base().to_string()),
                "{key:?} resolves to its family's bases"
            );
        }
        for region in [Biz::Hk4eCn, Biz::Hk4eGlobal, Biz::Hk4eBilibili] {
            let host = region.host();
            assert_eq!(
                production_bases(region.endpoints().0).expect("every region's host key resolves"),
                (host.hyp_base().to_string(), host.sophon_base().to_string()),
                "{region:?} resolves through its endpoints host key"
            );
        }
        for key in ["", "MIHOYO", "mihoyo ", "cn", "global"] {
            let err = production_bases(key)
                .expect_err("an unknown host key must not resolve to a region");
            let chain = format!("{err:#}");
            assert!(
                chain.contains("unknown production host region"),
                "{key:?}: {chain}"
            );
        }
    }

    fn chunk_build_tag_mismatch_is_reported_only_when_declared() {
        let build = |tag: &str| ChunkBuild {
            build_id: "b".into(),
            tag: tag.into(),
            manifests: vec![],
        };
        assert_eq!(build("").tag_mismatch("5.1.0"), None);
        assert_eq!(build("5.1.0").tag_mismatch("5.1.0"), None);
        assert_eq!(build("5.0.0").tag_mismatch("5.1.0"), Some("5.0.0"));
        assert_eq!(build("5.0.0").tag_mismatch(""), None);
    }

    /// The first-wave lists are taken first-entry-or-error: an answer with
    /// more than one entry yields the first (the request names one game),
    /// and an entry-less answer is refused instead of defaulted, on both
    /// the config and the branch route.
    #[tokio::test]
    async fn first_wave_lists_take_the_first_entry_and_refuse_an_empty_answer() {
        fn client_at(base: &str) -> HypClient {
            HypClient::new_with_bases(
                Biz::Hk4eGlobal,
                base.to_string(),
                base.to_string(),
                BackoffPolicy::none(),
            )
            .expect("the loopback base resolves")
        }

        let empty_configs = serve_bodies(vec![
            r#"{"retcode":0,"message":"OK","data":{"launch_configs":[]}}"#,
        ])
        .await;
        let err = client_at(&empty_configs.uri())
            .game_config()
            .await
            .expect_err("an answer with no launch config cannot be defaulted");
        assert!(
            format!("{err:#}").contains("empty launch_configs for this game"),
            "{err:#}"
        );
        assert_eq!(empty_configs.hits().await, 1, "the refusal is final");

        let empty_branches = serve_bodies(vec![
            r#"{"retcode":0,"message":"OK","data":{"game_branches":[]}}"#,
        ])
        .await;
        let err = client_at(&empty_branches.uri())
            .game_branch()
            .await
            .expect_err("an answer with no branch cannot be defaulted");
        assert!(
            format!("{err:#}").contains("empty game_branches"),
            "{err:#}"
        );
        assert_eq!(empty_branches.hits().await, 1, "the refusal is final");

        let two_configs = serve_bodies(vec![
            r#"{"retcode":0,"message":"OK","data":{"launch_configs":[{"exe_file_name":"first.exe","default_download_mode":"DOWNLOAD_MODE_CHUNK"},{"exe_file_name":"second.exe","default_download_mode":"DOWNLOAD_MODE_FILE"}]}}"#,
        ])
        .await;
        let config = client_at(&two_configs.uri())
            .game_config()
            .await
            .expect("the first entry is the requested game's config");
        assert_eq!(config.exe_file_name, "first.exe");
        assert_eq!(config.default_download_mode, "DOWNLOAD_MODE_CHUNK");

        let two_branches = serve_bodies(vec![
            r#"{"retcode":0,"message":"OK","data":{"game_branches":[{"main":{"package_id":"first","branch":"main","password":"","tag":"5.1.0"}},{"main":{"package_id":"second","branch":"main","password":"","tag":"9.9.9"}}]}}"#,
        ])
        .await;
        let branch = client_at(&two_branches.uri())
            .game_branch()
            .await
            .expect("the first entry is the requested game's branch");
        assert_eq!(branch.main.package_id, "first");
        assert_eq!(branch.main.tag, "5.1.0");
    }

    /// Pure HYP parsing, URL and identity cases share one process. The loopback
    /// server cases stay separate: their premise needs a socket and a deadline.
    /// Each case here still runs under its own label, so a failure names the
    /// premise that broke and keeps the original assertion message.
    #[test]
    fn pure_hyp_parsing_and_url_cases() {
        check_case(
            "the_measured_terminal_retcodes_are_terminal_and_nothing_else_is",
            the_measured_terminal_retcodes_are_terminal_and_nothing_else_is,
        );
        check_case("wrapper_node_parse", wrapper_node_parse);
        check_case(
            "number_or_string_sizes_keep_the_full_i64_range",
            number_or_string_sizes_keep_the_full_i64_range,
        );
        check_case(
            "negative_sizes_are_kept_for_the_consumer_to_clamp",
            negative_sizes_are_kept_for_the_consumer_to_clamp,
        );
        check_case(
            "manifest_file_sizes_tolerate_padded_string_spellings",
            manifest_file_sizes_tolerate_padded_string_spellings,
        );
        check_case(
            "manifest_url_descriptors_tolerate_string_number_and_absent_spellings",
            manifest_url_descriptors_tolerate_string_number_and_absent_spellings,
        );
        check_case(
            "hyp_url_carries_the_per_launcher_channel",
            hyp_url_carries_the_per_launcher_channel,
        );
        check_case(
            "sophon_build_url_joins_branch_and_omits_tag_for_latest",
            sophon_build_url_joins_branch_and_omits_tag_for_latest,
        );
        check_case(
            "patch_build_url_is_query_only_and_has_no_tag",
            patch_build_url_is_query_only_and_has_no_tag,
        );
        check_case(
            "patch_build_deserialises_string_sizes_and_ignores_unused_keys",
            patch_build_deserialises_string_sizes_and_ignores_unused_keys,
        );
        check_case(
            "branch_categories_absent_empty_and_null_collapse_to_empty",
            branch_categories_absent_empty_and_null_collapse_to_empty,
        );
        check_case(
            "branch_category_scenarios_null_is_tolerated_inside_a_category",
            branch_category_scenarios_null_is_tolerated_inside_a_category,
        );
        check_case(
            "branch_categories_carry_the_live_wire_const_spellings",
            branch_categories_carry_the_live_wire_const_spellings,
        );
        check_case(
            "identity_mismatch_checks_only_a_present_different_value",
            identity_mismatch_checks_only_a_present_different_value,
        );
        check_case(
            "game_config_biz_mismatch_is_reported_only_when_declared",
            game_config_biz_mismatch_is_reported_only_when_declared,
        );
        check_case(
            "chunk_build_tag_mismatch_is_reported_only_when_declared",
            chunk_build_tag_mismatch_is_reported_only_when_declared,
        );
        check_case(
            "production_bases_map_only_the_two_known_host_keys",
            production_bases_map_only_the_two_known_host_keys,
        );
    }

    fn check_case(label: &str, case: fn()) {
        println!("case: {label}");
        case();
    }
}
