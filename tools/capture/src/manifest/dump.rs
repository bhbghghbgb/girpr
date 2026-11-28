//! Writing a decoded manifest out: the archive, the full JSON decode, the meta
//! document, and the `paths.tsv` sidecar.
//!
//! **M3.** Four files, two decisions.
//!
//! **The gzip rule.** A document is gzipped only when its *uncompressed* body
//! exceeds `--gzip-threshold`. The decision is returned to the caller and
//! recorded, never inferred from a filename — so a reader never has to guess.
//! Every gzipped document ships a plain-text sidecar, because the two features
//! are not independent: the sidecar exists *because* the dump may be compressed.
//!
//! **The archive is stored verbatim.** `<field>.manifest.zst` is the bytes the
//! CDN served, not a re-compression, so `md5(stored) == content-md5` holds and
//! a reader can compare the bundle against the CDN directly. Compressing it
//! again would be one more lossy step in a chain that has no reason to have one.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::cli::ManifestDetail;
use crate::hash::{self, Encoding};
use crate::manifest::proto::SophonChunkFile;
use crate::manifest::{CapturedManifest, Stored};

/// The artifact-relative path of a manifest's files.
///
/// The tag is escaped: an API tag that is a Windows device name (`CON`,
/// `NUL.txt`) is preserved in the documents but cannot be a directory, so it is
/// written as `%CON` and `diagnostics/path_map.json` records the pair.
pub fn dir(tag: &str) -> String {
    format!(
        "manifests/{}",
        crate::paths::escape_component(tag).into_owned()
    )
}

/// The archive, stored exactly as served.
pub fn archive_rel(tag: &str, field: &str) -> String {
    format!("{}/{field}.manifest.zst", dir(tag))
}

/// The `meta.json` document. Always plain: it is small and read constantly.
pub fn meta_rel(tag: &str, field: &str) -> String {
    format!("{}/{field}.manifest.meta.json", dir(tag))
}

/// The full decode, `.json` or `.json.gz` by the threshold.
pub fn full_prefix(tag: &str, field: &str) -> String {
    format!("{}/{field}.manifest", dir(tag))
}

/// The plain-text sidecar, always plain.
pub fn paths_rel(tag: &str, field: &str) -> String {
    format!("{}/{field}.paths.tsv", dir(tag))
}

/// Where a document ended up and how it is encoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredAs {
    /// Artifact-relative path, including the `.gz` when there is one.
    pub path: String,
    /// How the bytes on disk are encoded.
    pub encoding: Encoding,
    /// Uncompressed body length — what the threshold was compared against.
    pub uncompressed_bytes: u64,
}

/// Write one captured manifest: archive, meta, full decode, sidecar.
///
/// Returns the paths and encodings written, in the order they were, so the
/// caller can put them in `MANIFEST.json → files[]` without keeping a second
/// bookkeeping list that could disagree with the tree.
///
/// `detail` decides whether the full decode is written at all. Under
/// [`crate::cli::ManifestDetail::PathsOnly`] the archive, the meta document and
/// the sidecar all still land — a sidecar with no archive beside it describes
/// nothing a reader can check — and only the multi-megabyte decode is dropped.
pub fn write(
    root: &Path,
    captured: &mut CapturedManifest,
    gzip_threshold: u64,
    detail: crate::cli::ManifestDetail,
) -> std::io::Result<Vec<StoredAs>> {
    let tag = captured.tag.clone();
    let field = captured.matching_field.clone();
    // The field is interpolated raw into four artifact-relative names below.
    // Validate before the first `create_dir_all`: a field this rule refuses must
    // not leave a single document, and a caller that built a `CapturedManifest`
    // itself gets the same refusal the capture path does.
    if let Some(problem) = crate::paths::field_component_problem(&field) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("manifest field {problem}"),
        ));
    }
    // The tag is the other component of all four names, and it was the one the
    // writer trusted. The CLI validates both resolved tags before a pair is
    // named, but this sink is reachable by any in-crate caller that builds a
    // `CapturedManifest`, and `tag_dir`/`archive_rel` interpolate it raw.
    //
    // A device name is **allowed here** because `dir` escapes it; an API tag
    // that names `CON` is evidence to keep, not a reason to refuse. Every other
    // tag rule still applies.
    if let Some(problem) = crate::config::tag_shape_problem_allowing_device(&tag) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("manifest tag {problem}"),
        ));
    }
    let mut out = Vec::with_capacity(4);

    // 1. The archive, byte-exact.
    let archive = crate::emit::write_rel(root, &archive_rel(&tag, &field), &captured.raw)?;
    captured.meta.stored.path = archive.clone();
    out.push(StoredAs {
        path: archive,
        encoding: Encoding::Identity,
        uncompressed_bytes: captured.raw.len() as u64,
    });

    // 2. The full decode, gzipped past the threshold. This is the only document
    //    today that trips it: a 2 744-entry decode is tens of megabytes of JSON.
    //
    //    Both forms are `.manifest.json[.gz]` — the `.json` is there even when
    //    the body is compressed, so the pair is one document with two encodings
    //    rather than two documents that differ in name. `MANIFEST.json ->
    //    files[].encoding` says which one is on disk.
    if detail == ManifestDetail::Full {
        let full = FullDecode::from_captured(captured);
        // **Serialised once, then placed.** The length is needed before the
        // write because the file's *name* depends on the gzip decision, and the
        // same length goes into `files[].uncompressed_bytes`. Serialising to a
        // temporary plain file gives both without a second walk over the decode:
        // one CPU-heavy pass plus one plain-file disk pass, instead of two
        // serialisations of a ~27 MB document.
        let plain = format!("{}.json", full_prefix(&tag, &field));
        let (rel, encoding, uncompressed_bytes) =
            crate::emit::write_json_gz_counted(root, &plain, &full, gzip_threshold)?;
        out.push(StoredAs {
            path: rel,
            encoding,
            uncompressed_bytes: uncompressed_bytes as u64,
        });
    }

    // 3. The sidecar. Always plain, always tab-separated, always with a header:
    //    it is the thing a reader greps when the decode beside it is `.gz`, and
    //    under `paths-only` it is the *only* per-path document there is.
    // The sidecar is streamed straight into its file. Its recorded length is
    // counted on the way through, so no full `String` is built just to measure
    // the body that was written.
    let (rel, len) = crate::emit::write_streamed(root, &paths_rel(&tag, &field), |w| {
        write_paths_tsv(w, &captured.entries)
    })?;
    out.push(StoredAs {
        path: rel,
        encoding: Encoding::Identity,
        uncompressed_bytes: len,
    });

    // 4. The meta document, written last so it can carry the archive's path and
    //    record that the decode was not written.
    captured.meta.full_decode_written = detail == ManifestDetail::Full;
    let meta = serde_json::to_string_pretty(&captured.meta)
        .map_err(|e| std::io::Error::other(format!("serialise the manifest meta: {e}")))?;
    // The newline is written as a second `write_all` rather than by
    // `format!("{meta}\n")`, which copied the whole document to append a byte.
    crate::emit::write_newline_doc(root, &meta_rel(&tag, &field), meta.as_bytes())?;
    out.push(StoredAs {
        path: meta_rel(&tag, &field),
        encoding: Encoding::Identity,
        uncompressed_bytes: meta.len() as u64 + 1,
    });

    Ok(out)
}

/// The whole decoded manifest, as the document schema names it.
///
/// **Borrows its entries.** This owned a `Vec<SophonChunkFile>` it cloned out
/// of the capture only to serialise it once and drop it — a deep copy of the
/// whole ~23 MB / 113 610-chunk graph, alive at the same moment as the ~27 MB
/// pretty-printed body and the ~7 MB gzip buffer. Serialisation does not care
/// whether the struct it walks is owned, so the clone bought nothing.
#[derive(Debug, Serialize)]
pub struct FullDecode<'a> {
    /// The bundle schema version.
    pub schema_version: u32,
    /// The tag this decode belongs to.
    pub tag: &'a str,
    /// The build it was published under.
    pub build_id: &'a str,
    /// `game`, or an audio code.
    pub matching_field: &'a str,
    /// Every entry, verbatim from the protobuf.
    pub entries: &'a [SophonChunkFile],
}

impl<'a> FullDecode<'a> {
    /// Build it from a captured manifest.
    pub fn from_captured(c: &'a CapturedManifest) -> Self {
        FullDecode {
            schema_version: crate::SCHEMA_VERSION,
            tag: &c.tag,
            build_id: &c.build_id,
            matching_field: &c.matching_field,
            entries: &c.entries,
        }
    }
}

/// One row of the `paths.tsv` sidecar. `csv` owns field quoting and the
/// terminator; the column order here *is* the pinned header order.
#[derive(Debug, Serialize)]
struct SidecarRow<'a> {
    path: &'a str,
    size: i64,
    md5: &'a str,
    nchunks: usize,
    is_folder: bool,
}

/// The `paths.tsv` sidecar: `path \t size \t md5 \t nchunks \t is_folder`.
///
/// Header line, `\n` endings, one row per *entry*. Sorted by path so `diff`
/// between two tags' sidecars reads as a diff rather than as a reordering —
/// decode order is an implementation detail of the archive, and a reader
/// comparing two versions is comparing *paths*. Duplicate paths produce one row
/// per entry, in entry order within the shared path: the sidecar is a per-entry
/// document, not a path index, so each row carries that entry's own size, md5,
/// chunk count and folder flag.
///
/// `csv` writes the rows with a tab delimiter and quotes a path containing a
/// tab so it stays one field instead of becoming extra columns.
pub fn write_paths_tsv<W: std::io::Write>(
    sink: W,
    entries: &[SophonChunkFile],
) -> std::io::Result<()> {
    const HEADER: [&str; 5] = ["path", "size", "md5", "nchunks", "is_folder"];
    // One reference per entry, paired with its original index. Sorting by
    // (path, index) keeps the path-sorted order for clean diffs while giving
    // equal paths a stable, defined entry-order tie-break. Rendering straight
    // from each entry (no path→entry map) means a duplicate never loses its own
    // values to the last entry sharing that path.
    let mut ordered: Vec<(usize, &SophonChunkFile)> = entries.iter().enumerate().collect();
    ordered.sort_by(|(i, a), (j, b)| a.file.cmp(&b.file).then_with(|| i.cmp(j)));
    let mut w = csv::WriterBuilder::new()
        .delimiter(b'\t')
        .has_headers(true)
        // Pin LF explicitly: the sidecar is always plain and greppable, on
        // every platform, regardless of csv's own default terminator.
        .terminator(csv::Terminator::Any(b'\n'))
        .from_writer(sink);
    if ordered.is_empty() {
        // `serialize` writes headers only when it sees the first row, so an
        // empty sidecar would otherwise lose its pinned header entirely.
        w.write_record(HEADER)
            .map_err(|e| std::io::Error::other(format!("write manifest sidecar header: {e}")))?;
    }
    for (_, e) in ordered {
        w.serialize(SidecarRow {
            path: e.file.as_str(),
            size: e.size,
            md5: e.md5.as_str(),
            nchunks: e.chunks.len(),
            is_folder: e.is_folder,
        })
        .map_err(|e| std::io::Error::other(format!("serialise manifest sidecar row: {e}")))?;
    }
    w.flush()
}

/// The buffered form of [`write_paths_tsv`], kept for callers that need the
/// body as a string (tests, and the byte-contract assertions).
pub fn paths_tsv(entries: &[SophonChunkFile]) -> String {
    let mut bytes = Vec::new();
    write_paths_tsv(&mut bytes, entries)
        .expect("writing a manifest sidecar into a Vec cannot fail");
    String::from_utf8(bytes).expect("csv writes UTF-8")
}

/// Reconcile a decode against `getBuild.stats` and log the verdict.
///
/// Called from `capture` rather than here so that a mismatch is visible in the
/// same place the decode happened, whether or not the bundle is written.
pub fn note_reconciliation(m: &CapturedManifest) {
    let stats = m.meta.declared.stats.as_ref();
    let bad = super::reconcile(&m.meta.decoded, stats);
    if bad.is_empty() {
        tracing::debug!(tag = %m.tag, field = %m.matching_field, "decode reconciles with getBuild.stats");
    } else {
        for (name, declared, actual) in bad {
            tracing::warn!(
                tag = %m.tag,
                field = %m.matching_field,
                stat = name,
                declared, actual,
                "decoded manifest does not reconcile with the declared stats"
            );
        }
    }
}

/// The meta document's `stored` block, for a caller building one by hand.
pub fn stored_block(path: &str, bytes: &[u8], decompressed_len: usize) -> Stored {
    let d = hash::md5_sha256(bytes);
    Stored {
        path: path.to_string(),
        bytes: d.bytes,
        container: "zstd",
        md5_compressed: d.md5,
        sha256_compressed: d.sha256,
        md5_decompressed: String::new(),
        bytes_decompressed: decompressed_len as u64,
        encoding: Encoding::Identity,
    }
}

/// Where the manifests of one tag live.
pub fn tag_dir(root: &Path, tag: &str) -> PathBuf {
    root.join(dir(tag))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::proto::SophonChunk;
    use crate::manifest::{Decoded, IdParts, ManifestMeta, Verified};

    fn entry(path: &str, size: i64, n: usize, folder: bool) -> SophonChunkFile {
        SophonChunkFile {
            file: path.into(),
            chunks: (0..n)
                .map(|i| SophonChunk {
                    id: format!("c{i}"),
                    uncompressed_md5: "u".into(),
                    offset: i as i64 * 10,
                    compressed_size: 5,
                    uncompressed_size: 10,
                    unknown_field6: 1,
                    compressed_md5: "k".into(),
                })
                .collect(),
            is_folder: folder,
            size,
            md5: format!("md5-{path}"),
        }
    }

    fn captured() -> CapturedManifest {
        CapturedManifest {
            tag: "7.1.0".into(),
            build_id: "sMXGW2ll3Fuu".into(),
            matching_field: "game".into(),
            seq: 4,
            raw: vec![0x28, 0xB5, 0x2F, 0xFD, 0x01, 0x02],
            entries: vec![
                entry("GenshinImpact_Data/b.txt", 20, 2, false),
                entry("GenshinImpact_Data/a.txt", 10, 1, false),
                entry("GenshinImpact_Data/dir", 0, 0, true),
            ],
            meta: ManifestMeta {
                schema_version: 1,
                tag: "7.1.0".into(),
                build_id: "sMXGW2ll3Fuu".into(),
                matching_field: "game".into(),
                category_id: "10016".into(),
                category_name: "\u{6e38}\u{620f}\u{672c}\u{4f53}".into(),
                manifest: super::super::DeclaredManifest {
                    id: "manifest_aaaaaaaaaaaaaaaa_deadbeef".into(),
                    checksum: "deadbeef".into(),
                    compressed_size: "9007187".into(),
                    uncompressed_size: "16827424".into(),
                },
                declared: Default::default(),
                id_parts: IdParts {
                    prefix_16hex: "manifest_aaaaaaaaaaaaaaaa".into(),
                    prefix_semantics: "opaque",
                    suffix_32hex: "deadbeef".into(),
                    suffix_equals_checksum: true,
                },
                stored: super::stored_block("", &[], 0),
                verified: Verified {
                    decompressed_md5_matches_checksum: true,
                    checksum_matches_id_suffix: true,
                    id_prefix_verified: false,
                },
                decoded: Decoded::default(),
                full_decode_written: true,
            },
        }
    }

    fn tmp(name: &str) -> girpr_tempdir::TempDir {
        // Absent, not created: these cases are about what the dump writes, and
        // one of them asserts the writer creates its own parents.
        girpr_tempdir::TempDir::absent("gircap-dump", name)
    }

    #[test]
    fn the_four_files_land_where_the_schema_documents_them() {
        let root = tmp("layout");
        let mut c = captured();
        let written = write(&root, &mut c, 1_048_576, ManifestDetail::Full).unwrap();
        let paths: Vec<&str> = written.iter().map(|w| w.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "manifests/7.1.0/game.manifest.zst",
                "manifests/7.1.0/game.manifest.json",
                "manifests/7.1.0/game.paths.tsv",
                "manifests/7.1.0/game.manifest.meta.json",
            ]
        );
        for p in &paths {
            assert!(root.join(p).exists(), "{p}");
        }
        // The meta document learned where its archive went.
        let meta: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(root.join(paths[3])).unwrap()).unwrap();
        assert_eq!(meta["stored"]["path"], "manifests/7.1.0/game.manifest.zst");
        assert_eq!(meta["id_parts"]["prefix_semantics"], "opaque");
        assert_eq!(meta["verified"]["id_prefix_verified"], false);
        assert_eq!(meta["category_name"], "\u{6e38}\u{620f}\u{672c}\u{4f53}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A `matching_field` from any source is a file-name component. The dump is
    /// the last place it becomes a path, so the refusal happens before the first
    /// document is created rather than after three of four have landed.
    #[test]
    fn a_field_that_names_a_path_is_refused_before_anything_is_written() {
        let root = tmp("field-escape");
        let name = root.file_name().unwrap().to_string_lossy().into_owned();
        let outside = root
            .parent()
            .unwrap()
            .join(format!("{name}-escape.manifest.zst"));
        let mut c = captured();
        c.matching_field = format!("../../../{name}-escape");

        let e = write(&root, &mut c, 1_048_576, ManifestDetail::PathsOnly).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput);
        assert!(e.to_string().contains("manifest field"), "{e}");
        assert!(!root.exists(), "the dump created a tree it refused");
        assert!(
            !outside.exists(),
            "the field escaped the dump root: {}",
            outside.display()
        );
    }

    /// The tag is the **other** component of the same four names. The writer used
    /// to validate only the field, so a hand-built `CapturedManifest` with a
    /// traversal tag reached `root.join(rel)` unrefused.
    #[test]
    fn a_tag_that_names_a_path_is_refused_before_anything_is_written() {
        let root = tmp("tag-escape");
        let outside = root.parent().unwrap().join("tag-escape");
        let mut c = captured();
        c.tag = "../../tag-escape".into();

        let e = write(&root, &mut c, 1_048_576, ManifestDetail::PathsOnly).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput);
        assert!(e.to_string().contains("manifest tag"), "{e}");
        assert!(!root.exists(), "the dump created a tree it refused");
        assert!(
            !outside.exists(),
            "the tag escaped the dump root: {}",
            outside.display()
        );
    }

    /// A device-name tag is the one tag the writer accepts and escapes: the
    /// documents keep the API's spelling, the directory is `%CON`, and the four
    /// files land under it. Refusing it would discard a live observation.
    #[test]
    fn a_device_tag_is_written_under_an_escaped_directory() {
        let root = tmp("tag-device");
        let mut c = captured();
        c.tag = "CON".into();
        c.meta.tag = "CON".into();

        let paths = write(&root, &mut c, 1_048_576, ManifestDetail::PathsOnly).unwrap();
        assert!(
            paths.iter().all(|p| p.path.starts_with("manifests/%CON/")),
            "{paths:?}"
        );
        assert!(root.join("manifests/%CON/game.manifest.zst").is_file());
        assert!(
            !root.join("manifests/CON").exists(),
            "the unescaped device name must not be created"
        );
        // The document keeps the tag the API gave.
        let meta: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("manifests/%CON/game.manifest.meta.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(meta["tag"], "CON");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The archive is the bytes the CDN sent, so its MD5 is the CDN's
    /// `content-md5`. Re-compressing it would break exactly that.
    #[test]
    fn the_archive_is_stored_verbatim() {
        let root = tmp("verbatim");
        let mut c = captured();
        write(&root, &mut c, 1_048_576, ManifestDetail::Full).unwrap();
        let on_disk = std::fs::read(root.join(archive_rel("7.1.0", "game"))).unwrap();
        assert_eq!(on_disk, c.raw);
        assert_eq!(hash::md5_hex(&on_disk), hash::md5_hex(&c.raw));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The one decision that shapes the tree, asserted in both directions.
    ///
    /// Each threshold gets its **own** root, because that is what a run does:
    /// one capture writes one tree with one threshold. Writing twice into one
    /// root would leave both forms on disk and make the test assert something
    /// about a scenario that cannot happen — and a writer that deletes a file it
    /// did not create is worse than one that does not.
    #[test]
    fn the_gzip_rule_fires_above_the_threshold_and_not_below() {
        let plain_root = tmp("gzip-plain");
        let mut a = captured();
        let w = write(&plain_root, &mut a, 10_000_000, ManifestDetail::Full).unwrap();
        let full = w
            .iter()
            .find(|w| w.path.contains("game.manifest.json"))
            .expect("the plain dump is reported");
        assert_eq!(full.encoding, Encoding::Identity);
        assert_eq!(full.path, "manifests/7.1.0/game.manifest.json");
        assert!(plain_root.join(&full.path).exists());
        assert_eq!(
            full.uncompressed_bytes,
            std::fs::metadata(plain_root.join(&full.path))
                .unwrap()
                .len()
        );

        let gz_root = tmp("gzip-gz");
        let mut b = captured();
        let w = write(&gz_root, &mut b, 0, ManifestDetail::Full).unwrap();
        let full = w
            .iter()
            .find(|w| w.path.contains("game.manifest.json.gz"))
            .unwrap_or_else(|| {
                panic!(
                    "no gzipped dump among {:?}",
                    w.iter().map(|w| &w.path).collect::<Vec<_>>()
                )
            });
        assert_eq!(full.encoding, Encoding::Gzip);
        assert_eq!(full.path, "manifests/7.1.0/game.manifest.json.gz");
        // Exactly one form per run: the `.gz` takes the plain name rather than
        // appearing beside it.
        assert!(
            !gz_root.join("manifests/7.1.0/game.manifest.json").exists(),
            "both forms were written"
        );

        // The recorded `uncompressed_bytes` is what the threshold was compared
        // against, not what landed on disk.
        let on_disk = std::fs::metadata(gz_root.join(&full.path)).unwrap().len();
        assert!(
            on_disk < full.uncompressed_bytes,
            "gzip should shrink it: {on_disk} vs {}",
            full.uncompressed_bytes
        );

        let raw = std::fs::read(gz_root.join(&full.path)).unwrap();
        let back = hash::gunzip(&raw).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&back).unwrap();
        assert_eq!(v["entries"].as_array().unwrap().len(), 3);
        assert_eq!(v["schema_version"], crate::SCHEMA_VERSION);
        // The plain and gzipped forms decompress to the same document, which is
        // what makes `checksums.json` able to carry one digest for both.
        let plain =
            std::fs::read_to_string(plain_root.join("manifests/7.1.0/game.manifest.json")).unwrap();
        assert_eq!(hash::md5_hex(plain.as_bytes()), hash::md5_hex(&back));

        let _ = std::fs::remove_dir_all(&plain_root);
        let _ = std::fs::remove_dir_all(&gz_root);
    }

    /// The sidecar is what makes a gzipped dump readable, so it is always plain.
    #[test]
    fn the_sidecar_is_always_plain_even_when_the_dump_is_gzipped() {
        let root = tmp("tsv");
        let mut c = captured();
        let w = write(&root, &mut c, 0, ManifestDetail::Full).unwrap();
        let tsv = w.iter().find(|w| w.path.ends_with(".tsv")).unwrap();
        assert_eq!(tsv.encoding, Encoding::Identity);
        assert!(!tsv.path.ends_with(".gz"));
        let text = std::fs::read_to_string(root.join(&tsv.path)).unwrap();
        assert!(
            text.starts_with("path\tsize\tmd5\tnchunks\tis_folder\n"),
            "{text}"
        );
        assert!(!text.contains('\r'), "LF endings only");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_streamed_sidecar_matches_the_buffered_bytes() {
        let root = tmp("sidecar-bytes");
        let entries = captured().entries;
        let (rel, len) =
            crate::emit::write_streamed(&root, "side.tsv", |w| write_paths_tsv(w, &entries))
                .expect("streamed sidecar");
        let expected = paths_tsv(&entries);
        assert_eq!(
            std::fs::read(root.join(rel)).expect("read back"),
            expected.as_bytes()
        );
        assert_eq!(len, expected.len() as u64);
    }

    #[test]
    fn the_sidecar_is_sorted_by_path_so_two_tags_diff_cleanly() {
        let rows = paths_tsv(&captured().entries);
        let lines: Vec<&str> = rows.lines().skip(1).collect();
        assert_eq!(
            lines,
            vec![
                "GenshinImpact_Data/a.txt\t10\tmd5-GenshinImpact_Data/a.txt\t1\tfalse",
                "GenshinImpact_Data/b.txt\t20\tmd5-GenshinImpact_Data/b.txt\t2\tfalse",
                "GenshinImpact_Data/dir\t0\tmd5-GenshinImpact_Data/dir\t0\ttrue",
            ]
        );
        // The decode order was b, a, dir; the sidecar is not.
        assert_ne!(captured().entries[0].file, "GenshinImpact_Data/a.txt");
    }

    #[test]
    fn a_manifest_with_no_entries_still_produces_a_header() {
        assert_eq!(paths_tsv(&[]), "path\tsize\tmd5\tnchunks\tis_folder\n");
    }

    /// Two entries share one `file` path. The sidecar is a per-entry document,
    /// so each row carries that entry's own values, in entry order within the
    /// shared path rather than collapsing onto the last entry.
    #[test]
    fn duplicate_manifest_paths_emit_one_row_per_entry_with_its_own_values() {
        let mut first = entry("GenshinImpact_Data/x.txt", 10, 1, false);
        first.md5 = "md5-first".into();
        let mut second = entry("GenshinImpact_Data/x.txt", 99, 3, true);
        second.md5 = "md5-second".into();
        let dupes = vec![first, second];
        let rows = paths_tsv(&dupes);
        let lines: Vec<&str> = rows.lines().skip(1).collect();
        assert_eq!(
            lines,
            vec![
                "GenshinImpact_Data/x.txt\t10\tmd5-first\t1\tfalse",
                "GenshinImpact_Data/x.txt\t99\tmd5-second\t3\ttrue",
            ]
        );
    }

    /// Distinct paths still sort by path when duplicates are present, and the
    /// duplicate pair stays together in entry order with each row's own values.
    #[test]
    fn duplicates_and_distinct_paths_sort_by_path_with_an_entry_order_tie_break() {
        let mut first = entry("b.txt", 10, 1, false);
        first.md5 = "md5-first".into();
        let mut second = entry("b.txt", 99, 3, true);
        second.md5 = "md5-second".into();
        let entries = vec![
            first,
            entry("a.txt", 5, 1, false),
            second,
            entry("c.txt", 7, 2, false),
        ];
        let rows = paths_tsv(&entries);
        let lines: Vec<&str> = rows.lines().skip(1).collect();
        assert_eq!(
            lines,
            vec![
                "a.txt\t5\tmd5-a.txt\t1\tfalse",
                "b.txt\t10\tmd5-first\t1\tfalse",
                "b.txt\t99\tmd5-second\t3\ttrue",
                "c.txt\t7\tmd5-c.txt\t2\tfalse",
            ]
        );
    }

    /// The sidecar depends only on the entries, not on how they were collected:
    /// repeated calls are byte-identical, and reversing two equal-path entries
    /// reverses their rows while distinct paths stay path-sorted either way.
    #[test]
    fn sidecar_rows_are_deterministic_across_input_order() {
        let mut a = entry("dup.txt", 10, 1, false);
        a.md5 = "md5-a".into();
        let mut b = entry("dup.txt", 99, 3, true);
        b.md5 = "md5-b".into();
        let distinct = entry("aaa.txt", 5, 1, false);

        let forward = vec![a.clone(), b.clone(), distinct.clone()];
        let reversed = vec![b, a, distinct];

        // Same input, same bytes.
        assert_eq!(paths_tsv(&forward), paths_tsv(&forward));

        let forward_rows = paths_tsv(&forward);
        let reversed_rows = paths_tsv(&reversed);
        let f: Vec<&str> = forward_rows.lines().skip(1).collect();
        let r: Vec<&str> = reversed_rows.lines().skip(1).collect();
        // The distinct path leads both outputs; the equal-path rows follow
        // entry order in each input.
        assert_eq!(f[0], r[0], "distinct paths sort by path either way");
        assert_eq!(
            &f[1..],
            &[
                "dup.txt\t10\tmd5-a\t1\tfalse",
                "dup.txt\t99\tmd5-b\t3\ttrue",
            ]
        );
        assert_eq!(
            &r[1..],
            &[
                "dup.txt\t99\tmd5-b\t3\ttrue",
                "dup.txt\t10\tmd5-a\t1\tfalse",
            ]
        );
    }

    /// A path containing a tab is quoted by `csv`, so it stays one field
    /// instead of silently becoming two. No shipped fixture carries one, but
    /// the writer must not corrupt such a path if it ever appears.
    #[test]
    fn a_tab_in_a_path_is_quoted_so_the_row_keeps_its_columns() {
        let entries = vec![entry("dir/a\tb.txt", 5, 1, false)];
        let rows = paths_tsv(&entries);
        let mut rdr = csv::ReaderBuilder::new()
            .delimiter(b'\t')
            .has_headers(true)
            .from_reader(rows.as_bytes());
        let record = rdr
            .records()
            .next()
            .expect("one data row")
            .expect("the tab is quoted, so this stays a five-field record");
        assert_eq!(record.len(), 5);
        assert_eq!(&record[0], "dir/a\tb.txt");
        assert_eq!(&record[2], "md5-dir/a\tb.txt");
    }

    /// `--manifest-detail paths-only`: the archive, the sidecar and the meta
    /// document all still land — a sidecar with no archive beside it describes
    /// nothing checkable — and only the multi-megabyte decode is dropped, with
    /// the omission recorded.
    #[test]
    fn paths_only_drops_the_decode_and_records_that_it_did() {
        let root = tmp("paths-only");
        let mut c = captured();
        let w = write(&root, &mut c, 1_048_576, ManifestDetail::PathsOnly).unwrap();
        let paths: Vec<&str> = w.iter().map(|w| w.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "manifests/7.1.0/game.manifest.zst",
                "manifests/7.1.0/game.paths.tsv",
                "manifests/7.1.0/game.manifest.meta.json",
            ]
        );
        assert!(!root.join(full_prefix("7.1.0", "game") + ".json").exists());
        assert!(
            root.join(archive_rel("7.1.0", "game")).exists(),
            "the archive stays"
        );
        assert!(
            root.join(paths_rel("7.1.0", "game")).exists(),
            "the sidecar stays"
        );

        let meta: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(root.join(paths[2])).unwrap()).unwrap();
        assert_eq!(
            meta["full_decode_written"], false,
            "recorded, so it cannot read as damage"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_full_detail_records_that_the_decode_was_written() {
        let root = tmp("detail-full");
        let mut c = captured();
        write(&root, &mut c, 1_048_576, ManifestDetail::Full).unwrap();
        let meta: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join(meta_rel("7.1.0", "game"))).unwrap(),
        )
        .unwrap();
        assert_eq!(meta["full_decode_written"], true);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_full_decode_carries_every_entry_verbatim_including_field_six() {
        let root = tmp("full");
        let mut c = captured();
        write(&root, &mut c, 10_000_000, ManifestDetail::Full).unwrap();
        let v: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join(format!("{}.json", full_prefix("7.1.0", "game"))))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(v["tag"], "7.1.0");
        assert_eq!(v["build_id"], "sMXGW2ll3Fuu");
        assert_eq!(v["matching_field"], "game");
        let e = &v["entries"][0];
        assert!(
            e["chunks"][0].get("unknown_field6").is_some(),
            "field 6 is preserved"
        );
        assert_eq!(v["entries"].as_array().unwrap().len(), 3);
        let _ = std::fs::remove_dir_all(&root);
    }
}
