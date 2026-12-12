use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use girpr_chunk_cost::{nonneg, saturating_nonneg_sum};
use girpr_tempdir::TempDir;

// --------------------------------------------------------------- a minimal bundle

/// Write the smallest directory `gircap::verify::Bundle::open` accepts, using
/// the crate's own value types so a reader change cannot leave a stale
/// hand-rolled fixture.
///
/// The "delete a document" and "missing manifest field" tests need a bundle that
/// is valid in every respect *except* the one thing they break: otherwise the
/// refusal they assert could be about a broken fixture rather than the missing
/// document. Capturing a whole bundle for each such test is wasteful, so this
/// writes the same set of documents the writers would, empty where the assertion
/// does not care. The returned `TempDir` owns the tree and removes it on drop.
pub fn minimal_bundle(name: &str) -> (TempDir, PathBuf) {
    use gircap::blobs::ChunkIndex;
    use gircap::emit::index::{
        Biz_, Build, Capture, Checksums, Manifest, SelectionPool, Tool, Totals, Versions,
    };
    use gircap::emit::selfcheck::{Counts, Result_, Selfcheck};
    use gircap::http::ErrorResponses;
    use gircap::http::probe::ErrorShapes;
    use gircap::pathmap::PathMapDocument;
    use gircap::rejections::RejectionsDocument;

    let scratch = TempDir::new("gircap-minimal", name);
    let root = scratch.join("bundle");
    std::fs::create_dir_all(&root).expect("bundle root");

    let write = |rel: &str, value: serde_json::Value| {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().expect("has a parent")).expect("makes dirs");
        std::fs::write(
            &path,
            serde_json::to_vec_pretty(&value).expect("serializes"),
        )
        .expect("writes");
    };
    let v = gircap::SCHEMA_VERSION;

    // A manifest with every field the reader wants, so a test that removes a
    // required field fails on *that field* and not on another missing one.
    let manifest = Manifest {
        schema_version: v,
        tool: Tool {
            name: "gircap".into(),
            version: "test".into(),
        },
        capture: Capture {
            id: name.into(),
            captured_at: "20260101T000000Z".into(),
            host_os: "test".into(),
            tool_argv: vec![],
            tool_argv_raw: vec![],
            complete: true,
        },
        biz: Biz_ {
            id: "biz".into(),
            launcher_id: String::new(),
            game_id: String::new(),
            channel: String::new(),
            sub_channel: String::new(),
            cps: String::new(),
            hyp_base: String::new(),
            sophon_base: String::new(),
        },
        versions: Versions {
            new: Build {
                tag: "2.0.0".into(),
                build_id: "new-build".into(),
                source: "test".into(),
            },
            old: Build {
                tag: "1.0.0".into(),
                build_id: "old-build".into(),
                source: "test".into(),
            },
            diff_tags: vec![],
        },
        field: "game".into(),
        audio: vec![],
        gzip_threshold: 0,
        max_decompressed_bytes: 0,
        selection_pool: SelectionPool {
            fields: vec![],
            manifest_entries: BTreeMap::new(),
            note: String::new(),
        },
        totals: Totals {
            files_captured: 0,
            chunks_blobs: 0,
            bytes_downloaded: 0,
            bytes_on_disk: 0,
        },
        matrix: vec![],
        files: vec![],
        totals_by_set: BTreeMap::new(),
    };
    write(
        "MANIFEST.json",
        serde_json::to_value(manifest).expect("serializes"),
    );
    write(
        "chunks/index.json",
        serde_json::to_value(ChunkIndex::build(vec![])).expect("serializes"),
    );
    write(
        "verify/checksums.json",
        serde_json::to_value(Checksums {
            schema_version: v,
            algorithm: "sha256".into(),
            entries: vec![],
            file_count: 0,
            total_bytes: 0,
        })
        .expect("serializes"),
    );
    write(
        "verify/selfcheck.json",
        serde_json::to_value(Selfcheck {
            schema_version: v,
            result: Result_::Pass,
            counts: Counts {
                total: 0,
                passed: 0,
                failed: 0,
            },
            assertions: vec![],
            matrix: vec![],
        })
        .expect("serializes"),
    );
    write(
        "api/error_shapes.json",
        serde_json::to_value(ErrorShapes {
            schema_version: v,
            shapes: vec![],
        })
        .expect("serializes"),
    );
    write(
        "api/error_responses.json",
        serde_json::to_value(ErrorResponses {
            schema_version: v,
            budget_bytes: 0,
            total_retained_bytes: 0,
            responses: vec![],
        })
        .expect("serializes"),
    );
    write(
        "diagnostics/rejections.json",
        serde_json::to_value(RejectionsDocument {
            schema_version: v,
            cap_bytes: 0,
            total: 0,
            omitted: 0,
            rejections: vec![],
        })
        .expect("serializes"),
    );
    write(
        "diagnostics/path_map.json",
        serde_json::to_value(PathMapDocument {
            schema_version: v,
            entries: vec![],
        })
        .expect("serializes"),
    );

    (scratch, root)
}

// ---------------------------------------------------------------- the world

/// A path whose patch shape answers no matrix class: one chunk, no reuse.
///
/// It is the same shape the frozen measured corpus carries, so a test that
/// forces it exercises the real degenerate case rather than an invented one.
pub const DEGENERATE_PATH: &str = "GenshinImpact_Data/AssetBundles/data_revision";

/// One chunk, with the bytes a CDN would serve and everything a manifest
/// declares about it.
///
/// The declared sizes and digests are *computed from the bytes*, never
/// hardcoded, because a mock whose manifest lies about its own archive is a mock
/// that would let a real bug through: the capture would fail A3/A5 against a
/// fixture whose only sin was being hand-written.
#[derive(Debug, Clone)]
pub struct Blob {
    /// `<16 opaque hex>_<uncompressed_md5>`.
    pub id: String,
    /// The bytes as served: a zstd frame.
    pub raw: Vec<u8>,
    /// The bytes after zstd.
    pub body: Vec<u8>,
    /// `md5(raw)`.
    pub compressed_md5: String,
    /// `len(raw)`.
    pub compressed_size: i64,
    /// `md5(body)`.
    pub uncompressed_md5: String,
    /// `len(body)`.
    pub uncompressed_size: i64,
    /// The length the manifest declares, when it is not `len(body)`.
    ///
    /// `None` for every ordinary blob, so the world keeps its "declare what the
    /// bytes say" property by default. A test overwrites it to model a manifest
    /// whose arithmetic is hostile - a chunk at `i64::MAX`, which is the one
    /// extreme the decoder accepts, since it refuses a negative chunk size at
    /// its arithmetic boundary - while the bytes a CDN serves stay ordinary.
    /// The archive stats are derived from this value with the same `.max(0)`
    /// and saturating additions the decoder applies, so A5 still reconciles.
    pub declared_uncompressed_size: Option<i64>,
    /// The bytes the CDN serves, when they are not `raw`.
    ///
    /// `None` for every ordinary blob. A test sets it to model a server that
    /// returns something other than the frame the manifest declares; the
    /// declaration (`compressed_size`, `compressed_md5`) is left alone, which
    /// is exactly the mis-served-body case the capture has to record.
    pub served: Option<Vec<u8>>,
}

/// Per-process memo of generated blobs, keyed by `(seed, len)`.
///
/// [`blob`] is a pure function of its inputs: the same seed and length always
/// yield the same body, the same zstd frame and the same digests. Encoding and
/// hashing are the dearest part of building [`World::all_shapes`] — it makes
/// ~25 blobs on every call, and a suite calls it once per capture — so each
/// distinct blob is generated at most once per process and cloned out after.
///
/// The cached blobs are immutable by contract: the builder methods
/// ([`Blob::declaring_uncompressed_size`], [`File::declaring_size`]) consume and
/// return new values, and [`World::mis_serve`] edits a caller's world rather than
/// the memo. This is a **per-process** cache only — `cargo nextest` runs each
/// test in its own process, so it does not share across them; the on-disk shared
/// bundle fixture ([`crate::shared_bundle`]) is what handles cross-process reuse.
static BLOBS: OnceLock<Mutex<HashMap<(u64, usize), Blob>>> = OnceLock::new();

/// A chunk whose bytes are a function of `seed`, and nothing else.
///
/// Deterministic so a test's expectations are stable, and distinct per `seed` so
/// two files cannot collide by accident. Zstd-encoding and hashing happen once
/// per distinct `(seed, len)` per process.
pub fn blob(seed: u64, len: usize) -> Blob {
    let cache = BLOBS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cache = cache.lock().expect("the blob cache is not poisoned");
    cache
        .entry((seed, len))
        .or_insert_with(|| {
            let mut body = Vec::with_capacity(len);
            let mut x = seed
                .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                .wrapping_add(0x1234_5678_9ABC_DEF0)
                | 1;
            for _ in 0..len {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                body.push((x >> 24) as u8);
            }
            let raw = zstd::encode_all(body.as_slice(), 3).expect("zstd encode");
            let uncompressed_md5 = gircap::hash::md5_hex(&body);
            // The 16-hex prefix is deliberately *not* a function of anything a reader
            // could check, because upstream's is not either (`docs/gircap/spec.md`, Hashes and containers).
            let prefix =
                gircap::hash::md5_hex(format!("prefix/{seed}").as_bytes())[..16].to_string();
            Blob {
                id: format!("{prefix}_{uncompressed_md5}"),
                compressed_md5: gircap::hash::md5_hex(&raw),
                compressed_size: raw.len() as i64,
                uncompressed_md5,
                uncompressed_size: body.len() as i64,
                declared_uncompressed_size: None,
                served: None,
                raw,
                body,
            }
        })
        .clone()
}

impl Blob {
    /// Declare a length other than `len(body)` in the manifest.
    ///
    /// The bytes, their digests and their compressed size are untouched: only
    /// the number the manifest says the chunk decodes to changes, which is what
    /// makes the capture's clamping visible in `chunks/index.json`.
    pub fn declaring_uncompressed_size(mut self, size: i64) -> Blob {
        self.declared_uncompressed_size = Some(size);
        self
    }

    /// The length the manifest declares for this chunk.
    pub fn declared_uncompressed_size(&self) -> i64 {
        self.declared_uncompressed_size
            .unwrap_or(self.uncompressed_size)
    }
}

/// One file's entry: its path and the chunks, in order.
#[derive(Debug, Clone)]
pub struct File {
    /// The manifest-relative path.
    pub path: String,
    /// Its chunks, left to right.
    pub chunks: Vec<Blob>,
    /// The file size the manifest declares, when it is not `Σ chunk size`.
    ///
    /// `None` for every ordinary file. A test sets it to model a manifest whose
    /// file-level arithmetic disagrees with its chunks - notably a negative
    /// `size`, which the decoder clamps out of the totals but still counts as a
    /// structural violation.
    pub declared_size: Option<i64>,
}

impl File {
    /// A file of `n` chunks derived from `seeds`, each `len` bytes.
    pub fn new(path: &str, seeds: &[u64], len: usize) -> File {
        File {
            path: path.to_string(),
            chunks: seeds.iter().map(|s| blob(*s, len)).collect(),
            declared_size: None,
        }
    }

    /// Declare a whole-file size other than the chunk sum.
    pub fn declaring_size(mut self, size: i64) -> File {
        self.declared_size = Some(size);
        self
    }

    /// The bytes a reader would get back.
    pub fn bytes(&self) -> Vec<u8> {
        self.chunks.iter().flat_map(|c| c.body.clone()).collect()
    }

    /// The declared size, which is `Σ uncompressed_size` unless a test
    /// overwrote it.
    ///
    /// Saturating, because a test may declare a chunk at `i64::MAX`; the
    /// decoder sums file sizes the same way.
    pub fn size(&self) -> i64 {
        if let Some(size) = self.declared_size {
            return size;
        }
        self.chunks.iter().fold(0, |total, c| {
            total.saturating_add(c.declared_uncompressed_size())
        })
    }

    /// The declared whole-file MD5.
    pub fn md5(&self) -> String {
        gircap::hash::md5_hex(&self.bytes())
    }

    /// This file's chunks, with the offsets they tile from.
    pub fn with_offsets(&self) -> Vec<gircap::manifest::proto::SophonChunk> {
        let mut cursor = 0_i64;
        self.chunks
            .iter()
            .map(|c| {
                let size = c.declared_uncompressed_size();
                let chunk = gircap::manifest::proto::SophonChunk {
                    id: c.id.clone(),
                    uncompressed_md5: c.uncompressed_md5.clone(),
                    offset: cursor,
                    compressed_size: c.compressed_size,
                    uncompressed_size: size,
                    unknown_field6: 0,
                    compressed_md5: c.compressed_md5.clone(),
                };
                // A hostile declaration can make the next start unrepresentable.
                // The decoder measures that as a broken tiling rather than
                // refusing the manifest, and the mock must be able to produce
                // the row it measures.
                cursor = cursor.saturating_add(size);
                chunk
            })
            .collect()
    }
}

/// One build's published content, per `matching_field`.
#[derive(Debug, Clone)]
pub struct Build {
    /// `7.1.0`.
    pub tag: String,
    /// The Sophon build id, which namespaces the CDN paths.
    pub build_id: String,
    /// `(matching_field, files)`.
    pub fields: Vec<(String, Vec<File>)>,
}

impl Build {
    /// The files published for `field`.
    pub fn field(&self, field: &str) -> Option<&[File]> {
        self.fields
            .iter()
            .find(|(f, _)| f == field)
            .map(|(_, files)| files.as_slice())
    }

    /// Every chunk this build publishes, by id.
    pub fn chunks(&self) -> BTreeMap<String, Blob> {
        let mut out = BTreeMap::new();
        for (_, files) in &self.fields {
            for f in files {
                for c in &f.chunks {
                    out.insert(c.id.clone(), c.clone());
                }
            }
        }
        out
    }
}

/// The whole synthetic world: the builds, and what the four HYP endpoints
/// say about them.
///
/// The branch head is `new`; `old` must appear in `diff_tags` or the tool will
/// refuse the pair, which is itself worth being able to test.
#[derive(Debug, Clone)]
pub struct World {
    /// The branch head.
    pub new: Build,
    /// The version to patch from.
    pub old: Build,
    /// Extra tags `getBuild` will serve but the pair does not use.
    pub other_tags: Vec<String>,
    /// Whether `diff_tags` lists the old tag.
    pub old_in_diff_tags: bool,
    /// `getGameConfigs → audio_pkg_scan_dir`, which the fixture writes under
    /// `game/`. A test can make it hostile to exercise the API-path boundary.
    pub audio_pkg_scan_dir: String,
}

impl World {
    /// A world whose `game` field exercises every patch shape.
    ///
    /// | file                 | old → new                            | shape                |
    /// |----------------------|--------------------------------------|----------------------|
    /// | `browser_assets`     | same chunks, same order              | `identical`          |
    /// | `libNew.dll`         | absent → one new chunk              | `added`              |
    /// | `old.blk`            | one old chunk → absent              | `removed`            |
    /// | `zero.blk`           | all chunks replaced                 | `no_reuse`           |
    /// | `HoYoChannel.dll`    | first chunk replaced, rest shared   | `reuse_in_place`     |
    /// | `eager.blk`          | the file shrinks, no source past the end | `reuse_in_place` |
    /// | `deferred.blk`       | the file shrinks, a source past the end | `reuse_moved`    |
    /// | `grow.blk`           | the file grows, the content moves later | `reuse_moved`   |
    ///
    /// The last three are there for the **coverage** assertions (A21-A23): a
    /// bundle that does not show both sides of the reuse boundary, both sides
    /// of the moved boundary and both sides of the size boundary cannot claim
    /// to cover the patch space, and the capture says so — which means the
    /// fixture has to show them or every capture against this world would be
    /// red.
    ///
    /// **`en-us` is published too**, because `--audio` defaults to `en-us` and
    /// the capture then fetches that manifest from *both* builds. A world that
    /// published only `game` would not be a narrower fixture — it would be a
    /// capture that cannot finish. The audio file is byte-identical across the
    /// pair so it does not take a shape away from `game`.
    pub fn all_shapes() -> World {
        let shared = File::new(
            "GenshinImpact_Data/StreamingAssets/Audio/en-us/vo_all",
            &[200, 201],
            256,
        );
        let old = Build {
            tag: "7.0.0".into(),
            build_id: "sMOCKold00".into(),
            fields: vec![
                (
                    "game".into(),
                    vec![
                        File::new("GenshinImpact_Data/Resources/browser_assets", &[1, 2], 512),
                        // The **dearest** capture on purpose: it is the one a
                        // budget can refuse without taking the coverage with
                        // it, because a `removed` capture contributes nothing
                        // to A21-A23. Its 32 KB body and digest are pinned byte
                        // for byte by `the_request_log_rows_are_what_the_spec_says_they_are`
                        // (capture_layout.rs) and by the 7.0.0 game-manifest
                        // checksum that derives from them, so the chunk cannot
                        // be shrunk without rewriting those assertions.
                        File::new(
                            "GenshinImpact_Data/StreamingAssets/blocks/old.blk",
                            &[91],
                            32768,
                        ),
                        File::new(
                            "GenshinImpact_Data/StreamingAssets/blocks/zero.blk",
                            &[70, 71],
                            512,
                        ),
                        File::new(
                            "GenshinImpact_Data/Plugins/HoYoChannel.dll",
                            &[10, 11, 12],
                            1024,
                        ),
                        // The eager trim: the file on disk is longer than the
                        // target and no reuse source reaches past the target's
                        // end, so the tail is dead weight.
                        File::new(
                            "GenshinImpact_Data/StreamingAssets/blocks/eager.blk",
                            &[301, 302, 303, 304],
                            2048,
                        ),
                        // The deferred trim: the file on disk is longer than the
                        // target and the reused chunk's source reaches past the
                        // target's end, so the trim has to wait for the end.
                        File::new(
                            "GenshinImpact_Data/StreamingAssets/blocks/deferred.blk",
                            &[311, 312, 313],
                            1024,
                        ),
                        // The content moves **later** and the file grows: the
                        // descending write order, and a file the repair has to
                        // extend.
                        File::new(
                            "GenshinImpact_Data/StreamingAssets/blocks/grow.blk",
                            &[321, 322],
                            1024,
                        ),
                    ],
                ),
                ("en-us".into(), vec![shared.clone()]),
            ],
        };
        let new = Build {
            tag: "7.1.0".into(),
            build_id: "sMOCKnew00".into(),
            fields: vec![
                (
                    "game".into(),
                    vec![
                        File::new("GenshinImpact_Data/Resources/browser_assets", &[1, 2], 512),
                        // Present only on the new side: `added`.
                        File::new("GenshinImpact_Data/Plugins/libNew.dll", &[90], 256),
                        File::new(
                            "GenshinImpact_Data/StreamingAssets/blocks/zero.blk",
                            &[80, 81],
                            512,
                        ),
                        File::new(
                            "GenshinImpact_Data/Plugins/HoYoChannel.dll",
                            &[99, 11, 12],
                            1024,
                        ),
                        // One chunk shorter, and the one it drops is not a
                        // source: nothing the repair reads lives in the tail.
                        File::new(
                            "GenshinImpact_Data/StreamingAssets/blocks/eager.blk",
                            &[301, 302, 305],
                            2048,
                        ),
                        // The reused chunk moves **earlier** — its source is at
                        // the old file's end, past the target's end — and the
                        // file is one chunk shorter.
                        File::new(
                            "GenshinImpact_Data/StreamingAssets/blocks/deferred.blk",
                            &[313, 314],
                            1024,
                        ),
                        // One chunk longer, and the two that survive move
                        // **later**: the content shifts up the file.
                        File::new(
                            "GenshinImpact_Data/StreamingAssets/blocks/grow.blk",
                            &[323, 321, 322],
                            1024,
                        ),
                    ],
                ),
                ("en-us".into(), vec![shared]),
            ],
        };
        World {
            new,
            old,
            other_tags: vec!["6.7.0".into()],
            old_in_diff_tags: true,
            audio_pkg_scan_dir: "GenshinImpact_Data/Persistent".into(),
        }
    }

    /// [`World::all_shapes`] with no audio field at all.
    ///
    /// Only usable with `--audio none`: with the default, the capture asks for an
    /// `en-us` manifest this world does not publish, and refuses. That refusal is
    /// correct and is not what this world is for.
    pub fn game_only() -> World {
        let mut w = World::all_shapes();
        w.old.fields.retain(|(f, _)| f == "game");
        w.new.fields.retain(|(f, _)| f == "game");
        w
    }

    /// [`World::all_shapes`] plus one path that answers no matrix class.
    ///
    /// The path is a one-chunk file whose content changes on both sides: one
    /// new chunk, no reuse. `Class::all_satisfied_by` is legitimately empty for
    /// that shape, so a `--files` request for it must be recorded as *unscored*
    /// rather than dropped between `requested` and `skipped`. Nothing else in
    /// the world changes, so the six ordinary classes are still capturable.
    pub fn with_degenerate_file() -> World {
        let mut w = World::all_shapes();
        for (build, seed) in [(&mut w.old, 777), (&mut w.new, 778)] {
            build
                .fields
                .iter_mut()
                .find(|(field, _)| field == "game")
                .expect("the all-shapes world publishes game")
                .1
                .push(File::new(DEGENERATE_PATH, &[seed], 256));
        }
        w
    }

    /// A second path that is new-only, so two forced paths share `added`.
    pub const SECOND_ADDED: &str = "GenshinImpact_Data/Plugins/libSecond.dll";

    /// [`World::all_shapes`] with a **second** file that is new-only.
    ///
    /// Two distinct `--files` paths then share one primary class (`added`), which
    /// is the case where two forced paths share one primary class (`added`):
    /// without per-class numbering the second patchmap replaces the first while
    /// the run still reports two captures. Nothing else in the world changes, so
    /// every other class keeps its ordinary candidate.
    pub fn with_two_added_files() -> World {
        let mut w = World::all_shapes();
        w.new
            .fields
            .iter_mut()
            .find(|(field, _)| field == "game")
            .expect("the all-shapes world publishes game")
            .1
            .push(File::new(Self::SECOND_ADDED, &[92], 256));
        w
    }

    fn by_tag(&self, tag: &str) -> Option<&Build> {
        if self.new.tag == tag {
            Some(&self.new)
        } else if self.old.tag == tag {
            Some(&self.old)
        } else {
            None
        }
    }

    /// `diff_tags` as `getGameBranches` will report them.
    pub fn diff_tags(&self) -> Vec<String> {
        let mut v = vec![self.old.tag.clone()];
        if !self.old_in_diff_tags {
            v.clear();
        }
        v.extend(self.other_tags.iter().cloned());
        v
    }

    /// The manifest archive for one build's one field: the bytes a CDN would
    /// serve, plus the declaration `getBuild` makes about them.
    pub fn archive(&self, build: &Build, field: &str) -> Result<Archive, String> {
        let files = build
            .field(field)
            .ok_or_else(|| format!("{} publishes no manifest for {field}", build.tag))?;
        let pb = gircap::manifest::proto::SophonChunkManifest {
            chuncks: files
                .iter()
                .map(|f| gircap::manifest::proto::SophonChunkFile {
                    file: f.path.clone(),
                    chunks: f.with_offsets(),
                    is_folder: false,
                    size: f.size(),
                    md5: f.md5(),
                })
                .collect(),
        };
        use prost::Message as _;
        let plain = pb.encode_to_vec();
        let raw = zstd::encode_all(plain.as_slice(), 3).map_err(|e| e.to_string())?;
        let checksum = gircap::hash::md5_hex(&plain);
        let prefix = gircap::hash::md5_hex(format!("manifest/{}/{}", build.tag, field).as_bytes())
            [..16]
            .to_string();
        Ok(Archive {
            id: format!("manifest_{prefix}_{checksum}"),
            checksum,
            raw,
            plain_len: plain.len() as i64,
            file_count: files.len() as i64,
            chunk_count: files.iter().map(|f| f.chunks.len() as i64).sum(),
            // The same arithmetic `manifest::decode_counts` applies to the same
            // declarations: a negative file contributes zero, and the sums
            // saturate. A5 compares these against the decoder's totals, so a
            // mock that summed the raw signed values would fail the capture for
            // a fixture bug rather than for a tool bug.
            uncompressed_size: saturating_nonneg_sum(files.iter().map(|f| f.size())),
            compressed_size: saturating_nonneg_sum(
                files
                    .iter()
                    .flat_map(|f| &f.chunks)
                    .map(|c| c.compressed_size),
            ),
        })
    }

    /// Every chunk's declared `(uncompressed_md5, uncompressed_size)`.
    ///
    /// Read from the same values the manifests encode, by id, so a test can
    /// compare an index row against the declaration it came from rather than
    /// restating a number. `uncompressed_size` is clamped here exactly as
    /// `BlobProps::unmeasured` clamps it.
    pub fn declared(&self) -> BTreeMap<String, (String, u64)> {
        let mut out = BTreeMap::new();
        for build in [&self.new, &self.old] {
            for (_, files) in &build.fields {
                for f in files {
                    for c in &f.chunks {
                        out.insert(
                            c.id.clone(),
                            (
                                c.uncompressed_md5.clone(),
                                nonneg(c.declared_uncompressed_size()),
                            ),
                        );
                    }
                }
            }
        }
        out
    }

    /// Replace the bytes the CDN serves for `chunk_id`, leaving the manifest
    /// declaration alone. Returns whether any build published that id.
    pub fn mis_serve(&mut self, chunk_id: &str, bytes: Vec<u8>) -> bool {
        let mut found = false;
        for build in [&mut self.new, &mut self.old] {
            for (_, files) in &mut build.fields {
                for f in files {
                    for c in &mut f.chunks {
                        if c.id == chunk_id {
                            c.served = Some(bytes.clone());
                            found = true;
                        }
                    }
                }
            }
        }
        found
    }
}

/// One manifest archive and the numbers `getBuild` declares about it.
#[derive(Debug, Clone)]
pub struct Archive {
    /// `manifest_<16 hex>_<32 hex>`.
    pub id: String,
    /// `md5(decompressed)`.
    pub checksum: String,
    /// The zstd frame.
    pub raw: Vec<u8>,
    /// `len(decompressed)`.
    pub plain_len: i64,
    /// `len(files)`.
    pub file_count: i64,
    /// `Σ chunk count`.
    pub chunk_count: i64,
    /// `Σ file size`.
    pub uncompressed_size: u64,
    /// `Σ chunk compressed_size`.
    pub compressed_size: u64,
}
