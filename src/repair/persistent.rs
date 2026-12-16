//! The plan half's persistent decisions: query, verify, plan, guard.
//!
//! This module owns the product-side wiring around three acyclic leaves:
//! `girpr-dispatch` (the query), `girpr-fetch::persistent` (the required
//! manifest fetches and gates) and `girpr-persistent-plan` (the pure plan and
//! the path-scope predicates). Nothing here writes a marker or a mirror, spends
//! a hotfix byte, or decides a new exit code: every failure is mapped onto the
//! existing metadata/usage codes at the raise site.
//!
//! The whole module is inert unless `--with-persistent` was passed. An
//! unflagged run never constructs a transport, never calls this provider and
//! never grows a `SUMMARY` key.

use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, anyhow};
use girpr_dispatch::{
    BaseRevisionFetcher, BytesFetcher, DispatchError, DispatchInfo, DispatchQuery,
    PrefetchingFetcher, STARWARD_URL, query_dispatch,
};
use girpr_fetch::bounded::{CappedReadError, read_capped_body};
use girpr_fetch::persistent::{MAX_MANIFEST_BYTES, fetch_all_manifests, parse_manifest};
use girpr_model::Region;
use girpr_persistent_plan::{
    BaseTree, Folder, ManifestInput, ManifestKind, MarkerSet, PersistentPlan, ScopeDecision,
    asset_rel, base_res_version_hash_marker, build_plan, folder_for, parse_rows, scope_decision,
};
use girpr_repair_plan::PathScope;
use reqwest::Client;
use tokio::runtime::Handle;

use super::spawn_blocking_traced;
use crate::config::{RunCtx, RunFailure};
use crate::retry::BackoffPolicy;
use crate::util;

/// Why an injected [`DispatchOverride`] failed the query.
///
/// The seam exists so a test can model any dispatcher-side failure — a
/// decoder refusal, a transport failure, a version disagreement — in its
/// established wording. This carries that account verbatim: its `Display`
/// is the message itself, so the pinned `dispatcher query failed:` prefix
/// the dispatch failure mapping adds renders exactly what the string form carried,
/// while the seam's return type names the failure it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchOverrideError {
    message: String,
}

impl DispatchOverrideError {
    /// An override failure carrying `message` as its whole account.
    pub fn new(message: impl Into<String>) -> Self {
        DispatchOverrideError {
            message: message.into(),
        }
    }
}

impl fmt::Display for DispatchOverrideError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DispatchOverrideError {}

impl From<String> for DispatchOverrideError {
    fn from(message: String) -> Self {
        DispatchOverrideError::new(message)
    }
}

impl From<&str> for DispatchOverrideError {
    fn from(message: &str) -> Self {
        DispatchOverrideError::new(message)
    }
}

/// The closure behind [`DispatchOverride`].
type DispatchOverrideFn = Arc<
    dyn Fn(Region, &str) -> std::result::Result<DispatchInfo, DispatchOverrideError> + Send + Sync,
>;

/// A test-only replacement for the dispatcher query.
///
/// The product path always leaves this `None` and calls the real provider. A
/// test supplies a closure that returns either a canned [`DispatchInfo`] whose
/// descriptor URLs name its loopback origin, or a [`DispatchOverrideError`]
/// modelling a decoder/transport failure. It is a value on `RunCtx` rather
/// than global state, so a run's behaviour is fully determined by its own
/// configuration.
#[derive(Clone)]
pub struct DispatchOverride(DispatchOverrideFn);

impl DispatchOverride {
    pub fn new(
        f: impl Fn(Region, &str) -> std::result::Result<DispatchInfo, DispatchOverrideError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self(Arc::new(f))
    }

    fn query(
        &self,
        biz: Region,
        latest: &str,
    ) -> std::result::Result<DispatchInfo, DispatchOverrideError> {
        (self.0)(biz, latest)
    }
}

impl fmt::Debug for DispatchOverride {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DispatchOverride(…)")
    }
}

/// Every dispatcher-side failure is a metadata failure with the pinned log
/// prefix, whatever layer produced it (key unwrap, transport, decrypt, decode,
/// version/codename disagreement, or the injected test seam).
pub fn dispatch_failure(e: impl fmt::Display) -> RunFailure {
    RunFailure::metadata(anyhow!("dispatcher query failed: {e}"))
}

// ---------------------------------------------------------------------------
// The provider's transport: injected into the synchronous decoder leaf.
// ---------------------------------------------------------------------------

/// A plain GET, used for both the metadata/dispatcher URLs and the second
/// `base_revision` GET. The decoder leaf is synchronous by design; the product
/// drives these futures on the runtime handle captured before the blocking
/// task is spawned, so no nested runtime is ever built.
///
/// The bound covers the whole exchange — connect, status and body — because
/// the synchronous caller cannot impose one of its own: a host that accepts a
/// socket and then stays quiet used to hang the run forever. Every dispatcher
/// GET (the metadata reads, the best-effort Starward fallback read and the
/// base-revision read) shares this one transport, so bounding it bounds all
/// of them without changing the synchronous `BytesFetcher`/
/// `BaseRevisionFetcher` seam.
const DISPATCH_GET_DEADLINE: Duration = Duration::from_secs(30);

/// Hard ceiling on one dispatcher GET body, enforced as the pieces arrive.
///
/// The files this transport reads are KiB-scale — the master JSON under a
/// KiB, the stamp table a few KiB, a per-biz preset roughly 13 KiB, and
/// `base_revision` one short line — so one mebibyte sits far above any of
/// them while keeping the buffer a hostile origin can force bounded. The
/// deadline above bounds how long a read may take; this bounds how much it
/// may hold, which a fast origin would otherwise blow straight through.
const MAX_DISPATCH_BODY_BYTES: usize = 1 << 20;

/// Ceiling for the one exception: Starward's static cutscene collection,
/// which is not a KiB-scale metadata file but a ~760 KiB JSON (mostly
/// cutscene entries) that grows with every game version and happens to
/// carry a fallback `dispatch` seed/key section. Eight mebibytes leaves
/// years of growth headroom while keeping the buffer bounded; exceeding
/// it only loses that best-effort fallback tier, never the Collapse path.
/// The per-URL selection lives in `HttpTransport::bytes`.
const MAX_STARWARD_BODY_BYTES: usize = 8 << 20;

struct HttpTransport {
    client: Client,
    handle: Handle,
    deadline: Duration,
    max_bytes: usize,
}

impl HttpTransport {
    /// The product transport: one bounded window per dispatcher GET.
    fn new(client: Client, handle: Handle) -> Self {
        Self {
            client,
            handle,
            deadline: DISPATCH_GET_DEADLINE,
            max_bytes: MAX_DISPATCH_BODY_BYTES,
        }
    }

    fn bytes(&self, url: &str) -> std::result::Result<Vec<u8>, DispatchError> {
        let client = self.client.clone();
        let url = url.to_owned();
        let deadline = self.deadline;
        let max_bytes = self.max_bytes;
        self.handle.block_on(async move {
            let exchange = async {
                let response = client
                    .get(&url)
                    .send()
                    .await
                    .map_err(|e| DispatchError::Transport(format!("GET {url}: {e}")))?;
                let status = response.status();
                if !status.is_success() {
                    return Err(DispatchError::Transport(format!(
                        "GET {url}: status {status}"
                    )));
                }
                // Capped as the pieces arrive, inside the same whole-exchange
                // deadline: the buffer stops at the ceiling, and the bytes
                // are handed over in place with no second full copy. The
                // Starward fallback file gets its own larger ceiling (see
                // `MAX_STARWARD_BODY_BYTES`); every other URL keeps the
                // KiB-scale dispatch bound.
                let cap = if url.as_str() == STARWARD_URL {
                    MAX_STARWARD_BODY_BYTES
                } else {
                    max_bytes
                };
                match read_capped_body(response.bytes_stream(), cap).await {
                    Ok(body) => Ok(body),
                    Err(CappedReadError::TooLarge { cap }) => Err(DispatchError::Transport(
                        format!("read body {url}: body exceeds {cap} bytes"),
                    )),
                    Err(CappedReadError::Source(e)) => {
                        Err(DispatchError::Transport(format!("read body {url}: {e}")))
                    }
                }
            };
            match tokio::time::timeout(deadline, exchange).await {
                Ok(result) => result,
                Err(_) => Err(DispatchError::Transport(format!(
                    "GET {url}: timed out after {deadline:?}"
                ))),
            }
        })
    }
}

impl BytesFetcher for HttpTransport {
    fn get(&self, url: &str) -> std::result::Result<Vec<u8>, DispatchError> {
        self.bytes(url)
    }
}

impl BaseRevisionFetcher for HttpTransport {
    fn get(&self, url: &str) -> std::result::Result<String, DispatchError> {
        let bytes = self.bytes(url)?;
        String::from_utf8(bytes)
            .map_err(|e| DispatchError::Proto(format!("base_revision is not UTF-8: {e}")))
    }
}

/// A dispatcher-query task's join failure, with its recovered payload.
///
/// The rendering goes through the shared leaf so a panicking query keeps its
/// own message under this site's label: the task error's `Display` uses the
/// runtime's generic task label (and drops a non-string payload), which is
/// not the text that says why the query failed. [`dispatch_failure`] still
/// owns the pinned prefix and the metadata class, exactly as before.
fn query_join_failure(error: tokio::task::JoinError) -> RunFailure {
    let wording =
        girpr_async_join::Wording::new("dispatcher query", girpr_async_join::DEFAULT_FALLBACK);
    dispatch_failure(anyhow!(
        "query task failed: {}",
        girpr_async_join::join_failure(error, &wording)
    ))
}

/// Query `query_cur_region` with `meta.latest` (never the local version).
///
/// The query itself is synchronous, so it runs on the blocking pool with the
/// caller's tracing dispatcher installed. The override is checked first and is
/// the only seam a test needs; an unflagged run never reaches this function.
pub async fn query(
    ctx: &RunCtx,
    latest: &str,
    http: &Client,
) -> std::result::Result<DispatchInfo, RunFailure> {
    let handle = Handle::current();
    let biz = ctx.biz;
    let latest = latest.to_owned();
    if let Some(override_) = ctx.persistent_dispatch_override.clone() {
        let query =
            spawn_blocking_traced(move || override_.query(biz, &latest).map_err(dispatch_failure))
                .await;
        return query.map_err(query_join_failure)?;
    }
    let client = http.clone();
    let query = spawn_blocking_traced(move || {
        // The master and stamp GETs are independent; the wrapper starts the
        // stamp read while the synchronous master read is in flight. The
        // base_revision GET still uses the bare transport — it needs the
        // dispatcher answer first and is not a metadata read.
        let transport = Arc::new(HttpTransport::new(client, handle));
        let prefetch = PrefetchingFetcher::new(Arc::clone(&transport));
        query_dispatch(
            DispatchQuery {
                biz,
                latest: &latest,
            },
            &prefetch,
            &*transport,
        )
        .map_err(dispatch_failure)
    })
    .await;
    query.map_err(query_join_failure)?
}

// ---------------------------------------------------------------------------
// Required manifests: verify against the descriptors before parsing.
// ---------------------------------------------------------------------------

/// Fetch all three dispatcher descriptors and parse their NDJSON bodies.
///
/// A failure here is fatal (`RunFailure::metadata`), never the best-effort
/// degradation the base manifest fan-out uses. The raw bytes stay in memory:
/// mirroring them belongs to the execute/post half.
pub async fn fetch_manifests(
    http: &Client,
    backoff: &BackoffPolicy,
    dispatch: &DispatchInfo,
    budget: &girpr_fetch::budget::ManifestBudget,
) -> std::result::Result<Vec<ManifestInput>, RunFailure> {
    let fetched = fetch_all_manifests(http, backoff, &dispatch.manifest_digests, budget)
        .await
        .map_err(|e| RunFailure::metadata(e.context("persistent manifest")))?;
    fetched
        .into_iter()
        .map(|f| {
            // The body stayed charged while it was buffered and through parse;
            // only now that the rows are owned is the charge returned.
            let rows = parse_manifest(&f.descriptor, &f.raw)
                .map_err(|e| RunFailure::metadata(e.context("persistent manifest")))?;
            let f = f.into_inner();
            Ok(ManifestInput {
                descriptor: f.descriptor,
                raw: f.raw,
                rows,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// The pure plan, wrapped with the two product-side inputs and scope guards.
// ---------------------------------------------------------------------------

/// The scope outcome the post phase needs: a suppressed run still repairs
/// in-scope files but publishes no marker block and no mirror.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Suppression {
    Proceed,
    Suppressed,
}

/// What the plan decided the persistent tier may claim, carried to the
/// execute and post halves so both publish from the same decision. The
/// `SUMMARY persistent=` word and the plan-out `scope` word are renderings
/// of this, via [`PersistentStatus::as_str`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersistentStatus {
    /// A writable run with nothing withheld: markers and mirrors publish.
    Published,
    /// A read-only mode or a printed plan: listed, nothing written.
    Listed,
    /// A suppressed scope withholds the revision claim.
    Suppressed,
    /// Purge-only does no persistent work.
    Skipped,
}

impl PersistentStatus {
    /// The published word for this status, at the emit boundary.
    pub fn as_str(self) -> &'static str {
        match self {
            PersistentStatus::Published => "published",
            PersistentStatus::Listed => "listed",
            PersistentStatus::Suppressed => "suppressed",
            PersistentStatus::Skipped => "skipped",
        }
    }
}

/// Everything the execute and post halves read about the persistent tier.
/// The dispatcher values are carried here so the later halves publish from the
/// same decisions the plan made; the rendered marker block lives in the plan
/// itself, so no second render can disagree with the scope guard.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct PersistentState {
    pub dispatch: DispatchInfo,
    pub plan: PersistentPlan,
    pub suppression: Suppression,
    /// Read-only modes only list, purge-only does no work, and a suppressed
    /// scope withholds the revision claim.
    pub status: PersistentStatus,
    /// `true` when `res_versions_streaming` was absent, so no
    /// `base_res_version_hash` marker was rendered.
    pub base_hash_omitted: bool,
}

impl PersistentState {
    /// The check-only persistent tick count: one per asset, mirror and marker
    /// that the persistent check leaves, plus a possible refreshed base-hash
    /// marker when the plan omitted its source. The floor of one covers the
    /// unreadable-base-hash early return, which ticks once with no per-item
    /// unit. This is the owner of the persistent half of the all-in budget.
    pub fn planned_check_ticks(&self) -> usize {
        let plan = &self.plan;
        (plan.assets.len()
            + plan.mirrors.len()
            + plan.markers.len()
            + usize::from(self.base_hash_omitted))
        .max(1)
    }
}

/// The unfiltered Sophon `rel -> md5` entries in manifest order: the force
/// rule must compare against the whole base manifest, even under a scope
/// that hides that rel. Duplicates are kept in order — the plan's folded
/// index resolves collisions first-entry-wins, which needs the order a map
/// would discard.
pub fn base_md5_entries(per_manifest: &[crate::sophon::FetchedManifest]) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    for fetched in per_manifest {
        for f in &fetched.files {
            if f.is_folder() || f.file.is_empty() {
                continue;
            }
            if let Ok(rel) = util::clean_rel(&f.file) {
                entries.push((rel, f.md5.clone()));
            }
        }
    }
    entries
}

/// Read the base marker's source, if it exists. Only `NotFound` is an
/// omission; an unreadable file is a metadata failure rather than a silently
/// wrong hash.
///
/// The read is capped at the manifest ceiling while streaming: the source
/// is a manifest of the same shape the fetch path caps at
/// [`MAX_MANIFEST_BYTES`], and a replaced or planted file past that line is
/// refused as unreadable instead of being held whole to hash.
pub fn read_base_hash_source(
    game_dir: &Path,
    exe_file_name: &str,
) -> std::result::Result<Option<Vec<u8>>, RunFailure> {
    read_base_hash_source_capped(game_dir, exe_file_name, MAX_MANIFEST_BYTES)
}

/// [`read_base_hash_source`] with its byte cap named, for tests that pin the
/// refusal at a cap a fixture can reach.
fn read_base_hash_source_capped(
    game_dir: &Path,
    exe_file_name: &str,
    cap: usize,
) -> std::result::Result<Option<Vec<u8>>, RunFailure> {
    let data_dir = girpr_persistent_plan::data_dir_name(exe_file_name)
        .map_err(|e| RunFailure::metadata(anyhow!("persistent plan: {e}")))?;
    let rel = format!("{data_dir}/StreamingAssets/res_versions_streaming");
    let path = util::contained_join(game_dir, &rel)
        .with_context(|| format!("resolve {rel}"))
        .map_err(RunFailure::metadata)?;
    match util::read_capped(&path, cap) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(util::BoundedReadError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(RunFailure::metadata(anyhow!("read {rel}: {e}"))),
    }
}

/// The hotfix rels a plain (unflagged) run can prove from the install
/// itself: both placements of every row in the on-disk dispatcher mirrors.
///
/// A run under `--with-persistent` widens the purge keep set from the live
/// dispatcher manifests. Without the flag there is no query, but an install
/// that ever received hotfixes — from this tool, from another launcher, or
/// from the game's own in-game download — carries the same manifests as
/// mirrors at `<data>/Persistent/{res,data,silence_data}_versions_persist`,
/// byte-identical to the dispatcher bodies. Each row names a hotfix file
/// whose placement (forced into `Persistent/` or new under
/// `StreamingAssets/`) was decided against the base manifest of its day,
/// which may since have changed; keeping both placements is the safe
/// direction (the other copy, if any, survives until a flagged run or a
/// refreshed mirror drops the row) and needs no base comparison.
///
/// Best effort by design: a missing mirror is the ordinary state of an
/// install that never took hotfixes and contributes nothing; a mirror that
/// exists but cannot be read or parsed is named in a warning and skipped,
/// so one damaged mirror never blocks the other two or the run. Each read
/// is capped at the manifest ceiling while streaming — the mirrors are
/// byte-identical to the fetched bodies that ceiling already bounds, so an
/// oversized local replacement is skipped like any other unreadable mirror
/// instead of being held whole to parse.
pub fn mirrored_expected_rels(game_dir: &Path, exe_file_name: &str) -> Vec<String> {
    mirrored_expected_rels_capped(game_dir, exe_file_name, MAX_MANIFEST_BYTES)
}

/// [`mirrored_expected_rels`] with its per-mirror byte cap named, for tests
/// that pin the skip at a cap a fixture can reach.
fn mirrored_expected_rels_capped(game_dir: &Path, exe_file_name: &str, cap: usize) -> Vec<String> {
    let data_dir = match girpr_persistent_plan::data_dir_name(exe_file_name) {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(
                "cannot read the on-disk Persistent mirrors for the purge keep set: {e}"
            );
            return Vec::new();
        }
    };
    let mut rels: Vec<String> = Vec::new();
    for kind in [ManifestKind::Res, ManifestKind::Data, ManifestKind::Silence] {
        let rel = format!("{data_dir}/Persistent/{}_versions_persist", kind.as_str());
        let path = match util::contained_join(game_dir, &rel) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(
                    "cannot resolve the on-disk mirror {rel} for the purge keep set: {e:#}"
                );
                continue;
            }
        };
        let bytes = match util::read_capped(&path, cap) {
            Ok(b) => b,
            Err(util::BoundedReadError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                continue;
            }
            Err(e) => {
                tracing::warn!("cannot read the on-disk mirror {rel} for the purge keep set: {e}");
                continue;
            }
        };
        let rows = match parse_rows(&bytes) {
            Ok(rows) => rows,
            Err(e) => {
                tracing::warn!("cannot parse the on-disk mirror {rel} for the purge keep set: {e}");
                continue;
            }
        };
        for row in rows {
            let folder = folder_for(&row.remote_name);
            for base in [BaseTree::StreamingAssets, BaseTree::Persistent] {
                if let Ok(rel) = asset_rel(exe_file_name, base, folder, &row.remote_name) {
                    rels.push(rel);
                }
            }
        }
    }
    rels.sort();
    rels.dedup();
    rels
}

/// Re-read the base hash source after the unit window and rebuild the one
/// marker whose bytes come from it.
///
/// The plan half renders `base_res_version_hash` from the bytes that were on
/// disk *before* the base repair ran. That repair can create or correct
/// `StreamingAssets/res_versions_streaming`, so publishing or checking the
/// plan-time marker would claim a revision for bytes the game no longer has —
/// the exact case where the game wipes its Persistent state. Post and check
/// both call this one helper, so they cannot disagree about the marker block.
///
/// Returns the marker block to use and whether the source is genuinely absent.
/// A marker rendered here replaces the stale one at the same, pinned position;
/// an absent source drops it entirely, and a source first created by repair adds
/// it back.
pub fn refresh_markers_after_repair(
    game_dir: &Path,
    exe_file_name: &str,
    state: &PersistentState,
) -> std::result::Result<(Vec<MarkerSet>, bool), RunFailure> {
    let source = read_base_hash_source(game_dir, exe_file_name)?;
    let base_path = asset_rel(
        exe_file_name,
        BaseTree::Persistent,
        Folder::Root,
        "base_res_version_hash",
    )
    .map_err(|e| RunFailure::metadata(anyhow!("persistent plan: {e}")))?;
    let mut markers: Vec<MarkerSet> = state
        .plan
        .markers
        .iter()
        .filter(|m| m.path != base_path)
        .cloned()
        .collect();
    if let Some(bytes) = source.as_deref() {
        let marker = base_res_version_hash_marker(exe_file_name, bytes)
            .map_err(|e| RunFailure::metadata(anyhow!("persistent plan: {e}")))?;
        // `render_markers` puts this one first; keep the same block order so a
        // refreshed publish writes exactly the shape a clean plan would.
        markers.insert(0, marker);
        Ok((markers, false))
    } else {
        Ok((markers, true))
    }
}

/// The audio list the base tier read (`getGameConfigs.audio_pkg_scan_dir`)
/// must name the same file the persistent tier would read. An empty config
/// value has no path to compare and is not a disagreement.
pub fn audio_scan_is_persistent(exe_file_name: &str, scan_dir: &str) -> bool {
    if scan_dir.is_empty() {
        return true;
    }
    match girpr_persistent_plan::data_dir_name(exe_file_name) {
        Ok(data_dir) => {
            scan_dir.eq_ignore_ascii_case(&format!("{data_dir}/Persistent/audio_lang_14"))
        }
        Err(_) => false,
    }
}

/// The usage refusal a marker/mirror scope decision maps to.
///
/// Shared by the plan guard in [`build`] and the post-phase re-check of the
/// refreshed marker block: the scope can only judge the markers that exist
/// at the moment it is asked, so a marker first created by the repair is
/// judged at publish time by this same refusal. `None` for the `Proceed`
/// and hotfix-suppression decisions, which are not refusals — a hidden
/// hotfix suppresses the block instead of refusing the run.
pub fn scope_usage_failure(scope: &PathScope, decision: &ScopeDecision<'_>) -> Option<RunFailure> {
    let (kind, path) = match decision {
        ScopeDecision::MarkersOutOfScope(path) => ("marker", path),
        ScopeDecision::MirrorOutOfScope(path) => ("mirror", path),
        ScopeDecision::Proceed | ScopeDecision::HotfixOutOfScope(_) => return None,
    };
    Some(RunFailure::usage(anyhow!(
        "--with-persistent writes the {kind} file at '{path}', which is outside the \
         active path scope (--include '{}' / --exclude '{}'); include it or drop one \
         of the two flags",
        scope.describe_includes(),
        scope.describe_excludes(),
    )))
}

/// What one persistent plan build reads: the run context the scope guards
/// consult, the two path spellings the parity check compares (the executable
/// name and the audio scan directory — same-typed, so named rather than
/// positional), the dispatcher answer, the already-fetched manifests, the
/// base-file entries, and the base version-hash bytes when the base file
/// supplied them.
pub struct BuildInputs<'a> {
    pub ctx: &'a RunCtx,
    pub exe_file_name: &'a str,
    pub audio_scan_dir: &'a str,
    pub dispatch: &'a DispatchInfo,
    pub fetched: Vec<ManifestInput>,
    pub base_entries: &'a [(String, String)],
    pub base_hash_source: Option<&'a [u8]>,
}

/// Build the plan and apply the two path-scope guards.
///
/// The byte for `base_res_version_hash` is read once by the caller and reused
/// for the plan's single marker render, so the guard sees exactly the marker
/// the post phase would publish. `meta.audio` is reused as-is: this tier never
/// writes a second `audio_lang_14`.
pub fn build(
    BuildInputs {
        ctx,
        exe_file_name,
        audio_scan_dir,
        dispatch,
        fetched,
        base_entries,
        base_hash_source,
    }: BuildInputs<'_>,
) -> std::result::Result<PersistentState, RunFailure> {
    // Verify the two paths name one file before assuming parity. The
    // selection itself is `meta.audio`, read-only; nothing is written here.
    if !audio_scan_is_persistent(exe_file_name, audio_scan_dir) {
        tracing::warn!(
            scan_dir = %audio_scan_dir,
            exe = %exe_file_name,
            "audio scan path differs from the persistent audio_lang_14 path; reusing the base selection"
        );
    }

    let mut plan = build_plan(
        exe_file_name,
        dispatch,
        base_entries,
        fetched,
        base_hash_source,
    )
    .map_err(|e| RunFailure::metadata(anyhow!("persistent plan: {e}")))?;

    // The path-scope guards inspect the **unfiltered** dispatcher set: a hotfix the
    // scope hides still makes a revision claim false even though the work list
    // will not contain it. Only after the verdict do we drop hidden assets
    // from the work list ("filtered-out paths do not exist").
    let scope = &ctx.path_scope;
    let suppression = if scope.is_active() {
        let decision = scope_decision(&plan, &plan.markers, |rel| scope.is_visible(rel));
        if let Some(failure) = scope_usage_failure(scope, &decision) {
            return Err(failure);
        }
        match decision {
            ScopeDecision::HotfixOutOfScope(path) => {
                tracing::warn!(
                    "persistent hotfix path '{path}' is outside the active path scope; \
                     marker block and mirrors are suppressed so no revision is claimed for a \
                     partial install"
                );
                Suppression::Suppressed
            }
            // `Proceed`, and the marker/mirror decisions the refusal above
            // already returned on.
            _ => Suppression::Proceed,
        }
    } else {
        Suppression::Proceed
    };

    if scope.is_active() {
        plan.assets.retain(|a| scope.is_visible(&a.rel));
        plan.total_bytes = plan
            .assets
            .iter()
            .fold(0u64, |sum, a| sum.saturating_add(a.size));
    }

    // The cache of the pure plan is not mutated by the scope filter above.
    let status = if ctx.purge_only {
        PersistentStatus::Skipped
    } else if ctx.readonly() || ctx.print_plan {
        PersistentStatus::Listed
    } else if suppression == Suppression::Suppressed {
        PersistentStatus::Suppressed
    } else {
        PersistentStatus::Published
    };
    Ok(PersistentState {
        dispatch: dispatch.clone(),
        plan,
        suppression,
        status,
        base_hash_omitted: base_hash_source.is_none(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RunExit;
    use girpr_persistent_plan::render_markers;

    #[test]
    fn dispatcher_failures_keep_the_metadata_code_and_the_pinned_prefix() {
        let failure = dispatch_failure("bad seed for 7.2.0");
        assert_eq!(failure.exit_code, RunExit::Metadata);
        assert!(
            format!("{failure:#}").starts_with("dispatcher query failed:"),
            "{failure:#}"
        );
        assert!(format!("{failure:#}").contains("bad seed"), "{failure:#}");
        // The override seam renders its message verbatim under the same
        // prefix, so typing its return changed no observable wording.
        let override_failure = dispatch_failure(DispatchOverrideError::new("bad seed for 7.2.0"));
        assert_eq!(override_failure.exit_code, RunExit::Metadata);
        assert_eq!(
            format!("{override_failure:#}"),
            format!("{failure:#}"),
            "a typed override failure renders exactly as its string did"
        );
    }

    /// A lost dispatcher-query task keeps the pinned prefix and the metadata
    /// class, and reports the payload under this site's label: a string
    /// payload as-is, a non-string payload marked with the fallback and its
    /// type rather than the generic task label.
    #[tokio::test]
    async fn a_lost_query_task_keeps_its_payload_under_the_pinned_prefix() {
        let task = tokio::spawn(async { panic!("dispatcher exploded") });
        let error = task.await.expect_err("the task panicked");
        let failure = query_join_failure(error);
        assert_eq!(failure.exit_code, RunExit::Metadata);
        let text = format!("{failure:#}");
        assert!(
            text.starts_with(
                "dispatcher query failed: query task failed: \
                 the dispatcher query task panicked:"
            ),
            "the failure keeps its prefix and label: {text}"
        );
        assert!(
            text.contains("dispatcher exploded"),
            "the payload is kept, not the generic task label: {text}"
        );

        let task = tokio::spawn(async { std::panic::panic_any(42u32) });
        let error = task.await.expect_err("the task panicked");
        let failure = query_join_failure(error);
        assert_eq!(failure.exit_code, RunExit::Metadata);
        let text = format!("{failure:#}");
        assert!(
            text.contains(girpr_async_join::DEFAULT_FALLBACK) && text.contains("TypeId"),
            "a non-string payload is marked, not silently the fallback: {text}"
        );
    }

    /// The synchronous decoder drives real GETs on the runtime handle from a
    /// blocking thread, so no nested runtime is built. The seam is exercised
    /// against a loopback origin with no production URL.
    #[tokio::test]
    async fn the_real_transport_drives_a_plain_get_from_a_blocking_thread() {
        use girpr_loopback_mock::{Reply, ScriptedServer};

        let server = ScriptedServer::start(vec![Reply::new(200, "99000004 aabbccdd\n")]);
        let handle = Handle::current();
        let client = Client::new();
        let url = format!("{}/StandaloneWindows64/base_revision", server.base());
        let body = spawn_blocking_traced(move || {
            let transport = HttpTransport::new(client, handle);
            <HttpTransport as BaseRevisionFetcher>::get(&transport, &url)
        })
        .await
        .expect("the blocking task joins");
        assert_eq!(body.expect("the GET succeeds"), "99000004 aabbccdd\n");
    }

    /// A host that accepts the socket and then stays quiet must hit the
    /// transport's bounded deadline instead of hanging the synchronous
    /// dispatcher. The outer guard is only a harness backstop; the short
    /// injected deadline is what the GET itself obeys.
    #[tokio::test]
    async fn a_stalled_host_hits_the_transport_deadline() {
        use std::time::Instant;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind a loopback listener");
        let url = format!("http://{}/never", listener.local_addr().expect("addr"));
        let hold = tokio::spawn(async move {
            if let Ok((socket, _)) = listener.accept().await {
                // Hold the connection open well past the injected deadline.
                tokio::time::sleep(Duration::from_secs(2)).await;
                drop(socket);
            }
        });
        let handle = Handle::current();
        let client = Client::new();
        let started = Instant::now();
        let result = tokio::time::timeout(Duration::from_secs(2), async {
            spawn_blocking_traced(move || {
                let mut transport = HttpTransport::new(client, handle);
                transport.deadline = Duration::from_millis(50);
                <HttpTransport as BytesFetcher>::get(&transport, &url)
            })
            .await
            .expect("blocking task joins")
        })
        .await
        .expect("the stalled host must hit the injected deadline")
        .expect_err("a host that never answers cannot succeed");
        let elapsed = started.elapsed();
        match result {
            DispatchError::Transport(text) => assert!(
                text.contains("timed out after 50ms"),
                "the deadline must be the reported cause: {text}"
            ),
            other => panic!("a transport timeout stays a transport error: {other}"),
        }
        assert!(
            elapsed < Duration::from_secs(1),
            "the GET must finish near its deadline, not hang: {elapsed:?}"
        );
        println!("stalled dispatcher host: deadline=50ms elapsed={elapsed:?}");
        hold.abort();
    }

    /// One GET through the real transport with an injected byte ceiling,
    /// driven from a blocking thread exactly as the product drives it. The
    /// hit count rides along so a test can pin that the refusal came from
    /// the one scripted answer.
    async fn transport_get_with_cap(
        body: &str,
        cap: usize,
    ) -> (std::result::Result<Vec<u8>, DispatchError>, usize) {
        use girpr_loopback_mock::{Reply, ScriptedServer};

        let server = ScriptedServer::start(vec![Reply::new(200, body)]);
        let handle = Handle::current();
        let client = Client::new();
        let url = format!("{}/StandaloneWindows64/base_revision", server.base());
        let result = spawn_blocking_traced(move || {
            let mut transport = HttpTransport::new(client, handle);
            transport.max_bytes = cap;
            <HttpTransport as BytesFetcher>::get(&transport, &url)
        })
        .await
        .expect("the blocking task joins");
        let hits = server.hits();
        (result, hits)
    }

    /// A body past the transport's byte ceiling is refused as a transport
    /// error naming the ceiling, from the one scripted answer — the buffer
    /// stops at the cap instead of growing to whatever the origin sent.
    #[tokio::test]
    async fn a_body_past_the_byte_cap_is_refused_as_a_transport_error() {
        let (result, hits) = transport_get_with_cap("0123456789", 8).await;
        assert_eq!(hits, 1, "the refusal comes from the single scripted answer");
        match result {
            Err(DispatchError::Transport(text)) => assert!(
                text.contains("body exceeds 8 bytes"),
                "the ceiling must be the reported cause: {text}"
            ),
            other => panic!("an over-cap body stays a transport error: {other:?}"),
        }
    }

    /// A body of exactly the ceiling is accepted whole: the refusal is for
    /// the piece that crosses the line, not the one that reaches it.
    #[tokio::test]
    async fn a_body_at_exactly_the_byte_cap_is_accepted() {
        let (result, hits) = transport_get_with_cap("01234567", 8).await;
        assert_eq!(hits, 1);
        assert_eq!(result.expect("at the cap is accepted"), b"01234567");
    }

    /// One source of truth for the audio list. The path comes from the
    /// game config and is compared with the `<exe>_Data` name derived from the
    /// same config, never hardcoded.
    #[test]
    fn audio_scan_path_is_compared_with_the_persistent_list() {
        assert!(audio_scan_is_persistent(
            "GenshinImpact.exe",
            "GenshinImpact_Data/Persistent/audio_lang_14"
        ));
        assert!(audio_scan_is_persistent(
            "YuanShen.exe",
            "yuanshen_data/Persistent/audio_lang_14"
        ));
        assert!(audio_scan_is_persistent("GenshinImpact.exe", ""));
        assert!(!audio_scan_is_persistent(
            "GenshinImpact.exe",
            "Somewhere/else.txt"
        ));
        assert!(!audio_scan_is_persistent(
            "",
            "GenshinImpact_Data/Persistent/audio_lang_14"
        ));
    }

    /// The base entries keep manifest order, duplicates included, so the
    /// folded index's first-entry-wins rule sees the same order every run.
    /// A case-variant second entry never replaces the first entry's MD5.
    #[test]
    fn base_entries_keep_manifest_order_for_the_folded_first_win() {
        use crate::sophon::{FetchedManifest, SophonChunkFile};
        use girpr_persistent_plan::placement::PlacementDecision;

        fn file(file: &str, md5: &str, is_folder: bool) -> SophonChunkFile {
            SophonChunkFile {
                file: file.into(),
                chunks: vec![],
                r#type: if is_folder { 0x40 } else { 0 },
                size: 1,
                md5: md5.into(),
            }
        }

        let per_manifest = vec![
            FetchedManifest {
                url_prefix: "http://a".to_owned(),
                files: vec![
                    file("Game/Foo.dat", "11111111111111111111111111111111", false),
                    file("Game/Dir", "", true),
                    file("", "22222222222222222222222222222222", false),
                ],
            },
            FetchedManifest {
                url_prefix: "http://b".to_owned(),
                files: vec![
                    file("GAME/FOO.DAT", "22222222222222222222222222222222", false),
                    file("Game/Bar.dat", "33333333333333333333333333333333", false),
                ],
            },
        ];

        let entries = base_md5_entries(&per_manifest);
        assert_eq!(
            entries,
            vec![
                (
                    "Game/Foo.dat".to_owned(),
                    "11111111111111111111111111111111".to_owned()
                ),
                (
                    "GAME/FOO.DAT".to_owned(),
                    "22222222222222222222222222222222".to_owned()
                ),
                (
                    "Game/Bar.dat".to_owned(),
                    "33333333333333333333333333333333".to_owned()
                ),
            ],
            "folders and empty names are skipped; order and duplicates stay"
        );
        assert_eq!(
            base_md5_entries(&per_manifest),
            entries,
            "deriving the entries again yields the identical order"
        );

        let index = girpr_persistent_plan::BaseIndex::new(&entries);
        assert_eq!(
            index.placement_for("game/foo.dat", "11111111111111111111111111111111"),
            PlacementDecision::Omit,
            "the first entry in manifest order supplies the folded MD5"
        );
        assert_eq!(
            index.placement_for("game/foo.dat", "22222222222222222222222222222222"),
            PlacementDecision::Keep(BaseTree::Persistent),
            "the later case-variant entry never replaces the first"
        );
    }

    fn write_mirror(dir: &std::path::Path, name: &str, bytes: &[u8]) {
        let path = dir.join("GenshinImpact_Data/Persistent").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
    }

    const BLK_ROW: &str = "{\"remoteName\":\"blocks/00/11111111.blk\",\"md5\":\"b2d3f56bc197fd985d5965079b5e7148\",\"fileSize\":64}\n";
    const PCK_ROW: &str = "{\"remoteName\":\"English(US)/VO_TEST.pck\",\"md5\":\"5117f4269ca5456f8dd0e47ddd3e0832\",\"fileSize\":48}\n";
    const ROOT_ROW: &str = "{\"remoteName\":\"config.json\",\"md5\":\"d41d8cd98f00b204e9800998ecf8427e\",\"fileSize\":1}\n";

    /// Both placements of every mirrored row, deduped across mirrors: the
    /// placement was decided against a base manifest that may have moved
    /// on, so the keep set carries both trees.
    #[test]
    fn mirrored_rels_read_both_placements_from_the_on_disk_mirrors() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_persistent", "mirrors");
        assert!(
            mirrored_expected_rels(&dir, "GenshinImpact.exe").is_empty(),
            "no mirrors on disk means no mirrored rels"
        );
        write_mirror(
            &dir,
            "res_versions_persist",
            format!("{BLK_ROW}{PCK_ROW}").as_bytes(),
        );
        // The same row in a second mirror is listed once.
        write_mirror(
            &dir,
            "data_versions_persist",
            format!("{ROOT_ROW}{BLK_ROW}").as_bytes(),
        );

        assert_eq!(
            mirrored_expected_rels(&dir, "GenshinImpact.exe"),
            vec![
                "GenshinImpact_Data/Persistent/AssetBundles/blocks/00/11111111.blk",
                "GenshinImpact_Data/Persistent/AudioAssets/English(US)/VO_TEST.pck",
                "GenshinImpact_Data/Persistent/config.json",
                "GenshinImpact_Data/StreamingAssets/AssetBundles/blocks/00/11111111.blk",
                "GenshinImpact_Data/StreamingAssets/AudioAssets/English(US)/VO_TEST.pck",
                "GenshinImpact_Data/StreamingAssets/config.json",
            ]
        );
    }

    /// A mirror that exists but does not parse is skipped with a warning
    /// naming it; the remaining mirrors still contribute their rows.
    #[test]
    fn a_damaged_mirror_is_skipped_with_a_warning_and_the_rest_still_read() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_persistent", "mirrors_damaged");
        write_mirror(&dir, "res_versions_persist", b"not a manifest row\n");
        write_mirror(&dir, "data_versions_persist", ROOT_ROW.as_bytes());

        let rels = std::cell::RefCell::new(Vec::new());
        let logs = crate::repair::test_support::logs_of(|| {
            *rels.borrow_mut() = mirrored_expected_rels(&dir, "GenshinImpact.exe");
        });
        let rels = rels.into_inner();

        assert_eq!(
            rels,
            vec![
                "GenshinImpact_Data/Persistent/config.json",
                "GenshinImpact_Data/StreamingAssets/config.json",
            ]
        );
        assert!(
            logs.contains("GenshinImpact_Data/Persistent/res_versions_persist"),
            "the warning names the damaged mirror: {logs}"
        );
    }

    fn test_state(source: Option<&[u8]>) -> PersistentState {
        use crate::test_support::{ManifestKind, persistent_dispatch};

        let dispatch = persistent_dispatch(
            "http://127.0.0.1:1",
            "GenshinImpact",
            [
                (ManifestKind::Res, "res.ndjson", b""),
                (ManifestKind::Data, "data.ndjson", b""),
                (ManifestKind::Silence, "silence.ndjson", b""),
            ],
        );
        let markers = render_markers("GenshinImpact.exe", &dispatch, source).unwrap();
        PersistentState {
            dispatch,
            plan: PersistentPlan {
                assets: vec![],
                mirrors: vec![],
                markers,
                expected_rels: Arc::from(Vec::new()),
                total_bytes: 0,
            },
            suppression: Suppression::Proceed,
            status: PersistentStatus::Published,
            base_hash_omitted: source.is_none(),
        }
    }

    fn write_source(dir: &std::path::Path, bytes: &[u8]) {
        std::fs::create_dir_all(dir.join("GenshinImpact_Data/StreamingAssets")).unwrap();
        std::fs::write(
            dir.join("GenshinImpact_Data/StreamingAssets/res_versions_streaming"),
            bytes,
        )
        .unwrap();
    }

    /// The marker post publishes is hashed from the bytes on disk *after* the
    /// repair, not from the ones the plan half read.
    #[test]
    fn a_repaired_source_replaces_the_stale_base_hash_marker() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_persistent", "fresh_hash");
        let stale = b"pre repair bytes";
        let fresh = b"post repair bytes";
        let state = test_state(Some(stale));
        write_source(&dir, fresh);

        let (markers, omitted) =
            refresh_markers_after_repair(&dir, "GenshinImpact.exe", &state).unwrap();

        assert!(!omitted, "a source on disk is never an omission");
        assert_eq!(markers.len(), state.plan.markers.len());
        assert_eq!(markers[0].path, state.plan.markers[0].path);
        assert_eq!(markers[0].value, girpr_digest::md5_hex(fresh));
        assert_ne!(
            markers[0].value,
            girpr_digest::md5_hex(stale),
            "the stale pre-repair hash is never published"
        );
        assert_eq!(
            &markers[1..],
            &state.plan.markers[1..],
            "the rest of the block is unchanged"
        );
    }

    /// On a fresh install the plan omits the marker because the source
    /// was absent, but base repair created it, so post adds the marker back.
    #[test]
    fn a_source_created_by_the_repair_adds_the_omitted_marker() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_persistent", "created_hash");
        let fresh = b"created by base repair";
        let state = test_state(None);
        write_source(&dir, fresh);

        let (markers, omitted) =
            refresh_markers_after_repair(&dir, "GenshinImpact.exe", &state).unwrap();

        assert!(!omitted, "the omit status must flip back");
        assert_eq!(markers.len(), state.plan.markers.len() + 1);
        assert_eq!(markers[0].value, girpr_digest::md5_hex(fresh));
        assert_eq!(
            &markers[1..],
            &state.plan.markers[..],
            "the other markers stay put"
        );
    }

    /// A genuinely absent source keeps the omission: no marker is published
    /// or checked, even if the plan had rendered one from stale bytes.
    #[test]
    fn a_genuinely_absent_source_keeps_the_omission() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_persistent", "absent_hash");
        let state = test_state(Some(b"stale bytes"));

        let (markers, omitted) =
            refresh_markers_after_repair(&dir, "GenshinImpact.exe", &state).unwrap();

        assert!(omitted);
        assert_eq!(markers.len(), state.plan.markers.len() - 1);
        assert!(
            markers
                .iter()
                .all(|m| !m.path.contains("base_res_version_hash"))
        );
    }

    /// A base-hash source at exactly the cap is read whole; one byte past
    /// it is the metadata failure an unreadable source already is, naming
    /// the ceiling — never a silently truncated hash input.
    #[test]
    fn a_base_hash_source_past_the_cap_is_a_metadata_failure() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_persistent", "hash_cap");
        let at_cap = b"12345678";
        write_source(&dir, at_cap);
        assert_eq!(
            read_base_hash_source_capped(&dir, "GenshinImpact.exe", at_cap.len())
                .unwrap()
                .as_deref(),
            Some(at_cap.as_slice()),
            "exactly at the cap is accepted"
        );

        write_source(&dir, b"123456789");
        let err = read_base_hash_source_capped(&dir, "GenshinImpact.exe", at_cap.len())
            .expect_err("one byte past the cap is refused");
        assert_eq!(err.exit_code, RunExit::Metadata);
        let text = format!("{err:#}");
        assert!(
            text.contains("res_versions_streaming") && text.contains("exceeds 8 bytes"),
            "{text}"
        );
    }

    /// An absent source is still an omission at any cap, not a failure: the
    /// cap must not turn a fresh install into an unreadable one.
    #[test]
    fn an_absent_base_hash_source_is_still_an_omission() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_persistent", "hash_absent_cap");
        assert_eq!(
            read_base_hash_source_capped(&dir, "GenshinImpact.exe", 8)
                .unwrap()
                .as_deref(),
            None
        );
    }

    /// A mirror past the cap is skipped with the warning an unreadable
    /// mirror already gets, naming the mirror and the ceiling, while a
    /// mirror at exactly the cap still contributes its rows.
    #[test]
    fn an_oversized_mirror_is_skipped_like_any_unreadable_mirror() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_persistent", "mirror_cap");
        // The res mirror is two rows (past the cap); the data mirror is one
        // row of exactly the cap.
        write_mirror(
            &dir,
            "res_versions_persist",
            format!("{BLK_ROW}{PCK_ROW}").as_bytes(),
        );
        write_mirror(&dir, "data_versions_persist", ROOT_ROW.as_bytes());

        let cap = ROOT_ROW.len();
        let rels = std::cell::RefCell::new(Vec::new());
        let logs = crate::repair::test_support::logs_of(|| {
            *rels.borrow_mut() = mirrored_expected_rels_capped(&dir, "GenshinImpact.exe", cap);
        });
        let rels = rels.into_inner();

        assert_eq!(
            rels,
            vec![
                "GenshinImpact_Data/Persistent/config.json",
                "GenshinImpact_Data/StreamingAssets/config.json",
            ],
            "only the at-cap mirror contributes: {rels:?}"
        );
        assert!(
            logs.contains("GenshinImpact_Data/Persistent/res_versions_persist"),
            "the warning names the oversized mirror: {logs}"
        );
        assert!(
            logs.contains(&format!("exceeds {cap} bytes")),
            "the warning names the ceiling: {logs}"
        );
    }
}
