//! The path diff, the reuse pool, and the `getBuild.stats` reconciliation.
//!
//! This is the module that makes the artifact a *measurement* rather
//! than a dump. Four things live here, and they are deliberately kept apart:
//!
//! 1. **Set difference over paths** — common / identical / changed / added /
//!    removed. Cheap, and the only thing a reader needs to know whether a
//!    version pair was interesting at all.
//! 2. **Per-path scoring** — `reused`, `moved`, `patch_bytes`, `total_cost`.
//!    The Scoring section of `docs/gircap/spec.md` defines these; this module computes them and `select` *acts* on
//!    them.
//! 3. **The reuse pool** — how much same-file-only reuse forgoes. This is a
//!    measurement of a deliberate simplification in the tool under test, and
//!    nothing here acts on it.
//! 4. **Two identities, deliberately different.** Scoring compares chunks by
//!    `(uncompressed_md5, uncompressed_size)` — MD5 alone is not enough,
//!    because a truncated chunk can share one. The reuse-pool headline number is
//!    defined in the Out of scope section of `docs/gircap/spec.md` as *"an MD5 present somewhere in the old manifest"* and
//!    is counted that way, so it measures what the document says it measures.
//!
//! ## What "moved" means, and why it is not a bug
//!
//! A REUSE reads a verified local slice and writes it at the target offset. When
//! the two differ, the chunk has to be copied from one place in the old file to
//! another. That is correct behaviour, not corruption — and the count is
//! recorded because it is the difference between the reuse path being trivially
//! correct and the reuse path having to do arithmetic.

use std::collections::{BTreeMap, HashMap, HashSet};

use girpr_chunk_cost::{nonneg, saturating_nonneg_sum};
use girpr_chunk_identity::ChunkIdentity;
use serde::Serialize;

use crate::manifest::CapturedManifest;
use crate::manifest::error::ManifestError;
use crate::manifest::proto::{SophonChunk, SophonChunkExt, SophonChunkFile};

/// One path's state in the diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// In both manifests with the same whole-file MD5.
    Identical,
    /// In both manifests, different content.
    Changed,
    /// Only in the new manifest.
    Added,
    /// Only in the old manifest.
    Removed,
}

impl State {
    /// The wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            State::Identical => "identical",
            State::Changed => "changed",
            State::Added => "added",
            State::Removed => "removed",
        }
    }
}

// Chunk identity is the shared leaf's borrowed `(digest, length)` view. Keyed
// by both because MD5 alone cannot distinguish a truncated chunk from a whole
// one, and a patch that reused a truncated chunk would be silently wrong. The
// view borrows the manifest's digest, so a lookup never allocates a `String`
// for a key that already exists inside it — roughly 454 000 of them for a
// `game` field diff.

/// One common path's score (`docs/gircap/spec.md`, Scoring).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PathScore {
    /// Manifest-relative path.
    pub path: String,
    /// The old file's size.
    pub old_size: i64,
    /// The new file's size.
    pub new_size: i64,
    /// How many chunks the new entry has.
    pub nchunks: u64,
    /// New chunks whose content exists in this same old file.
    pub reused: u64,
    /// Of those, how many sit at a different offset in the old file.
    pub moved: u64,
    /// Of the moved ones, how many land **later** in the file than the offset
    /// they came from: the source is *before* the destination.
    ///
    /// A fact about the patch, not a decision: it says where the old file's
    /// reusable bytes sit relative to where the new file wants them. What a
    /// repair tool does about that is its own business.
    pub moved_later: u64,
    /// Of the moved ones, how many land **earlier** in the file than the offset
    /// they came from: the source is *after* the destination.
    ///
    /// A fact about the patch, not a decision, like [`Self::moved_later`].
    pub moved_earlier: u64,
    /// The largest end (`source offset + size`) over the file's reuse sources:
    /// **how far into the old file the reusable bytes reach**.
    ///
    /// A fact about the patch, not a decision: it says where the old file's
    /// content that the new file reuses lives. What a repair tool does with a
    /// source that reaches past the end is its own business.
    pub old_max_end: u64,
    /// Whether the whole-file MD5s agree.
    pub same_md5: bool,
    /// `Σ compressed_size` over the old entry's chunks.
    pub old_bytes: u64,
    /// `Σ compressed_size` over the new entry's chunks.
    pub new_bytes: u64,
    /// `Σ compressed_size` over the new chunks that are **not** reusable.
    pub patch_bytes: u64,
    /// `old_bytes + new_bytes` — **the ranking key**.
    ///
    /// Not `patch_bytes`, because the old file has to be materialized in full for
    /// the fixture to be real. That choice is what puts a 1.83 MB DLL ahead of
    /// its own 274 KB patch size, and it is the difference between a cheap
    /// artifact and an honest one.
    pub total_cost: u64,
}

/// One row of `diff/paths.tsv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathRow {
    /// The path.
    pub path: String,
    /// Common / one-sided, and identical-or-changed for the common ones.
    pub state: State,
    /// The size on the side this state refers to: the new size for `added`, the
    /// old size for `removed`, the new size for a common row.
    ///
    /// Carried here rather than looked up later so `byte_counts` totals the same
    /// numbers the row displays — a second lookup is a second chance to read a
    /// different size than the one printed.
    pub size: i64,
    /// For an `added` path, `Σ compressed_size` over its chunks: the bytes a
    /// fetch must download, and the charge against `--max-download-bytes`.
    /// `None` for a common or removed path, whose budget charge comes from
    /// their score's `total_cost` / their old `size`.
    pub download_bytes: Option<u64>,
    /// The score, absent for a one-sided path.
    pub score: Option<PathScore>,
    /// Whether the manifest entry is a folder rather than a file.
    ///
    /// Carried so selection can keep folders out of the candidate pool while the
    /// diff still shows them in its rows and sidecars.
    pub is_folder: bool,
}

/// Headline counts over one field's pair of manifests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct FieldCounts {
    /// Paths in both manifests.
    pub common: u64,
    /// Of those, with the same whole-file MD5.
    pub identical: u64,
    /// Only in the new manifest.
    pub added: u64,
    /// Only in the old manifest.
    pub removed: u64,
}

impl FieldCounts {
    /// Common paths whose content differs.
    pub fn changed(&self) -> u64 {
        self.common - self.identical
    }
}

/// Aggregate counts over every field in the pool.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    /// Paths in both.
    pub common: u64,
    /// Of those, unchanged.
    pub identical: u64,
    /// Of those, changed.
    pub changed: u64,
    /// Only in the new.
    pub added: u64,
    /// Only in the old.
    pub removed: u64,
    /// Folder entries, counted separately from files.
    pub folders: u64,
}

/// Aggregate byte counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ByteCounts {
    /// `Σ size` over the added paths.
    pub added: u64,
    /// `Σ size` over the removed paths.
    pub removed: u64,
    /// `Σ patch_bytes` over the changed paths — what the patch itself costs.
    pub patch: u64,
}

/// `diff/paths.diff.json`.
#[derive(Debug, Clone, Serialize)]
pub struct PathDiff {
    /// The bundle schema version.
    pub schema_version: u32,
    /// The version the fixture is materialized at.
    pub old_tag: String,
    /// The version it is patched to.
    pub new_tag: String,
    /// The `matching_field`s scored, in selection-pool order.
    pub fields: Vec<String>,
    /// Aggregate counts.
    pub counts: Counts,
    /// Aggregate byte counts.
    pub byte_counts: ByteCounts,
    /// Added paths, each prefixed with its field.
    ///
    /// The prefix is the whole point: a path from two pools cannot collide, and
    /// without it a reader joining `added` against `by_field` has to guess which
    /// pool an entry came from.
    pub added: Vec<String>,
    /// Removed paths, each prefixed with its field.
    pub removed: Vec<String>,
    /// Per-field breakdown.
    pub by_field: BTreeMap<String, FieldCounts>,
    /// How many new chunks could be reused from *anywhere* in the old manifest.
    ///
    /// Carried here so a reader of `paths.diff.json` sees the reuse ceiling next
    /// to the reuse that same-file-only scoping actually reaches.
    pub new_chunks_reusable_at_all: u64,
}

/// `diff/reuse_pool.json` — the cost of same-file-only reuse (`docs/gircap/spec.md`, Out of scope).
///
/// Recorded because it bounds a deliberate simplification in the tool under test.
/// `gircap` never acts on any of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ReusePool {
    /// Every chunk in the new manifest.
    pub new_chunks_total: u64,
    /// How many of them have an MD5 present *somewhere* in the old manifest.
    ///
    /// MD5-only, because that is what the number in the Out of scope section measures. The Scoring section's scoring in `docs/gircap/spec.md`
    /// uses `(md5, size)`; the two differ, and mixing them up would make this
    /// number unreproducible against the document it comes from.
    pub new_chunks_md5_present_in_old_manifest: u64,
    /// How many of them are absent from *their own* old file.
    ///
    /// These are the chunks a cross-file reuse index would have saved and a
    /// same-file-only one cannot reach.
    pub cross_file_only_chunks: u64,
    /// How many new files have at least one such chunk.
    pub files_with_a_cross_file_only_chunk: u64,
    /// `Σ compressed_size` over those chunks: the bytes forgone.
    pub cross_file_only_bytes_forgone: u64,
    /// The note the schema doc carries, so the number is not read as a target.
    pub note: &'static str,
}

impl ReusePool {
    /// Build the note from the measured numbers, so it cannot drift from them.
    pub const NOTE: &'static str = "same-file-only reuse is a deliberate simplification; \
        this quantifies its cost";
}

/// Everything this module derives from one pair of captured manifests.
#[derive(Debug, Clone)]
pub struct FieldDiff {
    /// The `matching_field` this pair came from.
    pub field: String,
    /// Headline counts.
    pub counts: FieldCounts,
    /// Every common path's score, sorted by path.
    pub scores: Vec<PathScore>,
    /// Every path, with its state, sorted by path.
    pub rows: Vec<PathRow>,
    /// The cross-file reuse measurement.
    pub pool: ReusePool,
}

/// Diff one old manifest against one new manifest for one field.
///
/// Both manifests must be for the same `matching_field`; a caller that paired a
/// `game` old manifest with a `ja-jp` new one would get a plausible-looking diff
/// of two unrelated corpora, so the field is compared and a mismatch refused.
pub fn diff_field(
    old: &CapturedManifest,
    new: &CapturedManifest,
) -> Result<FieldDiff, ManifestError> {
    if old.matching_field != new.matching_field {
        return Err(ManifestError::DifferentMatchingFields {
            old: old.matching_field.clone(),
            new: new.matching_field.clone(),
        });
    }
    let field = new.matching_field.clone();

    // One lookup per old entry, carrying both the entry and its key index.
    // Building them separately and then scanning for the entry inside the loop
    // would be O(n²) over ~2 700 paths — enough to be visible in a capture's
    // wall clock, and for no benefit.
    let old_by_path: HashMap<&str, (&SophonChunkFile, OldFileIndex<'_>)> = old
        .entries
        .iter()
        .map(|e| (e.file.as_str(), (e, index_file(e))))
        .collect();

    // Old manifest-wide set of MD5s that appear anywhere, for the reuse pool.
    let old_md5_paths: HashSet<&str> = build_md5_path_index(&old.entries);

    let new_paths: HashSet<&str> = new.entries.iter().map(|e| e.file.as_str()).collect();

    let mut counts = FieldCounts::default();
    let mut scores = Vec::new();
    let mut rows: Vec<PathRow> = Vec::with_capacity(old.entries.len() + new.entries.len());

    // New side: common and added.
    for e in &new.entries {
        match old_by_path.get(e.file.as_str()) {
            Some((old_entry, file_index)) => {
                counts.common += 1;
                let same_md5 = old_entry.md5 == e.md5;
                if same_md5 {
                    counts.identical += 1;
                }
                let state = if same_md5 {
                    State::Identical
                } else {
                    State::Changed
                };
                // A folder has no patch cost: keep its row and state so the diff
                // stays truthful, but never give it a score selection could use.
                let score = (!e.is_folder).then(|| score(e, old_entry, file_index));
                rows.push(PathRow {
                    path: e.file.clone(),
                    state,
                    size: e.size,
                    download_bytes: None,
                    score: score.clone(),
                    is_folder: e.is_folder,
                });
                if let Some(score) = score {
                    scores.push(score);
                }
            }
            None => {
                counts.added += 1;
                rows.push(PathRow {
                    path: e.file.clone(),
                    state: State::Added,
                    size: e.size,
                    download_bytes: Some(download_bytes(&e.chunks)),
                    score: None,
                    is_folder: e.is_folder,
                });
            }
        }
    }

    // Old side: removed.
    for e in &old.entries {
        if !new_paths.contains(e.file.as_str()) {
            counts.removed += 1;
            rows.push(PathRow {
                path: e.file.clone(),
                state: State::Removed,
                size: e.size,
                download_bytes: None,
                score: None,
                is_folder: e.is_folder,
            });
        }
    }

    rows.sort_by(|a, b| a.path.cmp(&b.path));
    scores.sort_by(|a, b| a.path.cmp(&b.path));

    let pool = reuse_pool(new, &old_by_path, &old_md5_paths);

    Ok(FieldDiff {
        field,
        counts,
        scores,
        rows,
        pool,
    })
}

/// Where each identity sits in one old file: the **first** chunk with that
/// identity, in manifest order.
///
/// One offset per identity rather than a list of them, because the repair reads
/// the *first* match and only the first match: `girpr`'s
/// `repair::reuse::sources_for` and this crate's own patch flow
/// (`assemble::patch_flow`) both take the first occurrence, and a list would
/// invite a second definition of "where the bytes are".
type FileIndex<'a> = HashMap<ChunkIdentity<'a>, i64>;

/// One old file's chunk index, plus the sum `score` would otherwise walk its
/// chunks again to compute.
///
/// The byte total is folded into the index build because that walk is already
/// happening: a second pass over the old file's chunks for `old_bytes`, once per
/// common path, is 113 610 walks of a 2 744-entry loop for one number.
///
/// Public because [`score`] is, and a public function cannot take a private
/// type. Nothing outside this module should build one: `index_file` is the
/// only way, and it is what guarantees the offsets are the *first* ones.
pub struct OldFileIndex<'a> {
    /// The first chunk of each identity, in manifest order.
    sources: FileIndex<'a>,
    /// `Σ compressed_size` over the old file's chunks.
    compressed_bytes: u64,
}

/// `(key) -> [offset]` for one file's chunks, and its compressed byte total.
///
/// The offset kept for an identity is the **first** one, because that is the
/// source the repair would copy from — the same rule `girpr` applies in
/// `repair::reuse::sources_for`, and the same rule the patchmap's
/// `source_range` records. Keeping the *earliest* offset instead would agree
/// with it only because the manifests' chunks are in ascending offset order,
/// which is a property of the data rather than of the rule.
fn index_file(e: &SophonChunkFile) -> OldFileIndex<'_> {
    let mut sources: FileIndex<'_> = HashMap::with_capacity(e.chunks.len());
    let mut compressed_bytes = 0_u64;
    for c in &e.chunks {
        sources.entry(c.identity()).or_insert(c.offset);
        // A total, so saturation is the meaning-preserving choice: a hostile
        // `compressed_size` must not abort a diff that is only measuring it.
        compressed_bytes = compressed_bytes.saturating_add(nonneg(c.compressed_size));
    }
    OldFileIndex {
        sources,
        compressed_bytes,
    }
}

/// `Σ compressed_size` over a path's chunks: the bytes a fetch must download.
///
/// Saturating, with a negative declared size treated as zero — the same
/// convention `index_file` and `score` use for their byte totals, so a hostile
/// `compressed_size` cannot abort a diff that is only measuring it. An empty
/// chunk list sums to zero: a file with no chunks downloads nothing.
fn download_bytes(chunks: &[SophonChunk]) -> u64 {
    saturating_nonneg_sum(chunks.iter().map(|c| c.compressed_size))
}

/// Old manifest-wide set of MD5s that appear anywhere.
///
/// A `HashSet`, not a `HashMap<&str, HashSet<&str>>`. The map's values were
/// built for 113 610 old chunks and then never read — the one consumer asks
/// `contains_key`, so every one of those inner sets was allocated to be
/// discarded.
fn build_md5_path_index(entries: &[SophonChunkFile]) -> HashSet<&str> {
    let mut m: HashSet<&str> = HashSet::with_capacity(entries.len());
    for e in entries {
        for c in &e.chunks {
            m.insert(c.uncompressed_md5.as_str());
        }
    }
    m
}

/// Score one common path (`docs/gircap/spec.md`, Scoring).
///
/// **"Moved" is one fact, and this is where it is decided.** A chunk is moved
/// when the *source* it would be copied from does not sit at its destination —
/// and the source is the **first** old chunk with that identity, which is what
/// `girpr` reads (`repair::reuse::sources_for`) and what this crate's own
/// patch flow records (`assemble::patch_flow`). Counting "the new offset
/// is not among *any* of the old file's offsets for that identity" as moved
/// disagrees with the patchmap's own `source_range` whenever an identity
/// more than once in the old file — and a class is a statement about the
/// content, so the two have to be the same statement.
pub fn score(
    new: &SophonChunkFile,
    old: &SophonChunkFile,
    old_index: &OldFileIndex<'_>,
) -> PathScore {
    let mut reused = 0_u64;
    let mut moved = 0_u64;
    let mut moved_later = 0_u64;
    let mut moved_earlier = 0_u64;
    let mut old_max_end = 0_u64;
    let mut patch_bytes = 0_u64;
    let mut new_bytes = 0_u64;
    for c in &new.chunks {
        new_bytes = new_bytes.saturating_add(nonneg(c.compressed_size));
        match old_index.sources.get(&c.identity()) {
            Some(&src) => {
                reused += 1;
                // The source's end: the input to the trim test. Only the
                // *sources* count, because only a source the trim would delete
                // is a source that is gone.
                let end = saturating_nonneg_sum([src, c.uncompressed_size]);
                if end > old_max_end {
                    old_max_end = end;
                }
                if src != c.offset {
                    moved += 1;
                    if src > c.offset {
                        // The bytes move earlier: the source is after the
                        // destination, and the ascending order keeps it alive.
                        moved_earlier += 1;
                    } else {
                        // The bytes move later: the descending order keeps it.
                        moved_later += 1;
                    }
                }
            }
            None => patch_bytes = patch_bytes.saturating_add(nonneg(c.compressed_size)),
        }
    }
    // Taken from the index build rather than walked again. `old` is still named
    // for the fields below.
    let old_bytes = old_index.compressed_bytes;
    PathScore {
        path: new.file.clone(),
        old_size: old.size,
        new_size: new.size,
        nchunks: new.chunks.len() as u64,
        reused,
        moved,
        moved_later,
        moved_earlier,
        old_max_end,
        same_md5: old.md5 == new.md5,
        old_bytes,
        new_bytes,
        patch_bytes,
        total_cost: old_bytes.saturating_add(new_bytes),
    }
}

/// Score one old/new entry pair, without a whole manifest.
///
/// The public face of [`score`]: it builds the old file's index and scores the
/// new entry against it. [`diff_field`] uses the index it already has; a caller
/// that holds only two entries — the patchmap's own consistency check, or a
/// test — needs this.
pub fn score_pair(old: &SophonChunkFile, new: &SophonChunkFile) -> PathScore {
    score(new, old, &index_file(old))
}

/// Measure what same-file-only reuse forgoes.
///
/// `old_by_path` is borrowed rather than rebuilt. Constructing the same
/// `HashMap<&str, FileIndex>` — 113 610 inserts — from the same inputs, in the
/// same call, a few lines after `diff_field` had already built it is about 40% of
/// this module's runtime, spent twice.
fn reuse_pool<'a>(
    new: &CapturedManifest,
    old_by_path: &HashMap<&'a str, (&'a SophonChunkFile, OldFileIndex<'a>)>,
    old_md5_paths: &HashSet<&'a str>,
) -> ReusePool {
    let mut pool = ReusePool {
        new_chunks_total: 0,
        new_chunks_md5_present_in_old_manifest: 0,
        cross_file_only_chunks: 0,
        files_with_a_cross_file_only_chunk: 0,
        cross_file_only_bytes_forgone: 0,
        note: ReusePool::NOTE,
    };

    for e in &new.entries {
        let file_index = old_by_path.get(e.file.as_str()).map(|(_, idx)| idx);
        let mut file_has_cross = false;
        for c in &e.chunks {
            pool.new_chunks_total += 1;
            let in_manifest = old_md5_paths.contains(c.uncompressed_md5.as_str());
            if in_manifest {
                pool.new_chunks_md5_present_in_old_manifest += 1;
            }
            // Reachable from this same file?
            let in_same_file =
                file_index.is_some_and(|idx| idx.sources.contains_key(&c.identity()));
            if in_manifest && !in_same_file {
                pool.cross_file_only_chunks += 1;
                pool.cross_file_only_bytes_forgone = pool
                    .cross_file_only_bytes_forgone
                    .saturating_add(nonneg(c.compressed_size));
                file_has_cross = true;
            }
        }
        if file_has_cross {
            pool.files_with_a_cross_file_only_chunk += 1;
        }
    }
    pool
}

/// Aggregate several field diffs into `diff/paths.diff.json`.
pub fn aggregate(old_tag: &str, new_tag: &str, fields: &[FieldDiff]) -> PathDiff {
    let mut counts = Counts::default();
    let mut byte_counts = ByteCounts::default();
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut by_field = BTreeMap::new();

    for f in fields {
        for row in &f.rows {
            // Folders are already tallied by state below (an added folder is an
            // `added` row, a common one part of `common`), but the published
            // `folders` count must say how many folder entries the diff carries.
            // Count the row here rather than adding a field to `FieldCounts`,
            // which would change the shape of `by_field` in the document.
            if row.is_folder {
                counts.folders += 1;
            }
            match row.state {
                State::Added => {
                    counts.added += 1;
                    byte_counts.added = byte_counts.added.saturating_add(nonneg(row.size));
                    added.push(format!("{}:{}", f.field, row.path));
                }
                State::Removed => {
                    counts.removed += 1;
                    byte_counts.removed = byte_counts.removed.saturating_add(nonneg(row.size));
                    removed.push(format!("{}:{}", f.field, row.path));
                }
                State::Identical | State::Changed => {}
            }
        }
        counts.common += f.counts.common;
        counts.identical += f.counts.identical;
        counts.changed += f.counts.changed();
        byte_counts.patch = f.scores.iter().fold(byte_counts.patch, |total, s| {
            total.saturating_add(s.patch_bytes)
        });
        by_field.insert(
            f.field.clone(),
            FieldCounts {
                common: f.counts.common,
                identical: f.counts.identical,
                added: f.counts.added,
                removed: f.counts.removed,
            },
        );
    }
    added.sort();
    removed.sort();

    PathDiff {
        schema_version: crate::SCHEMA_VERSION,
        old_tag: old_tag.to_string(),
        new_tag: new_tag.to_string(),
        fields: fields.iter().map(|f| f.field.clone()).collect(),
        counts,
        byte_counts,
        added,
        removed,
        by_field,
        new_chunks_reusable_at_all: fields.iter().fold(0_u64, |total, f| {
            total.saturating_add(f.pool.new_chunks_md5_present_in_old_manifest)
        }),
    }
}

/// One row of `diff/paths.tsv`, serialised in this field order.
#[derive(Debug, Serialize)]
struct DiffRow<'a> {
    field: &'a str,
    path: &'a str,
    state: &'static str,
    // One-sided rows have no measured sizes; `csv` writes `None` as an empty
    // field, matching the old `\t\t` pair, while the other numbers stay 0.
    old_size: Option<i64>,
    new_size: Option<i64>,
    reused: u64,
    moved: u64,
    patch_bytes: u64,
    total_cost: u64,
}

/// `diff/paths.tsv` — the flat per-path form, sorted by path.
///
/// One row per path in either manifest: `field`, `path`, `state`, `old_size`,
/// `new_size`, `reused`, `moved`, `patch_bytes`, `total_cost`. Plain text
/// always, header line, LF endings — this is the file a reader greps.
/// The two `paths.tsv` writers are **not** duplicates, despite the name.
///
/// This one is `diff/paths.tsv` — `field path state old_size … total_cost`,
/// one row per common and one-sided path across every scored field.
/// [`crate::manifest::dump::paths_tsv`] is the per-manifest sidecar,
/// `path size md5 nchunks is_folder`, one row per manifest entry. Same format,
/// different documents; a reader greps them for different things and merging
/// them would lose a column.
///
/// Both now go through `csv` with a tab delimiter, so a path containing a tab
/// is quoted and stays one field. Real manifests carry none, so shipped bytes
/// are unchanged.
pub fn write_paths_tsv<W: std::io::Write>(sink: W, diffs: &[FieldDiff]) -> std::io::Result<()> {
    const HEADER: [&str; 9] = [
        "field",
        "path",
        "state",
        "old_size",
        "new_size",
        "reused",
        "moved",
        "patch_bytes",
        "total_cost",
    ];
    let row_count: usize = diffs.iter().map(|f| f.rows.len()).sum();
    let mut w = csv::WriterBuilder::new()
        .delimiter(b'\t')
        .has_headers(true)
        // Pin LF explicitly: this is the file a reader greps, on every platform.
        .terminator(csv::Terminator::Any(b'\n'))
        .from_writer(sink);
    if row_count == 0 {
        // `serialize` writes headers only on the first row; an empty diff must
        // still publish its pinned header.
        w.write_record(HEADER)
            .map_err(|e| std::io::Error::other(format!("write diff sidecar header: {e}")))?;
    }
    for f in diffs {
        for row in &f.rows {
            let (old_size, new_size, reused, moved, patch_bytes, total_cost) = match &row.score {
                Some(sc) => (
                    Some(sc.old_size),
                    Some(sc.new_size),
                    sc.reused,
                    sc.moved,
                    sc.patch_bytes,
                    sc.total_cost,
                ),
                None => (None, None, 0, 0, 0, 0),
            };
            w.serialize(DiffRow {
                field: f.field.as_str(),
                path: row.path.as_str(),
                state: row.state.as_str(),
                old_size,
                new_size,
                reused,
                moved,
                patch_bytes,
                total_cost,
            })
            .map_err(|e| std::io::Error::other(format!("serialise diff sidecar row: {e}")))?;
        }
    }
    w.flush()
}

/// The buffered form of [`write_paths_tsv`], kept for callers that need the
/// body as a string (tests, and the byte-contract assertions).
pub fn paths_tsv(diffs: &[FieldDiff]) -> String {
    let mut bytes = Vec::new();
    write_paths_tsv(&mut bytes, diffs).expect("writing a diff sidecar into a Vec cannot fail");
    String::from_utf8(bytes).expect("csv writes UTF-8")
}

/// The cheapest scores, already ordered for the Scoring section's tie-break in `docs/gircap/spec.md`.
///
/// Order: `total_cost`, then the field — `game` **before** the audio fields —
/// then `moved` desc, then `reused` desc, then `path` asc. Fully deterministic:
/// re-running on the same pair and the same `--audio` picks the same files.
///
/// The field term is deliberately *not* plain ascending. `en-us` sorts before
/// `game` alphabetically, so "field asc" alone would put a voice pack ahead of a
/// game file on a cost tie — the opposite of what the Scoring section in `docs/gircap/spec.md` asks for, and wrong for a
/// fixture whose `game/` is meant to be a game install. `game` is therefore
/// ranked ahead explicitly and the name is only a tie-break within a rank, which
/// keeps the order total and reproducible.
fn cmp_by_cost(a: (&str, &PathScore), b: (&str, &PathScore)) -> std::cmp::Ordering {
    a.1.total_cost
        .cmp(&b.1.total_cost)
        .then_with(|| field_rank(a.0).cmp(&field_rank(b.0)))
        .then_with(|| b.1.moved.cmp(&a.1.moved))
        .then_with(|| b.1.reused.cmp(&a.1.reused))
        .then_with(|| a.1.path.cmp(&b.1.path))
}

/// [`by_cost`] as borrowed references, for the streaming sidecar writer.
///
/// One comparator backs both forms, so a tie-break changed for one cannot
/// silently reorder the other. This form borrows the field name and score from
/// the diff instead of cloning them per row.
pub fn by_cost_borrowed(diffs: &[FieldDiff]) -> Vec<(&str, &PathScore)> {
    let mut out: Vec<(&str, &PathScore)> = diffs
        .iter()
        .flat_map(|f| f.scores.iter().map(|s| (f.field.as_str(), s)))
        .collect();
    out.sort_by(|a, b| cmp_by_cost(*a, *b));
    out
}

pub fn by_cost(diffs: &[FieldDiff]) -> Vec<(String, PathScore)> {
    by_cost_borrowed(diffs)
        .into_iter()
        .map(|(field, score)| (field.to_string(), score.clone()))
        .collect()
}

/// `game` first, then the audio fields alphabetically.
pub fn field_rank(field: &str) -> (u8, &str) {
    (u8::from(field != GAME_FIELD), field)
}

/// The one `matching_field` that is the game itself rather than a voice pack.
pub const GAME_FIELD: &str = "game";

/// Diff every field's manifest pair, and report each one.
///
/// **Pairs are split through [`super::fetch::pair_sides`], not indexed.** The
/// loop this replaces was `diff_field(&pair[0], &pair[1])` — a bare index that
/// panics on a short pair, next to a comment explaining that position 0 is the
/// old build. The check now lives with the contract that gives the position its
/// meaning, and every call site gets it.
///
/// The narration travels with the computation for the same reason it did in
/// `select::decide`: the counts in the log and the counts in `FieldDiff` are one
/// fact, and a reader who finds one should not have to go looking for the other.
pub fn diff_all(
    fields: &[String],
    manifests: &[Vec<CapturedManifest>],
) -> Result<Vec<FieldDiff>, crate::failure::Failure> {
    use crate::failure::assertion;
    use crate::http::ApiError;

    let mut diffs = Vec::with_capacity(fields.len());
    for (field, pair) in fields.iter().zip(manifests) {
        let (old, new) = super::fetch::pair_sides(pair, field)?;
        let fd = diff_field(old, new)
            .map_err(|m| assertion("diff the manifests", &ApiError::shape(field, m)))?;
        tracing::info!(
            field = %fd.field,
            common = fd.counts.common,
            identical = fd.counts.identical,
            changed = fd.counts.changed(),
            added = fd.counts.added,
            removed = fd.counts.removed,
            pool_chunks = fd.pool.new_chunks_total,
            pool_md5_hits = fd.pool.new_chunks_md5_present_in_old_manifest,
            cross_file_only = fd.pool.cross_file_only_chunks,
            cross_file_bytes = fd.pool.cross_file_only_bytes_forgone,
            "diff computed"
        );
        diffs.push(fd);
    }
    Ok(diffs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::proto::{SophonChunk, SophonChunkFileExt};

    fn something_changed(c: &Counts) -> bool {
        c.added > 0 || c.removed > 0 || c.changed > 0
    }

    fn chunk(id: &str, md5: &str, offset: i64, usize_: i64, csize: i64) -> SophonChunk {
        SophonChunk {
            id: format!("{id}_{md5}"),
            uncompressed_md5: md5.to_string(),
            offset,
            compressed_size: csize,
            uncompressed_size: usize_,
            unknown_field6: 1,
            compressed_md5: format!("c{id}"),
        }
    }

    fn file(path: &str, md5: &str, chunks: Vec<SophonChunk>) -> SophonChunkFile {
        let size = chunks.iter().map(|c| c.uncompressed_size).sum();
        SophonChunkFile {
            file: path.into(),
            chunks,
            is_folder: false,
            size,
            md5: md5.into(),
        }
    }

    fn manifest(tag: &str, entries: Vec<SophonChunkFile>) -> CapturedManifest {
        let mut c = CapturedManifest {
            tag: tag.into(),
            build_id: "b".into(),
            matching_field: "game".into(),
            seq: 1,
            raw: vec![1],
            entries,
            meta: crate::manifest::ManifestMeta {
                schema_version: 1,
                tag: tag.into(),
                build_id: "b".into(),
                matching_field: "game".into(),
                category_id: "10016".into(),
                category_name: "g".into(),
                manifest: crate::manifest::DeclaredManifest {
                    id: "manifest_x_deadbeef".into(),
                    checksum: "deadbeef".into(),
                    compressed_size: "1".into(),
                    uncompressed_size: "2".into(),
                },
                declared: Default::default(),
                id_parts: crate::manifest::IdParts {
                    prefix_16hex: "manifest_x".into(),
                    prefix_semantics: "opaque",
                    suffix_32hex: "deadbeef".into(),
                    suffix_equals_checksum: true,
                },
                stored: crate::manifest::Stored {
                    path: String::new(),
                    bytes: 1,
                    container: "zstd",
                    md5_compressed: String::new(),
                    sha256_compressed: String::new(),
                    md5_decompressed: String::new(),
                    bytes_decompressed: 2,
                    encoding: crate::hash::Encoding::Identity,
                },
                verified: crate::manifest::Verified {
                    decompressed_md5_matches_checksum: true,
                    checksum_matches_id_suffix: true,
                    id_prefix_verified: false,
                },
                decoded: Default::default(),
                full_decode_written: true,
            },
        };
        c.meta.decoded = crate::manifest::decode_counts(&c.entries);
        c
    }

    fn three_state_pair() -> FieldDiff {
        // common+identical, common+changed with a moved chunk, added, removed.
        let old = manifest(
            "7.0.0",
            vec![
                file("same", "md5-same", vec![chunk("a", "aa", 0, 10, 5)]),
                file(
                    "moved",
                    "md5-old",
                    vec![chunk("b", "bb", 0, 10, 5), chunk("c", "cc", 10, 10, 5)],
                ),
                file("gone", "md5-gone", vec![chunk("d", "dd", 0, 10, 5)]),
            ],
        );
        let new = manifest(
            "7.1.0",
            vec![
                file("same", "md5-same", vec![chunk("a", "aa", 0, 10, 5)]),
                file(
                    "moved",
                    "md5-new",
                    // `bb` is present in the old file but at a different offset.
                    vec![chunk("b", "bb", 20, 10, 5), chunk("e", "ee", 10, 10, 7)],
                ),
                file("fresh", "md5-fresh", vec![chunk("f", "ff", 0, 10, 9)]),
            ],
        );
        diff_field(&old, &new).expect("same field")
    }

    #[test]
    fn the_four_states_are_counted_and_assigned() {
        let d = three_state_pair();
        assert_eq!(d.counts.common, 2);
        assert_eq!(d.counts.identical, 1);
        assert_eq!(d.counts.changed(), 1);
        assert_eq!(d.counts.added, 1);
        assert_eq!(d.counts.removed, 1);

        let by_path: Vec<(&str, State)> =
            d.rows.iter().map(|r| (r.path.as_str(), r.state)).collect();
        assert_eq!(
            by_path,
            vec![
                ("fresh", State::Added),
                ("gone", State::Removed),
                ("moved", State::Changed),
                ("same", State::Identical)
            ]
        );
    }

    /// An added path carries the compressed bytes a fetch downloads, not the
    /// declared uncompressed size. The candidate is charged the download bytes.
    #[test]
    fn an_added_row_carries_its_compressed_download_size() {
        let old = manifest("7.0.0", vec![]);
        let new = manifest(
            "7.1.0",
            vec![file(
                "fresh",
                "md5-fresh",
                vec![chunk("a", "aa", 0, 700, 60), chunk("b", "bb", 700, 300, 40)],
            )],
        );
        let d = diff_field(&old, &new).unwrap();
        let row = d.rows.iter().find(|r| r.path == "fresh").unwrap();
        assert_eq!(row.size, 1_000, "the declared, uncompressed size");
        assert_eq!(row.download_bytes, Some(100), "60 + 40 compressed bytes");

        let pool = crate::select::candidates(std::slice::from_ref(&d));
        let c = pool.iter().find(|c| c.candidate.path == "fresh").unwrap();
        assert_eq!(c.budget_cost(), 100);
    }

    /// The download sum uses the saturating, `max(0)` convention of the other
    /// byte totals: a negative `compressed_size` contributes nothing, and a
    /// file with no chunks downloads nothing.
    #[test]
    fn an_added_download_size_saturates_negatives_and_empty_files_to_zero() {
        let old = manifest("7.0.0", vec![]);
        let new = manifest(
            "7.1.0",
            vec![
                file(
                    "mixed",
                    "md5-mixed",
                    vec![chunk("a", "aa", 0, 10, -5), chunk("b", "bb", 10, 10, 30)],
                ),
                file("empty", "md5-empty", vec![]),
            ],
        );
        let d = diff_field(&old, &new).unwrap();
        let by_path: BTreeMap<&str, &PathRow> =
            d.rows.iter().map(|r| (r.path.as_str(), r)).collect();
        assert_eq!(by_path["mixed"].download_bytes, Some(30));
        assert_eq!(by_path["empty"].download_bytes, Some(0));

        let pool = crate::select::candidates(std::slice::from_ref(&d));
        let cost = |path: &str| {
            pool.iter()
                .find(|c| c.candidate.path == path)
                .unwrap()
                .budget_cost()
        };
        assert_eq!(cost("mixed"), 30);
        assert_eq!(cost("empty"), 0, "a zero-chunk added file costs nothing");
    }

    /// Fixture shape: one common file whose whole-file md5 differs between the
    /// two tags, plus one folder entry that exists only in the new tag.
    /// The folder stays an `added` diff row so the counts remain truthful, but
    /// it is flagged as a folder and `candidates` must not turn it into a file
    /// capture.
    #[test]
    fn a_folder_entry_is_an_added_diff_row_but_not_a_candidate() {
        let folder = SophonChunkFile {
            file: "f/newdir".into(),
            chunks: vec![],
            is_folder: true,
            size: 0,
            md5: "md5-dir".into(),
        };
        let old = manifest(
            "7.0.0",
            vec![file("data", "md5-old", vec![chunk("a", "aa", 0, 10, 5)])],
        );
        let new = manifest(
            "7.1.0",
            vec![
                file("data", "md5-new", vec![chunk("a", "aa", 0, 10, 5)]),
                folder,
            ],
        );

        let d = diff_field(&old, &new).expect("same field");

        // The non-folder change is a normal `changed` row with a score.
        let changed = d
            .rows
            .iter()
            .find(|r| r.path == "data")
            .expect("the changed row");
        assert_eq!(changed.state, State::Changed);
        assert!(changed.score.is_some());
        assert!(!changed.is_folder);

        // The folder stays an `added` row, counted as an added entry, but it is
        // flagged as a folder rather than scored like a file.
        let folder_row = d
            .rows
            .iter()
            .find(|r| r.path == "f/newdir")
            .expect("the folder row");
        assert_eq!(folder_row.state, State::Added);
        assert_eq!(folder_row.size, 0);
        assert!(folder_row.score.is_none());
        assert!(folder_row.is_folder);
        assert_eq!(
            d.counts.added, 1,
            "the folder is counted as one added entry"
        );

        // Selection must not turn it into a file candidate.
        let pool = crate::select::candidates(std::slice::from_ref(&d));
        assert!(
            pool.iter().all(|c| c.candidate.path != "f/newdir"),
            "a folder must never become a SizedCandidate"
        );
        assert!(
            pool.iter().any(|c| c.candidate.path == "data"),
            "the real file is still a candidate"
        );
    }

    /// A folder keeps its row and its state in every position — common, added,
    /// or removed — and is flagged as a folder, but never enters `scores`. The
    /// sidecar still lists it, so the diff stays truthful about the manifest.
    #[test]
    fn folder_entries_stay_in_rows_and_never_enter_scores() {
        let folder = |path: &str, md5: &str| SophonChunkFile {
            file: path.into(),
            chunks: vec![],
            is_folder: true,
            size: 0,
            md5: md5.into(),
        };
        let old = manifest(
            "7.0.0",
            vec![
                file("data", "md5-old", vec![chunk("a", "aa", 0, 10, 5)]),
                folder("d/common", "d1"),
                folder("d/gone", "d2"),
            ],
        );
        let new = manifest(
            "7.1.0",
            vec![
                file("data", "md5-new", vec![chunk("a", "aa", 0, 10, 5)]),
                folder("d/common", "d1"),
                folder("d/fresh", "d3"),
            ],
        );

        let d = diff_field(&old, &new).expect("same field");
        let by_path: BTreeMap<&str, &PathRow> =
            d.rows.iter().map(|r| (r.path.as_str(), r)).collect();

        assert_eq!(by_path["d/common"].state, State::Identical);
        assert!(by_path["d/common"].is_folder);
        assert!(by_path["d/common"].score.is_none());
        assert_eq!(by_path["d/fresh"].state, State::Added);
        assert!(by_path["d/fresh"].is_folder);
        assert_eq!(by_path["d/gone"].state, State::Removed);
        assert!(by_path["d/gone"].is_folder);

        // Counts are unchanged: folders count as entries, like any other path.
        assert_eq!(d.counts.common, 2, "data and the common folder");
        assert_eq!(d.counts.identical, 1, "the common folder's md5 agrees");
        assert_eq!(d.counts.added, 1, "the fresh folder");
        assert_eq!(d.counts.removed, 1, "the gone folder");

        // Only the real file is scored.
        assert_eq!(
            d.scores.iter().map(|s| s.path.as_str()).collect::<Vec<_>>(),
            vec!["data"]
        );

        // And the sidecar still shows every folder row.
        let tsv = paths_tsv(std::slice::from_ref(&d));
        for path in ["d/common", "d/fresh", "d/gone"] {
            assert!(
                tsv.lines().any(|l| l.split('\t').nth(1) == Some(path)),
                "{path} must stay in paths.tsv"
            );
        }
    }

    /// The published `folders` count is folded from the folder rows, so
    /// `paths.diff.json` reports it truthfully even though every folder is also
    /// tallied as added/common/removed. Counting rows here — rather than adding
    /// a field to `FieldCounts` — keeps the shape of `by_field` unchanged.
    #[test]
    fn aggregation_counts_folder_rows_separately_from_files() {
        let folder = |path: &str, md5: &str| SophonChunkFile {
            file: path.into(),
            chunks: vec![],
            is_folder: true,
            size: 0,
            md5: md5.into(),
        };
        let old = manifest(
            "7.0.0",
            vec![
                file("data", "md5-old", vec![chunk("a", "aa", 0, 10, 5)]),
                folder("d/common", "d1"),
                folder("d/gone", "d2"),
            ],
        );
        let new = manifest(
            "7.1.0",
            vec![
                file("data", "md5-new", vec![chunk("a", "aa", 0, 10, 5)]),
                folder("d/common", "d1"),
                folder("d/fresh", "d3"),
            ],
        );

        let d = diff_field(&old, &new).expect("same field");
        let agg = aggregate("7.0.0", "7.1.0", std::slice::from_ref(&d));
        assert_eq!(
            agg.counts.folders, 3,
            "the common, added and removed folder rows are all counted"
        );
        // Folders remain tallied by state too, so the two counts are independent.
        assert_eq!(agg.counts.common, 2, "data and the common folder");
        assert_eq!(agg.counts.added, 1, "the fresh folder");
        assert_eq!(agg.counts.removed, 1, "the gone folder");
    }

    /// A diff with no folder rows publishes a zero `folders` count.
    #[test]
    fn aggregation_reports_zero_folders_when_there_are_none() {
        let d = three_state_pair();
        let agg = aggregate("7.0.0", "7.1.0", std::slice::from_ref(&d));
        assert_eq!(agg.counts.folders, 0);
    }

    /// the Scoring section's formulas in `docs/gircap/spec.md`, computed by hand on the fixture above.
    #[test]
    fn reuse_moved_and_the_two_byte_totals_follow_scoring() {
        let d = three_state_pair();
        let moved = d.scores.iter().find(|s| s.path == "moved").unwrap();
        assert_eq!(moved.nchunks, 2);
        assert_eq!(moved.reused, 1, "bb exists in this same old file");
        assert_eq!(moved.moved, 1, "but at offset 20 there, and 0 here");
        assert_eq!(moved.old_bytes, 10, "two old chunks of 5");
        assert_eq!(moved.new_bytes, 12, "5 + 7");
        assert_eq!(moved.patch_bytes, 7, "only ee is unfetchable");
        assert_eq!(
            moved.total_cost, 22,
            "old_bytes + new_bytes, not patch_bytes"
        );
        assert!(!moved.same_md5);

        let same = d.scores.iter().find(|s| s.path == "same").unwrap();
        assert_eq!(same.reused, 1);
        assert_eq!(same.moved, 0);
        assert_eq!(
            same.patch_bytes, 0,
            "nothing to fetch for an identical file"
        );
        assert!(same.same_md5);
    }

    /// `total_cost` is the ranking key and `patch_bytes` is not — that choice is
    /// what makes the artifact honest about what it costs to build.
    #[test]
    fn total_cost_is_old_plus_new_and_exceeds_the_patch_size() {
        let d = three_state_pair();
        for s in &d.scores {
            assert_eq!(s.total_cost, s.old_bytes + s.new_bytes);
            assert!(
                s.total_cost >= s.patch_bytes,
                "{}: cost must be at least the patch",
                s.path
            );
        }
        let m = d.scores.iter().find(|s| s.path == "moved").unwrap();
        assert!(m.total_cost > m.patch_bytes, "and here it really is");
    }

    /// Chunk identity is `(md5, size)`: a truncated chunk sharing an MD5 is not
    /// the same content and must not be reused.
    #[test]
    fn a_chunk_with_a_shared_md5_but_a_different_length_is_not_reusable() {
        let old = manifest(
            "7.0.0",
            vec![file("f", "o", vec![chunk("a", "shared", 0, 10, 5)])],
        );
        let new = manifest(
            "7.1.0",
            vec![file("f", "n", vec![chunk("a", "shared", 0, 7, 5)])],
        );
        let d = diff_field(&old, &new).unwrap();
        assert_eq!(d.scores[0].reused, 0);
        assert_eq!(d.scores[0].patch_bytes, 5);
    }

    /// A digest is an **identity, not a spelling**.
    ///
    /// `girpr` compares chunk identities case-insensitively
    /// (`repair::reuse::sources_for`), so a pair of manifests that spell one
    /// chunk's md5 `AABB` and `aabb` describes the same content to the tool.
    /// The crate has to agree: on the pair below the chunk is **reused**, not
    /// fetched, and the file's whole md5 matches, so the file is **identical**.
    ///
    /// The normalisation happens where the manifest enters the crate — see
    /// `proto::SophonChunk::normalise` — and the diff is where its effect is
    /// observable.
    #[test]
    fn a_digest_spelled_in_different_cases_is_the_same_identity() {
        let mut old = manifest(
            "7.0.0",
            vec![file("f", "aa11", vec![chunk("a", "aabb", 0, 10, 5)])],
        );
        let mut new = manifest(
            "7.1.0",
            vec![file("f", "AA11", vec![chunk("a", "AABB", 0, 10, 5)])],
        );
        for e in &mut old.entries {
            e.normalise();
        }
        for e in &mut new.entries {
            e.normalise();
        }
        let d = diff_field(&old, &new).unwrap();
        assert_eq!(
            d.scores[0].reused, 1,
            "the same content, whatever its spelling"
        );
        assert_eq!(d.scores[0].patch_bytes, 0, "so nothing has to be fetched");
        assert!(
            d.scores[0].same_md5,
            "and the whole file is the same content too"
        );
    }

    /// The Out of scope measurement in `docs/gircap/spec.md`: content reachable from *anywhere* in the old
    /// manifest, versus from this file only.
    ///
    /// The new file `hungry` has one chunk it already holds and one it could
    /// only get from `donor`. Both are md5-present in the old manifest; only one
    /// is unreachable under same-file-only reuse, and that one is the number
    /// the Out of scope section records.
    #[test]
    fn the_reuse_pool_separates_manifest_wide_from_same_file_reach() {
        let old = manifest(
            "7.0.0",
            vec![
                file("donor", "d", vec![chunk("x", "shared", 0, 10, 100)]),
                file("hungry", "h", vec![chunk("y", "own", 0, 10, 50)]),
            ],
        );
        let new = manifest(
            "7.1.0",
            vec![file(
                "hungry",
                "n",
                vec![
                    chunk("x", "shared", 0, 10, 777),
                    chunk("y", "own", 0, 10, 50),
                ],
            )],
        );
        let d = diff_field(&old, &new).unwrap();
        assert_eq!(d.pool.new_chunks_total, 2);
        assert_eq!(
            d.pool.new_chunks_md5_present_in_old_manifest, 2,
            "`shared` is in `donor` and `own` is in `hungry`; both are present \
             somewhere in the old manifest"
        );
        assert_eq!(
            d.pool.cross_file_only_chunks, 1,
            "only `shared` is unreachable from `hungry`'s own old entry"
        );
        assert_eq!(
            d.pool.cross_file_only_bytes_forgone, 777,
            "the compressed size a cross-file index would have saved"
        );
        assert_eq!(d.pool.files_with_a_cross_file_only_chunk, 1);
        assert!(d.pool.note.contains("deliberate simplification"));
    }

    /// A file with no old entry at all has nothing to reuse from, so *every*
    /// one of its chunks that exists anywhere is cross-file-only.
    #[test]
    fn a_new_file_counts_every_shared_chunk_as_cross_file_only() {
        let old = manifest(
            "7.0.0",
            vec![
                file("donor", "d", vec![chunk("x", "s1", 0, 10, 1)]),
                file("other", "o", vec![chunk("y", "s2", 0, 10, 1)]),
            ],
        );
        let new = manifest(
            "7.1.0",
            vec![file(
                "brand-new",
                "n",
                vec![chunk("a", "s1", 0, 10, 7), chunk("b", "s2", 10, 10, 3)],
            )],
        );
        let d = diff_field(&old, &new).unwrap();
        assert_eq!(d.pool.new_chunks_md5_present_in_old_manifest, 2);
        assert_eq!(d.pool.cross_file_only_chunks, 2);
        assert_eq!(d.pool.cross_file_only_bytes_forgone, 10);
        // And the path itself is `added`, so it would be a `missing local file`
        // candidate rather than a reuse one.
        assert_eq!(d.counts.added, 1);
        assert!(d.scores.is_empty(), "an added path is not scored");
    }

    #[test]
    fn a_chunk_in_its_own_old_file_is_never_counted_as_cross_file() {
        let old = manifest(
            "7.0.0",
            vec![file("f", "o", vec![chunk("a", "aa", 0, 10, 5)])],
        );
        let new = manifest(
            "7.1.0",
            vec![file("f", "n", vec![chunk("a", "aa", 0, 10, 5)])],
        );
        let d = diff_field(&old, &new).unwrap();
        assert_eq!(d.pool.cross_file_only_chunks, 0);
        assert_eq!(d.pool.cross_file_only_bytes_forgone, 0);
        assert_eq!(d.pool.files_with_a_cross_file_only_chunk, 0);
        assert_eq!(d.pool.new_chunks_md5_present_in_old_manifest, 1);
    }

    #[test]
    fn two_files_each_holding_one_cross_file_chunk_are_counted_separately() {
        let old = manifest(
            "7.0.0",
            vec![
                file("d1", "d", vec![chunk("x", "s1", 0, 10, 1)]),
                file("d2", "d", vec![chunk("y", "s2", 0, 10, 1)]),
            ],
        );
        let new = manifest(
            "7.1.0",
            vec![
                file("n1", "n", vec![chunk("a", "s1", 0, 10, 10)]),
                file("n2", "n", vec![chunk("b", "s2", 0, 10, 20)]),
            ],
        );
        let d = diff_field(&old, &new).unwrap();
        assert_eq!(d.pool.cross_file_only_chunks, 2);
        assert_eq!(d.pool.files_with_a_cross_file_only_chunk, 2);
        assert_eq!(d.pool.cross_file_only_bytes_forgone, 30);
    }

    /// A cross-field pair would produce a plausible-looking diff of two
    /// unrelated corpora, so it is refused rather than computed.
    #[test]
    fn diffing_different_matching_fields_is_refused() {
        let mut old = manifest("7.0.0", vec![]);
        old.matching_field = "game".into();
        let mut new = manifest("7.1.0", vec![]);
        new.matching_field = "ja-jp".into();
        let e = diff_field(&old, &new).unwrap_err().to_string();
        assert!(e.contains("game"), "{e}");
        assert!(e.contains("ja-jp"), "{e}");
    }

    #[test]
    fn two_empty_manifests_diff_to_nothing() {
        let d = diff_field(&manifest("7.0.0", vec![]), &manifest("7.1.0", vec![])).unwrap();
        assert_eq!(d.counts.common, 0);
        assert!(d.scores.is_empty() && d.rows.is_empty());
        assert_eq!(d.pool.new_chunks_total, 0);
        let agg = aggregate("7.0.0", "7.1.0", std::slice::from_ref(&d));
        assert!(!something_changed(&agg.counts));
    }

    // ------------------------------------------------------------- ordering

    /// the Scoring section's tie-break chain in `docs/gircap/spec.md`, asserted on inputs designed to collide at each
    /// step. Determinism is the property: the same pair must always admit the
    /// same files.
    #[test]
    fn cost_ordering_breaks_ties_by_field_then_moved_then_reused_then_path() {
        let mk = |field: &str, path: &str, cost: u64, moved: u64, reused: u64| FieldDiff {
            field: field.into(),
            counts: Default::default(),
            scores: vec![PathScore {
                path: path.into(),
                old_size: 0,
                new_size: 0,
                nchunks: 0,
                reused,
                moved,
                moved_later: 0,
                moved_earlier: moved,
                old_max_end: 0,
                same_md5: false,
                old_bytes: cost / 2,
                new_bytes: cost / 2,
                patch_bytes: 0,
                total_cost: cost,
            }],
            rows: vec![],
            pool: ReusePool::default(),
        };
        let diffs = vec![
            mk("en-us", "/zzz", 100, 0, 0),
            mk("game", "/bbb", 100, 0, 0),
            mk("game", "/aaa", 100, 0, 0),
            mk("game", "/ccc", 100, 1, 0),
            mk("game", "/ddd", 100, 0, 9),
            mk("game", "/eee", 99, 0, 0),
        ];
        let got: Vec<(String, String)> = by_cost(&diffs)
            .into_iter()
            .map(|(f, s)| (f, s.path))
            .collect();
        assert_eq!(
            got,
            vec![
                ("game".to_string(), "/eee".to_string()), // cost 99, cheapest
                ("game".to_string(), "/ccc".to_string()), // cost 100: moved desc
                ("game".to_string(), "/ddd".to_string()), // then reused desc
                ("game".to_string(), "/aaa".to_string()), // then path asc
                ("game".to_string(), "/bbb".to_string()),
                ("en-us".to_string(), "/zzz".to_string()), // `game` wins the field tie
            ]
        );
    }

    /// `en-us` sorts before `game` alphabetically, so a plain `field asc` would
    /// put a voice pack ahead of a game file on a cost tie — the opposite of the Scoring section in `docs/gircap/spec.md`.
    #[test]
    fn game_ranks_before_the_audio_fields_not_alphabetically() {
        assert!(field_rank(GAME_FIELD) < field_rank("en-us"));
        assert!(field_rank(GAME_FIELD) < field_rank("zh-cn"));
        assert!(
            field_rank("en-us") < field_rank("zh-cn"),
            "and then by name"
        );
        assert_eq!(field_rank("en-us"), (1, "en-us"));
    }

    #[test]
    fn the_streamed_diff_sidecar_matches_the_buffered_bytes() {
        let root = girpr_tempdir::TempDir::absent("gircap-diff", "sidecar-bytes");
        let diffs = [three_state_pair()];
        let (rel, len) =
            crate::emit::write_streamed(&root, "side.tsv", |w| write_paths_tsv(w, &diffs))
                .expect("streamed sidecar");
        let expected = paths_tsv(&diffs);
        assert_eq!(
            std::fs::read(root.join(rel)).expect("read back"),
            expected.as_bytes()
        );
        assert_eq!(len, expected.len() as u64);
    }

    #[test]
    fn ordering_is_stable_across_input_order() {
        let mk = |p: &str, c: u64| FieldDiff {
            field: "game".into(),
            counts: Default::default(),
            scores: vec![PathScore {
                path: p.into(),
                old_size: 0,
                new_size: 0,
                nchunks: 0,
                reused: 0,
                moved: 0,
                moved_later: 0,
                moved_earlier: 0,
                old_max_end: 0,
                same_md5: false,
                old_bytes: c,
                new_bytes: 0,
                patch_bytes: 0,
                total_cost: c,
            }],
            rows: vec![],
            pool: ReusePool::default(),
        };
        let a = vec![mk("/b", 10), mk("/a", 10), mk("/c", 5)];
        let b = vec![mk("/c", 5), mk("/a", 10), mk("/b", 10)];
        let pa: Vec<String> = by_cost(&a).into_iter().map(|(_, s)| s.path).collect();
        let pb: Vec<String> = by_cost(&b).into_iter().map(|(_, s)| s.path).collect();
        assert_eq!(pa, pb);
        assert_eq!(pa, vec!["/c", "/a", "/b"]);
    }

    // ------------------------------------------------------------ the tsv

    #[test]
    fn the_tsv_has_a_header_and_one_row_per_path_in_either_manifest() {
        let tsv = paths_tsv(&[three_state_pair()]);
        let lines: Vec<&str> = tsv.lines().collect();
        assert_eq!(
            lines[0],
            "field\tpath\tstate\told_size\tnew_size\treused\tmoved\tpatch_bytes\ttotal_cost"
        );
        assert_eq!(lines.len(), 5, "header plus four paths");
        assert!(!tsv.contains('\r'), "LF endings only");
        // Sorted by path, so two tags' sidecars diff as a diff.
        let paths: Vec<&str> = lines[1..]
            .iter()
            .map(|l| l.split('\t').nth(1).unwrap())
            .collect();
        assert_eq!(paths, vec!["fresh", "gone", "moved", "same"]);
        assert!(lines[1].contains("\tadded\t"), "{}", lines[1]);
        // A one-sided row has no score, and says so with empties rather than
        // zeros that would look like a measurement.
        assert_eq!(lines[1].split('\t').count(), 9);
    }

    #[test]
    fn the_tsv_carries_the_scored_numbers_for_a_common_path() {
        let tsv = paths_tsv(&[three_state_pair()]);
        let row = tsv
            .lines()
            .skip(1)
            .find(|l| l.split('\t').nth(1) == Some("moved"))
            .expect("the changed row is present");
        let f: Vec<&str> = row.split('\t').collect();
        assert_eq!(f[0], "game");
        assert_eq!(f[2], "changed");
        assert_eq!((f[5], f[6], f[7], f[8]), ("1", "1", "7", "22"));
    }

    /// A path containing a tab is quoted by `csv`, so it stays one field
    /// instead of splitting into extra columns on a reader's round-trip.
    #[test]
    fn a_tab_in_a_path_is_quoted_so_the_row_keeps_its_columns() {
        let mut d = three_state_pair();
        d.rows[0].path = "with\ttab".into();
        let tsv = paths_tsv(std::slice::from_ref(&d));
        let mut rdr = csv::ReaderBuilder::new()
            .delimiter(b'\t')
            .has_headers(true)
            .from_reader(tsv.as_bytes());
        let records = rdr
            .records()
            .collect::<Result<Vec<_>, _>>()
            .expect("every row keeps nine fields when the tab is quoted");
        assert_eq!(records.len(), 4);
        assert!(records.iter().all(|r| r.len() == 9));
        assert!(records.iter().any(|r| &r[1] == "with\ttab"));
    }

    // ---------------------------------------------------------- aggregation

    #[test]
    fn aggregation_sums_the_fields_and_prefixes_the_one_sided_paths() {
        let mut other = three_state_pair();
        other.field = "en-us".into();
        let diff = aggregate("7.0.0", "7.1.0", &[three_state_pair(), other]);
        assert_eq!(diff.fields, vec!["game", "en-us"]);
        assert_eq!(diff.counts.common, 4);
        assert_eq!(diff.counts.added, 2);
        assert_eq!(diff.counts.removed, 2);
        assert_eq!(diff.by_field.len(), 2);
        assert_eq!(diff.by_field["game"].common, 2);
        assert_eq!(diff.by_field["en-us"].added, 1);
        assert!(
            diff.added.iter().all(|s| s.contains(':')),
            "{:?}",
            diff.added
        );
        assert!(diff.added.contains(&"game:fresh".to_string()));
        assert!(diff.added.contains(&"en-us:fresh".to_string()));
        assert!(something_changed(&diff.counts));
    }

    #[test]
    fn identical_content_with_different_tags_changes_nothing() {
        let same = manifest(
            "7.1.0",
            vec![file("a", "m", vec![chunk("x", "xx", 0, 1, 1)])],
        );
        let d = diff_field(&same, &same).unwrap();
        let agg = aggregate("7.0.0", "7.1.0", &[d]);
        assert!(!something_changed(&agg.counts));
    }

    /// **K1.** Sizes in a manifest are untrusted totals. Two `i64::MAX` costs
    /// saturate a score's `u64` arithmetic instead of aborting in debug or
    /// wrapping to a small, plausible patch size in release.
    #[test]
    fn extreme_manifest_costs_saturate_in_a_score() {
        let old = file(
            "blk",
            "m-old",
            vec![
                chunk("a", "aa", 0, 10, i64::MAX),
                chunk("b", "bb", 10, 10, i64::MAX),
                chunk("c", "cc", 20, 10, i64::MAX),
            ],
        );
        let new = file("blk", "m-new", vec![chunk("z", "zz", 0, 10, i64::MAX)]);
        let s = score_pair(&old, &new);
        assert_eq!(s.patch_bytes, i64::MAX as u64);
        assert_eq!(
            s.old_bytes,
            u64::MAX,
            "the old file's three maxima saturate their total"
        );
        assert_eq!(
            s.total_cost,
            u64::MAX,
            "patch + an already-saturated old cost saturates"
        );
    }

    /// **K1.** The aggregate byte totals are sums over those same documents, so
    /// two maximum-size one-sided fields saturate rather than abort.
    #[test]
    fn extreme_one_sided_sizes_saturate_in_an_aggregate() {
        let big = |tag: &str, field: &str| {
            let mut m = manifest(
                tag,
                vec![file(
                    "fresh",
                    "m-fresh",
                    vec![chunk("x", "xx", 0, i64::MAX, 1)],
                )],
            );
            m.matching_field = field.into();
            m.meta.matching_field = field.into();
            m
        };
        let empty = |field: &str| {
            let mut m = manifest("7.0.0", Vec::new());
            m.matching_field = field.into();
            m.meta.matching_field = field.into();
            m
        };
        let mut game = diff_field(&empty("game"), &big("7.1.0", "game")).unwrap();
        game.field = "game".into();
        let mut audio = diff_field(&empty("en-us"), &big("7.1.0", "en-us")).unwrap();
        audio.field = "en-us".into();
        let mut zh = diff_field(&empty("zh-cn"), &big("7.1.0", "zh-cn")).unwrap();
        zh.field = "zh-cn".into();
        let d = aggregate("7.0.0", "7.1.0", &[game, audio, zh]);
        assert_eq!(
            d.byte_counts.added,
            u64::MAX,
            "three i64::MAX additions cannot be represented, so the total saturates"
        );
    }
}
