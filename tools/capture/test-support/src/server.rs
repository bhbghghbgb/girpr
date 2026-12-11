use std::collections::BTreeMap;
use std::fmt;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use axum::{
    Router,
    body::Body,
    extract::State,
    http::{StatusCode, Uri, header},
    response::Response,
    routing::get,
};
use tokio::sync::watch;

use gircap::http::{HttpRequest, HttpResponse, HttpTransport, SendFuture, TransportError};

use crate::json::{GAME, J, envelope, game_ref};
use crate::world::{Archive, Blob, World};

// --------------------------------------------------------------- the server

/// One request the mock answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    /// The path, without the query.
    pub path: String,
    /// The query string, without the `?`.
    pub query: String,
    /// The `tag` query parameter, when there was one.
    pub tag: Option<String>,
}

impl Recorded {
    /// Whether this request was for a chunk blob.
    pub fn is_chunk(&self) -> bool {
        self.path.contains("/chunk/")
    }
}

/// A running mock. Dropping it signals the axum server to shut down.
pub struct Mock {
    base: String,
    /// The graceful-shutdown signal. A `watch` sender needs no runtime to send,
    /// so `Drop` can stop the server from the test's thread.
    stop: watch::Sender<bool>,
    log: Arc<Mutex<Vec<Recorded>>>,
    /// Kept so `fail_once_for` can arm a route after the listener is already
    /// bound. Shared with the axum handlers, which is why its `flaky` map is
    /// behind its own lock.
    table: Arc<Table>,
}

/// The state every axum handler receives: the reply policy and the request log.
///
/// `Arc<Table>` is `Clone`, which is what `axum`'s `State` requires, and shares
/// the `flaky` lock with `MemoryTransport` so arming a failure affects both
/// paths identically.
#[derive(Clone)]
struct RouterState {
    table: Arc<Table>,
    log: Arc<Mutex<Vec<Recorded>>>,
}

impl Mock {
    /// Bind `127.0.0.1:0` and serve `world` on a background thread.
    ///
    /// Port 0 rather than a chosen port: a fixed port makes the suite fail when
    /// two of its tests run at once, and this suite does run its tests in
    /// parallel.
    pub fn start(world: World) -> Mock {
        // Bind synchronously so `base` is known before returning; the socket is
        // handed to tokio's listener on the thread that drives the server.
        let std_listener = TcpListener::bind("127.0.0.1:0").expect("bind an ephemeral port");
        std_listener
            .set_nonblocking(true)
            .expect("a nonblocking listener for tokio");
        let base = format!("http://{}", std_listener.local_addr().expect("local addr"));
        let log = Arc::new(Mutex::new(Vec::new()));
        let table = Arc::new(build_table(&world, &base));
        let (stop, stopped) = watch::channel(false);

        let state = RouterState {
            table: Arc::clone(&table),
            log: Arc::clone(&log),
        };
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a runtime for the mock server");
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(std_listener)
                    .expect("adopt the bound listener");
                let router = Router::new()
                    .route("/hyp/{endpoint}", get(answer))
                    .route("/sophon/getBuild", get(answer))
                    .route("/cdn/{build}/manifest/{id}", get(answer))
                    .route("/cdn/{build}/chunk/{id}", get(answer))
                    .fallback(answer)
                    .with_state(state);
                axum::serve(listener, router)
                    .with_graceful_shutdown(shutdown_signal(stopped))
                    .await
                    .expect("serve");
            });
        });

        Mock {
            base,
            stop,
            log,
            table,
        }
    }

    /// Build the same world with **no listener and no threads**.
    ///
    /// The in-memory transport answers from the very same `Table` the TCP
    /// server uses (`respond`, `no_such_key`, `content_type` and the
    /// fail-once map are shared, not reimplemented), so byte-exact bodies,
    /// status codes and content types are identical. The only difference is the
    /// HTTP framing layer, which is exactly what the injected transport
    /// replaces. A fixed five-digit port keeps `base` the same length as a real
    /// loopback base, so body lengths and therefore every `bytes_in` pin are
    /// unchanged.
    pub fn in_memory(world: World) -> Mock {
        let base = "http://127.0.0.1:50000".to_string();
        let log = Arc::new(Mutex::new(Vec::new()));
        let table = Arc::new(build_table(&world, &base));
        // No listener and no shutdown future; the receiver is dropped at once.
        let (stop, _) = watch::channel(false);
        Mock {
            base,
            stop,
            log,
            table,
        }
    }

    /// A transport handle backed by this mock's table, for [`crate::dispatch_with`].
    pub fn transport(&self) -> Arc<dyn HttpTransport> {
        Arc::new(MemoryTransport {
            table: Arc::clone(&self.table),
            log: Arc::clone(&self.log),
            base: self.base.clone(),
        })
    }

    /// Answer the next request whose path contains `needle` with `503`, once.
    ///
    /// A `5xx` is what `RetryPolicy` retries, so this is the shape that exercises
    /// the retry loop end to end: the first attempt fails, the second succeeds,
    /// and the request log must say so in `attempts`. Call it before `start` has
    /// served anything, which is immediately after construction.
    ///
    /// Takes and returns `Self` so it chains:
    /// `Mock::start(world).fail_once_for("/chunk/")`.
    pub fn fail_once_for(self, needle: &str) -> Mock {
        let mut f = self
            .table
            .flaky
            .lock()
            .expect("the flaky table is not poisoned");
        let slot = f.entry(needle.to_string()).or_insert(0);
        *slot = 1;
        drop(f);
        self
    }

    /// `http://127.0.0.1:<port>`.
    pub fn base(&self) -> &str {
        &self.base
    }

    /// The `--hyp-base` a capture against this mock should be given.
    pub fn hyp_base(&self) -> String {
        format!("{}/hyp", self.base)
    }

    /// The `--sophon-base` a capture against this mock should be given.
    pub fn sophon_base(&self) -> String {
        format!("{}/sophon", self.base)
    }

    /// Every request answered so far, in order.
    pub fn requests(&self) -> Vec<Recorded> {
        self.log
            .lock()
            .expect("the request log is not poisoned")
            .clone()
    }

    /// The chunk ids requested, in order.
    pub fn chunk_requests(&self) -> Vec<String> {
        self.requests()
            .iter()
            .filter(|r| r.is_chunk())
            .map(|r| r.path.rsplit('/').next().unwrap_or_default().to_string())
            .collect()
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        // `watch::Sender::send` is callable off-runtime: the server's graceful
        // shutdown future observes the change and releases every connection.
        // An in-memory mock has no receiver, so the send simply fails.
        let _ = self.stop.send(true);
    }
}

/// An in-memory [`HttpTransport`] that answers from a mock [`Table`].
///
/// This is the test half of the injectable transport seam. It reuses the exact
/// routing and body construction the TCP server uses — there is no second
/// implementation of "what does this fixture serve" to drift — and builds an
/// [`HttpResponse`] carrying this path's three headers (`connection`,
/// `content-length` and `content-type`); the TCP path's set also includes a
/// `date` that hyper adds, so the two are not byte-identical. It also logs
/// every request and honours the fail-once map, so `mock.requests()` and a
/// retried 503 behave identically on both paths.
struct MemoryTransport {
    table: Arc<Table>,
    log: Arc<Mutex<Vec<Recorded>>>,
    base: String,
}

impl fmt::Debug for MemoryTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryTransport")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

impl HttpTransport for MemoryTransport {
    fn send(&self, request: HttpRequest) -> SendFuture {
        let table = Arc::clone(&self.table);
        let log = Arc::clone(&self.log);
        let base = self.base.clone();
        let url = request.url;
        Box::pin(async move {
            // Nothing is allowed to escape the fixture, exactly like the TCP
            // mock's loopback-only listener. A URL under another host is a
            // transport error rather than a real request.
            if !url.starts_with(&base) {
                return Err(TransportError::new(format!(
                    "in-memory transport refuses URL outside {base}: {url}"
                )));
            }
            let (path, query) = split_url(&url);
            let tag = query_param(&query, "tag");
            log.lock()
                .expect("the request log is not poisoned")
                .push(Recorded {
                    path: path.clone(),
                    query: query.clone(),
                    tag: tag.clone(),
                });

            let (status, content_type, body) = if table.take_flaky_failure(&path).is_some() {
                (503, "text/plain", b"armed to fail once".to_vec())
            } else {
                match respond(&table, &path, &query, tag.as_deref()) {
                    None if is_blob_route(&path) => (404, "application/xml", no_such_key(&path)),
                    None => (
                        404,
                        "text/plain",
                        format!("no route for {path}").into_bytes(),
                    ),
                    Some(bytes) => (200, content_type(&path), bytes),
                }
            };
            let final_url = url;
            Ok(HttpResponse::in_memory(
                status,
                final_url,
                Some(content_type),
                vec![body],
            ))
        })
    }
}

/// Split an absolute URL into the path (with its leading `/`) and query the way
/// the TCP server's request-line parser does, so [`respond`] and [`Recorded`]
/// see the same values on both paths.
fn split_url(url: &str) -> (String, String) {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let target = match rest.split_once('/') {
        Some((_, path)) => format!("/{path}"),
        None => "/".to_string(),
    };
    match target.split_once('?') {
        Some((path, query)) => (path.to_string(), query.to_string()),
        None => (target, String::new()),
    }
}

/// Everything the server answers with, indexed the way it is looked up.
struct Table {
    hyp: BTreeMap<&'static str, Vec<u8>>,
    builds: BTreeMap<String, Vec<u8>>,
    archives: BTreeMap<(String, String), Archive>,
    chunks: BTreeMap<(String, String), Blob>,
    /// The `game_ids[]` this mock answers for; anything else is the bad-id case.
    game_id: String,
    /// The `package_id` this mock answers for; anything else is `-201`.
    package_id: String,
    /// Paths that should fail before they succeed: a substring of the request
    /// path, and how many more `503`s it still owes.
    ///
    /// **Mutable, because "fail once then succeed" is the only way to observe a
    /// retry.** Every other fixture here answers consistently — which is right
    /// for what those tests measure, and which is why `attempts` was `1` on every
    /// row of the pinned request log. A bug that *dropped* a retry was therefore
    /// indistinguishable from one that never happened.
    ///
    /// Interior mutability because the table is shared as `Arc<Table>` across a
    /// thread per connection, and whichever connection serves the request is the
    /// one that has to decrement the count.
    flaky: Mutex<BTreeMap<String, usize>>,
}

/// Every `matching_field` any build publishes, in a stable order.
///
/// **Derived from the builds, never declared separately.** A mock that can
/// disagree with itself hides a real bug behind a fabricated one: the branch
/// must publish exactly the fields the build carries, or the capture fails at
/// the join for a reason that has nothing to do with the code under test.
fn published_fields(world: &World) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for build in [&world.new, &world.old] {
        for (field, _) in &build.fields {
            if !v.contains(field) {
                v.push(field.clone());
            }
        }
    }
    v
}

/// Render the world's responses.
fn build_table(world: &World, base: &str) -> Table {
    // `categories` is derived from what the builds actually publish, never
    // declared separately: a mock that claims to publish a manifest it does not
    // carry would fail the capture at the join for a reason that has nothing to
    // do with the code under test.
    let categories: Vec<J> = published_fields(world)
        .iter()
        .map(|f| {
            J::Obj(vec![
                (
                    "category_id".into(),
                    J::s(if f == "game" { "10016" } else { "10018" }),
                ),
                ("matching_field".into(), J::s(f.clone())),
                (
                    "type".into(),
                    J::s(if f == "game" {
                        "CATEGORY_TYPE_RESOURCE"
                    } else {
                        "CATEGORY_TYPE_AUDIO"
                    }),
                ),
                ("scenarios".into(), J::Arr(Vec::new())),
            ])
        })
        .collect();
    let mut hyp = BTreeMap::new();
    hyp.insert(
        "getGameConfigs",
        envelope(J::Obj(vec![
            ("game".into(), game_ref()),
            (
                "launch_configs".into(),
                J::Arr(vec![J::Obj(vec![
                    ("game".into(), game_ref()),
                    ("exe_file_name".into(), J::s("GenshinImpact.exe")),
                    ("installation_dir".into(), J::s("Genshin Impact")),
                    (
                        "audio_pkg_scan_dir".into(),
                        J::s(world.audio_pkg_scan_dir.clone()),
                    ),
                    (
                        "audio_pkg_res_dir".into(),
                        J::s("GenshinImpact_Data/StreamingAssets/Audio"),
                    ),
                    // The one launcher-side value that can stop a capture.
                    // See `GameConfigs::require_chunk_mode`.
                    ("default_download_mode".into(), J::s("DOWNLOAD_MODE_CHUNK")),
                    ("enable_audio_pkg_mgmt".into(), J::Bool(true)),
                    ("enable_ldiff".into(), J::Bool(true)),
                ])]),
            ),
        ]))
        .render(),
    );
    hyp.insert(
        "getGameBranches",
        envelope(J::Obj(vec![
            ("game".into(), game_ref()),
            (
                "game_branches".into(),
                J::Arr(vec![J::Obj(vec![
                    ("game".into(), game_ref()),
                    (
                        "main".into(),
                        J::Obj(vec![
                            ("package_id".into(), J::s("ScSYQBFhu9")),
                            ("branch".into(), J::s("main")),
                            ("password".into(), J::s("sMOCKpassword")),
                            ("tag".into(), J::s(world.new.tag.clone())),
                            ("diff_tags".into(), J::strings(world.diff_tags())),
                            ("categories".into(), J::Arr(categories)),
                        ]),
                    ),
                ])]),
            ),
        ]))
        .render(),
    );
    hyp.insert(
        "getGameDeprecatedFileConfigs",
        envelope(J::Obj(vec![
            ("game".into(), game_ref()),
            (
                "deprecated_file_configs".into(),
                J::Arr(vec![J::Obj(vec![
                    ("game".into(), game_ref()),
                    ("deprecated_files".into(), J::Arr(Vec::new())),
                ])]),
            ),
        ]))
        .render(),
    );
    hyp.insert(
        "getGamePackages",
        envelope(J::Obj(vec![
            ("game".into(), game_ref()),
            ("game_packages".into(), J::Arr(Vec::new())),
        ]))
        .render(),
    );
    let mut builds = BTreeMap::new();
    let mut archives = BTreeMap::new();
    let mut chunks: BTreeMap<(String, String), Blob> = BTreeMap::new();
    for build in [&world.new, &world.old] {
        let mut manifests = Vec::new();
        for (field, files) in &build.fields {
            let archive = world
                .archive(build, field)
                .expect("the world is self-consistent");
            for f in files {
                for c in &f.chunks {
                    // Keyed by build as well as id: the same content under two
                    // builds is one fetch but **two addresses**, and only the
                    // second half of that is what the CDN enforces.
                    chunks
                        .entry((build.build_id.clone(), c.id.clone()))
                        .or_insert_with(|| c.clone());
                }
            }
            archives.insert(
                (build.build_id.clone(), archive.id.clone()),
                archive.clone(),
            );
            let download = |kind: &str| {
                J::Obj(vec![
                    ("encryption".into(), J::Num(0)),
                    ("password".into(), J::s("")),
                    // 1 = zstd, 0 = plaintext. Every value the tool refuses is
                    // a different number, so the mock uses the measured ones.
                    ("compression".into(), J::Num(1)),
                    (
                        "url_prefix".into(),
                        J::s(format!("{base}/cdn/{}/{kind}", build.build_id)),
                    ),
                    ("url_suffix".into(), J::s("")),
                ])
            };
            manifests.push(J::Obj(vec![
                (
                    "category_id".into(),
                    J::s(if field == "game" { "10016" } else { "10018" }),
                ),
                ("category_name".into(), J::s(field.clone())),
                (
                    "manifest".into(),
                    J::Obj(vec![
                        ("id".into(), J::s(archive.id.clone())),
                        ("checksum".into(), J::s(archive.checksum.clone())),
                        // Every `getBuild` size is measured as a **string**, and
                        // `IntOrStr` exists precisely because a `u64` field would
                        // parse these as null.
                        (
                            "compressed_size".into(),
                            J::s(archive.raw.len().to_string()),
                        ),
                        (
                            "uncompressed_size".into(),
                            J::s(archive.plain_len.to_string()),
                        ),
                    ]),
                ),
                ("chunk_download".into(), download("chunk")),
                ("manifest_download".into(), download("manifest")),
                ("matching_field".into(), J::s(field.clone())),
                (
                    "stats".into(),
                    J::Obj(vec![
                        (
                            "compressed_size".into(),
                            J::s(archive.compressed_size.to_string()),
                        ),
                        (
                            "uncompressed_size".into(),
                            J::s(archive.uncompressed_size.to_string()),
                        ),
                        ("file_count".into(), J::s(archive.file_count.to_string())),
                        ("chunk_count".into(), J::s(archive.chunk_count.to_string())),
                    ]),
                ),
            ]));
        }
        builds.insert(
            build.tag.clone(),
            envelope(J::Obj(vec![
                ("build_id".into(), J::s(build.build_id.clone())),
                ("tag".into(), J::s(build.tag.clone())),
                ("manifests".into(), J::Arr(manifests)),
            ]))
            .render(),
        );
    }

    // The ids the mock answers for, **read back out of the bodies it just built**
    // rather than restated here. `published_fields` above exists because a mock
    // carrying its own idea of the world eventually disagrees with itself; the
    // `game_ids[]` / `package_id` checks are exactly that shape, and hardcoding
    // them would make a typo look like a measured behaviour.
    let package_id = serde_json::from_slice::<serde_json::Value>(&hyp["getGameBranches"])
        .ok()
        .and_then(|v| {
            v.pointer("/data/game_branches/0/main/package_id")
                .and_then(|p| p.as_str())
                .map(str::to_string)
        })
        .unwrap_or_default();
    assert!(
        !package_id.is_empty(),
        "the branches body must carry a package_id, or every getBuild would 400"
    );
    Table {
        hyp,
        builds,
        archives,
        chunks,
        game_id: GAME.to_string(),
        package_id,
        // Empty until a test arms a route with `Mock::fail_once_for`.
        flaky: Mutex::new(BTreeMap::new()),
    }
}

/// A JSON API envelope carrying an error: `{"retcode":n,"message":…,"data":null}`.
///
/// `null` data on an error is the measured spelling and is what a consumer
/// distinguishing "no build" from "no tag" has to go on.
fn envelope_error(retcode: i64, message: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "data": serde_json::Value::Null,
        "message": message,
        "retcode": retcode,
    }))
    .expect("render json")
}

/// A JSON API envelope carrying `data` at an explicit retcode.
fn envelope_with_data(retcode: i64, message: &str, data: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "data": data,
        "message": message,
        "retcode": retcode,
    }))
    .expect("render json")
}

/// Answer one request. `axum` owns the listener, HTTP parsing, keep-alive,
/// routing and header writing; only the reply policy lives here.
///
/// `Uri` is the extractor that replaces the old hand-rolled request-line parse:
/// `path()` and `query()` are the raw target components, so `respond` and
/// `Recorded` see exactly the values the in-memory transport passes them. The
/// four route patterns in `start` are the path guards, and the fallback keeps
/// the old "unknown targets get a measured 404" behavior.
async fn answer(State(state): State<RouterState>, uri: Uri) -> Response {
    let path = uri.path().to_string();
    let query = uri.query().unwrap_or("").to_string();
    let tag = query_param(&query, "tag");
    state
        .log
        .lock()
        .expect("the request log is not poisoned")
        .push(Recorded {
            path: path.clone(),
            query: query.clone(),
            tag: tag.clone(),
        });

    // An armed route answers `503` until its count runs out, which is what
    // makes the retry loop observable: `RetryPolicy` retries a `5xx`, so the
    // request succeeds on the second attempt and the row must say `2`. The
    // `flaky` map is behind its own lock, shared with `MemoryTransport`.
    let (status, media_type, body) = if state.table.take_flaky_failure(&path).is_some() {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "text/plain",
            b"armed to fail once".to_vec(),
        )
    } else {
        match respond(&state.table, &path, &query, tag.as_deref()) {
            // A blob route's miss is the measured shape, not a generic one: the
            // real CDN (`Server: AliyunOSS`) answers `404` with
            // `application/xml` and a `NoSuchKey` envelope, and that is what
            // `api/error_shapes.json` records and a replayer will replay. A
            // `text/plain` stand-in would let the mock agree with itself about a
            // detail the mock cannot know.
            None if is_blob_route(&path) => {
                (StatusCode::NOT_FOUND, "application/xml", no_such_key(&path))
            }
            None => (
                StatusCode::NOT_FOUND,
                "text/plain",
                format!("no route for {path}").into_bytes(),
            ),
            Some(bytes) => (StatusCode::OK, content_type(&path), bytes),
        }
    };

    // `connection` mirrors the old server so the recorded header set stays as
    // close as possible to the in-memory transport's three headers; hyper owns
    // `content-length` and adds its own `date`. Header names are lowercased by
    // the `http` crate before the fetcher records them, so spelling here is not
    // observable beyond the values.
    Response::builder()
        .status(status)
        .header(header::CONNECTION, "keep-alive")
        .header(header::CONTENT_TYPE, media_type)
        .body(Body::from(body))
        .expect("a static response head is valid")
}

/// The graceful-shutdown future: resolve when `Mock::drop` signals, or when the
/// sender goes away. `borrow_and_update` before `changed` closes the race where
/// a signal sent just before the first `changed` call would otherwise be missed.
async fn shutdown_signal(mut stopped: watch::Receiver<bool>) {
    loop {
        if *stopped.borrow_and_update() {
            break;
        }
        if stopped.changed().await.is_err() {
            break;
        }
    }
}

/// Whether `path` belongs to the CDN's two blob namespaces rather than the JSON
/// APIs. `api/` and the `get*` endpoints are the JSON side.
fn is_blob_route(path: &str) -> bool {
    !path.contains("getBuild") && !path.contains("getGame")
}

impl Table {
    /// Consume one armed failure for `path`, if any route matches it.
    ///
    /// Longest needle first, so arming `/chunk/` does not lose to a narrower
    /// `/chunk/abc` armed for the same path — the more specific answer is the
    /// one the test meant.
    fn take_flaky_failure(&self, path: &str) -> Option<usize> {
        let mut f = self.flaky.lock().expect("the flaky table is not poisoned");
        let mut best: Option<(usize, String)> = None;
        for needle in f.keys() {
            if path.contains(needle.as_str())
                && best.as_ref().is_none_or(|(len, _)| needle.len() > *len)
            {
                best = Some((needle.len(), needle.clone()));
            }
        }
        let (_, needle) = best?;
        let slot = f.get_mut(&needle)?;
        if *slot == 0 {
            return None;
        }
        *slot -= 1;
        Some(*slot)
    }
}

/// The AliyunOSS `NoSuchKey` envelope, with the fields that are volatile per
/// request filled in: `Key` echoes the path asked for, which is why the real
/// body's length varies and why `error_shapes.json` marks it un-replayable.
fn no_such_key(path: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><Error><Code>NoSuchKey</Code><Message>The specified key does not exist.</Message><Key>{path}</Key><RequestId>5C0BD9A0C3E0E0A2</RequestId><HostId>cdn-mock</HostId></Error>"#
    )
    .into_bytes()
}

fn content_type(path: &str) -> &'static str {
    if path.ends_with(".json") || path.contains("getBuild") || path.contains("getGame") {
        "application/json"
    } else {
        "application/octet-stream"
    }
}

fn respond(table: &Table, path: &str, query: &str, tag: Option<&str>) -> Option<Vec<u8>> {
    // Whether this request asked for the game the mock knows. Hoisted because
    // both `hyp` endpoints need it and the guard is long enough to read better
    // as a name.
    let known_game = query_param(query, "game_ids[]").as_deref() == Some(table.game_id.as_str());
    let known_package =
        query_param(query, "package_id").as_deref() == Some(table.package_id.as_str());
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match segs.as_slice() {
        ["hyp", endpoint] => match *endpoint {
            // A `game_ids[]` the mock does not know is measured to answer 200
            // with `retcode -1001` from getGameConfigs, and 200 with
            // `retcode 0` and an **empty** `game_branches` from
            // getGameBranches. The second is not a failure and is recorded as
            // such in `api/error_shapes.json`; the mock has to be able to say
            // both, or the document is the mock's opinion rather than a
            // measurement.
            "getGameConfigs" if !known_game => Some(envelope_error(-1001, "invalid params")),
            "getGameBranches" if !known_game => Some(envelope_with_data(
                0,
                "OK",
                serde_json::json!({ "game_branches": [] }),
            )),
            other => table.hyp.get(other).cloned(),
        },
        ["sophon", "getBuild"] => {
            // A `package_id` the mock does not know: 200 with `retcode -201`,
            // checked before the tag because a request with both wrong answers
            // with the parameter the API validates first.
            if !known_package {
                return Some(envelope_error(-201, "invalid params"));
            }
            let tag = tag?;
            match table.builds.get(tag) {
                Some(b) => Some(b.clone()),
                // The measured way of saying "no such tag": HTTP 200, retcode -202.
                None => Some(envelope_error(-202, "not found")),
            }
        }
        // **Scoped by build id, deliberately.** The measured CDN 404s a valid chunk id
        // under the *other* build's prefix — that is what makes the build id part
        // of a chunk's address, and it is what `api/error_shapes.json`'s
        // `blob_wrong_build` row records. A mock that served any known id under
        // any prefix would make that row say `200`, and the row would be a lie
        // about the only thing it exists to state.
        ["cdn", build, "manifest", id] => table
            .archives
            .get(&(build.to_string(), (*id).to_string()))
            .map(|a| a.raw.clone()),
        ["cdn", build, "chunk", id] => table
            .chunks
            .get(&(build.to_string(), (*id).to_string()))
            .map(|c| c.served.clone().unwrap_or_else(|| c.raw.clone())),
        _ => None,
    }
}

/// Look up one decoded query value through the shared grammar leaf. The form
/// parser handles `%XX`, `+` and lossy UTF-8; bracketed keys stay literal
/// because that is the spelling the recorded request URLs use.
fn query_param(query: &str, key: &str) -> Option<String> {
    girpr_request_url::decoded_query_value(query, key)
}
