//! Loading a bundle from disk: `MANIFEST.json`, the chunk index, the patchmaps,
//! and every diagnostics document, with the path-shape rules checked at the door.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::error::BundleError;
use super::list::canonical_under_root;

use crate::assemble::PatchMap;
use crate::blobs::ChunkIndex;
use crate::emit::index::{Checksums, Manifest};
use crate::emit::selfcheck::Selfcheck;
use crate::http::probe::ErrorShapes;
use crate::pathmap::PathMapDocument;
use crate::rejections::RejectionsDocument;

/// A bundle loaded from disk.
///
/// Every document is read back through the same type it was written with, and
/// each one's schema version is checked before its full shape, so a schema
/// drift surfaces at the file that caused it rather than as a silently missing
/// field.
#[derive(Debug, Clone)]
pub struct Bundle {
    /// The bundle root, as given.
    pub root: PathBuf,
    /// `MANIFEST.json`.
    pub manifest: Manifest,
    /// `chunks/index.json`.
    pub index: ChunkIndex,
    /// `patchmaps/*.json`, keyed by the `capture_id` each document declares.
    pub patchmaps: BTreeMap<String, PatchMap>,
    /// `verify/checksums.json`.
    pub checksums: Checksums,
    /// `verify/selfcheck.json` - the capture's own account of itself.
    pub recorded: Selfcheck,
    /// `api/error_shapes.json` - what the API did with the requests it would not
    /// serve. Required: a bundle without it cannot answer a question every
    /// consumer of the bundle eventually has to ask.
    pub error_shapes: ErrorShapes,
    /// `api/error_responses.json` - the incidental non-2xx bodies the run saw,
    /// with the bytes that were retained in `api/error_bodies/`. Required for the
    /// same reason as `error_shapes.json`: a bundle that recorded only successes
    /// has lost what the origin said when it refused.
    pub error_responses: crate::http::ErrorResponses,
    /// `diagnostics/rejections.json` — every value a shape rule refused, with
    /// its source and rule. Required: a bundle that recorded only what it wrote
    /// has lost the API's own attempts to name things it would not hold.
    pub rejections: RejectionsDocument,
    /// `diagnostics/path_map.json` — every logical path written under an
    /// escaped on-disk name, such as a Windows device component. Required: a
    /// reader that materializes `game/`/`expected/` must follow it.
    pub path_map: PathMapDocument,
}

impl Bundle {
    /// Read every document a bundle has to have, naming the first that is absent.
    ///
    /// `MANIFEST.json` first, because the rest are located relative to the schema
    /// version it declares and a directory without one is not a bundle. Saying
    /// "no MANIFEST.json here" beats five separate "no such file" errors.
    ///
    /// **`api/error_shapes.json` is required, not additive.** A bundle recorded
    /// only successes contains no not-found evidence at all, so a consumer that
    /// wants to replay one would have to invent what a `404` looks like — and its
    /// claim would be unfounded. Treating the document as optional let a bundle
    /// drop the tool's only measurement of that and still verify clean, which
    /// makes "this bundle can tell you how the API fails" true of some bundles
    /// and not others with nothing to tell the reader which is which.
    ///
    /// It is read back through [`crate::http::probe::ErrorShapes`], the type that
    /// wrote it, so a document that is present and unusable fails here, by name,
    /// rather than at some consumer that happened to parse it.
    pub fn open(root: &Path) -> Result<Bundle, BundleError> {
        if !root.is_dir() {
            return Err(BundleError::NotADirectory {
                root: root.display().to_string(),
            });
        }
        let manifest_path = root.join("MANIFEST.json");
        // The schema version is read **first, and on its own**, because it is
        // the one fact that decides whether the rest of the document means
        // anything.
        //
        // A bundle written by an older schema is **refused**, not read with
        // the new reader's defaults. The version-1 patchmap carried a `repair`
        // block and an `expectations.summary` block, and its class ids named
        // a repair tool's internal decisions; a reader that understood the
        // current shape would silently ignore all three and report a bundle
        // as consistent when it is not.
        //
        // Reading the version before the document matters as much as refusing
        // it: a version-1 `MANIFEST.json` does not have the fields the current
        // reader wants, so a reader that parsed the document first would fail
        // on a *missing field* and say nothing about the version that caused
        // it. The version is the diagnosis; the missing field is a symptom.
        // One read, two narrow parses: the version on its own first (the
        // diagnosis), then the typed document from the bytes already held. The
        // old reader read `MANIFEST.json` twice and built a whole `Value` tree
        // for each of those reads; the version probe skips every other field
        // without materialising it, so neither the second read nor the second
        // full parse is needed.
        let (probe, manifest_raw) = probe_manifest_with(&manifest_path, |p| std::fs::read(p))?;
        let version = match probe {
            ManifestProbe::Version(v) => v,
            ManifestProbe::Missing => {
                return Err(BundleError::ManifestNotFound {
                    path: manifest_path.display().to_string(),
                });
            }
            ManifestProbe::NotABundle(why) => return Err(why),
        };
        if version != crate::SCHEMA_VERSION {
            return Err(BundleError::UnsupportedManifestVersion {
                path: manifest_path.display().to_string(),
                version,
                current: crate::SCHEMA_VERSION,
                root: root.display().to_string(),
            });
        }
        // The manifest's version was checked above with its tailored refusal.
        // The typed parse still reads the original bytes, so a shape error
        // carries serde's line and column exactly as it always did.
        let manifest: Manifest =
            serde_json::from_slice(&manifest_raw).map_err(|e| BundleError::InvalidJson {
                path: manifest_path.display().to_string(),
                detail: e.to_string(),
            })?;
        // Every other document carries its own version, checked before its full
        // shape: a document written to another schema is refused at the file
        // that caused it, not reported as a missing field at some consumer.
        let index: ChunkIndex = read_versioned_json(&root.join("chunks/index.json"))?;
        // Arithmetic on the index's offsets and sizes is checked before any
        // command assembles a byte: a crafted `offset` must not reach
        // `Layout::of` as a panic. See `ChunkIndex::validate_arithmetic`.
        index.validate_arithmetic()?;
        let checksums: Checksums = read_versioned_json(&root.join("verify/checksums.json"))?;
        let recorded: Selfcheck = read_versioned_json(&root.join("verify/selfcheck.json"))?;
        let error_shapes: ErrorShapes = read_versioned_json(&root.join("api/error_shapes.json"))?;
        let error_responses: crate::http::ErrorResponses =
            read_versioned_json(&root.join("api/error_responses.json"))?;
        let rejections: RejectionsDocument =
            read_versioned_json(&root.join("diagnostics/rejections.json"))?;
        let path_map: PathMapDocument = read_versioned_json(&root.join(crate::pathmap::DOCUMENT))?;
        let patchmaps = read_patchmaps(root)?;
        // **The shape of every document-supplied path is checked at the door.**
        // `verify` is the command an operator runs on a bundle they may not have
        // produced, and every join below this point is `root.join(document
        // field)`. Checking at the individual joins caught only the sinks that
        // happened to remember; a field read by A6, by A18 or by `materialize`
        // through the patchmap was still a way out. One pass here names the file
        // and the field before any command reads a byte.
        validate_document_paths(&manifest, &index, &patchmaps, &error_responses, &path_map)?;
        Ok(Bundle {
            root: root.to_path_buf(),
            manifest,
            index,
            patchmaps,
            checksums,
            recorded,
            error_shapes,
            error_responses,
            rejections,
            path_map,
        })
    }

    /// One line naming the bundle, for the stderr narration.
    pub fn describe(&self) -> String {
        let v = &self.manifest.versions;
        format!(
            "{} {} {} ({}) -> {} ({}) - {} blobs, {} patchmaps, {} error shapes, \
             recorded {} rows {} failed",
            self.manifest.biz.id,
            v.old.tag,
            v.old.build_id,
            self.manifest.capture.id,
            v.new.tag,
            v.new.build_id,
            self.index.blobs.len(),
            self.patchmaps.len(),
            self.error_shapes.shapes.len(),
            self.recorded.counts.total,
            self.recorded.counts.failed,
        )
    }
}

/// Read every `patchmaps/*.json`, keyed by the id the document declares.
///
/// Keyed by `capture_id` rather than by filename: the filename is a convenience
/// and the field is the identity, so trusting it would let a renamed file
/// masquerade as a second capture. The filename is therefore **not** required to
/// equal the id, but two documents may not claim the same id: that is one capture
/// with two irreconcilable descriptions, and `BTreeMap::insert` would drop the
/// second silently, so this is an explicit error.
///
/// A directory entry that cannot be read, and two documents declaring one id, are
/// both errors naming the file(s). `verify` is the last place a bundle can be
/// told it is structurally wrong; a capture that vanished between two patchmaps
/// is exactly the defect it must not step over.
///
/// **A missing directory is an empty set, not an error.** `MANIFEST.json` is what
/// makes a directory a bundle; `patchmaps/` is where its captures live, and a
/// bundle can legitimately have none - `--no-chunk-blobs` admits captures and
/// stores no blobs, so there is nothing to map. Refusing to open such a bundle
/// would hide the finding a reader wants behind a layout complaint.
fn read_patchmaps(root: &Path) -> Result<BTreeMap<String, PatchMap>, BundleError> {
    let dir = root.join("patchmaps");
    let rd = match std::fs::read_dir(&dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            tracing::warn!(
                artifact = %root.display(),
                "no patchmaps/ directory: the bundle has no captures to verify"
            );
            return Ok(BTreeMap::new());
        }
        Err(e) => {
            return Err(BundleError::CannotRead {
                path: dir.display().to_string(),
                detail: e.to_string(),
            });
        }
    };
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in rd {
        let entry = entry.map_err(|e| BundleError::CannotReadEntry {
            dir: dir.display().to_string(),
            detail: e.to_string(),
        })?;
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "json") {
            paths.push(path);
        }
    }
    paths.sort();
    let mut out = BTreeMap::new();
    let mut from: BTreeMap<String, PathBuf> = BTreeMap::new();
    for p in paths {
        // The version is checked per file, before its full shape, so a bad
        // patchmap is named here rather than the directory it came from.
        let map: PatchMap = read_versioned_json(&p)?;
        let id = map.capture_id.clone();
        if let Some(first) = from.get(&id) {
            return Err(BundleError::DuplicatePatchmap {
                capture_id: id,
                first: first.display().to_string(),
                second: p.display().to_string(),
            });
        }
        from.insert(id.clone(), p);
        out.insert(id, map);
    }
    Ok(out)
}

/// Refuse a bundle whose own documents name a path that leaves it.
///
/// These fields become filesystem joins inside the offline commands:
///
/// - `chunks/index.json`'s `stored_path` is read by A6 and by every chunk
///   decode;
/// - `chunks/index.json`'s `references[].path` and `patchmaps/*.json`'s `path`
///   key the rebuild, and `materialize` turns the rebuilt path back into
///   `--out/<tree>/<path>`;
/// - `patchmaps/*.json`'s `expectations.result_path` names where the rebuilt
///   bytes end up, under the bundle's `expected/` tree. Its tail is the game's
///   own path, so it follows the logical rule and may name a device component;
/// - `MANIFEST.json`'s `capture.id` names the default `materialize` output when
///   the artifact itself is a filesystem root.
///
/// A bundle is a document someone may have edited, so this is the read-side
/// twin of the check `manifest::capture` applies before writing a path under
/// `--out`. The rule is the shared one in [`crate::paths`]: no `\`, absolute
/// path, drive prefix, `..`, empty component or Windows alias can name a file
/// inside the bundle.
///
/// **Refused, not repaired.** A field that fails the rule is an error naming the
/// document, the field and the value; silently skipping it would let a tampered
/// bundle verify clean while omitting the one blob or capture that made it
/// interesting.
fn validate_document_paths(
    manifest: &Manifest,
    index: &ChunkIndex,
    patchmaps: &BTreeMap<String, PatchMap>,
    error_responses: &crate::http::ErrorResponses,
    path_map: &PathMapDocument,
) -> Result<(), BundleError> {
    if let Some(problem) = crate::paths::field_component_problem(&manifest.capture.id) {
        return Err(BundleError::CaptureIdProblem { problem });
    }
    for blob in &index.blobs {
        if let Some(rel) = blob.props.stored_path.as_deref()
            && let Some(problem) = crate::paths::relative_path_problem(rel)
        {
            return Err(BundleError::BlobStoredPathProblem {
                chunk_id: blob.props.chunk_id.clone(),
                problem,
            });
        }
        for reference in &blob.referenced_by {
            // A reference is a **logical** path: the game's spelling, which may
            // name a device component. The on-disk twin is the escaped
            // `stored_path`, checked above.
            if let Some(problem) = crate::paths::logical_path_problem(&reference.path) {
                return Err(BundleError::BlobReferencePathProblem {
                    chunk_id: blob.props.chunk_id.clone(),
                    problem,
                });
            }
        }
    }
    for map in patchmaps.values() {
        if let Some(problem) = crate::paths::logical_path_problem(&map.path) {
            return Err(BundleError::PatchmapPathProblem {
                capture_id: map.capture_id.clone(),
                problem,
            });
        }
        // `result_path` carries the `expected/` tree, but its tail is written
        // from the game's own path (`expected/<path>`), so it uses the logical
        // rule: a device component there is legitimate and escaped on disk,
        // while an escape, a drive, a backslash or an empty component is not a
        // path the writer could have produced and cannot point inside the
        // bundle.
        if let Some(result_path) = map.expectations.result_path.as_deref()
            && let Some(problem) = crate::paths::logical_path_problem(result_path)
        {
            return Err(BundleError::PatchmapResultPathProblem {
                capture_id: map.capture_id.clone(),
                problem,
            });
        }
    }
    for row in &error_responses.responses {
        if let Some(rel) = row.stored_path.as_deref()
            && let Some(problem) = crate::paths::relative_path_problem(rel)
        {
            return Err(BundleError::ErrorResponseStoredPathProblem {
                seq: row.seq,
                problem,
            });
        }
    }
    // The mapping document is the reader's authority for escaped names, so it
    // must itself be safe and agree with the rule the writer used. A logical
    // path may name a device; the on-disk path may not, and must be exactly the
    // escape of the logical one — a map that redirected a read elsewhere would
    // be a way past every join above.
    for entry in &path_map.entries {
        if let Some(problem) = crate::paths::logical_path_problem(&entry.logical) {
            return Err(BundleError::PathMapLogicalPathProblem { problem });
        }
        if let Some(problem) = crate::paths::relative_path_problem(&entry.on_disk) {
            return Err(BundleError::PathMapOnDiskPathProblem { problem });
        }
        let expected = crate::paths::escape_path(&entry.logical);
        if entry.on_disk != expected {
            return Err(BundleError::PathMapMappingMismatch {
                logical: entry.logical.clone(),
                on_disk: entry.on_disk.clone(),
                expected,
            });
        }
    }
    Ok(())
}

/// Read one JSON document's `schema_version` without building a `Value` for
/// every other field in it.
///
/// Exactly the same answer as `from_slice::<Value>` followed by
/// `value.get("schema_version").and_then(Value::as_u64)`: a repeated key keeps
/// the last value, a non-object document has no version, and a version that is
/// not an unsigned integer is unusable. Other fields are skipped as tokens, so
/// a 10 MB manifest costs one pass over its bytes rather than a full `Value`
/// tree that is dropped before the typed parse. The typed parse is still
/// `from_slice`, so its errors keep serde's line and column.
fn declared_version(raw: &[u8]) -> Result<Option<u64>, serde_json::Error> {
    use serde::Deserializer;
    use serde::de::{IgnoredAny, MapAccess, Visitor};
    struct OnlyVersion;
    impl<'de> Visitor<'de> for OnlyVersion {
        type Value = Option<u64>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a JSON value")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut found = None;
            while let Some(key) = map.next_key::<String>()? {
                if key == "schema_version" {
                    found = map.next_value::<serde_json::Value>()?.as_u64();
                } else {
                    let _: IgnoredAny = map.next_value()?;
                }
            }
            Ok(found)
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<Self::Value, A::Error> {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            Ok(None)
        }
        fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_string<E: serde::de::Error>(self, _: String) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_char<E: serde::de::Error>(self, _: char) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_bytes<E: serde::de::Error>(self, _: &[u8]) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_byte_buf<E: serde::de::Error>(self, _: Vec<u8>) -> Result<Self::Value, E> {
            Ok(None)
        }
    }
    serde_json::Deserializer::from_slice(raw).deserialize_any(OnlyVersion)
}

/// [`declared_version`], with the path prefixed on a syntax error so a failure
/// inside a 95-file bundle is findable without a second pass to work out which
/// file the tool was reading.
fn declared_version_at(path: &Path, raw: &[u8]) -> Result<Option<u64>, BundleError> {
    declared_version(raw).map_err(|e| BundleError::InvalidJson {
        path: path.display().to_string(),
        detail: e.to_string(),
    })
}

/// Read one JSON document whose schema version must match this build's.
///
/// The version is read **on its own, first**, exactly as [`Bundle::open`]
/// does for `MANIFEST.json`: it is the diagnosis, and a field the current type
/// expects but the document does not have is only a symptom of a version
/// mismatch. Parsing the full type first would report the missing field and say
/// nothing about the version that caused it, or — worse — apply current
/// semantics to a document that means something else.
///
/// A document whose version is not this build's is refused naming the file, the
/// version found and the version expected. A document with no readable version
/// is refused too: every document this bundle requires carries one, so there is
/// no safe default to fall back to.
fn read_versioned_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, BundleError> {
    let raw = std::fs::read(path).map_err(|e| BundleError::ReadFailed {
        path: path.display().to_string(),
        detail: e.to_string(),
    })?;
    match declared_version_at(path, &raw)? {
        Some(v) if v == u64::from(crate::SCHEMA_VERSION) => {}
        Some(v) => {
            return Err(BundleError::UnsupportedDocumentVersion {
                path: path.display().to_string(),
                version: v,
                current: crate::SCHEMA_VERSION,
            });
        }
        None => {
            return Err(BundleError::DocumentWithoutVersion {
                path: path.display().to_string(),
            });
        }
    }
    serde_json::from_slice(&raw).map_err(|e| BundleError::InvalidJson {
        path: path.display().to_string(),
        detail: e.to_string(),
    })
}

/// What a directory's `MANIFEST.json` says about whether it is a bundle.
///
/// Three outcomes, kept apart because conflating them loses a bundle:
/// **absence** and **a document that is not a bundle** are both "step over",
/// but a manifest the process **cannot read** is an entry the walk could not
/// see, and [`super::list::list`] must fail rather than answer with a shorter inventory.
#[derive(Debug)]
pub enum ManifestProbe {
    /// No `MANIFEST.json` here: not a bundle.
    Missing,
    /// A manifest exists but declares no schema version this build can read:
    /// not a bundle.
    NotABundle(BundleError),
    /// A readable manifest declaring this schema version.
    Version(u32),
}

/// Whether the manifest at `path` resolves inside `root`, the bundle root that
/// holds it.
///
/// Both ends are canonicalized, so a symlinked root is legitimate — its
/// canonical form is the target, and the manifest under it is contained — while
/// a `MANIFEST.json` that is itself a link to a tree outside the root resolves
/// elsewhere and is refused. This is the same decision the walkers make for
/// directories and files, applied to the one document they do not descend
/// through before reading. A path that cannot be resolved (a broken link, or a
/// root that is gone) is not contained either.
pub(super) fn manifest_under_root(root: &Path, manifest: &Path) -> bool {
    let Ok(canonical_root) = std::fs::canonicalize(root) else {
        return false;
    };
    canonical_under_root(&canonical_root, manifest).is_some()
}

/// Probe a `MANIFEST.json`, distinguishing absence from a read failure.
///
/// **Nothing but the version.** The document is read as a JSON value rather
/// than as a [`Manifest`], because a bundle written by an older schema does
/// not have the fields the current reader wants: parsed as a `Manifest` it
/// fails on a missing field, and the message names a symptom instead of the
/// cause. The version is the diagnosis.
///
/// A document with no readable version is **not a bundle** — a half-written
/// capture, or a directory that only looks like one — and says so. A document
/// that could not be read at all is not the same fact: it is returned as
/// `Err` naming the path and the I/O error, because a bundle may be behind it.
///
/// **The manifest is contained before it is read.** `metadata` follows links,
/// so a symlinked `MANIFEST.json` pointing outside the bundle looks like an
/// ordinary file here. Resolving it against its own directory first means a
/// link out of the root is refused rather than surfacing bytes the root does
/// not own — the same rule the recursive walkers apply to the files beneath a
/// bundle. In `list` such a directory is simply stepped over; in
/// [`Bundle::open`] the refusal is named from the same probe, which also hands
/// the caller the bytes it read so the typed document need not be read again.
///
/// The reader is a parameter so [`super::list::list_with`] can inject a failing one; the
/// only other caller passes [`std::fs::read`].
pub fn probe_manifest(
    path: &Path,
    read: impl FnOnce(&Path) -> std::io::Result<Vec<u8>>,
) -> Result<ManifestProbe, BundleError> {
    Ok(probe_manifest_with(path, read)?.0)
}

/// [`probe_manifest`] plus the bytes it read, for the one caller that goes on
/// to parse the typed document.
fn probe_manifest_with(
    path: &Path,
    read: impl FnOnce(&Path) -> std::io::Result<Vec<u8>>,
) -> Result<(ManifestProbe, Vec<u8>), BundleError> {
    match std::fs::metadata(path) {
        Ok(m) if m.is_file() => {}
        // A `MANIFEST.json` that is not a file is not a manifest: the directory
        // is not a bundle, and the walk keeps descending.
        Ok(_) => return Ok((ManifestProbe::Missing, Vec::new())),
        // Nothing there means no bundle. Anything else is a directory the walk
        // could not see, which is not the same as an empty one.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok((ManifestProbe::Missing, Vec::new()));
        }
        Err(e) => {
            return Err(BundleError::CannotRead {
                path: path.display().to_string(),
                detail: e.to_string(),
            });
        }
    }
    // `metadata` followed the link; check containment before reading the bytes.
    // The root a manifest belongs to is the directory that holds it.
    let contained = path
        .parent()
        .is_some_and(|root| manifest_under_root(root, path));
    if !contained {
        return Ok((
            ManifestProbe::NotABundle(BundleError::ManifestOutsideRoot {
                path: path.display().to_string(),
            }),
            Vec::new(),
        ));
    }
    let raw = read(path).map_err(|e| BundleError::CannotRead {
        path: path.display().to_string(),
        detail: e.to_string(),
    })?;
    let probe = match declared_version_at(path, &raw) {
        Ok(Some(v)) => ManifestProbe::Version(v as u32),
        Ok(None) => {
            return Ok((
                ManifestProbe::NotABundle(BundleError::ManifestWithoutVersion {
                    path: path.display().to_string(),
                }),
                raw,
            ));
        }
        Err(e) => return Ok((ManifestProbe::NotABundle(e), raw)),
    };
    Ok((probe, raw))
}
