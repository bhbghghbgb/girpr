//! Manifest selection, fetch, and the local chunk-reuse map (docs/girpr/repair-chunk-spec.md step 3).
//!
//! Two things come out of here:
//! 1. the per-manifest file lists of the **latest** build (the plan's input),
//! 2. `path -> FileReuse` for the **local** build, so an
//!    unchanged chunk can be copied from the file already on disk instead of
//!    downloaded.
//!
//! Manifests are never cached inside `game_dir` (V1-SIMPLIFICATION S1: the
//! blob is streamed into memory, parsed, and not kept) — see
//! [`crate::sophon::fetch_manifest`].
//!
//! The selected manifests are fetched **concurrently**, but the fan-out is
//! bounded: one decoded manifest can be tens of MiB, so opening every fetch at
//! once would trade latency for peak memory. The bound is a small dedicated
//! cap, not the file-worker count, and is shared by every fan-out of a run via
//! [`ManifestBudget`]. Its two reserved pools keep best-effort local and patch
//! fetches from taking the slots required manifests need. A permit stays with
//! its decoded body until the consumer takes it in selection order, so bodies
//! completed behind a slow earlier selection remain charged to the bound
//! instead of freeing their slots for further fetches. Results are put back
//! in selection order as they arrive, so the plan's per-manifest order and the
//! error `fetch_latest` reports do not depend on completion order. Once the
//! first failure in selection order is settled, the remaining fetches are
//! dropped instead of waited out.
//!
//! Each latest manifest's content is validated as it lands (see
//! [`LatestManifestContent`]): an entry this run will plan whose chunk sizes,
//! digest spelling or chunk identity cannot describe the bytes the manifest
//! claims is a metadata error here, before any file is written, instead of
//! a whole-file digest failure after the in-place writes. Eligibility is
//! the plan build's own, so an entry the run would not touch cannot refuse
//! the run here either.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use anyhow::Context;
use futures_util::stream::{FuturesOrdered, StreamExt};
use girpr_chunk_layout::{RangeProblem, check_range_within};
use girpr_repair_plan::{LocalChunkMap, PathScope};
use reqwest::Client;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::hyp::ChunkBuild;
use crate::hyp::ChunkManifestMeta;
use crate::hyp::GameBranchCategory;
use crate::retry::BackoffPolicy;
use crate::sophon::{self, FetchedManifest, OldFileMap, SophonChunkFile, WantedManifest};

use crate::config::RunFailure;

// The budget is owned by the fetch crate so the patch and persistent fetches
// charge the same four slots as these two fan-outs; the old path is re-exported
// unchanged for the product caller and the tests here.
use girpr_fetch::budget::Budgeted;
pub use girpr_fetch::budget::{ManifestBudget, ManifestPriority};

/// The manifest fan-out for one branch, bounded by that branch's share of the
/// run-wide budget (two required + two best-effort slots by default).
fn manifest_concurrency(jobs: usize, capacity: usize) -> usize {
    jobs.clamp(1, capacity)
}

/// Which build's manifests a fan-out belongs to, for the log line.
#[derive(Clone, Copy)]
enum BuildKind {
    Latest,
    Local,
}

impl BuildKind {
    /// The wording that distinguishes the two fan-outs in the log.
    const fn log_prefix(self) -> &'static str {
        match self {
            Self::Latest => "manifest",
            Self::Local => "local manifest",
        }
    }

    /// The reserved pool this fan-out charges.
    const fn priority(self) -> ManifestPriority {
        match self {
            Self::Latest => ManifestPriority::Required,
            Self::Local => ManifestPriority::BestEffort,
        }
    }
}

/// One fetched manifest together with the per-fan-out permit it charged.
///
/// The budget permit travels separately in [`Budgeted`]; this value carries
/// the local semaphore permit. Both stay held while the decoded body is
/// buffered in the ordered results awaiting an earlier selection, and are
/// released only when the consumer takes the body, so bodies retained
/// behind a slow first selection count against the same bound as fetches
/// still in flight.
struct ManifestBody {
    files: Vec<SophonChunkFile>,
    _local_permit: Option<OwnedSemaphorePermit>,
}

/// The outcome of fetching one selected manifest, still carrying the
/// permits charged for its body until the consumer takes it.
type ManifestResult = anyhow::Result<Budgeted<ManifestBody>>;

/// A single manifest fetch, boxed so the tests can inject their own futures.
type ManifestFuture<'a> = Pin<Box<dyn Future<Output = ManifestResult> + 'a>>;

/// A bounded, concurrent fetch of the selected manifests of one build, read
/// back in selection order.
struct ManifestFetches<'a> {
    manifests: Vec<&'a ChunkManifestMeta>,
    /// `FuturesOrdered` owns the ordering: results are yielded in push order
    /// even though the fetches run concurrently and settle out of order.
    results: FuturesOrdered<ManifestFuture<'a>>,
    /// Which selection the next yielded result belongs to.
    next: usize,
}

/// The shared inputs of one manifest fan-out: the HTTP client and retry
/// policy to fetch with, the build whose manifests are selected, the
/// serving branch package's categories (the selection rule's primary
/// input; empty drives the fallback heuristic), the two selection sets
/// (audio languages to keep, paths to ignore), the file-job count the
/// per-fan-out buffer derives from, and the run-wide budget bounding
/// every fan-out together. Named rather than positional so the two
/// same-typed selection sets cannot be swapped at a call site.
pub struct ManifestFetch<'a> {
    pub http: &'a Client,
    pub backoff: &'a BackoffPolicy,
    pub build: &'a ChunkBuild,
    pub categories: &'a [GameBranchCategory],
    pub audio_langs: &'a std::collections::HashSet<girpr_audio_language::AudioCode>,
    pub ignore: &'a std::collections::HashSet<String>,
    pub jobs: usize,
    pub budget: ManifestBudget,
}

impl<'a> ManifestFetches<'a> {
    /// Start fetching `build`'s selected manifests. The per-fan-out buffer is
    /// `manifest_concurrency(jobs, pool capacity)`; the run-wide [`ManifestBudget`]
    /// is what bounds the total across the concurrently running fan-outs.
    fn start(
        ManifestFetch {
            http,
            backoff,
            build,
            categories,
            audio_langs,
            ignore,
            jobs,
            budget,
        }: ManifestFetch<'a>,
        kind: BuildKind,
    ) -> anyhow::Result<Self> {
        // Selection runs before any fetch future is spawned, so a
        // present-but-faulty category payload (or an empty chunk build)
        // refuses here, before any manifest request goes out. The build
        // tag names the serving build in the error chain.
        let manifests = sophon::select_manifests(build, categories, audio_langs, ignore)
            .with_context(|| {
                format!(
                    "manifest selection for build tag {:?} ({} categories, {} manifests)",
                    build.tag,
                    categories.len(),
                    build.manifests.len()
                )
            })?;
        let priority = kind.priority();
        let limit = manifest_concurrency(jobs, budget.capacity(priority));
        tracing::info!("{} concurrency={limit}", kind.log_prefix());
        // `FuturesOrdered` polls every fetch, so it does not bound concurrency
        // on its own. Two semaphores preserve the old peaks: a per-fan-out cap
        // of `limit` and the run-wide budget's reserved pool for this class.
        // Each permit travels with the fetched body (`Budgeted` for the
        // budget charge, `ManifestBody` for the local slot) until the
        // consumer takes it in selection order, so a body completed behind a
        // slow earlier selection stays charged and holds its slot: the
        // joined fan-outs cannot double the decoded manifests resident at
        // once, and no further fetch starts past the bound while the head
        // selection is still in flight.
        let local = Arc::new(Semaphore::new(limit));
        let results = manifests
            .iter()
            .copied()
            .map(|m| {
                let budget = budget.clone();
                let local = Arc::clone(&local);
                let hint = m.manifest.uncompressed_size.clamp(0, 64 << 20) as usize;
                Box::pin(async move {
                    let local = local.acquire_owned().await.ok();
                    let slot = budget.acquire(priority, hint).await;
                    let files = sophon::fetch_manifest(http, backoff, m).await?;
                    Ok(Budgeted::new(
                        ManifestBody {
                            files,
                            _local_permit: local,
                        },
                        slot,
                    ))
                }) as ManifestFuture<'a>
            })
            .collect::<FuturesOrdered<_>>();
        Ok(Self {
            manifests,
            results,
            next: 0,
        })
    }

    /// Build the reader around a futures stream the test controls, so the
    /// ordering guarantee can be driven by real completions rather than
    /// hand-fed results.
    #[cfg(test)]
    fn from_stream(
        manifests: Vec<&'a ChunkManifestMeta>,
        results: FuturesOrdered<ManifestFuture<'a>>,
    ) -> Self {
        Self {
            manifests,
            results,
            next: 0,
        }
    }

    /// The next manifest in selection order with its result, waiting only for
    /// that selection's fetch.
    ///
    /// `FuturesOrdered` yields in push order, so an error is returned as soon
    /// as every earlier selection has succeeded: the first failure in
    /// selection order. A caller that then stops iterating drops the fan-out,
    /// cancelling the fetches that have not finished instead of waiting out a
    /// slow sibling. A successful result still carries the permits charged
    /// for its body; taking it (and dropping it or unwrapping it) is what
    /// releases them.
    async fn next_ordered(&mut self) -> Option<(&'a ChunkManifestMeta, ManifestResult)> {
        let result = self.results.next().await?;
        let index = self.next;
        self.next += 1;
        Some((self.manifests[index], result))
    }
}

/// Cross-manifest state for validating the latest manifests' content.
///
/// One validator spans the whole fan-out because two of its rules are
/// join-wide: a file path's first occurrence wins (the same dedup the plan
/// build applies, in the same selection order), and a chunk id names one
/// blob under the build, so every entry carrying that id must describe the
/// same blob.
///
/// What is deliberately **not** refused here is a gap or a partial overlap
/// in a file's coverage: the writers zero-fill a gap and let the later
/// chunk win a shared range, and the whole-file digest judges the result
/// either way — both shapes repair end to end today. What is refused is a
/// contradiction no writer ordering can satisfy: two chunks claiming
/// exactly the same bytes under different digests, and one chunk id
/// describing two different blobs.
///
/// Eligibility mirrors the plan build (`girpr_repair_plan::build_plan`):
/// folder and nameless entries are skipped, an escaping path is left to
/// the plan build's own refusal, and the blacklist, the path scope and
/// the first-occurrence dedup all run before any chunk is judged — so an
/// entry this run will not touch cannot refuse the run here either. The
/// two layers must stay in step; if the plan build's filters move, this
/// mirror moves with them.
struct LatestManifestContent<'a> {
    /// The blacklist, keyed with `path_key` like the plan build's filter and
    /// the purge keep set, so all three answer to one spelling rule where
    /// the filesystem folds case.
    blacklist: HashSet<String>,
    scope: &'a PathScope,
    seen_paths: HashSet<String>,
    /// Chunk id -> the identity every entry carrying that id must agree on:
    /// the parsed uncompressed digest, the uncompressed size and the
    /// compressed size.
    chunk_identities: HashMap<String, (crate::util::Md5, i64, i64)>,
}

impl<'a> LatestManifestContent<'a> {
    fn new(blacklist: &HashSet<String>, scope: &'a PathScope) -> Self {
        Self {
            blacklist: blacklist
                .iter()
                .map(|r| crate::util::path::path_key(r))
                .collect(),
            scope,
            seen_paths: HashSet::new(),
            chunk_identities: HashMap::new(),
        }
    }

    /// Validate one fetched latest manifest's file list.
    fn validate(&mut self, files: &[SophonChunkFile]) -> anyhow::Result<()> {
        for f in files {
            if f.is_folder() || f.file.is_empty() {
                continue;
            }
            // The plan build refuses an escaping path with its own wording;
            // skip it here rather than invent a second one for the same
            // refusal. It still refuses the run there, before any write.
            let Ok(rel) = crate::util::clean_rel(&f.file) else {
                continue;
            };
            let key = crate::util::path::path_key(&rel);
            if self.blacklist.contains(&key)
                || !self.scope.is_visible(&rel)
                || !self.seen_paths.insert(key)
            {
                continue;
            }
            validate_latest_file(f, &rel, &mut self.chunk_identities)?;
        }
        Ok(())
    }
}

/// Judge one planned file entry's chunks: every range inside the declared
/// size (the same `check_range_within` rule the plan build applies), no
/// negative compressed size, a digest spelling that parses, one identity
/// per chunk id, and no two digests claiming exactly the same bytes.
fn validate_latest_file(
    f: &SophonChunkFile,
    rel: &str,
    chunk_identities: &mut HashMap<String, (crate::util::Md5, i64, i64)>,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        f.size >= 0,
        "manifest file {rel:?} has a negative size: {}",
        f.size
    );
    // (offset, uncompressed_size) -> digest, for the exact-range rule.
    let mut ranges: HashMap<(i64, i64), crate::util::Md5> = HashMap::new();
    for c in &f.chunks {
        match check_range_within(c.offset, c.uncompressed_size, f.size as u64) {
            Ok(_) => {}
            Err(RangeProblem::NegativeOffset(offset)) => {
                anyhow::bail!(
                    "manifest file {rel:?} chunk {:?} has a negative offset: {offset}",
                    c.id
                );
            }
            Err(RangeProblem::NegativeLen(len)) => {
                anyhow::bail!(
                    "manifest file {rel:?} chunk {:?} has a negative size: {len}",
                    c.id
                );
            }
            Err(RangeProblem::Overflow { offset, len }) => {
                anyhow::bail!(
                    "manifest file {rel:?} chunk {:?} range overflows: {offset} + {len}",
                    c.id
                );
            }
            Err(RangeProblem::PastEnd { end, bound }) => {
                anyhow::bail!(
                    "manifest file {rel:?} chunk {:?} ends at {end}, past the file's size {bound}",
                    c.id
                );
            }
        }
        anyhow::ensure!(
            c.compressed_size >= 0,
            "manifest file {rel:?} chunk {:?} has a negative compressed_size: {}",
            c.id,
            c.compressed_size
        );
        // A zero-length chunk covers no bytes and is dropped from the work
        // list by the plan build; its range was still validated above, so
        // a negative or past-end claim is refused rather than dropped. The
        // digest and id it carries are never read, so they are not judged.
        if c.uncompressed_size == 0 {
            continue;
        }
        anyhow::ensure!(
            !c.id.is_empty(),
            "manifest file {rel:?} has a chunk with an empty id at offset {}",
            c.offset
        );
        let Some(md5) = crate::util::Md5::try_parse_hex(&c.uncompressed_md5) else {
            anyhow::bail!(
                "manifest file {rel:?} chunk {:?} has an invalid uncompressed_md5: {:?}",
                c.id,
                c.uncompressed_md5
            );
        };
        let identity = (md5, c.uncompressed_size, c.compressed_size);
        match chunk_identities.entry(c.id.clone()) {
            Entry::Vacant(slot) => {
                slot.insert(identity);
            }
            Entry::Occupied(slot) if *slot.get() != identity => {
                anyhow::bail!(
                    "manifest file {rel:?} chunk {:?} conflicts with an earlier entry for the same chunk id",
                    c.id
                );
            }
            Entry::Occupied(_) => {}
        }
        match ranges.entry((c.offset, c.uncompressed_size)) {
            Entry::Vacant(slot) => {
                slot.insert(md5);
            }
            Entry::Occupied(slot) if *slot.get() != md5 => {
                anyhow::bail!(
                    "manifest file {rel:?} chunk {:?} claims the same range as an earlier chunk under a different digest",
                    c.id
                );
            }
            Entry::Occupied(_) => {}
        }
    }
    Ok(())
}

/// Fetch every wanted manifest of the latest build concurrently, bounded, and
/// keep each one's chunk URL prefix next to its file list (the plan needs the
/// pairing).
///
/// The output is in selection order. A failure is reported for the **first**
/// manifest in selection order that failed, not the first to finish: the
/// message is about what is wrong with the build, and completion order is an
/// accident of the network. Once that failure is settled — every earlier
/// selection has succeeded — the remaining fetches are cancelled rather than
/// awaited.
///
/// Each fetched manifest's content is validated before it joins the output
/// (see [`LatestManifestContent`]), against the run's blacklist and path
/// scope, so a semantically impossible entry is a metadata error here
/// rather than a digest failure after the repair writes.
pub async fn fetch_latest(
    fetch: ManifestFetch<'_>,
    blacklist: &HashSet<String>,
    scope: &PathScope,
) -> Result<Vec<FetchedManifest>, RunFailure> {
    // Selection failures (present-but-faulty categories, empty chunk
    // build) are metadata failures on the existing exit-2 path, raised
    // before any fetch is spawned.
    let mut fetches =
        ManifestFetches::start(fetch, BuildKind::Latest).map_err(RunFailure::metadata)?;
    let mut per_manifest: Vec<FetchedManifest> = Vec::new();
    // Content validation spans the fan-out (its dedup and chunk-identity
    // rules are join-wide), and the loop visits selections left to right, so
    // it also runs in selection order.
    let mut validator = LatestManifestContent::new(blacklist, scope);
    // The loop visits selections left to right, so the first error it meets is
    // the first failure in selection order. Returning here drops `fetches` and
    // with it every fetch still in flight.
    while let Some((m, body)) = fetches.next_ordered().await {
        let body = body
            .with_context(|| format!("manifest {}", m.matching_field))
            .map_err(RunFailure::metadata)?;
        // The permits the body carries stay held while it is validated
        // here; dropping the taken result after it joins the output
        // releases them. The files' retention in the output is the plan's
        // to account for.
        validator
            .validate(&body.files)
            .with_context(|| format!("manifest {}", m.matching_field))
            .map_err(RunFailure::metadata)?;
        tracing::info!(
            "manifest {}: {} entries",
            m.matching_field,
            body.files.len()
        );
        per_manifest.push(FetchedManifest {
            url_prefix: m.chunk_download.url_prefix.clone(),
            files: body.into_inner().files,
        });
    }
    Ok(per_manifest)
}

/// Build the chunk-reuse map and the old whole-file identities from the
/// local build — one fetched set, folded into both maps over the shared
/// cleaned walk ([`sophon::local_maps_from_files`]). Fully best-effort: a
/// manifest that will not fetch is skipped, a selection failure (faulty
/// categories, or an empty local build) warns and yields two empty maps
/// rather than failing the run — the hard fail is reserved for the
/// target/latest build in [`fetch_latest`] — and a missing local build simply
/// yields two empty maps (every chunk then downloads, and `--update` trust
/// has no old manifest to key on).
///
/// The fetches are concurrent and bounded the same way as [`fetch_latest`],
/// and the assembled `wanted` list is in selection order: when two manifests
/// describe the same path, the earlier one wins the first-occurrence rules in
/// [`sophon::build_local_chunk_map`]. Unlike [`fetch_latest`], a failure does
/// not settle the fan-out: every reachable manifest still contributes.
#[allow(clippy::too_many_arguments)] // the fan-out inputs plus the serving package's categories
pub async fn local_reuse_map(
    http: &Client,
    backoff: &BackoffPolicy,
    local_build: Option<&ChunkBuild>,
    categories: &[GameBranchCategory],
    audio_langs: &std::collections::HashSet<girpr_audio_language::AudioCode>,
    ignore: &std::collections::HashSet<String>,
    jobs: usize,
    budget: ManifestBudget,
) -> (LocalChunkMap, OldFileMap) {
    let Some(local_build) = local_build else {
        return (LocalChunkMap::new(), OldFileMap::new());
    };
    let mut fetches = match ManifestFetches::start(
        ManifestFetch {
            http,
            backoff,
            build: local_build,
            categories,
            audio_langs,
            ignore,
            jobs,
            budget,
        },
        BuildKind::Local,
    ) {
        Ok(fetches) => fetches,
        Err(e) => {
            // Best-effort contract: a local selection failure widens to
            // "nothing reusable", never a metadata failure.
            tracing::warn!("local manifest selection failed: {e:#}");
            return (LocalChunkMap::new(), OldFileMap::new());
        }
    };

    let mut wanted: Vec<WantedManifest> = Vec::new();
    while let Some((m, result)) = fetches.next_ordered().await {
        match result {
            Ok(body) => wanted.push(WantedManifest {
                meta: (*m).clone(),
                files: body.into_inner().files,
            }),
            Err(e) => tracing::warn!("local manifest {} failed: {}", m.matching_field, e),
        }
    }
    sophon::local_maps_from_files(wanted.iter().flat_map(|m| m.files.iter()))
}

/// Rebuild the reuse map — and the old whole-file identities — from the
/// latest manifests the plan already fetched.
///
/// When the installed version equals `latest`, the local build describes that
/// same build: fetching and decoding its manifests again would only duplicate
/// bytes the plan already holds. The map is rebuilt rather than dropped
/// because the unscanned estimate asks it about chunk membership and the write
/// paths ask it about offsets; both must stay exactly what they were.
/// Selection order is the caller's, so first-occurrence dedup keeps its
/// published behaviour. The identities folded from the same lists are the
/// old build's facts trivially (old == latest: every planned file whose
/// identity the latest manifests carry matches itself), which is exactly
/// what `--update`'s trust rule needs on a current install.
pub fn reuse_map_from_latest(per_manifest: &[FetchedManifest]) -> (LocalChunkMap, OldFileMap) {
    sophon::local_maps_from_files(per_manifest.iter().flat_map(|fetched| fetched.files.iter()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hyp::{ChunkManifestMeta, ManifestFile, ManifestUrl};
    use crate::test_origin::{InFlight, Reply, TestServer};
    use crate::util::md5::md5_digest;
    use girpr_fetch::budget::MAX_MANIFEST_CONCURRENCY;
    use std::collections::HashSet;
    use std::future::Future;
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll, Wake, Waker};
    use std::time::Duration;

    /// The three deterministic manifest bodies the canned tests serve, frozen
    /// from the prost + zstd(level 3) encoding the old `manifest_body` helper
    /// produced on every call. Each companion checksum is the MD5 of the
    /// decompressed protobuf — what the origin advertises and the fetch path
    /// verifies — so freezing the bytes keeps that byte contract intact. The
    /// tests still serve these exact bytes and assert against these exact
    /// checksums; only the per-test re-encode is gone.
    const OK_BODY: &[u8] = &[
        0x28, 0xb5, 0x2f, 0xfd, 0x20, 0x62, 0x4d, 0x02, 0x00, 0x14, 0x04, 0x0a, 0x60, 0x0a, 0x0b,
        0x67, 0x61, 0x6d, 0x65, 0x2f, 0x6f, 0x6b, 0x2e, 0x64, 0x61, 0x74, 0x12, 0x2d, 0x0a, 0x05,
        0x63, 0x68, 0x75, 0x6e, 0x6b, 0x12, 0x20, 0x33, 0x32, 0x31, 0x63, 0x33, 0x63, 0x66, 0x34,
        0x38, 0x36, 0x65, 0x64, 0x35, 0x30, 0x39, 0x31, 0x36, 0x34, 0x65, 0x64, 0x65, 0x63, 0x31,
        0x65, 0x31, 0x39, 0x38, 0x31, 0x66, 0x65, 0x63, 0x38, 0x20, 0x01, 0x28, 0x07, 0x20, 0x07,
        0x2a, 0x01, 0x00, 0xc1, 0x1a, 0x55, 0x14,
    ];
    const OK_CHECKSUM: &str = "87073374716da339ccbaab78e2af1738";

    const FIRST_BODY: &[u8] = &[
        0x28, 0xb5, 0x2f, 0xfd, 0x20, 0x63, 0x55, 0x02, 0x00, 0x24, 0x04, 0x0a, 0x61, 0x0a, 0x0c,
        0x67, 0x61, 0x6d, 0x65, 0x2f, 0x66, 0x6f, 0x6f, 0x2e, 0x64, 0x61, 0x74, 0x12, 0x2d, 0x0a,
        0x05, 0x63, 0x68, 0x75, 0x6e, 0x6b, 0x12, 0x20, 0x33, 0x32, 0x31, 0x63, 0x33, 0x63, 0x66,
        0x34, 0x38, 0x36, 0x65, 0x64, 0x35, 0x30, 0x39, 0x31, 0x36, 0x34, 0x65, 0x64, 0x65, 0x63,
        0x31, 0x65, 0x31, 0x39, 0x38, 0x31, 0x66, 0x65, 0x63, 0x38, 0x20, 0x01, 0x28, 0x07, 0x20,
        0x07, 0x2a, 0x01, 0x00, 0xc2, 0x1a, 0x55, 0x14,
    ];
    const FIRST_CHECKSUM: &str = "898fcd4b256b0b4120387ec0fa9ac26e";

    const LAST_BODY: &[u8] = &[
        0x28, 0xb5, 0x2f, 0xfd, 0x20, 0x65, 0x65, 0x02, 0x00, 0x44, 0x04, 0x0a, 0x63, 0x0a, 0x0c,
        0x67, 0x61, 0x6d, 0x65, 0x2f, 0x66, 0x6f, 0x6f, 0x2e, 0x64, 0x61, 0x74, 0x12, 0x2f, 0x0a,
        0x05, 0x63, 0x68, 0x75, 0x6e, 0x6b, 0x12, 0x20, 0x33, 0x32, 0x31, 0x63, 0x33, 0x63, 0x66,
        0x34, 0x38, 0x36, 0x65, 0x64, 0x35, 0x30, 0x39, 0x31, 0x36, 0x34, 0x65, 0x64, 0x65, 0x63,
        0x31, 0x65, 0x31, 0x39, 0x38, 0x31, 0x66, 0x65, 0x63, 0x38, 0x18, 0x63, 0x20, 0x01, 0x28,
        0x07, 0x20, 0x07, 0x2a, 0x01, 0x00, 0x44, 0x1b, 0x55, 0x14,
    ];
    const LAST_CHECKSUM: &str = "e9bb76aba0043b5acb1dd5a216e29868";

    /// The frozen bodies and their advertised checksums are a byte contract:
    /// pin the compressed bytes (via their MD5) and the decompressed checksum
    /// so an accidental edit to either is caught here rather than in a fetch.
    #[test]
    fn frozen_manifest_bodies_keep_their_checksums() {
        assert_eq!(OK_BODY.len(), 82);
        assert_eq!(
            md5_digest(OK_BODY).to_hex(),
            "9f0b1a07721d35a92240c495d7daec9c"
        );
        assert_eq!(OK_CHECKSUM, "87073374716da339ccbaab78e2af1738");
        assert_eq!(FIRST_BODY.len(), 83);
        assert_eq!(
            md5_digest(FIRST_BODY).to_hex(),
            "ab963dc07c83c66010d6d32aead23602"
        );
        assert_eq!(FIRST_CHECKSUM, "898fcd4b256b0b4120387ec0fa9ac26e");
        assert_eq!(LAST_BODY.len(), 85);
        assert_eq!(
            md5_digest(LAST_BODY).to_hex(),
            "fc7bd176fa5eb2411a76fe4e3696b292"
        );
        assert_eq!(LAST_CHECKSUM, "e9bb76aba0043b5acb1dd5a216e29868");
    }

    fn meta(field: &str, id: &str, checksum: &str) -> ChunkManifestMeta {
        ChunkManifestMeta {
            category_id: field.into(),
            category_name: field.into(),
            matching_field: field.into(),
            manifest: ManifestFile {
                id: id.into(),
                checksum: checksum.into(),
                compressed_size: 0,
                uncompressed_size: 0,
            },
            chunk_download: ManifestUrl::default(),
            manifest_download: ManifestUrl::default(),
        }
    }

    /// [`meta`] with the uncompressed-size hint a test wants the budget to
    /// charge for the body. The fetch treats the size as a hint only, so a
    /// canned body can carry the charge of a larger manifest.
    fn meta_sized(field: &str, id: &str, checksum: &str, hint: i64) -> ChunkManifestMeta {
        let mut m = meta(field, id, checksum);
        m.manifest.uncompressed_size = hint;
        m
    }

    /// A build whose manifests all download from `prefix`, in the given
    /// selection order.
    fn build(prefix: &str, manifests: Vec<ChunkManifestMeta>) -> ChunkBuild {
        ChunkBuild {
            build_id: "build_test".into(),
            tag: "tag_test".into(),
            manifests: manifests
                .into_iter()
                .map(|mut m| {
                    m.manifest_download.url_prefix = prefix.into();
                    m.chunk_download.url_prefix = prefix.into();
                    m
                })
                .collect(),
        }
    }

    /// Serve `id -> reply` on an ephemeral loopback port. The exact-id routing
    /// stays here; the shared origin owns the listener, the response bytes and
    /// the Drop-abort driver.
    async fn serve(routes: Vec<(&'static str, Reply)>) -> TestServer {
        let routes = Arc::new(routes);
        crate::test_origin::serve(move |target| {
            let id = target.rsplit('/').next().unwrap_or("");
            routes
                .iter()
                .find(|(rid, _)| *rid == id)
                .map(|(_, reply)| reply.clone())
        })
        .await
    }
    /// Drive the reader with a stream that settles in reverse selection order:
    /// the last selection finishes first, then its predecessor, and the error
    /// at the first selection settles last. The output still follows selection
    /// order, and the first selection's error is the one reported.
    #[tokio::test]
    async fn ordered_results_follow_selection_order_through_an_out_of_order_stream() {
        let first = meta("first", "first", "");
        let second = meta("second", "second", "");
        let third = meta("third", "third", "");
        let manifests = vec![&first, &second, &third];

        let completed = Arc::new(Mutex::new(Vec::new()));
        // Each completion releases the next selection towards the front, so
        // the stream settles in reverse order without any timing.
        let (release_third, wait_third) = tokio::sync::oneshot::channel();
        let (release_second, wait_second) = tokio::sync::oneshot::channel();
        let (release_first, wait_first) = tokio::sync::oneshot::channel();

        let log = completed.clone();
        let third_result: ManifestFuture<'_> = Box::pin(async move {
            let _ = wait_third.await;
            log.lock().expect("completion log").push(2);
            let _ = release_second.send(());
            Ok(Budgeted::new(
                ManifestBody {
                    files: Vec::new(),
                    _local_permit: None,
                },
                None,
            ))
        });
        let log = completed.clone();
        let second_result: ManifestFuture<'_> = Box::pin(async move {
            let _ = wait_second.await;
            log.lock().expect("completion log").push(1);
            let _ = release_first.send(());
            Ok(Budgeted::new(
                ManifestBody {
                    files: Vec::new(),
                    _local_permit: None,
                },
                None,
            ))
        });
        let log = completed.clone();
        let first_result: ManifestFuture<'_> = Box::pin(async move {
            let _ = wait_first.await;
            log.lock().expect("completion log").push(0);
            Err(anyhow::anyhow!("the first manifest is down"))
        });

        release_third.send(()).expect("the third selection waits");
        // Pushed in selection order; `FuturesOrdered` yields in that order
        // even though the gates make them settle last-to-first.
        let results = [first_result, second_result, third_result]
            .into_iter()
            .collect::<FuturesOrdered<_>>();
        let mut fetches = ManifestFetches::from_stream(manifests, results);

        let mut seen: Vec<(&str, Result<(), anyhow::Error>)> = Vec::new();
        while let Some((m, result)) = fetches.next_ordered().await {
            seen.push((m.matching_field.as_str(), result.map(|_| ())));
        }

        assert_eq!(
            completed.lock().expect("completion log").as_slice(),
            [2, 1, 0],
            "the fetches completed out of selection order"
        );
        assert_eq!(
            seen.iter().map(|(field, _)| *field).collect::<Vec<_>>(),
            ["first", "second", "third"],
            "the reader yields in selection order"
        );
        let first_error = seen[0]
            .1
            .as_ref()
            .expect_err(
                "the first selection's failure is reported first even though it settled last",
            )
            .to_string();
        assert_eq!(
            first_error, "the first manifest is down",
            "the first selection's own failure is reported, not a later one"
        );
        assert!(seen[1].1.is_ok() && seen[2].1.is_ok());
    }

    /// The first manifest fails at once while a later one never answers. The
    /// error is returned without waiting for the sibling: once the failure is
    /// settled in selection order the rest of the fan-out is cancelled. The
    /// timeout is a guard against the test hanging, not a performance bound.
    #[tokio::test]
    async fn fetch_latest_cancels_fetches_after_the_first_failure_settles() {
        // `down` answers only after `hang` has been requested, so the failure
        // settles while the hanging fetch is provably in flight: a fan-out
        // that waited for it would never return.
        let hang_hits = Arc::new(AtomicUsize::new(0));
        let server = serve(vec![
            (
                "down",
                Reply::StatusAfterHit("404 Not Found", hang_hits.clone()),
            ),
            ("hang", Reply::NeverAfterHit(hang_hits.clone())),
        ])
        .await;
        let build = build(
            server.base(),
            vec![meta("game", "down", ""), meta("extra", "hang", "")],
        );
        let client = Client::new();
        let failure = tokio::time::timeout(
            Duration::from_secs(5),
            fetch_latest(
                ManifestFetch {
                    http: &client,
                    backoff: &BackoffPolicy::none(),
                    build: &build,
                    categories: &[],
                    audio_langs: &HashSet::new(),
                    ignore: &HashSet::new(),
                    jobs: 4,
                    budget: ManifestBudget::new(),
                },
                &HashSet::new(),
                &PathScope::default(),
            ),
        )
        .await
        .expect("the error does not wait for the hanging manifest")
        .expect_err("the game manifest is down");
        assert_eq!(
            hang_hits.load(Ordering::SeqCst),
            1,
            "the hanging fetch was requested and then dropped by the cancelled fan-out"
        );
        let message = failure.to_string();
        assert!(message.contains("manifest game"), "{message}");
        assert!(!message.contains("manifest extra"), "{message}");
    }

    /// The first manifest fails through a retryable 500 (retried to the cap)
    /// while a later one fails at once with a 404. The returned error must name
    /// the first manifest in selection order, not the first to finish. Backoff
    /// is skipped with `BackoffPolicy::none()`; the attempt count is asserted
    /// from the error chain instead of from time spent sleeping.
    #[tokio::test]
    async fn fetch_latest_reports_the_first_failure_in_selection_order() {
        let (ok_body, ok_checksum) = (OK_BODY.to_vec(), OK_CHECKSUM.to_owned());
        let server = serve(vec![
            ("slow", Reply::Status("500 Internal Server Error")),
            ("fast", Reply::Status("404 Not Found")),
            ("ok", Reply::Body(ok_body)),
        ])
        .await;
        let build = build(
            server.base(),
            vec![
                meta("game", "slow", ""),
                meta("res", "fast", ""),
                meta("extra", "ok", &ok_checksum),
            ],
        );
        let client = Client::new();
        let failure = fetch_latest(
            ManifestFetch {
                http: &client,
                backoff: &BackoffPolicy::none(),
                build: &build,
                categories: &[],
                audio_langs: &HashSet::new(),
                ignore: &HashSet::new(),
                jobs: 4,
                budget: ManifestBudget::new(),
            },
            &HashSet::new(),
            &PathScope::default(),
        )
        .await
        .expect_err("the game manifest is down");
        let message = failure.to_string();
        assert!(message.contains("manifest game"), "{message}");
        assert!(!message.contains("manifest res"), "{message}");
        assert!(
            message.contains("after 5 attempts"),
            "the retryable 500 is retried to the attempt cap, not failed early: {message}"
        );
    }

    /// The real HTTP fan-out starts at most `manifest_concurrency(jobs)`
    /// requests at once. The origin holds each request until the test releases
    /// it, so the in-flight count is observed rather than timed; `usize::MAX`
    /// jobs hits the manifest cap.
    #[tokio::test]
    async fn fetch_latest_bounds_live_http_fetches_to_manifest_concurrency() {
        for jobs in [1, 2, usize::MAX] {
            let budget = ManifestBudget::new();
            let bound = manifest_concurrency(jobs, budget.capacity(ManifestPriority::Required));
            let (body, checksum) = (OK_BODY.to_vec(), OK_CHECKSUM.to_owned());
            let gate = Arc::new(InFlight::new());
            let ids = ["m0", "m1", "m2", "m3", "m4", "m5"];
            let server = serve(
                ids.iter()
                    .map(|id| {
                        (
                            *id,
                            Reply::GatedBody {
                                body: body.clone(),
                                gate: gate.clone(),
                            },
                        )
                    })
                    .collect(),
            )
            .await;
            let build = build(
                server.base(),
                ids.iter()
                    .map(|id| meta(id, id, &checksum))
                    .collect::<Vec<_>>(),
            );
            let client = Client::new();
            let audio_langs = HashSet::new();
            let ignore = HashSet::new();
            let blacklist = HashSet::new();
            let scope = PathScope::default();
            let backoff = BackoffPolicy::none();

            let fetched = fetch_latest(
                ManifestFetch {
                    http: &client,
                    backoff: &backoff,
                    build: &build,
                    categories: &[],
                    audio_langs: &audio_langs,
                    ignore: &ignore,
                    jobs,
                    budget: ManifestBudget::new(),
                },
                &blacklist,
                &scope,
            );
            let observed = async {
                tokio::time::timeout(Duration::from_secs(2), gate.wait_for(bound))
                    .await
                    .expect("the fan-out reaches its bound");
                assert_eq!(
                    gate.current.load(Ordering::SeqCst),
                    bound,
                    "the fan-out starts no more than {bound} fetches at once"
                );
                let _ = gate.release.send(true);
            };
            let (manifests, ()) = tokio::join!(fetched, observed);

            assert_eq!(
                manifests.expect("every gated manifest answers").len(),
                ids.len()
            );
            assert_eq!(
                gate.peak.load(Ordering::SeqCst),
                bound,
                "the bound holds for the whole run, not just the first burst"
            );
        }
    }

    /// The latest and local fan-outs share one budget: joining them starts no
    /// more than `MAX_MANIFEST_CONCURRENCY` fetches at once rather than one cap
    /// each. The single gate holds every request until the observed bound is
    /// reached, so the in-flight count is asserted rather than timed.
    #[tokio::test]
    async fn joined_fan_outs_share_one_concurrency_budget() {
        let (body, checksum) = (OK_BODY.to_vec(), OK_CHECKSUM.to_owned());
        let gate = Arc::new(InFlight::new());
        let ids = ["l0", "l1", "l2", "l3", "l4", "l5"];
        let server = serve(
            ids.iter()
                .map(|id| {
                    (
                        *id,
                        Reply::GatedBody {
                            body: body.clone(),
                            gate: gate.clone(),
                        },
                    )
                })
                .collect(),
        )
        .await;
        let latest = build(
            server.base(),
            ids.iter().map(|id| meta(id, id, &checksum)).collect(),
        );
        let local = latest.clone();
        let client = Client::new();
        let audio_langs = HashSet::new();
        let ignore = HashSet::new();
        let blacklist = HashSet::new();
        let scope = PathScope::default();
        let backoff = BackoffPolicy::none();
        let budget = ManifestBudget::new();

        let latest_fetch = fetch_latest(
            ManifestFetch {
                http: &client,
                backoff: &backoff,
                build: &latest,
                categories: &[],
                audio_langs: &audio_langs,
                ignore: &ignore,
                jobs: usize::MAX,
                budget: budget.clone(),
            },
            &blacklist,
            &scope,
        );
        let local_fetch = local_reuse_map(
            &client,
            &backoff,
            Some(&local),
            &[],
            &audio_langs,
            &ignore,
            usize::MAX,
            budget,
        );
        let observed = async {
            tokio::time::timeout(
                Duration::from_secs(2),
                gate.wait_for(MAX_MANIFEST_CONCURRENCY),
            )
            .await
            .expect("the joined fan-outs reach the shared bound");
            assert_eq!(
                gate.current.load(Ordering::SeqCst),
                MAX_MANIFEST_CONCURRENCY,
                "the two joined fan-outs start no more than the shared cap at once"
            );
            let _ = gate.release.send(true);
        };
        let (manifests, (map, _identities), ()) =
            futures_util::future::join3(latest_fetch, local_fetch, observed).await;

        assert_eq!(
            manifests.expect("every gated manifest answers").len(),
            ids.len()
        );
        assert!(map.contains_key("game/ok.dat"));
        assert_eq!(
            gate.peak.load(Ordering::SeqCst),
            MAX_MANIFEST_CONCURRENCY,
            "the shared bound holds for the whole run"
        );
    }

    /// Counts how often the runtime wakes one manually polled future, so a
    /// test can tell a poll that consumed new progress from one that was
    /// already parked.
    struct WakeCount(AtomicUsize);

    impl Wake for WakeCount {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }

        fn wake_by_ref(self: &Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// While the first selection is held in flight, a sibling that finishes
    /// stays charged against the budget instead of freeing its slot for the
    /// next sibling. The first manifest waits on a gate the observer opens
    /// only after the fetch future itself reports no progress (see the
    /// drive loop below); the second is held on its own gate until both
    /// requests have arrived, then let through to settle buffered. The rest
    /// must not even be requested until the consumer has taken the buffered
    /// sibling: resident decoded bodies are what the budget bounds, not
    /// just fetches in flight. Distinct size hints make the charged
    /// composition observable in the budget's byte total.
    #[tokio::test]
    async fn a_buffered_sibling_keeps_its_budget_charge_until_consumed() {
        let (body, checksum) = (OK_BODY.to_vec(), OK_CHECKSUM.to_owned());
        let slow_gate = Arc::new(InFlight::new());
        let sibling_gate = Arc::new(InFlight::new());
        let sibling_hits = Arc::new(AtomicUsize::new(0));
        let later_hits = Arc::new(AtomicUsize::new(0));
        let server = crate::test_origin::serve({
            let slow_gate = Arc::clone(&slow_gate);
            let sibling_gate = Arc::clone(&sibling_gate);
            let sibling_hits = Arc::clone(&sibling_hits);
            let later_hits = Arc::clone(&later_hits);
            move |target: &str| {
                let id = target.rsplit('/').next().unwrap_or("");
                match id {
                    "slow" => Some(Reply::GatedBody {
                        body: body.clone(),
                        gate: slow_gate.clone(),
                    }),
                    "s1" => {
                        sibling_hits.fetch_add(1, Ordering::SeqCst);
                        Some(Reply::GatedBody {
                            body: body.clone(),
                            gate: sibling_gate.clone(),
                        })
                    }
                    "s2" | "s3" | "s4" => {
                        later_hits.fetch_add(1, Ordering::SeqCst);
                        Some(Reply::Body(body.clone()))
                    }
                    _ => None,
                }
            }
        })
        .await;
        let build = build(
            server.base(),
            vec![
                meta_sized("slow", "slow", &checksum, 1000),
                meta_sized("s1", "s1", &checksum, 2000),
                meta_sized("s2", "s2", &checksum, 4000),
                meta_sized("s3", "s3", &checksum, 8000),
                meta_sized("s4", "s4", &checksum, 16_000),
            ],
        );
        let client = Client::new();
        let budget = ManifestBudget::new();
        let backoff = BackoffPolicy::none();
        let empty_audio: HashSet<girpr_audio_language::AudioCode> = HashSet::new();
        let empty = HashSet::new();
        let scope = PathScope::default();
        let mut fetched = Box::pin(fetch_latest(
            ManifestFetch {
                http: &client,
                backoff: &backoff,
                build: &build,
                categories: &[],
                audio_langs: &empty_audio,
                ignore: &empty,
                jobs: usize::MAX,
                budget: budget.clone(),
            },
            &empty,
            &scope,
        ));
        // Drive the fetch by hand until it has nowhere to progress. Each
        // round polls the fetch once, then parks briefly so every ready task
        // (the origin handlers, the client connections) runs. Once both held
        // requests have arrived — both gates entered, both charges paid —
        // the sibling's gate opens so its reply can settle buffered behind
        // the held first. The loop ends only when a whole round passes
        // without the runtime waking the fetch after a wake that followed
        // that release: the wake proves the sibling reply landed, the poll
        // at the top of the quiet round is the one that consumed it and
        // parked the driver on the budget, and the first selection is still
        // gated. A round that merely finds the sibling handler gone is not
        // enough — the reply could still be in transit, and breaking there
        // would skip the very poll that reveals an early release. The park
        // only lets ready tasks run; the wake-plus-quiet-round is the
        // proof, and the timeout only guards against hanging.
        let wakes = Arc::new(WakeCount(AtomicUsize::new(0)));
        let waker = Waker::from(Arc::clone(&wakes));
        let mut cx = Context::from_waker(&waker);
        let mut wakes_at_sibling_release: Option<usize> = None;
        let settled = async {
            loop {
                let at_poll = wakes.0.load(Ordering::SeqCst);
                match fetched.as_mut().poll(&mut cx) {
                    Poll::Ready(_) => {
                        panic!("the fetch finished while the first selection was still gated")
                    }
                    Poll::Pending => {}
                }
                assert_eq!(
                    later_hits.load(Ordering::SeqCst),
                    0,
                    "no later sibling is requested while the first is held"
                );
                if slow_gate.current.load(Ordering::SeqCst) == 1
                    && sibling_gate.current.load(Ordering::SeqCst) == 1
                    && budget.in_flight_bytes() == 1000 + 2000
                {
                    if wakes_at_sibling_release.is_none() {
                        wakes_at_sibling_release = Some(wakes.0.load(Ordering::SeqCst));
                    }
                    let _ = sibling_gate.release.send(true);
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
                if wakes_at_sibling_release
                    .is_some_and(|released_at| wakes.0.load(Ordering::SeqCst) > released_at)
                    && wakes.0.load(Ordering::SeqCst) == at_poll
                    && slow_gate.current.load(Ordering::SeqCst) == 1
                    && sibling_gate.current.load(Ordering::SeqCst) == 0
                    && sibling_hits.load(Ordering::SeqCst) == 1
                    && budget.in_flight_bytes() == 1000 + 2000
                {
                    break;
                }
            }
        };
        let settled = tokio::time::timeout(Duration::from_secs(5), settled).await;
        let charge_at_settle = budget.in_flight_bytes();
        let slow_at_settle = slow_gate.current.load(Ordering::SeqCst);
        let peak_at_settle = budget.peak_bytes();
        // Release before asserting, so a failed settle cannot strand the
        // fetch on a gate nobody opens; the snapshots above are the state
        // read while the first selection was still held.
        let _ = slow_gate.release.send(true);
        settled.expect("the sibling settles buffered while the first is held");
        assert_eq!(
            charge_at_settle,
            1000 + 2000,
            "the held first and the buffered sibling stay charged"
        );
        assert_eq!(slow_at_settle, 1);
        assert_eq!(
            peak_at_settle,
            1000 + 2000,
            "only the held first and the buffered sibling were ever charged"
        );
        let manifests = tokio::time::timeout(Duration::from_secs(5), fetched.as_mut())
            .await
            .expect("the released fetch finishes");

        assert_eq!(
            manifests
                .expect("every manifest answers once released")
                .len(),
            5
        );
        assert_eq!(sibling_hits.load(Ordering::SeqCst), 1);
        assert_eq!(
            later_hits.load(Ordering::SeqCst),
            3,
            "the later siblings are fetched only after the held first settles"
        );
        assert_eq!(
            budget.in_flight_bytes(),
            0,
            "consuming every result returns every byte charge"
        );
    }

    /// An aborted gated connection releases its in-flight slot. Dropping the
    /// server tears the connection task down while it waits on the gate, so
    /// the count must return to zero even though the handler never resumes.
    #[tokio::test]
    async fn an_aborted_gated_connection_releases_its_in_flight_slot() {
        let (body, checksum) = (OK_BODY.to_vec(), OK_CHECKSUM.to_owned());
        let gate = Arc::new(InFlight::new());
        let server = serve(vec![(
            "ok",
            Reply::GatedBody {
                body: body.clone(),
                gate: gate.clone(),
            },
        )])
        .await;
        let build = build(server.base(), vec![meta("game", "ok", &checksum)]);
        let client = Client::new();
        let audio_langs = HashSet::new();
        let ignore = HashSet::new();
        let blacklist = HashSet::new();
        let scope = PathScope::default();
        let backoff = BackoffPolicy::none();

        let mut fetched = Box::pin(fetch_latest(
            ManifestFetch {
                http: &client,
                backoff: &backoff,
                build: &build,
                categories: &[],
                audio_langs: &audio_langs,
                ignore: &ignore,
                jobs: 1,
                budget: ManifestBudget::new(),
            },
            &blacklist,
            &scope,
        ));
        tokio::select! {
            () = gate.wait_for(1) => {}
            result = &mut fetched => {
                panic!("the fetch finished before it reached the gate: {result:?}")
            }
        }

        // Cancelling the fetch and dropping the server aborts the connection
        // task while it is still held at the gate.
        drop(fetched);
        drop(server);

        tokio::time::timeout(Duration::from_secs(2), gate.wait_until_idle())
            .await
            .expect("the aborted gated connection releases its slot");
        assert_eq!(
            gate.current.load(Ordering::SeqCst),
            0,
            "the count returns to zero after the gated server is dropped"
        );
    }

    /// A failed local manifest is skipped, and the successful ones still
    /// contribute. The earlier selection's entry for a path wins, so
    /// completion order cannot leak into the map.
    #[tokio::test]
    async fn local_reuse_map_keeps_the_union_and_selection_order() {
        let (first_body, first_checksum) = (FIRST_BODY.to_vec(), FIRST_CHECKSUM.to_owned());
        let (last_body, last_checksum) = (LAST_BODY.to_vec(), LAST_CHECKSUM.to_owned());
        let server = serve(vec![
            ("first", Reply::Body(first_body)),
            ("gone", Reply::Status("404 Not Found")),
            ("last", Reply::Body(last_body)),
        ])
        .await;
        let build = build(
            server.base(),
            vec![
                meta("game", "first", &first_checksum),
                meta("res", "gone", ""),
                meta("extra", "last", &last_checksum),
            ],
        );
        let client = Client::new();
        let (map, _identities) = local_reuse_map(
            &client,
            &BackoffPolicy::none(),
            Some(&build),
            &[],
            &HashSet::new(),
            &HashSet::new(),
            4,
            ManifestBudget::new(),
        )
        .await;
        let entries = map
            .get("game/foo.dat")
            .expect("the successful manifests contribute to the map")
            .entries();
        assert_eq!(entries.len(), 1, "the same chunk is one entry");
        assert_eq!(
            entries[0].offset, 0,
            "the first selected manifest's entry wins"
        );
    }

    // --- latest-manifest content validation ---------------------------------

    const MD5_A: &str = "0cc175b9c0f1b6a831c399e269772661";
    const MD5_B: &str = "900150983cd24fb0d6963f7d28e17f72";

    fn vchunk(
        id: &str,
        md5: &str,
        offset: i64,
        compressed_size: i64,
        uncompressed_size: i64,
    ) -> crate::sophon::SophonChunk {
        crate::sophon::SophonChunk {
            id: id.into(),
            uncompressed_md5: md5.into(),
            offset,
            compressed_size,
            uncompressed_size,
            unknown: 0,
            compressed_md5: String::new(),
        }
    }

    fn vfile(rel: &str, size: i64, chunks: Vec<crate::sophon::SophonChunk>) -> SophonChunkFile {
        SophonChunkFile {
            file: rel.into(),
            chunks,
            r#type: 0,
            size,
            md5: "m".into(),
        }
    }

    /// Every shape the manifest-phase validation refuses, with the wording
    /// that names it. Each case is a fresh validator, so the join-wide rules
    /// (duplicate ids, first-occurrence paths) are exercised deliberately
    /// where a case needs them rather than leaking between cases.
    #[test]
    fn latest_content_validation_refuses_impossible_chunk_shapes() {
        let good = || vchunk("c1", MD5_A, 0, 10, 64);
        let cases: Vec<(&str, Vec<SophonChunkFile>, &str)> = vec![
            (
                "negative compressed_size",
                vec![vfile(
                    "game/bad.dat",
                    64,
                    vec![vchunk("c1", MD5_A, 0, -1, 64)],
                )],
                "negative compressed_size",
            ),
            (
                "empty uncompressed_md5",
                vec![vfile("game/bad.dat", 64, vec![vchunk("c1", "", 0, 10, 64)])],
                "invalid uncompressed_md5",
            ),
            (
                "short uncompressed_md5",
                vec![vfile(
                    "game/bad.dat",
                    64,
                    vec![vchunk("c1", "abc123", 0, 10, 64)],
                )],
                "invalid uncompressed_md5",
            ),
            (
                "non-hex uncompressed_md5",
                vec![vfile(
                    "game/bad.dat",
                    64,
                    vec![vchunk("c1", &"g".repeat(32), 0, 10, 64)],
                )],
                "invalid uncompressed_md5",
            ),
            (
                "empty chunk id",
                vec![vfile(
                    "game/bad.dat",
                    64,
                    vec![vchunk("", MD5_A, 0, 10, 64)],
                )],
                "empty id",
            ),
            (
                "negative offset",
                vec![vfile(
                    "game/bad.dat",
                    64,
                    vec![vchunk("c1", MD5_A, -1, 10, 64)],
                )],
                "negative offset",
            ),
            (
                "negative uncompressed size",
                vec![vfile(
                    "game/bad.dat",
                    64,
                    vec![vchunk("c1", MD5_A, 0, 10, -1)],
                )],
                "negative size",
            ),
            (
                "range past the file size",
                vec![vfile(
                    "game/bad.dat",
                    64,
                    vec![vchunk("c1", MD5_A, 32, 10, 64)],
                )],
                "past the file's size",
            ),
            (
                "overflowing range",
                vec![vfile(
                    "game/bad.dat",
                    i64::MAX,
                    vec![vchunk("c1", MD5_A, i64::MAX, 10, 1)],
                )],
                "overflows",
            ),
            (
                "negative file size",
                vec![vfile("game/bad.dat", -1, vec![])],
                "negative size",
            ),
            (
                // One id, two blobs: the digest differs, so no single fetched
                // body can satisfy both entries.
                "duplicate id with a different digest",
                vec![vfile(
                    "game/bad.dat",
                    128,
                    vec![good(), vchunk("c1", MD5_B, 64, 10, 64)],
                )],
                "conflicts with an earlier entry",
            ),
            (
                // One id, two blobs: only the compressed claim differs.
                "duplicate id with a different compressed_size",
                vec![vfile(
                    "game/bad.dat",
                    128,
                    vec![good(), vchunk("c1", MD5_A, 64, 11, 64)],
                )],
                "conflicts with an earlier entry",
            ),
            (
                // Same bytes claimed twice under two digests.
                "exact range under two digests",
                vec![vfile(
                    "game/bad.dat",
                    64,
                    vec![good(), vchunk("c2", MD5_B, 0, 10, 64)],
                )],
                "same range as an earlier chunk",
            ),
            (
                // A zero-length chunk is dropped downstream, but its range
                // is still validated first: past the declared size refuses.
                "zero-size chunk past the file size",
                vec![vfile(
                    "game/bad.dat",
                    64,
                    vec![vchunk("c1", MD5_A, 65, 0, 0)],
                )],
                "past the file's size",
            ),
        ];
        let blacklist = HashSet::new();
        let scope = PathScope::default();
        for (name, files, needle) in cases {
            let mut validator = LatestManifestContent::new(&blacklist, &scope);
            let err = validator
                .validate(&files)
                .expect_err(&format!("{name} must be refused"));
            let message = format!("{err:#}");
            assert!(
                message.contains("game/bad.dat"),
                "{name}: the file is named: {message}"
            );
            assert!(
                message.contains(needle),
                "{name}: expected {needle:?}: {message}"
            );
        }

        // The id rule is join-wide: the conflicting entry may arrive in a
        // later manifest of the same build.
        let mut validator = LatestManifestContent::new(&blacklist, &scope);
        validator
            .validate(&[vfile("game/a.dat", 64, vec![good()])])
            .expect("the first entry is sound");
        let err = validator
            .validate(&[vfile(
                "game/b.dat",
                64,
                vec![vchunk("c1", MD5_B, 0, 10, 64)],
            )])
            .expect_err("a cross-manifest id conflict is refused");
        assert!(format!("{err:#}").contains("game/b.dat"), "{err:#}");
    }

    /// The shapes the writers already repair end to end stay admitted: a
    /// hole in the coverage (zero-filled), a partial overlap (the later
    /// chunk wins the shared bytes), an identical duplicate chunk, a
    /// shared chunk id repeated with the same identity, an upper-case
    /// digest spelling, a zero-size file, and a zero-length chunk the
    /// plan build drops.
    #[test]
    fn latest_content_validation_admits_repairable_shapes() {
        let blacklist = HashSet::new();
        let scope = PathScope::default();
        let mut validator = LatestManifestContent::new(&blacklist, &scope);
        let files = vec![
            vfile("game/empty.dat", 0, vec![]),
            vfile(
                "game/tiled.dat",
                128,
                vec![
                    vchunk("t1", MD5_A, 0, 10, 64),
                    vchunk("t2", &MD5_B.to_uppercase(), 64, 10, 64),
                ],
            ),
            vfile(
                "game/hole.dat",
                192,
                vec![
                    vchunk("h1", MD5_A, 0, 10, 64),
                    vchunk("h2", MD5_B, 128, 10, 64),
                ],
            ),
            vfile(
                "game/overlap.dat",
                96,
                vec![
                    vchunk("o1", MD5_A, 0, 10, 64),
                    vchunk("o2", MD5_B, 32, 10, 64),
                ],
            ),
            // The identical duplicate: same range, same digest, another id.
            vfile(
                "game/dup.dat",
                64,
                vec![
                    vchunk("d1", MD5_A, 0, 10, 64),
                    vchunk("d2", MD5_A, 0, 10, 64),
                ],
            ),
            // A zero-length chunk carrying junk the plan build never reads:
            // dropped there, so only its (valid) range is judged here.
            vfile(
                "game/zerochunk.dat",
                64,
                vec![
                    vchunk("z1", MD5_A, 0, 10, 64),
                    vchunk("", "not-a-digest", 64, 0, 0),
                ],
            ),
        ];
        validator
            .validate(&files)
            .expect("every repairable shape is admitted");
        validator
            .validate(&[])
            .expect("an empty manifest is admitted");

        // One id repeated across files with the same identity is the
        // ordinary shared-chunk shape.
        let mut validator = LatestManifestContent::new(&blacklist, &scope);
        validator
            .validate(&[
                vfile("game/a.dat", 64, vec![vchunk("shared", MD5_A, 0, 10, 64)]),
                vfile("game/b.dat", 64, vec![vchunk("shared", MD5_A, 0, 10, 64)]),
            ])
            .expect("a shared chunk with one identity is admitted");
    }

    /// Eligibility is the plan build's: an entry this run will not touch —
    /// blacklisted, out of scope, a later duplicate of a path, a folder —
    /// cannot refuse the run here either, however impossible its chunks.
    #[test]
    fn latest_content_validation_skips_entries_the_plan_would_exclude() {
        let bad = || vfile("game/bad.dat", 64, vec![vchunk("c1", "junk", 0, -1, 64)]);

        let blacklist: HashSet<String> = ["game/bad.dat".to_string()].into_iter().collect();
        let open_scope = PathScope::default();
        let mut validator = LatestManifestContent::new(&blacklist, &open_scope);
        validator
            .validate(&[bad()])
            .expect("a blacklisted entry cannot refuse the run");

        // A case variant of the blacklisted path, spelled neither as the
        // blacklist entry nor in its folded form: it is excluded exactly
        // where `path_key` folds, and judged like any other entry on a
        // case-sensitive host.
        let variant_blacklist: HashSet<String> = ["GAME/BAD.DAT".to_string()].into_iter().collect();
        let mut validator = LatestManifestContent::new(&variant_blacklist, &open_scope);
        let variant = vfile("Game/Bad.Dat", 64, vec![vchunk("c1", "junk", 0, -1, 64)]);
        if cfg!(windows) {
            validator
                .validate(&[variant])
                .expect("a case-variant blacklisted entry cannot refuse the run");
        } else {
            assert!(
                validator.validate(&[variant]).is_err(),
                "a distinct case-sensitive path is judged, not excluded"
            );
        }

        let scope = PathScope::new(&["game/keep.dat".to_string()], &[]).expect("scope compiles");
        let empty_blacklist = HashSet::new();
        let mut validator = LatestManifestContent::new(&empty_blacklist, &scope);
        validator
            .validate(&[bad()])
            .expect("an out-of-scope entry cannot refuse the run");

        // The first occurrence of a path wins; the corrupt duplicate behind
        // it is the plan build's dedup case, not a refusal.
        let mut validator = LatestManifestContent::new(&empty_blacklist, &open_scope);
        validator
            .validate(&[vfile(
                "game/bad.dat",
                64,
                vec![vchunk("c1", MD5_A, 0, 10, 64)],
            )])
            .expect("the first occurrence is sound");
        validator
            .validate(&[bad()])
            .expect("the duplicate occurrence is excluded");

        let mut folder = bad();
        folder.r#type = 0x40;
        let mut validator = LatestManifestContent::new(&empty_blacklist, &open_scope);
        validator
            .validate(&[folder])
            .expect("a folder entry is never planned");
    }

    /// End to end at this phase: a served latest manifest whose chunk
    /// declares a negative `compressed_size` is refused as a metadata
    /// error (exit 2) by `fetch_latest`, before the manifest can join the
    /// output the plan — and eventually the writers — consume. The bytes
    /// are crafted on the wire by hand (a negative int64 is a ten-byte
    /// varint), with the checksum the origin advertises computed over
    /// them, so the refusal is in the content, not the digest gate.
    #[tokio::test]
    async fn fetch_latest_refuses_a_negative_compressed_size_as_metadata() {
        fn varint(mut value: u64, out: &mut Vec<u8>) {
            loop {
                let byte = (value & 0x7f) as u8;
                value >>= 7;
                if value == 0 {
                    out.push(byte);
                    break;
                }
                out.push(byte | 0x80);
            }
        }
        fn len_field(number: u64, payload: &[u8], out: &mut Vec<u8>) {
            varint((number << 3) | 2, out);
            varint(payload.len() as u64, out);
            out.extend_from_slice(payload);
        }
        fn varint_field(number: u64, value: i64, out: &mut Vec<u8>) {
            varint(number << 3, out); // wire type 0
            varint(value as u64, out);
        }

        let mut chunk = Vec::new();
        len_field(1, b"c1", &mut chunk);
        len_field(2, MD5_A.as_bytes(), &mut chunk);
        varint_field(4, -1, &mut chunk); // compressed_size
        varint_field(5, 64, &mut chunk); // uncompressed_size
        let mut file = Vec::new();
        len_field(1, b"game/bad.dat", &mut file);
        len_field(2, &chunk, &mut file);
        varint_field(4, 64, &mut file); // size
        len_field(5, b"m", &mut file);
        let mut raw = Vec::new();
        len_field(1, &file, &mut raw);

        let body = zstd::encode_all(raw.as_slice(), 1).expect("zstd");
        let checksum = md5_digest(&raw).to_hex();
        let server = serve(vec![("bad", Reply::Body(body))]).await;
        let build = build(server.base(), vec![meta("game", "bad", &checksum)]);
        let client = Client::new();
        let failure = fetch_latest(
            ManifestFetch {
                http: &client,
                backoff: &BackoffPolicy::none(),
                build: &build,
                categories: &[],
                audio_langs: &HashSet::new(),
                ignore: &HashSet::new(),
                jobs: 4,
                budget: ManifestBudget::new(),
            },
            &HashSet::new(),
            &PathScope::default(),
        )
        .await
        .expect_err("a negative compressed_size refuses the latest manifest");
        assert_eq!(
            failure.exit_code,
            crate::config::RunExit::Metadata,
            "content validation is a metadata refusal, exit 2"
        );
        let message = failure.to_string();
        assert!(message.contains("manifest game"), "{message}");
        assert!(message.contains("negative compressed_size"), "{message}");
        assert!(message.contains("game/bad.dat"), "{message}");
    }
}
