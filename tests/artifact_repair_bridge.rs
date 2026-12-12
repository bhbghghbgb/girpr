//! The REPAIR-ONLY cross-tool claim, against the real bundle.
//!
//! Spec: `docs/girpr/artifact-bridge.md`.
//!
//! **What this file proves, and nothing else.** `girpr`'s output is identical
//! to what another repair tool computes, whatever `girpr`'s internal
//! implementation happens to be. `gircap` computes the patch independently —
//! its own manifest diff, its own reuse scoring, its own arithmetic — and
//! records the ground truth in the bundle; `girpr` is then run against the
//! same inputs and its result is compared. That is a **cross-tool** claim,
//! and it is **three assertions** per capture:
//!
//! 1. the patched file's bytes are the reference bytes, and its length is the
//!    reference length;
//! 2. the chunks `girpr` asked for are exactly the chunks the patch says
//!    must be fetched — and **none** of the ones it says can be reused;
//! 3. the bytes `girpr` reports downloading are the bytes the patch says the
//!    patch costs.
//!
//! Everything else about `girpr` — which tier it picked, which direction it
//! wrote in, whether it trimmed eagerly, what its `SUMMARY` line said — is
//! **`girpr`'s own business**, it is not shared with any other repair tool,
//! and it is tested where it belongs: on crafted fixtures, in
//! `tests/repair_machinery.rs`. The replay server's own behaviour is tested
//! in `tests/artifact_server.rs`.
//!
//! # Why every test here is `#[ignore]`d: cost
//!
//! Not "it would be rude under `cargo nextest run`". These cases are
//! **expensive**. One capture is a `--print-plan` pre-pass plus a real run, and
//! each run fetches the `game` and `en-us` manifests for both builds —
//! ~19 MiB of real bundle bytes — before it can plan a single file. The
//! capture cases take roughly a minute of wall-clock in a debug build
//! (measured: 63 s wall for the whole capture-case run — the
//! cases run in parallel, so that is not the sum of their durations — and 67 s
//! wall including the rebuild, on a 4-core Windows x86_64 host with
//! `cargo nextest run -p girpr --test artifact_repair_bridge --run-ignored only`
//! against one 7.0.0 → 7.1.0 bundle); the figure depends on the profile and
//! host, and a release build was not measured here. That is a price worth
//! paying **before a release that changes the repair spec** and *after
//! something has gone wrong*, and not worth paying on every `cargo nextest
//! run`.
//!
//! So it is run **by hand, deliberately** — before any release that changes
//! the repair spec, and whenever that spec is suspected to have regressed. A
//! pre-release run builds the verifier first, so the `gircap verify`
//! precondition actually executes instead of skipping:
//!
//! ```text
//! # optional: GIRPR_ARTIFACT_BUNDLE names one bundle explicitly
//! cargo build -p gircap
//! cargo nextest run -p girpr --run-ignored only -E 'binary(artifact_repair_bridge)'
//! ```
//!
//! No `--no-capture` or `--test-threads` flag is needed, for two different
//! reasons under the two runners: under nextest each case is its own process;
//! under threaded `cargo test` the cases share one verified bundle and one
//! four-listener set (the `Suite` fixture below, built once per process) and
//! serialize against it with `RUN_LOCK`, while each case still gets its own
//! scratch tree, so its writes and its checkpointed fetch log stay its own.
//! The `[[profile.default.overrides]]` in
//! `.config/nextest.toml` whose `filter` names these cases sets
//! `success-output = "immediate"`, so the precondition and per-capture lines
//! are printed even though the cases pass.
//!
//! To reproduce one failure, put the case in the filter of the same command:
//!
//! ```text
//! cargo nextest run -p girpr --run-ignored only -E 'test(the_reuse_in_place_capture_fetches_only_what_it_must)'
//! ```
//!
//! The `-E` expression narrows the set nextest has already selected; it does
//! not add `#[ignore]`d cases to it. A command without `--run-ignored only`
//! (or `all`) runs none of them, and `cargo nextest list` needs
//! `--run-ignored only` (or `all`) to list them at all.
//!
//! Nothing else runs it. `cargo nextest run` still *compiles* this file, which
//! is what keeps it from rotting against `RunCtx`, `PathScope` and the `SUMMARY`
//! contract — a broken bridge would fail to build rather than fail silently.
//!
//! # Why a missing bundle is an error, not a skip
//!
//! Because this file is only ever run intentionally. A skip on a missing
//! prerequisite would turn "I ran the check and it found nothing to check" into
//! a green line — and that is the one reading this harness must never permit.
//! Nobody types `cargo nextest run --run-ignored only` here by accident, so the
//! hazard a skip guards against (people run it with `--run-ignored only` forever
//! and stop reading) does not exist; its opposite does. If the bundle is
//! missing, the run **fails**, and says exactly what to run to produce one:
//!
//! ```text
//! cargo run -p gircap -- capture --out artifacts
//! # or, for a bundle elsewhere:
//! set GIRPR_ARTIFACT_BUNDLE=<dir>
//! ```
//!
//! Resolution order: `GIRPR_ARTIFACT_BUNDLE` always wins, then the search
//! root (`GIRPR_ARTIFACT_ROOT` when set, else `artifacts/`), then
//! `gircap list --root <root>`, and a directory scan only as the fallback when
//! that listing is unavailable or fails.
//!
//! # What this file is allowed to touch
//!
//! The bundle, read-only. The working tree is a scratch *copy* of the one
//! file the capture is about — pointing `--game-path` at the bundle in place
//! is what turns a cleanup flag into a way to destroy the evidence, and the
//! bundle has to still pass `gircap verify` afterwards.

// Tests assert with `unwrap`/`expect`; the lint is for code a user runs.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "artifact_repair_bridge/bundle.rs"]
mod bundle;
// The binary runner lives with the other shared integration helpers; this root
// only needs that one surface from it (the run-lock cleanup travels with the
// spawn so a case cannot forget it).
#[path = "common/mod.rs"]
mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use bundle::{Capture, Patchmaps};
use girpr_tempdir::TempDir;
use girpr_test_fixtures::artifact_server as server;
use girpr_test_fixtures::{md5hex, write_json};
use server::{Bridge, Bundle, HitKind, Origins};

// ---------------------------------------------------------------------------
// gate: locating a bundle
// ---------------------------------------------------------------------------

/// The `artifacts/` root beside the package manifest, or
/// `GIRPR_ARTIFACT_ROOT` when one is set.
fn artifacts_root() -> PathBuf {
    match std::env::var_os("GIRPR_ARTIFACT_ROOT") {
        Some(v) => PathBuf::from(v),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("artifacts"),
    }
}

/// Bundles are laid out `<root>/<biz>/<old>__<new>/<capture-id>/`, so a bundle
/// is any directory holding a `MANIFEST.json`. The fallback for when `gircap` is
/// not built — the primary is [`gircap_list`].
fn scan_for_bundles(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(biz) = std::fs::read_dir(root) else {
        return out;
    };
    for b in biz.filter_map(Result::ok) {
        let Ok(pair) = std::fs::read_dir(b.path()) else {
            continue;
        };
        for p in pair.filter_map(Result::ok) {
            let Ok(id) = std::fs::read_dir(p.path()) else {
                continue;
            };
            for c in id.filter_map(Result::ok) {
                if c.path().join("MANIFEST.json").is_file() {
                    out.push(c.path());
                }
            }
        }
    }
    out.sort();
    out
}

/// `gircap list --root <root>` — the discovery primitive `docs/girpr/artifact-bridge.md`, Gates, names.
///
/// Returns `None` when `gircap` is not built or the call fails, so the caller
/// can fall back to a plain directory scan. Discovery only has to *name* a
/// directory, and refusing to find a bundle that is sitting right there because
/// a sibling workspace member has not been built is a worse failure than not
/// asking the tool that owns the layout.
fn gircap_list(root: &Path) -> Option<Vec<PathBuf>> {
    let exe = gircap_exe()?;
    let mut cmd = std::process::Command::new(exe);
    common::clear_spawn_env(&mut cmd, &[]);
    let out = cmd.args(["list", "--root"]).arg(root).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut found: Vec<PathBuf> = stdout
        .lines()
        .filter_map(|line| {
            // `BUNDLE tool=gircap version=0.1.0 path=<biz>/<old>__<new>/<id> …`.
            // Only the `bundle` records: the terminal `summary` carries
            // `first=`/`last=` paths of its own, which are not bundles.
            let rest = line.strip_prefix("BUNDLE ")?;
            let tail = rest.split_once(" path=")?.1;
            let rel = tail.split_whitespace().next()?;
            // `gircap list` reports `/`-separated paths on every platform;
            // normalize so a printed bundle path does not mix separators.
            Some(root.join(girpr_fs_names::native_separator(rel, true)))
        })
        .collect();
    found.sort();
    Some(found)
}

/// Resolve the bundle under test.
///
/// **A missing bundle is an error, not a skip.** This suite only ever runs
/// deliberately, so "nothing to check" must never render as a green line —
/// that is the one reading it must not permit. The message names the exact
/// command that produces a bundle, because a failure here is almost always
/// someone who has not captured one yet, not a broken bundle.
fn locate_bundle() -> PathBuf {
    if let Some(explicit) = std::env::var_os("GIRPR_ARTIFACT_BUNDLE") {
        let p = PathBuf::from(explicit);
        assert!(
            p.join("MANIFEST.json").is_file(),
            "GIRPR_ARTIFACT_BUNDLE={} is not a bundle (no MANIFEST.json)",
            p.display()
        );
        return p;
    }
    let root = artifacts_root();
    let (found, how) = match gircap_list(&root) {
        Some(list) => (list, "gircap list"),
        None => (scan_for_bundles(&root), "a directory scan"),
    };
    match found.len() {
        1 => found.into_iter().next().expect("len 1"),
        0 => panic!(
            "no gircap bundle under {} (via {how}).\n\
             \x20 This suite is #[ignore]d because it is expensive and is meant to be run by \
             hand, so a missing input is a failure rather than a silent pass.\n\
             \x20   produce one with:  cargo run -p gircap -- capture --out {}\n\
             \x20   or point at an existing one:  set GIRPR_ARTIFACT_BUNDLE=<dir>",
            root.display(),
            root.display(),
        ),
        n => panic!(
            "{n} bundles under {} (via {how}); this suite needs exactly one.\n{}\
             \x20   name one with:  set GIRPR_ARTIFACT_BUNDLE=<dir>",
            root.display(),
            found
                .iter()
                .map(|p| format!("\x20     {}\n", p.display()))
                .collect::<String>(),
        ),
    }
}

/// The bundle under test.
fn bundle() -> Bundle {
    Bundle::open(locate_bundle())
}

/// The bundle's records: the matrix and the patchmaps.
fn patchmaps(bundle: &Bundle) -> Patchmaps {
    Patchmaps::read(&bundle.root)
}

/// `gircap verify --artifact <dir>`, exit `0`. **The precondition** of every
/// run (`docs/girpr/artifact-bridge.md`, Gates, both required): it makes a failing check rule the bundle out as the
/// cause instead of leaving it as the first suspect.
///
/// Deliberately **not** re-implemented here — `gircap` owns that verdict, and
/// a second implementation would be a second thing to be wrong. When `gircap`
/// is not built the precondition is *skipped*, with its reason printed, rather
/// than replaced by a substitute.
///
/// A bundle that fails verification is a hard failure, not a skip: the
/// precondition is about an *absent* input turning people off `--ignored`
/// forever, and a corrupt bundle is a real problem that must not hide behind
/// a green run.
async fn assert_bundle_verifies(bundle: &Bundle) {
    let Some(exe) = gircap_exe() else {
        println!(
            "SKIP precondition: gircap is not built beside {}; skipping `gircap verify`.\n\
             \x20 A pre-release run builds it first: cargo build -p gircap",
            girpr_exe_dir().display()
        );
        return;
    };
    let mut cmd = tokio::process::Command::new(&exe);
    cmd.env_clear();
    for (k, v) in common::cleared_spawn_envs(std::env::vars_os(), &[]) {
        cmd.env(k, v);
    }
    let out = cmd
        .args(["verify", "--artifact"])
        .arg(&bundle.root)
        .output()
        .await
        .expect("run gircap verify");
    let code = out.status.code().unwrap_or(-1);
    assert_eq!(
        code,
        0,
        "`gircap verify` must pass before the bridge runs anything against this bundle.\n\
         stderr:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    println!(
        "precondition: gircap verify {} -> exit 0",
        bundle.root.display()
    );
}

fn girpr_exe_dir() -> PathBuf {
    Path::new(env!("CARGO_BIN_EXE_girpr"))
        .parent()
        .expect("the binary has a parent dir")
        .to_path_buf()
}

/// `gircap` is a workspace member, so Cargo builds it into the same target
/// directory as `girpr` — which is exactly where `CARGO_BIN_EXE_girpr` points.
fn gircap_exe() -> Option<PathBuf> {
    let dir = girpr_exe_dir();
    for name in ["gircap.exe", "gircap"] {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// the suite fixture: one verified bundle, one listener set
// ---------------------------------------------------------------------------

/// The one fixture every capture test in this process shares.
///
/// The bundle is read-only and immutable for the whole suite, so opening it,
/// verifying it once with `gircap verify`, and binding the four listeners are
/// suite-level work, not per-test work. The capture *records* are read here too
/// (`bundle()` already parses `MANIFEST.json`, and `patchmaps()` is a one-time
/// parse of the patchmaps), so a test reads them from here rather than from the
/// disk again.
///
/// Per-capture state is deliberately **not** shared: each test still makes its
/// own [`Scratch`] tree and runs its own pre-pass and real run, and each run
/// still cleans up its own run lock. Only the immutable inputs and the replay
/// server are shared.
struct Suite {
    bridge: Bridge,
    patchmaps: Patchmaps,
    /// The bridge's accept loops are `tokio::spawn`ed, so they belong to a
    /// runtime. Every `#[tokio::test]` gets a runtime of its own, dropped when
    /// that test ends; a bridge started on one test's runtime would be dead —
    /// its sockets closed — by the time the next test used it. The bridge is
    /// therefore started on this dedicated multi-thread runtime, which stays
    /// alive (with the fixture) for the life of the process.
    _runtime: tokio::runtime::Runtime,
}

/// Serialize the capture tests against the shared bridge in a single-process
/// run. A request-log checkpoint marks where one run begins; it can only mark
/// that boundary between runs, not between requests arriving concurrently from
/// two tests. Under nextest each test has its own process and this lock is
/// uncontended.
static RUN_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// One test's checkpointed handle to the shared fixture.
///
/// The handle is per test even though the fixture is shared: each test gets its
/// own scratch tree and runs its own pre-pass and real run through it, and
/// `start` marks where this test's requests begin in the shared log.
struct SuiteRun {
    suite: &'static Suite,
    start: usize,
    /// Held for the whole test: see [`RUN_LOCK`].
    _guard: tokio::sync::MutexGuard<'static, ()>,
}

impl SuiteRun {
    fn bridge(&self) -> &Bridge {
        &self.suite.bridge
    }

    /// The chunk ids this run asked for, not the ids earlier runs in this
    /// process asked for.
    fn chunk_ids(&self) -> Vec<String> {
        self.bridge().chunk_ids_since(self.start)
    }
}

/// The suite fixture, initialised once per process.
///
/// A process-wide `OnceCell` means "once per suite" under a single-process
/// `cargo test` and "once per case" under nextest, where each test gets its own
/// process. Both modes are correct: the fixture is immutable, so sharing it
/// changes no per-capture assertion.
async fn suite() -> &'static Suite {
    static SUITE: tokio::sync::OnceCell<Suite> = tokio::sync::OnceCell::const_new();
    SUITE
        .get_or_init(|| async {
            // The fixture needs a runtime that outlives the test runtimes, and
            // `Runtime::block_on` cannot be called from inside an async
            // context. Build it on a plain thread, off any test runtime.
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("build the bridge runtime");
                let bundle = bundle();
                runtime.block_on(assert_bundle_verifies(&bundle));
                let patchmaps = patchmaps(&bundle);
                let bridge = runtime.block_on(Bridge::start(bundle));
                println!(
                    "bridge fixture: verified {} and bound four listeners (once per process)",
                    bridge.bundle().root.display()
                );
                tx.send(Suite {
                    bridge,
                    patchmaps,
                    _runtime: runtime,
                })
                .expect("send the bridge fixture")
            });
            rx.recv().expect("initialise the bridge fixture")
        })
        .await
}

/// Take a per-test handle on the shared fixture, checkpointing the request log.
async fn suite_run() -> SuiteRun {
    let guard = RUN_LOCK.lock().await;
    let suite = suite().await;
    SuiteRun {
        start: suite.bridge.log_len(),
        suite,
        _guard: guard,
    }
}

// ---------------------------------------------------------------------------
// the driver
// ---------------------------------------------------------------------------

/// A scratch copy of the bundle's install, reduced to what **one** capture
/// needs.
///
/// The copy is of the one file the capture is about, plus the install's own
/// state — the version file and the audio scan file — and not of the whole
/// fixture. The other captures' files are not what this capture is about, and
/// "every path outside the scope is untouched" is `girpr`'s own claim, tested
/// on a crafted multi-file fixture in `tests/repair_machinery.rs`.
///
/// `docs/girpr/artifact-bridge.md`, The bundle is the fixture; a copy is the working tree.
/// Pointing `--game-path` at the bundle in place is what turns a cleanup flag
/// into a way to destroy the evidence.
struct Scratch {
    root: PathBuf,
    /// Removes the tree on drop. Named so the owned `root` path can stay a
    /// plain `PathBuf` for the call sites that hand it to the binary.
    _guard: TempDir,
}

impl Scratch {
    fn new(bundle: &Bundle, capture: &Capture) -> Self {
        let root = TempDir::new("girpr_artifact_repair_bridge", "scratch");
        let game = root.join("game");
        // The install's own state.
        copy_file(
            &bundle.root.join("game").join("config.ini"),
            &game.join("config.ini"),
        );
        if let Some(scan) = audio_scan_rel(bundle) {
            copy_file(&bundle.root.join("game").join(&scan), &game.join(&scan));
        }
        // The capture's file, in the state the bundle recorded. A capture
        // whose file is *new* has none: the repair creates it.
        let src = bundle.root.join("game").join(&capture.path);
        if src.is_file() {
            copy_file(&src, &game.join(&capture.path));
        }
        Self {
            root: root.to_path_buf(),
            _guard: root,
        }
    }

    fn game(&self) -> PathBuf {
        self.root.join("game")
    }

    /// Somewhere for the binary to put its trace log, so the run does not
    /// scatter `logs/` under the build directory.
    ///
    /// The pre-pass gets its **own** file: `logging::open_log_file` opens with
    /// `append`, so one shared file would carry both runs' records.
    fn log_file(&self) -> PathBuf {
        self.root.join("girpr.log")
    }

    fn pre_log_file(&self) -> PathBuf {
        self.root.join("girpr-pre.log")
    }

    fn plan_out(&self) -> PathBuf {
        self.root.join("plan.json")
    }
}

/// Copy one file, creating the parents.
fn copy_file(src: &Path, dst: &Path) {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).expect("create the scratch parent");
    }
    std::fs::copy(src, dst).unwrap_or_else(|e| panic!("copy {}: {e}", src.display()));
}

/// The audio scan file's path, as the bundle's own `getGameConfigs` body names
/// it.
///
/// The run reads that file to resolve the audio selection, so the scratch
/// install has to carry it: a scratch tree without it would resolve the
/// selection differently from the bundle it is standing in for.
fn audio_scan_rel(bundle: &Bundle) -> Option<String> {
    let body: serde_json::Value =
        serde_json::from_slice(&bundle.api_body("getGameConfigs.json")).ok()?;
    let dir = body["data"]["launch_configs"][0]["audio_pkg_scan_dir"]
        .as_str()?
        .replace('\\', "/");
    if dir.is_empty() { None } else { Some(dir) }
}

/// One `girpr` invocation's result, with its NDJSON records indexed by name.
struct Run {
    code: i32,
    records: BTreeMap<String, serde_json::Value>,
    stdout: String,
    stderr: String,
}

impl Run {
    fn record(&self, event: &str) -> &serde_json::Value {
        self.records
            .get(event)
            .unwrap_or_else(|| panic!("no {event} record in:\n{}", self.stdout))
    }
    fn num(&self, event: &str, key: &str) -> u64 {
        self.record(event)[key]
            .as_u64()
            .unwrap_or_else(|| panic!("{event}.{key} is not a number in {:?}", self.record(event)))
    }
    fn word(&self, event: &str, key: &str) -> String {
        self.record(event)[key]
            .as_str()
            .unwrap_or_else(|| panic!("{event}.{key} is not a string in {:?}", self.record(event)))
            .to_string()
    }
}

/// Run the real binary (`CARGO_BIN_EXE_girpr` — this is the whole reason the
/// bridge is an integration test in this package and not a separate crate).
async fn girpr(args: &[String]) -> Run {
    let (code, stdout, stderr) =
        common::run_binary_with(args, &[], common::StdoutPolicy::Captured).await;
    let mut records = BTreeMap::new();
    for line in stdout.lines().filter(|l| !l.trim().is_empty()) {
        let v: serde_json::Value = serde_json::from_str(line)
            .unwrap_or_else(|e| panic!("--output json line is not JSON ({e}): {line}"));
        // Last one wins: `PROGRESS` ticks repeatedly and `SUMMARY` is terminal,
        // so the newest record of a name is the one that describes the run.
        if let Some(event) = v["event"].as_str() {
            records.insert(event.to_string(), v);
        }
    }
    Run {
        code,
        records,
        stdout,
        stderr,
    }
}

/// The flags every run carries (`docs/girpr/artifact-bridge.md`, The driver).
///
/// `--audio` is omitted **deliberately**: an explicit audio selection under an
/// active path scope is refused when the scan file falls outside that scope,
/// and the scan file does. Omitting it lets the run autodetect from the scan
/// file and resolve to the language the bundle was captured in.
///
/// No cleanup flag either: a scoped cleanup sees only the one selected path,
/// which the manifest contains, so it has nothing to delete. The one capture
/// that *wants* a cleanup is `removed`, and that is the row that says so.
fn base_args(game: &Path, bundle: &Bundle, o: &Origins, log: &Path) -> Vec<String> {
    vec![
        "--game-path".into(),
        game.display().to_string(),
        // `MANIFEST.json -> biz.id`, not a hardcoded region.
        "--biz".into(),
        bundle.biz.clone(),
        "--hyp-base".into(),
        o.hyp_base.clone(),
        "--sophon-base".into(),
        o.sophon_base.clone(),
        "--jobs".into(),
        "1".into(),
        "--output".into(),
        "json".into(),
        "--log-file".into(),
        log.display().to_string(),
    ]
}

/// The flags both of one capture's runs carry, on top of [`base_args`]: the
/// path scope and the fail-fast stop. The run-mode flag is not here — it
/// belongs on the real run only (see [`mode_args`]).
fn capture_args(capture: &Capture) -> Vec<String> {
    vec![
        // Exactly one path: the patchmap's own `path` field. A path with a
        // space in it is carried verbatim — the glob is a path, not a
        // pattern.
        "--include".into(),
        capture.path.clone(),
        // A shim fault should stop the run, not spend the budget discovering
        // the same 404 on every remaining file.
        "--fail-fast".into(),
    ]
}

/// The run-mode flag one capture's **real run** carries.
///
/// It belongs on the real run only: `--purge-only` and `--print-plan` are
/// mutually exclusive run modes, so the `--print-plan` pre-pass must not
/// carry `--purge-only`. The pre-pass does not need it — `--print-plan`
/// already walks the purge candidates, so a `removed` capture still plans
/// `files=0` with the scoped path among its candidates, and the scoped
/// `--include` is what clears the scope check for an empty repair plan.
///
/// For the repair captures the repair mode is asked for explicitly, so the
/// run's path is the one the claim is about rather than the one the mode
/// resolver happens to pick. The **staged** tier is the default, and that is
/// what the claim needs: the staged tier keeps every source alive, so the
/// chunks the repair asks for are exactly the chunks the patch says have no
/// local source. The ordered tier is `girpr`'s business, and it is tested on
/// a crafted fixture.
fn mode_args(capture: &Capture) -> Vec<String> {
    if capture.is_purge_only() {
        // `removed`: the files-cleanup without the unit window. No
        // `--max-files` — the repair plan is empty by construction, so the
        // ceiling would be vacuous and `limited=1` would be a lie about it.
        vec!["--purge-only".into()]
    } else {
        vec!["--repair-mode".into(), "inplace".into()]
    }
}

/// Drive one capture end to end and assert the **cross-tool claim**.
///
/// **One run per capture**, always: a `download_bytes` total is only
/// attributable to a single capture.
async fn drive_capture(handle: &SuiteRun, capture: &Capture) {
    let bridge = handle.bridge();
    let bundle = bridge.bundle().clone();
    let scratch = Scratch::new(&bundle, capture);

    // ---- the free pre-pass (`docs/girpr/artifact-bridge.md`, `--print-plan` pre-pass) --------------------------------
    //
    // `--print-plan` returns before `create_dir_all`, so it costs no disk and
    // separates the two failure modes that otherwise arrive tangled in one red
    // run: when `files=1` fails the glob is wrong; when the real run's
    // `download_bytes` fails, the reuse is wrong. The run-mode flag stays
    // off this run (see `mode_args`): `--print-plan` and `--purge-only` are
    // mutually exclusive, and `--print-plan` plans the purge candidates on
    // its own.
    let mut pre = base_args(
        &scratch.game(),
        &bundle,
        bridge.origins(),
        &scratch.pre_log_file(),
    );
    pre.push("--print-plan".into());
    pre.push("--plan-out".into());
    pre.push(scratch.plan_out().display().to_string());
    pre.extend(capture_args(capture));
    let plan = girpr(&pre).await;
    assert_eq!(plan.code, 0, "--print-plan must exit 0\n{}", plan.stderr);
    assert_eq!(
        plan.num("plan", "files"),
        if capture.is_purge_only() { 0 } else { 1 },
        "the scope must select exactly the capture's path ({})\n{}",
        capture.path,
        plan.stdout
    );
    assert_eq!(
        plan.num("plan", "scoped"),
        1,
        "every capture is scoped, `removed` included: a scoped `--include <path>` \
         selects the path in both plans, the repair plan and the purge walk\n{}",
        plan.stdout
    );

    // ---- the real run ---------------------------------------------------
    let mut args = base_args(
        &scratch.game(),
        &bundle,
        bridge.origins(),
        &scratch.log_file(),
    );
    args.extend(capture_args(capture));
    args.extend(mode_args(capture));
    let run = girpr(&args).await;

    // ---- the preconditions ----------------------------------------------
    //
    // These are about the run, not about the patch: without them the
    // comparison below means nothing. A run that degraded but stayed green —
    // an empty reuse map, every chunk downloaded — is exactly what
    // `local_manifest` is there to rule out.
    assert_eq!(
        run.code, 0,
        "{}: exit must be 0\n{}\n{}",
        capture.id, run.stdout, run.stderr
    );
    assert_eq!(run.num("summary", "exit"), 0, "{}", capture.id);
    assert_eq!(
        run.word("summary", "local_manifest"),
        "ok",
        "{}: the local build's manifests must have loaded",
        capture.id
    );
    assert_eq!(run.num("summary", "scoped"), 1, "{}", capture.id);
    assert_eq!(
        run.num("summary", "config_bumped"),
        0,
        "{}: a scoped run deliberately did not put the bytes in place",
        capture.id
    );

    // ---- 1: the bytes are the reference bytes --------------------------
    let target = scratch.game().join(&capture.path);
    if capture.absent_after {
        assert!(
            !target.exists(),
            "{}: {} must be gone after the cleanup",
            capture.id,
            capture.path
        );
        // The cleanup's byte count is a **cross-tool** fact, not `girpr`'s own:
        // the bytes the run deleted are the old file's bytes, and the
        // patchmap states the old file's size. A run that deleted a different
        // number would still have removed the path, and this is what says so.
        assert_eq!(
            run.num("summary", "deleted_extra_bytes"),
            capture.old_size,
            "{}: the cleanup must delete exactly the old side's bytes",
            capture.id
        );
        // And a deletion downloads nothing. The patchmap has no `totals` for
        // this capture — there is no target to patch — so the bundle states
        // the figure as zero and this is where it is checked.
        assert_eq!(
            run.num("summary", "download_bytes"),
            0,
            "{}: a deletion must download nothing",
            capture.id
        );
    } else {
        let bytes = std::fs::read(&target)
            .unwrap_or_else(|e| panic!("{}: read patched {}: {e}", capture.id, capture.path));
        assert_eq!(
            md5hex(&bytes),
            capture.result_md5,
            "{}: the patched file must equal expectations.result_md5",
            capture.id
        );
        assert_eq!(
            bytes.len() as u64,
            capture.new_size,
            "{}: the patched file must be the new side's length",
            capture.id
        );
    }

    // ---- 2: the fetch set is the patch's fetch set ----------------------
    //
    // The load-bearing assertion of the whole suite. The patchmap's `plan[]`
    // says, per chunk, whether the bytes are already in the old file
    // (`REUSE`) or have to come off the network (`FETCH`). The repair asked
    // for exactly the `FETCH` ones — and for **none** of the `REUSE` ones.
    //
    // The negative half is the one that catches a broken reuse path: with an
    // empty reuse map every chunk is fetched, `local_manifest` says
    // `unavailable`, and the byte total is the whole file instead of the
    // patch.
    let asked: BTreeSet<String> = handle.chunk_ids().into_iter().collect();
    let want_fetch: BTreeSet<String> = capture.fetch_set().iter().map(|s| s.to_string()).collect();
    let want_reuse: BTreeSet<String> = capture.reuse_set().iter().map(|s| s.to_string()).collect();
    assert_eq!(
        asked, want_fetch,
        "{}: the chunks asked for must be exactly the ones the patch says have \
         to be fetched",
        capture.id
    );
    let forbidden: Vec<&String> = want_reuse.intersection(&asked).collect();
    assert!(
        forbidden.is_empty(),
        "{}: these ids are in the REUSE set, so they must not have been \
         requested (reuse was broken): {:?}",
        capture.id,
        forbidden
    );

    // ---- 3: the byte total is the patch's byte total --------------------
    if let Some(total) = capture.download_bytes {
        assert_eq!(
            run.num("summary", "download_bytes"),
            total,
            "{}: girpr's download_bytes counts the bytes of files it promoted; the \
             patchmap total is the sum of compressed_size over the chunks with no old-side \
             match, and the two are equal by construction",
            capture.id
        );
    }

    println!(
        "bridge {:<24} plan files={} | run total={} skipped={} repaired={} failed={} \
         dl={} | chunks requested={} (fetch={} reuse={})",
        capture.id,
        plan.num("plan", "files"),
        run.num("summary", "total"),
        run.num("summary", "skipped"),
        run.num("summary", "repaired"),
        run.num("summary", "failed"),
        run.num("summary", "download_bytes"),
        asked.len(),
        want_fetch.len(),
        want_reuse.len(),
    );
}

// ---------------------------------------------------------------------------
// the cases
// ---------------------------------------------------------------------------

/// Drive one named capture.
///
/// The capture is resolved **through the matrix**, not by looking for a
/// patchmap named after it: the matrix is the only place that says which
/// capture answers which class.
///
/// A class the matrix records as **not** answered is a fact rather than a
/// missing prerequisite, so the case stands down out loud. A class the matrix
/// does not mention at all is a **missing prerequisite** and fails: this suite
/// only runs deliberately, so it must never report "checked nothing" as a
/// pass.
async fn drive_named(handle: &SuiteRun, id: &str) {
    let records = &handle.suite.patchmaps;
    let Some(capture) = records.capture_for_class(id).cloned() else {
        match records.matrix_class(id) {
            Some(m) if m.absent_by_record() => {
                println!("{id}: not captured by this bundle — {}", m.reason);
                return;
            }
            Some(m) => panic!(
                "{id}: the matrix records it as not captured but gives no reason ({:?}), \
                 so a case for it cannot be reasoned about",
                m.reason
            ),
            None => panic!(
                "{id}: not in this bundle and not in its matrix (it has: {:?}). \
                 This suite is #[ignore]d because it is expensive and run by hand, so a \
                 missing capture is a failure, not a pass.",
                records
                    .captures
                    .iter()
                    .map(|c| c.id.as_str())
                    .collect::<Vec<_>>()
            ),
        }
    };
    drive_capture(handle, &capture).await;
}

macro_rules! capture_test {
    ($name:ident, $id:literal, $doc:literal) => {
        #[doc = $doc]
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        #[ignore = "expensive: real girpr runs over bundle bytes. Build the verifier with cargo build -p gircap first; then run by hand before any release that changes the repair spec, or when a regression is suspected, with cargo nextest run -p girpr --test artifact_repair_bridge --run-ignored only (its output is visible without --no-capture; the per-case success-output override in .config/nextest.toml names it)"]
        async fn $name() {
            let run = suite_run().await;
            drive_named(&run, $id).await;
        }
    };
}

capture_test!(
    the_identical_capture_fetches_nothing,
    "identical",
    "`identical`: the file on disk is already the target, so the plan is a \
     skip, nothing is fetched, and the byte total is zero."
);

capture_test!(
    the_no_reuse_capture_fetches_the_whole_file,
    "no_reuse",
    "`no_reuse`: no chunk has a local source, so every chunk is fetched and \
     the file is written whole. A path with a space in it, which the \
     `--include` glob has to carry verbatim."
);

capture_test!(
    the_reuse_in_place_capture_fetches_only_what_it_must,
    "reuse_in_place",
    "`reuse_in_place`: the load-bearing reuse case — three chunks, one of \
     them already correct where it belongs and two fetched. The `REUSE` set \
     names the kept chunk, and the run must not ask for it."
);

capture_test!(
    the_reuse_moved_capture_fetches_only_what_it_must,
    "reuse_moved",
    "`reuse_moved`: the load-bearing reuse case at scale — 10 chunks, 8 reused \
     locally and 2 fetched, and the 4 that move go *earlier*. The `REUSE` set \
     names all 8."
);

capture_test!(
    the_added_capture_writes_the_new_file,
    "added",
    "`added`: the path is absent from `game/` and present in the new \
     manifest, so it is created and fetched whole."
);

capture_test!(
    the_removed_capture_purges_the_file,
    "removed",
    "`removed`: no repair, so no byte total — `totals: null`. It gets the \
     `--purge-only` run, and the file is gone afterwards."
);

// ---------------------------------------------------------------------------
// the patch-build route (cheap: a synthetic bundle, no real girpr run)
// ---------------------------------------------------------------------------

/// The Sophon listener answers `getPatchBuild` with an **empty patch build**,
/// not a `getBuild` body (misparsed) and not a 404 (retried). Captures carry no
/// patch-build body, so this synthetic answer is the deliberate decision that
/// keeps the artifact contracts — `SUMMARY`, `PLAN`, `PLAN` JSON and the hit
/// expectations — byte-stable. The hit is recorded like any other API call.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_sophon_listener_serves_an_empty_patch_build_and_logs_it() {
    let guard = TempDir::new("girpr_artifact_bridge", "patch-route");
    let root = guard.to_path_buf();
    std::fs::create_dir_all(root.join("api")).expect("create api/");
    write_json(
        &root.join("MANIFEST.json"),
        &serde_json::json!({
            "schema_version": 2,
            "tool": "gircap",
            "biz": {"id": "hk4e_global"},
            "versions": {
                "old": {"tag": "7.0.0", "build_id": "OLDbuild000001"},
                "new": {"tag": "7.1.0", "build_id": "NEWbuild000001"},
            },
        }),
    );
    for (tag, build) in [("7.0.0", "OLDbuild000001"), ("7.1.0", "NEWbuild000001")] {
        write_json(
            &root.join("api").join(format!("getBuild.{tag}.json")),
            &serde_json::json!({
                "retcode": 0,
                "message": "OK",
                "data": {
                    "build_id": build,
                    "tag": tag,
                    "manifests": [{
                        "category_id": "10016",
                        "matching_field": "game",
                        "manifest": {
                            "id": format!("manifest_test_{tag}"),
                            "checksum": "00000000000000000000000000000000",
                            "compressed_size": "1",
                            "uncompressed_size": "1",
                        },
                        "chunk_download": {
                            "url_prefix": "https://cdn.example/chunks",
                            "url_suffix": ""
                        },
                        "manifest_download": {
                            "url_prefix": "https://cdn.example/manifests",
                            "url_suffix": ""
                        },
                    }],
                },
            }),
        );
    }

    let bridge = Bridge::start(Bundle::open(&root)).await;
    let sophon = bridge.origins().sophon_base.clone();
    let client = reqwest::Client::new();

    // The shape the product POSTs in the plan phase: query-only, no body.
    let response = client
        .post(format!(
            "{sophon}/getPatchBuild?branch=main&package_id=pkg&password="
        ))
        .send()
        .await
        .expect("POST getPatchBuild");
    assert_eq!(response.status().as_u16(), 200);
    let patch_bytes = response.bytes().await.expect("patch-build body");
    let patch: serde_json::Value = serde_json::from_slice(&patch_bytes).expect("patch-build JSON");
    assert_eq!(patch["retcode"], 0);
    assert_eq!(patch["message"], "OK");
    assert_eq!(
        patch["data"]["manifests"]
            .as_array()
            .expect("manifests[]")
            .len(),
        0,
        "a capture has no patch-build body: the answer must carry no delete tags"
    );

    // The existing `getBuild` answer is untouched by the new branch.
    let response = client
        .get(format!(
            "{sophon}/getBuild?branch=main&package_id=pkg&password=&tag=7.1.0"
        ))
        .send()
        .await
        .expect("GET getBuild");
    assert_eq!(response.status().as_u16(), 200);
    let build_bytes = response.bytes().await.expect("build body");
    let build: serde_json::Value = serde_json::from_slice(&build_bytes).expect("build JSON");
    assert_eq!(build["data"]["build_id"], bridge.bundle().new_build);

    let hits = bridge.hits();
    assert!(
        hits.iter()
            .any(|h| h.kind == HitKind::Api && h.id == "getPatchBuild"),
        "the empty answer must still be recorded: {hits:?}"
    );
    assert!(
        hits.iter()
            .any(|h| h.kind == HitKind::Build && h.id == "7.1.0"),
        "a normal getBuild must still be a Build hit: {hits:?}"
    );
}
