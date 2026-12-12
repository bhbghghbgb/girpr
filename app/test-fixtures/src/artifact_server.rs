//! The loopback replay server.
//!
//! The replay mechanics are documented here, on the items that implement
//! them; the claim, gates and assertions they serve are
//! `docs/girpr/artifact-bridge.md`,
//! Why it exists, Gates, and The assertions. This module is reached from
//! `tests/artifact_repair_bridge.rs` (the cross-tool
//! claim) and from `tests/artifact_server.rs` (the server's own tests), through
//! thin `use girpr_test_fixtures::artifact_server as server;` shims, so the
//! several-hundred-line replay server compiles once instead of being inlined
//! into both binaries. It is deliberately a module of its own, with its own
//! route family and request log: it is a different fake HTTP server from the
//! offline HYP/Sophon mock in this crate's root, and the two stay distinct.
//!
//! **What it does.** Opens one `gircap` artifact bundle **read-only** and serves
//! its bytes on ephemeral `127.0.0.1` ports, so the real `girpr` binary can be
//! pointed at it with `--hyp-base` / `--sophon-base` and patch a scratch copy of
//! the bundle's `game/` fixture.
//!
//! **Four listeners, one route family each.** The count that matters is that
//! *manifests and chunks are on different ports*, which is what makes a crossed
//! prefix impossible rather than merely unlikely (`docs/girpr/artifact-bridge.md`, The server):
//!
//! | listener | request | served from |
//! |---|---|---|
//! | hyp | `GET <hyp>/getGameConfigs` etc. | `api/get*.json`, verbatim |
//! | build | `GET <sophon>/getBuild[?tag=]` / `POST <sophon>/getPatchBuild` | `api/getBuild.<tag>.json`, **rewritten**; empty patch build, **synthesised** |
//! | manifest | `GET <manifest-prefix>/<manifest-id>` | `manifests/<tag>/<field>.manifest.zst` |
//! | chunk | `GET <chunk-prefix>/<chunk-id>` | `chunks/blobs/<chunk-id>.zst` |
//!
//! **The rewrite (`docs/girpr/artifact-bridge.md`, Change the scheme and authority; keep the path) is the whole trick.** `--hyp-base` and
//! `--sophon-base` redirect the metadata calls only; manifest and chunk URLs are
//! built by `sophon::join_url` from a `url_prefix` read out of the *response
//! body*, so a body served verbatim sends `girpr` to the production CDN no
//! matter what the flags say. So each `manifests[].chunk_download.url_prefix`
//! and `manifests[].manifest_download.url_prefix` has its **scheme and
//! authority** swapped for the listener's own, keeping the path byte-for-byte.
//! The bundle on disk is never written — the ports are only known after the
//! listeners bind, and the bundle has to still pass `gircap verify`
//! afterwards.
//!
//! Two body fields are load-bearing and must survive the rewrite untouched:
//! `manifest.checksum` (MD5 of the **decompressed** manifest, verified by
//! `sophon::fetch_manifest` before the protobuf is parsed — altering it kills
//! the run at metadata with exit `2`) and `manifest.id` (it is the URL path
//! segment). `rewrite_changes_only_the_two_url_prefixes` pins that.
//! `url_suffix` is irrelevant either way: `sophon::join_url` builds
//! `{prefix}/{id}` and never reads it, though the recorded value still passes
//! through unchanged (the same test pins that too).
//!
//! **The `build_id` invariant (`docs/girpr/artifact-bridge.md`, Change the scheme and authority; keep the path).** Every blob request carries
//! `<build_id>` as the second-to-last path segment, and it must name the build
//! that declared the id. That is enforced strictly for manifests: the index is
//! keyed by `(build_id, id)` as it is built while rewriting (`docs/girpr/artifact-bridge.md`, How a manifest id resolves to a file),
//! so two builds declaring the same id keep separate entries and a request
//! under a build that did not declare it is refused. For chunks it is enforced
//! as "the
//! latest build's id, or `blob_wrong_build`", because that is every request
//! `girpr` can make — chunk URLs come from the *latest* build's
//! `chunk_download.url_prefix` (`repair::manifest::fetch_latest`), and the
//! bundle does not record a per-build chunk declaration to attribute against
//! (`chunks/index.json` records which captures referenced a blob, not which
//! build's manifest declares it).
//!
//! **Nothing here invents a byte from a capture.** Every served body comes out
//! of a file the bundle vouches for; the only synthesised content is the
//! failure shapes (replayed from `api/error_shapes.json`, `docs/girpr/artifact-bridge.md`, Not-found is replayed, not chosen) and
//! the **empty `getPatchBuild`** answer. Captured bundles carry no patch-build
//! body, so the bridge deliberately answers an empty one: the always-on stale
//! sweep then contributes no delete tags and every byte-stable artifact
//! contract (`SUMMARY`, `PLAN`, `PLAN` JSON, hit expectations) stays unchanged.
//! The user-visible sweep contract is documented in
//! `docs/girpr/machine-contracts.md`, under the `SUMMARY` /
//! `deleted_extra_bytes` contract (record stream).
//!
//! **What this module does not know about.** The bundle's *records* — the
//! capture matrix and the patchmaps — are read by
//! `bundle` module in `tests/artifact_repair_bridge.rs`, the artifact suite's business. The
//! server serves bytes and answers routes; it does not know what a patch is.

// The module is reached from two test binaries and each of them uses a
// different part of it, so most of it is dead code in any one of them.
#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};
use std::hash::Hasher;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use fs2::FileExt;
use serde_json::Value;

// The bundle fixture's JSON I/O lives once at the crate root; the bundle's
// schema requirements stay here.
use crate::{read_json, str_field};

// ---------------------------------------------------------------------------
// request log (`docs/girpr/artifact-bridge.md`, The request log is not optional, and it is the primary source)
// ---------------------------------------------------------------------------

/// Which route family a request arrived on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum HitKind {
    /// `getGameConfigs` / `getGameBranches` / `getGameDeprecatedFileConfigs`.
    Api,
    /// Sophon `getBuild`.
    Build,
    /// A manifest blob.
    Manifest,
    /// A chunk blob.
    Chunk,
}

impl HitKind {
    fn label(self) -> &'static str {
        match self {
            HitKind::Api => "api",
            HitKind::Build => "build",
            HitKind::Manifest => "manifest",
            HitKind::Chunk => "chunk",
        }
    }
}

/// One request, as the server recorded it.
///
/// The log — not `SUMMARY`, and not the trace log — is the source for the
/// fetch-set assertion: the ids asked for are compared with the patchmap's
/// per-chunk `plan[]` verdicts (`FETCH` / `REUSE`). `must_not_fetch` is carried
/// in the patchmap but is not the assertion's source (`docs/girpr/artifact-bridge.md`, The assertions). A
/// `download_bytes` total cannot see a chunk that was fetched when it should
/// have been reused *locally*; a substring search over `--log-file` cannot
/// either, because a reused chunk is logged too, and matching the bare id
/// false-positives on the "reused it" line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub kind: HitKind,
    /// The API name, or the manifest / chunk id.
    pub id: String,
    /// The `<build_id>` path segment; `None` on the JSON routes.
    pub build: Option<String>,
}

impl std::fmt::Display for Hit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.build {
            Some(b) => write!(f, "{} {} ({b})", self.kind.label(), self.id),
            None => write!(f, "{} {}", self.kind.label(), self.id),
        }
    }
}

// ---------------------------------------------------------------------------
// the bundle, opened read-only
// ---------------------------------------------------------------------------

/// A `gircap` artifact bundle, opened read-only.
///
/// This is the **fixture** half of a bundle: the versions, the API bodies and
/// the blobs. The bundle's *records* — the capture matrix and the patchmaps —
/// are read by the artifact suite's `bundle` module, and the server does not need them:
/// it serves bytes and answers routes.
///
/// Nothing in this struct is a cache of a live server: every path points into
/// the bundle, and every rule is derived from what the bundle recorded. The
/// bridge never writes here — `docs/girpr/artifact-bridge.md`,
/// The bundle is the fixture; a copy is the working tree.
#[derive(Clone, Debug)]
pub struct Bundle {
    pub root: PathBuf,
    /// `MANIFEST.json → biz.id`, which is what `--biz` must be given.
    pub biz: String,
    pub old_tag: String,
    pub new_tag: String,
    pub old_build: String,
    pub new_build: String,
}

impl Bundle {
    /// Open a bundle. Panics carry the path, because every failure here is
    /// "this directory is not a bundle", which is a human mistake.
    pub fn open(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref().to_path_buf();
        let manifest_path = root.join("MANIFEST.json");
        let manifest: Value = read_json(&manifest_path);
        let versions = &manifest["versions"];
        let old_tag = str_field(&versions["old"]["tag"], &manifest_path);
        let new_tag = str_field(&versions["new"]["tag"], &manifest_path);
        let old_build = str_field(&versions["old"]["build_id"], &manifest_path);
        let new_build = str_field(&versions["new"]["build_id"], &manifest_path);
        let biz = str_field(&manifest["biz"]["id"], &manifest_path);

        Self {
            root,
            biz,
            old_tag,
            new_tag,
            old_build,
            new_build,
        }
    }

    /// The four `api/*.json` bodies served verbatim by the hyp listener.
    pub fn api_body(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.root.join("api").join(name))
            .unwrap_or_else(|e| panic!("read api/{name} in {}: {e}", self.root.display()))
    }

    /// The recorded `api/getBuild.<tag>.json`, verbatim, before any rewrite.
    pub fn recorded_build_body(&self, tag: &str) -> Vec<u8> {
        self.api_body(&format!("getBuild.{tag}.json"))
    }

    /// `manifests/<tag>/<field>.manifest.zst`, if the bundle carries it.
    pub fn manifest_archive(&self, tag: &str, field: &str) -> Option<PathBuf> {
        let p = self
            .root
            .join("manifests")
            .join(tag)
            .join(format!("{field}.manifest.zst"));
        p.is_file().then_some(p)
    }

    /// `chunks/blobs/<id>.zst`, if the bundle carries it.
    pub fn chunk_blob(&self, id: &str) -> Option<PathBuf> {
        // The id reaches here straight out of a URL path segment, so refuse
        // anything that could climb out of the bundle before touching the disk.
        if id.is_empty() || id.contains('/') || id.contains('\\') || id.contains("..") {
            return None;
        }
        let p = self
            .root
            .join("chunks")
            .join("blobs")
            .join(format!("{id}.zst"));
        p.is_file().then_some(p)
    }
}

// ---------------------------------------------------------------------------
// the bridge: four listeners over one bundle
// ---------------------------------------------------------------------------

/// The four origins a `girpr` run is pointed at.
#[derive(Clone, Debug)]
pub struct Origins {
    pub hyp_base: String,
    pub sophon_base: String,
    /// Not a `--flag` target: these two exist only inside rewritten bodies, as
    /// the `url_prefix` `girpr` will build manifest and chunk URLs from.
    pub manifest_origin: String,
    pub chunk_origin: String,
}

/// One manifest id, and where the archive behind it lives.
///
/// Built **while rewriting the `getBuild` body** (`docs/girpr/artifact-bridge.md`, How a manifest id resolves to a file): the loop
/// over `manifests[]` is where every id in the bundle passes through, and a
/// filesystem scan over `manifests/*/*.meta.json` would answer a different
/// question — "is this archive in the bundle" rather than "did *this build*
/// declare it", which is exactly the `build_id` distinction. The `.meta.json`
/// sidecars carry the same facts but are deliberately not wired in:
/// `getBuild.<tag>.json` is the authoritative body the client actually
/// parses, and a second source of truth for the same fact is the kind of
/// thing that drifts. Entries are keyed by `(build_id, id)`: two builds may
/// declare the same id, and keying by id alone would let the second
/// overwrite the first's tag, field and archive.
#[derive(Clone, Debug)]
struct ManifestEntry {
    id: String,
    field: String,
    tag: String,
    build_id: String,
    /// `manifests/<tag>/<field>.manifest.zst`, if the bundle carries it.
    ///
    /// Three counts, three different things: one `getBuild` body **declares
    /// five** manifest entries (`game` plus four audio languages), the bundle
    /// stores the **two** the capture kept (`game` and `en-us`) per tag, and
    /// a run **selects two** of them per build — so it fetches **four**
    /// archives per run, the latest build's two and the local build's two.
    ///
    /// So this is `None` more often than not — and that is the `404` a
    /// `--audio` widening would hit (`docs/girpr/artifact-bridge.md`, Which manifests to serve).
    archive: Option<PathBuf>,
}

/// Everything the listeners serve from. One instance per `Bridge`.
struct Served {
    bundle: Bundle,
    /// Rewritten `getBuild` bodies, keyed by the tag they answer for.
    builds: HashMap<String, Vec<u8>>,
    /// Manifest declarations keyed by `(build_id, id)`. Two builds may declare
    /// the same id; keying by id alone would let the second overwrite the
    /// first's tag, field and archive.
    manifest_index: HashMap<(String, String), ManifestEntry>,
    /// `api/error_shapes.json`, when the bundle has one.
    shapes: Option<HashMap<String, Shape>>,
    /// `true` when the bundle predates the file and the not-found shapes are
    /// being synthesized rather than replayed. The bridge logs this rather than
    /// passing the not-found assertions silently (`docs/girpr/artifact-bridge.md`, Not-found is replayed, not chosen).
    shapes_synthesized: bool,
    log: Mutex<Vec<Hit>>,
}

/// A measured failure shape, replayed verbatim except for the fields the
/// document marks volatile (`docs/girpr/artifact-bridge.md`, Not-found is replayed, not chosen).
struct Shape {
    status: u16,
    content_type: String,
    body: String,
}

/// The running bridge. Dropping it stops the listeners.
pub struct Bridge {
    served: Arc<Served>,
    handles: Vec<tokio::task::JoinHandle<()>>,
    origins: Origins,
}

impl Bridge {
    /// Bind the four listeners, then build the served state, then serve.
    ///
    /// The order is forced: the rewrite needs the ports, and the ports only
    /// exist once the listeners are bound. Binding before loading also means a
    /// bundle that cannot be loaded fails after four sockets have been opened,
    /// which the drop below cleans up.
    pub async fn start(bundle: Bundle) -> Self {
        let hyp = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind hyp listener");
        let build = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind sophon getBuild listener");
        let manifest = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind manifest listener");
        let chunk = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind chunk listener");

        let origin = |l: &tokio::net::TcpListener| {
            format!(
                "http://127.0.0.1:{}",
                l.local_addr().expect("local addr").port()
            )
        };
        let served = Arc::new(Served::load(bundle, &origin(&manifest), &origin(&chunk)));

        let origins = Origins {
            hyp_base: format!("{}/hyp/hyp-connect/api", origin(&hyp)),
            sophon_base: format!("{}/downloader/sophon_chunk/api", origin(&build)),
            manifest_origin: origin(&manifest),
            chunk_origin: origin(&chunk),
        };

        let mut handles = Vec::new();
        for (listener, route) in [
            (hyp, Route::Hyp),
            (build, Route::Build),
            (manifest, Route::Manifest),
            (chunk, Route::Chunk),
        ] {
            let served = served.clone();
            handles.push(tokio::spawn(async move {
                accept_loop(listener, route, served).await;
            }));
        }

        Self {
            served,
            handles,
            origins,
        }
    }

    /// The `--hyp-base` / `--sophon-base` values for one run.
    pub fn origins(&self) -> &Origins {
        &self.origins
    }

    pub fn bundle(&self) -> &Bundle {
        &self.served.bundle
    }

    /// How many requests have been recorded so far.
    ///
    /// A test that shares its bridge with others captures this before its run
    /// and passes the value as the `start` checkpoint to the `_since` methods,
    /// so its assertions see only its own requests.
    pub fn log_len(&self) -> usize {
        self.served.log.lock().expect("request log").len()
    }

    /// Everything the server has been asked for, in order.
    pub fn hits(&self) -> Vec<Hit> {
        self.hits_from(0)
    }

    /// The requests recorded at or after `start`, in order. One test's share
    /// of a log shared with earlier tests in the same process.
    pub fn hits_since(&self, start: usize) -> Vec<Hit> {
        self.hits_from(start)
    }

    fn hits_from(&self, start: usize) -> Vec<Hit> {
        let log = self.served.log.lock().expect("request log");
        log.iter().skip(start).cloned().collect()
    }

    /// The chunk ids requested so far — the fetch set the driver compares with
    /// the patchmap's `plan[]` verdicts. The log records the *request*, whether
    /// or not it was served, which is what makes "asked once and 404'd" visible
    /// rather than "never asked".
    pub fn chunk_ids(&self) -> Vec<String> {
        Self::chunk_ids_from(self.hits())
    }

    /// The chunk ids recorded at or after `start`.
    pub fn chunk_ids_since(&self, start: usize) -> Vec<String> {
        Self::chunk_ids_from(self.hits_since(start))
    }

    fn chunk_ids_from(hits: Vec<Hit>) -> Vec<String> {
        hits.into_iter()
            .filter(|h| h.kind == HitKind::Chunk)
            .map(|h| h.id)
            .collect()
    }

    /// The `<build_id>` each chunk request carried, paired with its id. The
    /// `build_id` invariant (`docs/girpr/artifact-bridge.md`, Change the scheme and authority; keep the path) is assertable from this.
    pub fn chunk_requests(&self) -> Vec<(String, String)> {
        Self::chunk_requests_from(self.hits())
    }

    /// The chunk requests recorded at or after `start`.
    pub fn chunk_requests_since(&self, start: usize) -> Vec<(String, String)> {
        Self::chunk_requests_from(self.hits_since(start))
    }

    fn chunk_requests_from(hits: Vec<Hit>) -> Vec<(String, String)> {
        hits.into_iter()
            .filter(|h| h.kind == HitKind::Chunk)
            .map(|h| (h.build.unwrap_or_default(), h.id))
            .collect()
    }

    /// `true` when the bundle carried no `api/error_shapes.json`, so the
    /// not-found shapes are synthesized from the measured live behaviour rather
    /// than replayed from evidence.
    pub fn shapes_synthesized(&self) -> bool {
        self.served.shapes_synthesized
    }

    /// The recorded shape for an id, for tests that want to compare the
    /// replay against the document.
    pub fn recorded_shape(&self, id: &str) -> Option<(u16, String, String)> {
        self.served
            .shapes
            .as_ref()
            .and_then(|s| s.get(id))
            .map(|s| (s.status, s.content_type.clone(), s.body.clone()))
    }

    /// The rewritten `getBuild` body for a tag, as it is served.
    pub fn served_build(&self, tag: &str) -> Option<Vec<u8>> {
        self.served.builds.get(tag).cloned()
    }

    /// Where a manifest id declared by `build_id` resolves:
    /// `(tag, field, declaring build_id)`, and whether the bundle actually
    /// carries that field's archive.
    ///
    /// The key is `(build_id, id)`: both builds may declare the same id, so a
    /// bare id cannot name a single declaration. A request always knows the
    /// build it is asking under (it is the second-to-last URL segment), so
    /// callers key by both.
    ///
    /// The last element is that fact stated as data from
    /// `docs/girpr/artifact-bridge.md`, Which manifests to serve: a `getBuild`
    /// body declares five manifest entries and the bundle stores two of them,
    /// so three of that body's five ids resolve to an archive that does not
    /// exist — and that is exactly what a widened `--audio` would ask for.
    ///
    /// Those are the *bundle's* counts, not a run's: a run selects two of the
    /// five per build (`game` and `en-us`) and fetches **four** archives per
    /// run, the latest build's two and the local build's two.
    pub fn manifest_resolution_for(
        &self,
        build_id: &str,
        id: &str,
    ) -> Option<(String, String, String, bool)> {
        self.served
            .manifest_index
            .get(&(build_id.to_string(), id.to_string()))
            .map(|e| {
                (
                    e.tag.clone(),
                    e.field.clone(),
                    e.build_id.clone(),
                    e.archive.is_some(),
                )
            })
    }

    /// Every manifest id the served `getBuild` bodies declare, deduplicated:
    /// an id both builds declare is still one id in this list.
    pub fn declared_manifest_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .served
            .manifest_index
            .keys()
            .map(|(_, id)| id.clone())
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        for h in &self.handles {
            h.abort();
        }
    }
}

/// `Served::load` needs the manifest and chunk origins, which only exist after
/// the listeners bind — hence the split from `Bridge::start`.
impl Served {
    fn load(bundle: Bundle, manifest_origin: &str, chunk_origin: &str) -> Self {
        let mut builds = HashMap::new();
        let mut manifest_index: HashMap<(String, String), ManifestEntry> = HashMap::new();

        // The rewrite loop, over every tag the bundle recorded.
        for tag in [&bundle.old_tag, &bundle.new_tag] {
            let recorded = bundle.recorded_build_body(tag);
            let mut body: Value = serde_json::from_slice(&recorded)
                .unwrap_or_else(|e| panic!("parse api/getBuild.{tag}.json: {e}"));
            let build_id = body["data"]["build_id"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let manifests = body["data"]["manifests"]
                .as_array_mut()
                .unwrap_or_else(|| panic!("api/getBuild.{tag}.json declares no manifests"));

            // The same loop does both jobs the `docs/girpr/artifact-bridge.md`,
            // How a manifest id resolves to a file section asks for: rewrite the
            // prefix, and index the id under the build that declared it. Two
            // builds may declare the same id, so the key is (build_id, id) —
            // keying by id alone would lose the earlier build's declaration.
            let mut declared: Vec<(String, String)> = Vec::with_capacity(manifests.len());
            for m in manifests.iter_mut() {
                // ONLY these two fields change, and only their scheme and
                // authority. `manifest.checksum` and `manifest.id` are
                // load-bearing and must come through byte-identical — the
                // checksum is MD5 of the *decompressed* manifest and
                // `sophon::fetch_manifest` verifies it before parsing.
                for (field, origin) in [
                    ("manifest_download", manifest_origin),
                    ("chunk_download", chunk_origin),
                ] {
                    let recorded_prefix = m[field]["url_prefix"]
                        .as_str()
                        .unwrap_or_else(|| panic!("{field}.url_prefix in api/getBuild.{tag}.json"));
                    let rewritten = swap_authority(recorded_prefix, origin)
                        .unwrap_or_else(|e| panic!("rewrite {field} url_prefix: {e}"));
                    m[field]["url_prefix"] = Value::String(rewritten);
                }
                declared.push((
                    m["manifest"]["id"]
                        .as_str()
                        .expect("manifest.id")
                        .to_string(),
                    m["matching_field"]
                        .as_str()
                        .expect("matching_field")
                        .to_string(),
                ));
            }

            for (id, field) in declared {
                manifest_index.insert(
                    (build_id.clone(), id.clone()),
                    ManifestEntry {
                        id,
                        // One `getBuild` body declares five manifest entries
                        // and the bundle stores the two the capture kept
                        // (`game` and `en-us`), so `archive` is `None` for
                        // three of the five. That is the `404` a widened
                        // `--audio` hits (`docs/girpr/artifact-bridge.md`, Which manifests to serve).
                        archive: bundle.manifest_archive(tag, &field),
                        field,
                        tag: tag.to_string(),
                        build_id: build_id.clone(),
                    },
                );
            }
            builds.insert(
                tag.to_string(),
                serde_json::to_vec(&body).expect("serialize"),
            );
        }

        let shapes = bundle
            .root
            .join("api")
            .join("error_shapes.json")
            .is_file()
            .then(|| {
                let v = read_json(&bundle.root.join("api").join("error_shapes.json"));
                v["shapes"]
                    .as_array()
                    .expect("error_shapes.json shapes[]")
                    .iter()
                    .map(|s| {
                        (
                            s["id"].as_str().expect("shape id").to_string(),
                            Shape {
                                status: s["status"].as_u64().expect("shape status") as u16,
                                content_type: s["content_type"]
                                    .as_str()
                                    .expect("shape content_type")
                                    .to_string(),
                                body: s["body"].as_str().expect("shape body").to_string(),
                            },
                        )
                    })
                    .collect()
            });

        Self {
            shapes_synthesized: shapes.is_none(),
            shapes,
            builds,
            manifest_index,
            bundle,
            log: Mutex::new(Vec::new()),
        }
    }

    fn record(&self, hit: Hit) {
        self.log.lock().expect("request log").push(hit);
    }

    /// The `getBuild` body for a tag, or the recorded `-202` for one the
    /// bundle does not carry.
    ///
    /// A tagless request serves `versions.new.tag`. Getting this wrong is the
    /// worst failure mode in `docs/girpr/artifact-bridge.md`
    /// (`getBuild`, and what happens when it is wrong), because it is **green**: the run
    /// falls back to an empty reuse map, downloads everything, and still exits
    /// `0`. That is why the driver asserts both the byte figure and
    /// `local_manifest` (`docs/girpr/artifact-bridge.md`, The assertions).
    fn build_response(&self, tag: Option<&str>) -> Response {
        let tag = tag.unwrap_or(&self.bundle.new_tag);
        let Some(body) = self.builds.get(tag) else {
            return self.error_shape("getbuild_unknown_tag", "");
        };
        Response::ok_json(body.clone())
    }

    fn manifest_response(&self, path: &str) -> Response {
        let Some((build_id, id)) = last_two(path) else {
            return self.error_shape("blob_missing", path);
        };
        match self.manifest_index.get(&(build_id, id.clone())) {
            Some(e) => match &e.archive {
                Some(archive) => Response::octet_stream(manifest_bytes(archive)),
                // Declared by the build, absent from the bundle.
                None => self.error_shape("blob_missing", path),
            },
            None => {
                // `docs/girpr/artifact-bridge.md`, Change the scheme and authority; keep the path: the id is declared by some build, but not by
                // *this* one. The same id under the other build's prefix is a
                // 404 in production — never that other build's bytes. An id
                // no build declared is simply missing.
                let declared_elsewhere = self
                    .manifest_index
                    .keys()
                    .any(|(_, declared)| declared == &id);
                self.error_shape(
                    if declared_elsewhere {
                        "blob_wrong_build"
                    } else {
                        "blob_missing"
                    },
                    path,
                )
            }
        }
    }

    fn chunk_response(&self, path: &str) -> Response {
        let Some((build_id, id)) = last_two(path) else {
            return self.error_shape("chunk_missing", path);
        };
        // Every chunk download goes to the latest build's prefix
        // (`repair::manifest::fetch_latest`), so any other build id is wrong by
        // construction — and a shim that crossed the two blob prefixes would
        // produce exactly that.
        if build_id != self.bundle.new_build {
            return self.error_shape("blob_wrong_build", path);
        }
        match self.bundle.chunk_blob(&id) {
            Some(blob) => Response::chunk(std::fs::read(blob).expect("read chunk blob")),
            None => self.error_shape("chunk_missing", path),
        }
    }

    /// Replay a recorded failure shape, synthesizing only the fields
    /// the `docs/girpr/artifact-bridge.md`, Not-found is replayed, not chosen
    /// section marks volatile: `RequestId` and `Key` (and the body
    /// length that follows from `Key`); `HostId` is recorded empty and left
    /// as recorded. `girpr` calls
    /// `.error_for_status()` and never reads the body, so **status and
    /// content-type are the contract** and the body is fidelity, for a human
    /// reading this server's log.
    ///
    /// With no `api/error_shapes.json` the measured live shape is used
    /// instead, and [`Bridge::shapes_synthesized`] says so, so the bridge can
    /// report that those assertions were skipped for lack of evidence rather
    /// than inventing a status it has no record of.
    fn error_shape(&self, id: &str, path: &str) -> Response {
        let key = path.trim_start_matches('/');
        let Some(shape) = self.shapes.as_ref().and_then(|s| s.get(id)) else {
            return Response {
                status: 404,
                content_type: "application/xml".to_string(),
                body: Arc::new(no_such_key_body(key)),
            };
        };
        let request_id = synthetic_request_id(key);
        let mut body = shape.body.clone();
        for (tag, value) in [("Key", key), ("RequestId", request_id.as_str())] {
            body = replace_element(&body, tag, value);
        }
        Response {
            status: shape.status,
            content_type: shape.content_type.clone(),
            body: Arc::new(body.into_bytes()),
        }
    }
}

/// Replace `<tag>…</tag>`'s contents. The recorded bodies are single-line XML
/// and single-line JSON, so a textual replace of the element's span is enough
/// and avoids pulling in an XML parser for four static bodies.
fn replace_element(body: &str, tag: &str, value: &str) -> String {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    match (body.find(&open), body.find(&close)) {
        (Some(a), Some(b)) if b > a + open.len() => {
            let mut out = String::with_capacity(body.len() + value.len());
            out.push_str(&body[..a + open.len()]);
            out.push_str(value);
            out.push_str(&body[b..]);
            out
        }
        // `HostId` is recorded empty, and `<HostId></HostId>` is the shape.
        _ => body.to_string(),
    }
}

/// The AliyunOSS `NoSuchKey` body, used only when the bundle has no recorded
/// shape to replay. It was measured in `docs/gircap/spec.md`,
/// The route families disagree about failure; nothing here is invented.
fn no_such_key_body(key: &str) -> Vec<u8> {
    let mut b = String::new();
    b.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error>\n  <Code>NoSuchKey</Code>\n");
    b.push_str("  <Message>The specified key does not exist.</Message>\n");
    b.push_str(&format!(
        "  <RequestId>{}</RequestId>\n",
        synthetic_request_id(key)
    ));
    b.push_str("  <HostId></HostId>\n");
    b.push_str(&format!("  <Key>{}</Key>\n", xml_escape(key)));
    b.push_str("  <EC>0026-00000001</EC>\n  <RecommendDoc></RecommendDoc>\n</Error>\n");
    b.into_bytes()
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// A `RequestId` shaped like the recorded one and derived from the key, so a
/// given request replays identically on every run.
///
/// The length matters as much as the alphabet: the recorded ids are 24
/// characters (`6AD16DF4…`), and the `docs/girpr/artifact-bridge.md`,
/// Not-found is replayed, not chosen section says the *body length* is
/// volatile only "as follows from `Key`". A longer synthetic id would make the
/// replayed body's length differ for a second, undocumented reason — and the
/// length is one of the two things the not-found assertions compare.
fn synthetic_request_id(key: &str) -> String {
    crate::md5hex(key.as_bytes())
        .to_uppercase()
        .chars()
        .take(24)
        .collect()
}

/// Replace a prefix's **scheme and authority**, keeping the path.
///
/// Replacing the whole prefix with one origin would collapse the manifest and
/// chunk namespaces into a single root and stop them being distinguishable;
/// keeping the path is what lets a blob route be "take the last two segments
/// and ignore the rest", exactly as production's is (`docs/girpr/artifact-bridge.md`, Change the scheme and authority; keep the path).
fn swap_authority(prefix: &str, origin: &str) -> Result<String, String> {
    let Some((_scheme, rest)) = prefix.split_once("://") else {
        return Err(format!("{prefix:?} has no scheme://authority"));
    };
    let path = match rest.find('/') {
        Some(i) => &rest[i..],
        None => "",
    };
    Ok(format!("{origin}{path}"))
}

/// The last two path segments: `([build_id], [id])`.
///
/// Every blob route is `<prefix>/<build_id>/<id>` and the route is
/// indistinguishable from production's, which is the point: the bridge still
/// proves `girpr` builds URLs from `url_prefix` + `id` alone.
fn last_two(path: &str) -> Option<(String, String)> {
    let mut it = path
        .trim_start_matches('/')
        .split('/')
        .rev()
        .filter(|s| !s.is_empty());
    let id = it.next()?.to_string();
    let build_id = it.next()?.to_string();
    Some((build_id, id))
}

// ---------------------------------------------------------------------------
// served-manifest bytes cache (`docs/girpr/artifact-bridge.md`, Cache served manifest bytes)
// ---------------------------------------------------------------------------

/// Manifest archives are immutable per bundle, and the manifests a run
/// fetches — `game` and `en-us` for the latest build and for the local
/// build — are ~19 MiB of the ~97.7 MiB bundle. The `manifests/`
/// **directory** is ~41 MiB, but the rest of it is the `.manifest.json.gz`
/// copies and the `.meta.json` / `.paths.tsv` sidecars, which the server
/// never serves: the cache holds the archives and nothing else. Re-reading
/// them across the suite's `girpr` runs — the capture cases, each a
/// `--print-plan` pre-pass and a real run — is pure cost.
///
/// There are two cache layers:
///
/// 1. `MANIFEST_CACHE` is a process-global `OnceLock`, outside the listeners
///    and shared by every bridge in one binary. It turns the four reads a run
///    asks for into one read per archive per process. Its lock is only held to
///    look up or insert an `Arc`, never across the disk read, so concurrent
///    first requests do not serialize their IO.
/// 2. The **shared on-disk cache** reaches across processes, which the
///    `OnceLock` cannot: `cargo nextest` runs each case in its own process, so
///    each one used to read the archives again. A miss publishes the bytes
///    once under an exclusive file lock, keyed by the archive's identity (its
///    path and a digest of its bytes — not by a test name and never by a
///    capture id), and any later process reads that published copy instead of
///    the bundle's. Path, size and modification time are not enough: a
///    bundle replaced at the same path with same-size bytes inside the
///    filesystem's mtime granularity would reuse the previous bundle's
///    published bytes, which are self-consistent and so invisible to the
///    run. The digest is taken over the bytes this process just read — the
///    read the in-process layer was going to pay anyway — and the published
///    copy is served only when its own digest matches, so a corrupted
///    published file is republished rather than served. The key is
///    content-derived, so two bundles can never share an entry, and the
///    bytes are a function of the bundle alone: no mutable state leaks
///    between captures, so per-capture isolation (`docs/girpr/artifact-bridge.md`, Isolation is per capture, against a shared bridge) is
///    unchanged. Publishing a new entry sweeps the superseded ones (see
///    [`sweep_published_manifests`]), so the cache holds the current
///    revision of each archive instead of one entry per revision ever
///    published.
///
/// The published files live under the Cargo target tree's ignored `tmp/`
/// directory, next to the test binaries that use them — never in the bundle,
/// which the bridge opens read-only and which must still pass `gircap verify`.
/// A lock file is only a handle to lock; its bytes are never read or written,
/// and it is never removed — one empty file per key ever published is the
/// litter that keeps every holder on the one inode reachable by pathname.
/// The publish is a write-to-temp-then-rename, so a process killed mid-write
/// leaves no truncated entry that a later process could mistake for complete.
static MANIFEST_CACHE: OnceLock<RwLock<HashMap<PathBuf, Arc<Vec<u8>>>>> = OnceLock::new();

/// Archives below this size are read directly. The replay server's own tests
/// use a synthetic mini-bundle whose archives are a handful of bytes; giving
/// those a lock and an on-disk entry would only litter the target tree. Every
/// real capture archive is over a megabyte.
const SHARED_CACHE_MIN_BYTES: u64 = 1024 * 1024;

/// The one directory published manifest bytes live in: `<target>/tmp/…` for a
/// Cargo-launched test binary. Cargo exposes `CARGO_TARGET_TMPDIR` only to the
/// test target, not to a library dependency, so walk up from this binary to
/// the `target` directory and fall back to the workspace's own ignored target
/// tree when a custom target dir has no such component.
fn shared_cache_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("CARGO_TARGET_TMPDIR")
        && !dir.is_empty()
    {
        return PathBuf::from(dir).join("girpr-artifact-manifests");
    }
    let exe = std::env::current_exe().expect("current test executable");
    let mut dir = exe.parent().expect("executable parent").to_path_buf();
    loop {
        if dir.file_name() == Some(std::ffi::OsStr::new("target")) {
            return dir.join("tmp").join("girpr-artifact-manifests");
        }
        if !dir.pop() {
            return Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("..")
                .join("target")
                .join("tmp")
                .join("girpr-artifact-manifests");
        }
    }
}

/// A stable, content-derived key for one archive. The path identifies which
/// bundle field this is, and the digest of the archive's bytes invalidates
/// the entry if the bundle is replaced at the same path — including a
/// same-size replacement inside the filesystem's mtime granularity, which
/// size and mtime cannot tell apart. A small format tag lets a future
/// layout change start from an empty cache rather than read a stale entry.
fn content_key(path: &Path, size: u64, digest: &str) -> String {
    let mut key = fnv::FnvHasher::default();
    key.write(b"girpr-manifest-v2\x00");
    for component in path.components() {
        key.write(component.as_os_str().to_string_lossy().as_bytes());
        key.write(&[0]);
    }
    key.write(&size.to_le_bytes());
    key.write(digest.as_bytes());
    format!("{:016x}", key.finish())
}

fn manifest_bytes(path: &Path) -> Arc<Vec<u8>> {
    let cache = MANIFEST_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    // A read lock is enough for a hit, and readers do not block one another.
    if let Some(bytes) = cache.read().expect("manifest cache").get(path) {
        return bytes.clone();
    }
    // A miss: read with no process-global lock held, so concurrent first
    // requests do not serialize their disk IO.
    let bytes = Arc::new(read_shared_manifest(path));
    // Insert only if another thread has not already done so, and return
    // whichever `Arc` is in the map now.
    cache
        .write()
        .expect("manifest cache")
        .entry(path.to_path_buf())
        .or_insert(bytes)
        .clone()
}

/// Read an archive's bytes, publishing them for other processes when the
/// archive is big enough to be worth sharing.
fn read_shared_manifest(path: &Path) -> Vec<u8> {
    let meta = std::fs::metadata(path).expect("stat manifest archive");
    if meta.len() < SHARED_CACHE_MIN_BYTES {
        return std::fs::read(path).expect("read manifest archive");
    }
    // One read serves both purposes: the digest that keys the shared entry
    // and, on a miss, the bytes published under it.
    let source = std::fs::read(path).expect("read manifest archive");
    shared_manifest_bytes(path, &source, &shared_cache_dir())
}

/// The bytes to serve for one archive whose contents this process has read:
/// the published copy when it already carries exactly these bytes, the
/// source bytes published under the archive's key otherwise.
///
/// The caller holds no lock; this takes the per-key exclusive lock, so a
/// reader either sees the whole published copy or none of it. The published
/// copy is trusted only when its length **and** digest match the source —
/// length alone would serve a same-length corruption as a valid archive.
fn shared_manifest_bytes(path: &Path, source: &[u8], cache_dir: &Path) -> Vec<u8> {
    std::fs::create_dir_all(cache_dir).expect("create shared manifest cache");
    let digest = crate::md5hex(source);
    let key = content_key(path, source.len() as u64, &digest);
    let published = cache_dir.join(&key);
    let lock_path = cache_dir.join(format!("{key}.lock"));
    let guard = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap_or_else(|e| panic!("open {}: {e}", lock_path.display()));
    guard
        .lock_exclusive()
        .unwrap_or_else(|e| panic!("lock {}: {e}", lock_path.display()));

    let result = match std::fs::read(&published) {
        Ok(bytes) if bytes.len() == source.len() && crate::md5hex(&bytes) == digest => bytes,
        _ => {
            let bytes = publish_manifest(&published, source);
            // A publish is where a superseded entry was created — the
            // previous revision of some archive — so it is also where the
            // cache is reclaimed (see `sweep_published_manifests`).
            sweep_published_manifests(cache_dir, &key);
            bytes
        }
    };
    guard
        .unlock()
        .unwrap_or_else(|e| panic!("unlock {}: {e}", lock_path.display()));
    result
}

/// How many published entries the sweep keeps in total, the just-published
/// one included. A bundle publishes four archives (two fields, two builds),
/// so keeping the newest few entries keeps a whole current bundle cached
/// without letting superseded revisions accumulate one entry per revision
/// forever — and without the thrash of deleting the sibling archives a
/// bundle published moments earlier.
const PUBLISHED_MANIFESTS_KEPT: usize = 8;

/// Reclaim superseded published manifests in `cache_dir`, keeping
/// `keep_key`, the newest [`PUBLISHED_MANIFESTS_KEPT`] entries in total,
/// and every entry another process is using.
///
/// Each entry is consulted and removed only under its own per-key lock,
/// taken without blocking: the lock is held exclusively by whoever is
/// publishing or checking that entry, so a successful try-lock proves no
/// process is mid-read or mid-publish on it. A process blocked on that
/// lock when its entry is swept is not harmed — it acquires the lock,
/// rechecks the published copy under it, finds it gone, and republishes
/// from the source bytes it already read. Staging files of a swept key
/// (a killed publisher's leftovers) go with it; files that are not cache
/// entries are never touched.
///
/// Lock files are never removed. Unlinking one strands a holder that
/// opened it but has not locked yet on an unlinked inode: it then takes
/// its lock unopposed while the next opener creates a fresh inode at the
/// pathname and takes that one, and two publishers for one key collide
/// on the publish rename. Keeping every lock file costs one empty file
/// per key ever published, which is the litter that keeps the pathname
/// lock the only lock there is. Only entries carrying bytes count
/// against the kept total, so the permanent lock files of reclaimed
/// entries do not spend kept slots; a key with a lock but no entry has
/// nothing to reclaim but its staging files, taken under its lock
/// whenever it is free — a live publisher holds the lock while its
/// staging exists, so this cannot take a staging file mid-publish.
///
/// Entries are ranked whether or not their lock file is present: an
/// entry whose lock file was removed outside the cache, or left behind
/// by a publisher that held an unlinked lock, has no holder reachable by
/// pathname, and reclaiming it is still safe — anyone serving from it
/// either already copied its bytes under a lock or rechecks and
/// republishes from the source it read, as above. The entry's own
/// modification time ranks it until a lock file exists again; entries
/// with a lock file keep ranking by the lock, as before.
fn sweep_published_manifests(cache_dir: &Path, keep_key: &str) {
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return;
    };
    let mut names: Vec<String> = Vec::new();
    let mut by_key: BTreeMap<String, Option<std::time::SystemTime>> = BTreeMap::new();
    let mut carrying_bytes: std::collections::BTreeSet<String> = Default::default();
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let modified = entry.metadata().ok().and_then(|m| m.modified().ok());
        if let Some(key) = name.strip_suffix(".lock") {
            by_key.insert(key.to_string(), modified);
        } else if !name.contains(".tmp.") {
            by_key.entry(name.clone()).or_insert(modified);
            carrying_bytes.insert(name.clone());
        }
        names.push(name);
    }
    let mut ranked: Vec<(String, Option<std::time::SystemTime>)> = by_key.into_iter().collect();
    // Newest first, name as the deterministic tie-break; the current entry
    // is kept outright and does not consume a kept slot, and neither do
    // lock-only keys, which carry no bytes to bound.
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    let mut kept_others = 0usize;
    let mut eligible: Vec<String> = Vec::new();
    for (key, _) in &ranked {
        if key == keep_key {
            continue;
        }
        if carrying_bytes.contains(key) && kept_others < PUBLISHED_MANIFESTS_KEPT - 1 {
            kept_others += 1;
            continue;
        }
        eligible.push(key.clone());
    }
    for key in &eligible {
        let lock_path = cache_dir.join(format!("{key}.lock"));
        // `create` so a lockless entry can be locked at all; for an entry
        // that already has a lock file this opens the existing one. The
        // lock file itself is left in place (see above).
        let Ok(guard) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
        else {
            continue;
        };
        if guard.try_lock_exclusive().is_err() {
            continue;
        }
        let _ = std::fs::remove_file(cache_dir.join(key));
        let staging_prefix = format!("{key}.tmp.");
        for name in &names {
            if name.starts_with(&staging_prefix) {
                let _ = std::fs::remove_file(cache_dir.join(name));
            }
        }
        let _ = guard.unlock();
    }
}

/// Publish `bytes` by rename while the caller holds the key's lock. The
/// rename is atomic: a reader sees either no file or the complete one,
/// never a half-written archive.
fn publish_manifest(published: &Path, bytes: &[u8]) -> Vec<u8> {
    let staging = published.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&staging, bytes).unwrap_or_else(|e| panic!("stage {}: {e}", staging.display()));
    std::fs::rename(&staging, published)
        .unwrap_or_else(|e| panic!("publish {}: {e}", published.display()));
    bytes.to_vec()
}

// ---------------------------------------------------------------------------
// the HTTP layer
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Route {
    Hyp,
    Build,
    Manifest,
    Chunk,
}

/// The synthetic answer for `getPatchBuild`. Captures contain no patch-build
/// body, so none is invented *from* them: an empty wrapper is the deliberate,
/// documented decision that keeps the artifact contracts byte-stable. The
/// product's sweep sees no delete tags and only the legacy deprecated list.
const EMPTY_PATCH_BUILD: &str =
    r#"{"retcode":0,"message":"OK","data":{"build_id":"","patch_id":"","tag":"","manifests":[]}}"#;

struct Response {
    status: u16,
    content_type: String,
    /// `Arc` so a manifest served from the shared cache is not memcpy'd on
    /// every request (`docs/girpr/artifact-bridge.md`, Cache served manifest bytes).
    body: Arc<Vec<u8>>,
}

impl Response {
    fn ok_json(body: Vec<u8>) -> Self {
        Self {
            status: 200,
            content_type: "application/json".to_string(),
            body: Arc::new(body),
        }
    }
    fn octet_stream(body: Arc<Vec<u8>>) -> Self {
        Self {
            status: 200,
            content_type: "application/octet-stream".to_string(),
            body,
        }
    }
    fn chunk(bytes: Vec<u8>) -> Self {
        Self::octet_stream(Arc::new(bytes))
    }
    fn text(status: u16, body: Vec<u8>) -> Self {
        Self {
            status,
            content_type: "text/plain".to_string(),
            body: Arc::new(body),
        }
    }
}

async fn accept_loop(listener: tokio::net::TcpListener, route: Route, served: Arc<Served>) {
    loop {
        let Ok((socket, _)) = listener.accept().await else {
            continue;
        };
        let served = served.clone();
        tokio::spawn(async move { serve_one(socket, route, served).await });
    }
}

async fn serve_one(mut socket: tokio::net::TcpStream, route: Route, served: Arc<Served>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut buf = vec![0u8; 65536];
    let mut got = 0usize;
    // GET has no body, so the header terminator is the whole request.
    loop {
        match socket.read(&mut buf[got..]).await {
            Ok(0) => break,
            Ok(n) => {
                got += n;
                if buf[..got].windows(4).any(|w| w == b"\r\n\r\n") || got >= buf.len() {
                    break;
                }
            }
            Err(_) => return,
        }
    }
    let head = String::from_utf8_lossy(&buf[..got]).to_string();
    let target = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .unwrap_or("/")
        .to_string();
    let path = target.split('?').next().unwrap_or("/").to_string();

    let response = match route {
        Route::Hyp => hyp_response(&served, &path),
        Route::Build => {
            // The product POSTs `getPatchBuild` to the Sophon origin during
            // the plan phase. Route it before `getBuild`, or a getBuild body
            // is misparsed as a patch build (or a 404 is retried). The answer
            // is the documented empty wrapper, and the hit goes into the same
            // request log as any other API call.
            if path.ends_with("/getPatchBuild") {
                served.record(Hit {
                    kind: HitKind::Api,
                    id: "getPatchBuild".to_string(),
                    build: None,
                });
                Response::ok_json(EMPTY_PATCH_BUILD.as_bytes().to_vec())
            } else {
                let query = target.split_once('?').map_or("", |(_, q)| q);
                let tag = girpr_request_url::decoded_query_value(query, "tag");
                served.record(Hit {
                    kind: HitKind::Build,
                    id: tag.clone().unwrap_or_else(|| "latest".to_string()),
                    build: None,
                });
                served.build_response(tag.as_deref())
            }
        }
        Route::Manifest => {
            if let Some((build_id, id)) = last_two(&path) {
                served.record(Hit {
                    kind: HitKind::Manifest,
                    id,
                    build: Some(build_id),
                });
            }
            served.manifest_response(&path)
        }
        Route::Chunk => {
            if let Some((build_id, id)) = last_two(&path) {
                served.record(Hit {
                    kind: HitKind::Chunk,
                    id,
                    build: Some(build_id),
                });
            }
            served.chunk_response(&path)
        }
    };

    let reason = match response.status {
        200 => "OK",
        404 => "Not Found",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        response.status,
        reason,
        response.content_type,
        response.body.len()
    );
    let _ = socket.write_all(head.as_bytes()).await;
    let _ = socket.write_all(&response.body).await;
    let _ = socket.flush().await;
    let _ = socket.shutdown().await;
}

/// The three HYP calls, served verbatim: nothing in them carries a
/// `url_prefix`, so there is nothing to rewrite.
fn hyp_response(served: &Served, path: &str) -> Response {
    let name = path
        .trim_start_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("");
    let body = match name {
        "getGameConfigs" => served.bundle.api_body("getGameConfigs.json"),
        "getGameBranches" => served.bundle.api_body("getGameBranches.json"),
        "getGameDeprecatedFileConfigs" => {
            served.bundle.api_body("getGameDeprecatedFileConfigs.json")
        }
        _ => {
            served.record(Hit {
                kind: HitKind::Api,
                id: name.to_string(),
                build: None,
            });
            return Response::text(404, b"unknown hyp api".to_vec());
        }
    };
    served.record(Hit {
        kind: HitKind::Api,
        id: name.to_string(),
        build: None,
    });
    Response::ok_json(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use girpr_tempdir::TempDir;

    /// The entry a source archive publishes to, for assertions on what the
    /// shared cache holds.
    fn published_path(cache_dir: &Path, source_path: &Path, source: &[u8]) -> PathBuf {
        let digest = crate::md5hex(source);
        cache_dir.join(content_key(source_path, source.len() as u64, &digest))
    }

    /// A bundle replaced at the same path with same-size bytes — the shape
    /// size and mtime cannot tell from the original, however the writes
    /// are timed — serves the replacement's bytes, not the published copy
    /// of the bundle it replaced.
    #[test]
    fn a_same_size_replacement_at_the_same_path_serves_its_own_bytes() {
        let scratch = TempDir::new("girpr_artifact_manifests", "replaced");
        let cache_dir = scratch.join("cache");
        let source_path = scratch.join("bundle/manifests/7.1.0/game.manifest.zst");
        std::fs::create_dir_all(source_path.parent().expect("a parent"))
            .expect("create the bundle tree");

        let size = SHARED_CACHE_MIN_BYTES as usize + 11;
        let first = vec![b'a'; size];
        let served = shared_manifest_bytes(&source_path, &first, &cache_dir);
        assert_eq!(served, first);
        let first_published = published_path(&cache_dir, &source_path, &first);
        assert_eq!(
            std::fs::read(&first_published).expect("the first publish"),
            first,
            "the first bundle's bytes are published under its key"
        );

        // Same path, same size, one byte different well inside the archive:
        // nothing a path/size/mtime key can see changed except the bytes.
        let mut second = first.clone();
        second[size / 2] = b'b';
        std::fs::write(&source_path, &second).expect("replace the archive in place");
        let served = shared_manifest_bytes(&source_path, &second, &cache_dir);
        assert_eq!(
            served, second,
            "a same-size replacement must not be served the previous bundle's \
             published bytes"
        );
        let second_published = published_path(&cache_dir, &source_path, &second);
        assert_ne!(second_published, first_published);
        assert_eq!(
            std::fs::read(&second_published).expect("the second publish"),
            second
        );
    }

    /// A published copy corrupted at the same length is republished from
    /// the source instead of served: the check on a hit is the digest of
    /// the published bytes against the digest of the source, not length.
    #[test]
    fn a_same_length_corruption_of_the_published_copy_is_republished() {
        let scratch = TempDir::new("girpr_artifact_manifests", "corrupted");
        let cache_dir = scratch.join("cache");
        let source_path = scratch.join("bundle/manifests/7.1.0/game.manifest.zst");

        let source = vec![b'c'; SHARED_CACHE_MIN_BYTES as usize + 5];
        assert_eq!(
            shared_manifest_bytes(&source_path, &source, &cache_dir),
            source
        );
        let published = published_path(&cache_dir, &source_path, &source);

        let mut corrupted = source.clone();
        corrupted[0] = b'x';
        std::fs::write(&published, &corrupted).expect("corrupt the published copy");

        assert_eq!(
            shared_manifest_bytes(&source_path, &source, &cache_dir),
            source,
            "a same-length corruption must not be served"
        );
        assert_eq!(
            std::fs::read(&published).expect("the republished copy"),
            source,
            "and the published copy is repaired from the source"
        );
    }

    /// Publishing revision after revision at the same path bounds the
    /// cache at the newest few entries: the oldest superseded entry is
    /// reclaimed, the current one is present, and exactly the kept number
    /// of entries remains — a whole bundle's worth of sibling archives
    /// included, not thrashed away by each publish. Lock files are never
    /// reclaimed, so one remains per revision ever published.
    #[test]
    fn publishing_revisions_bounds_the_cache_at_the_newest_entries() {
        let scratch = TempDir::new("girpr_artifact_manifests", "reclaimed");
        let cache_dir = scratch.join("cache");
        let source_path = scratch.join("bundle/manifests/7.1.0/game.manifest.zst");

        let size = SHARED_CACHE_MIN_BYTES as usize + 3;
        let mut first_published = None;
        let mut last_published = None;
        for revision in 0..PUBLISHED_MANIFESTS_KEPT + 2 {
            let mut bytes = vec![b'a'; size];
            bytes[0] = b'a' + u8::try_from(revision).expect("a revision index");
            assert_eq!(
                shared_manifest_bytes(&source_path, &bytes, &cache_dir),
                bytes
            );
            let published = published_path(&cache_dir, &source_path, &bytes);
            if first_published.is_none() {
                first_published = Some(published.clone());
            }
            last_published = Some(published);
        }
        let first_published = first_published.expect("a first revision");
        let last_published = last_published.expect("a last revision");
        assert!(
            !first_published.exists(),
            "the oldest superseded entry is reclaimed"
        );
        assert!(
            cache_dir
                .join(format!(
                    "{}.lock",
                    first_published
                        .file_name()
                        .expect("a file name")
                        .to_string_lossy()
                ))
                .is_file(),
            "its lock file stays: unlinking it would strand a holder that \
             opened it but has not locked yet on an unlinked inode"
        );
        assert!(last_published.is_file(), "the current entry is present");

        let remaining: Vec<String> = std::fs::read_dir(&cache_dir)
            .expect("the cache dir")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        let entries = remaining
            .iter()
            .filter(|name| !name.ends_with(".lock"))
            .count();
        let locks = remaining
            .iter()
            .filter(|name| name.ends_with(".lock"))
            .count();
        assert_eq!(
            entries, PUBLISHED_MANIFESTS_KEPT,
            "exactly the kept entries remain: {remaining:?}"
        );
        assert_eq!(
            locks,
            PUBLISHED_MANIFESTS_KEPT + 2,
            "one lock file per revision ever published remains: {remaining:?}"
        );
    }

    /// The sweep itself: an entry another process is publishing or
    /// checking — its lock held — survives even past the kept count, an
    /// unlocked entry beyond it and its staging leftovers are reclaimed,
    /// lock files never are, and a file that is not a cache entry is
    /// never touched.
    #[test]
    fn the_sweep_keeps_held_entries_and_reclaims_the_rest() {
        let scratch = TempDir::new("girpr_artifact_manifests", "sweep");
        let cache_dir = scratch.join("cache");
        std::fs::create_dir_all(&cache_dir).expect("create the cache dir");

        let write_entry = |key: &str, bytes: &[u8]| {
            std::fs::write(cache_dir.join(key), bytes).expect("published bytes");
            std::fs::write(cache_dir.join(format!("{key}.lock")), b"").expect("lock file");
        };
        // Creation order is oldest-to-newest, and the names sort the same
        // way, so the ranking is independent of mtime granularity. The
        // held entry is the oldest; two unlocked entries sit between it
        // and the kept newest few.
        //
        // The very first entry has no lock file at all — the shape left
        // when a lock file was removed from under a holder — and must
        // still be ranked and reclaimed, staging leftover included.
        let lockless = "0-locklessrevision1";
        std::fs::write(cache_dir.join(lockless), b"lockless").expect("published bytes");
        std::fs::write(cache_dir.join(format!("{lockless}.tmp.999")), b"partial")
            .expect("staging leftover");
        write_entry("a-heldrevision001", b"held");
        for key in [
            "b-stalerevision01",
            "c-stalerevision01",
            "d-keptrevision001",
            "e-keptrevision001",
            "f-keptrevision001",
            "g-keptrevision001",
            "h-keptrevision001",
            "i-keptrevision001",
            "j-keptrevision001",
        ] {
            write_entry(key, b"entry");
        }
        write_entry("keepcurrent00001", b"current");
        std::fs::write(cache_dir.join("b-stalerevision01.tmp.999"), b"partial")
            .expect("staging leftover");
        // A lock-only key: its entry was reclaimed by an earlier sweep, so
        // only the permanent lock file and a killed publisher's staging
        // leftover remain. The staging file is reclaimed under the lock
        // without the key spending a kept slot.
        std::fs::write(cache_dir.join("z-lockonlyrevision1.lock"), b"").expect("lock file");
        std::fs::write(cache_dir.join("z-lockonlyrevision1.tmp.999"), b"partial")
            .expect("staging leftover");
        std::fs::write(cache_dir.join("notes.txt"), b"not a cache entry")
            .expect("an unrelated file");

        let held = std::fs::File::open(cache_dir.join("a-heldrevision001.lock"))
            .expect("open the held lock");
        held.lock_exclusive().expect("hold the entry's lock");

        sweep_published_manifests(&cache_dir, "keepcurrent00001");

        assert!(
            cache_dir.join("keepcurrent00001").is_file(),
            "the kept entry"
        );
        assert!(
            cache_dir.join("a-heldrevision001").is_file(),
            "an entry in use by another process survives past the kept count"
        );
        assert!(
            cache_dir.join("j-keptrevision001").is_file(),
            "the newest entries survive"
        );
        for reclaimed in ["b-stalerevision01", "c-stalerevision01"] {
            assert!(
                !cache_dir.join(reclaimed).exists(),
                "{reclaimed} is reclaimed"
            );
            assert!(
                cache_dir.join(format!("{reclaimed}.lock")).exists(),
                "its lock file stays: unlinking it would strand a holder that \
                 opened it but has not locked yet on an unlinked inode"
            );
        }
        assert!(
            !cache_dir.join("b-stalerevision01.tmp.999").exists(),
            "and its staging leftover"
        );
        assert!(
            !cache_dir.join(lockless).exists(),
            "a lockless entry is ranked and reclaimed like any other"
        );
        assert!(
            cache_dir.join(format!("{lockless}.lock")).exists(),
            "the lock file the sweep created to reclaim it stays"
        );
        assert!(
            !cache_dir.join(format!("{lockless}.tmp.999")).exists(),
            "and its staging leftover goes with it"
        );
        assert!(
            !cache_dir.join("z-lockonlyrevision1.tmp.999").exists(),
            "a lock-only key's staging leftover is reclaimed under its lock"
        );
        assert!(
            cache_dir.join("z-lockonlyrevision1.lock").exists(),
            "and its lock file stays"
        );
        assert!(
            cache_dir.join("notes.txt").is_file(),
            "a file that is not a cache entry is untouched"
        );
        drop(held);
    }

    /// The holder that has opened its lock file but not yet locked it when a
    /// sweep reclaims its entry: the lock it then takes must still be the
    /// lock the next opener finds by pathname, or two publishers for one key
    /// each believe they hold it exclusively and collide on the publish
    /// rename. The sweep may take the bytes — no lock was held — but it must
    /// leave the lock file in place.
    #[test]
    fn a_holder_that_opened_before_the_sweep_still_excludes_the_next_opener() {
        let scratch = TempDir::new("girpr_artifact_manifests", "sweep-waiter");
        let cache_dir = scratch.join("cache");
        std::fs::create_dir_all(&cache_dir).expect("create the cache dir");

        let write_entry = |key: &str, bytes: &[u8]| {
            std::fs::write(cache_dir.join(key), bytes).expect("published bytes");
            std::fs::write(cache_dir.join(format!("{key}.lock")), b"").expect("lock file");
        };
        // Creation order is oldest-to-newest and the names sort the same way,
        // so the ranking is independent of mtime granularity: the waiter's
        // entry is the oldest, eight newer entries follow, and the current
        // one stands apart. Past the kept count, the waiter and the oldest
        // newer entry are eligible.
        let waiter = "0-waiterre.vm0000001";
        write_entry(waiter, b"waited-on");
        for key in [
            "b-revision00000001",
            "c-revision00000001",
            "d-revision00000001",
            "e-revision00000001",
            "f-revision00000001",
            "g-revision00000001",
            "h-revision00000001",
            "i-revision00000001",
        ] {
            write_entry(key, b"entry");
        }
        write_entry("keepcurrent00001", b"current");

        // The waiter has its handle but holds no lock yet, exactly as a
        // parallel process between open and lock would.
        let waiter_lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(cache_dir.join(format!("{waiter}.lock")))
            .expect("open the waiter's lock");

        sweep_published_manifests(&cache_dir, "keepcurrent00001");

        assert!(
            !cache_dir.join(waiter).exists(),
            "the unlocked eligible entry is reclaimed"
        );
        assert!(
            cache_dir.join(format!("{waiter}.lock")).exists(),
            "its lock file stays, so the waiter's handle is the pathname lock"
        );

        waiter_lock
            .lock_exclusive()
            .expect("the waiter takes its lock");
        let next = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(cache_dir.join(format!("{waiter}.lock")))
            .expect("open the lock by pathname");
        assert!(
            next.try_lock_exclusive().is_err(),
            "the next opener must find the waiter's lock held, not a fresh inode"
        );
    }

    /// The key itself: identical inputs keep the entry, a different digest
    /// at the same path and size takes a different one.
    #[test]
    fn the_key_follows_the_digest_not_the_mtime() {
        let path = Path::new("bundle/manifests/7.1.0/game.manifest.zst");
        let digest_a = crate::md5hex(b"archive a");
        let digest_b = crate::md5hex(b"archive b");
        assert_eq!(
            content_key(path, 9, &digest_a),
            content_key(path, 9, &digest_a)
        );
        assert_ne!(
            content_key(path, 9, &digest_a),
            content_key(path, 9, &digest_b),
            "same path, same size, different bytes: a different entry"
        );
    }
}
