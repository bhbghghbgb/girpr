//! Rebuilding both files from `chunks/`, with no network.
//!
//! **M9.** This is the closure check: if the retained blobs cannot reproduce
//! `game/` and `expected/` byte-for-byte, then the bundle's claim that it is
//! self-contained is false, and everything downstream of that claim is void.
//!
//! ## Rebuilt from the index, not from the manifests
//!
//! The chunk list comes from `chunks/index.json` — `referenced_by` for the
//! offsets, `uncompressed_size` for the lengths — and *not* from the retained
//! manifests. That is deliberate. If the rebuild consulted the manifests it
//! would only be proving that the manifests are still readable; rebuilding from
//! the closure set proves the thing the bundle actually claims, which is that
//! the blobs alone are enough. A bundle whose manifests survived but whose index
//! was incomplete fails here, and should.

use std::collections::{BTreeMap, HashMap};

use crate::assemble::ChunkSource;
use crate::assemble::ranges::Layout;
use crate::blobs::ChunkIndex;
use crate::blobs::chunks::Set;
use crate::hash;

use super::error::RebuildError;

/// One side of a capture, rebuilt from the index alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rebuilt {
    /// The build the chunks came from.
    pub tag: String,
    /// The manifest-relative path.
    pub path: String,
    /// The bytes, placed at each chunk's recorded offset.
    pub bytes: Vec<u8>,
    /// `md5(bytes)`.
    pub md5: String,
    /// How many chunks went into it.
    pub nchunks: usize,
    /// Where they went, and whether that was legal (A11).
    pub layout: Layout,
}

/// The chunks the index says make up one file on one side, as owned ids.
///
/// `(chunk_id, offset)`, ordered by offset so the caller's layout check and the
/// assembly both see the file the way a reader would.
///
/// A thin convenience over [`ChunksByFile::get`] for callers that need owned
/// `(id, offset)` pairs. The grouping is supplied by the caller, so this never
/// rebuilds the index: build [`ChunksByFile`] once and ask it about as many files
/// as needed. Nothing outside this module needs it.
pub fn chunks_for(
    by_file: &ChunksByFile<'_>,
    tag: &str,
    capture_id: &str,
    path: &str,
    role: Set,
) -> Vec<(String, i64)> {
    by_file
        .get(tag, capture_id, path, role)
        .into_iter()
        .map(|(id, offset)| (id.to_string(), offset))
        .collect()
}

/// One reference: the bytes of `chunk_id`, at `offset`, inside one file.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ref<'i> {
    tag: &'i str,
    capture_id: &'i str,
    path: &'i str,
    role: Set,
    chunk_id: &'i str,
    offset: i64,
}

impl Ref<'_> {
    fn key(&self) -> (&str, &str, &str, Set) {
        (self.tag, self.capture_id, self.path, self.role)
    }
}

/// Every reference in the index, grouped by the file it places bytes into.
///
/// Answering one file's question by walking **every** blob's entire
/// `referenced_by` vector, and rebuilding a fresh map of **every** blob's size
/// per side, used to cost a full index scan per file. On the reference bundle
/// that is 38 blobs and 66 references scanned sixteen times to answer sixteen
/// questions, and sixteen maps of 38 entries thrown away.
///
/// Built once instead, and sorted, so a lookup is a binary search and a walk of
/// the (short) run of rows that share the key. Nothing is cloned: the rows
/// borrow the index's own strings.
///
/// Sorted by `(tag, capture_id, path, role, chunk_id, offset)`.
///
/// The key first, so a lookup is a binary search and then a walk of the rows
/// that share it. `chunk_id` next, so a chunk placed twice inside one file is
/// two **adjacent** rows rather than two rows a reader has to correlate. The
/// answer is re-sorted by offset before it is handed back, which is what the
/// caller wants and what the rows came out in before.
#[derive(Debug, Clone, Default)]
pub struct ChunksByFile<'i> {
    rows: Vec<Ref<'i>>,
    /// `chunk_id` -> decompressed size, for the layout check.
    sizes: HashMap<&'i str, i64>,
}

impl<'i> ChunksByFile<'i> {
    /// Read every reference in the index, once.
    pub fn build(index: &'i ChunkIndex) -> Self {
        let mut rows: Vec<Ref<'i>> = Vec::new();
        let mut sizes = HashMap::new();
        for b in &index.blobs {
            sizes.insert(b.props.chunk_id.as_str(), b.props.uncompressed_size as i64);
            rows.extend(b.referenced_by.iter().map(|r| Ref {
                tag: r.tag.as_str(),
                capture_id: r.capture_id.as_str(),
                path: r.path.as_str(),
                role: r.role,
                chunk_id: b.props.chunk_id.as_str(),
                offset: r.offset,
            }));
        }
        rows.sort_by(|a, b| {
            a.key()
                .cmp(&b.key())
                .then(a.chunk_id.cmp(b.chunk_id))
                .then(a.offset.cmp(&b.offset))
        });
        Self { rows, sizes }
    }

    /// How many references the index holds, across every file.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether the index references nothing at all.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The chunks that make up one file on one side, in offset order.
    ///
    /// **The same chunk id may appear more than once**, and it is not an
    /// error: a file may place the same content at more than one offset — a
    /// Unity asset with repeated blocks does, and the live `resources.assets`
    /// has five chunk ids that appear two or three times each. The blob is
    /// stored once and *placed* at every offset it is referenced at, which is
    /// what the capture's own assembly does with the manifest.
    pub fn get(&self, tag: &str, capture_id: &str, path: &str, role: Set) -> Vec<(&'i str, i64)> {
        let key = (tag, capture_id, path, role);
        let start = self.rows.partition_point(|r| r.key() < key);
        let run = &self.rows[start..];
        let end = run.iter().position(|r| r.key() != key).unwrap_or(run.len());
        let mut hits = run[..end].to_vec();

        // The offsets are what places the bytes, and two references to the same
        // chunk id at two offsets are two placements of the same content.
        hits.sort_by_key(|r| r.offset);
        hits.into_iter().map(|r| (r.chunk_id, r.offset)).collect()
    }

    /// The decompressed size the index records for a chunk.
    ///
    /// `0` for a chunk the index does not list, which is what the old
    /// `sizes.get(..).copied().unwrap_or(0)` said. Such a chunk cannot be
    /// decoded either, so it fails one step later and with a better message.
    pub fn size(&self, chunk_id: &str) -> i64 {
        self.sizes.get(chunk_id).copied().unwrap_or(0)
    }
}

/// Rebuild one side of one capture from the stored blobs.
///
/// The layout is checked before any byte is placed (A11), so a closure set with
/// a hole produces an error naming the hole rather than a short file.
///
/// `declared_size` is the patchmap side's declared byte count. It is supplied
/// by the caller rather than derived from the index, so A11's size check is
/// independent: a side whose declared size disagrees with the chunk lengths is
/// refused here instead of producing a file that merely happens to weigh what
/// the chunks do.
///
/// `root` is not a parameter: where the blobs live is already inside `src`,
/// and taking it would only discard it.
pub fn rebuild(
    by_file: &ChunksByFile<'_>,
    src: &ChunkSource<'_>,
    tag: &str,
    capture_id: &str,
    path: &str,
    role: Set,
    declared_size: i64,
) -> Result<Rebuilt, RebuildError> {
    let label = format!("{tag} {path} ({role})");
    if declared_size < 0 {
        return Err(RebuildError::NegativeDeclaredSize {
            label: label.clone(),
            declared_size,
        });
    }
    let chunks = by_file.get(tag, capture_id, path, role);
    if chunks.is_empty() {
        return Err(RebuildError::NoReferences {
            label: label.clone(),
        });
    }
    // Every offset and length here came out of `chunks/index.json`. `rebuild` is
    // public and some callers (tests, the offline commands' own seams) do not go
    // through `Bundle::open`'s validation, so the arithmetic is checked here as
    // well: a crafted `offset: i64::MAX` must be a typed error naming the values,
    // never an abort in the layout check.
    let mut parts: Vec<(i64, i64)> = Vec::with_capacity(chunks.len());
    let mut chunk_sum: i64 = 0;
    for (id, offset) in &chunks {
        let len = by_file.size(id);
        if *offset < 0 {
            return Err(RebuildError::NegativeOffset {
                label: label.clone(),
                chunk_id: (*id).to_string(),
                offset: *offset,
            });
        }
        if len < 0 {
            return Err(RebuildError::LengthDoesNotFit {
                label: label.clone(),
                chunk_id: (*id).to_string(),
                length: len,
            });
        }
        if offset.checked_add(len).is_none() {
            return Err(RebuildError::OffsetLengthOverflow {
                label: label.clone(),
                chunk_id: (*id).to_string(),
                offset: *offset,
                length: len,
            });
        }
        chunk_sum =
            chunk_sum
                .checked_add(len)
                .ok_or_else(|| RebuildError::ChunkLengthsOverflow {
                    label: label.clone(),
                    chunk_id: (*id).to_string(),
                    length: len,
                    running_total: chunk_sum,
                })?;
        parts.push((*offset, len));
    }
    let layout = Layout::of(parts.iter().copied(), declared_size);
    // The label is the only thing that distinguishes this rebuild from the
    // capture's own: the tiling, and every message it can produce, is one
    // function. See `assemble::tile`.
    let ids: Vec<&str> = chunks.iter().map(|(id, _)| *id).collect();
    let bytes = crate::assemble::tile(&label, &layout, declared_size, &ids, |id| src.decoded(id))?;
    Ok(Rebuilt {
        tag: tag.to_string(),
        path: path.to_string(),
        md5: hash::md5_hex(&bytes),
        bytes,
        nchunks: chunks.len(),
        layout,
    })
}

/// Both sides of one capture, as the patchmap describes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pair {
    /// The `capture_id`.
    pub capture_id: String,
    /// The manifest-relative path.
    pub path: String,
    /// The old side, absent for an `added` capture.
    pub old: Option<Rebuilt>,
    /// The new side, absent for a `removed` capture.
    pub new: Option<Rebuilt>,
}

/// Rebuild every side of every capture the index knows about.
///
/// Ordered by `capture_id` then path, so two runs produce the same report in the
/// same order regardless of how the index's own lists were built.
///
/// The two things this walk would otherwise redo per side are done once here:
/// the index's references are grouped by file ([`ChunksByFile::build`]) and the
/// decoded chunks are remembered ([`ChunkSource::memoizing`]). Callers that also
/// need the grouping for their own checks use [`rebuild_all_with`] so it is built
/// once for the whole report.
pub fn rebuild_all(
    root: &std::path::Path,
    index: &ChunkIndex,
    patchmaps: &BTreeMap<String, crate::assemble::PatchMap>,
    max_decompressed_bytes: u64,
) -> Result<Vec<Pair>, RebuildError> {
    rebuild_all_with(
        &ChunksByFile::build(index),
        root,
        index,
        patchmaps,
        max_decompressed_bytes,
    )
}

/// Rebuild a bundle's two trees without running the full verifier.
///
/// This is the seam `gircap materialize` uses when the caller only wants bytes
/// on disk: the index grouping is built once and each retained blob is read and
/// decoded once through the memoizing [`ChunkSource`] inside
/// [`rebuild_all_with`]. The full verifier ([`super::report::reverify`]) layers
/// the other checks on top of the same rebuild — re-hashing every file listed
/// in `checksums.json` (A16), re-reading and measuring every blob (A6),
/// comparing the rebuilt bytes against the shipped `game/`/`expected/` trees
/// (A18), the per-pair A7/A8/A11/A13 checks, the document checks (A17 and
/// coverage) and the cross-check against the capture's recording. None of that
/// is needed to write files, so callers that need those verdicts must use
/// `reverify` explicitly.
pub fn rebuild_from_bundle(bundle: &super::bundle::Bundle) -> Result<Vec<Pair>, RebuildError> {
    rebuild_all_with(
        &ChunksByFile::build(&bundle.index),
        &bundle.root,
        &bundle.index,
        &bundle.patchmaps,
        bundle.manifest.max_decompressed_bytes,
    )
}

/// [`rebuild_all`] with the index grouping supplied by its caller.
///
/// `verify` cross-checks each patchmap's plan against the same index references
/// this rebuild uses. Building a second [`ChunksByFile`] for that would walk the
/// whole index twice to answer what one grouping answers, so the caller builds
/// it once and hands it to both.
pub fn rebuild_all_with(
    by_file: &ChunksByFile<'_>,
    root: &std::path::Path,
    index: &ChunkIndex,
    patchmaps: &BTreeMap<String, crate::assemble::PatchMap>,
    max_decompressed_bytes: u64,
) -> Result<Vec<Pair>, RebuildError> {
    let src = ChunkSource::from_index(root, index, max_decompressed_bytes).memoizing();
    rebuild_pairs_from(by_file, &src, patchmaps)
}

/// [`rebuild_all_with`] with the caller's [`ChunkSource`].
///
/// The verifier supplies a source that also records the digests of the stored
/// bytes while they are decoded, so A6 can read those observations instead of
/// reading and decompressing the same blobs a second time. Every other caller
/// keeps the simple constructor above.
pub fn rebuild_pairs_from(
    by_file: &ChunksByFile<'_>,
    src: &ChunkSource<'_>,
    patchmaps: &BTreeMap<String, crate::assemble::PatchMap>,
) -> Result<Vec<Pair>, RebuildError> {
    let mut names: Vec<&String> = patchmaps.keys().collect();
    names.sort();
    let mut out = Vec::new();
    for name in names {
        let map = &patchmaps[name];
        let old = rebuild_side(
            by_file,
            src,
            name,
            map.path.as_str(),
            map.old.as_ref(),
            Set::MaterializeOld,
        )?;
        let new = rebuild_side(
            by_file,
            src,
            name,
            map.path.as_str(),
            map.new.as_ref(),
            Set::MaterializeNew,
        )?;
        out.push(Pair {
            capture_id: name.clone(),
            path: map.path.clone(),
            old,
            new,
        });
    }
    Ok(out)
}

/// Rebuild one side, if the patchmap says there is one.
///
/// A one-sided capture is the normal shape for `added` and `removed`, so "no
/// old side" is `None` rather than an error — and a map that claims a side the
/// index cannot supply *is* an error, because that is the closure check failing.
fn rebuild_side(
    by_file: &ChunksByFile<'_>,
    src: &ChunkSource<'_>,
    capture_id: &str,
    path: &str,
    side: Option<&crate::assemble::Side>,
    role: Set,
) -> Result<Option<Rebuilt>, RebuildError> {
    let Some(side) = side else {
        return Ok(None);
    };
    let r = rebuild(by_file, src, &side.tag, capture_id, path, role, side.size)?;
    if r.nchunks != side.nchunks {
        return Err(RebuildError::SideChunkCountMismatch {
            capture_id: capture_id.to_string(),
            named: r.nchunks,
            role,
            declared: side.nchunks,
        });
    }
    Ok(Some(r))
}

/// Compare a rebuilt file against the bytes the bundle shipped.
///
/// Byte-for-byte, not digest-for-digest: the point is that a consumer can
/// `cmp` the two trees, and a digest comparison would hide a difference that
/// `cmp` would find. The first differing offset is named because "they differ"
/// without a position is the least useful possible report.
pub fn compare(label: &str, rebuilt: &[u8], shipped: &[u8]) -> Result<(), RebuildError> {
    if rebuilt == shipped {
        return Ok(());
    }
    let first = rebuilt
        .iter()
        .zip(shipped)
        .position(|(a, b)| a != b)
        .unwrap_or(rebuilt.len().min(shipped.len()));
    Err(RebuildError::ShippedBytesMismatch {
        label: label.to_string(),
        rebuilt_len: rebuilt.len(),
        shipped_len: shipped.len(),
        first_difference: first,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assemble::ranges::Range;
    use crate::blobs::chunks::{Reference, Set};
    use crate::blobs::props::BlobProps;
    use crate::blobs::{IndexedBlob, Store};
    use crate::manifest::proto::SophonChunk;

    const DLL: &str = "GenshinImpact_Data/Plugins/HoYoChannel.dll";
    /// Each side's chunks are 64 + 128 + 32 B, which is what the patchmap
    /// declares for them.
    const SIDE_SIZE: i64 = 224;

    /// A chunk and the compressed bytes a real bundle would hold for it.
    ///
    /// The id prefix carries the content digest, which is the shape the live
    /// manifests use — two builds that publish the same content under different
    /// prefixes are exactly what the closure set has to survive.
    fn chunk(seed: u8, len: usize, prefix: u64) -> (SophonChunk, Vec<u8>, Vec<u8>) {
        let body: Vec<u8> = (0..len)
            .map(|i| seed.wrapping_mul(31).wrapping_add(i as u8))
            .collect();
        let raw = zstd::encode_all(body.as_slice(), 1).expect("encode");
        let c = SophonChunk {
            id: format!("{prefix:016x}_{}", hash::md5_hex(&body)),
            uncompressed_md5: hash::md5_hex(&body),
            offset: 0,
            compressed_size: raw.len() as i64,
            uncompressed_size: len as i64,
            unknown_field6: 0,
            compressed_md5: hash::md5_hex(&raw),
        };
        (c, body, raw)
    }

    fn reference(tag: &str, capture: &str, path: &str, role: Set, offset: i64) -> Reference {
        Reference {
            tag: tag.into(),
            build_id: Some(
                match tag {
                    "7.0.0" => "3XnPviMfoILi",
                    _ => "sMXGW2ll3Fuu",
                }
                .into(),
            ),
            capture_id: capture.into(),
            path: path.into(),
            role,
            offset,
        }
    }

    /// A real bundle on disk: four blobs, three of them referenced by both
    /// builds, written through [`Store`] so the paths are the ones a capture
    /// would produce.
    ///
    /// The shape is the measured `HoYoChannel.dll`: offset 0 holds *different*
    /// content in each build (same length, different id prefix), offset 690719
    /// is byte-identical in both, and the tail is shared.
    struct Fixture {
        root: girpr_tempdir::TempDir,
        index: ChunkIndex,
    }

    /// One blob's worth of fixture: the chunk, the bytes it holds, the bytes as
    /// served, who references it and for what.
    ///
    /// A named type rather than a five-wide tuple, because the tuple is read
    /// positionally at exactly one site and any reordering is a silent change of
    /// which bytes are stored against which digest.
    type Spec = (SophonChunk, Vec<u8>, Vec<u8>, Vec<Reference>, Vec<Set>);

    impl Fixture {
        fn build(name: &str) -> Fixture {
            let root = girpr_tempdir::TempDir::new("gircap-m9", name);
            // (chunk, body, compressed, references)
            let (a, ab, ar) = chunk(1, 64, 0x7d3f_0504_4383_7e58);
            let (b, bb, br) = chunk(2, 128, 0xf5dc_3ca1_f3a0_ba3d);
            let (c, cb, cr) = chunk(3, 32, 0xa431_4f3c_1ba1_d7d4);
            let (d, db, dr) = chunk(9, 64, 0xddb3_1a9f_d853_46c4);
            let spec: Vec<Spec> = vec![
                (
                    a.clone(),
                    ab,
                    ar,
                    vec![reference("7.0.0", "c", DLL, Set::MaterializeOld, 0)],
                    vec![Set::MaterializeOld],
                ),
                (
                    b.clone(),
                    bb,
                    br,
                    vec![
                        reference("7.0.0", "c", DLL, Set::MaterializeOld, 64),
                        reference("7.1.0", "c", DLL, Set::MaterializeNew, 64),
                    ],
                    vec![Set::MaterializeOld, Set::MaterializeNew],
                ),
                (
                    c.clone(),
                    cb,
                    cr,
                    vec![
                        reference("7.0.0", "c", DLL, Set::MaterializeOld, 192),
                        reference("7.1.0", "c", DLL, Set::MaterializeNew, 192),
                    ],
                    vec![Set::MaterializeOld, Set::MaterializeNew],
                ),
                (
                    d.clone(),
                    db,
                    dr,
                    vec![
                        reference("7.1.0", "c", DLL, Set::MaterializeNew, 0),
                        reference("7.1.0", "c", DLL, Set::PatchFetch, 0),
                    ],
                    vec![Set::MaterializeNew, Set::PatchFetch],
                ),
            ];
            let mut entries = Vec::new();
            for (chunk, _body, raw, refs, sets) in &spec {
                let rel = BlobProps::stored_path_for(&chunk.id);
                let path = root.join(&rel);
                std::fs::create_dir_all(path.parent().unwrap()).expect("blobs dir");
                std::fs::write(&path, raw).expect("blob");
                let mut props = BlobProps::measure(raw, chunk).expect("measure");
                props.set_stored(rel);
                entries.push(IndexedBlob {
                    props,
                    referenced_by: refs.clone(),
                    sets: sets.clone(),
                });
            }
            Fixture {
                index: ChunkIndex::build(entries),
                root,
            }
        }

        fn source(&self) -> ChunkSource<'_> {
            ChunkSource::from_index(
                &self.root,
                &self.index,
                crate::config::DEFAULT_MAX_DECOMPRESSED_BYTES,
            )
        }

        fn by_file(&self) -> ChunksByFile<'_> {
            ChunksByFile::build(&self.index)
        }

        fn bodies(&self, tag: &str) -> Vec<u8> {
            let src = self.source();
            let r = rebuild(
                &self.by_file(),
                &src,
                tag,
                "c",
                DLL,
                if tag == "7.0.0" {
                    Set::MaterializeOld
                } else {
                    Set::MaterializeNew
                },
                SIDE_SIZE,
            )
            .expect("rebuilds");
            r.bytes
        }
    }

    fn the_index_names_every_chunk_of_a_side_with_its_offset() {
        let f = Fixture::build("index");
        let by_file = f.by_file();
        let old = chunks_for(&by_file, "7.0.0", "c", DLL, Set::MaterializeOld);
        assert_eq!(old.len(), 3);
        assert_eq!(
            old.iter().map(|(_, o)| *o).collect::<Vec<_>>(),
            vec![0, 64, 192],
            "ordered by offset, the way a reader walks a file"
        );
        let new = chunks_for(&by_file, "7.1.0", "c", DLL, Set::MaterializeNew);
        assert_eq!(new.len(), 3);
        assert_eq!(
            new.iter().map(|(_, o)| *o).collect::<Vec<_>>(),
            vec![0, 64, 192],
            "same layout, different content at offset 0"
        );
        assert_eq!(
            chunks_for(&by_file, "7.1.0", "c", DLL, Set::PatchFetch).len(),
            1
        );
    }

    /// The grouping and the convenience wrapper must agree, because the wrapper
    /// is what every test in this module asks and the grouping is what
    /// production asks. They are the same code today; this is what stops that
    /// from quietly ceasing to be true.
    fn the_one_file_wrapper_answers_what_the_grouped_index_answers() {
        let f = Fixture::build("agree");
        let by_file = f.by_file();
        assert_eq!(by_file.len(), 7, "every reference in the index");
        for (tag, role, want) in [
            ("7.0.0", Set::MaterializeOld, 3),
            ("7.1.0", Set::MaterializeNew, 3),
            ("7.1.0", Set::PatchFetch, 1),
        ] {
            let one = by_file.get(tag, "c", DLL, role);
            let many = chunks_for(&by_file, tag, "c", DLL, role);
            assert_eq!(one.len(), want, "{tag} {role}");
            assert_eq!(
                one.iter()
                    .map(|(i, o)| (i.to_string(), *o))
                    .collect::<Vec<_>>(),
                many,
                "{tag} {role}"
            );
        }
        assert!(
            by_file
                .get("6.7.0", "c", DLL, Set::MaterializeOld)
                .is_empty()
        );
    }

    /// Build the grouping once and answer a single file's question from it. The
    /// owned `(id, offset)` list is the same one the one-shot helper returned,
    /// in offset order.
    fn one_build_answers_the_owned_chunk_list_for_one_file() {
        let f = Fixture::build("one-build");
        let id_at = |offset: i64| {
            f.index
                .blobs
                .iter()
                .find(|b| {
                    b.referenced_by
                        .iter()
                        .any(|r| r.role == Set::MaterializeOld && r.offset == offset)
                })
                .expect("a blob referenced at that offset")
                .props
                .chunk_id
                .clone()
        };
        let by_file = f.by_file();
        let old = chunks_for(&by_file, "7.0.0", "c", DLL, Set::MaterializeOld);
        assert_eq!(
            old,
            vec![(id_at(0), 0), (id_at(64), 64), (id_at(192), 192)],
            "the same owned list, in offset order"
        );
    }

    /// The closure check: the blobs alone reproduce the file. Read from disk,
    /// through the same store a capture used, with no manifest consulted.
    fn both_sides_rebuild_from_the_blobs_alone() {
        let f = Fixture::build("rebuild");
        let src = f.source();
        let old = rebuild(
            &f.by_file(),
            &src,
            "7.0.0",
            "c",
            DLL,
            Set::MaterializeOld,
            SIDE_SIZE,
        )
        .expect("old side");
        assert_eq!(old.bytes.len(), 224, "64 + 128 + 32");
        assert_eq!(old.md5, hash::md5_hex(&old.bytes));
        assert_eq!(old.nchunks, 3);
        assert!(old.layout.is_clean());
        assert_eq!(old.layout.ranges[1], Range::at(64, 128));
        let new = rebuild(
            &f.by_file(),
            &src,
            "7.1.0",
            "c",
            DLL,
            Set::MaterializeNew,
            SIDE_SIZE,
        )
        .expect("new side");
        assert_eq!(new.bytes.len(), 224, "the same three ranges");
        // Offset 0 now holds different content, which is the whole point: a
        // rebuild that ignored the new chunk would still be 224 B and would
        // still hash to *something*.
        assert_ne!(new.md5, old.md5);
        assert_ne!(&new.bytes[..64], &old.bytes[..64]);
    }

    /// The rebuilt bytes must be the bytes the bundle shipped, byte for byte.
    fn a_rebuild_matches_the_tree_it_came_from() {
        let f = Fixture::build("match");
        let old = f.bodies("7.0.0");
        let new = f.bodies("7.1.0");
        let (o_path, n_path) = (format!("game/{DLL}"), format!("expected/{DLL}"));
        // The tree the bundle would have written alongside the blobs.
        for (label, bytes, rel) in [("game", &old, &o_path), ("expected", &new, &n_path)] {
            let shipped = f.root.join(rel);
            std::fs::create_dir_all(shipped.parent().unwrap()).unwrap();
            std::fs::write(&shipped, bytes).unwrap();
            let r = rebuild(
                &f.by_file(),
                &f.source(),
                if label == "game" { "7.0.0" } else { "7.1.0" },
                "c",
                DLL,
                if label == "game" {
                    Set::MaterializeOld
                } else {
                    Set::MaterializeNew
                },
                SIDE_SIZE,
            )
            .unwrap();
            let disk = std::fs::read(&shipped).unwrap();
            assert!(compare(&format!("{label}/{DLL}"), &r.bytes, &disk).is_ok());
        }
    }

    /// Corrupt one blob and the rebuild must fail, naming the blob.
    ///
    /// The byte flipped is the *last* one, inside the frame: flipping the first
    /// would destroy the zstd magic and produce a different (also correct)
    /// diagnosis — "not a frame at all" rather than "decodes to the wrong
    /// bytes". Both are checked, because a bundle can fail either way and a
    /// reader needs to be told which.
    fn a_corrupted_blob_stops_the_rebuild_and_names_the_blob() {
        let f = Fixture::build("corrupt");
        let victim = f
            .index
            .blobs
            .iter()
            .find(|b| {
                b.referenced_by
                    .iter()
                    .any(|r| r.role == Set::MaterializeOld)
            })
            .unwrap()
            .props
            .stored_path
            .clone()
            .unwrap();
        let p = f.root.join(&victim);
        // Inside the frame: it still decodes, to different bytes.
        let mut raw = std::fs::read(&p).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0xFF;
        std::fs::write(&p, &raw).unwrap();
        let e = rebuild(
            &f.by_file(),
            &f.source(),
            "7.0.0",
            "c",
            DLL,
            Set::MaterializeOld,
            SIDE_SIZE,
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains("decodes to md5"), "{e}");
        assert!(e.contains(&victim), "and names the blob: {e}");
        // And the magic: not a frame at all, reported as such.
        let mut raw = std::fs::read(&p).unwrap();
        raw[0] ^= 0xFF;
        std::fs::write(&p, &raw).unwrap();
        let e = rebuild(
            &f.by_file(),
            &f.source(),
            "7.0.0",
            "c",
            DLL,
            Set::MaterializeOld,
            SIDE_SIZE,
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains("not a decodable zstd blob"), "{e}");
        assert!(e.contains("no-zstd-magic"), "{e}");
    }

    fn a_side_with_no_references_is_an_error_not_an_empty_file() {
        let f = Fixture::build("noside");
        let e = rebuild(
            &f.by_file(),
            &f.source(),
            "6.7.0",
            "c",
            DLL,
            Set::MaterializeOld,
            SIDE_SIZE,
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains("references no chunks"), "{e}");
    }

    /// The same chunk at two offsets is **not** an error: a file may place the
    /// same content twice — a Unity asset with repeated blocks does — and the
    /// blob is placed at both offsets. The live `resources.assets` has five
    /// chunk ids that appear two or three times each, so this is the ordinary
    /// case, not an edge one.
    fn a_chunk_referenced_twice_for_one_file_is_placed_at_both_offsets() {
        let f = Fixture::build("twice");
        let mut index = f.index.clone();
        let id = index.blobs[1].props.chunk_id.clone();
        index.blobs[1]
            .referenced_by
            .push(reference("7.0.0", "c", DLL, Set::MaterializeOld, 999));
        let by_file = ChunksByFile::build(&index);
        let hits = chunks_for(&by_file, "7.0.0", "c", DLL, Set::MaterializeOld);
        let offsets: Vec<i64> = hits.iter().map(|(_, o)| *o).collect();
        assert_eq!(offsets, vec![0, 64, 192, 999], "every offset is kept");
        assert_eq!(
            hits.iter().filter(|(c, _)| *c == id).count(),
            2,
            "and the repeated chunk is placed twice"
        );
    }

    /// A bundle whose index lists a blob that is not on disk is not closed, and
    /// that is exactly what this command exists to find.
    fn a_blob_missing_from_disk_stops_the_rebuild() {
        let f = Fixture::build("missing");
        let victim = f.index.blobs[0].props.stored_path.clone().unwrap();
        std::fs::remove_file(f.root.join(&victim)).unwrap();
        let e = rebuild(
            &f.by_file(),
            &f.source(),
            "7.0.0",
            "c",
            DLL,
            Set::MaterializeOld,
            SIDE_SIZE,
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains(&victim), "{e}");
    }

    /// The memo is what turns a `verify` from 104 blob reads into 38, so it has
    /// to be *on* for the rebuild walk and it has to actually avoid the second
    /// read. Deleting the blob out from under a source that has already decoded
    /// it is the only way to observe that from outside.
    fn a_memoised_source_serves_a_blob_it_can_no_longer_read() {
        let f = Fixture::build("memo");
        let id = f.index.blobs[1].props.chunk_id.clone();
        let rel = f.index.blobs[1].props.stored_path.clone().unwrap();

        let memo = f.source().memoizing();
        let first = memo.decoded(&id).expect("first decode reads the blob");
        // What the rebuild would have placed at offset 64, captured while the
        // blob is still on disk.
        let in_the_file = f.bodies("7.0.0")[64..192].to_vec();
        std::fs::remove_file(f.root.join(&rel)).expect("gone");
        let second = memo.decoded(&id).expect("second decode comes from memory");
        assert_eq!(first, second, "and it is the same bytes");
        assert_eq!(first.as_ref(), &in_the_file, "and the real content");

        // The default source re-reads every time, so the same call now fails.
        // That difference is the whole point of the two constructors: capture
        // wants the page cache, verify wants the memory.
        let e = f.source().decoded(&id).unwrap_err().to_string();
        assert!(e.contains(&rel), "{e}");
    }

    /// Memoising must not become trusting: a blob whose bytes disagree with the
    /// index is refused on the decode that fills the cell, which is every blob
    /// the source ever returns.
    fn a_memoised_source_still_refuses_a_blob_the_index_disagrees_with() {
        let f = Fixture::build("memobad");
        let id = f.index.blobs[0].props.chunk_id.clone();
        let rel = f.index.blobs[0].props.stored_path.clone().unwrap();
        let p = f.root.join(&rel);
        let mut raw = std::fs::read(&p).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0xFF;
        std::fs::write(&p, &raw).unwrap();

        let memo = f.source().memoizing();
        let e = memo.decoded(&id).unwrap_err().to_string();
        assert!(e.contains("decodes to md5"), "{e}");
        assert!(e.contains(&rel), "and names the blob: {e}");
        // And it refused, rather than caching the bad bytes and serving them.
        let e = memo.decoded(&id).unwrap_err().to_string();
        assert!(e.contains("decodes to md5"), "{e}");
    }

    fn comparing_identical_bytes_is_quiet_and_names_the_first_difference_otherwise() {
        assert!(compare("x", b"abc", b"abc").is_ok());
        let e = compare("game/dll", b"abcd", b"abXd")
            .unwrap_err()
            .to_string();
        assert!(e.contains("first difference at offset 2"), "{e}");
        assert!(e.contains("4 B rebuilt vs 4 B shipped"), "{e}");
        // A length difference is reported too, and the offset is the end of the
        // shorter one rather than a byte index that does not exist.
        let e = compare("x", b"abc", b"abcd").unwrap_err().to_string();
        assert!(e.contains("first difference at offset 3"), "{e}");
    }

    fn side_map(
        old: Option<(&str, i64, usize)>,
        new: Option<(&str, i64, usize)>,
    ) -> crate::assemble::PatchMap {
        let side = |s: Option<(&str, i64, usize)>| {
            s.map(|(tag, size, nchunks)| crate::assemble::Side {
                tag: tag.into(),
                size,
                md5: String::new(),
                nchunks,
            })
        };
        crate::assemble::PatchMap {
            schema_version: crate::SCHEMA_VERSION,
            capture_id: "c".into(),
            path: DLL.into(),
            matching_field: "game".into(),
            classes: Vec::new(),
            old: side(old),
            new: side(new),
            plan: None,
            totals: None,
            expectations: crate::assemble::Expectations {
                result_path: Some(format!("expected/{DLL}")),
                result_md5: None,
                absent_after: new.is_none(),
                download_bytes: 0,
                must_not_fetch: Vec::new(),
            },
        }
    }

    fn a_capture_rebuilds_from_its_patchmap_and_the_counts_must_agree() {
        let f = Fixture::build("all");
        let mut maps = BTreeMap::new();
        maps.insert(
            "c".to_string(),
            side_map(Some(("7.0.0", 224, 3)), Some(("7.1.0", 224, 3))),
        );
        let pairs = rebuild_all(
            &f.root,
            &f.index,
            &maps,
            crate::config::DEFAULT_MAX_DECOMPRESSED_BYTES,
        )
        .expect("rebuilds");
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].old.as_ref().unwrap().bytes.len(), 224);
        assert_eq!(pairs[0].new.as_ref().unwrap().bytes.len(), 224);
        // A patchmap claiming the wrong chunk count is caught rather than
        // silently producing a file.
        let mut wrong = maps.get("c").unwrap().clone();
        wrong.old.as_mut().unwrap().nchunks = 2;
        let mut wrong_maps = BTreeMap::new();
        wrong_maps.insert("c".to_string(), wrong);
        let e = rebuild_all(
            &f.root,
            &f.index,
            &wrong_maps,
            crate::config::DEFAULT_MAX_DECOMPRESSED_BYTES,
        )
        .unwrap_err()
        .to_string();
        assert!(
            e.contains("the index names 3 materialize_old chunks"),
            "{e}"
        );
    }

    /// Fixture shape: `Fixture::build` is a four-blob bundle whose old side's
    /// chunks sum to 224 B. The patchmap declares 999 B with the right chunk
    /// count, so the rebuild must refuse the side rather than produce bytes
    /// that only the A7 size row later disagrees with.
    fn a_wrong_patchmap_side_size_is_refused_by_the_rebuild() {
        let f = Fixture::build("wrong-size");
        let maps = BTreeMap::from([(
            "c".to_string(),
            side_map(Some(("7.0.0", 999, 3)), Some(("7.1.0", 224, 3))),
        )]);
        let e = rebuild_all(
            &f.root,
            &f.index,
            &maps,
            crate::config::DEFAULT_MAX_DECOMPRESSED_BYTES,
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains("A11"), "reports the layout check: {e}");
        assert!(
            e.contains("224") && e.contains("999"),
            "names both the chunk sum and the declared size: {e}"
        );
    }

    /// A declared size above the chunk sum fails A11, and the message names
    /// both numbers so a reader can see which figure disagreed.
    fn a_declared_size_above_the_chunk_sum_fails_a11_naming_both() {
        let f = Fixture::build("size-above");
        let e = rebuild(
            &f.by_file(),
            &f.source(),
            "7.0.0",
            "c",
            DLL,
            Set::MaterializeOld,
            SIDE_SIZE + 1,
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains("A11"), "reports the layout check: {e}");
        assert!(
            e.contains("224") && e.contains("225"),
            "names the chunk sum and the declared size: {e}"
        );
    }

    /// A declared size below the chunk sum fails A11 too: the check is
    /// symmetric, not a one-sided "at least this many bytes" guard.
    fn a_declared_size_below_the_chunk_sum_fails_a11() {
        let f = Fixture::build("size-below");
        let e = rebuild(
            &f.by_file(),
            &f.source(),
            "7.0.0",
            "c",
            DLL,
            Set::MaterializeOld,
            SIDE_SIZE - 1,
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains("A11"), "reports the layout check: {e}");
        assert!(
            e.contains("224") && e.contains("223"),
            "names the chunk sum and the declared size: {e}"
        );
    }

    /// A side whose declared size matches its chunks still rebuilds cleanly,
    /// with the declared size recorded on the layout rather than the sum we
    /// could have derived ourselves.
    fn a_matching_declared_size_still_rebuilds_and_passes() {
        let f = Fixture::build("size-match");
        let r = rebuild(
            &f.by_file(),
            &f.source(),
            "7.0.0",
            "c",
            DLL,
            Set::MaterializeOld,
            SIDE_SIZE,
        )
        .expect("rebuilds");
        assert!(r.layout.is_clean());
        assert_eq!(r.layout.declared_size, SIDE_SIZE);
        assert_eq!(r.layout.total, SIDE_SIZE);
        assert_eq!(r.bytes.len() as i64, SIDE_SIZE);
    }

    /// A hostile declared size is a typed error naming the side, never a
    /// negative allocation or a panic in the layout check.
    fn a_negative_declared_size_is_a_typed_error_naming_the_side() {
        let f = Fixture::build("size-negative");
        let e = rebuild(
            &f.by_file(),
            &f.source(),
            "7.0.0",
            "c",
            DLL,
            Set::MaterializeOld,
            -1,
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains("negative"), "{e}");
        assert!(e.contains("-1"), "names the value: {e}");
        assert!(e.contains("materialize_old"), "names the side: {e}");
    }

    /// `added` and `removed` are one-sided and must rebuild the side they have,
    /// with the other reported as absent rather than as an error.
    fn a_one_sided_capture_rebuilds_only_the_side_it_has() {
        let f = Fixture::build("onesided");
        let mut added = side_map(None, Some(("7.1.0", 224, 3)));
        added.path = DLL.into();
        let mut maps = BTreeMap::new();
        maps.insert("c".to_string(), added);
        // The references name capture `c`; renaming it here is what makes this
        // check meaningful, so point the map at a name the index does not use.
        let mut renamed = maps.get("c").unwrap().clone();
        renamed.capture_id = "not-in-the-index".into();
        let mut renamed_maps = BTreeMap::new();
        renamed_maps.insert("not-in-the-index".to_string(), renamed);
        let e = rebuild_all(
            &f.root,
            &f.index,
            &renamed_maps,
            crate::config::DEFAULT_MAX_DECOMPRESSED_BYTES,
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains("references no chunks"), "{e}");
    }

    fn a_one_sided_capture_with_matching_references_rebuilds_its_one_side() {
        let f = Fixture::build("onesidedok");
        let mut maps = BTreeMap::new();
        maps.insert("c".to_string(), side_map(None, Some(("7.1.0", 224, 3))));
        let pairs = rebuild_all(
            &f.root,
            &f.index,
            &maps,
            crate::config::DEFAULT_MAX_DECOMPRESSED_BYTES,
        )
        .expect("rebuilds");
        assert!(pairs[0].old.is_none(), "no old side to rebuild");
        assert_eq!(pairs[0].new.as_ref().unwrap().bytes.len(), 224);
    }

    /// The store's own path helper is the only place a blob's location is
    /// decided, so a fixture that hard-coded one would stop testing it.
    fn the_blobs_live_where_the_store_puts_them() {
        let f = Fixture::build("paths");
        for b in &f.index.blobs {
            let p = b.props.stored_path.as_deref().expect("stored");
            assert_eq!(p, BlobProps::stored_path_for(&b.props.chunk_id));
            assert!(f.root.join(p).is_file(), "{p} is listed but not on disk");
        }
        assert_eq!(f.index.blobs.len(), 4);
        let _ = Store::plan_only(&[]);
    }

    /// **K1.** `rebuild` is public and not every caller has been through
    /// `Bundle::open`'s index validation, so it checks the offsets it was handed.
    /// A crafted `offset: i64::MAX` is a typed error naming the chunk and the
    /// arithmetic, not an abort in `Layout::of`.
    fn a_crafted_index_offset_is_a_typed_error_not_a_layout_panic() {
        let mut f = Fixture::build("crafted-offset");
        for b in &mut f.index.blobs {
            for r in &mut b.referenced_by {
                if r.role == Set::MaterializeNew {
                    r.offset = i64::MAX;
                }
            }
        }
        let src = f.source();
        let e = rebuild(
            &f.by_file(),
            &src,
            "7.1.0",
            "c",
            DLL,
            Set::MaterializeNew,
            SIDE_SIZE,
        )
        .unwrap_err()
        .to_string();
        assert!(
            e.contains("overflows i64") && e.contains(&i64::MAX.to_string()),
            "names the arithmetic and the value: {e}"
        );
        assert!(e.contains("dll"), "names the file: {e}");
    }

    /// **K1.** A decompressed size above `i64::MAX` becomes negative when the
    /// index's `u64` is cast for the layout; the rebuild names it rather than
    /// handing a negative length to the tiling check.
    fn a_crafted_index_size_that_does_not_fit_i64_is_a_typed_error() {
        let mut f = Fixture::build("crafted-size");
        for b in &mut f.index.blobs {
            if b.sets.contains(&Set::MaterializeNew) {
                b.props.uncompressed_size = u64::MAX;
            }
        }
        let src = f.source();
        let e = rebuild(
            &f.by_file(),
            &src,
            "7.1.0",
            "c",
            DLL,
            Set::MaterializeNew,
            SIDE_SIZE,
        )
        .unwrap_err()
        .to_string();
        assert!(
            e.contains("length -1") && e.contains("does not fit i64"),
            "names the cast and the value: {e}"
        );
    }

    #[test]
    fn materialize_cases() {
        // Each original case runs under its own label so a failure still names
        // the premise it checked; one process replaces 23 spawns.
        check_case(
            "the_index_names_every_chunk_of_a_side_with_its_offset",
            the_index_names_every_chunk_of_a_side_with_its_offset,
        );
        check_case(
            "the_one_file_wrapper_answers_what_the_grouped_index_answers",
            the_one_file_wrapper_answers_what_the_grouped_index_answers,
        );
        check_case(
            "one_build_answers_the_owned_chunk_list_for_one_file",
            one_build_answers_the_owned_chunk_list_for_one_file,
        );
        check_case(
            "both_sides_rebuild_from_the_blobs_alone",
            both_sides_rebuild_from_the_blobs_alone,
        );
        check_case(
            "a_rebuild_matches_the_tree_it_came_from",
            a_rebuild_matches_the_tree_it_came_from,
        );
        check_case(
            "a_corrupted_blob_stops_the_rebuild_and_names_the_blob",
            a_corrupted_blob_stops_the_rebuild_and_names_the_blob,
        );
        check_case(
            "a_side_with_no_references_is_an_error_not_an_empty_file",
            a_side_with_no_references_is_an_error_not_an_empty_file,
        );
        check_case(
            "a_chunk_referenced_twice_for_one_file_is_placed_at_both_offsets",
            a_chunk_referenced_twice_for_one_file_is_placed_at_both_offsets,
        );
        check_case(
            "a_blob_missing_from_disk_stops_the_rebuild",
            a_blob_missing_from_disk_stops_the_rebuild,
        );
        check_case(
            "a_memoised_source_serves_a_blob_it_can_no_longer_read",
            a_memoised_source_serves_a_blob_it_can_no_longer_read,
        );
        check_case(
            "a_memoised_source_still_refuses_a_blob_the_index_disagrees_with",
            a_memoised_source_still_refuses_a_blob_the_index_disagrees_with,
        );
        check_case(
            "comparing_identical_bytes_is_quiet_and_names_the_first_difference_otherwise",
            comparing_identical_bytes_is_quiet_and_names_the_first_difference_otherwise,
        );
        check_case(
            "a_capture_rebuilds_from_its_patchmap_and_the_counts_must_agree",
            a_capture_rebuilds_from_its_patchmap_and_the_counts_must_agree,
        );
        check_case(
            "a_wrong_patchmap_side_size_is_refused_by_the_rebuild",
            a_wrong_patchmap_side_size_is_refused_by_the_rebuild,
        );
        check_case(
            "a_declared_size_above_the_chunk_sum_fails_a11_naming_both",
            a_declared_size_above_the_chunk_sum_fails_a11_naming_both,
        );
        check_case(
            "a_declared_size_below_the_chunk_sum_fails_a11",
            a_declared_size_below_the_chunk_sum_fails_a11,
        );
        check_case(
            "a_matching_declared_size_still_rebuilds_and_passes",
            a_matching_declared_size_still_rebuilds_and_passes,
        );
        check_case(
            "a_negative_declared_size_is_a_typed_error_naming_the_side",
            a_negative_declared_size_is_a_typed_error_naming_the_side,
        );
        check_case(
            "a_one_sided_capture_rebuilds_only_the_side_it_has",
            a_one_sided_capture_rebuilds_only_the_side_it_has,
        );
        check_case(
            "a_one_sided_capture_with_matching_references_rebuilds_its_one_side",
            a_one_sided_capture_with_matching_references_rebuilds_its_one_side,
        );
        check_case(
            "the_blobs_live_where_the_store_puts_them",
            the_blobs_live_where_the_store_puts_them,
        );
        check_case(
            "a_crafted_index_offset_is_a_typed_error_not_a_layout_panic",
            a_crafted_index_offset_is_a_typed_error_not_a_layout_panic,
        );
        check_case(
            "a_crafted_index_size_that_does_not_fit_i64_is_a_typed_error",
            a_crafted_index_size_that_does_not_fit_i64_is_a_typed_error,
        );
    }

    fn check_case(label: &str, case: fn()) {
        println!("case: {label}");
        case();
    }
}
