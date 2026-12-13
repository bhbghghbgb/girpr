//! The work list: which files a run will touch, in what order, and where each
//! one's chunks are downloaded from, plus the purge candidates it would delete.
//!
//! Both are **plans**: they decide, they do not act. The caller builds them
//! before it mutates anything, so "what will this run do?" is answerable at one
//! point in the pipeline — which is what the scope-of-work ceilings and
//! `--print-plan` are written against. This crate owns the values and the pure
//! decision; the facade keeps the fetch, the filesystem walk and the publish.
//!
//! The repair plan is derived from the **latest** manifest alone, which is what
//! makes any-version → latest work: the local manifest is only ever an
//! optimization (chunk reuse), never an input to correctness.

use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use anyhow::{Context, Result};

use girpr_chunk_cost::{nonneg, projected_download_bytes};
use girpr_chunk_identity::{ChunkIdentity, IdentityKey};
use girpr_chunk_layout::{LayoutProblem, RangeProblem, TileCursor, check_range_within, tile};
use girpr_fetch::sophon::{FetchedManifest, FileReuse, SophonChunk};
use girpr_util_path as util;
use girpr_util_path::path::path_key;

use crate::LocalChunkMap;
use crate::path_scope::PathScope;

/// One target file, plus the chunk URL prefix its chunks live under.
#[derive(Clone)]
pub struct PlannedFile {
    /// `/`-separated rel path, as it appears in the manifest.
    pub rel: String,
    pub size: i64,
    pub md5: String,
    /// The chunk URL prefix this file's chunks live under. Shared per manifest
    /// so a manifest's files do not each own a copy of the same string.
    pub url_prefix: Arc<str>,
    /// The file's chunks, **sorted by offset** (see `build_plan`) and with
    /// the empty ones dropped.
    pub chunks: Vec<SophonChunk>,
}

impl PlannedFile {
    /// The shape of this file's chunk layout.
    ///
    /// Computed from the chunk list alone — no I/O — so it can be asked at
    /// plan time (before anything is written) and again by the writer.
    ///
    /// Two things are answered, and both matter to an in-place repair:
    ///
    /// - **do the chunks tile `[0, size)`?** A hole in the coverage would
    ///   otherwise keep whatever the old file had there — stale bytes that
    ///   no chunk ever wrote, and that the whole-file MD5 would then reject.
    ///   An overlap means two chunks fighting over the same bytes, and which
    ///   one wins is not a question the writer should have to answer.
    /// - **where are the holes and the overlaps?** The writer needs the holes
    ///   by offset: they are the places it has to zero-fill.
    ///
    /// The answer does not depend on the order the chunks are given in: the
    /// ranges are sorted here, so a caller that builds a `PlannedFile` by
    /// hand gets the same verdict as one that came out of `build_plan`.
    pub fn layout(&self) -> Layout {
        let size = nonneg(self.size) as i64;
        let mut ranges: Vec<(i64, i64)> = Vec::with_capacity(self.chunks.len());
        let mut has_negative = false;
        for c in &self.chunks {
            // A negative offset or size is not a range at all; it cannot be
            // placed, so it is kept out of the gap/overlap arithmetic below.
            // It still defeats the tiled verdict: filtering it away must not
            // let the remaining ranges report a perfect cover.
            if c.offset < 0 || c.uncompressed_size < 0 {
                has_negative = true;
                continue;
            }
            ranges.push((c.offset, c.uncompressed_size));
        }
        // The leaf owns the cursor rule; sorting remains this caller's choice
        // because `layout()` promises an order-independent verdict.
        ranges.sort_unstable();
        let tiling = tile(ranges, size);
        let mut out = Layout {
            tiled: tiling.tiled && !has_negative,
            ..Default::default()
        };
        for problem in tiling.problems {
            match problem {
                // A leading hole and the uncovered tail are both gaps the
                // writer has to zero-fill, so they share one record shape.
                LayoutProblem::Gap { from, to } | LayoutProblem::Short { from, to } => {
                    out.gaps.push((from as u64, (to - from) as u64));
                }
                LayoutProblem::Overlap { from, to } => {
                    out.overlaps.push((from as u64, to as u64));
                }
                _ => {}
            }
        }
        out
    }

    /// The allocation-free half of [`layout`](Self::layout): do the chunks
    /// cover `[0, size)` exactly, with no hole and no overlap?
    ///
    /// This walks `chunks` in order with a cursor instead of collecting,
    /// sorting and counting ranges, so it can gate the full `layout()` call
    /// when only the `tiled` verdict is needed. It therefore relies on the
    /// chunk order [`build_plan`] produces — ascending by offset, with empty
    /// chunks dropped — and gives the same answer as `layout().tiled` for
    /// that order.
    pub(crate) fn is_tiled(&self) -> bool {
        let size = nonneg(self.size) as i64;
        // The same cursor as `layout()`, pushed one chunk at a time: this half
        // allocates nothing, so the common tiled case never builds the
        // `gaps`/`overlaps` lists it does not need.
        let mut cursor = TileCursor::new();
        for c in &self.chunks {
            // Same rule as `layout()`: a negative offset or size is not a
            // range at all, so it cannot tile anything — not even beside
            // ranges that cover the file between them.
            if c.offset < 0 || c.uncompressed_size < 0 {
                return false;
            }
            cursor.push(c.offset, c.uncompressed_size);
        }
        cursor.is_tiled(size)
    }
}

/// The shape of a file's chunk layout — see [`PlannedFile::layout`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Layout {
    /// The chunks cover `[0, size)` exactly: no hole, no overlap, and the
    /// last chunk ends exactly at the file's size.
    pub tiled: bool,
    /// Holes in the coverage: `(offset, len)` that no chunk covers. The
    /// writer has to zero-fill these.
    pub gaps: Vec<(u64, u64)>,
    /// Overlapping chunks: `(earlier_offset, later_offset)`. Two chunks
    /// claiming the same bytes.
    pub overlaps: Vec<(u64, u64)>,
}

/// A planned file's position in [`RepairPlan::files`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileId(usize);

impl std::fmt::Debug for FileId {
    /// Print the index itself: a `FileId` is a position, and the wrapper's
    /// name adds nothing a reader of a log or a test failure needs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl FileId {
    pub fn new(index: usize) -> Self {
        Self(index)
    }

    /// The position in [`RepairPlan::files`] this id names.
    pub fn index(self) -> usize {
        self.0
    }
}

/// The fingerprint of an ordered file list and each file's chunk layout.
///
/// Only what the scan's per-file and per-chunk positions depend on is hashed:
/// the file's identity and manifest facts in plan order, then its chunks'
/// identity, offsets and sizes in plan order. Kept separate from
/// [`RepairPlan::fingerprint`] so the expensive walk can be done once.
fn fingerprint_files(files: &[PlannedFile]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    files.len().hash(&mut hasher);
    for file in files {
        file.rel.hash(&mut hasher);
        file.size.hash(&mut hasher);
        file.md5.hash(&mut hasher);
        file.url_prefix.as_ref().hash(&mut hasher);
        file.chunks.len().hash(&mut hasher);
        for chunk in &file.chunks {
            chunk.id.hash(&mut hasher);
            chunk.uncompressed_md5.hash(&mut hasher);
            chunk.offset.hash(&mut hasher);
            chunk.compressed_size.hash(&mut hasher);
            chunk.uncompressed_size.hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// The sorted, deduped work list for one run.
pub struct RepairPlan {
    /// The latest manifest tag the plan was built from.
    ///
    /// Private and read-only: a plan is immutable after construction, so the
    /// tag that [`fingerprint`](Self::fingerprint) mixes in cannot be changed
    /// from under a scan that recorded the plan's identity.
    latest: String,
    files: Vec<PlannedFile>,
    /// The fingerprint of `files`, computed once when the plan is built.
    ///
    /// `files` and `latest` are private and never mutated after construction,
    /// so caching it cannot go stale. [`fingerprint`](Self::fingerprint)
    /// mixes in `latest`, so the tag is still part of the answer.
    files_fingerprint: u64,
}

impl RepairPlan {
    /// Assemble the plan, computing the immutable file list's fingerprint once.
    fn new(latest: String, files: Vec<PlannedFile>) -> Self {
        let files_fingerprint = fingerprint_files(&files);
        Self {
            latest,
            files,
            files_fingerprint,
        }
    }

    /// The latest manifest tag the plan was built from.
    pub fn latest(&self) -> &str {
        &self.latest
    }

    /// The planned files, in plan order.
    ///
    /// The index-based view used where an operation is intrinsically positional
    /// (a parallel task is handed an offset). Everything that starts from a
    /// plan position or addresses a file should prefer [`file`](Self::file) or
    /// [`iter`](Self::iter), so the id and the file stay together.
    pub fn files(&self) -> &[PlannedFile] {
        &self.files
    }

    /// The file `id` names, or `None` when the id is not from this plan.
    pub fn file(&self, id: FileId) -> Option<&PlannedFile> {
        self.files.get(id.index())
    }

    /// The number of planned files.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Whether the plan has no files.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// A fingerprint of this plan's identity: the ordered file list, each
    /// file's manifest facts, and its ordered chunk layout.
    ///
    /// Two plans with the same fingerprint have the same files at the same
    /// positions and the same chunks in the same order, so a per-file scan
    /// index means the same thing in both. A scan records the fingerprint of
    /// the plan it was taken from and refuses to answer for any other plan.
    ///
    /// This is an in-process check only. It is never persisted or emitted, so
    /// it does not extend the output contract; the hash function is whatever
    /// `DefaultHasher` provides in this build. `DefaultHasher` is not a
    /// stable, cross-process hash — its output may differ between processes
    /// or Rust releases — so a value from here must be compared only inside
    /// the process that built the plan. The one consumer, the facade's
    /// `ScanReport`, holds it in memory and is never serialized. If a scan
    /// report ever has to cross a process boundary, replace this with a stable
    /// fold first.
    ///
    /// The file-list half is cached at construction, because callers ask this
    /// per file and rehashing the whole plan for each one would be quadratic in
    /// the plan size.
    pub fn fingerprint(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.latest.hash(&mut hasher);
        self.files_fingerprint.hash(&mut hasher);
        hasher.finish()
    }

    /// Every planned file with the id that addresses it, in plan order.
    pub fn iter(&self) -> impl Iterator<Item = (FileId, &PlannedFile)> {
        self.files
            .iter()
            .enumerate()
            .map(|(index, file)| (FileId::new(index), file))
    }

    /// A view of this plan holding only the files whose `rel` is in `keep`.
    ///
    /// Plan order and the latest tag are preserved; the file-list fingerprint
    /// is recomputed through `Self::new`, so a scan taken from the returned
    /// plan validates against it and not against the original. The original is
    /// left untouched: the full work list still answers `SUMMARY total`, purge
    /// keep-sets and plan publishing, while the filtered view is what a scan
    /// and the unit executor read.
    pub fn filter(&self, keep: &HashSet<String>) -> Self {
        Self::new(
            self.latest.clone(),
            self.files
                .iter()
                .filter(|f| keep.contains(&f.rel))
                .cloned()
                .collect(),
        )
    }

    /// A plan from its parts, for inspectors and tests that already hold the
    /// file list. Production builds the plan through [`build_plan`]; this
    /// constructor bypasses its filtering, sorting and validation, so a caller
    /// that uses it owns those invariants — including running
    /// [`validate_chunk_ranges`] on each file before a writer seeks on it.
    pub fn from_files(latest: impl Into<String>, files: Vec<PlannedFile>) -> Self {
        Self::new(latest.into(), files)
    }

    /// Paths the files-cleanup must treat as expected (docs/girpr/repair-chunk-spec.md step 7).
    ///
    /// Borrowed so a caller that needs its own key (the purge keys the keep
    /// set with `path_key`) does not pay for two sets and two clones per file.
    pub fn expected_rels(&self) -> impl Iterator<Item = &str> {
        self.files.iter().map(|f| f.rel.as_str())
    }

    /// `Σ compressed_size` over every planned file, against a local reuse map.
    ///
    /// This is a **lower bound, not a promise**: `try_reuse_slice` falls back
    /// to a download whenever a local slice fails its MD5, so a file estimated
    /// at 0 bytes can still download its whole body. It is what
    /// `--max-download-bytes` refuses on, and the runtime hard stop is what
    /// actually enforces.
    pub fn est_download_bytes(
        &self,
        local_map: &LocalChunkMap,
        staged: Option<&HashSet<IdentityKey>>,
    ) -> u64 {
        self.est_download_bytes_by_file(local_map, staged)
            .iter()
            .fold(0u64, |total, n| total.saturating_add(*n))
    }

    /// The same estimate, per file, in `plan.files` order.
    ///
    /// One derivation, two consumers: the total on the `PLAN` line and the
    /// per-file halves in the `--plan-out` document. Re-deriving the split
    /// elsewhere is what let the two disagree under `--scan`.
    ///
    /// `staged` is the store's plan-time enumeration when a staging store
    /// is configured, `None` when it is not — the `None` predicate is
    /// byte-identical to the unstaged estimate.
    pub fn est_download_bytes_by_file(
        &self,
        local_map: &LocalChunkMap,
        staged: Option<&HashSet<IdentityKey>>,
    ) -> Vec<u64> {
        self.files
            .iter()
            .map(|f| est_file_download_bytes(f, local_map.get(&f.rel), staged))
            .collect()
    }
}

/// Per-file download estimate: `Σ c.compressed_size for c in plan[rel].chunks
/// where (c.uncompressed_md5, c.uncompressed_size) ∉ local_map[rel]` and,
/// when a staged set is configured, not already in the store either.
///
/// This is gircap's `patch_fetch` figure: the `PLAN` line, the
/// `SUMMARY plan_download_bytes` key and the capture's `totals.download_bytes`
/// are the same number. Both programs feed the shared
/// [`projected_download_bytes`] fold, so the arithmetic cannot drift; this
/// caller keeps its own reuse-map membership decision, which is exactly the
/// flag the leaf is handed. With no local map (a fresh install) every chunk is
/// marked as a download, which is the honest worst case.
///
/// A chunk whose digest does not parse is never staged: it has no identity
/// a store could key on, so it always counts as a download. `None` for
/// `staged` (no store configured) keeps the unstaged predicate exactly.
pub fn est_file_download_bytes(
    file: &PlannedFile,
    reuse: Option<&FileReuse>,
    staged: Option<&HashSet<IdentityKey>>,
) -> u64 {
    projected_download_bytes(file.chunks.iter().map(|c| {
        let downloads = reuse.is_none_or(|r| !r.contains(c))
            && staged.is_none_or(|set| {
                ChunkIdentity::of(c)
                    .parse()
                    .is_none_or(|key| !set.contains(&key))
            });
        (c.compressed_size, downloads)
    }))
}

/// Reject a chunk range a corrupt manifest can carry before it reaches a seek.
///
/// `offset` and `size` are `i64` values from the server, and the old end
/// computation added them as `i64`, which panicked on an overflow. A negative
/// value is not a range at all, and a range that ends past the file's declared
/// size cannot produce the file the manifest describes.
///
/// This is **plan-time** validation: [`build_plan`] runs it for every file that
/// survives the blacklist/scope/dedup filters, so a malformed range is a
/// metadata error (exit `2`) before any mode runs. A plan built by
/// [`build_plan`] — or a [`filter`](RepairPlan::filter) view of one — carries
/// that guarantee to the writer, which does not re-check it. A plan assembled
/// by [`RepairPlan::from_files`] bypasses it, so a caller that feeds such a
/// plan to a writer owns the invariant and runs this check itself first.
pub fn validate_chunk_ranges(file: &PlannedFile) -> Result<()> {
    if file.size < 0 {
        anyhow::bail!("file has an invalid size: {}", file.size);
    }
    let file_size = file.size as u64;
    for c in &file.chunks {
        // The leaf decides which rule broke; this caller publishes the
        // plan-time wording, including the chunk id.
        match check_range_within(c.offset, c.uncompressed_size, file_size) {
            Ok(_) => {}
            Err(RangeProblem::NegativeOffset(offset)) => {
                anyhow::bail!("chunk {} has a negative offset: {}", c.id, offset);
            }
            Err(RangeProblem::NegativeLen(len)) => {
                anyhow::bail!("chunk {} has a negative size: {}", c.id, len);
            }
            Err(RangeProblem::Overflow { offset, len }) => {
                anyhow::bail!("chunk {} range overflows: {} + {}", c.id, offset, len);
            }
            Err(RangeProblem::PastEnd { end, bound }) => {
                anyhow::bail!("chunk {} ends at {end}, past the file's size {bound}", c.id);
            }
        }
        // The compressed size is not a file range, so the leaf range rule
        // above does not judge it; a negative one is still malformed, and
        // refusing it here keeps the estimate folds' clamp-to-zero from
        // deferring the failure to stream time.
        if c.compressed_size < 0 {
            anyhow::bail!(
                "chunk {} has a negative compressed_size: {}",
                c.id,
                c.compressed_size
            );
        }
    }
    Ok(())
}

/// Build sorted, deduped, blacklist-filtered, scope-filtered plan.
/// `per_manifest` carries each fetched manifest's chunk URL prefix with its
/// files.
///
/// A blacklisted path leaves the **work list** here but does not leave the
/// expected install: the facade's `purge::plan_purge` receives the same
/// blacklist as a keep input, so a blacklisted entry can never be deleted
/// by `--purge-*` (docs/girpr/repair-findings-and-verdict.md: blacklisted entries are never deleted). The
/// blacklist is keyed with `path_key`, the same fold the purge keep set
/// uses, so exclusion and keeping answer to one spelling rule where the
/// filesystem folds case.
///
/// A path outside `scope` is dropped **here**, before the plan exists, so
/// `plan_file_count`, the unit executor and `expected_rels()` all see the same
/// narrowed world. Dropping it later instead would leave the purge with a
/// *narrower* keep-set than an unfiltered run.
pub fn build_plan(
    per_manifest: Vec<FetchedManifest>,
    blacklist: &HashSet<String>,
    latest_tag: &str,
    scope: &PathScope,
) -> Result<RepairPlan> {
    // Fold the blacklist once, mirroring `PurgeKeys`, so a manifest entry
    // spelled in a different case than the blacklist entry names the same
    // blacklisted file wherever the filesystem folds case.
    let blacklist_keys: HashSet<String> = blacklist.iter().map(|r| path_key(r)).collect();
    let mut files: Vec<PlannedFile> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for fetched in per_manifest {
        let FetchedManifest {
            url_prefix,
            files: list,
        } = fetched;
        // One allocation per manifest: every file in the list shares it.
        let url_prefix: Arc<str> = Arc::from(url_prefix);
        for f in list {
            // Folders are dropped: directories are created on demand instead.
            if f.is_folder || f.file.is_empty() {
                continue;
            }
            // The server chose this path, and every sink below (scan read,
            // repair write, `_tmp` promote) joins it under `game_dir`. Refuse
            // an escape here, before any of them exists: a bad manifest is
            // metadata, exit `2`, not a file to repair.
            let rel =
                util::clean_rel(&f.file).with_context(|| format!("manifest path {:?}", f.file))?;
            // Windows paths are case-insensitive, and the path scope is
            // matched case-insensitively too. Two manifest spellings that
            // differ only in case therefore name **one** file; planning both
            // would hand the same target to two workers at once. The
            // blacklist meets the rel under the same `path_key` fold, so a
            // case-variant spelling is excluded exactly where the purge
            // keep set would keep its on-disk file.
            let key = path_key(&rel);
            if blacklist_keys.contains(&key) || !scope.is_visible(&rel) || !seen.insert(key) {
                continue;
            }
            // The chunk list is made **ascending by offset** here, once,
            // because everything downstream depends on it and nothing
            // upstream guarantees it: the manifest is whatever the server
            // served. The in-place repair writes each chunk at its own
            // offset and the ordered tier's proof talks about
            // "the bytes below the cursor", so both need the order to be a
            // fact rather than an accident of the manifest.
            //
            // `sort_by_key` is stable, so two chunks at the same offset keep
            // the manifest's relative order.
            let mut chunks = f.chunks;
            chunks.sort_by_key(|c| c.offset);
            let mut file = PlannedFile {
                rel,
                size: f.size,
                md5: f.md5.clone(),
                url_prefix: Arc::clone(&url_prefix),
                chunks,
            };
            // Validate **before** the empty-chunk drop: a zero-size chunk is an
            // allowed no-op that is removed below, but a negative size is a
            // malformed range and must be refused, not quietly discarded. The
            // filters above have already run, so a corrupt entry the run
            // excludes cannot block the rest of the plan.
            validate_chunk_ranges(&file)
                .with_context(|| format!("validate chunk ranges for {:?}", file.rel))?;
            // A chunk with no content is a no-op at best and a hole in the
            // coverage at worst: it claims an offset and covers nothing.
            // Dropped defensively — a zero-size chunk is allowed, but the file
            // can be repaired without it. The drop and the count describe the
            // same chunk list, so they are one pass.
            let before = file.chunks.len();
            file.chunks.retain(|c| c.uncompressed_size > 0);
            let empty = before - file.chunks.len();
            if empty > 0 {
                tracing::warn!(rel = %file.rel, empty, "dropped empty chunk(s) from the plan");
            }
            // The layout is checked **at plan time**, before anything is
            // written: a hole in the coverage is a thing the writer has to
            // zero-fill, and an overlap is a thing it has to resolve, and
            // both are better known before the first byte moves than after.
            // The cheap check gates `layout()`: its `gaps`/`overlaps` counts
            // are only needed on the warning path, and the in-place writer
            // builds its own layout for the holes it has to fill.
            if !file.is_tiled() {
                let layout = file.layout();
                tracing::warn!(
                    rel = %file.rel,
                    gaps = layout.gaps.len(),
                    overlaps = layout.overlaps.len(),
                    "chunk layout does not tile the file"
                );
            }
            files.push(file);
        }
    }
    // Stable order so log lines and the parallel spawn order are reproducible.
    files.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(RepairPlan::new(latest_tag.to_string(), files))
}

#[cfg(test)]
mod tests {
    use super::*;
    use girpr_fetch::sophon::SophonChunkFile;

    /// A chunk with the given offset and length.
    fn chunk(id: &str, offset: i64, size: i64) -> SophonChunk {
        SophonChunk {
            id: id.into(),
            uncompressed_md5: format!("md5-{id}"),
            offset,
            compressed_size: size,
            uncompressed_size: size,
            unknown_field6: 0,
            compressed_md5: String::new(),
        }
    }

    /// A `PlannedFile` with the given chunks, built by hand — so the layout
    /// can be asked about a chunk list no `build_plan` would produce.
    fn file_with(size: i64, chunks: Vec<SophonChunk>) -> PlannedFile {
        PlannedFile {
            rel: "f.dat".into(),
            size,
            md5: "m".into(),
            url_prefix: Arc::from(""),
            chunks,
        }
    }

    /// A manifest entry with the given path, declared size and chunks.
    fn manifest_file(rel: &str, size: i64, chunks: Vec<SophonChunk>) -> SophonChunkFile {
        SophonChunkFile {
            file: rel.into(),
            chunks,
            is_folder: false,
            size,
            md5: "m".into(),
        }
    }

    /// Build a plan from one manifest, returning the error text if it refuses.
    fn plan_error(file: SophonChunkFile) -> String {
        let per = vec![FetchedManifest {
            url_prefix: "http://x".to_string(),
            files: vec![file],
        }];
        match build_plan(per, &HashSet::new(), "5.0", &PathScope::default()) {
            Ok(_) => panic!("a malformed range must be a plan error"),
            Err(err) => format!("{err:#}"),
        }
    }

    // -----------------------------------------------------------------------
    // the chunk layout
    // -----------------------------------------------------------------------

    /// The full layout verdict for a range of chunk shapes — `tiled`, `gaps`
    /// and `overlaps` — plus the agreement between `is_tiled()` and
    /// `layout().tiled`. `is_tiled()` is the allocation-free half of `layout()`,
    /// used to gate it in `build_plan`: on the sorted chunk list `build_plan`
    /// produces, the two must always agree, including the gap, overlap and
    /// tail cases.
    #[test]
    fn layout_verdicts_and_the_cheap_tiling_check() {
        // (name, file, tiled, gaps, overlaps)
        type LayoutCase<'a> = (&'a str, PlannedFile, bool, Vec<(u64, u64)>, Vec<(u64, u64)>);
        let cases: [LayoutCase<'_>; 6] = [
            (
                "exact cover",
                file_with(128, vec![chunk("a", 0, 64), chunk("b", 64, 64)]),
                true,
                vec![],
                vec![],
            ),
            (
                // A 64-byte hole between the two chunks.
                "hole",
                file_with(192, vec![chunk("a", 0, 64), chunk("b", 128, 64)]),
                false,
                vec![(64, 64)],
                vec![],
            ),
            (
                "overlap",
                file_with(96, vec![chunk("a", 0, 64), chunk("b", 32, 64)]),
                false,
                vec![],
                vec![(0, 32)],
            ),
            (
                "tail",
                file_with(200, vec![chunk("a", 0, 64), chunk("b", 64, 64)]),
                false,
                vec![(128, 72)],
                vec![],
            ),
            (
                "past size",
                file_with(64, vec![chunk("a", 0, 128)]),
                false,
                vec![],
                vec![],
            ),
            ("empty file", file_with(0, vec![]), true, vec![], vec![]),
        ];
        for (name, f, tiled, gaps, overlaps) in &cases {
            let layout = f.layout();
            assert_eq!(layout.tiled, *tiled, "{name}: tiled");
            assert_eq!(layout.gaps, *gaps, "{name}: gaps");
            assert_eq!(layout.overlaps, *overlaps, "{name}: overlaps");
            assert_eq!(f.is_tiled(), layout.tiled, "{name}: is_tiled agrees");
        }

        // The verdict does not depend on the order the chunks are given in.
        let a = chunk("a", 0, 64);
        let b = chunk("b", 64, 64);
        assert_eq!(
            file_with(128, vec![a.clone(), b.clone()]).layout(),
            file_with(128, vec![b, a]).layout(),
        );
    }

    /// [`Layout::overlaps`] names **both** sides of every overlap: the offsets
    /// it records contain the offset of each chunk in every pair whose ranges
    /// share a byte.
    ///
    /// The in-place writer relies on this when it narrows the post-redo scan:
    /// a chunk the layout does not name is one no other chunk claims, so its
    /// verdict cannot change when the redo writes. A layout that named only
    /// one side would silently make a rewrite of the unnamed side invisible.
    #[test]
    fn every_overlapping_pair_is_named_from_both_sides() {
        let cases: [(&str, Vec<SophonChunk>); 5] = [
            ("two chunks", vec![chunk("a", 0, 4), chunk("b", 2, 4)]),
            ("nested", vec![chunk("a", 0, 8), chunk("b", 2, 2)]),
            ("identical copies", vec![chunk("a", 0, 4), chunk("b", 0, 4)]),
            (
                "chain",
                vec![chunk("a", 0, 4), chunk("b", 2, 4), chunk("c", 4, 4)],
            ),
            (
                // The layout records the chunk that last extended the
                // coverage, which is not always one of the two chunks that
                // overlap.
                "a later pair behind a long first chunk",
                vec![chunk("a", 0, 100), chunk("b", 10, 50), chunk("c", 20, 5)],
            ),
        ];
        for (name, chunks) in cases {
            let file = file_with(128, chunks);
            let layout = file.layout();
            assert!(!layout.overlaps.is_empty(), "{name}: the case must overlap");
            let named: Vec<u64> = layout.overlaps.iter().flat_map(|&(a, b)| [a, b]).collect();
            for (i, a) in file.chunks.iter().enumerate() {
                for b in file.chunks.iter().skip(i + 1) {
                    if !chunks_overlap(a, b) {
                        continue;
                    }
                    assert!(
                        named.contains(&(a.offset as u64)),
                        "{name}: {} overlaps {} but the layout does not name it",
                        a.id,
                        b.id
                    );
                    assert!(
                        named.contains(&(b.offset as u64)),
                        "{name}: {} overlaps {} but the layout does not name it",
                        b.id,
                        a.id
                    );
                }
            }
        }

        // The simplest case, stated exactly: one pair, both offsets named. A
        // layout that remembered only the earlier side would fail here.
        let layout = file_with(96, vec![chunk("a", 0, 64), chunk("b", 32, 64)]).layout();
        assert_eq!(layout.overlaps, vec![(0, 32)]);
    }

    /// Do two chunk ranges share a byte? An empty range shares none.
    fn chunks_overlap(a: &SophonChunk, b: &SophonChunk) -> bool {
        if a.uncompressed_size <= 0 || b.uncompressed_size <= 0 {
            return false;
        }
        a.offset < b.offset + b.uncompressed_size && b.offset < a.offset + a.uncompressed_size
    }

    // The `file_with(0, vec![])` (no chunks, no size) case is the "empty file"
    // row of `layout_verdicts_and_the_cheap_tiling_check` above: that row
    // asserts `tiled == true` (as the old standalone test did) plus equal gaps
    // and overlaps and `is_tiled()` agreement, so it is a strict superset.

    // -----------------------------------------------------------------------
    // build_plan
    // -----------------------------------------------------------------------

    #[test]
    fn the_plan_sorts_the_chunks_by_offset() {
        // The manifest is whatever the server served: the chunks come out in
        // whatever order it listed them, and nothing downstream may depend on
        // that.
        let f = SophonChunkFile {
            file: "a.dat".into(),
            chunks: vec![
                chunk("c2", 128, 64),
                chunk("c0", 0, 64),
                chunk("c1", 64, 64),
            ],
            is_folder: false,
            size: 192,
            md5: "m1".into(),
        };
        let per = vec![FetchedManifest {
            url_prefix: "http://x".to_string(),
            files: vec![f],
        }];
        let plan = build_plan(per, &HashSet::new(), "5.0", &PathScope::default()).unwrap();
        let offsets: Vec<i64> = plan.files[0].chunks.iter().map(|c| c.offset).collect();
        assert_eq!(offsets, vec![0, 64, 128]);
    }

    #[test]
    fn the_plan_drops_empty_chunks() {
        let f = SophonChunkFile {
            file: "a.dat".into(),
            chunks: vec![chunk("c0", 0, 64), chunk("empty", 64, 0)],
            is_folder: false,
            size: 64,
            md5: "m1".into(),
        };
        let per = vec![FetchedManifest {
            url_prefix: "http://x".to_string(),
            files: vec![f],
        }];
        let plan = build_plan(per, &HashSet::new(), "5.0", &PathScope::default()).unwrap();
        assert_eq!(plan.files[0].chunks.len(), 1);
        assert_eq!(plan.files[0].chunks[0].id, "c0");
    }

    #[test]
    fn a_plan_whose_chunks_do_not_tile_is_still_built() {
        // The layout is *reported*, not enforced: the writer can zero-fill a
        // hole, and refusing the file here would turn a repairable file into
        // a failed one.
        let f = SophonChunkFile {
            file: "a.dat".into(),
            chunks: vec![chunk("c0", 0, 64), chunk("c1", 128, 64)],
            is_folder: false,
            size: 192,
            md5: "m1".into(),
        };
        let per = vec![FetchedManifest {
            url_prefix: "http://x".to_string(),
            files: vec![f],
        }];
        let plan = build_plan(per, &HashSet::new(), "5.0", &PathScope::default()).unwrap();
        assert_eq!(plan.files.len(), 1);
        let layout = plan.files[0].layout();
        assert!(!layout.tiled);
        assert_eq!(layout.gaps, vec![(64, 64)]);
    }

    #[test]
    fn plan_sorted_dedup_blacklist() {
        let files = vec![
            SophonChunkFile {
                file: "b.dat".into(),
                chunks: vec![],
                is_folder: false,
                size: 2,
                md5: "m2".into(),
            },
            SophonChunkFile {
                file: "a.dat".into(),
                chunks: vec![],
                is_folder: false,
                size: 1,
                md5: "m1".into(),
            },
            SophonChunkFile {
                file: "drop.dat".into(),
                chunks: vec![],
                is_folder: false,
                size: 1,
                md5: "m".into(),
            },
            // A case variant of a blacklisted entry, spelled neither as the
            // blacklist entry nor in its folded form: it is the same file
            // only where `path_key` folds, so it leaves the plan exactly
            // there and stays on a case-sensitive host.
            SophonChunkFile {
                file: "Case.Dat".into(),
                chunks: vec![],
                is_folder: false,
                size: 1,
                md5: "m".into(),
            },
        ];
        let per = vec![FetchedManifest {
            url_prefix: "http://x".to_string(),
            files,
        }];
        let bl: HashSet<String> = ["drop.dat".to_string(), "CASE.DAT".to_string()]
            .into_iter()
            .collect();
        let plan = build_plan(per, &bl, "5.0", &PathScope::default()).unwrap();
        let expected: Vec<&str> = if cfg!(windows) {
            vec!["a.dat", "b.dat"]
        } else {
            vec!["Case.Dat", "a.dat", "b.dat"]
        };
        assert_eq!(
            plan.files
                .iter()
                .map(|f| f.rel.as_str())
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(plan.latest(), "5.0");
        assert_eq!(plan.files[0].url_prefix.as_ref(), "http://x");
    }

    /// A `FileId` is its index: debug output names the position, not an
    /// opaque wrapper around it.
    #[test]
    fn a_file_id_debugs_as_its_index() {
        assert_eq!(format!("{:?}", FileId::new(0)), "0");
        assert_eq!(format!("{:?}", FileId::new(7)), "7");
    }

    /// The fingerprint is stable for one plan, and the cached file-list half
    /// does not hide the tag: two plans with the same files but different tags
    /// have different fingerprints.
    #[test]
    fn a_plan_fingerprint_is_stable_and_covers_the_tag() {
        let plan_for = |tag: &str| {
            let per = vec![FetchedManifest {
                url_prefix: "http://x".to_string(),
                files: vec![manifest_file("a.dat", 1, vec![])],
            }];
            build_plan(per, &HashSet::new(), tag, &PathScope::default()).unwrap()
        };
        let plan = plan_for("5.0");
        let first = plan.fingerprint();
        assert_eq!(plan.fingerprint(), first, "one plan, one fingerprint");
        let other = plan_for("6.0");
        assert_ne!(
            other.fingerprint(),
            first,
            "the tag is part of the plan's identity"
        );
    }

    #[test]
    fn file_ids_follow_the_sorted_plan_order() {
        let per = vec![FetchedManifest {
            url_prefix: "http://x".to_string(),
            files: vec![
                manifest_file("b.dat", 2, vec![]),
                manifest_file("a.dat", 1, vec![]),
            ],
        }];
        let plan = build_plan(per, &HashSet::new(), "5.0", &PathScope::default()).unwrap();

        assert_eq!(plan.len(), 2);
        assert!(!plan.is_empty());
        let order: Vec<(usize, &str)> = plan
            .iter()
            .map(|(id, f)| (id.index(), f.rel.as_str()))
            .collect();
        assert_eq!(order, vec![(0, "a.dat"), (1, "b.dat")]);
        assert_eq!(plan.file(FileId::new(1)).unwrap().rel, "b.dat");
        assert!(plan.file(FileId::new(2)).is_none());
    }

    #[test]
    fn plan_dedups_across_manifests_and_drops_folders() {
        let dup = SophonChunkFile {
            file: "a\\b.dat".into(),
            chunks: vec![],
            is_folder: false,
            size: 1,
            md5: "m1".into(),
        };
        let folder = SophonChunkFile {
            file: "dir/".into(),
            chunks: vec![],
            is_folder: true,
            size: 0,
            md5: String::new(),
        };
        // Same path, backslash spelling, in a second manifest: one entry only.
        let per = vec![
            FetchedManifest {
                url_prefix: "http://x".to_string(),
                files: vec![dup.clone()],
            },
            FetchedManifest {
                url_prefix: "http://y".to_string(),
                files: vec![dup, folder],
            },
        ];
        let plan = build_plan(per, &HashSet::new(), "5.0", &PathScope::default()).unwrap();
        assert_eq!(plan.files.len(), 1);
        assert_eq!(plan.files[0].rel, "a/b.dat");
        // First manifest wins the prefix.
        assert_eq!(plan.files[0].url_prefix.as_ref(), "http://x");
        assert_eq!(plan.expected_rels().count(), 1);
    }

    /// Filtering keeps the surviving files in plan order, keeps the latest tag
    /// and recomputes the fingerprint. A scan taken from the filtered view must
    /// match that view, not the full plan it came from.
    #[test]
    fn a_filtered_plan_keeps_order_and_tag_but_changes_its_fingerprint() {
        let per = vec![FetchedManifest {
            url_prefix: "http://x".to_string(),
            files: vec![
                manifest_file("c.dat", 3, vec![]),
                manifest_file("a.dat", 1, vec![chunk("ca", 0, 1)]),
                manifest_file("b.dat", 2, vec![]),
            ],
        }];
        let full = build_plan(per, &HashSet::new(), "5.0", &PathScope::default()).unwrap();
        let kept: HashSet<String> = ["c.dat".to_string(), "a.dat".to_string()]
            .into_iter()
            .collect();

        let filtered = full.filter(&kept);
        let rels: Vec<&str> = filtered.iter().map(|(_, f)| f.rel.as_str()).collect();
        assert_eq!(rels, vec!["a.dat", "c.dat"], "plan order is preserved");
        assert_eq!(filtered.latest(), full.latest(), "the tag is preserved");
        assert_eq!(filtered.file(FileId::new(1)).unwrap().size, 3);
        assert_ne!(filtered.fingerprint(), full.fingerprint());
        assert_eq!(
            filtered.fingerprint(),
            RepairPlan::from_files(
                "5.0",
                vec![
                    full.file(FileId::new(0)).unwrap().clone(),
                    full.file(FileId::new(2)).unwrap().clone(),
                ]
            )
            .fingerprint(),
            "the fingerprint is recomputed from the surviving file list"
        );
        // The full plan is untouched: the same fingerprint as before the call.
        assert_eq!(full.len(), 3);
        assert_eq!(
            full.iter().map(|(_, f)| f.rel.as_str()).collect::<Vec<_>>(),
            vec!["a.dat", "b.dat", "c.dat"]
        );

        let nothing = full.filter(&HashSet::new());
        assert!(nothing.is_empty());
        assert_eq!(nothing.latest(), "5.0");
        assert_ne!(nothing.fingerprint(), filtered.fingerprint());
    }

    /// A manifest path is server data. Anything that can leave `game_dir` is
    /// refused at plan time — exit `2`, before a directory is created or a byte
    /// is written — rather than joined and followed by the sinks.
    #[test]
    fn a_manifest_path_that_escapes_the_game_dir_is_refused() {
        for bad in [
            "../outside.dat",
            "/abs/evil.dat",
            "C:evil.dat",
            "C:/evil.dat",
            r"\\server\share\evil.dat",
        ] {
            let f = SophonChunkFile {
                file: bad.into(),
                chunks: vec![],
                is_folder: false,
                size: 1,
                md5: "m".into(),
            };
            let per = vec![FetchedManifest {
                url_prefix: "http://x".to_string(),
                files: vec![f],
            }];
            let got = build_plan(per, &HashSet::new(), "5.0", &PathScope::default());
            assert!(got.is_err(), "{bad:?} must not reach the plan");
        }
    }

    /// Windows: two manifest spellings that differ only in case name the same
    /// file. Planning both would spawn two workers writing the same target
    /// concurrently; the scope is already case-insensitive, so the plan has to
    /// agree.
    #[cfg(windows)]
    #[test]
    fn the_plan_dedups_case_insensitively_on_windows() {
        let mut files = Vec::new();
        for (file, md5) in [("Game/Foo.dat", "m1"), ("game/foo.dat", "m2")] {
            files.push(SophonChunkFile {
                file: file.into(),
                chunks: vec![],
                is_folder: false,
                size: 1,
                md5: md5.into(),
            });
        }
        let per = vec![FetchedManifest {
            url_prefix: "http://x".to_string(),
            files,
        }];
        let plan = build_plan(per, &HashSet::new(), "5.0", &PathScope::default()).unwrap();
        assert_eq!(plan.files.len(), 1, "case variants are one file");
        assert_eq!(plan.files[0].rel, "Game/Foo.dat", "the first spelling wins");
    }

    /// Server-controlled chunk sizes can overflow the `u64` sum: three chunks
    /// at `i64::MAX` do not fit (two do). Saturating keeps the estimate an
    /// over-approximation instead of panicking the plan phase.
    #[test]
    fn an_overflowing_download_estimate_saturates() {
        let huge = chunk("c", 0, i64::MAX);
        let file = PlannedFile {
            rel: "f.bin".into(),
            size: 64,
            md5: "m".into(),
            url_prefix: Arc::from(""),
            chunks: vec![huge.clone(), huge.clone(), huge],
        };
        assert_eq!(est_file_download_bytes(&file, None, None), u64::MAX);
    }

    /// The staged predicate excludes store-held chunks on top of the local
    /// reuse exclusion, and only those: a locally reusable chunk stays
    /// excluded either way, an unparseable digest is never staged, and
    /// `None` keeps the unstaged figure exactly.
    #[test]
    fn the_staged_predicate_excludes_only_parsed_store_keys() {
        use girpr_fetch::sophon::FileReuse;
        // The `sophon::ReuseEntry` re-export is `test-support`-gated; the
        // `map` module itself is public, so the type is reachable there.
        use girpr_fetch::sophon::map::ReuseEntry;

        const A: &str = "d41d8cd98f00b204e9800998ecf8427e";
        const B: &str = "0cc175b9c0f1b6a831c399e269772661";
        fn digest_chunk(id: &str, md5: &str, compressed: i64) -> SophonChunk {
            SophonChunk {
                id: id.into(),
                uncompressed_md5: md5.into(),
                offset: 0,
                compressed_size: compressed,
                uncompressed_size: 20,
                unknown_field6: 0,
                compressed_md5: String::new(),
            }
        }
        let a = digest_chunk("a", A, 10);
        let b = digest_chunk("b", B, 20);
        // Not a digest at all: no identity a store could key on.
        let c = digest_chunk("c", "md5-c", 30);
        let file = file_with(64, vec![a.clone(), b.clone(), c.clone()]);
        let key_b = ChunkIdentity::of(&b).parse().expect("a digest");
        let key_a = ChunkIdentity::of(&a).parse().expect("a digest");
        let staged: HashSet<IdentityKey> = [key_b, key_a].into_iter().collect();
        let reuse = FileReuse::new(vec![ReuseEntry {
            md5: key_a.digest,
            size: 20,
            offset: 0,
        }]);

        // Unstaged (no store): `a` is locally reusable, `b` and the
        // undigestible `c` download.
        assert_eq!(est_file_download_bytes(&file, Some(&reuse), None), 50);
        assert_eq!(est_file_download_bytes(&file, None, None), 60);
        // Staged: `b` is in the store too, so only `c` downloads — the
        // unparseable chunk can never be staged, whatever the set holds.
        assert_eq!(
            est_file_download_bytes(&file, Some(&reuse), Some(&staged)),
            30
        );
        assert_eq!(est_file_download_bytes(&file, None, Some(&staged)), 30);
        // The plan-level folds carry the same predicate.
        let plan = RepairPlan::from_files("5.0", vec![file]);
        let mut local_map = LocalChunkMap::new();
        local_map.insert("f.dat".to_string(), reuse);
        assert_eq!(plan.est_download_bytes(&local_map, Some(&staged)), 30);
        assert_eq!(
            plan.est_download_bytes_by_file(&local_map, Some(&staged)),
            vec![30]
        );
        assert_eq!(plan.est_download_bytes(&local_map, None), 50);
    }

    /// A leading `.` component is accepted but must not survive into the
    /// plan: the purge walk reports the plain form, so a stored `./game/foo.dat`
    /// would not match the purge's expected set and `--purge-after` would delete
    /// the file the run just repaired.
    #[test]
    fn a_leading_dot_component_is_stripped_from_the_plan() {
        let f = SophonChunkFile {
            file: "./game/foo.dat".into(),
            chunks: vec![],
            is_folder: false,
            size: 1,
            md5: "m".into(),
        };
        let per = vec![FetchedManifest {
            url_prefix: "http://x".to_string(),
            files: vec![f],
        }];
        let plan = build_plan(per, &HashSet::new(), "5.0", &PathScope::default()).unwrap();
        assert_eq!(plan.files.len(), 1);
        assert_eq!(plan.files[0].rel, "game/foo.dat");
        assert_eq!(
            plan.expected_rels().collect::<Vec<_>>(),
            vec!["game/foo.dat"]
        );
    }

    /// The scope is applied *before* the plan exists, so `expected_rels()` —
    /// the only manifest-derived input to the files-cleanup's keep set — is
    /// narrowed too. Applying it anywhere downstream instead would leave the
    /// cleanup with a narrower keep set than an unfiltered run.
    #[test]
    fn out_of_scope_paths_never_reach_the_plan() {
        let files = vec![
            SophonChunkFile {
                file: "game/foo.dat".into(),
                chunks: vec![],
                is_folder: false,
                size: 1,
                md5: "m1".into(),
            },
            SophonChunkFile {
                file: "game/bar.dat".into(),
                chunks: vec![],
                is_folder: false,
                size: 1,
                md5: "m2".into(),
            },
        ];
        let per = vec![FetchedManifest {
            url_prefix: "http://x".to_string(),
            files,
        }];
        let inc = vec!["game/foo.dat".to_string()];
        let plan = build_plan(
            per,
            &HashSet::new(),
            "5.0",
            &PathScope::new(&inc, &[]).unwrap(),
        )
        .unwrap();
        assert_eq!(plan.files.len(), 1);
        assert_eq!(plan.files[0].rel, "game/foo.dat");
        assert_eq!(
            plan.expected_rels().collect::<Vec<_>>(),
            vec!["game/foo.dat"]
        );
    }

    // -----------------------------------------------------------------------
    // plan-time chunk-range validation
    // -----------------------------------------------------------------------

    /// Every malformed shape a corrupt manifest can carry is a plan error
    /// (exit `2`), named with the file's rel. This is the same gate for every
    /// mode, so `--check-only`, `--dry-run` and `--print-plan` cannot disagree
    /// with the write path.
    #[test]
    fn malformed_chunk_ranges_are_refused_at_plan_time() {
        let cases = [
            (
                "negative file size",
                manifest_file("bad.dat", -1, vec![]),
                "invalid size",
            ),
            (
                "negative chunk offset",
                manifest_file("bad.dat", 64, vec![chunk("c", -1, 32)]),
                "negative offset",
            ),
            // A negative size must be refused *before* the empty-chunk drop:
            // a corrupt range is a refusal, not a missing chunk.
            (
                "negative chunk size",
                manifest_file("bad.dat", 64, vec![chunk("c", 0, -1)]),
                "negative size",
            ),
            (
                "offset plus size overflow",
                manifest_file("bad.dat", i64::MAX, vec![chunk("c", i64::MAX, 1)]),
                "overflows",
            ),
            (
                "range past the file size",
                manifest_file("bad.dat", 64, vec![chunk("c", 32, 64)]),
                "past the file's size",
            ),
            (
                "negative compressed size",
                manifest_file(
                    "bad.dat",
                    64,
                    vec![{
                        let mut c = chunk("c", 0, 64);
                        c.compressed_size = -1;
                        c
                    }],
                ),
                "negative compressed_size",
            ),
        ];
        for (name, file, needle) in cases {
            let msg = plan_error(file);
            assert!(msg.contains("bad.dat"), "{name}: rel missing from {msg}");
            assert!(msg.contains(needle), "{name}: expected {needle:?} in {msg}");
        }
    }

    /// A negative chunk beside chunks that tile the file still means the
    /// file is not tiled: the negative range is filtered out of the gap and
    /// overlap arithmetic, but it cannot be invisible to the verdict.
    #[test]
    fn a_negative_chunk_beside_tiling_chunks_is_not_tiled() {
        let file = file_with(64, vec![chunk("a", 0, 64), chunk("n", 0, -5)]);
        assert!(!file.layout().tiled, "layout verdict");
        assert!(!file.is_tiled(), "cheap verdict agrees with layout");
    }

    /// A zero-length file is legitimate only when it declares no bytes. One
    /// that declares a chunk has a range past its own size, and the same gate
    /// that refuses every other malformed range refuses it here — before the
    /// empty-chunk drop could quietly delete the evidence.
    #[test]
    fn a_zero_length_entry_declaring_a_chunk_is_refused_at_plan_time() {
        let msg = plan_error(manifest_file("empty.dat", 0, vec![chunk("c", 0, 64)]));
        assert!(msg.contains("empty.dat"), "rel missing from {msg}");
        assert!(msg.contains("past the file's size 0"), "{msg}");
    }

    /// The range gate runs *after* the blacklist/scope/dedup filters, so an
    /// entry the run would not touch cannot block the rest of the plan — even
    /// when its range is corrupt.
    #[test]
    fn a_corrupt_entry_the_plan_excludes_does_not_block_the_rest() {
        let blacklisted = manifest_file("keep/blacklisted.dat", 64, vec![chunk("b", -1, 32)]);
        let out_of_scope = manifest_file("keep/out.dat", 64, vec![chunk("o", -1, 32)]);
        // The good spelling comes first, so the corrupt duplicate is dropped by
        // the dedup key before it can be validated.
        let good_dup = manifest_file("keep/dup.dat", 32, vec![chunk("d", 0, 32)]);
        let corrupt_dup = manifest_file("keep/dup.dat", 64, vec![chunk("d2", -1, 32)]);
        let good = manifest_file("keep/good.dat", 32, vec![chunk("g", 0, 32)]);
        let per = vec![
            FetchedManifest {
                url_prefix: "http://x".to_string(),
                files: vec![blacklisted, out_of_scope, good_dup, good],
            },
            FetchedManifest {
                url_prefix: "http://y".to_string(),
                files: vec![corrupt_dup],
            },
        ];
        let blacklist: HashSet<String> = ["keep/blacklisted.dat".to_string()].into_iter().collect();
        let exclude = vec!["keep/out.dat".to_string()];
        let scope = PathScope::new(&[], &exclude).unwrap();
        let plan = build_plan(per, &blacklist, "5.0", &scope).unwrap();
        let rels: Vec<&str> = plan.files.iter().map(|f| f.rel.as_str()).collect();
        assert_eq!(rels, vec!["keep/dup.dat", "keep/good.dat"]);
    }
}
