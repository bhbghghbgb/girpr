//! The index documents: `MANIFEST.json`, `checksums.json`, and the file digest.
//!
//! **M8.** The chunk index is the join between every `(tag, file, chunk)` triple
//! and the single blob that satisfies all of them, including which of the three
//! retention sets each role belongs to.
//!
//! ## Which list is complete
//!
//! `verify/checksums.json` is the complete list of what the artifact contains:
//! it is written last and covers every regular file under the root except itself.
//! `MANIFEST.json → files[]` cannot be, because `MANIFEST.json` cannot list
//! itself and cannot know the digest of a `README.md` or `checksums.json` that
//! has not been written yet — writing those first would mean they could not
//! render `MANIFEST.json`. So `files[]` covers everything written before it, and
//! a reader who wants "is anything missing?" reads `checksums.json`; a reader who
//! wants "what did this run produce?" reads `files[]`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::selfcheck;

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::hash;

/// Everything `build_manifest` needs, as one argument.
pub struct ManifestInput<'a> {
    /// When the run started, for `capture.captured_at`.
    pub started: chrono::DateTime<chrono::Utc>,
    /// The region.
    pub biz: &'a crate::biz::Biz,
    /// The bases actually used, which may be `--hyp-base` overrides.
    pub endpoints: &'a crate::biz::Endpoints<'a>,
    /// The resolved pair.
    pub versions: &'a crate::config::VersionPair,
    /// `main.diff_tags` as served.
    pub diff_tags: &'a [String],
    /// Audio codes written into the scan file.
    pub audio: &'a [String],
    /// The fields that were scored.
    pub fields: &'a [String],
    /// The `--gzip-threshold` this run used, recorded in `MANIFEST.json`.
    pub gzip_threshold: u64,
    /// The `--max-decompressed-bytes` this run used, recorded in `MANIFEST.json`.
    pub max_decompressed_bytes: u64,
    /// The diffs, in the same order as `fields`.
    pub diffs: &'a [crate::manifest::diff::FieldDiff],
    /// The selection.
    pub selection: &'a crate::select::Selection,
    /// The chunk index.
    pub index: &'a crate::blobs::ChunkIndex,
    /// Bytes the CDN sent.
    pub bytes_downloaded: u64,
    /// The command line, both the lossy rendering and the exact bytes.
    pub argv: &'a crate::cli::RecordedArgv,
    /// Whether the run finished.
    pub complete: bool,
}

/// Build `MANIFEST.json`.
///
/// Every field is something the run already knew; nothing here recomputes a
/// measurement, so the document cannot disagree with the tree it describes.
///
/// `files` is a separate argument rather than a field of [`ManifestInput`]
/// because it is the one input the caller cannot supply: it comes from the
/// close-out's full-tree digest pass, which has to run after every other
/// document exists. Both `files[]` and `totals.bytes_on_disk` are derived here,
/// so the returned document is whole and there is no second step that can be
/// skipped or reordered.
pub fn build_manifest(i: &ManifestInput<'_>, files: &[FileEntry]) -> Result<Manifest, String> {
    let id = girpr_time::compact_stamp(&i.started);
    let manifest_entries: BTreeMap<String, u64> = i
        .fields
        .iter()
        .zip(i.diffs)
        .map(|(f, d)| {
            // `common + added`: the paths that exist on the new side, which is
            // exactly the candidate set this field contributed. A `removed` path
            // is not a candidate — there is nothing to capture on the new side.
            (f.clone(), d.counts.common + d.counts.added)
        })
        .collect();
    // One map by `capture_id`, built once: the old `admitted.iter().find` was
    // O(admitted) for every matrix row. `or_insert` keeps the first admission
    // for an id, matching `find`'s first-match behavior if ids ever repeat.
    let mut by_capture_id: HashMap<&str, &crate::select::Admission> = HashMap::new();
    for a in &i.selection.admitted {
        by_capture_id.entry(a.capture_id.as_str()).or_insert(a);
    }
    let matrix: Vec<ManifestMatrixRow> = i
        .selection
        .matrix
        .iter()
        .map(|row| {
            let admission = row
                .capture_id
                .as_ref()
                .and_then(|cid| by_capture_id.get(cid.as_str()).copied());
            ManifestMatrixRow {
                class: row.class.id().to_string(),
                status: row.status.id().to_string(),
                capture_id: row.capture_id.clone(),
                path: row.path.clone(),
                matching_field: admission.map(|a| a.matching_field.clone()),
                covered_by: row.covered_by.clone(),
                also_satisfies: admission.filter(|a| !a.also_satisfies.is_empty()).map(|a| {
                    a.also_satisfies
                        .iter()
                        .map(|c| c.id().to_string())
                        .collect()
                }),
                reason: row.reason.clone(),
                candidates_considered: Some(row.candidates_considered),
            }
        })
        .collect();
    let totals_by_set: BTreeMap<String, u64> = i
        .index
        .sets
        .iter()
        .map(|(k, v)| (k.clone(), v.len() as u64))
        .collect();
    Ok(Manifest {
        schema_version: crate::SCHEMA_VERSION,
        tool: Tool {
            name: "gircap".to_string(),
            version: crate::VERSION.to_string(),
        },
        capture: Capture {
            id,
            captured_at: girpr_time::rfc3339_secs_z(&i.started),
            host_os: std::env::consts::OS.to_string(),
            tool_argv: i.argv.lossy.clone(),
            tool_argv_raw: i.argv.raw.clone(),
            complete: i.complete,
        },
        biz: Biz_ {
            id: i.biz.as_str().to_string(),
            launcher_id: i.biz.launcher_id.to_string(),
            game_id: i.biz.game_id.to_string(),
            channel: i.biz.channel.to_string(),
            sub_channel: i.biz.sub_channel.to_string(),
            cps: i.biz.cps.to_string(),
            hyp_base: i.endpoints.hyp.to_string(),
            sophon_base: i.endpoints.sophon.to_string(),
        },
        versions: Versions {
            new: Build {
                tag: i.versions.new.tag.clone(),
                build_id: i.versions.new.build_id.clone(),
                source: i.versions.new.source.clone(),
            },
            old: Build {
                tag: i.versions.old.tag.clone(),
                build_id: i.versions.old.build_id.clone(),
                source: i.versions.old.source.clone(),
            },
            diff_tags: i.diff_tags.to_vec(),
        },
        field: crate::manifest::MANIFEST_FIELD.to_string(),
        audio: i.audio.to_vec(),
        gzip_threshold: i.gzip_threshold,
        max_decompressed_bytes: i.max_decompressed_bytes,
        selection_pool: SelectionPool {
            fields: i.fields.to_vec(),
            manifest_entries,
            note: "--audio widens this pool; captures may come from any listed field".to_string(),
        },
        totals: Totals {
            files_captured: i.selection.admitted.len() as u64,
            chunks_blobs: i
                .index
                .blobs
                .iter()
                .filter(|b| b.props.stored_path.is_some())
                .count() as u64,
            bytes_downloaded: i.bytes_downloaded,
            bytes_on_disk: files.iter().map(|f| f.bytes).sum(),
        },
        matrix,
        files: files.to_vec(),
        totals_by_set,
    })
}

/// One file under the artifact root, as both index documents record it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]

pub struct FileEntry {
    /// Artifact-relative, `/`-separated.
    pub path: String,
    /// How many bytes.
    pub bytes: u64,
    /// Lowercase hex MD5, for a comparison with a manifest's whole-file digest.
    pub md5: String,
    /// Lowercase hex SHA-256, for a reader with only a stock tool.
    pub sha256: String,
    /// `identity` or `gzip`. Recorded rather than inferred from the name, so a
    /// reader never has to guess which digest covers which bytes.
    pub encoding: crate::hash::Encoding,
}

/// Digest one file, streaming so a 22 MB `.blk` does not have to be resident.
///
/// **A gzipped document is digested as the document, not as the file that happens
/// to hold it.** `Encoding::Gzip` says so in its own doc comment and
/// `encoding_of` exists precisely to decide this - so ignoring `encoding` here
/// meant `checksums.json` recorded the *compressed* digest while promising the
/// decompressed one, and `MANIFEST.json → files[]` did the same. A reader who
/// gunzipped the file and ran `md5sum` on the result got a different answer than
/// either document gave them.
///
/// Nothing in the suite caught it because A16 re-hashes with the same function
/// that wrote the digests, so both sides agreed on the wrong answer. The test
/// that catches it is in `tests/schema.rs`, and it is the reason that file reads
/// the bytes back off disk rather than trusting the document.
///
/// Both digests come from **one pass** — the alternative, hashing the file
/// twice, reads every blob twice, which on a 90 MB artifact is the difference
/// between a capture that feels instant and one that does not. The writer is
/// [`hash::DualDigest`] rather than a `Tee` defined here: one pass computes
/// both digests, so a 90 MB artifact is not hashed twice.
/// Read-buffer capacity for file digests.
///
/// Larger than the default `std::io::copy` buffer so a large blob needs fewer
/// reads, while the bytes fed to [`hash::DualDigest`] — and so the digests —
/// are unchanged. Applies to the reader only: `DualDigest` is the writer and
/// needs no buffer of its own.
const DIGEST_READ_CAPACITY: usize = 64 * 1024;

pub fn digest_file(path: &Path, encoding: crate::hash::Encoding) -> std::io::Result<FileEntry> {
    digest_file_with_ceiling(
        path,
        encoding,
        crate::config::DEFAULT_MAX_DECOMPRESSED_BYTES,
    )
}

/// [`digest_file`] with an explicit decompression ceiling.
///
/// The gzip arm is bounded by `ceiling` — the run's
/// `--max-decompressed-bytes`, or a bundle's recorded value when verifying —
/// exactly as every zstd decode already is. Without the bound, a hostile
/// `.gz` in a bundle being verified would make the re-hash walk expand it
/// without limit; the refusal is an `InvalidData` error, raised as soon as
/// the decompressed total passes the ceiling, and no digest is produced for
/// the file. The identity arm needs no ceiling: its bytes are the file's.
pub fn digest_file_with_ceiling(
    path: &Path,
    encoding: crate::hash::Encoding,
    ceiling: u64,
) -> std::io::Result<FileEntry> {
    let file = std::fs::File::open(path)?;
    let mut d = hash::DualDigest::new();
    match encoding {
        crate::hash::Encoding::Identity => {
            let mut reader = std::io::BufReader::with_capacity(DIGEST_READ_CAPACITY, file);
            std::io::copy(&mut reader, &mut d)?;
        }
        // Streamed rather than materialised, for the same reason as above: a
        // full manifest decode is several megabytes. The compressed bytes still
        // arrive through a 64 KiB read buffer; only the digest target is the
        // decoder's decompressed output. Bounded, because the file may come
        // from a bundle nobody in this process wrote.
        crate::hash::Encoding::Gzip => {
            let reader = std::io::BufReader::with_capacity(DIGEST_READ_CAPACITY, file);
            hash::copy_gunzip_capped(reader, &mut d, ceiling)?;
        }
    };
    let d = d.finish();
    Ok(FileEntry {
        path: String::new(),
        bytes: d.bytes,
        md5: d.md5,
        sha256: d.sha256,
        encoding,
    })
}

/// Test-only tally of directory traversals. `walk` is the single entry point
/// for every tree sweep this module makes, so counting there counts them all.
/// A test can reset it around an operation and assert how many sweeps that
/// operation needed.
#[cfg(test)]
pub(crate) mod walk_counter {
    use std::cell::Cell;

    // Per-thread: `cargo test` runs this crate's unit tests on several threads
    // in one process, and walks made by other tests must not inflate the count
    // the walk-count test takes around its own close-out.
    thread_local! {
        static WALKS: Cell<usize> = const { Cell::new(0) };
    }

    pub(crate) fn bump() {
        WALKS.with(|n| n.set(n.get() + 1));
    }

    /// Reset the tally and return what it was.
    pub(crate) fn take() -> usize {
        WALKS.with(|n| n.replace(0))
    }
}

/// Every regular file under `root`, recursively, as artifact-relative paths.
///
/// Sorted, because a list that depends on the filesystem's enumeration order
/// makes two identical artifacts produce different documents — and this tool's
/// whole claim is that the same world produces the same bundle. `WalkDir`'s
/// `sort_by_file_name` is a depth-first, per-directory sort, the same order the
/// hand-rolled stack produced, so the document bytes do not change.
///
/// **Every entry is checked against the canonical root before it is used.**
/// An entry reached through a link is resolved with `canonicalize`: a symlink
/// or junction that points back up the tree cannot loop the walk and one that
/// points outside cannot pull bytes from beyond the artifact into it. An entry
/// whose path contains no link is already canonical relative to the resolved
/// root, so it needs no resolution syscall. `WalkDir` follows links and
/// detects ancestor loops on its own; the canonical-path set additionally
/// dedupes a symlink to a sibling *directory* that a pure ancestor check would
/// walk twice (the same real tree reached under two names). Only directories
/// are deduplicated: a link to a file may sort before the real file, and
/// dropping the real path would make the recorded listing depend on
/// directory-sort order. The containment rule still applies to files: a file
/// whose canonical path is outside the root is not part of the artifact. Paths
/// in the result stay relative to the `root` argument and keep its spelling,
/// so a symlinked root (whose canonical form is its target) still yields an
/// ordinary artifact-relative listing.
pub fn walk(root: &Path) -> std::io::Result<Vec<PathBuf>> {
    #[cfg(test)]
    walk_counter::bump();
    // Resolve the root once. A root that cannot be resolved fails here, just
    // as it would fail at the first directory read. The canonical root is in
    // the visited set from the start so a link back to it is not walked again.
    let canonical_root = std::fs::canonicalize(root)?;
    let mut visited: HashSet<PathBuf> = HashSet::new();
    visited.insert(canonical_root.clone());
    let mut out = Vec::new();
    // Whether the ancestors of an entry include a link, indexed by depth. The
    // close-out walks this tree several times, and each walk used to call
    // `canonicalize` for every entry. Only an entry reached through a link can
    // resolve somewhere other than the canonical root joined with its
    // artifact-relative path, so that is the only case that needs the syscall.
    let mut under_link: Vec<bool> = Vec::new();

    let entries = WalkDir::new(root)
        .follow_links(true)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| {
            let depth = e.depth();
            if under_link.len() <= depth {
                under_link.resize(depth + 1, false);
            }
            let linked = e.path_is_symlink() || (depth > 0 && under_link[depth - 1]);
            under_link[depth] = linked;
            // The root defines the walk; it is not resolved as an entry.
            if depth == 0 {
                return true;
            }
            // `path_is_symlink()` is cheap and reports the link even though
            // `file_type()` follows it. A linked entry needs the real
            // resolution to answer "is this inside the artifact?" and to be
            // deduplicated; an unlinked one is already canonical relative to
            // the resolved root. An entry that cannot be resolved is a broken
            // link and contributes nothing.
            let canonical = if linked {
                let Some(c) = canonical_under_root(&canonical_root, e.path()) else {
                    return false;
                };
                c
            } else {
                canonical_root.join(e.path().strip_prefix(root).unwrap_or(e.path()))
            };
            // Only a directory can create a traversal cycle or be reached
            // twice under two names. Deduplicating files would drop the real
            // file when a link to it sorts first: files cannot loop a walk, so
            // both the link and the real path are listed.
            if e.file_type().is_dir() {
                visited.insert(canonical)
            } else {
                true
            }
        });

    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                // `WalkDir` reports a link to an ancestor as an error. The old
                // walk skipped such a link, so do the same rather than turning
                // a harmless cycle into a failed capture. A dangling link
                // resolves nowhere and is skipped for the same reason; any
                // other error is a real read failure and is propagated.
                if err.loop_ancestor().is_some() || is_broken_link(&err) {
                    continue;
                }
                let description = err.to_string();
                return Err(err
                    .into_io_error()
                    .unwrap_or_else(|| std::io::Error::other(description)));
            }
        };
        // Directories are yielded too; only regular files make the listing.
        // `WalkDir` builds each path by joining the root it was given, so
        // `strip_prefix` cannot fail here — but report an error rather than
        // panic if that ever stops being true.
        if entry.file_type().is_file() {
            let rel = entry.path().strip_prefix(root).map_err(|_| {
                std::io::Error::other(format!(
                    "{} is not under the artifact root {}",
                    entry.path().display(),
                    root.display()
                ))
            })?;
            out.push(rel.to_path_buf());
        }
    }
    Ok(out)
}

/// The relative paths one directory walk found, carried forward so a later pass
/// over an unchanged tree does not have to walk it again.
///
/// [`walk`] already yields artifact-relative paths in a deterministic order. The
/// close-out takes one listing after its documents land and uses it for the
/// first scan, A16's membership check and the published scan — three passes over
/// a tree nothing writes between. A pass that must notice files appearing
/// mid-run takes a fresh listing instead: that is [`Checksums::a16_scoped`],
/// whose fresh walk is the late-file contract and is deliberately not replaced
/// by a carried one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkedPaths(Vec<PathBuf>);

impl WalkedPaths {
    /// Take one listing of `root`. This is the traversal that gets carried.
    pub fn walk(root: &Path) -> std::io::Result<Self> {
        Ok(Self(walk(root)?))
    }

    /// The artifact-relative paths, in [`walk`]'s order.
    pub fn as_paths(&self) -> &[PathBuf] {
        &self.0
    }
}

/// Whether a `WalkDir` failure is a dangling symlink: its path still names a
/// link even though the target cannot be stat'ed. Those are skipped like any
/// other entry that resolves outside the artifact.
fn is_broken_link(err: &walkdir::Error) -> bool {
    err.path().is_some_and(|path| {
        std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
    })
}

/// The canonical form of `path`, but only when it resolves inside
/// `canonical_root`; `None` when it resolves outside the root or cannot be
/// resolved at all (a broken link). Comparing canonical paths is what makes a
/// symlinked root legitimate while a link that escapes it is rejected.
fn canonical_under_root(canonical_root: &Path, path: &Path) -> Option<PathBuf> {
    let canonical = std::fs::canonicalize(path).ok()?;
    canonical.starts_with(canonical_root).then_some(canonical)
}

/// The `/`-separated form of an artifact-relative path.
///
/// Always `/`, even on Windows, because these documents are read on other
/// machines and a reader that has to know the writer's separator cannot be
/// checked by anyone else.
pub fn rel(root: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    // One pre-sized String instead of a Vec<Cow> plus a join: the byte shape
    // is identical (each component rendered lossily, '/' only between
    // components) but there is no intermediate allocation per pass.
    let mut out = String::with_capacity(rel.as_os_str().len());
    for c in rel.components() {
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(&c.as_os_str().to_string_lossy());
    }
    out
}

/// The passing detail for a scoped pass, stating which files were re-hashed and
/// which digests were carried across. Kept as one function so the close-out can
/// write the row before the published document exists and the scoped check can
/// confirm the same words afterwards, without duplicating the claim in two
/// literals.
pub(crate) fn scoped_pass_detail(file_count: u64, rewritten: &[&str]) -> String {
    let mut names: Vec<&str> = rewritten.to_vec();
    names.sort_unstable();
    format!(
        "{file_count} files, every digest checked; re-hashed {} on disk, other digests carried from the first pass",
        names.join(", ")
    )
}

/// `verify/checksums.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Checksums {
    /// The artifact schema version.
    pub schema_version: u32,
    /// Which digest `sha256` is, stated so a reader need not assume.
    pub algorithm: String,
    /// Every file, sorted by path, excluding this document itself.
    pub entries: Vec<FileEntry>,
    /// How many.
    pub file_count: u64,
    /// `Σ bytes`.
    pub total_bytes: u64,
}

impl Checksums {
    /// Digest everything under `root`, except `checksums.json`.
    ///
    /// "Except itself" is not a convenience: a document that hashes itself has
    /// no fixed point, so the one file that cannot be in the list is the one that
    /// is the list.
    pub fn scan(root: &Path) -> std::io::Result<Checksums> {
        Checksums::scan_with_ceiling(root, crate::config::DEFAULT_MAX_DECOMPRESSED_BYTES)
    }

    /// [`Checksums::scan`] with an explicit decompression ceiling, for the
    /// gzip documents in the tree. See [`digest_file_with_ceiling`].
    pub fn scan_with_ceiling(root: &Path, ceiling: u64) -> std::io::Result<Checksums> {
        Checksums::scan_reusing_with_ceiling(root, &[], &[], ceiling)
    }

    /// Digest everything under `root`, except `checksums.json`, **reusing**
    /// `known`'s digests for the paths it already covers.
    ///
    /// This is how a capture close-out keeps to one full-tree hash pass: the
    /// scan for `MANIFEST.json` supplies `known`, and the later passes take one
    /// membership listing and reuse it — see [`WalkedPaths`] — reading and
    /// digesting a file only when it is not in `known`, or when it is named in
    /// `rewritten`. The independent full re-read in `a16` remains the proof that
    /// the carried digests were right.
    ///
    /// ## The contract, and why it is safe
    ///
    /// A digest is reused for a path `p` only when `p ∈ known`, `p ∉ rewritten`,
    /// and no `p` was written since `known` was taken. Every call site below
    /// meets that by construction: the writes between one call and the next are
    /// the ones it passes in `rewritten`.
    ///
    /// Nothing is assumed about files that *appear* — a path on disk that is not
    /// in `known` is simply digested, because the walk is what decides membership,
    /// not the caller's list. What the caller must get right is `rewritten`:
    /// **naming a file that changed but is not listed would produce a document
    /// that claims a digest for bytes that are no longer there.**
    ///
    /// `A16` is unaffected and remains the reason this is safe to do at all:
    /// [`Checksums::a16`] re-reads and re-digests every listed file from disk and
    /// compares, so a wrong reuse here is *caught* rather than published.
    pub fn scan_reusing(
        root: &Path,
        known: &[FileEntry],
        rewritten: &[&str],
    ) -> std::io::Result<Checksums> {
        Self::scan_reusing_with_ceiling(
            root,
            known,
            rewritten,
            crate::config::DEFAULT_MAX_DECOMPRESSED_BYTES,
        )
    }

    /// [`Checksums::scan_reusing`] with an explicit decompression ceiling.
    pub fn scan_reusing_with_ceiling(
        root: &Path,
        known: &[FileEntry],
        rewritten: &[&str],
        ceiling: u64,
    ) -> std::io::Result<Checksums> {
        let paths = walk(root)?;
        Self::scan_from_with_ceiling(root, known, rewritten, &paths, ceiling)
    }

    /// [`Checksums::scan_reusing`] over a listing the caller already took,
    /// with an explicit decompression ceiling.
    ///
    /// Membership comes from `paths`, so the tree is not walked again — but a
    /// digest that is not reused is still read and hashed from disk. The caller
    /// must pass a listing it knows describes the current tree; the close-out
    /// does, because nothing writes between taking the listing and these scans.
    /// The ceiling is explicit because every production caller has one (the
    /// run's, or a bundle's recorded value).
    pub(crate) fn scan_from_with_ceiling(
        root: &Path,
        known: &[FileEntry],
        rewritten: &[&str],
        paths: &[PathBuf],
        ceiling: u64,
    ) -> std::io::Result<Checksums> {
        const SELF: &str = "verify/checksums.json";
        let known: std::collections::BTreeMap<&str, &FileEntry> =
            known.iter().map(|e| (e.path.as_str(), e)).collect();
        let mut entries = Vec::new();
        for p in paths {
            let r = rel(root, p);
            if r == SELF {
                continue;
            }
            if !rewritten.contains(&r.as_str())
                && let Some(e) = known.get(r.as_str())
            {
                entries.push((*e).clone());
                continue;
            }
            let mut e = digest_file_with_ceiling(&root.join(p), encoding_of(&r), ceiling)?;
            e.path = r;
            entries.push(e);
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Checksums {
            schema_version: crate::SCHEMA_VERSION,
            algorithm: "sha256".to_string(),
            file_count: entries.len() as u64,
            total_bytes: entries.iter().map(|e| e.bytes).sum::<u64>(),
            entries,
        })
    }

    /// A16: every file under the root is listed, and re-hashing matches.
    ///
    /// Both halves, because a list that omits a file is a silent gap while a list
    /// whose digests are stale is a lie, and only checking one leaves the other.
    ///
    /// The first finding only. A capture wants one row and stops there;
    /// `verify` wants them all and calls [`Checksums::findings`] instead.
    ///
    /// **The passing detail names the file count and not the byte total**, and
    /// that is forced rather than chosen. This row is recorded *inside*
    /// `selfcheck.json`, which is one of the files `total_bytes` sums — so the
    /// last version of that number to be written is the one in `checksums.json`,
    /// and any total written here is by construction a total from an earlier,
    /// smaller tree. `file_count` is safe because no file appears or disappears
    /// between the two passes; a byte count is not. The total is one field read
    /// away in the document it describes.
    pub fn a16(&self, root: &Path) -> (bool, String) {
        self.a16_with_ceiling(root, crate::config::DEFAULT_MAX_DECOMPRESSED_BYTES)
    }

    /// [`Checksums::a16`] with an explicit decompression ceiling: a gzipped
    /// document expanding past it is a finding, not an unbounded decode.
    pub fn a16_with_ceiling(&self, root: &Path, ceiling: u64) -> (bool, String) {
        Self::a16_result(
            self.findings_up_to(root, 1, None, ceiling)
                .into_iter()
                .next(),
            self.file_count,
        )
    }

    /// [`Checksums::a16`] with membership taken from a listing the caller just
    /// made, instead of a fresh walk.
    ///
    /// Only the membership half is carried. Every listed file is still re-read
    /// and re-hashed from disk, so the digest proof is exactly the same and the
    /// detail is byte-identical to `a16`'s. The close-out uses this because it
    /// has just walked the tree for the first scan and nothing writes in between;
    /// a caller that needs to catch files appearing mid-run must use
    /// [`Checksums::a16_scoped`], which deliberately walks afresh.
    pub fn a16_with(&self, root: &Path, paths: &WalkedPaths) -> (bool, String) {
        self.a16_with_paths_with_ceiling(root, paths, crate::config::DEFAULT_MAX_DECOMPRESSED_BYTES)
    }

    /// [`Checksums::a16_with`] with an explicit decompression ceiling.
    pub fn a16_with_paths_with_ceiling(
        &self,
        root: &Path,
        paths: &WalkedPaths,
        ceiling: u64,
    ) -> (bool, String) {
        Self::a16_result(
            self.findings_up_to(root, 1, Some(paths.as_paths()), ceiling)
                .into_iter()
                .next(),
            self.file_count,
        )
    }

    /// The one A16 verdict, shared so the carried and fresh paths produce the
    /// same words.
    fn a16_result(first: Option<String>, file_count: u64) -> (bool, String) {
        match first {
            Some(f) => (false, f),
            None => (
                true,
                format!("{file_count} files, every digest re-hashed and matched"),
            ),
        }
    }

    /// A16 for the document a close-out actually publishes: membership plus a
    /// re-hash of the paths rewritten since the first pass.
    ///
    /// `close` makes two digest passes and publishes the second one. The first
    /// scan is kept in memory and checked by [`Checksums::a16`], which re-hashes
    /// every file; the published pass reuses its digests. Between the two scans
    /// nothing appears or vanishes, and only `rewritten` is re-hashed. So the
    /// exact check of the published document has two halves:
    ///
    /// - membership: walk the tree and compare the path set with `entries`,
    ///   excluding `checksums.json` itself, and check `file_count` and
    ///   `total_bytes` against the entries — the same check, from the same
    ///   helper, that [`Checksums::findings`] uses;
    /// - digests: re-read and re-hash only `rewritten`, comparing with their
    ///   entries. A rewritten path with no entry is a failure too.
    ///
    /// Every other entry was re-hashed by the first pass and not written since,
    /// so it is covered transitively rather than hashed again here. That is the
    /// cost saving this keeps. A caller that cannot assume a first pass —
    /// `verify`, on a bundle someone else may have edited — uses
    /// [`Checksums::a16`] instead.
    pub fn a16_scoped(&self, root: &Path, rewritten: &[&str]) -> (bool, String) {
        self.a16_scoped_with_ceiling(
            root,
            rewritten,
            crate::config::DEFAULT_MAX_DECOMPRESSED_BYTES,
        )
    }

    /// [`Checksums::a16_scoped`] with an explicit decompression ceiling.
    pub fn a16_scoped_with_ceiling(
        &self,
        root: &Path,
        rewritten: &[&str],
        ceiling: u64,
    ) -> (bool, String) {
        let (mut out, _) = self.membership_findings(root);
        for path in rewritten {
            match self.entries.iter().find(|e| e.path == *path) {
                None => out.push(format!("{path} was rewritten but is not in checksums.json")),
                Some(entry) => {
                    match digest_file_with_ceiling(&root.join(path), entry.encoding, ceiling) {
                        Ok(got)
                            if got.md5 == entry.md5
                                && got.sha256 == entry.sha256
                                && got.bytes == entry.bytes => {}
                        Ok(got) => out.push(format!(
                            "{path}: listed {} B md5 {}, on disk {} B md5 {}",
                            entry.bytes, entry.md5, got.bytes, got.md5
                        )),
                        Err(io) => out.push(format!("{path}: {io}")),
                    }
                }
            }
        }
        match out.into_iter().next() {
            Some(f) => (false, f),
            None => (true, scoped_pass_detail(self.file_count, rewritten)),
        }
    }

    /// Every A16 failure, in a stable order.
    ///
    /// Exhaustive on purpose. A capture reports only the first (through
    /// [`Checksums::a16`], which stops as soon as it has one); a *verifier* that
    /// reported only the first would send an operator round a 95-file bundle
    /// once per round trip, and the second finding is usually in the same
    /// directory as the first.
    pub fn findings(&self, root: &Path) -> Vec<String> {
        self.findings_with_ceiling(root, crate::config::DEFAULT_MAX_DECOMPRESSED_BYTES)
    }

    /// [`Checksums::findings`] with an explicit decompression ceiling: a
    /// gzipped entry expanding past it is a finding naming the refusal,
    /// rather than an unbounded decode-and-hash of a hostile file.
    pub fn findings_with_ceiling(&self, root: &Path, ceiling: u64) -> Vec<String> {
        self.findings_up_to(root, usize::MAX, None, ceiling)
    }

    /// The first `limit` A16 failures, in the same stable order as
    /// [`Checksums::findings`].
    ///
    /// Membership findings (extras, ghosts, count/total) are collected first and
    /// the per-entry re-hash loop stops as soon as `limit` is reached, so a
    /// caller wanting one finding — the capture path — does not re-hash the rest
    /// of the tree. Passing `usize::MAX` keeps the exhaustive behavior, and the
    /// order is unchanged: the first item here is the first item the full list
    /// would produce.
    ///
    /// `paths`, when given, supplies membership from a listing the caller just
    /// took; `None` walks. The re-hash half is identical either way — it always
    /// reads the files from disk.
    fn findings_up_to(
        &self,
        root: &Path,
        limit: usize,
        paths: Option<&[PathBuf]>,
        ceiling: u64,
    ) -> Vec<String> {
        let (mut out, on_disk) = match paths {
            Some(p) => self.membership_from(root, p),
            None => self.membership_findings(root),
        };
        if out.len() >= limit {
            out.truncate(limit);
            return out;
        }
        // Only re-hash a file that still exists: a ghost above already named it,
        // and digesting it would report the same problem a second way.
        for e in &self.entries {
            if out.len() >= limit {
                break;
            }
            if !on_disk.contains(&e.path) {
                continue;
            }
            match digest_file_with_ceiling(&root.join(&e.path), e.encoding, ceiling) {
                Ok(got) if got.md5 == e.md5 && got.sha256 == e.sha256 && got.bytes == e.bytes => {}
                Ok(got) => out.push(format!(
                    "{}: listed {} B md5 {}, on disk {} B md5 {}",
                    e.path, e.bytes, e.md5, got.bytes, got.md5
                )),
                Err(io) => out.push(format!("{}: {io}", e.path)),
            }
        }
        out
    }

    /// The membership and total half of [`Checksums::findings`], shared with
    /// [`Checksums::a16_scoped`] so the two cannot disagree about what "listed"
    /// means: the same exclusion, the same sorted walk, the same saturating
    /// total fold. Returns the paths found on disk so `findings` can re-hash
    /// them without a second walk.
    fn membership_findings(
        &self,
        root: &Path,
    ) -> (Vec<String>, std::collections::BTreeSet<String>) {
        let paths = match walk(root) {
            Ok(v) => v,
            Err(e) => {
                return (
                    vec![format!("walk {}: {e}", root.display())],
                    std::collections::BTreeSet::new(),
                );
            }
        };
        self.membership_from(root, &paths)
    }

    /// The membership half over a listing the caller already took.
    fn membership_from(
        &self,
        root: &Path,
        paths: &[PathBuf],
    ) -> (Vec<String>, std::collections::BTreeSet<String>) {
        let mut out = Vec::new();
        let on_disk: std::collections::BTreeSet<String> = paths
            .iter()
            .map(|p| rel(root, p))
            .filter(|r| r != "verify/checksums.json")
            .collect();
        let listed: std::collections::BTreeSet<String> =
            self.entries.iter().map(|e| e.path.clone()).collect();
        for extra in on_disk.difference(&listed) {
            out.push(format!("{extra} exists but is not in checksums.json"));
        }
        for ghost in listed.difference(&on_disk) {
            out.push(format!("{ghost} is listed but does not exist"));
        }
        if self.file_count as usize != self.entries.len() {
            out.push(format!(
                "file_count {} but {} entries",
                self.file_count,
                self.entries.len()
            ));
        }
        // **This total is folded from the document, not from the tool's own
        // measurement.** `verify` runs on a bundle someone else may have
        // written, and a plain `.sum()` panics in debug and wraps in release —
        // where the wrapped figure can equal a crafted `total_bytes` and the
        // disagreement is never named. The fold therefore saturates, as every
        // measurement total does (K1/L2), and `checked_add` records the one
        // thing saturation alone would hide: that the true sum does not fit.
        // Without the second half, a crafted `total_bytes: u64::MAX` would
        // compare equal to a saturated overflowing sum.
        let mut total = 0u64;
        let mut overflowed = false;
        for e in &self.entries {
            match total.checked_add(e.bytes) {
                Some(t) => total = t,
                None => {
                    overflowed = true;
                    total = u64::MAX;
                    break;
                }
            }
        }
        if overflowed {
            out.push(format!(
                "entries' bytes overflow u64; the total saturates at {total}"
            ));
        } else if self.total_bytes != total {
            out.push("total_bytes disagrees with the entries".into());
        }
        (out, on_disk)
    }
}

/// The encoding a stored document is in, decided by what it is rather than by
/// its filename.
///
/// Only [`crate::manifest::dump::write`] compresses documents, and it writes
/// exactly one shape: `manifests/<tag>/<field>.manifest.json.gz`. So that is the
/// only name [`is_gzipped_manifest_document`] recognizes. A captured game asset
/// that happens to be named `*.gz` is `Identity` — the bytes on disk are the
/// bytes the bundle promises, whatever the name suggests. A future writer that
/// compresses another document family must extend that rule deliberately; a
/// `.gz` suffix alone is never a reason to gunzip a file.
///
/// `hash::should_gzip` decides what gets gzipped; this decides how to *read*
/// what was written, and the two must agree or a reader would digest the wrong
/// bytes.
fn encoding_of(rel_path: &str) -> crate::hash::Encoding {
    if is_gzipped_manifest_document(rel_path) {
        crate::hash::Encoding::Gzip
    } else {
        crate::hash::Encoding::Identity
    }
}

/// Whether `rel_path` is the gzipped full-decode document the manifest writer
/// produces: `manifests/<tag>/<field>.manifest.json.gz`.
///
/// Prefix plus suffix, without pinning the tag and field components: the writer
/// escapes its tag and validates its field, but both remain single components,
/// so `manifests/` … `.manifest.json.gz` is the whole shape. Kept private to
/// `emit::index` so no other module can widen the gzip family by accident.
fn is_gzipped_manifest_document(rel_path: &str) -> bool {
    rel_path.starts_with("manifests/") && rel_path.ends_with(".manifest.json.gz")
}

/// The artifact schema's per-file entry, reused for `MANIFEST.json → files[]`.
pub type ManifestFile = FileEntry;

/// `MANIFEST.json` — the bundle's own index.
///
/// Every field here is something the run already knew. The document exists so a
/// reader can answer "what is this, what does it cover, and is it complete"
/// without parsing `api/` and `diff/`, and so `README.md` has one source to
/// render rather than two that could disagree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    /// The artifact schema version.
    pub schema_version: u32,
    /// Which tool wrote it.
    pub tool: Tool,
    /// Which run, and whether it finished.
    pub capture: Capture,
    /// Which region.
    pub biz: Biz_,
    /// Which builds.
    pub versions: Versions,
    /// The `matching_field` the captures were drawn from.
    pub field: String,
    /// Audio codes written into the scan file.
    pub audio: Vec<String>,
    /// The `--gzip-threshold` this run used, in bytes.
    ///
    /// Recorded because the flag's own help promises the decision is, and
    /// because a reader holding a bundle cannot otherwise tell *why* one
    /// document is `.gz` and the next is not. `checksums.json` names the
    /// encoding of each file; this is the number that produced those choices,
    /// and without it a re-run with different flags would produce a different
    /// tree with no recorded reason.
    ///
    /// **Required.** A reader that defaulted a missing `gzip_threshold` would be
    /// claiming a run used the default when nobody recorded that. A bundle that
    /// omits the field is stale by definition; say so by refusing it rather than
    /// by inventing its number.
    pub gzip_threshold: u64,
    /// The `--max-decompressed-bytes` this run used, in bytes.
    ///
    /// Recorded because every decode in the bundle — a manifest archive, a chunk
    /// blob, a measurement — is bounded by it. A reader reproducing a decode
    /// needs the number the capture actually used; assuming the flag's default
    /// would turn a run with a raised ceiling into a bundle that cannot be read
    /// back. Required, like `gzip_threshold`, for the same reason.
    pub max_decompressed_bytes: u64,
    /// The fields that were scored and diffed.
    pub selection_pool: SelectionPool,
    /// The headline numbers.
    pub totals: Totals,
    /// One row per required class, in admission order.
    pub matrix: Vec<ManifestMatrixRow>,
    /// Every file written before this document.
    pub files: Vec<FileEntry>,
    /// How many blobs each retention set holds.
    pub totals_by_set: BTreeMap<String, u64>,
}

/// Which tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tool {
    /// Always `gircap`.
    pub name: String,
    /// The crate version.
    pub version: String,
}

/// Which run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capture {
    /// The `<capture_id>` directory component, `20261014T101500.000000Z`.
    pub id: String,
    /// When it started.
    pub captured_at: String,
    /// `windows` | `linux` | `macos`.
    pub host_os: String,
    /// The arguments, so a reader can reproduce the request set.
    ///
    /// `to_string_lossy` of each, so an argument that is not valid Unicode is
    /// recorded with a replacement character. [`Self::tool_argv_raw`] has the
    /// exact bytes for that case.
    pub tool_argv: Vec<String>,
    /// The exact bytes of each argument, in the same order as `tool_argv`.
    ///
    /// The platform's own representation, which `host_os` disambiguates:
    /// UTF-16LE code-unit bytes on Windows, the native byte string on Unix. A
    /// non-Unicode `--out` or `argv[0]` cannot be recovered from the lossy form
    /// above, so this is the only place the run's real command line survives.
    pub tool_argv_raw: Vec<Vec<u8>>,
    /// False only if the run was interrupted; the selfcheck then says why.
    pub complete: bool,
}

/// Which region.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Biz_ {
    /// The `--biz` value.
    pub id: String,
    /// HYP launcher id.
    pub launcher_id: String,
    /// HYP game id.
    pub game_id: String,
    /// Channel.
    pub channel: String,
    /// Sub-channel.
    pub sub_channel: String,
    /// CPS name.
    pub cps: String,
    /// The HYP base used.
    pub hyp_base: String,
    /// The Sophon base used.
    pub sophon_base: String,
}

/// Which builds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Versions {
    /// The build being upgraded *to*.
    pub new: Build,
    /// The build being upgraded *from*.
    pub old: Build,
    /// `main.diff_tags` as served.
    pub diff_tags: Vec<String>,
}

/// One build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Build {
    /// The tag.
    pub tag: String,
    /// The Sophon build id.
    pub build_id: String,
    /// Where the tag came from: `main.tag`, `diff_tags[0]`, `--old-tag`, …
    pub source: String,
}

/// The fields that were scored, and how many entries each carried.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectionPool {
    /// The `matching_field`s.
    pub fields: Vec<String>,
    /// Decoded entries per field.
    pub manifest_entries: BTreeMap<String, u64>,
    /// Why the list can be longer than one.
    pub note: String,
}

/// The headline numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Totals {
    /// Admitted captures.
    pub files_captured: u64,
    /// Distinct chunk blobs stored.
    pub chunks_blobs: u64,
    /// Bytes the CDN sent.
    pub bytes_downloaded: u64,
    /// Bytes the bundle occupies.
    pub bytes_on_disk: u64,
}

/// One matrix row as `MANIFEST.json` records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestMatrixRow {
    /// The class.
    pub class: String,
    /// `captured` | `covered_by` | `over_budget` | `unavailable`.
    pub status: String,
    /// The capture that answers it, when one does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capture_id: Option<String>,
    /// The path it answers it with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Which field it came from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matching_field: Option<String>,
    /// The capture that covered it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub covered_by: Option<String>,
    /// Other classes the same capture answers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub also_satisfies: Option<Vec<String>>,
    /// Why it is not captured, when it is not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// How many candidates were considered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidates_considered: Option<u64>,
}

impl Manifest {
    /// The `README.md` body: a rendering of this document and the selfcheck.
    ///
    /// Generated, carrying no fact of its own, and safe to delete — which is
    /// exactly why every number in it is quoted from a document rather than
    /// recomputed. A README that disagreed with the manifest would be the one
    /// file a reader trusted.
    pub fn readme(&self, selfcheck: &selfcheck::Selfcheck) -> String {
        let mut s = String::with_capacity(2048);
        s.push_str("# gircap artifact\n\n");
        s.push_str(&format!(
            "- **tool** {} {}\n- **region** `{}`\n- **captured** {} (`{}`, {})\n",
            self.tool.name,
            self.tool.version,
            self.biz.id,
            self.capture.captured_at,
            self.capture.id,
            self.capture.host_os
        ));
        s.push_str(&format!(
            "\n**{}**: `{}` (`{}`) → `{}` (`{}`)",
            if self.capture.complete {
                "complete"
            } else {
                "INCOMPLETE"
            },
            self.versions.old.tag,
            self.versions.old.build_id,
            self.versions.new.tag,
            self.versions.new.build_id
        ));
        s.push_str(&format!(
            "\n\nselfcheck: **{:?}** — {} of {} assertions passed\n",
            selfcheck.result, selfcheck.counts.passed, selfcheck.counts.total
        ));

        s.push_str("\n## Matrix\n\n");
        s.push_str("| class | status | capture | path | field | bytes |\n");
        s.push_str("|---|---|---|---|---|---|\n");
        let sizes: BTreeMap<&str, u64> = self
            .files
            .iter()
            .filter_map(|f| f.path.strip_prefix("game/").map(|p| (p, f.bytes)))
            .collect();
        for row in &self.matrix {
            let bytes = row
                .path
                .as_deref()
                .and_then(|p| sizes.get(p).copied())
                .map(|b| b.to_string())
                .unwrap_or_else(|| "-".into());
            s.push_str(&format!(
                "| `{}` | {} | {} | `{}` | {} | {} |\n",
                row.class,
                row.status,
                row.capture_id.as_deref().unwrap_or("-"),
                row.path.as_deref().unwrap_or("-"),
                row.matching_field.as_deref().unwrap_or("-"),
                bytes
            ));
        }

        s.push_str("\n## Totals\n\n");
        s.push_str(&format!(
            "- {} files captured, {} chunk blobs stored\n- {} B downloaded, {} B on disk\n",
            self.totals.files_captured,
            self.totals.chunks_blobs,
            self.totals.bytes_downloaded,
            self.totals.bytes_on_disk
        ));
        s.push_str(&format!(
            "- selection pool: {}\n",
            self.selection_pool
                .fields
                .iter()
                .map(|f| format!("`{f}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
        for (set, n) in &self.totals_by_set {
            s.push_str(&format!("- `{set}`: {n} chunks\n"));
        }

        if !selfcheck.failures().is_empty() {
            s.push_str("\n## Failed assertions\n\n");
            for a in selfcheck.failures() {
                s.push_str(&format!(
                    "- **{}** {} — `{}`: expected `{}`, got `{}`\n",
                    a.id, a.assertion, a.subject, a.expected, a.actual
                ));
            }
        }

        // The flag is spelled, because a reader who types the sentence above it
        // verbatim gets a usage error: `--artifact` is how `verify` is told
        // which directory it is verifying.
        s.push_str("\n## Re-verifying\n\n```\ngircap verify --artifact <this directory>\n```\n\n");
        s.push_str("Offline: no network, no writes. Exit 0 if every assertion still holds.\n");
        s
    }

    /// A17: every required class is present exactly once, and each is in one
    /// of the four states.
    ///
    /// **Every state is acceptable.** A17 is about the matrix being
    /// *complete* — every class has a row, and every row says what happened to
    /// it. `over_budget` is one of those answers: a candidate existed and this
    /// run's budget would not pay for it. Excluding it would make a class the
    /// budget refused end the whole capture with exit `3`, while
    /// `--require-class` is the flag that turns an unmet class into a failed
    /// run. A17 must not do `--require-class`'s job for a class nobody
    /// required.
    ///
    /// **Completeness means equality with [`crate::select::Class::ALL`], not
    /// merely a set of rows that each look valid.** Checking only the rows that happen to be
    /// present let a five-row matrix (or a single `{"class":"bogus"}` row) pass
    /// with a detail claiming "5 classes": the one assertion whose job is to
    /// prove the matrix is complete certified that it was not. An unknown class
    /// is an A17 failure rather than a decode-boundary refusal because the
    /// matrix is a *claim* the bundle makes about itself; `verify` is where a
    /// claim is checked, and `Bundle::open` stays a structural reader.
    pub fn a17(&self) -> (bool, String) {
        let required = crate::select::Class::ALL;
        let mut seen: Vec<&str> = Vec::new();
        for row in &self.matrix {
            if !matches!(
                row.status.as_str(),
                "captured" | "covered_by" | "over_budget" | "unavailable"
            ) {
                return (
                    false,
                    format!(
                        "{} is `{}`, which is not one of captured/covered_by/over_budget/unavailable",
                        row.class, row.status
                    ),
                );
            }
            if !required.iter().any(|c| c.id() == row.class) {
                return (
                    false,
                    format!(
                        "{} is not one of the required classes ({})",
                        row.class,
                        required.map(|c| c.id()).join(", ")
                    ),
                );
            }
            if seen.contains(&row.class.as_str()) {
                return (false, format!("{} appears twice", row.class));
            }
            seen.push(&row.class);
        }
        for class in required {
            if !seen.contains(&class.id()) {
                return (false, format!("{} is missing from the matrix", class.id()));
            }
        }
        (
            true,
            format!(
                "{} classes, each present and in an acceptable state",
                seen.len()
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> girpr_tempdir::TempDir {
        girpr_tempdir::TempDir::new("gircap-m8", name)
    }

    /// Create a directory link. A host that denies it (Windows without the
    /// privilege) makes the link tests skip with a clear message rather than
    /// fail the suite; the containment helper is covered without links too.
    #[cfg(unix)]
    fn link_dir(target: &Path, link: &Path) -> bool {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    fn link_dir(target: &Path, link: &Path) -> bool {
        std::os::windows::fs::symlink_dir(target, link).is_ok()
    }

    #[cfg(unix)]
    fn link_file(target: &Path, link: &Path) -> bool {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    fn link_file(target: &Path, link: &Path) -> bool {
        std::os::windows::fs::symlink_file(target, link).is_ok()
    }

    fn digesting_a_file_matches_hashing_its_bytes() {
        let root = scratch("digest");
        let body = b"the quick brown fox ".repeat(500);
        std::fs::write(root.join("a.bin"), &body).unwrap();
        let e = digest_file(&root.join("a.bin"), crate::hash::Encoding::Identity).unwrap();
        assert_eq!(e.bytes, body.len() as u64);
        assert_eq!(e.md5, hash::md5_hex(&body));
        assert_eq!(e.sha256, hash::sha256_hex(&body));
        assert_eq!(e.md5.len(), 32);
        assert_eq!(e.sha256.len(), 64);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The gzip decision made by the production `should_gzip`, and the encoding
    /// `emit` records for the file, agree: one body below and one above the
    /// threshold, so one is stored plain and one is gzipped. This is the
    /// two-sided check the old full-capture test made, expressed against the
    /// same functions the writer calls (`manifest::dump::write` decides with
    /// `should_gzip`; the checksum scan records it through `digest_file`).
    fn the_gzip_decision_and_the_recorded_encoding_agree() {
        let root = scratch("gzipdecision");
        const THRESHOLD: u64 = 1000;
        for (name, body) in [
            ("below.bin", vec![b'a'; 999]),
            ("above.bin", vec![b'b'; 1001]),
        ] {
            let decision = hash::should_gzip(body.len(), THRESHOLD);
            let encoding = if decision {
                hash::Encoding::Gzip
            } else {
                hash::Encoding::Identity
            };
            // Write a real gzip stream for the compressed case so the digest
            // pass exercises the decoder; the plain case is stored as-is.
            let stored = if decision {
                hash::gzip(&body).unwrap()
            } else {
                body.clone()
            };
            let path = root.join(name);
            std::fs::write(&path, &stored).unwrap();
            let e = digest_file(&path, encoding).unwrap();
            assert_eq!(e.encoding, encoding, "{name}");
            assert_eq!(e.bytes, body.len() as u64, "{name}");
            assert_eq!(e.md5, hash::md5_hex(&body), "{name}");
        }
        // The two decisions really differed; otherwise the check proves nothing.
        assert!(!hash::should_gzip(999, THRESHOLD));
        assert!(hash::should_gzip(1001, THRESHOLD));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The digest reads through a 64 KiB buffer, so a file that is an exact
    /// multiple of the buffer size has to come out the same as one that is not.
    fn a_file_exactly_one_block_long_digests_correctly() {
        let root = scratch("block");
        let body = vec![7_u8; DIGEST_READ_CAPACITY];
        std::fs::write(root.join("a.bin"), &body).unwrap();
        let e = digest_file(&root.join("a.bin"), crate::hash::Encoding::Identity).unwrap();
        assert_eq!(e.md5, hash::md5_hex(&body));
        assert_eq!(e.bytes, 65_536);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The 64 KiB read buffer must not change the bytes hashed: identity and
    /// gzip digests agree with a direct hash of the intended bytes, both below
    /// and above the buffer boundary, and gzip still digests the decompressed
    /// body rather than the stored stream.
    fn digest_buffer_size_does_not_change_identity_or_gzip_digests() {
        let root = scratch("digestbuf");
        for (name, body) in [
            ("small.bin", b"tiny".repeat(3)),
            ("large.bin", vec![0x5A; DIGEST_READ_CAPACITY + 123]),
        ] {
            let path = root.join(name);
            std::fs::write(&path, &body).unwrap();
            let e = digest_file(&path, crate::hash::Encoding::Identity).unwrap();
            assert_eq!(e.bytes, body.len() as u64, "{name}");
            assert_eq!(e.md5, hash::md5_hex(&body), "{name}");
            assert_eq!(e.sha256, hash::sha256_hex(&body), "{name}");
            assert_eq!(e.encoding, crate::hash::Encoding::Identity, "{name}");
        }
        for (name, body) in [
            ("small.gz", b"tiny".repeat(3)),
            ("large.gz", vec![0x5A; DIGEST_READ_CAPACITY + 123]),
        ] {
            let path = root.join(name);
            let stored = hash::gzip(&body).unwrap();
            std::fs::write(&path, &stored).unwrap();
            let e = digest_file(&path, crate::hash::Encoding::Gzip).unwrap();
            assert_eq!(e.bytes, body.len() as u64, "{name}");
            assert_eq!(e.md5, hash::md5_hex(&body), "{name}");
            assert_eq!(e.sha256, hash::sha256_hex(&body), "{name}");
            assert_eq!(e.encoding, crate::hash::Encoding::Gzip, "{name}");
            assert_ne!(
                e.md5,
                hash::md5_hex(&stored),
                "{name}: a gzip digest covers the body, not the stored bytes"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A gzipped document expanding past the ceiling is refused, never
    /// hashed without bound: the digest errors, and a verify-style findings
    /// walk reports the refusal as a finding naming the file. The same file
    /// under a ceiling that covers it digests exactly as before.
    fn an_oversized_gzip_is_refused_rather_than_hashed_without_bound() {
        let root = scratch("gzip-ceiling");
        let body = vec![0_u8; 1024 * 1024];
        let stored = hash::gzip(&body).unwrap();
        let rel = "manifests/7.0.0/game.manifest.json.gz";
        std::fs::create_dir_all(root.join("manifests/7.0.0")).unwrap();
        std::fs::write(root.join(rel), &stored).unwrap();

        let path = root.join(rel);
        let err = digest_file_with_ceiling(&path, crate::hash::Encoding::Gzip, 4096)
            .expect_err("a gzip past the ceiling is refused");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("decode limit"), "{err}");

        let e = digest_file_with_ceiling(&path, crate::hash::Encoding::Gzip, body.len() as u64)
            .unwrap();
        assert_eq!(e.bytes, body.len() as u64);
        assert_eq!(e.md5, hash::md5_hex(&body));

        // The scan records it under the default ceiling; a findings walk
        // told a smaller ceiling reports the refusal instead of decoding
        // the whole bomb to compare digests.
        let c = Checksums::scan(&root).unwrap();
        let found = c.findings_with_ceiling(&root, 4096);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains(rel), "{}", found[0]);
        assert!(found[0].contains("decode limit"), "{}", found[0]);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn the_walk_is_sorted_and_recursive() {
        let root = scratch("walk");
        std::fs::create_dir_all(root.join("game/sub")).unwrap();
        std::fs::write(root.join("game/b.txt"), b"b").unwrap();
        std::fs::write(root.join("game/sub/a.txt"), b"a").unwrap();
        std::fs::write(root.join("z.txt"), b"z").unwrap();
        let paths: Vec<String> = walk(&root).unwrap().iter().map(|p| rel(&root, p)).collect();
        assert_eq!(
            paths,
            vec!["game/b.txt", "game/sub/a.txt", "z.txt"],
            "sorted, and a directory comes before its contents' siblings deterministically"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Containment is decided on canonical paths, so it can be checked without
    /// any symlink privilege: a real child is inside, a separate tree is not,
    /// and a path that does not resolve is not either.
    fn canonical_under_root_accepts_inside_and_rejects_outside() {
        let root = scratch("contain-root");
        let outside = scratch("contain-outside");
        let inside = root.join("a");
        std::fs::create_dir_all(&inside).unwrap();
        let canonical_root = std::fs::canonicalize(&root).unwrap();
        assert_eq!(
            canonical_under_root(&canonical_root, &inside),
            Some(std::fs::canonicalize(&inside).unwrap())
        );
        assert_eq!(canonical_under_root(&canonical_root, &outside), None);
        assert_eq!(
            canonical_under_root(&canonical_root, &root.join("gone")),
            None
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    /// A link from a real directory back to the root closes a cycle. Without a
    /// visited set the walk would descend `real/back` → root → `real` forever;
    /// with one it returns each real file exactly once.
    #[test]
    fn a_directory_cycle_terminates_and_lists_each_real_file_once() {
        let root = scratch("cycle");
        std::fs::create_dir_all(root.join("real/sub")).unwrap();
        std::fs::write(root.join("real/here.txt"), b"h").unwrap();
        std::fs::write(root.join("real/sub/data.txt"), b"d").unwrap();
        if !link_dir(&root, &root.join("real/back")) {
            eprintln!("skipping cycle test: directory symlinks unavailable on this host");
            return;
        }
        let paths: Vec<String> = walk(&root).unwrap().iter().map(|p| rel(&root, p)).collect();
        assert_eq!(paths, vec!["real/here.txt", "real/sub/data.txt"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A file link that sorts before the real file must not make the walk drop
    /// the real path. Canonical-path dedup is for directories (which can loop a
    /// walk); applying it to files made the listing depend on which name sorted
    /// first — `checksums.json` then named the link instead of the real file.
    #[test]
    fn a_file_link_sorting_first_does_not_hide_the_real_file() {
        let root = scratch("file-link-order");
        std::fs::write(root.join("z_real.txt"), b"body").unwrap();
        if !link_file(&root.join("z_real.txt"), &root.join("a_link.txt")) {
            eprintln!("skipping file-link ordering test: file symlinks unavailable on this host");
            return;
        }
        let paths: Vec<String> = walk(&root).unwrap().iter().map(|p| rel(&root, p)).collect();
        assert_eq!(
            paths,
            vec!["a_link.txt", "z_real.txt"],
            "both the link and the real file are regular files under the root"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A link under the root that points outside it contributes no bytes: neither
    /// the linked directory's files nor a linked single file are part of the
    /// artifact. Only the real file under the root is walked.
    #[test]
    fn links_outside_the_root_are_not_walked() {
        let root = scratch("outside-link");
        let outside = scratch("outside-target");
        std::fs::create_dir_all(outside.join("sub")).unwrap();
        std::fs::write(outside.join("sub/secret.txt"), b"s").unwrap();
        std::fs::write(outside.join("loose.txt"), b"l").unwrap();
        std::fs::write(root.join("keep.txt"), b"k").unwrap();
        if !link_dir(&outside, &root.join("escape_dir")) {
            eprintln!("skipping outside-link test: directory symlinks unavailable on this host");
            return;
        }
        // A file link is gated by the same privilege; if it is unavailable the
        // directory-link case above still exercises containment.
        let _file_link = link_file(&outside.join("loose.txt"), &root.join("escape_file"));
        let paths: Vec<String> = walk(&root).unwrap().iter().map(|p| rel(&root, p)).collect();
        assert_eq!(
            paths,
            vec!["keep.txt"],
            "no file reached through a link outside the root is included"
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    /// A symlinked root is legitimate: its canonical form is the target, and the
    /// result stays relative to the link that was passed in.
    #[test]
    fn a_symlinked_root_is_walked_as_its_target() {
        let real = scratch("linked-root-target");
        std::fs::create_dir_all(real.join("sub")).unwrap();
        std::fs::write(real.join("sub/file.txt"), b"f").unwrap();
        let alias = scratch("linked-root-alias");
        let link = alias.join("root_link");
        if !link_dir(&real, &link) {
            eprintln!("skipping symlinked-root test: directory symlinks unavailable on this host");
            return;
        }
        let paths: Vec<String> = walk(&link).unwrap().iter().map(|p| rel(&link, p)).collect();
        assert_eq!(paths, vec!["sub/file.txt"]);
        let _ = std::fs::remove_dir_all(&alias);
        let _ = std::fs::remove_dir_all(&real);
    }

    fn relative_paths_use_slashes_even_on_windows() {
        let root = scratch("slashes");
        let p = root.join("a").join("b").join("c.txt");
        assert_eq!(rel(&root, &p), "a/b/c.txt");
    }

    /// The allocation-light `rel` must render exactly what the old
    /// `components().map(to_string_lossy).join("/")` produced, on every shape
    /// the writer can hand it. Byte-for-byte, because these strings are written
    /// into `MANIFEST.json` and `checksums.json` and pin artifact bytes.
    fn rel_matches_the_component_join_byte_for_byte() {
        let root = Path::new("/bundle");
        for path in [
            root.join("MANIFEST.json"),
            root.join("game/sub/data.bin"),
            root.join("verify/checksums.json"),
            root.join("manifests/7.1.0/game.manifest.json.gz"),
            root.join("a/./b/../c.txt"),
        ] {
            let expected = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            assert_eq!(rel(root, &path), expected, "{}", path.display());
        }
    }

    /// A walk that canonicalizes every entry, kept as the reference for the
    /// link-only optimization. It differs from `walk` only in when it calls
    /// `canonicalize`: the dedup rule and the output are otherwise identical.
    fn walk_canonicalizing_every_entry(root: &Path) -> std::io::Result<Vec<PathBuf>> {
        let canonical_root = std::fs::canonicalize(root)?;
        let mut visited: HashSet<PathBuf> = HashSet::new();
        visited.insert(canonical_root.clone());
        let mut out = Vec::new();
        let entries = WalkDir::new(root)
            .follow_links(true)
            .sort_by_file_name()
            .into_iter()
            .filter_entry(|e| {
                if e.depth() == 0 {
                    return true;
                }
                let Some(canonical) = canonical_under_root(&canonical_root, e.path()) else {
                    return false;
                };
                if e.file_type().is_dir() {
                    visited.insert(canonical)
                } else {
                    true
                }
            });
        for entry in entries {
            let entry = entry?;
            if entry.file_type().is_file() {
                let r = entry
                    .path()
                    .strip_prefix(root)
                    .map_err(|_| std::io::Error::other("entry is not under the artifact root"))?;
                out.push(r.to_path_buf());
            }
        }
        Ok(out)
    }

    /// Skipping `canonicalize` for entries with no link in their path must not
    /// change the listing: the canonical path of such an entry is the resolved
    /// root joined with its relative path, which is what the syscall returned.
    #[test]
    fn link_only_canonicalization_lists_the_same_paths() {
        let root = scratch("canon-equivalence");
        std::fs::create_dir_all(root.join("real/sub")).unwrap();
        std::fs::write(root.join("real/here.txt"), b"h").unwrap();
        std::fs::write(root.join("real/sub/data.txt"), b"d").unwrap();
        std::fs::write(root.join("z_real.txt"), b"body").unwrap();
        if !link_dir(&root.join("real"), &root.join("alias")) {
            eprintln!("skipping equivalence test: directory symlinks unavailable on this host");
            return;
        }
        if !link_file(&root.join("z_real.txt"), &root.join("a_link.txt")) {
            eprintln!("skipping equivalence test: file symlinks unavailable on this host");
            return;
        }
        let expected = walk_canonicalizing_every_entry(&root).unwrap();
        assert_eq!(walk(&root).unwrap(), expected);

        // A symlinked root must agree too: every descendant is then reached
        // through a link and takes the syscall path in both implementations.
        let alias_root = scratch("canon-equivalence-root");
        let link = alias_root.join("root_link");
        if !link_dir(&root, &link) {
            eprintln!("skipping symlinked-root equivalence: symlinks unavailable");
            return;
        }
        assert_eq!(
            walk(&link).unwrap(),
            walk_canonicalizing_every_entry(&link).unwrap()
        );
        let _ = std::fs::remove_dir_all(&alias_root);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn checksums_covers_every_file_except_itself() {
        let root = scratch("sums");
        std::fs::write(root.join("a.bin"), b"a").unwrap();
        std::fs::create_dir_all(root.join("verify")).unwrap();
        std::fs::write(root.join("verify/selfcheck.json"), b"{}").unwrap();
        let c = Checksums::scan(&root).unwrap();
        let paths: Vec<&str> = c.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, vec!["a.bin", "verify/selfcheck.json"]);
        assert_eq!(c.file_count, 2);
        assert_eq!(
            c.total_bytes, 3,
            "1 B of a.bin plus 2 B of the selfcheck stub"
        );
        assert_eq!(c.algorithm, "sha256");
        assert_eq!(c.schema_version, crate::SCHEMA_VERSION);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A16 is green on an untouched tree.
    fn a16_is_green_on_an_untouched_tree() {
        let root = scratch("a16ok");
        std::fs::write(root.join("a.bin"), b"a").unwrap();
        std::fs::create_dir_all(root.join("verify")).unwrap();
        let c = Checksums::scan(&root).unwrap();
        std::fs::write(root.join("verify/checksums.json"), b"{}").unwrap();
        let (ok, detail) = c.a16(&root);
        assert!(ok, "{detail}");
        assert!(detail.contains("re-hashed"), "{detail}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The scoped pass proves membership and the rewritten paths, and says so.
    /// Its detail is the same string the close-out writes into the A16 row
    /// before the published document exists, so a green check confirms the row
    /// rather than contradicting it.
    fn a16_scoped_passes_a_clean_document_and_states_its_scope() {
        let root = scratch("scoped-ok");
        std::fs::create_dir_all(root.join("verify")).unwrap();
        std::fs::write(root.join("a.bin"), b"a").unwrap();
        std::fs::write(root.join("verify/selfcheck.json"), b"self").unwrap();
        std::fs::write(root.join("README.md"), b"read").unwrap();
        let c = Checksums::scan(&root).unwrap();
        std::fs::write(root.join("verify/checksums.json"), b"{}").unwrap();

        let rewritten = ["verify/selfcheck.json", "README.md"];
        let (ok, detail) = c.a16_scoped(&root, &rewritten);
        assert!(ok, "{detail}");
        assert_eq!(detail, scoped_pass_detail(c.file_count, &rewritten));
        assert!(detail.contains("README.md"), "{detail}");
        assert!(detail.contains("carried from the first pass"), "{detail}");
        assert!(
            !detail.contains("every digest re-hashed"),
            "a scoped pass must not claim a second full re-hash: {detail}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// One rewritten file drifting from its recorded entry is a scoped failure
    /// that names the path. The check re-hashes that file rather than trusting
    /// the digest the second `scan_reusing` wrote for it.
    fn a16_scoped_fails_naming_the_rewritten_file_that_changed() {
        let root = scratch("scoped-rewrite");
        std::fs::create_dir_all(root.join("verify")).unwrap();
        std::fs::write(root.join("a.bin"), b"a").unwrap();
        std::fs::write(root.join("verify/selfcheck.json"), b"self").unwrap();
        std::fs::write(root.join("README.md"), b"read").unwrap();
        let c = Checksums::scan(&root).unwrap();
        std::fs::write(root.join("verify/checksums.json"), b"{}").unwrap();

        // The late change is to one of the two rewritten paths, so the scoped
        // half must re-hash it and report the disagreement.
        std::fs::write(root.join("README.md"), b"CHANGED").unwrap();
        let (ok, detail) = c.a16_scoped(&root, &["verify/selfcheck.json", "README.md"]);
        assert!(!ok);
        assert!(detail.contains("README.md"), "{detail}");
        assert!(detail.contains("on disk"), "{detail}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A file that appeared after the document was written is caught by the
    /// membership half, even though it is not in `rewritten` and every recorded
    /// digest still matches.
    fn a16_scoped_fails_naming_a_file_that_appeared_after_the_scan() {
        let root = scratch("scoped-member");
        std::fs::create_dir_all(root.join("verify")).unwrap();
        std::fs::write(root.join("a.bin"), b"a").unwrap();
        std::fs::write(root.join("verify/selfcheck.json"), b"self").unwrap();
        std::fs::write(root.join("README.md"), b"read").unwrap();
        let c = Checksums::scan(&root).unwrap();
        std::fs::write(root.join("verify/checksums.json"), b"{}").unwrap();

        std::fs::write(root.join("surprise.bin"), b"s").unwrap();
        let (ok, detail) = c.a16_scoped(&root, &["verify/selfcheck.json", "README.md"]);
        assert!(!ok);
        assert!(
            detail.contains("surprise.bin") && detail.contains("not in"),
            "{detail}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The scope is exact, not merely conservative: a path outside `rewritten`
    /// is carried rather than re-hashed. Its digest was proved by the first
    /// full pass and nothing wrote it between the passes, which is the saving
    /// this check exists to keep.
    fn a16_scoped_carries_digests_outside_the_rewritten_list() {
        let root = scratch("scoped-carry");
        std::fs::create_dir_all(root.join("verify")).unwrap();
        std::fs::write(root.join("a.bin"), b"a").unwrap();
        std::fs::write(root.join("verify/selfcheck.json"), b"self").unwrap();
        std::fs::write(root.join("README.md"), b"read").unwrap();
        let c = Checksums::scan(&root).unwrap();
        std::fs::write(root.join("verify/checksums.json"), b"{}").unwrap();

        std::fs::write(root.join("a.bin"), b"CHANGED").unwrap();
        let (ok, _) = c.a16_scoped(&root, &["verify/selfcheck.json", "README.md"]);
        assert!(
            ok,
            "a.bin was not rewritten, so its digest comes from the first pass"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Reusing a digest must produce **exactly** what re-hashing would have.
    ///
    /// This is the whole safety argument for `scan_reusing`, and it is only true
    /// if the caller names every file it rewrote. Three cases, because the ways
    /// it can go wrong are different: nothing changed, the named file changed,
    /// and a file appeared that the seed never saw.
    fn reusing_digests_gives_the_same_document_as_hashing_everything() {
        let root = scratch("reuse");
        std::fs::create_dir_all(root.join("verify")).unwrap();
        std::fs::write(root.join("a.bin"), b"aaaa").unwrap();
        std::fs::write(root.join("keep.bin"), b"keep").unwrap();

        // Nothing changed: `rewritten` empty.
        let seeded = Checksums::scan(&root).unwrap();
        let reused = Checksums::scan_reusing(&root, &seeded.entries, &[]).unwrap();
        assert_eq!(reused, Checksums::scan(&root).unwrap());

        // The named file changed. This is the close-out's second
        // `selfcheck.json`, and the only reuse that is ever done.
        std::fs::write(root.join("a.bin"), b"aaaaaa").unwrap();
        let reused = Checksums::scan_reusing(&root, &seeded.entries, &["a.bin"]).unwrap();
        let fresh = Checksums::scan(&root).unwrap();
        assert_eq!(reused, fresh, "the rewritten file's digest must be fresh");
        assert_ne!(reused.entries, seeded.entries, "and it really did change");

        // A file appeared that the seed never saw: the walk decides membership,
        // not the caller's list, so it is digested rather than missed. The seed
        // is taken from the *current* tree — reusing the stale one would be the
        // wrong-`rewritten` mistake, which the next test covers.
        let current = Checksums::scan(&root).unwrap();
        std::fs::write(root.join("surprise.bin"), b"new").unwrap();
        let reused = Checksums::scan_reusing(&root, &current.entries, &[]).unwrap();
        assert_eq!(reused, Checksums::scan(&root).unwrap());
        assert!(
            reused.entries.iter().any(|e| e.path == "surprise.bin"),
            "a new file must be digested, not dropped"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What a *wrong* `rewritten` list costs, and what catches it.
    ///
    /// This is the failure mode `scan_reusing` makes possible: a file changed
    /// and the caller forgot to name it, so the stale digest is published. It
    /// must still be caught, because A16 re-reads from disk.
    fn a_stale_reuse_is_still_caught_by_a16() {
        let root = scratch("stalereuse");
        std::fs::write(root.join("a.bin"), b"aaaa").unwrap();
        let seeded = Checksums::scan(&root).unwrap();
        std::fs::write(root.join("a.bin"), b"aaaaaa").unwrap();

        // The mistake: reusing `a.bin`'s digest after changing it.
        let wrong = Checksums::scan_reusing(&root, &seeded.entries, &[]).unwrap();
        assert_eq!(wrong, seeded, "nothing was re-digested, so it is stale");
        let (ok, detail) = wrong.a16(&root);
        assert!(!ok, "and A16 must still see it");
        assert!(detail.contains("a.bin"), "{detail}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A carried listing must give the same document and the same findings as
    /// a fresh walk — byte for byte, because both are published artifacts.
    ///
    /// The close-out now walks once after its documents land and passes that
    /// listing to the first scan, A16 and the published scan. If any of those
    /// derived a different path set or digest, the bytes on disk would move.
    fn a_carried_listing_produces_the_same_bytes_as_a_fresh_walk() {
        let root = scratch("carried-equal");
        std::fs::create_dir_all(root.join("verify")).unwrap();
        std::fs::write(root.join("a.bin"), b"aaaa").unwrap();
        std::fs::write(root.join("b.bin"), b"b").unwrap();
        let seed = Checksums::scan(&root).unwrap();
        let paths = WalkedPaths::walk(&root).unwrap();

        let carried = Checksums::scan_from_with_ceiling(
            &root,
            &seed.entries,
            &[],
            paths.as_paths(),
            crate::config::DEFAULT_MAX_DECOMPRESSED_BYTES,
        )
        .unwrap();
        let fresh = Checksums::scan_reusing(&root, &seed.entries, &[]).unwrap();
        assert_eq!(carried, fresh, "the carried listing changed the document");
        assert_eq!(
            carried.a16_with(&root, &paths),
            fresh.a16(&root),
            "the carried membership changed A16's verdict or its detail bytes"
        );

        // A red finding too, not just the green detail: a crafted total must be
        // reported in exactly the same words by both halves.
        let mut red = carried.clone();
        red.total_bytes += 1;
        assert_eq!(red.a16_with(&root, &paths), red.a16(&root));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Carrying a listing removes a walk from A16, but it must not remove late-
    /// file detection. A file that appears after the listing is still caught by
    /// `a16_scoped`, which deliberately walks afresh.
    fn a_carried_listing_still_lets_a16_scoped_catch_a_late_file() {
        let root = scratch("carried-late");
        std::fs::create_dir_all(root.join("verify")).unwrap();
        std::fs::write(root.join("a.bin"), b"a").unwrap();
        let seed = Checksums::scan(&root).unwrap();

        let paths = WalkedPaths::walk(&root).unwrap();
        let published = Checksums::scan_from_with_ceiling(
            &root,
            &seed.entries,
            &[],
            paths.as_paths(),
            crate::config::DEFAULT_MAX_DECOMPRESSED_BYTES,
        )
        .unwrap();
        assert!(published.a16_with(&root, &paths).0, "listing agrees first");

        std::fs::write(root.join("surprise.bin"), b"s").unwrap();
        let (ok, detail) = published.a16_scoped(&root, &[]);
        assert!(!ok, "a file added after the listing must not pass silently");
        assert!(
            detail.contains("surprise.bin") && detail.contains("not in"),
            "{detail}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A16's two halves. A file added after the scan is a gap; a file changed
    /// after the scan is a lie. Both have to be caught, and they are different
    /// failures with different fixes.
    fn a16_catches_a_file_added_after_the_scan_and_a_file_changed_after_it() {
        let root = scratch("a16bad");
        std::fs::write(root.join("a.bin"), b"a").unwrap();
        let c = Checksums::scan(&root).unwrap();

        std::fs::write(root.join("surprise.bin"), b"s").unwrap();
        let (ok, detail) = c.a16(&root);
        assert!(!ok);
        assert!(
            detail.contains("surprise.bin") && detail.contains("not in"),
            "{detail}"
        );

        std::fs::remove_file(root.join("surprise.bin")).unwrap();
        std::fs::write(root.join("a.bin"), b"CHANGED").unwrap();
        let (ok, detail) = c.a16(&root);
        assert!(!ok);
        assert!(
            detail.contains("a.bin") && detail.contains("on disk"),
            "{detail}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// A16's detail is exactly the first item of the exhaustive `findings`
    /// list, even when several files have drifted. The early exit must not
    /// reorder or skip findings: entries are re-hashed in path order and the
    /// first mismatch still wins.
    fn a16_reports_the_first_of_several_digest_mismatches() {
        let root = scratch("a16first");
        std::fs::write(root.join("a.bin"), b"a").unwrap();
        std::fs::write(root.join("b.bin"), b"b").unwrap();
        let c = Checksums::scan(&root).unwrap();
        std::fs::write(root.join("a.bin"), b"CHANGED-A").unwrap();
        std::fs::write(root.join("b.bin"), b"CHANGED-B").unwrap();

        let all = c.findings(&root);
        assert_eq!(all.len(), 2, "{all:?}");
        let (ok, detail) = c.a16(&root);
        assert!(!ok);
        assert_eq!(detail, all[0], "A16 reports the head of the full list");
        assert!(detail.contains("a.bin"), "{detail}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Findings come in a stable order: membership problems before any
    /// per-entry re-hash. An extra file is therefore reported ahead of a
    /// drifted digest even when the drifted file sorts first, and A16 takes
    /// that head rather than the re-hash finding.
    fn findings_order_membership_before_rehash() {
        let root = scratch("a16order");
        std::fs::write(root.join("a.bin"), b"a").unwrap();
        let c = Checksums::scan(&root).unwrap();
        std::fs::write(root.join("a.bin"), b"CHANGED").unwrap();
        std::fs::write(root.join("zz-extra.bin"), b"z").unwrap();

        let all = c.findings(&root);
        assert_eq!(all.len(), 2, "{all:?}");
        assert!(all[0].contains("zz-extra.bin"), "membership first: {all:?}");
        assert!(all[1].contains("a.bin"), "re-hash second: {all:?}");
        let (_, detail) = c.a16(&root);
        assert_eq!(detail, all[0]);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn a16_catches_a_ghost_entry_and_wrong_totals() {
        let root = scratch("a16ghost");
        std::fs::write(root.join("a.bin"), b"a").unwrap();
        let mut c = Checksums::scan(&root).unwrap();
        c.entries.push(FileEntry {
            path: "never-written.bin".into(),
            bytes: 1,
            md5: hash::md5_hex(b"x"),
            sha256: hash::sha256_hex(b"x"),
            encoding: crate::hash::Encoding::Identity,
        });
        c.file_count = c.entries.len() as u64;
        let (ok, detail) = c.a16(&root);
        assert!(!ok);
        assert!(
            detail.contains("never-written.bin") && detail.contains("does not exist"),
            "{detail}"
        );

        let root2 = scratch("a16total");
        std::fs::write(root2.join("a.bin"), b"a").unwrap();
        let mut c2 = Checksums::scan(&root2).unwrap();
        c2.total_bytes += 1;
        let (ok, detail) = c2.a16(&root2);
        assert!(!ok);
        assert!(detail.contains("total_bytes"), "{detail}");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&root2);
    }

    /// A16's `total_bytes` is a sum over a document the operator may not have
    /// written, so it must not be a plain `.sum()`.
    ///
    /// `verify` runs on a bundle someone may have edited, and `reverify` calls
    /// this before any digest is checked. A plain `Sum for u64` panics in debug
    /// and wraps in release; the wrap is the dangerous half, because the crafted
    /// `total_bytes` can then equal the wrapped figure and the disagreement is
    /// never reported.
    fn a_crafted_checksums_total_cannot_overflow_or_certify_an_impossible_sum() {
        let root = scratch("a16overflow");
        let entry = |path: &str, bytes: u64| FileEntry {
            path: path.into(),
            bytes,
            md5: hash::md5_hex(b"x"),
            sha256: hash::sha256_hex(b"x"),
            encoding: crate::hash::Encoding::Identity,
        };
        let doc = |entries: Vec<FileEntry>, total_bytes: u64| Checksums {
            schema_version: crate::SCHEMA_VERSION,
            algorithm: "sha256".into(),
            file_count: entries.len() as u64,
            total_bytes,
            entries,
        };

        // The review's exact scenario: two `u64::MAX` entries wrap to
        // `u64::MAX - 1` in release, which is the crafted `total_bytes` below,
        // so the disagreement is certified instead of named. In debug the plain
        // sum panics first.
        let wrapped = doc(
            vec![entry("a", u64::MAX), entry("b", u64::MAX)],
            u64::MAX - 1,
        );
        let found = wrapped.findings(&root);
        assert!(
            found.iter().any(|f| f.contains("overflow")),
            "the overflow must be a finding, not a panic or a wrap: {found:?}"
        );

        // Two near-maximum entries: the true total is still too large. In debug
        // this is the same panic; in release it disagrees by wrapping.
        let overflow = doc(
            vec![entry("a", u64::MAX - 1), entry("b", u64::MAX - 1)],
            u64::MAX - 1,
        );
        let found = overflow.findings(&root);
        assert!(
            found.iter().any(|f| f.contains("overflow")),
            "the overflow must be a finding, not a panic or a wrap: {found:?}"
        );

        // A crafted `total_bytes` equal to the saturated value must not turn an
        // overflowing sum into agreement either.
        let saturated = doc(vec![entry("a", u64::MAX), entry("b", u64::MAX)], u64::MAX);
        let found = saturated.findings(&root);
        assert!(
            found.iter().any(|f| f.contains("overflow")),
            "u64::MAX must not certify an overflowing sum: {found:?}"
        );

        // The boundary itself is legal: an exact `u64::MAX` total, no overflow.
        let exact = doc(vec![entry("a", u64::MAX - 1), entry("b", 1)], u64::MAX);
        let found = exact.findings(&root);
        assert!(
            !found
                .iter()
                .any(|f| f.contains("total_bytes") || f.contains("overflow")),
            "an exact u64::MAX total is arithmetically valid: {found:?}"
        );

        // And one byte below that same total is still a disagreement.
        let off = doc(vec![entry("a", u64::MAX - 1), entry("b", 1)], u64::MAX - 1);
        let found = off.findings(&root);
        assert!(found.iter().any(|f| f.contains("total_bytes")), "{found:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    fn only_manifest_documents_are_recorded_as_gzip() {
        // The writer's exact output shape is gzip; every other name — including
        // a captured asset that merely ends in `.gz` — is plain bytes on disk.
        assert_eq!(
            encoding_of("manifests/7.1.0/game.manifest.json.gz"),
            crate::hash::Encoding::Gzip
        );
        assert_eq!(
            encoding_of("game/assets/pack.gz"),
            crate::hash::Encoding::Identity
        );
        assert_eq!(
            encoding_of("manifests/7.1.0/game.manifest.json"),
            crate::hash::Encoding::Identity
        );
        // A `.json.gz` name outside the manifest family is still not a document
        // this tool compressed.
        assert_eq!(
            encoding_of("assets/report.json.gz"),
            crate::hash::Encoding::Identity
        );

        let e = &c_of("manifests/7.1.0/game.manifest.json.gz");
        assert_eq!(e.encoding, crate::hash::Encoding::Gzip);
        assert_eq!(serde_json::to_value(e).unwrap()["encoding"], "gzip");
    }

    /// Fixture shape: a scratch root holding one plain-text file named `*.gz`.
    /// It is a captured asset, not a document this tool compressed, so the scan
    /// digests the bytes on disk and close-out's A16 sees a healthy tree.
    fn a_plain_file_named_gz_is_digested_as_identity_bytes() {
        let root = scratch("notgzip");
        let body: &[u8] = b"plain bytes, not a gzip stream";
        std::fs::write(root.join("notgzip.gz"), body).unwrap();

        let c = Checksums::scan(&root).unwrap();
        assert_eq!(c.file_count, 1);
        assert_eq!(c.total_bytes, body.len() as u64);
        let e = &c.entries[0];
        assert_eq!(e.path, "notgzip.gz");
        assert_eq!(e.encoding, crate::hash::Encoding::Identity);
        assert_eq!(e.bytes, body.len() as u64);
        assert_eq!(e.md5, hash::md5_hex(body));
        assert_eq!(e.sha256, hash::sha256_hex(body));
        assert_eq!(serde_json::to_value(e).unwrap()["encoding"], "identity");

        // Close-out re-hashes with the stored encoding, so the digest that was
        // written is exactly the digest A16 checks. A green A16 is the whole
        // point: the capture no longer aborts on a `.gz` name.
        assert!(c.findings(&root).is_empty(), "{:?}", c.findings(&root));
        let (ok, detail) = c.a16(&root);
        assert!(ok, "{detail}");
        assert!(detail.contains("re-hashed"), "{detail}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Fixture shape: a real gzip stream at a captured-looking `assets/pack.gz`
    /// path. `digest_file` still honours an explicit `Gzip` (the manifest writer's
    /// case), but the scan classifies this captured asset as `Identity` and
    /// digests the bytes on disk, not the decompressed body.
    fn a_gzip_asset_is_digested_as_on_disk_bytes_unless_gzip_is_explicit() {
        let root = scratch("realgzip");
        let body: &[u8] = b"the decompressed document";
        let stored = hash::gzip(body).unwrap();
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::write(root.join("assets/pack.gz"), &stored).unwrap();

        // The explicit-encoding path is unchanged: told `Gzip`, `digest_file`
        // streams through the decoder and digests the body.
        let e = digest_file(&root.join("assets/pack.gz"), crate::hash::Encoding::Gzip).unwrap();
        assert_eq!(e.bytes, body.len() as u64);
        assert_eq!(e.md5, hash::md5_hex(body));
        assert_eq!(e.sha256, hash::sha256_hex(body));
        assert_eq!(e.encoding, crate::hash::Encoding::Gzip);

        // The scan decides for itself, and a captured `.gz` asset is plain bytes.
        let c = Checksums::scan(&root).unwrap();
        assert_eq!(c.entries[0].path, "assets/pack.gz");
        assert_eq!(c.entries[0].encoding, crate::hash::Encoding::Identity);
        assert_eq!(c.entries[0].bytes, stored.len() as u64);
        assert_eq!(c.entries[0].md5, hash::md5_hex(&stored));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A synthetic entry, for the assertions that need a file that was never written.
    fn c_of(rel_path: &str) -> FileEntry {
        FileEntry {
            path: rel_path.to_string(),
            bytes: 4,
            md5: hash::md5_hex(b"body"),
            sha256: hash::sha256_hex(b"body"),
            encoding: encoding_of(rel_path),
        }
    }

    /// Everything a `ManifestInput` borrows, owned, so a test can build one
    /// without a lifetime puzzle.
    ///
    /// Spelled out field by field rather than derived, on purpose: a fixture
    /// assembled from `Default` would quietly follow every default a future edit
    /// introduces, and the point of these tests is to pin the document's shape
    /// rather than let it drift.
    struct Fixture {
        versions: crate::config::VersionPair,
        selection: crate::select::Selection,
        index: crate::blobs::ChunkIndex,
        biz: crate::biz::Biz,
        endpoints: crate::biz::Endpoints<'static>,
        diff_tags: Vec<String>,
        audio: Vec<String>,
        fields: Vec<String>,
        argv: crate::cli::RecordedArgv,
        diffs: Vec<crate::manifest::diff::FieldDiff>,
    }

    impl Fixture {
        fn new() -> Self {
            Fixture {
                versions: crate::config::VersionPair {
                    old: crate::config::VersionRef {
                        tag: "7.0.0".to_string(),
                        build_id: "oldbuild".to_string(),
                        source: "diff_tags[0]".to_string(),
                    },
                    new: crate::config::VersionRef {
                        tag: "7.1.0".to_string(),
                        build_id: "newbuild".to_string(),
                        source: "main.tag".to_string(),
                    },
                    diff_tags: vec!["7.1.1".to_string(), "7.1.2".to_string()],
                },
                selection: crate::select::Selection {
                    admitted: Vec::new(),
                    rejected: Vec::new(),
                    forced_skipped: Vec::new(),
                    forced_unscored: Vec::new(),
                    matrix: Vec::new(),
                    bytes_admitted: 0,
                    budget: crate::select::Budget::capped(10_000),
                },
                index: crate::blobs::ChunkIndex {
                    schema_version: crate::SCHEMA_VERSION,
                    blobs: Vec::new(),
                    sets: BTreeMap::new(),
                },
                biz: crate::biz::Biz::resolve(crate::cli::Biz::Hk4eGlobal),
                endpoints: crate::biz::Endpoints::owned(
                    "https://hyp.example".to_string(),
                    "https://sophon.example".to_string(),
                ),
                // Two tags as served, neither of them either half of the pair, so
                // the document cannot source `diff_tags` out of `versions`.
                diff_tags: vec!["7.1.1".to_string(), "7.1.2".to_string()],
                audio: vec!["audio_1".to_string()],
                fields: vec!["game".to_string()],
                argv: crate::cli::recorded_argv(["gircap".into(), "capture".into()]),
                // `common + added` is what `selection_pool.manifest_entries`
                // records, so a fixture with real counts is what pins that
                // arithmetic. Zeros would pass either way and so would say
                // nothing about it.
                diffs: vec![crate::manifest::diff::FieldDiff {
                    field: "game".to_string(),
                    counts: crate::manifest::diff::FieldCounts {
                        common: 40,
                        identical: 25,
                        added: 3,
                        removed: 7,
                    },
                    scores: Vec::new(),
                    rows: Vec::new(),
                    pool: crate::manifest::diff::ReusePool::default(),
                }],
            }
        }

        fn input(&self) -> ManifestInput<'_> {
            ManifestInput {
                // A fixed instant, so `capture.id` and `captured_at` are the same
                // on every run and can be asserted against literally.
                started: chrono::DateTime::parse_from_rfc3339("2026-01-02T03:04:05Z")
                    .expect("fixture instant")
                    .with_timezone(&chrono::Utc),
                biz: &self.biz,
                endpoints: &self.endpoints,
                versions: &self.versions,
                diff_tags: &self.diff_tags,
                audio: &self.audio,
                fields: &self.fields,
                gzip_threshold: 1024,
                max_decompressed_bytes: crate::config::DEFAULT_MAX_DECOMPRESSED_BYTES,
                diffs: &self.diffs,
                selection: &self.selection,
                index: &self.index,
                bytes_downloaded: 4_096,
                argv: &self.argv,
                complete: true,
            }
        }
    }

    fn entry(path: &str, bytes: u64) -> FileEntry {
        FileEntry {
            path: path.to_string(),
            bytes,
            md5: "0".repeat(32),
            sha256: "0".repeat(64),
            encoding: hash::Encoding::Identity,
        }
    }

    fn the_manifest_is_whole_when_build_manifest_returns_it() {
        // **The invariant that `files: Vec::new()` broke.** The assertion is
        // deliberately not "the caller filled it in". It is that the returned
        // document is *already* correct, leaving no second step that could be
        // forgotten, skipped, or reordered past something that reads the document.
        let f = Fixture::new();
        // Uneven, and deliberately not summing to a round number: 1 + 2 048 + 33
        // = 2 082, which a hardcoded total would not match by accident.
        let files = vec![
            entry("a/one.bin", 1),
            entry("b/two.bin", 2_048),
            entry("c", 33),
        ];

        let m = build_manifest(&f.input(), &files).expect("manifest");

        assert_eq!(
            m.files.len(),
            files.len(),
            "files[] came back empty or short: the document is not whole on return"
        );
        for (got, want) in m.files.iter().zip(files.iter()) {
            assert_eq!(got.path, want.path);
            assert_eq!(got.bytes, want.bytes);
        }
        // Summed from the listing rather than carried beside it, so the two
        // cannot disagree about how big the bundle is.
        assert_eq!(m.totals.bytes_on_disk, 2_082);
        assert_eq!(
            m.totals.bytes_on_disk,
            m.files.iter().map(|f| f.bytes).sum::<u64>()
        );
    }

    fn a_non_default_decompression_ceiling_is_carried_into_the_manifest() {
        // The ceiling is a recorded input, not a derived value: the number every
        // decode in the bundle was bounded by. A raised ceiling must survive the
        // plan -> ManifestInput -> MANIFEST.json path unchanged rather than be
        // silently replaced by the default on read. The flag -> plan step is
        // pinned separately in `src/config/tests.rs`; this pins the last copy.
        let f = Fixture::new();
        let mut input = f.input();
        input.max_decompressed_bytes = 123_456;
        let m = build_manifest(&input, &[]).expect("manifest");
        assert_eq!(m.max_decompressed_bytes, 123_456);
    }

    fn an_empty_listing_yields_a_zero_total_rather_than_an_unset_one() {
        // The other half of the same invariant. A run that admitted nothing still
        // produces a document; the question is whether "no files" reads as "zero
        // bytes" or as "not counted yet". Both readings are now distinct, so the
        // document cannot pass while being ambiguous about which it means.
        let f = Fixture::new();
        let m = build_manifest(&f.input(), &[]).expect("manifest");
        assert!(
            m.files.is_empty(),
            "an empty listing must stay empty, not pick up rows"
        );
        assert_eq!(m.totals.bytes_on_disk, 0);
        assert_eq!(
            m.totals.bytes_downloaded, 4_096,
            "the download total is a separate measurement and must survive"
        );
    }

    fn one_byte_of_the_listing_moves_the_total_by_exactly_one_byte() {
        // Pins that the total is a *sum* - not a constant, and not a count. If a
        // future edit sourced it from somewhere else, the chunk index or
        // `log.bytes_in()` say, this is the test that catches it: the listing
        // and the download total are deliberately different numbers here.
        let f = Fixture::new();
        let one = build_manifest(&f.input(), &[entry("a", 100)])
            .expect("manifest")
            .totals
            .bytes_on_disk;
        let two = build_manifest(&f.input(), &[entry("a", 101)])
            .expect("manifest")
            .totals
            .bytes_on_disk;
        assert_eq!(one, 100);
        assert_eq!(two, 101);
        assert_ne!(
            one, 4_096,
            "the fixture's byte total must not coincide with bytes_downloaded"
        );
    }

    fn manifest_with(rows: &[(&str, &str)]) -> Manifest {
        let f = Fixture::new();
        let mut m = build_manifest(&f.input(), &[]).expect("manifest");
        m.matrix = rows
            .iter()
            .map(|(class, status)| ManifestMatrixRow {
                class: (*class).into(),
                status: (*status).into(),
                capture_id: None,
                path: None,
                matching_field: None,
                covered_by: None,
                also_satisfies: None,
                reason: None,
                candidates_considered: Some(0),
            })
            .collect();
        m
    }

    fn complete_rows() -> Vec<(&'static str, &'static str)> {
        crate::select::Class::ALL
            .iter()
            .map(|c| (c.id(), "unavailable"))
            .collect()
    }

    fn a17_accepts_a_complete_matrix() {
        // The positive half: a matrix with exactly the six required classes, each
        // once, is what every real capture writes.
        let (ok, detail) = manifest_with(&complete_rows()).a17();
        assert!(ok, "{detail}");
        assert!(detail.contains("6 classes"), "{detail}");
    }

    fn a17_rejects_a_five_row_matrix_naming_the_missing_class() {
        // **O2.** A17 iterated the rows it was given and never compared them
        // with `Class::ALL`, so deleting one row left a green A17 whose detail
        // said "5 classes". Completeness is the assertion's whole job.
        let mut rows = complete_rows();
        rows.retain(|(class, _)| *class != "added");
        let (ok, detail) = manifest_with(&rows).a17();
        assert!(!ok, "a five-row matrix must not pass A17");
        assert!(
            detail.contains("added"),
            "the missing class is named: {detail}"
        );
        assert!(detail.contains("missing"), "{detail}");
    }

    fn a17_rejects_an_unknown_class_even_beside_the_required_six() {
        // A row for a class that does not exist is not a substitute for the six:
        // it must be reported itself, not silently carried as an extra row.
        let mut rows = complete_rows();
        rows.push(("bogus", "captured"));
        let (ok, detail) = manifest_with(&rows).a17();
        assert!(!ok, "an unknown class must not pass A17");
        assert!(detail.contains("bogus"), "{detail}");
        assert!(
            detail.contains("required classes"),
            "the detail names the valid set: {detail}"
        );
    }

    fn a17_rejects_a_lone_unknown_class() {
        // The review's minimal reproducer: a matrix of one invented class used
        // to report "(1 classes, each present and in an acceptable state)".
        let (ok, detail) = manifest_with(&[("bogus", "captured")]).a17();
        assert!(!ok, "{detail}");
        assert!(detail.contains("bogus"), "{detail}");
    }

    fn a17_still_rejects_a_duplicate_class() {
        let mut rows = complete_rows();
        rows.push(("reuse_in_place", "captured"));
        let (ok, detail) = manifest_with(&rows).a17();
        assert!(!ok, "a duplicated class must not pass A17");
        assert!(detail.contains("reuse_in_place"), "{detail}");
        assert!(detail.contains("twice"), "{detail}");
    }

    #[test]
    fn index_assertion_cases() {
        // Each original case runs under its own label so a failure still names
        // the premise it checked; one process replaces 33 spawns.
        check_case(
            "digesting_a_file_matches_hashing_its_bytes",
            digesting_a_file_matches_hashing_its_bytes,
        );
        check_case(
            "the_gzip_decision_and_the_recorded_encoding_agree",
            the_gzip_decision_and_the_recorded_encoding_agree,
        );
        check_case(
            "a_file_exactly_one_block_long_digests_correctly",
            a_file_exactly_one_block_long_digests_correctly,
        );
        check_case(
            "digest_buffer_size_does_not_change_identity_or_gzip_digests",
            digest_buffer_size_does_not_change_identity_or_gzip_digests,
        );
        check_case(
            "an_oversized_gzip_is_refused_rather_than_hashed_without_bound",
            an_oversized_gzip_is_refused_rather_than_hashed_without_bound,
        );
        check_case(
            "the_walk_is_sorted_and_recursive",
            the_walk_is_sorted_and_recursive,
        );
        check_case(
            "canonical_under_root_accepts_inside_and_rejects_outside",
            canonical_under_root_accepts_inside_and_rejects_outside,
        );
        check_case(
            "relative_paths_use_slashes_even_on_windows",
            relative_paths_use_slashes_even_on_windows,
        );
        check_case(
            "rel_matches_the_component_join_byte_for_byte",
            rel_matches_the_component_join_byte_for_byte,
        );
        check_case(
            "checksums_covers_every_file_except_itself",
            checksums_covers_every_file_except_itself,
        );
        check_case(
            "a16_is_green_on_an_untouched_tree",
            a16_is_green_on_an_untouched_tree,
        );
        check_case(
            "a16_scoped_passes_a_clean_document_and_states_its_scope",
            a16_scoped_passes_a_clean_document_and_states_its_scope,
        );
        check_case(
            "a16_scoped_fails_naming_the_rewritten_file_that_changed",
            a16_scoped_fails_naming_the_rewritten_file_that_changed,
        );
        check_case(
            "a16_scoped_fails_naming_a_file_that_appeared_after_the_scan",
            a16_scoped_fails_naming_a_file_that_appeared_after_the_scan,
        );
        check_case(
            "a16_scoped_carries_digests_outside_the_rewritten_list",
            a16_scoped_carries_digests_outside_the_rewritten_list,
        );
        check_case(
            "reusing_digests_gives_the_same_document_as_hashing_everything",
            reusing_digests_gives_the_same_document_as_hashing_everything,
        );
        check_case(
            "a_stale_reuse_is_still_caught_by_a16",
            a_stale_reuse_is_still_caught_by_a16,
        );
        check_case(
            "a_carried_listing_produces_the_same_bytes_as_a_fresh_walk",
            a_carried_listing_produces_the_same_bytes_as_a_fresh_walk,
        );
        check_case(
            "a_carried_listing_still_lets_a16_scoped_catch_a_late_file",
            a_carried_listing_still_lets_a16_scoped_catch_a_late_file,
        );
        check_case(
            "a16_catches_a_file_added_after_the_scan_and_a_file_changed_after_it",
            a16_catches_a_file_added_after_the_scan_and_a_file_changed_after_it,
        );
        check_case(
            "a16_reports_the_first_of_several_digest_mismatches",
            a16_reports_the_first_of_several_digest_mismatches,
        );
        check_case(
            "findings_order_membership_before_rehash",
            findings_order_membership_before_rehash,
        );
        check_case(
            "a16_catches_a_ghost_entry_and_wrong_totals",
            a16_catches_a_ghost_entry_and_wrong_totals,
        );
        check_case(
            "a_crafted_checksums_total_cannot_overflow_or_certify_an_impossible_sum",
            a_crafted_checksums_total_cannot_overflow_or_certify_an_impossible_sum,
        );
        check_case(
            "only_manifest_documents_are_recorded_as_gzip",
            only_manifest_documents_are_recorded_as_gzip,
        );
        check_case(
            "a_plain_file_named_gz_is_digested_as_identity_bytes",
            a_plain_file_named_gz_is_digested_as_identity_bytes,
        );
        check_case(
            "a_gzip_asset_is_digested_as_on_disk_bytes_unless_gzip_is_explicit",
            a_gzip_asset_is_digested_as_on_disk_bytes_unless_gzip_is_explicit,
        );
        check_case(
            "the_manifest_is_whole_when_build_manifest_returns_it",
            the_manifest_is_whole_when_build_manifest_returns_it,
        );
        check_case(
            "a_non_default_decompression_ceiling_is_carried_into_the_manifest",
            a_non_default_decompression_ceiling_is_carried_into_the_manifest,
        );
        check_case(
            "an_empty_listing_yields_a_zero_total_rather_than_an_unset_one",
            an_empty_listing_yields_a_zero_total_rather_than_an_unset_one,
        );
        check_case(
            "one_byte_of_the_listing_moves_the_total_by_exactly_one_byte",
            one_byte_of_the_listing_moves_the_total_by_exactly_one_byte,
        );
        check_case(
            "a17_accepts_a_complete_matrix",
            a17_accepts_a_complete_matrix,
        );
        check_case(
            "a17_rejects_a_five_row_matrix_naming_the_missing_class",
            a17_rejects_a_five_row_matrix_naming_the_missing_class,
        );
        check_case(
            "a17_rejects_an_unknown_class_even_beside_the_required_six",
            a17_rejects_an_unknown_class_even_beside_the_required_six,
        );
        check_case(
            "a17_rejects_a_lone_unknown_class",
            a17_rejects_a_lone_unknown_class,
        );
        check_case(
            "a17_still_rejects_a_duplicate_class",
            a17_still_rejects_a_duplicate_class,
        );
    }

    fn check_case(label: &str, case: fn()) {
        println!("case: {label}");
        case();
    }
}
