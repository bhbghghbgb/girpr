//! `girpr`'s own repair machinery, on crafted inputs.
//!
//! The artifact suite (`tests/artifact_repair_bridge.rs`) exists to prove one thing:
//! that `girpr`'s output is what another repair tool computes. Everything
//! else — which tier the repair picked, which direction it wrote in, whether
//! it trimmed eagerly, whether a per-job RAM shortage demoted it — is
//! **`girpr`'s own business**, and it is tested here, where the inputs are
//! kilobytes and the assertions are exact.
//!
//! # Where the assertions come from
//!
//! The decisions are made by the tool the user runs. Every figure asserted
//! below — the live and the settled byte figures, `local_manifest`, the write
//! accounting, the fetch set — is on the public `Summary` data plane, so the
//! counter-only cases drive `girpr::run` in-process and read the very
//! `summary_record` the binary renders. The decisions that used to live only
//! in the log (write direction, salvage figures, trim timing, tier choice,
//! chunk accounting) are now on the in-process `RepairDiagnostics` surface,
//! so those cases run the library too and assert on the values rather than
//! on log prose. One case still runs the real binary and reads its **trace
//! log**: a file log is a process-level artifact, and that one smoke also
//! keeps the deprecated `--io-threads` alias alive in this suite. `--output
//! json` and the flag wiring are pinned in `cli_contract.rs`.
//!
//! The server is the mock in `tests/common`: a local HYP + Sophon on
//! `127.0.0.1`, no external network. The fixtures are described rather than
//! hardcoded (`FixtureSpec`), so a shape is a **description** and the cost of
//! a case is the size of the description.
//!
//! # What is here
//!
//! | decision | case |
//! |---|---|
//! | D1 skip | an intact file is planned, skipped and never touched |
//! | D2 kept / copied / fetched | the three chunk outcomes and the exact fetch set |
//! | D3 tier | staged, ordered-by-mode and banded-over-cap agree on the file |
//! | D4 direction | a uniform up-shift, a uniform down-shift, a mixed shift, a tie |
//! | D5 trim | eager, deferred, and "the file does not shrink" |
//! | D6 growth | the file grows and only the growth is written |
//! | D7 mode | `inplace` / `temp` / `discard` agree on the bytes |
//! | D8 resume | the in-place path re-verifies and continues |
//! | D9 a malformed manifest | a hole in the coverage, a body that is not a zstd frame, a digest no payload can match, a size that lies |
//!
//! The four facts the artifact driver asserts on every capture: the live and
//! the settled figures agree, `local_manifest` says `ok` or `unavailable`,
//! the scope contains the run, and the trace log's download records agree
//! with the server's request log.

// Tests assert with `unwrap`/`expect`; the lint is for code a user runs.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use crate::common::{
    ChunkSpec, FileSpec, FixtureSpec, Lies, MockOpts, MockServer, build_fixture_spec, ctx_for,
    field, lay_out, md5hex, scope, set_mtime, stamp_ago, stamp_ahead, temp_dir,
};
use girpr::test_support::{
    ManifestKind, RepairDiagnostics, persistent_dispatch, persistent_override, summary_record,
    take_repair_diagnostics,
};
use girpr::{RunExit, Summary};
use girpr_loopback_mock::{Reply, ScriptedServer};
use girpr_repair_policy::RepairMode;
use girpr_tempdir::TempDir;

// ---------------------------------------------------------------------------
// the harness
// ---------------------------------------------------------------------------

/// The file-log level the one binary smoke asks for.
///
/// The per-chunk download records parsed by [`downloaded_chunks`] are emitted
/// at `trace`, so the smoke has to opt into it. Every other case now reads
/// structured diagnostics in-process and writes no log file at all.
#[derive(Clone, Copy)]
enum LogLevel {
    Trace,
}

impl LogLevel {
    fn as_str(self) -> &'static str {
        match self {
            LogLevel::Trace => "trace",
        }
    }
}

/// One `girpr` invocation's result, for the single binary smoke.
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
    /// Where the run's log file was written. Read lazily via [`Run::log`].
    log_path: PathBuf,
    log_cache: OnceLock<String>,
}

impl Run {
    /// The run's log file contents, read at most once per `Run`.
    fn log(&self) -> &str {
        self.log_cache
            .get_or_init(|| std::fs::read_to_string(&self.log_path).unwrap_or_default())
    }
}

/// The data-plane result of a case that drives the library in-process.
///
/// This is the in-process counterpart of [`Run`]: it holds the one `SUMMARY`
/// line the binary would have printed (rendered from the public [`Summary`] by
/// [`summary_record`]), the exit code, and the structured decisions the run
/// recorded. It deliberately has no `log()`: the one case that asserts on the
/// trace log uses [`Rig::run_at_level`] instead. The `event` argument on
/// [`LibRun::num`]/[`LibRun::word`] is kept so converted cases can keep their
/// counter assertions verbatim — there is only one record here, the terminal
/// `SUMMARY`.
struct LibRun {
    code: i32,
    stdout: String,
    stderr: String,
    diag: RepairDiagnostics,
    /// The peak RAM held at once, the figure `SUMMARY peak_mem_budget_bytes=`
    /// reports.
    peak_mem_budget: u64,
}

impl LibRun {
    fn new(summary: &Summary, code: RunExit, diag: RepairDiagnostics) -> Self {
        Self {
            code: code.code(),
            stdout: summary_record(summary, code.code()).text(),
            stderr: String::new(),
            diag,
            peak_mem_budget: summary.peak_mem_budget_bytes(),
        }
    }

    fn num(&self, _event: &str, key: &str) -> u64 {
        field(&self.stdout, key)
    }

    fn word(&self, _event: &str, key: &str) -> String {
        crate::common::field_token(&self.stdout, key)
            .unwrap_or_else(|| panic!("no {key} in {}", self.stdout))
            .to_string()
    }
}

/// The value of a value-taking flag in a [`Rig::run_lib`] argument list.
fn flag_value<'a>(flags: &[&'a str], at: usize) -> &'a str {
    flags
        .get(at + 1)
        .copied()
        .unwrap_or_else(|| panic!("flag {} needs a value", flags[at]))
}

/// A scratch install and the mock that serves it.
struct Rig {
    mock: MockServer,
    dir: TempDir,
    /// Somewhere for the trace log, **outside** the install: the install's
    /// tree is what the scope assertions compare, and a log file appearing in
    /// it would look like the run added a file. Created lazily so only the one
    /// binary smoke pays for a log temp tree.
    logs: OnceLock<TempDir>,
    /// How many runs this rig has made, so each gets its own trace log.
    runs: std::sync::atomic::AtomicU64,
}

impl Rig {
    /// A rig over the given fixture, with the mock's default answers.
    async fn start(spec: &FixtureSpec) -> Self {
        Self::start_with(spec, MockOpts::default()).await
    }

    async fn start_with(spec: &FixtureSpec, opts: MockOpts) -> Self {
        let mock = MockServer::start(build_fixture_spec(spec), opts).await;
        let dir = temp_dir("machinery");
        // The description's bytes on disk are the install's starting state.
        for (rel, bytes) in &spec.disk {
            crate::common::write_game_file(&dir, rel, bytes);
        }
        Rig {
            mock,
            dir,
            logs: OnceLock::new(),
            runs: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// The scratch install's root.
    fn game(&self) -> PathBuf {
        self.dir.to_path_buf()
    }

    /// Write a file into the scratch install.
    fn write(&self, rel: &str, bytes: &[u8]) {
        crate::common::write_game_file(&self.dir, rel, bytes);
    }

    /// Read a file out of the scratch install.
    fn read(&self, rel: &str) -> Vec<u8> {
        crate::common::read_game_file(&self.dir, rel)
            .unwrap_or_else(|| panic!("{rel} is not there"))
    }

    /// Say that the install is at the local build, so the local manifest is
    /// fetched and the chunk reuse map is not empty.
    fn at_local_version(&self) {
        std::fs::write(
            self.dir.join("config.ini"),
            format!("[General]\ngame_version={}\n", crate::common::LOCAL_TAG),
        )
        .expect("write config.ini");
    }

    /// Run the real binary, writing a trace log file. This is the suite's one
    /// process-level smoke: the per-chunk download records are a log artifact,
    /// and `--io-threads` (the deprecated alias for `--jobs`) is exercised
    /// here so the integration suite still covers it.
    async fn run_at_level(&self, level: LogLevel, args: &[&str]) -> Run {
        let n = self.runs.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let log = self
            .logs
            .get_or_init(|| temp_dir("machinery_log"))
            .join(format!("girpr-{n}.log"));
        let mut all: Vec<String> = vec![
            "--game-path".into(),
            self.game().display().to_string(),
            "--biz".into(),
            "hk4e_global".into(),
            "--hyp-base".into(),
            self.mock.hyp_base.clone(),
            "--sophon-base".into(),
            self.mock.sophon_base.clone(),
            "--io-threads".into(),
            "1".into(),
            "--output".into(),
            "json".into(),
            "--log-file".into(),
            log.display().to_string(),
            // The log file's own level, which is a knob of its own: `--log-level`
            // would only change the console. The per-chunk download records
            // this smoke reads are emitted at `trace`.
            "--log-file-level".into(),
            level.as_str().into(),
        ];
        all.extend(args.iter().map(|s| s.to_string()));
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_girpr"));
        cmd.env_clear();
        for (k, v) in crate::common::cleared_spawn_envs(std::env::vars_os(), &[]) {
            cmd.env(k, v);
        }
        let out = cmd.args(&all).output().await.expect("spawn girpr");
        crate::common::remove_run_lock_for_args(&all);
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        Run {
            code: out.status.code().expect("process must exit normally"),
            stdout,
            stderr,
            log_path: log,
            log_cache: OnceLock::new(),
        }
    }

    /// Drive `girpr::run` in-process and return the `SUMMARY` a binary run
    /// would have printed together with the structured decisions it made.
    ///
    /// The install, biz, endpoint overrides and single job mirror what
    /// [`Rig::run_at_level`] spells on the command line; only the flags the
    /// cases use are mapped onto the public fields of a `RunCtx`. No process
    /// is spawned and no log file is written; the decisions the run used to
    /// report only in its log are read from its `RepairDiagnostics`.
    async fn run_lib(&self, flags: &[&str]) -> LibRun {
        let mut ctx = ctx_for(self.game(), &self.mock, 1);
        let mut i = 0;
        while i < flags.len() {
            let flag = flags[i];
            match flag {
                "--scan" => ctx.scan = true,
                "--fail-fast" => ctx.fail_fast = true,
                "--chunk-window" => {
                    ctx.chunk_window = flag_value(flags, i).parse().expect("chunk window");
                    i += 1;
                }
                "--repair-mode" => {
                    ctx.repair_mode = match flag_value(flags, i) {
                        "auto" => RepairMode::Auto,
                        "inplace" => RepairMode::Inplace,
                        "temp" => RepairMode::Temp,
                        "discard" => RepairMode::Discard,
                        other => panic!("unknown repair mode {other}"),
                    };
                    ctx.repair_mode_explicit = true;
                    i += 1;
                }
                "--jobs" => {
                    ctx.jobs = flag_value(flags, i).parse().expect("jobs");
                    i += 1;
                }
                "--max-global-mem-budget-bytes" | "--max-mem-budget-bytes" => {
                    ctx.limits.global_mem_budget_bytes = Some(
                        flag_value(flags, i)
                            .parse()
                            .expect("global memory budget bytes"),
                    );
                    i += 1;
                }
                "--max-job-mem-budget-bytes" => {
                    ctx.limits.job_mem_budget_bytes = Some(
                        flag_value(flags, i)
                            .parse()
                            .expect("per-job memory budget bytes"),
                    );
                    i += 1;
                }
                "--max-write-bytes" => {
                    ctx.limits.write_bytes =
                        Some(flag_value(flags, i).parse().expect("write bytes"));
                    i += 1;
                }
                "--max-download-bytes" => {
                    ctx.limits.download_bytes =
                        Some(flag_value(flags, i).parse().expect("download bytes"));
                    i += 1;
                }
                "--include" => {
                    ctx.path_scope = scope(&[flag_value(flags, i)], &[]);
                    i += 1;
                }
                other => panic!("run_lib does not map flag {other}"),
            }
            i += 1;
        }
        let _ = take_repair_diagnostics();
        let (summary, code) = crate::common::run(ctx).await.expect("in-process run");
        LibRun::new(&summary, code, take_repair_diagnostics())
    }
}

/// The chunk ids a trace log records as **downloaded**.
///
/// Only the two download records are matched, never the bare id: a reused
/// chunk is logged too (`reuse slice md5 ok -> copy chunk=<id>`), so a
/// substring search for an id finds it in the "reused it" line and
/// false-positives.
fn downloaded_chunks(log: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for line in log.lines() {
        for marker in ["chunk downloaded ", "no local reuse candidate -> download "] {
            let Some(at) = line.find(marker) else {
                continue;
            };
            let rest = &line[at + marker.len()..];
            let Some(id) = rest.strip_prefix("chunk=") else {
                continue;
            };
            let id = id.split_whitespace().next().unwrap_or_default();
            if !id.is_empty() {
                out.insert(id.to_string());
            }
        }
    }
    out
}

/// Every file under the install as `rel -> (bytes, md5)`, `/`-separated.
///
/// MD5 rather than length alone, because "untouched" has to mean
/// *byte-identical*: a run that rewrote a file to the same length would
/// otherwise pass.
fn snapshot(game: &Path) -> BTreeMap<String, (u64, String)> {
    fn walk(dir: &Path, base: &Path, out: &mut BTreeMap<String, (u64, String)>) {
        for entry in
            std::fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        {
            let entry = entry.expect("read dir entry");
            let path = entry.path();
            if entry.file_type().expect("file type").is_dir() {
                walk(&path, base, out);
                continue;
            }
            let rel = path
                .strip_prefix(base)
                .expect("under the base")
                .to_string_lossy()
                .replace('\\', "/");
            let bytes = std::fs::read(&path).expect("read file");
            out.insert(rel, (bytes.len() as u64, md5hex(&bytes)));
        }
    }
    let mut out = BTreeMap::new();
    walk(game, game, &mut out);
    out
}

// ---------------------------------------------------------------------------
// the shapes
// ---------------------------------------------------------------------------

/// One chunk: `size` bytes of `fill`, at `offset`.
fn chunk(id: &str, fill: u8, size: usize, offset: i64) -> ChunkSpec {
    ChunkSpec::new(id, vec![fill; size], offset)
}

/// `n` chunks of `size` bytes, the `i`-th holding the byte `base + i`.
fn run_of(prefix: &str, n: usize, size: usize, base: u8) -> Vec<ChunkSpec> {
    (0..n)
        .map(|i| {
            chunk(
                &format!("{prefix}{i}"),
                base + i as u8,
                size,
                (i * size) as i64,
            )
        })
        .collect()
}

/// A uniform **downward** shift: every source sits **after** its
/// destination, so the ascending order keeps all of them and the descending
/// one keeps none.
///
/// ```text
///   old:  [0,64)=A   [64,128)=B
///   new:  [0,64)=B   [64,128)=C
/// ```
fn shift_down(size: usize) -> FixtureSpec {
    let a = 0x40u8;
    let old = vec![
        chunk("old_a", a, size, 0),
        chunk("old_b", a + 1, size, size as i64),
    ];
    let new = vec![
        chunk("new_b", a + 1, size, 0),
        chunk("new_c", a + 2, size, size as i64),
    ];
    FixtureSpec::new(vec![FileSpec::new("game/shift.dat", new)])
        .with_old(vec![FileSpec::new("game/shift.dat", old.clone())])
        .with_disk("game/shift.dat", lay_out(&old))
}

/// A uniform **upward** shift: every source sits **before** its
/// destination, so the descending order keeps all of them and the ascending
/// one keeps none.
///
/// ```text
///   old:  [0,64)=A   [64,128)=B
///   new:  [0,64)=C   [64,128)=A
/// ```
fn shift_up(size: usize) -> FixtureSpec {
    let a = 0x50u8;
    let old = vec![
        chunk("old_a", a, size, 0),
        chunk("old_b", a + 1, size, size as i64),
    ];
    let new = vec![
        chunk("new_c", a + 2, size, 0),
        chunk("new_a", a, size, size as i64),
    ];
    FixtureSpec::new(vec![FileSpec::new("game/shift.dat", new)])
        .with_old(vec![FileSpec::new("game/shift.dat", old.clone())])
        .with_disk("game/shift.dat", lay_out(&old))
}

/// A mixed shift: `n_down` chunks move **down** and `n_up` move **up**, so
/// neither write order keeps every source and the ordered tier has to fetch
/// the ones it cannot salvage.
///
/// The new file is the old one rotated by `n_up`: the first `n_down` chunks
/// come from *later* in the old file (their source is after their
/// destination) and the last `n_up` from *earlier* (their source is before).
///
/// With `n_down = 20` and `n_up = 3` the ratio is far more lopsided than a
/// real game file's, and the rule's answer is unambiguous.
fn mixed_shift(n_down: usize, n_up: usize, size: usize) -> FixtureSpec {
    let total = n_down + n_up;
    let old = run_of("old_", total, size, 0x60);
    let payloads: Vec<Vec<u8>> = old.iter().map(|c| c.payload.clone()).collect();
    let new: Vec<ChunkSpec> = (0..total)
        .map(|j| {
            let src = (n_up + j) % total;
            ChunkSpec::new(
                &format!("new_{j}"),
                payloads[src].clone(),
                (j * size) as i64,
            )
        })
        .collect();
    FixtureSpec::new(vec![FileSpec::new("game/mixed.dat", new)])
        .with_old(vec![FileSpec::new("game/mixed.dat", old.clone())])
        .with_disk("game/mixed.dat", lay_out(&old))
}

// ---------------------------------------------------------------------------
// D1 — the skip branch
// ---------------------------------------------------------------------------

/// An intact file is **planned**, **skipped**, and **not touched**.
///
/// The file is the target's own bytes, so the whole-file MD5 matches and the
/// repair has nothing to do. The load-bearing part is the negative: nothing
/// was fetched, and the bytes on disk are the bytes that were there before.
#[tokio::test]
async fn an_intact_file_is_planned_skipped_and_never_touched() {
    let spec = FixtureSpec::new(vec![FileSpec::new(
        "game/intact.dat",
        vec![chunk("c0", 0x41, 64, 0), chunk("c1", 0x42, 64, 64)],
    )]);
    let rig = Rig::start(&spec).await;
    let want = lay_out(&spec.new[0].chunks);
    rig.write("game/intact.dat", &want);

    let run = rig.run_lib(&["--scan"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(run.num("summary", "total"), 1, "it is planned");
    assert_eq!(run.num("summary", "skipped"), 1);
    assert_eq!(run.num("summary", "repaired"), 0);
    assert_eq!(run.num("summary", "download_bytes"), 0);
    assert!(
        rig.mock.chunk_hits().is_empty(),
        "nothing may be downloaded: {:?}",
        rig.mock.chunk_hits()
    );
    // The file is byte-identical: not rewritten, not touched.
    assert_eq!(rig.read("game/intact.dat"), want);
    // And the scan agrees: no chunk is damaged.
    assert_eq!(run.num("summary", "damaged_chunks"), 0);
}

// ---------------------------------------------------------------------------
// D2 — kept, copied, fetched
// ---------------------------------------------------------------------------

/// The three chunk outcomes, and the exact set of chunk ids requested.
///
/// One file, three chunks:
/// - **kept** — already correct where it belongs, so it is not written;
/// - **copied** — its bytes live elsewhere in the file, so they are moved;
/// - **fetched** — no usable local source, so it comes off the network.
///
/// The fetch set is the assertion: exactly one chunk id is asked for.
#[tokio::test]
async fn the_chunk_outcomes_are_kept_copied_and_fetched() {
    // new:  [0,64)=K   [64,128)=M   [128,192)=F
    // old:  [0,64)=X   [64,128)=K   [192,256)=M
    //
    // `K` is already correct where it belongs (kept), `M`'s source is at 192
    // (copied), and `F` has no source at all (fetched).
    let size = 64usize;
    let old = vec![
        chunk("old_x", 0x71, size, 0),
        chunk("old_k", 0x72, size, size as i64),
        chunk("old_m", 0x73, size, 3 * size as i64),
    ];
    let new = vec![
        chunk("new_k", 0x72, size, 0),
        chunk("new_m", 0x73, size, size as i64),
        chunk("new_f", 0x74, size, 2 * size as i64),
    ];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/three.dat", new)])
        .with_old(vec![FileSpec::new("game/three.dat", old.clone())]);
    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    // The disk holds the old file, with the kept chunk already in place.
    rig.write("game/three.dat", &lay_out(&old));

    let run = rig.run_lib(&["--scan", "--repair-mode", "inplace"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(run.num("summary", "repaired"), 1);
    assert_eq!(
        rig.mock.chunk_hits(),
        vec!["new_f".to_string()],
        "exactly the chunk with no local source is fetched"
    );
    // The file is the target's bytes.
    assert_eq!(rig.read("game/three.dat"), lay_out(&spec.new[0].chunks));
}

/// One file with many disjoint chunks and no local reuse: every chunk is a
/// download. The staged tier fetches and decodes them in a bounded window and
/// writes each at its own offset through its own handle. Overlapping the work
/// must not change the assembled bytes or the fetch set — `run_lib` uses one
/// job, so any overlap here is within the file, not across files.
#[tokio::test]
async fn a_disjoint_file_is_repaired_byte_exactly_through_the_fetch_window() {
    let chunks = run_of("win_", 8, 4096, 0x41);
    let spec = FixtureSpec::new(vec![FileSpec::new("game/window.dat", chunks.clone())]);
    let rig = Rig::start(&spec).await;
    // Nothing on disk and no local manifest: all eight chunks are downloads.
    let want = lay_out(&chunks);

    let run = rig.run_lib(&["--repair-mode", "inplace"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(run.num("summary", "repaired"), 1);
    assert_eq!(
        rig.mock.chunk_hits().into_iter().collect::<BTreeSet<_>>(),
        chunks.iter().map(|c| c.id.clone()).collect::<BTreeSet<_>>(),
        "every chunk was fetched, in whatever order the window finished"
    );
    assert_eq!(
        rig.read("game/window.dat"),
        want,
        "the windowed writes land at the same offsets as the sequential path"
    );
}

/// A raised window is an explicit opt-in and must not change the bytes. The
/// handles are pooled per slot, so a wider window means more reusable handles,
/// not more writes to the same range.
#[tokio::test]
async fn a_raised_chunk_window_writes_the_same_bytes() {
    let chunks = run_of("wide_", 12, 2048, 0x51);
    let spec = FixtureSpec::new(vec![FileSpec::new("game/wide.dat", chunks.clone())]);
    let rig = Rig::start(&spec).await;
    let want = lay_out(&chunks);

    let run = rig
        .run_lib(&["--repair-mode", "inplace", "--chunk-window", "8"])
        .await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(run.num("summary", "repaired"), 1);
    assert_eq!(
        rig.mock.chunk_hits().into_iter().collect::<BTreeSet<_>>(),
        chunks.iter().map(|c| c.id.clone()).collect::<BTreeSet<_>>(),
    );
    assert_eq!(rig.read("game/wide.dat"), want);
}

/// Whether a fixture's mtime carries the age the reuse guard needs.
///
/// A named type rather than a `bool`: a call site has to handle the
/// [`Unrepresentable`](MtimeAge::Unrepresentable) arm instead of discarding
/// it, because running with a younger stamp would stop exercising the guarded
/// reuse without saying so.
#[must_use]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MtimeAge {
    /// The file carries the requested age.
    Aged,
    /// The host clock cannot represent a stamp that old; skip the case.
    Unrepresentable,
}

/// Age a fixture file's mtime well past the reuse guard's coarse-tick window,
/// so a `--scan` run can still exercise the guarded plan-scan reuse.
///
/// Returns [`MtimeAge::Unrepresentable`] when the host clock cannot represent
/// a stamp that old. The caller must then skip the case.
fn age_mtime(path: &Path) -> MtimeAge {
    let Some(stamp) = stamp_ago(Duration::from_secs(24 * 60 * 60)) else {
        return MtimeAge::Unrepresentable;
    };
    set_mtime(path, stamp);
    MtimeAge::Aged
}

/// A `--scan` repair and an unscanned repair of the same damage are the same
/// repair: same bytes, same exit code, and the same chunk accounting.
///
/// The scan only changes where the in-place writer gets its verdicts. When the
/// file has not changed since the plan phase, the guarded reuse must be
/// invisible: the file, the counters, and the per-file stats all have to match
/// the run that read the file itself.
#[tokio::test]
async fn a_scanned_repair_and_an_unscanned_repair_agree() {
    let size = 64usize;
    let old = vec![
        chunk("old_x", 0x71, size, 0),
        chunk("old_k", 0x72, size, size as i64),
        chunk("old_m", 0x73, size, 3 * size as i64),
    ];
    let new = vec![
        chunk("new_k", 0x72, size, 0),
        chunk("new_m", 0x73, size, size as i64),
        chunk("new_f", 0x74, size, 2 * size as i64),
    ];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/parity.dat", new)])
        .with_old(vec![FileSpec::new("game/parity.dat", old.clone())])
        .with_disk("game/parity.dat", lay_out(&old));

    let args = ["--repair-mode", "inplace", "--max-write-bytes", "1048576"];

    let scanned_rig = Rig::start(&spec).await;
    scanned_rig.at_local_version();
    let MtimeAge::Aged = age_mtime(&scanned_rig.game().join("game/parity.dat")) else {
        eprintln!(
            "skipping a_scanned_repair_and_an_unscanned_repair_agree: the host clock \
             cannot represent a stamp a day old"
        );
        return;
    };
    let mut scanned_args = vec!["--scan"];
    scanned_args.extend_from_slice(&args);
    let scanned = scanned_rig.run_lib(&scanned_args).await;

    let plain_rig = Rig::start(&spec).await;
    plain_rig.at_local_version();
    let plain = plain_rig.run_lib(&args).await;

    assert_eq!(scanned.code, 0, "{}\n{}", scanned.stdout, scanned.stderr);
    assert_eq!(
        scanned.code, plain.code,
        "the scan must not change the exit code"
    );
    assert_eq!(
        snapshot(&scanned_rig.game()),
        snapshot(&plain_rig.game()),
        "the two runs must leave the same bytes on disk"
    );
    for key in [
        "total",
        "skipped",
        "repaired",
        "failed",
        "download_bytes",
        "write_bytes",
        "kept_bytes",
    ] {
        assert_eq!(
            scanned.num("summary", key),
            plain.num("summary", key),
            "SUMMARY {key} must not depend on where the scan came from"
        );
    }
    // The chunk fields are `Option` and are only populated on the in-place
    // success path. If neither run repaired a file in place both sides are
    // `None` and the parity check below passes vacuously, so require the
    // precondition first — the structured form of the old "repaired in place"
    // log-line guard.
    assert!(
        scanned.diag.chunks_total.is_some(),
        "the scanned run must repair a file in place before its chunk stats can be compared"
    );
    assert!(
        plain.diag.chunks_total.is_some(),
        "the plain run must repair a file in place before its chunk stats can be compared"
    );
    assert_eq!(
        (
            scanned.diag.chunks_total,
            scanned.diag.chunks_kept,
            scanned.diag.chunks_reused,
            scanned.diag.chunks_downloaded,
        ),
        (
            plain.diag.chunks_total,
            plain.diag.chunks_kept,
            plain.diag.chunks_reused,
            plain.diag.chunks_downloaded,
        ),
        "the per-file chunk accounting must be identical"
    );
    assert!(
        scanned.diag.plan_scan_reused,
        "the scanned run must take the guarded reuse on an unchanged file"
    );
}

/// A file changed **after** the plan scan is read again instead of being
/// skipped from the stale verdict.
///
/// The plan scans both files. `a_first.dat` is missing, so repairing it fetches
/// a chunk; the mock changes `z_target.dat` just before serving that first
/// chunk body, which is after the scan and before the loop reaches the target.
/// The plan's verdict for the target said "intact", so a writer that trusted it
/// would skip the file and leave the damage in place. The fresh read must
/// notice the change and repair the bytes.
///
/// The target is aged before the run so its plan verdict is otherwise eligible
/// for the guarded reuse. The hook then moves its mtime well away from the
/// recorded one after the rewrite: a same-size write alone can land in the same
/// coarse timestamp tick, which would leave the guard with only the age check
/// to reject the verdict rather than the change itself.
#[tokio::test]
async fn a_file_changed_after_the_plan_scan_is_read_again() {
    let size = 64usize;
    let want = lay_out(&[chunk("target", 0x42, size, 0)]);
    let spec = FixtureSpec::new(vec![
        FileSpec::new("game/a_first.dat", vec![chunk("first", 0x41, size, 0)]),
        FileSpec::new("game/z_target.dat", vec![chunk("target", 0x42, size, 0)]),
    ])
    .with_disk("game/z_target.dat", want.clone());

    // The path is filled in after the rig exists; the hook cannot run before
    // the first chunk request, which is after `run` starts.
    let target_path = std::sync::Arc::new(std::sync::Mutex::new(None::<PathBuf>));
    let hook_path = std::sync::Arc::clone(&target_path);
    let Some(changed_stamp) = stamp_ago(Duration::from_secs(2 * 24 * 60 * 60)) else {
        eprintln!(
            "skipping a_file_changed_after_the_plan_scan_is_read_again: the host clock \
             cannot represent a stamp two days old"
        );
        return;
    };
    let opts = MockOpts {
        on_first_chunk: Some(std::sync::Arc::new(move || {
            let path = hook_path
                .lock()
                .expect("hook path lock")
                .clone()
                .expect("the test sets the path before the run");
            std::fs::write(&path, vec![0x5Au8; size]).expect("damage the target");
            // A stamp far from the aged one the plan scanned, so the guard sees
            // a different file on every filesystem, including one that only
            // advances mtimes once per coarse tick. Both stamps are relative to
            // the current clock.
            set_mtime(&path, changed_stamp);
        })),
        ..Default::default()
    };

    let rig = Rig::start_with(&spec, opts).await;
    *target_path.lock().expect("hook path lock") = Some(rig.game().join("game/z_target.dat"));
    let MtimeAge::Aged = age_mtime(&rig.game().join("game/z_target.dat")) else {
        eprintln!(
            "skipping a_file_changed_after_the_plan_scan_is_read_again: the host clock \
             cannot represent a stamp a day old"
        );
        return;
    };

    let run = rig.run_lib(&["--scan"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(
        run.num("summary", "repaired"),
        2,
        "the changed file must not be skipped"
    );
    assert_eq!(
        rig.read("game/z_target.dat"),
        want,
        "the changed bytes must be repaired from a fresh read"
    );
}

/// The age half of the reuse guard, as the complement of the test above: the
/// file changes after the plan scan while its mtime stays exactly the recorded
/// one.
///
/// The target is stamped after any scan start in the run, so the age rule
/// cannot be satisfied. The hook rewrites the bytes and restores that same
/// stamp, leaving length and mtime equal: only the age rule can reject the
/// plan verdict. A writer that omitted it would reuse the intact verdict and
/// skip the damaged file.
#[tokio::test]
async fn a_file_changed_after_the_plan_scan_is_read_again_without_an_mtime_change() {
    let size = 64usize;
    let want = lay_out(&[chunk("target", 0x42, size, 0)]);
    let spec = FixtureSpec::new(vec![
        FileSpec::new("game/a_first.dat", vec![chunk("first", 0x41, size, 0)]),
        FileSpec::new("game/z_target.dat", vec![chunk("target", 0x42, size, 0)]),
    ])
    .with_disk("game/z_target.dat", want.clone());

    let target_path = std::sync::Arc::new(std::sync::Mutex::new(None::<PathBuf>));
    let hook_path = std::sync::Arc::clone(&target_path);
    let opts = MockOpts {
        on_first_chunk: Some(std::sync::Arc::new(move || {
            let path = hook_path
                .lock()
                .expect("hook path lock")
                .clone()
                .expect("the test sets the path before the run");
            // The plan scan recorded this stamp; preserve it across the
            // rewrite so only the age rule can reject the verdict.
            let stamp = std::fs::metadata(&path)
                .expect("stat the target before damaging it")
                .modified()
                .expect("the target has a modification time");
            std::fs::write(&path, vec![0x5Au8; size]).expect("damage the target");
            set_mtime(&path, stamp);
        })),
        ..Default::default()
    };

    let rig = Rig::start_with(&spec, opts).await;
    let target = rig.game().join("game/z_target.dat");
    *target_path.lock().expect("hook path lock") = Some(target.clone());
    // Later than the scan start, so the age rule refuses the plan verdict
    // rather than the mtime comparison. Relative to the clock, like
    // `stamp_ago` and `stamp_ahead`: a fixed future epoch stops being future
    // once a host's clock passes it, and the age rule would then accept the
    // verdict.
    let Some(ahead) = stamp_ahead(Duration::from_secs(3600)) else {
        eprintln!(
            "skipping a_file_changed_after_the_plan_scan_is_read_again_without_an_mtime_change: \
             the host clock cannot represent a stamp an hour ahead"
        );
        return;
    };
    set_mtime(&target, ahead);

    let run = rig.run_lib(&["--scan"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(
        run.num("summary", "repaired"),
        2,
        "an unchanged mtime must not make the writer skip a changed file"
    );
    assert_eq!(
        rig.read("game/z_target.dat"),
        want,
        "the changed bytes must be repaired from a fresh read"
    );
}

/// With no local manifest the reuse map is empty, so **every** chunk is
/// fetched — the other side of the same boundary.
///
/// The two cases together are the reuse claim: the fetch set is exactly the
/// set of chunks that had no usable local source.
#[tokio::test]
async fn without_a_local_manifest_every_chunk_is_fetched() {
    let spec = FixtureSpec::new(vec![FileSpec::new(
        "game/three.dat",
        vec![
            chunk("new_k", 0x72, 64, 0),
            chunk("new_m", 0x73, 64, 64),
            chunk("new_f", 0x74, 64, 128),
        ],
    )]);
    let rig = Rig::start(&spec).await;
    rig.write("game/three.dat", &[0u8; 192]);

    let run = rig.run_lib(&["--scan"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(
        rig.mock.chunk_hits().into_iter().collect::<BTreeSet<_>>(),
        ["new_k", "new_m", "new_f"]
            .into_iter()
            .map(String::from)
            .collect::<BTreeSet<_>>(),
        "with no reuse map every chunk downloads, in whatever order the window finishes"
    );
    assert_eq!(rig.read("game/three.dat"), lay_out(&spec.new[0].chunks));
}

// ---------------------------------------------------------------------------
// D3 — the tier
// ---------------------------------------------------------------------------

/// Both tiers produce the **same file**, in three sub-runs.
///
/// - **staged** — the bytes that move are held in RAM, so every source
///   survives;
/// - **banded at zero, by mode** — `--max-global-mem-budget-bytes 0` stages nothing at all
///   (the banded planner at budget 0). This
///   case stays on the *global* flag on purpose: it is the compatibility pin
///   for S§R7, where a zero pool still means "stage nothing";
/// - **banded by shortage** — a nonzero budget too small for the payload.
///   This case pins S§R6 with `J_eff = G` (only the global flag set): the
///   tier decision alone bands the file within the cap (no pool contention
///   is involved).
///
/// The tier is a choice of *how* to get there, so the file must not depend
/// on it.
#[tokio::test]
async fn both_tiers_produce_the_same_file_in_three_runs() {
    // A uniform downward shift: the ascending order keeps every source, so
    // the zero-budget tier fetches the same single chunk the staged tier does.
    let spec = shift_down(64);
    let want = lay_out(&spec.new[0].chunks);

    // Staged: the default, with a budget the payload fits. Every sub-run
    // drives the library in-process; the banded one reads its decision from
    // the structured record rather than from the log.
    let staged = Rig::start(&spec).await;
    staged.at_local_version();
    let run = staged
        .run_lib(&["--max-global-mem-budget-bytes", "1048576"])
        .await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(staged.read("game/shift.dat"), want);
    assert_eq!(
        run.num("summary", "peak_mem_budget_bytes"),
        64,
        "the one chunk that has to move was staged"
    );
    assert_eq!(
        run.diag.chunk_staged_files, 1,
        "the staged arm dispatched Staged"
    );
    assert_eq!(run.diag.chunk_banded_files, 0);

    // Banded at zero, by mode: stage nothing at all. Also counter/file-bytes only.
    let by_mode = Rig::start(&spec).await;
    by_mode.at_local_version();
    let run = by_mode
        .run_lib(&["--max-global-mem-budget-bytes", "0"])
        .await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(by_mode.read("game/shift.dat"), want);
    assert_eq!(
        run.num("summary", "peak_mem_budget_bytes"),
        0,
        "nothing was staged"
    );
    assert_eq!(
        (run.diag.chunk_staged_files, run.diag.chunk_banded_files),
        (0, 1),
        "the zero mode dispatches Banded at budget 0"
    );

    // Banded by shortage: the per-job budget (J_eff = G = 16) is short of
    // the 64-byte payload. The planner live-copies the one sourceful chunk
    // (salvaged 1 of 1 sourceful bad chunks, ascending) and downloads the
    // source-less one, so the planned peak is exactly 0 - within the cap.
    let by_banded = Rig::start(&spec).await;
    by_banded.at_local_version();
    let run = by_banded
        .run_lib(&["--max-global-mem-budget-bytes", "16"])
        .await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(by_banded.read("game/shift.dat"), want);
    assert_eq!(
        run.num("summary", "peak_mem_budget_bytes"),
        0,
        "a sub-cap chunk live-copies: the planned peak charges nothing"
    );
    assert_eq!(
        (run.diag.chunk_staged_files, run.diag.chunk_banded_files),
        (0, 1),
        "the over-cap file dispatched Banded, not Staged"
    );
    assert_eq!(
        run.diag.ascending,
        Some(true),
        "banded direction, ascending"
    );
    assert_eq!(
        run.diag.salvaged,
        Some(1),
        "banded salvaged = planned retained sourceful chunks"
    );
    assert_eq!(
        run.diag.salvaged_of,
        Some(1),
        "banded salvaged_of = sourceful bad chunks"
    );
}

/// The zero mode and banding over the cap are **different budgets**:
/// `--max-job-mem-budget-bytes 0` takes the banded planner at budget 0
/// (planned peak 0, live copies only) and increments `chunk_banded_files`,
/// while a nonzero cap below the payload bands the file within that cap.
#[tokio::test]
async fn the_zero_mode_and_banding_over_the_cap_are_different_decisions() {
    let spec = shift_down(64);

    let by_mode = Rig::start(&spec).await;
    by_mode.at_local_version();
    let run = by_mode.run_lib(&["--max-job-mem-budget-bytes", "0"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(
        (run.diag.chunk_staged_files, run.diag.chunk_banded_files),
        (0, 1),
        "the zero mode dispatches Banded at budget 0"
    );

    let by_banded = Rig::start(&spec).await;
    by_banded.at_local_version();
    let run = by_banded
        .run_lib(&["--max-job-mem-budget-bytes", "16"])
        .await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(
        (run.diag.chunk_staged_files, run.diag.chunk_banded_files),
        (0, 1),
        "over the cap the file bands, and the dispatch is recorded"
    );
}

// ---------------------------------------------------------------------------
// D3b — the waiting pool and the per-job cap
// ---------------------------------------------------------------------------

/// A file whose two chunks swapped places, as `(new, old, disk bytes)`.
///
/// Both chunks are bad where they lie and each has an intact source in the
/// same file, so the file's staged payload is both chunks (128 bytes) and the
/// staged tier can reuse both. `prefix` keeps two files' chunk ids distinct.
fn swapped(rel: &str, prefix: &str, a: u8, b: u8) -> (FileSpec, FileSpec, Vec<u8>) {
    let old = vec![
        chunk(&format!("{prefix}_old_0"), a, 64, 0),
        chunk(&format!("{prefix}_old_1"), b, 64, 64),
    ];
    let new = vec![
        chunk(&format!("{prefix}_new_1"), b, 64, 0),
        chunk(&format!("{prefix}_new_0"), a, 64, 64),
    ];
    (
        FileSpec::new(rel, new),
        FileSpec::new(rel, old.clone()),
        lay_out(&old),
    )
}

fn one_swapped_file() -> FixtureSpec {
    let (new, old, disk) = swapped("game/one.dat", "one", 0x41, 0x42);
    FixtureSpec::new(vec![new])
        .with_old(vec![old])
        .with_disk("game/one.dat", disk)
}

fn two_swapped_files() -> FixtureSpec {
    let (new_one, old_one, disk_one) = swapped("game/one.dat", "one", 0x41, 0x42);
    let (new_two, old_two, disk_two) = swapped("game/two.dat", "two", 0x51, 0x52);
    FixtureSpec::new(vec![new_one, new_two])
        .with_old(vec![old_one, old_two])
        .with_disk("game/one.dat", disk_one)
        .with_disk("game/two.dat", disk_two)
}

/// Two jobs whose payloads fit the pool one at a time but not together: the
/// second waits, and waiting never demotes it.
///
/// Both files stage 128 bytes under a 200-byte pool. Geometry: after the
/// holder's first chunk write, per-chunk staged release frees 64, leaving
/// 136 free - enough for the waiter's 128, so the waiter may legitimately be
/// admitted mid-attempt (peak 192), or only after the holder finishes
/// (peak 128). Whether the attempts overlap is scheduling-dependent, so the
/// peak is asserted as bounds - `128 <= peak <= 200`, the lower bound
/// deterministic because the first admission charges 128 - while the outcome
/// assertions (both staged, no shortage, full reuse) stay exact; the ledger
/// unit tests own the precise block/FIFO semantics.
#[tokio::test]
async fn a_job_over_the_pool_waits_and_keeps_its_tier() {
    let spec = two_swapped_files();
    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let run = rig
        .run_lib(&["--jobs", "2", "--max-global-mem-budget-bytes", "200"])
        .await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(rig.read("game/one.dat"), lay_out(&spec.new[0].chunks));
    assert_eq!(rig.read("game/two.dat"), lay_out(&spec.new[1].chunks));
    assert_eq!(
        run.diag.chunks_reused,
        Some(2),
        "the last file staged both chunks: admission never demoted it"
    );
    assert_eq!(
        (run.diag.chunk_staged_files, run.diag.chunk_banded_files),
        (2, 0),
        "both files dispatched Staged: a pool wait never changes the tier"
    );
    assert!(
        rig.mock.chunk_hits().is_empty(),
        "every moving byte was reused from its own file"
    );
    // Bounds, not an exact peak: the waiter can be admitted mid-attempt once
    // the holder's first chunk frees 64 (peak 192), or wait out the holder
    // entirely (peak 128) - both are legitimate scheduling outcomes. The
    // lower bound is deterministic: the first admission charges 128. The
    // upper bound is the pool itself.
    assert!(
        (128..=200).contains(&run.peak_mem_budget),
        "peak {} in [128, 200]: at least one admission charge, at most the pool",
        run.peak_mem_budget
    );
}

/// The per-job cap decides banding before any pool wait: with a wide-open
/// pool, a payload between the cap and the pool is repaired in bands within
/// the cap. The swapped pair bands one chunk per band - one chunk is
/// precaptured, both are reused, and the charge is the planned peak (one
/// chunk), never the cap.
#[tokio::test]
async fn the_per_job_cap_decides_banding_before_any_pool_wait() {
    let spec = one_swapped_file();
    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let run = rig
        .run_lib(&[
            "--max-global-mem-budget-bytes",
            "1000",
            "--max-job-mem-budget-bytes",
            "100",
        ])
        .await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(
        (run.diag.chunk_staged_files, run.diag.chunk_banded_files),
        (0, 1),
        "128 > 100 dispatched Banded before any pool wait"
    );
    assert_eq!(
        run.peak_mem_budget, 64,
        "the planned peak is one precaptured chunk, not the 100-byte cap"
    );
    assert_eq!(run.diag.chunk_banded_bands, 2, "one chunk per band");
    assert_eq!(
        run.diag.chunk_banded_precaptured_bytes, 64,
        "the second chunk was precaptured before the first band wrote"
    );
    assert_eq!(
        run.diag.salvaged, run.diag.salvaged_of,
        "both sourceful chunks retained"
    );
    assert_eq!(run.diag.salvaged, Some(2));
    assert!(
        rig.mock.chunk_hits().is_empty(),
        "banding reused both chunks: nothing was downloaded"
    );
    assert_eq!(rig.read("game/one.dat"), lay_out(&spec.new[0].chunks));
}

/// The pool delays a hold, it never changes what the hold is: two jobs taking
/// turns on a one-payload pool capture as many chunks as the same file does
/// alone.
///
/// Geometry pin (why the exact 128 peaks below survive per-chunk staged
/// release): under a 128-byte pool the holder frees only 64 after its first
/// chunk write, and the waiter needs the full 128 - more than the 64 freed -
/// so it cannot be admitted mid-attempt. It is admitted only at floor 0 /
/// drop-before-verify, when the holder holds nothing, and the peak stays 128.
/// If the fixture sizes ever change, this pin must be revisited.
#[tokio::test]
async fn a_wait_never_changes_the_rung() {
    let solo_spec = one_swapped_file();
    let solo_rig = Rig::start(&solo_spec).await;
    solo_rig.at_local_version();
    let solo = solo_rig
        .run_lib(&["--max-global-mem-budget-bytes", "128"])
        .await;
    assert_eq!(solo.code, 0, "{}\n{}", solo.stdout, solo.stderr);
    assert_eq!(solo.diag.chunks_reused, Some(2), "both chunks staged");
    assert_eq!(solo.peak_mem_budget, 128);

    let pair_spec = two_swapped_files();
    let pair_rig = Rig::start(&pair_spec).await;
    pair_rig.at_local_version();
    let pair = pair_rig
        .run_lib(&["--jobs", "2", "--max-global-mem-budget-bytes", "128"])
        .await;
    assert_eq!(pair.code, 0, "{}\n{}", pair.stdout, pair.stderr);
    assert_eq!(
        pair.diag.chunks_reused, solo.diag.chunks_reused,
        "the waiter captured the same two chunks: a wait is not a demotion"
    );
    assert_eq!(
        (pair.diag.chunk_staged_files, pair.diag.chunk_banded_files),
        (2, 0),
        "both waiting files dispatched Staged"
    );
    assert_eq!(
        pair.peak_mem_budget, 128,
        "the one-payload pool caps the peak at the solo run's"
    );
}

/// A stop wakes a waiter before it writes: one job trips the write ceiling
/// while the other is waiting for the pool, and the waiter's target is left
/// untouched.
///
/// Which file wins the pool is a race, so the assertion is order-free: the
/// holder cannot finish under the ceiling (it is allowed one 64-byte chunk
/// write and trips on the second), so exactly one target keeps its starting
/// bytes while neither reaches the target. The completion itself is the
/// promptness claim: a waiter that ignored the stop would hang the pool.
///
/// Geometry pin (why this survives per-chunk staged release): the waiter
/// needs 128 but the holder frees only 64 after its first chunk write, so
/// the waiter stays queued - it is not admitted at floor 0 / drop-before-
/// verify because the holder never gets there - and the stop cancels it
/// before any write, exactly as pinned below.
#[tokio::test]
async fn a_stopped_run_cancels_waiters_before_any_write() {
    let spec = two_swapped_files();
    let want_one = lay_out(&spec.new[0].chunks);
    let want_two = lay_out(&spec.new[1].chunks);
    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let before_one = rig.read("game/one.dat");
    let before_two = rig.read("game/two.dat");

    let run = rig
        .run_lib(&[
            "--jobs",
            "2",
            "--max-global-mem-budget-bytes",
            "128",
            "--max-write-bytes",
            "64",
        ])
        .await;
    assert_eq!(
        run.code,
        RunExit::Limit.code(),
        "{}\n{}",
        run.stdout,
        run.stderr
    );
    assert_eq!(run.word("summary", "stopped"), "--max-write-bytes");
    let after_one = rig.read("game/one.dat");
    let after_two = rig.read("game/two.dat");
    assert_ne!(after_one, want_one, "the holder was stopped mid-file");
    assert_ne!(after_two, want_two, "no file finishes under the ceiling");
    let untouched = [after_one == before_one, after_two == before_two]
        .into_iter()
        .filter(|same| *same)
        .count();
    assert_eq!(
        untouched, 1,
        "the waiting job returned stopped before its first write"
    );
}

/// A zero pool still stages nothing (S§R7): every job takes the banded rung
/// at budget 0, the run completes, and nothing ever waits or charges the gate.
#[tokio::test]
async fn zero_pool_stages_nothing_and_never_waits() {
    let spec = two_swapped_files();
    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let run = rig
        .run_lib(&["--jobs", "2", "--max-global-mem-budget-bytes", "0"])
        .await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(rig.read("game/one.dat"), lay_out(&spec.new[0].chunks));
    assert_eq!(rig.read("game/two.dat"), lay_out(&spec.new[1].chunks));
    assert_eq!(
        (run.diag.chunk_staged_files, run.diag.chunk_banded_files),
        (0, 2),
        "the zero pool dispatches Banded at budget 0, one per file"
    );
    assert_eq!(
        run.peak_mem_budget, 0,
        "nothing was ever charged, so nothing waited"
    );
}

/// An over-cap **shift** repaired in bands: every retained chunk is reused
/// and nothing downloads for the retained set.
///
/// The rotation `A B C D -> B C D A` at a 128-byte cap bands within the cap:
/// the planner precaptures the `A` chunk (the first band would overwrite its
/// source at 0), so all four chunks are retained where the ordered tier
/// would download `A`.
#[tokio::test]
async fn a_banded_shift_reuses_every_retained_chunk() {
    let size = 64usize;
    let old = vec![
        chunk("old_a", 0x41, size, 0),
        chunk("old_b", 0x42, size, size as i64),
        chunk("old_c", 0x43, size, 2 * size as i64),
        chunk("old_d", 0x44, size, 3 * size as i64),
    ];
    let new = vec![
        chunk("new_b", 0x42, size, 0),
        chunk("new_c", 0x43, size, size as i64),
        chunk("new_d", 0x44, size, 2 * size as i64),
        chunk("new_a", 0x41, size, 3 * size as i64),
    ];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/banded_shift.dat", new)])
        .with_old(vec![FileSpec::new("game/banded_shift.dat", old.clone())])
        .with_disk("game/banded_shift.dat", lay_out(&old));
    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let run = rig.run_lib(&["--max-job-mem-budget-bytes", "128"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(
        rig.read("game/banded_shift.dat"),
        lay_out(&spec.new[0].chunks)
    );
    assert_eq!(
        (run.diag.chunk_staged_files, run.diag.chunk_banded_files),
        (0, 1),
        "payload 256 over cap 128 dispatched Banded"
    );
    assert!(
        run.peak_mem_budget <= 128,
        "the planned peak {} stays within the cap",
        run.peak_mem_budget
    );
    assert_eq!(run.diag.chunk_banded_precaptured_bytes, 64);
    assert_eq!(
        run.diag.salvaged, run.diag.salvaged_of,
        "every sourceful chunk retained"
    );
    assert_eq!(run.diag.salvaged, Some(4));
    assert_eq!(run.diag.chunks_reused, Some(4));
    assert_eq!(run.diag.chunks_downloaded, Some(0));
    assert!(
        rig.mock.chunk_hits().is_empty(),
        "zero chunk downloads for the retained set"
    );
}

/// A banded attempt **interrupted mid-bands**, then resumed: the next run
/// completes and downloads only the clobbered-source set.
///
/// Two swaps (`A B C D -> B A D C`) at a 64-byte cap band one chunk per band.
/// A 64-byte write ceiling stops the run after the first band lands (`B` at
/// 0, over `A`): the `A` chunk's source is now clobbered bytes, so the
/// second run keeps the landed chunk, reuses the intact `C`/`D` swap in
/// bands, and downloads exactly `new_a`.
#[tokio::test]
async fn a_banded_attempt_interrupted_mid_bands_resumes_with_only_the_clobbered_download() {
    let size = 64usize;
    let old = vec![
        chunk("old_a", 0x41, size, 0),
        chunk("old_b", 0x42, size, size as i64),
        chunk("old_c", 0x43, size, 2 * size as i64),
        chunk("old_d", 0x44, size, 3 * size as i64),
    ];
    let new = vec![
        chunk("new_b", 0x42, size, 0),
        chunk("new_a", 0x41, size, size as i64),
        chunk("new_d", 0x44, size, 2 * size as i64),
        chunk("new_c", 0x43, size, 3 * size as i64),
    ];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/banded_resume.dat", new)])
        .with_old(vec![FileSpec::new("game/banded_resume.dat", old.clone())])
        .with_disk("game/banded_resume.dat", lay_out(&old));
    let want = lay_out(&spec.new[0].chunks);
    let rig = Rig::start(&spec).await;
    rig.at_local_version();

    // First attempt: one band (64 write bytes) lands, the next write trips
    // the ceiling and stops the run before any other band writes.
    let first = rig
        .run_lib(&[
            "--max-job-mem-budget-bytes",
            "64",
            "--max-write-bytes",
            "64",
        ])
        .await;
    assert_eq!(
        first.code,
        RunExit::Limit.code(),
        "{}\n{}",
        first.stdout,
        first.stderr
    );
    assert_eq!(first.word("summary", "stopped"), "--max-write-bytes");
    let mut partial = Vec::new();
    for fill in [0x42u8, 0x42, 0x43, 0x44] {
        partial.extend_from_slice(&vec![fill; size]);
    }
    assert_eq!(
        rig.read("game/banded_resume.dat"),
        partial,
        "only the first band landed: B over A at 0, the rest untouched"
    );
    let hits_after_first = rig.mock.chunk_hits();

    // Resume: the landed chunk is kept, the C/D swap bands again, and the
    // only download is the chunk whose source the first band clobbered.
    let second = rig.run_lib(&["--max-job-mem-budget-bytes", "64"]).await;
    assert_eq!(second.code, 0, "{}\n{}", second.stdout, second.stderr);
    assert_eq!(rig.read("game/banded_resume.dat"), want);
    let hits = rig.mock.chunk_hits();
    assert_eq!(
        &hits[hits_after_first.len()..],
        ["new_a".to_string()],
        "the resume downloads only the clobbered-source chunk"
    );
    assert_eq!(
        (
            second.diag.chunk_staged_files,
            second.diag.chunk_banded_files
        ),
        (0, 1),
        "the resumed attempt dispatched Banded again"
    );
    assert!(
        second.peak_mem_budget <= 64,
        "the resumed planned peak {} stays within the cap",
        second.peak_mem_budget
    );
    assert_eq!(second.diag.chunk_banded_precaptured_bytes, 64);
    assert_eq!(
        second.diag.salvaged,
        Some(2),
        "the intact swap pair retained; the clobbered chunk is not sourceful"
    );
    assert_eq!(second.diag.salvaged_of, Some(2));
}

// ---------------------------------------------------------------------------
// D3c — banded at swept caps (phase 3)
// ---------------------------------------------------------------------------
//
// The bounded-tier fixtures at caps 16/64/256, in fixture units: byte-scale
// analogues of the sim's MiB caps, not MiB fixtures bought for the units.
// Every cell runs its own cap=0 Ordered baseline in-test and asserts the
// phase-3 relations against it: the file is byte-exact, retained (reused)
// chunks never drop below the baseline, the planned peak stays within the
// cap, and no retained chunk id is ever fetched. Seek counts are **not**
// asserted — the harness has no seek counter; `RESULTS.md` §4 and
// `RESULTS-2.md` §§1,3,8 carry the seek claims.

/// `n` chunks shifted **down** one place, the last position filled by a
/// chunk with no local source.
///
/// [`shift_down`] at `n` places: the `n - 1` sourceful chunks are the
/// payload, so at 64 bytes a fixture from `n = 6` (320 bytes) up stays
/// over every swept cap (16/64/256).
fn shift_down_n(n: usize, size: usize) -> FixtureSpec {
    let old: Vec<ChunkSpec> = (0..n)
        .map(|i| chunk(&format!("old_{i}"), 0x41 + i as u8, size, (i * size) as i64))
        .collect();
    let mut new: Vec<ChunkSpec> = (1..n)
        .map(|j| {
            chunk(
                &format!("new_{j}"),
                0x41 + j as u8,
                size,
                ((j - 1) * size) as i64,
            )
        })
        .collect();
    new.push(chunk("new_src", 0x7e, size, ((n - 1) * size) as i64));
    FixtureSpec::new(vec![FileSpec::new("game/shift.dat", new)])
        .with_old(vec![FileSpec::new("game/shift.dat", old.clone())])
        .with_disk("game/shift.dat", lay_out(&old))
}

/// `n` chunks shifted **up** one place, the first position filled by a
/// chunk with no local source. The mirror of [`shift_down_n`].
fn shift_up_n(n: usize, size: usize) -> FixtureSpec {
    let old: Vec<ChunkSpec> = (0..n)
        .map(|i| chunk(&format!("old_{i}"), 0x41 + i as u8, size, (i * size) as i64))
        .collect();
    let mut new = vec![chunk("new_src", 0x7e, size, 0)];
    for j in 0..(n - 1) {
        new.push(chunk(
            &format!("new_{j}"),
            0x41 + j as u8,
            size,
            ((j + 1) * size) as i64,
        ));
    }
    FixtureSpec::new(vec![FileSpec::new("game/shift.dat", new)])
        .with_old(vec![FileSpec::new("game/shift.dat", old.clone())])
        .with_disk("game/shift.dat", lay_out(&old))
}

/// `pairs` disjoint **swaps** of neighbouring chunks: [`swapped`] grown to
/// a payload (every chunk sourceful) that stays over the swept caps.
fn swap_pairs(pairs: usize, size: usize) -> FixtureSpec {
    let total = pairs * 2;
    let old: Vec<ChunkSpec> = (0..total)
        .map(|i| chunk(&format!("old_{i}"), 0x41 + i as u8, size, (i * size) as i64))
        .collect();
    let new: Vec<ChunkSpec> = (0..total)
        .map(|j| {
            let src = if j % 2 == 0 { j + 1 } else { j - 1 };
            chunk(
                &format!("new_{src}"),
                0x41 + src as u8,
                size,
                (j * size) as i64,
            )
        })
        .collect();
    FixtureSpec::new(vec![FileSpec::new("game/swaps.dat", new)])
        .with_old(vec![FileSpec::new("game/swaps.dat", old.clone())])
        .with_disk("game/swaps.dat", lay_out(&old))
}

/// A **ring rotation** `A B C ... -> B C ... A`: every chunk is sourceful,
/// and the first band would overwrite the last chunk's source, so the
/// planner precaptures it whenever the budget can hold it.
fn rotation(n: usize, size: usize) -> FixtureSpec {
    let old: Vec<ChunkSpec> = (0..n)
        .map(|i| chunk(&format!("old_{i}"), 0x41 + i as u8, size, (i * size) as i64))
        .collect();
    let new: Vec<ChunkSpec> = (0..n)
        .map(|j| {
            let src = (j + 1) % n;
            chunk(
                &format!("new_{src}"),
                0x41 + src as u8,
                size,
                (j * size) as i64,
            )
        })
        .collect();
    FixtureSpec::new(vec![FileSpec::new("game/rotation.dat", new)])
        .with_old(vec![FileSpec::new("game/rotation.dat", old.clone())])
        .with_disk("game/rotation.dat", lay_out(&old))
}

/// One swept-cap run over a fresh rig: the run's figures, its sorted fetch
/// set, and the bytes left on disk.
struct CellOutcome {
    run: LibRun,
    hits: Vec<String>,
    bytes: Vec<u8>,
}

async fn run_at_cap(spec: &FixtureSpec, cap: u64) -> CellOutcome {
    let rig = Rig::start(spec).await;
    rig.at_local_version();
    let cap_arg = cap.to_string();
    let run = rig.run_lib(&["--max-job-mem-budget-bytes", &cap_arg]).await;
    let mut hits = rig.mock.chunk_hits();
    hits.sort();
    let bytes = rig.read(&spec.new[0].rel);
    CellOutcome { run, hits, bytes }
}

/// The relations every over-cap banded cell must keep against its fixture's
/// in-test cap=0 baseline: byte-exact file, banded dispatch, planned peak
/// within the cap, and retained chunks at or above the baseline. The exact
/// per-cell figures (peak, bands, fetch set) are asserted by each case.
fn assert_banded_within_cap(
    label: &str,
    cap: u64,
    cell: &CellOutcome,
    want: &[u8],
    baseline_reused: u64,
) {
    assert_eq!(cell.run.code, 0, "{label} cap={cap}: {}", cell.run.stdout);
    assert_eq!(
        cell.bytes, want,
        "{label} cap={cap}: the file is byte-exact"
    );
    assert_eq!(
        (
            cell.run.diag.chunk_staged_files,
            cell.run.diag.chunk_banded_files
        ),
        (0, 1),
        "{label} cap={cap}: over the cap the file dispatched Banded, not Staged"
    );
    assert!(
        cell.run.peak_mem_budget <= cap,
        "{label} cap={cap}: planned peak {} stays within the cap",
        cell.run.peak_mem_budget
    );
    assert!(
        cell.run.diag.chunks_reused.unwrap_or(0) >= baseline_reused,
        "{label} cap={cap}: retained {:?} must not drop below the Ordered baseline {baseline_reused}",
        cell.run.diag.chunks_reused
    );
}

/// The cap=0 baseline every swept cell is measured against: the zero-budget
/// banded tier increments `chunk_banded_files` (the T4.2 label change; the
/// retained figures pinned here are the ones the Ordered tier produced
/// pre-fold) and charges no peak. Returns the baseline's retained (reused)
/// chunk count.
fn assert_ordered_baseline(label: &str, cell: &CellOutcome, want: &[u8]) -> u64 {
    assert_eq!(cell.run.code, 0, "{label} cap=0: {}", cell.run.stdout);
    assert_eq!(cell.bytes, want, "{label} cap=0: the file is byte-exact");
    assert_eq!(
        (
            cell.run.diag.chunk_staged_files,
            cell.run.diag.chunk_banded_files
        ),
        (0, 1),
        "{label} cap=0: the zero mode dispatches Banded at budget 0"
    );
    assert_eq!(
        cell.run.peak_mem_budget, 0,
        "{label} cap=0: nothing is charged"
    );
    cell.run.diag.chunks_reused.unwrap_or(0)
}

/// The retained **bytes** of a fixture whose every chunk is bad (so a chunk
/// is retained exactly when its id was never fetched), for the mixed-size
/// cells where a chunk count cannot stand in for bytes.
fn retained_bytes(spec: &FixtureSpec, hits: &[String]) -> u64 {
    spec.new[0]
        .chunks
        .iter()
        .filter(|c| !hits.contains(&c.id))
        .map(|c| c.payload.len() as u64)
        .sum()
}

/// Shifted **both ways** at swept caps: the direction the planner picks is
/// the one that keeps every source (ascending down, descending up), and
/// retention matches the Ordered baseline at every cap — at 16 the chunks
/// ride live-copy-shaped (peak 0), at 64 band-captured one to a band, at
/// 256 in two balanced bands. The fetch set is exactly the source-less
/// chunk, so no retained id is ever hit.
#[tokio::test]
async fn banded_shift_directions_retain_at_least_the_ordered_baseline_at_swept_caps() {
    for (label, spec, ascending) in [
        ("shift down", shift_down_n(8, 64), true),
        ("shift up", shift_up_n(8, 64), false),
    ] {
        let want = lay_out(&spec.new[0].chunks);
        let baseline = run_at_cap(&spec, 0).await;
        let baseline_reused = assert_ordered_baseline(label, &baseline, &want);
        assert_eq!(
            baseline_reused, 7,
            "{label} cap=0: seven sourceful chunks kept"
        );
        assert_eq!(
            baseline.run.diag.chunks_downloaded,
            Some(1),
            "{label} cap=0"
        );
        assert_eq!(baseline.hits, ["new_src"], "{label} cap=0");
        assert_eq!(
            baseline.run.diag.ascending,
            Some(ascending),
            "{label} cap=0"
        );

        for (cap, peak) in [(16u64, 0u64), (64, 64), (256, 256)] {
            let cell = run_at_cap(&spec, cap).await;
            assert_banded_within_cap(label, cap, &cell, &want, baseline_reused);
            assert_eq!(
                cell.run.peak_mem_budget, peak,
                "{label} cap={cap}: planned peak"
            );
            assert_eq!(
                cell.run.diag.ascending,
                Some(ascending),
                "{label} cap={cap}"
            );
            assert_eq!(
                cell.run.diag.chunks_reused,
                Some(baseline_reused),
                "{label} cap={cap}: every sourceful chunk retained"
            );
            assert_eq!(
                cell.run.diag.chunks_downloaded,
                Some(1),
                "{label} cap={cap}"
            );
            assert_eq!(
                cell.hits,
                ["new_src"],
                "{label} cap={cap}: only the source-less chunk is fetched; \
                 the seven retained ids are never hit"
            );
        }
    }
}

/// **Swaps** at swept caps: precapture rescues what the write order would
/// clobber, and retention grows with the cap — at 16 a precaptured chunk
/// cannot fit, so the cell keeps exactly the Ordered baseline; at 64 one
/// precapture fits and one swap pair is rescued whole; at 256 every pair
/// is rescued and nothing downloads.
#[tokio::test]
#[allow(clippy::type_complexity)] // the swept-caps cells table below is one wide tuple per cap
async fn banded_swap_precapture_rescue_retains_at_least_the_ordered_baseline_at_swept_caps() {
    let spec = swap_pairs(3, 64);
    let want = lay_out(&spec.new[0].chunks);
    let baseline = run_at_cap(&spec, 0).await;
    let baseline_reused = assert_ordered_baseline("swaps", &baseline, &want);
    assert_eq!(
        baseline_reused, 3,
        "swaps cap=0: one chunk per pair survives"
    );
    assert_eq!(baseline.run.diag.chunks_downloaded, Some(3), "swaps cap=0");
    assert_eq!(baseline.hits, ["new_0", "new_2", "new_4"], "swaps cap=0");

    // (cap, planned peak, bands, precaptured bytes, reused, downloaded, salvaged)
    let cells: [(u64, u64, u64, u64, u64, u64, u64, &[&str]); 3] = [
        (16, 0, 6, 0, 3, 3, 3, &["new_0", "new_2", "new_4"]),
        (64, 64, 6, 64, 4, 2, 4, &["new_2", "new_4"]),
        (256, 256, 2, 64, 6, 0, 6, &[]),
    ];
    for (cap, peak, bands, precap, reused, downloaded, salvaged, hits) in cells {
        let cell = run_at_cap(&spec, cap).await;
        assert_banded_within_cap("swaps", cap, &cell, &want, baseline_reused);
        assert_eq!(
            cell.run.peak_mem_budget, peak,
            "swaps cap={cap}: planned peak"
        );
        assert_eq!(cell.run.diag.chunk_banded_bands, bands, "swaps cap={cap}");
        assert_eq!(
            cell.run.diag.chunk_banded_precaptured_bytes, precap,
            "swaps cap={cap}"
        );
        assert_eq!(cell.run.diag.chunks_reused, Some(reused), "swaps cap={cap}");
        assert_eq!(
            cell.run.diag.chunks_downloaded,
            Some(downloaded),
            "swaps cap={cap}"
        );
        assert_eq!(cell.run.diag.salvaged, Some(salvaged), "swaps cap={cap}");
        assert_eq!(cell.run.diag.salvaged_of, Some(6), "swaps cap={cap}");
        let want_hits: Vec<String> = hits.iter().map(|s| s.to_string()).collect();
        assert_eq!(
            cell.hits, want_hits,
            "swaps cap={cap}: the fetch set is exactly the unrescued chunks"
        );
    }
}

/// Just over the cap, the **balanced** split peaks strictly below it.
///
/// Five 64-byte sourceful chunks (payload 320) at cap 256 need two bands.
/// A greedy fill-to-cap first band would peak at the whole cap (256); the
/// balanced split charges 192 — the end-to-end form of the planner's
/// `banded_balanced_peak_is_below_greedy_peak_just_over_cap` (24 bytes at a
/// 20-byte cap peaking at 12), and `RESULTS-2.md` §8B's balanced-peak
/// relation at fixture scale.
#[tokio::test]
async fn banded_just_over_cap_balanced_peak_is_strictly_below_the_cap() {
    let spec = shift_down_n(6, 64);
    let want = lay_out(&spec.new[0].chunks);
    let baseline = run_at_cap(&spec, 0).await;
    let baseline_reused = assert_ordered_baseline("balanced", &baseline, &want);
    assert_eq!(baseline_reused, 5, "balanced cap=0");

    let cell = run_at_cap(&spec, 256).await;
    assert_banded_within_cap("balanced", 256, &cell, &want, baseline_reused);
    assert_eq!(
        cell.run.diag.chunk_banded_bands, 2,
        "balanced: two bands at cap 256"
    );
    assert_eq!(cell.run.peak_mem_budget, 192, "balanced: the planned peak");
    assert!(
        cell.run.peak_mem_budget < 256,
        "balanced: peak {} is strictly below the cap, not a fill-to-cap 256",
        cell.run.peak_mem_budget
    );
    assert_eq!(cell.run.diag.chunks_reused, Some(5), "balanced");
    assert_eq!(cell.run.diag.chunks_downloaded, Some(1), "balanced");
    assert_eq!(
        cell.hits,
        ["new_src"],
        "balanced: no retained id is fetched"
    );
}

/// A **sub-chunk** cap — below every chunk — is LiveCopy-shaped: nothing
/// can be captured or precaptured, the planned peak is 0, and retention is
/// **exactly** the Ordered baseline at every swept cap.
#[tokio::test]
async fn banded_sub_chunk_cap_retains_exactly_the_ordered_baseline() {
    let spec = shift_down_n(3, 512);
    let want = lay_out(&spec.new[0].chunks);
    let baseline = run_at_cap(&spec, 0).await;
    let baseline_reused = assert_ordered_baseline("sub-chunk", &baseline, &want);
    assert_eq!(baseline_reused, 2, "sub-chunk cap=0");
    assert_eq!(baseline.hits, ["new_src"], "sub-chunk cap=0");

    for cap in [16u64, 64, 256] {
        let cell = run_at_cap(&spec, cap).await;
        assert_banded_within_cap("sub-chunk", cap, &cell, &want, baseline_reused);
        assert_eq!(
            cell.run.peak_mem_budget, 0,
            "sub-chunk cap={cap}: every chunk rides live, nothing is held"
        );
        assert_eq!(
            cell.run.diag.chunks_reused,
            Some(baseline_reused),
            "sub-chunk cap={cap}: retained equals the baseline exactly"
        );
        assert_eq!(
            cell.run.diag.chunks_downloaded,
            Some(1),
            "sub-chunk cap={cap}"
        );
        assert_eq!(cell.hits, ["new_src"], "sub-chunk cap={cap}");
    }
}

/// **Mixed sizes** never retain less than Ordered (`RESULTS-2.md` §8C):
/// unequal chunks all larger than the cap keep the baseline's retained
/// bytes, and a small swap pair beside a large one is rescued whole once
/// the cap can capture it — retained bytes strictly above the baseline,
/// with only the large pair's clobbered chunk left to download.
#[tokio::test]
async fn banded_mixed_size_chunks_never_retain_less_than_the_ordered_baseline() {
    // Every chunk larger than 256, sizes unequal: the sub-chunk shape with
    // mixed geometry.
    let uneven = {
        let old = vec![
            chunk("old_0", 0x41, 300, 0),
            chunk("old_1", 0x42, 400, 300),
            chunk("old_2", 0x43, 500, 700),
        ];
        let new = vec![
            chunk("new_1", 0x42, 400, 0),
            chunk("new_2", 0x43, 500, 400),
            chunk("new_src", 0x7e, 300, 900),
        ];
        FixtureSpec::new(vec![FileSpec::new("game/shift.dat", new)])
            .with_old(vec![FileSpec::new("game/shift.dat", old.clone())])
            .with_disk("game/shift.dat", lay_out(&old))
    };
    let want = lay_out(&uneven.new[0].chunks);
    let baseline = run_at_cap(&uneven, 0).await;
    let baseline_reused = assert_ordered_baseline("uneven", &baseline, &want);
    let baseline_bytes = retained_bytes(&uneven, &baseline.hits);
    assert_eq!(baseline_bytes, 900, "uneven cap=0: 400 + 500 retained");

    let cell = run_at_cap(&uneven, 256).await;
    assert_banded_within_cap("uneven", 256, &cell, &want, baseline_reused);
    assert_eq!(cell.run.peak_mem_budget, 0, "uneven cap=256: all live");
    assert!(
        retained_bytes(&uneven, &cell.hits) >= baseline_bytes,
        "uneven cap=256: retained bytes {} must not drop below {baseline_bytes}",
        retained_bytes(&uneven, &cell.hits)
    );
    assert_eq!(cell.hits, ["new_src"], "uneven cap=256");

    // A 32-byte swap pair beside a 512-byte swap pair.
    let mixed = {
        let old = vec![
            chunk("old_s0", 0x41, 32, 0),
            chunk("old_s1", 0x42, 32, 32),
            chunk("old_l0", 0x43, 512, 64),
            chunk("old_l1", 0x44, 512, 576),
        ];
        let new = vec![
            chunk("new_s1", 0x42, 32, 0),
            chunk("new_s0", 0x41, 32, 32),
            chunk("new_l1", 0x44, 512, 64),
            chunk("new_l0", 0x43, 512, 576),
        ];
        FixtureSpec::new(vec![FileSpec::new("game/swaps.dat", new)])
            .with_old(vec![FileSpec::new("game/swaps.dat", old.clone())])
            .with_disk("game/swaps.dat", lay_out(&old))
    };
    let want = lay_out(&mixed.new[0].chunks);
    let baseline = run_at_cap(&mixed, 0).await;
    let baseline_reused = assert_ordered_baseline("mixed", &baseline, &want);
    let baseline_bytes = retained_bytes(&mixed, &baseline.hits);
    assert_eq!(baseline_bytes, 544, "mixed cap=0: 32 + 512 retained");
    assert_eq!(baseline.hits, ["new_l0", "new_s0"], "mixed cap=0");

    // (cap, planned peak, reused, downloaded, fetch set)
    let cells: [(u64, u64, u64, u64, &[&str]); 3] = [
        (16, 0, 2, 2, &["new_l0", "new_s0"]),
        (64, 64, 3, 1, &["new_l0"]),
        (256, 64, 3, 1, &["new_l0"]),
    ];
    for (cap, peak, reused, downloaded, hits) in cells {
        let cell = run_at_cap(&mixed, cap).await;
        assert_banded_within_cap("mixed", cap, &cell, &want, baseline_reused);
        assert_eq!(
            cell.run.peak_mem_budget, peak,
            "mixed cap={cap}: planned peak"
        );
        assert_eq!(cell.run.diag.chunks_reused, Some(reused), "mixed cap={cap}");
        assert_eq!(
            cell.run.diag.chunks_downloaded,
            Some(downloaded),
            "mixed cap={cap}"
        );
        assert!(
            retained_bytes(&mixed, &cell.hits) >= baseline_bytes,
            "mixed cap={cap}: retained bytes {} must not drop below {baseline_bytes}",
            retained_bytes(&mixed, &cell.hits)
        );
        // `run_at_cap` sorts its hits and every expected set here is sorted.
        let want_hits: Vec<String> = hits.iter().map(|s| s.to_string()).collect();
        assert_eq!(cell.hits, want_hits, "mixed cap={cap}: the exact fetch set");
    }
}

/// One interrupted banded attempt, then its resume: the first attempt lands
/// exactly `partial` and fetches nothing (every write so far is
/// precaptured, band-captured or live), and the resume completes the file
/// downloading exactly `resume_hits` — the chunks whose sources the landed
/// bands clobbered before they could be captured.
#[allow(clippy::too_many_arguments)] // one resume scenario's inputs: fixture, cap, ceiling and expected figures
async fn assert_banded_resume(
    label: &str,
    spec: &FixtureSpec,
    cap: u64,
    ceiling: u64,
    partial: &[u8],
    resume_hits: &[&str],
    salvaged: u64,
    bands: u64,
    reused: u64,
    downloaded: u64,
) {
    let rel = &spec.new[0].rel;
    let want = lay_out(&spec.new[0].chunks);
    let rig = Rig::start(spec).await;
    rig.at_local_version();
    let cap_arg = cap.to_string();
    let ceiling_arg = ceiling.to_string();

    let first = rig
        .run_lib(&[
            "--max-job-mem-budget-bytes",
            &cap_arg,
            "--max-write-bytes",
            &ceiling_arg,
        ])
        .await;
    assert_eq!(
        first.code,
        RunExit::Limit.code(),
        "{label}: {}\n{}",
        first.stdout,
        first.stderr
    );
    assert_eq!(
        first.word("summary", "stopped"),
        "--max-write-bytes",
        "{label}"
    );
    assert_eq!(
        (first.diag.chunk_staged_files, first.diag.chunk_banded_files),
        (0, 1),
        "{label}: the interrupted attempt dispatched Banded"
    );
    assert!(
        first.peak_mem_budget <= cap,
        "{label}: interrupted planned peak {} stays within the cap {cap}",
        first.peak_mem_budget
    );
    assert!(
        rig.mock.chunk_hits().is_empty(),
        "{label}: the interrupted attempt fetched nothing before the stop: {:?}",
        rig.mock.chunk_hits()
    );
    assert_eq!(
        rig.read(rel),
        partial,
        "{label}: only the landed bands are on disk"
    );

    let second = rig.run_lib(&["--max-job-mem-budget-bytes", &cap_arg]).await;
    assert_eq!(
        second.code, 0,
        "{label} resume: {}\n{}",
        second.stdout, second.stderr
    );
    assert_eq!(
        rig.read(rel),
        want,
        "{label} resume: the file is byte-exact"
    );
    let want_hits: Vec<String> = resume_hits.iter().map(|s| s.to_string()).collect();
    assert_eq!(
        rig.mock.chunk_hits(),
        want_hits,
        "{label} resume: exactly the clobbered set downloads \
         (the first attempt fetched nothing, so the whole log is the resume's)"
    );
    assert_eq!(
        (
            second.diag.chunk_staged_files,
            second.diag.chunk_banded_files
        ),
        (0, 1),
        "{label} resume: the resumed attempt dispatched Banded again"
    );
    assert!(
        second.peak_mem_budget <= cap,
        "{label} resume: planned peak {} stays within the cap {cap}",
        second.peak_mem_budget
    );
    assert_eq!(second.diag.chunk_banded_bands, bands, "{label} resume");
    assert_eq!(second.diag.salvaged, Some(salvaged), "{label} resume");
    assert_eq!(second.diag.salvaged_of, Some(salvaged), "{label} resume");
    assert_eq!(second.diag.chunks_reused, Some(reused), "{label} resume");
    assert_eq!(
        second.diag.chunks_downloaded,
        Some(downloaded),
        "{label} resume"
    );
}

/// An attempt interrupted **after several bands**, then resumed —
/// [`a_banded_attempt_interrupted_mid_bands_resumes_with_only_the_clobbered_download`]
/// grown past the first band. At a 64-byte cap, each band lands one chunk:
/// after two bands of the ring rotation the `A` chunk's
/// source is clobbered bytes the precapture died with, so the resume
/// downloads exactly `new_0`; after two bands of a double swap the
/// precaptured chunk has already landed, the clobbered set is empty, and
/// the resume downloads nothing.
#[tokio::test]
async fn banded_interrupted_after_several_bands_resumes_with_only_the_clobbered_download() {
    let partial = |fills: &[u8]| -> Vec<u8> { fills.iter().flat_map(|f| vec![*f; 64]).collect() };

    assert_banded_resume(
        "rotation after two bands",
        &rotation(6, 64),
        64,
        128,
        &partial(&[0x42, 0x43, 0x43, 0x44, 0x45, 0x46]),
        &["new_0"],
        3,
        4,
        3,
        1,
    )
    .await;

    assert_banded_resume(
        "double swap after two bands",
        &swap_pairs(2, 64),
        64,
        128,
        &partial(&[0x42, 0x41, 0x43, 0x44]),
        &[],
        2,
        2,
        2,
        0,
    )
    .await;
}

// ---------------------------------------------------------------------------
// D4 — the direction
// ---------------------------------------------------------------------------

/// A uniform **upward** shift: the sources sit **before** their
/// destinations, so the descending write order keeps every one of them and
/// the ascending order destroys them.
///
/// The observable is the fetch set: the descending order fetches only the
/// chunk that has no source at all, while the ascending one has to fetch the
/// moved chunk as well.
#[tokio::test]
async fn a_uniform_upward_shift_keeps_every_source_in_the_descending_order() {
    let spec = shift_up(64);
    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let run = rig.run_lib(&["--max-job-mem-budget-bytes", "0"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(
        run.diag.ascending,
        Some(false),
        "the content moved later, so the descending order is the one that keeps it"
    );
    assert_eq!(
        rig.mock.chunk_hits(),
        vec!["new_c".to_string()],
        "the descending order keeps the moved chunk's source alive"
    );
}

/// A reuse copy **longer than one copy piece** whose destination sits above
/// its source by less than its own length: the destination range overlaps
/// the source range, so a piece written early lands on source bytes a later
/// piece has not read yet — unless the copy walks backwards. The payload
/// varies with position, so a copied-from-corrupted-source byte cannot hide
/// behind a neighbour that happens to hold the same value.
///
/// The observable is the fetch set: the copied chunk settles on the first
/// whole-file verify, so nothing is fetched at all. A copy that corrupts its
/// own source fails that verify and the redo path downloads the chunk.
#[tokio::test]
async fn a_long_upward_reuse_copy_settles_without_downloading() {
    // One piece is 512 KiB (see `PIECE` in `girpr-util-io`); the chunk is a
    // little longer, and the upward shift a little shorter than the length.
    let len = 512 * 1024 + 8192;
    let shift: i64 = 8192;
    let payload: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
    let old = vec![ChunkSpec::new("old_a", payload.clone(), 0)];
    let new = vec![ChunkSpec::new("new_a", payload, shift)];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/up.dat", new.clone())])
        .with_old(vec![FileSpec::new("game/up.dat", old.clone())])
        .with_disk("game/up.dat", lay_out(&old));
    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    // Stage nothing: the ordered tier copies the source from inside the file.
    let run = rig.run_lib(&["--max-job-mem-budget-bytes", "0"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(
        run.diag.ascending,
        Some(false),
        "the content moved later, so the descending order is the one that keeps it"
    );
    assert_eq!(rig.read("game/up.dat"), lay_out(&new));
    assert_eq!(
        rig.mock.chunk_hits(),
        Vec::<String>::new(),
        "the copied bytes settle on the first verify: no redo download"
    );
}

/// A uniform **downward** shift: the sources sit **after** their
/// destinations, so the ascending write order keeps every one of them.
#[tokio::test]
async fn a_uniform_downward_shift_keeps_every_source_in_the_ascending_order() {
    let spec = shift_down(64);
    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let run = rig.run_lib(&["--max-job-mem-budget-bytes", "0"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(
        run.diag.ascending,
        Some(true),
        "the content moved earlier, so the ascending order is the one that keeps it"
    );
    assert_eq!(
        rig.mock.chunk_hits(),
        vec!["new_c".to_string()],
        "the ascending order keeps the moved chunk's source alive"
    );
}

/// A mixed shift: the ordered tier keeps the **larger half** and fetches the
/// rest.
///
/// The fixture is deliberately lopsided — 20 chunks move down and 3 move up
/// — so the rule's answer is unambiguous and the number is not a matter of
/// taste.
#[tokio::test]
async fn a_mixed_shift_keeps_the_larger_half() {
    let n_down = 20usize;
    let n_up = 3usize;
    let size = 64usize;
    let spec = mixed_shift(n_down, n_up, size);
    let rig = Rig::start(&spec).await;
    rig.at_local_version();

    let run = rig.run_lib(&["--max-job-mem-budget-bytes", "0"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(
        run.diag.ascending,
        Some(true),
        "the ascending order keeps the {n_down} that moved down, and not the {n_up} that moved up"
    );
    assert_eq!(
        run.diag.salvaged,
        Some(n_down as u64),
        "the order keeps the {n_down} that moved down"
    );
    assert_eq!(
        run.diag.salvaged_of,
        Some((n_down + n_up) as u64),
        "and considers all {n_down} down plus {n_up} up chunks"
    );
    let asked = rig.mock.chunk_hits();
    assert_eq!(
        asked.len(),
        n_up,
        "the ordered tier fetches exactly the {n_up} chunks whose source the \
         write order destroys, and keeps the other {n_down}: {asked:?}"
    );
    // The file is still the target's bytes.
    assert_eq!(rig.read("game/mixed.dat"), lay_out(&spec.new[0].chunks));
}

/// A tie goes to the **ascending** order.
///
/// Two chunks, each the other's source: neither direction keeps more than
/// one, so the rule's tie-break decides, and it is ascending.
#[tokio::test]
async fn a_tie_goes_to_the_ascending_order() {
    let size = 64usize;
    let old = vec![
        chunk("old_a", 0x41, size, 0),
        chunk("old_b", 0x42, size, size as i64),
    ];
    let new = vec![
        chunk("new_b", 0x42, size, 0),
        chunk("new_a", 0x41, size, size as i64),
    ];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/tie.dat", new)])
        .with_old(vec![FileSpec::new("game/tie.dat", old.clone())])
        .with_disk("game/tie.dat", lay_out(&old));
    let rig = Rig::start(&spec).await;
    rig.at_local_version();

    let run = rig.run_lib(&["--max-job-mem-budget-bytes", "0"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(
        run.diag.ascending,
        Some(true),
        "a tie goes to the ascending order"
    );
    assert_eq!(rig.read("game/tie.dat"), lay_out(&spec.new[0].chunks));
}

/// An overlapping layout: A[0,100) is written before B[50,60) and C[60,70),
/// and the later chunks win the shared bytes. The old file holds C's bytes
/// at one offset, and where that offset sits decides C's fate:
///
/// - at 100, just past A's end, no earlier write overwrites the source, so
///   the ordered tier salvages C and the file settles on the first verify —
///   the fetch set is exactly the two patch downloads, with no redo fetch;
/// - at 90, inside A's range, A's write overwrites the source before C is
///   reached, so C downloads in the patch itself. It is not counted as
///   salvaged, and the file still settles byte-exact on the first verify.
#[tokio::test]
async fn an_overlapping_layout_salvages_only_a_source_no_earlier_write_overwrote() {
    let cases: [(i64, u64, Vec<&str>); 2] = [
        (100, 1, vec!["new_a", "new_b"]),
        (90, 0, vec!["new_a", "new_b", "new_c"]),
    ];
    for (source_at, salvaged, fetched) in cases {
        let new = vec![
            chunk("new_a", 0x41, 100, 0),
            chunk("new_b", 0x42, 10, 50),
            chunk("new_c", 0x43, 10, 60),
        ];
        let old = vec![
            chunk("old_filler", 0x58, source_at as usize, 0),
            chunk("old_c", 0x43, 10, source_at),
        ];
        let spec = FixtureSpec::new(vec![FileSpec::new("game/overlap.dat", new.clone())])
            .with_old(vec![FileSpec::new("game/overlap.dat", old.clone())])
            .with_disk("game/overlap.dat", lay_out(&old));
        let rig = Rig::start(&spec).await;
        rig.at_local_version();

        let run = rig.run_lib(&["--max-job-mem-budget-bytes", "0"]).await;
        assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
        assert_eq!(
            run.diag.ascending,
            Some(true),
            "source at {source_at}: the ascending order is the one judged here"
        );
        assert_eq!(
            run.diag.salvaged,
            Some(salvaged),
            "source at {source_at}: only a source no earlier write overwrote is salvaged"
        );
        assert_eq!(run.diag.salvaged_of, Some(3), "source at {source_at}");
        assert_eq!(
            rig.read("game/overlap.dat"),
            lay_out(&new),
            "source at {source_at}: the file ends at the manifest's bytes"
        );
        let hits: Vec<String> = fetched.iter().map(|s| s.to_string()).collect();
        assert_eq!(
            rig.mock.chunk_hits(),
            hits,
            "source at {source_at}: the patch fetches exactly these, and no redo fetch follows"
        );
    }
}

// ---------------------------------------------------------------------------
// D4b — the zero-budget fold equivalence suite (`banded_b0_*`)
// ---------------------------------------------------------------------------

/// The B=0 equivalence suite for the phase-4 fold (pinned in T4.1 on the
/// pre-fold Ordered code, routed through the banded planner in T4.2): every
/// `banded_b0_*` case below pins, at `--max-job-mem-budget-bytes 0`, the
/// full observable surface the banded planner at budget zero must reproduce
/// — `diag.ascending`, `diag.salvaged`/`salvaged_of`,
/// `chunks_reused`/`chunks_downloaded`/`chunks_kept`, the fetch set
/// (`mock.chunk_hits()`), both tier file counts, a zero peak and the
/// byte-exact output.
///
/// The suite's pre-existing constituents (run them by name alongside
/// `banded_b0`): `a_uniform_upward_shift_keeps_every_source_in_the_descending_order`,
/// `a_uniform_downward_shift_keeps_every_source_in_the_ascending_order`,
/// `a_long_upward_reuse_copy_settles_without_downloading`,
/// `a_mixed_shift_keeps_the_larger_half`, `a_tie_goes_to_the_ascending_order`,
/// `an_overlapping_layout_salvages_only_a_source_no_earlier_write_overwrote`,
/// the cap=0 arms of `both_tiers_produce_the_same_file_in_three_runs` and
/// `the_zero_mode_and_banding_over_the_cap_are_different_decisions`,
/// `zero_pool_stages_nothing_and_never_waits`, and the planner unit pin
/// `banded_zero_budget_live_copies_the_live_set_only` (`reuse.rs`).
///
/// Two deliberate asymmetries the fold preserves. **Salvaged
/// denominator:** Ordered records *every* bad chunk the order considered
/// (`salvaged_of` = bad-chunk count, download-only chunks included — 2 on
/// the shift fixtures where only one chunk is sourceful, 3 on the overlap
/// where only `new_c` is), while over-cap Banded records only sourceful
/// bad chunks. T4.2 therefore feeds `record_order` the Ordered denominator
/// at B=0, not the banded sourceful one. **Tier counts:** both counts were
/// 0 pre-fold; the ONE deliberate observable change at T4.2 is
/// `chunk_banded_files == <files>` (with `chunk_staged_files` still 0),
/// asserted by [`assert_banded_b0_zero_counts`] — every other assertion
/// below survives the fold verbatim.
///
/// Every fixture here also has the same answer under Ordered's live-**count**
/// pick and the planner's live-**bytes** pick (uniform 64-byte chunks:
/// bytes = 64 × count; the overlap is 10 vs 0 bytes; the mixed-size swaps
/// tie at 2 chunks / 544 bytes; the planner row ties at 4 bytes), so the
/// B=0 disposition set equals Ordered's live set on each pinned fixture.
/// The one exception is `banded_b0_divergent_geometry_picks_live_bytes`,
/// added in T4.2 to pin the accepted divergence (user B1(c) decision,
/// 2026-12-19): there the bytes pick deliberately replaces the count pick.
fn assert_banded_b0_zero_counts(run: &LibRun) {
    assert_eq!(
        (run.diag.chunk_staged_files, run.diag.chunk_banded_files),
        (0, 1),
        "at cap=0 the file dispatches Banded at budget 0: \
         chunk_banded_files == files, chunk_staged_files == 0"
    );
    assert_eq!(
        run.peak_mem_budget, 0,
        "peak_mem_budget_bytes at cap=0: nothing is ever charged"
    );
}

/// Uniform **downward** shift at cap=0: ascending, the one sourceful chunk
/// reused live, the source-less chunk downloaded. `salvaged_of` is 2 (every
/// bad chunk), not 1 (only the sourceful one) — the Ordered denominator.
#[tokio::test]
async fn banded_b0_uniform_downward_shift() {
    let spec = shift_down(64);
    let want = lay_out(&spec.new[0].chunks);
    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let run = rig.run_lib(&["--max-job-mem-budget-bytes", "0"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(
        run.diag.ascending,
        Some(true),
        "downward shift is ascending"
    );
    assert_eq!(run.diag.salvaged, Some(1));
    assert_eq!(
        run.diag.salvaged_of,
        Some(2),
        "Ordered denominator: both bad chunks, incl. the source-less new_c"
    );
    assert_eq!(run.diag.chunks_reused, Some(1));
    assert_eq!(run.diag.chunks_downloaded, Some(1));
    assert_eq!(run.diag.chunks_kept, Some(0));
    assert_banded_b0_zero_counts(&run);
    assert_eq!(rig.read("game/shift.dat"), want);
    assert_eq!(rig.mock.chunk_hits(), vec!["new_c".to_string()]);
}

/// Uniform **upward** shift at cap=0: descending, the mirror of the above.
#[tokio::test]
async fn banded_b0_uniform_upward_shift() {
    let spec = shift_up(64);
    let want = lay_out(&spec.new[0].chunks);
    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let run = rig.run_lib(&["--max-job-mem-budget-bytes", "0"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(
        run.diag.ascending,
        Some(false),
        "upward shift is descending"
    );
    assert_eq!(run.diag.salvaged, Some(1));
    assert_eq!(
        run.diag.salvaged_of,
        Some(2),
        "Ordered denominator: both bad chunks, incl. the source-less new_c"
    );
    assert_eq!(run.diag.chunks_reused, Some(1));
    assert_eq!(run.diag.chunks_downloaded, Some(1));
    assert_eq!(run.diag.chunks_kept, Some(0));
    assert_banded_b0_zero_counts(&run);
    assert_eq!(rig.read("game/shift.dat"), want);
    assert_eq!(rig.mock.chunk_hits(), vec!["new_c".to_string()]);
}

/// A swap **tie** at cap=0: neither direction keeps more than one chunk
/// (count tie 1=1, bytes tie 64=64), so ascending wins and — writing in
/// ascending order — keeps `new_b` and downloads `new_a`. This is the
/// planner B=0 row's `[LiveCopy, Download]` shape at fixture scale.
#[tokio::test]
async fn banded_b0_tie_goes_ascending() {
    let size = 64usize;
    let old = vec![
        chunk("old_a", 0x41, size, 0),
        chunk("old_b", 0x42, size, size as i64),
    ];
    let new = vec![
        chunk("new_b", 0x42, size, 0),
        chunk("new_a", 0x41, size, size as i64),
    ];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/tie.dat", new)])
        .with_old(vec![FileSpec::new("game/tie.dat", old.clone())])
        .with_disk("game/tie.dat", lay_out(&old));
    let want = lay_out(&spec.new[0].chunks);
    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let run = rig.run_lib(&["--max-job-mem-budget-bytes", "0"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(run.diag.ascending, Some(true), "a tie goes to ascending");
    assert_eq!(run.diag.salvaged, Some(1));
    assert_eq!(run.diag.salvaged_of, Some(2));
    assert_eq!(run.diag.chunks_reused, Some(1));
    assert_eq!(run.diag.chunks_downloaded, Some(1));
    assert_eq!(run.diag.chunks_kept, Some(0));
    assert_banded_b0_zero_counts(&run);
    assert_eq!(rig.read("game/tie.dat"), want);
    assert_eq!(rig.mock.chunk_hits(), vec!["new_a".to_string()]);
}

/// The **overlapping** layout at cap=0, both source positions: `new_c`'s
/// source past `new_a`'s end salvages (1 of 3), inside it does not (0 of 3).
/// `new_a`/`new_b` have no source at all, so `salvaged_of == 3` pins the
/// Ordered all-bad-chunks denominator against Banded's sourceful-only one.
#[tokio::test]
async fn banded_b0_overlapping_layout() {
    let cases: [(i64, u64, u64, u64, Vec<&str>); 2] = [
        (100, 1, 1, 2, vec!["new_a", "new_b"]),
        (90, 0, 0, 3, vec!["new_a", "new_b", "new_c"]),
    ];
    for (source_at, salvaged, reused, downloaded, fetched) in cases {
        let new = vec![
            chunk("new_a", 0x41, 100, 0),
            chunk("new_b", 0x42, 10, 50),
            chunk("new_c", 0x43, 10, 60),
        ];
        let old = vec![
            chunk("old_filler", 0x58, source_at as usize, 0),
            chunk("old_c", 0x43, 10, source_at),
        ];
        let spec = FixtureSpec::new(vec![FileSpec::new("game/overlap.dat", new.clone())])
            .with_old(vec![FileSpec::new("game/overlap.dat", old.clone())])
            .with_disk("game/overlap.dat", lay_out(&old));
        let rig = Rig::start(&spec).await;
        rig.at_local_version();
        let run = rig.run_lib(&["--max-job-mem-budget-bytes", "0"]).await;
        assert_eq!(
            run.code, 0,
            "source at {source_at}: {}\n{}",
            run.stdout, run.stderr
        );
        assert_eq!(run.diag.ascending, Some(true), "source at {source_at}");
        assert_eq!(run.diag.salvaged, Some(salvaged), "source at {source_at}");
        assert_eq!(
            run.diag.salvaged_of,
            Some(3),
            "source at {source_at}: all bad chunks, incl. source-less new_a/new_b"
        );
        assert_eq!(
            run.diag.chunks_reused,
            Some(reused),
            "source at {source_at}"
        );
        assert_eq!(
            run.diag.chunks_downloaded,
            Some(downloaded),
            "source at {source_at}"
        );
        assert_eq!(run.diag.chunks_kept, Some(0), "source at {source_at}");
        assert_banded_b0_zero_counts(&run);
        assert_eq!(
            rig.read("game/overlap.dat"),
            lay_out(&new),
            "source at {source_at}"
        );
        let hits: Vec<String> = fetched.iter().map(|s| s.to_string()).collect();
        assert_eq!(rig.mock.chunk_hits(), hits, "source at {source_at}");
    }
}

/// **Mixed-direction, down-majority** at cap=0 (20 down, 3 up, uniform
/// 64-byte chunks): ascending keeps the 20 and downloads exactly the last
/// three chunks, in ascending write order.
#[tokio::test]
async fn banded_b0_mixed_shift_down_majority() {
    let spec = mixed_shift(20, 3, 64);
    let want = lay_out(&spec.new[0].chunks);
    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let run = rig.run_lib(&["--max-job-mem-budget-bytes", "0"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(run.diag.ascending, Some(true));
    assert_eq!(run.diag.salvaged, Some(20));
    assert_eq!(run.diag.salvaged_of, Some(23));
    assert_eq!(run.diag.chunks_reused, Some(20));
    assert_eq!(run.diag.chunks_downloaded, Some(3));
    assert_eq!(run.diag.chunks_kept, Some(0));
    assert_banded_b0_zero_counts(&run);
    assert_eq!(rig.read("game/mixed.dat"), want);
    assert_eq!(
        rig.mock.chunk_hits(),
        vec![
            "new_20".to_string(),
            "new_21".to_string(),
            "new_22".to_string()
        ],
        "exactly the three up-moving chunks, in write order"
    );
}

/// **Mixed-direction, up-majority** at cap=0 (3 down, 20 up — the direction
/// the pre-existing mixed fixture does not cover): descending keeps the 20
/// and downloads exactly the first three chunks, in descending write order.
#[tokio::test]
async fn banded_b0_mixed_shift_up_majority() {
    let spec = mixed_shift(3, 20, 64);
    let want = lay_out(&spec.new[0].chunks);
    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let run = rig.run_lib(&["--max-job-mem-budget-bytes", "0"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(run.diag.ascending, Some(false));
    assert_eq!(run.diag.salvaged, Some(20));
    assert_eq!(run.diag.salvaged_of, Some(23));
    assert_eq!(run.diag.chunks_reused, Some(20));
    assert_eq!(run.diag.chunks_downloaded, Some(3));
    assert_eq!(run.diag.chunks_kept, Some(0));
    assert_banded_b0_zero_counts(&run);
    assert_eq!(rig.read("game/mixed.dat"), want);
    assert_eq!(
        rig.mock.chunk_hits(),
        vec![
            "new_2".to_string(),
            "new_1".to_string(),
            "new_0".to_string()
        ],
        "exactly the three down-moving chunks, in descending write order"
    );
}

/// Mixed **sizes**, both directions at once, at cap=0: a 32-byte swap pair
/// beside a 512-byte swap pair ties on count (2=2) and on bytes (544=544),
/// so ascending wins; it keeps `new_s1`/`new_l1` and downloads the other
/// member of each pair. The variable-size form of the tie pin.
#[tokio::test]
async fn banded_b0_mixed_size_swaps_tie_goes_ascending() {
    let old = vec![
        chunk("old_s0", 0x41, 32, 0),
        chunk("old_s1", 0x42, 32, 32),
        chunk("old_l0", 0x43, 512, 64),
        chunk("old_l1", 0x44, 512, 576),
    ];
    let new = vec![
        chunk("new_s1", 0x42, 32, 0),
        chunk("new_s0", 0x41, 32, 32),
        chunk("new_l1", 0x44, 512, 64),
        chunk("new_l0", 0x43, 512, 576),
    ];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/swaps.dat", new)])
        .with_old(vec![FileSpec::new("game/swaps.dat", old.clone())])
        .with_disk("game/swaps.dat", lay_out(&old));
    let want = lay_out(&spec.new[0].chunks);
    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let run = rig.run_lib(&["--max-job-mem-budget-bytes", "0"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(run.diag.ascending, Some(true), "count and bytes both tie");
    assert_eq!(run.diag.salvaged, Some(2));
    assert_eq!(run.diag.salvaged_of, Some(4));
    assert_eq!(run.diag.chunks_reused, Some(2));
    assert_eq!(run.diag.chunks_downloaded, Some(2));
    assert_eq!(run.diag.chunks_kept, Some(0));
    assert_banded_b0_zero_counts(&run);
    assert_eq!(rig.read("game/swaps.dat"), want);
    assert_eq!(
        rig.mock.chunk_hits(),
        vec!["new_s0".to_string(), "new_l0".to_string()]
    );
}

/// The T0.1 planner's **`budget == 0` row** (`banded_zero_budget_live_copies_the_live_set_only`
/// in `reuse.rs`) as an end-to-end fixture: chunk `a` at dest 0, size 4,
/// source 8; chunk `b` at dest 8, size 4, source 0; usable length 12. The
/// planner expects one ascending band, dispositions `[LiveCopy, Download]`,
/// peak 0 and 4 retained bytes — here `new_a` live-copies and `new_b`
/// downloads. (`old_x` only lays out the hole's disk bytes; it is not a
/// target chunk and never enters the bad list.)
#[tokio::test]
async fn banded_b0_planner_zero_budget_row() {
    let old = vec![
        chunk("old_b", 0x42, 4, 0),
        chunk("old_x", 0x58, 4, 4),
        chunk("old_a", 0x41, 4, 8),
    ];
    let new = vec![chunk("new_a", 0x41, 4, 0), chunk("new_b", 0x42, 4, 8)];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/zero_budget.dat", new.clone())])
        .with_old(vec![FileSpec::new("game/zero_budget.dat", old.clone())])
        .with_disk("game/zero_budget.dat", lay_out(&old));
    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let run = rig.run_lib(&["--max-job-mem-budget-bytes", "0"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(
        run.diag.ascending,
        Some(true),
        "bytes tie 4=4 goes ascending"
    );
    assert_eq!(run.diag.salvaged, Some(1));
    assert_eq!(run.diag.salvaged_of, Some(2));
    assert_eq!(run.diag.chunks_reused, Some(1), "the LiveCopy disposition");
    assert_eq!(
        run.diag.chunks_downloaded,
        Some(1),
        "the Download disposition"
    );
    assert_eq!(run.diag.chunks_kept, Some(0));
    assert_banded_b0_zero_counts(&run);
    assert_eq!(rig.read("game/zero_budget.dat"), lay_out(&new));
    assert_eq!(rig.mock.chunk_hits(), vec!["new_b".to_string()]);
}

/// A **kept** chunk beside a downward shift at cap=0: `new_k` is already
/// correct where it belongs, so it is counted kept and never enters the
/// salvage order — `salvaged_of` stays 2 (the bad chunks) while
/// `chunks_total` accounting carries 3.
#[tokio::test]
async fn banded_b0_kept_chunk_beside_a_shift() {
    let size = 64usize;
    let old = vec![
        chunk("old_a", 0x41, size, 0),
        chunk("old_b", 0x42, size, size as i64),
        chunk("old_k", 0x4b, size, 2 * size as i64),
    ];
    let new = vec![
        chunk("new_b", 0x42, size, 0),
        chunk("new_c", 0x43, size, size as i64),
        chunk("new_k", 0x4b, size, 2 * size as i64),
    ];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/kept_shift.dat", new)])
        .with_old(vec![FileSpec::new("game/kept_shift.dat", old.clone())])
        .with_disk("game/kept_shift.dat", lay_out(&old));
    let want = lay_out(&spec.new[0].chunks);
    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let run = rig.run_lib(&["--max-job-mem-budget-bytes", "0"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(run.diag.ascending, Some(true));
    assert_eq!(run.diag.salvaged, Some(1));
    assert_eq!(
        run.diag.salvaged_of,
        Some(2),
        "only the two bad chunks were considered; the kept chunk is not one"
    );
    assert_eq!(run.diag.chunks_reused, Some(1));
    assert_eq!(run.diag.chunks_downloaded, Some(1));
    assert_eq!(run.diag.chunks_kept, Some(1));
    assert_banded_b0_zero_counts(&run);
    assert_eq!(rig.read("game/kept_shift.dat"), want);
    assert_eq!(rig.mock.chunk_hits(), vec!["new_c".to_string()]);
}

/// **Divergent geometry** at cap=0: the transliteration, at budget 0, of
/// `reuse.rs`'s `banded_direction_picks_live_bytes_not_live_count` (chunks
/// a/b/c/d at dests 0/2/4/6, sizes 2/2/2/10, sources 10/12/14/0).
///
/// Ascending keeps three 2-byte chunks (live count 3, live bytes 6);
/// descending keeps one 10-byte chunk (count 1, bytes 10). Ordered's
/// live-count pick would ascend and salvage 3 of 4; the planner's
/// live-bytes pick descends and salvages only `new_d`, downloading
/// a/b/c. Per the user B1(c) decision (2026-12-19) the bytes pick applies
/// at B=0 uniformly - no count-pick exception - so this divergence is the
/// accepted outcome, pinned here (plan T4.2): descending, salvaged 1 of
/// 4, the 10-byte `new_d` live-copied, a/b/c downloaded in descending
/// write order.
#[tokio::test]
async fn banded_b0_divergent_geometry_picks_live_bytes() {
    let old = vec![
        chunk("old_d", 0x44, 10, 0),
        chunk("old_a", 0x41, 2, 10),
        chunk("old_b", 0x42, 2, 12),
        chunk("old_c", 0x43, 2, 14),
    ];
    let new = vec![
        chunk("new_a", 0x41, 2, 0),
        chunk("new_b", 0x42, 2, 2),
        chunk("new_c", 0x43, 2, 4),
        chunk("new_d", 0x44, 10, 6),
    ];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/divergent.dat", new.clone())])
        .with_old(vec![FileSpec::new("game/divergent.dat", old.clone())])
        .with_disk("game/divergent.dat", lay_out(&old));
    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let run = rig.run_lib(&["--max-job-mem-budget-bytes", "0"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(
        run.diag.ascending,
        Some(false),
        "10 live bytes descending beat 6 ascending, count aside (B1(c))"
    );
    assert_eq!(
        run.diag.salvaged,
        Some(1),
        "only the 10-byte chunk retained"
    );
    assert_eq!(
        run.diag.salvaged_of,
        Some(4),
        "the Ordered denominator at B=0: every bad chunk considered"
    );
    assert_eq!(run.diag.chunks_reused, Some(1), "the LiveCopy disposition");
    assert_eq!(run.diag.chunks_downloaded, Some(3));
    assert_eq!(run.diag.chunks_kept, Some(0));
    assert_banded_b0_zero_counts(&run);
    assert_eq!(rig.read("game/divergent.dat"), lay_out(&new));
    assert_eq!(
        rig.mock.chunk_hits(),
        vec![
            "new_c".to_string(),
            "new_b".to_string(),
            "new_a".to_string()
        ],
        "descending write order: new_d live-copied first, then c/b/a download"
    );
}

// ---------------------------------------------------------------------------
// D5 — the trim
// ---------------------------------------------------------------------------

/// The file on disk is **longer** than the target and no source reaches past
/// the target's end, so the dead tail is released **before** the first
/// write.
///
/// The trim's outcome is not in the output contract — the file ends at the
/// target size either way — so the decision is recorded on the in-process
/// diagnostics rather than read back from a log line.
#[tokio::test]
async fn the_dead_tail_is_released_before_the_first_write() {
    let size = 64usize;
    let old = vec![
        chunk("old_a", 0x41, size, 0),
        chunk("old_b", 0x42, size, size as i64),
    ];
    let new = vec![
        chunk("new_a", 0x41, size, 0),
        chunk("new_b", 0x42, size, size as i64),
    ];
    // The disk file carries a third, dead chunk the manifest never mentions.
    let mut on_disk = lay_out(&old);
    on_disk.extend_from_slice(&vec![0x5Au8; size]);
    let spec = FixtureSpec::new(vec![FileSpec::new("game/shrink.dat", new)])
        .with_old(vec![FileSpec::new("game/shrink.dat", old.clone())])
        .with_disk("game/shrink.dat", on_disk.clone());

    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let run = rig.run_lib(&["--max-job-mem-budget-bytes", "0"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert!(
        run.diag.dead_tail_trimmed,
        "the dead tail is released before the first write"
    );
    assert!(!run.diag.trim_deferred, "and it is not deferred as well");
    // The file ends at the target's size, with the tail gone.
    assert_eq!(rig.read("game/shrink.dat"), lay_out(&spec.new[0].chunks));
}

/// A source reaches past the target's end, so the trim **waits** for the
/// end: the tail is not dead weight, and the file grows during the repair.
#[tokio::test]
async fn a_source_past_the_end_defers_the_trim() {
    let size = 64usize;
    // The old file is three chunks; the new one is the last two of them,
    // moved up. The source of `new_c` sits at 128, past the target's end.
    let old = vec![
        chunk("old_a", 0x41, size, 0),
        chunk("old_b", 0x42, size, size as i64),
        chunk("old_c", 0x43, size, 2 * size as i64),
    ];
    let new = vec![
        chunk("new_b", 0x42, size, 0),
        chunk("new_c", 0x43, size, size as i64),
    ];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/shrink.dat", new)])
        .with_old(vec![FileSpec::new("game/shrink.dat", old.clone())])
        .with_disk("game/shrink.dat", lay_out(&old));

    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let run = rig.run_lib(&["--max-job-mem-budget-bytes", "0"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert!(run.diag.trim_deferred, "the trim waits for the end");
    assert!(
        !run.diag.dead_tail_trimmed,
        "and it is not released eagerly as well"
    );
    assert_eq!(rig.read("game/shrink.dat"), lay_out(&spec.new[0].chunks));
}

/// A file that does not shrink is **not trimmed** at all.
#[tokio::test]
async fn a_file_that_does_not_shrink_is_not_trimmed() {
    let size = 64usize;
    let old = vec![
        chunk("old_a", 0x41, size, 0),
        chunk("old_b", 0x42, size, size as i64),
    ];
    let new = vec![
        chunk("new_a", 0x41, size, 0),
        chunk("new_b", 0x43, size, size as i64),
    ];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/same.dat", new)])
        .with_old(vec![FileSpec::new("game/same.dat", old.clone())])
        .with_disk("game/same.dat", lay_out(&old));

    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let run = rig.run_lib(&["--max-job-mem-budget-bytes", "0"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert!(
        !run.diag.dead_tail_trimmed && !run.diag.trim_deferred,
        "a file that does not shrink has no dead tail"
    );
}

// ---------------------------------------------------------------------------
// D6 — the growth
// ---------------------------------------------------------------------------

/// The file on disk is **shorter** than the target: the repair writes only
/// the growth.
///
/// The first chunk is already correct where it belongs, so it is kept and
/// not written; the second has to be fetched and written. The write figure
/// is the growth, not the file's size.
#[tokio::test]
async fn a_file_that_grows_writes_only_the_growth() {
    let size = 64usize;
    let old = vec![chunk("old_a", 0x41, size, 0)];
    let new = vec![
        chunk("new_a", 0x41, size, 0),
        chunk("new_b", 0x42, size, size as i64),
    ];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/grow.dat", new)])
        .with_old(vec![FileSpec::new("game/grow.dat", old.clone())])
        .with_disk("game/grow.dat", lay_out(&old));

    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let run = rig
        .run_lib(&["--max-write-bytes", "1048576", "--repair-mode", "inplace"])
        .await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(
        run.num("summary", "write_bytes"),
        size as u64,
        "only the growth is written"
    );
    assert_eq!(
        run.num("summary", "kept_bytes"),
        size as u64,
        "the chunk that was already right is kept"
    );
    assert_eq!(rig.read("game/grow.dat"), lay_out(&spec.new[0].chunks));
}

// ---------------------------------------------------------------------------
// D7 — the mode
// ---------------------------------------------------------------------------

/// The three modes produce the **same bytes** and leave **no** temp file
/// behind.
///
/// `inplace` writes where the file lies, `temp` writes beside it and renames
/// over it, and `discard` deletes the target and writes it from scratch. The
/// mode is a choice of *how*, not of *what*: every mode ends at the target's
/// bytes, and none leaves a temp file (the temp path's is renamed over the
/// target, so it is swept by the rename).
#[tokio::test]
async fn the_three_modes_produce_the_same_bytes_and_leave_no_temp_file() {
    let size = 64usize;
    let old = vec![
        chunk("old_a", 0x41, size, 0),
        chunk("old_b", 0x42, size, size as i64),
    ];
    let new = vec![
        chunk("new_a", 0x43, size, 0),
        chunk("new_b", 0x44, size, size as i64),
    ];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/mode.dat", new)])
        .with_old(vec![FileSpec::new("game/mode.dat", old.clone())])
        .with_disk("game/mode.dat", lay_out(&old));
    let want = lay_out(&spec.new[0].chunks);

    for mode in ["inplace", "temp", "discard"] {
        let rig = Rig::start(&spec).await;
        rig.at_local_version();
        let run = rig.run_lib(&["--repair-mode", mode]).await;
        assert_eq!(run.code, 0, "{mode}: {}\n{}", run.stdout, run.stderr);
        assert_eq!(
            rig.read("game/mode.dat"),
            want,
            "{mode}: the mode is a choice of how, not of what"
        );
        let leftovers: Vec<String> = std::fs::read_dir(rig.game().join("game"))
            .expect("game/")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{mode}: {leftovers:?}");
    }
}

// ---------------------------------------------------------------------------
// D8 — the resume
// ---------------------------------------------------------------------------

/// The in-place path **re-verifies and continues**: a second run over a
/// damaged file rewrites only the damaged chunk.
///
/// The damage is one chunk's bytes, flipped in the file the first run
/// produced. The second run finds it, rewrites it, and leaves every other
/// byte alone.
#[tokio::test]
async fn the_in_place_path_re_verifies_and_continues() {
    let size = 64usize;
    let old = vec![
        chunk("old_a", 0x41, size, 0),
        chunk("old_b", 0x42, size, size as i64),
    ];
    let new = vec![
        chunk("new_a", 0x43, size, 0),
        chunk("new_b", 0x44, size, size as i64),
    ];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/resume.dat", new)])
        .with_old(vec![FileSpec::new("game/resume.dat", old.clone())])
        .with_disk("game/resume.dat", lay_out(&old));
    let want = lay_out(&spec.new[0].chunks);

    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let first = rig
        .run_lib(&[
            "--scan",
            "--max-write-bytes",
            "1048576",
            "--repair-mode",
            "inplace",
        ])
        .await;
    assert_eq!(first.code, 0, "{}\n{}", first.stdout, first.stderr);
    assert_eq!(rig.read("game/resume.dat"), want);

    // Damage one chunk's bytes.
    let mut damaged = rig.read("game/resume.dat");
    damaged[size] ^= 0xff;
    rig.write("game/resume.dat", &damaged);

    let second = rig
        .run_lib(&[
            "--scan",
            "--max-write-bytes",
            "1048576",
            "--repair-mode",
            "inplace",
        ])
        .await;
    assert_eq!(second.code, 0, "{}\n{}", second.stdout, second.stderr);
    assert_eq!(
        second.num("summary", "damaged_chunks"),
        1,
        "the second run finds exactly the damaged chunk"
    );
    assert_eq!(
        second.num("summary", "write_bytes"),
        size as u64,
        "and rewrites only it"
    );
    assert_eq!(rig.read("game/resume.dat"), want, "the file is restored");
}

// ---------------------------------------------------------------------------
// D9 — a malformed manifest
// ---------------------------------------------------------------------------

/// A hole in the chunk coverage is **zero-filled**, and the file still
/// verifies.
///
/// The manifest claims two chunks and leaves a gap between them, so the gap
/// is a region no chunk writes: without the fill it would keep the old
/// file's bytes, and the whole-file MD5 would reject the result.
#[tokio::test]
async fn a_hole_in_the_coverage_is_zero_filled_and_the_file_verifies() {
    let size = 64usize;
    // [0,64) and [128,192): the gap [64,128) belongs to no chunk.
    let new = vec![
        chunk("new_a", 0x41, size, 0),
        chunk("new_b", 0x42, size, 2 * size as i64),
    ];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/hole.dat", new)]);
    let want = lay_out(&spec.new[0].chunks);
    // The disk file has stale bytes in the hole.
    let mut on_disk = vec![0x5Au8; 3 * size];
    on_disk[..size].copy_from_slice(&want[..size]);
    on_disk[2 * size..].copy_from_slice(&want[2 * size..]);

    let rig = Rig::start(&spec).await;
    rig.write("game/hole.dat", &on_disk);

    let run = rig.run_lib(&["--scan"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(run.num("summary", "repaired"), 1);
    assert_eq!(
        rig.read("game/hole.dat"),
        want,
        "the hole is zero-filled, so the file's MD5 matches"
    );
}

/// The same hole through the temp writer: the `.tmp` is assembled from the
/// downloaded chunks, its hole is zero-filled before promotion, and the
/// renamed result is the same bytes the in-place writer above produces. No
/// `.tmp` is left behind.
#[tokio::test]
async fn a_hole_in_the_coverage_is_zero_filled_by_the_temp_writer() {
    let size = 64usize;
    // [0,64) and [128,192): the gap [64,128) belongs to no chunk.
    let new = vec![
        chunk("new_a", 0x41, size, 0),
        chunk("new_b", 0x42, size, 2 * size as i64),
    ];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/hole.dat", new)]);
    let want = lay_out(&spec.new[0].chunks);
    // The disk file has stale bytes in the hole.
    let mut on_disk = vec![0x5Au8; 3 * size];
    on_disk[..size].copy_from_slice(&want[..size]);
    on_disk[2 * size..].copy_from_slice(&want[2 * size..]);

    let rig = Rig::start(&spec).await;
    rig.write("game/hole.dat", &on_disk);

    let run = rig.run_lib(&["--repair-mode", "temp"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(run.num("summary", "repaired"), 1);
    assert_eq!(
        rig.read("game/hole.dat"),
        want,
        "the hole is zero-filled in the temp, so the file's MD5 matches"
    );
    assert!(
        !rig.game().join("game/hole.dat.tmp").exists(),
        "promotion consumes the temp"
    );
}

/// Two manifest lies the decode/digest gates refuse, failing the file.
///
/// - **not a zstd frame** — the decode is the gate: a body that is not a
///   frame has to be refused rather than landed in the install.
/// - **no payload can match the declared digest** — the manifest's
///   `uncompressed_md5` is the digest gate, and a digest nothing can produce
///   has to fail the chunk rather than land the bytes.
///
/// With `--fail-fast` each exits `3`, fails the one file, and repairs nothing.
#[tokio::test]
async fn refused_chunk_lies_fail_the_file() {
    for (name, lies) in [
        (
            "not a zstd frame",
            Lies {
                not_zstd: vec!["bad".to_string()],
                ..Default::default()
            },
        ),
        (
            "no payload matches the digest",
            Lies {
                wrong_chunk_md5: vec!["bad".to_string()],
                ..Default::default()
            },
        ),
    ] {
        let spec = FixtureSpec::new(vec![FileSpec::new(
            "game/bad.dat",
            vec![chunk("bad", 0x41, 64, 0)],
        )])
        .with_lies(lies);
        let rig = Rig::start(&spec).await;

        let run = rig.run_lib(&["--fail-fast"]).await;
        assert_eq!(run.code, 3, "{name}: {}\n{}", run.stdout, run.stderr);
        assert_eq!(run.num("summary", "failed"), 1, "{name}");
        assert_eq!(run.num("summary", "repaired"), 0, "{name}");
    }
}

/// A manifest whose `compressed_size` **lies** is still repaired: the size is
/// a hint, and the bytes that cross the wire are the ones that count.
#[tokio::test]
async fn a_manifest_that_lies_about_the_size_is_still_repaired() {
    let size = 64usize;
    let new = vec![chunk("new_a", 0x41, size, 0)];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/sized.dat", new)]).with_lies(Lies {
        wrong_chunk_size: vec!["new_a".to_string()],
        ..Default::default()
    });
    let rig = Rig::start(&spec).await;

    let run = rig.run_lib(&["--max-download-bytes", "1048576"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(run.num("summary", "repaired"), 1);
    assert_eq!(
        rig.read("game/sized.dat"),
        lay_out(&spec.new[0].chunks),
        "the file is the target's bytes"
    );
    // The declared size is a hint; the reported figure is the real one.
    assert!(
        run.num("summary", "download_bytes") < 100,
        "the reported bytes are the ones that crossed the wire, not the \
         declared size: {}",
        run.num("summary", "download_bytes")
    );
}

// ---------------------------------------------------------------------------
// the live and the settled figures
// ---------------------------------------------------------------------------

/// The **pair**: the live figure (what the run spent) and the settled one
/// (what it achieved) are the same number in a clean run.
///
/// Nothing was fetched twice and nothing was written twice, so the run's
/// two figures have to agree — in both directions.
#[tokio::test]
async fn the_live_and_the_settled_figures_agree_on_a_clean_run() {
    let size = 64usize;
    let old = vec![
        chunk("old_a", 0x41, size, 0),
        chunk("old_b", 0x42, size, size as i64),
    ];
    let new = vec![
        chunk("new_a", 0x43, size, 0),
        chunk("new_b", 0x44, size, size as i64),
    ];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/pair.dat", new)])
        .with_old(vec![FileSpec::new("game/pair.dat", old.clone())])
        .with_disk("game/pair.dat", lay_out(&old));

    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    let run = rig
        .run_lib(&[
            "--max-download-bytes",
            "1048576",
            "--max-write-bytes",
            "1048576",
        ])
        .await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(
        run.num("summary", "download_bytes_spent"),
        run.num("summary", "download_bytes"),
        "a clean run fetches nothing twice"
    );
    assert_eq!(
        run.num("summary", "write_bytes_spent"),
        run.num("summary", "write_bytes"),
        "a clean run writes nothing twice"
    );
}

/// `local_manifest` says **`ok`** when the local build's manifest loaded, and
/// **`unavailable`** when it did not.
///
/// This is the one degradation that is otherwise invisible: with no local
/// build the reuse map is empty, every chunk downloads, and the run still
/// exits `0`. The key is what tells the two apart.
#[tokio::test]
async fn the_local_manifest_key_says_ok_and_unavailable() {
    let size = 64usize;
    let new = vec![chunk("c0", 0x41, size, 0)];
    let old = vec![chunk("old_c0", 0x41, size, 0)];

    // The local build is served: the key says `ok`.
    let with_local = FixtureSpec::new(vec![FileSpec::new("game/one.dat", new.clone())])
        .with_old(vec![FileSpec::new("game/one.dat", old.clone())]);
    let ok = Rig::start(&with_local).await;
    ok.at_local_version();
    let run = ok.run_lib(&[]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(run.word("summary", "local_manifest"), "ok");

    // The local build is **not** served: the key says `unavailable`, and the
    // run is still green — it just downloaded everything.
    let without_local = FixtureSpec::new(vec![FileSpec::new("game/one.dat", new)]);
    let unavailable = Rig::start(&without_local).await;
    unavailable.at_local_version();
    let run = unavailable.run_lib(&[]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(run.word("summary", "local_manifest"), "unavailable");
}

/// The scope **contains** the run: a path outside `--include` is not added,
/// not removed and not changed.
///
/// The manifest holds three files and the scope names one of them, so the
/// other two — and a file on disk that the manifest does not mention — must
/// come out of the run untouched.
#[tokio::test]
async fn the_scope_contains_the_run() {
    let size = 64usize;
    let spec = FixtureSpec::new(vec![
        FileSpec::new("game/one.dat", vec![chunk("one", 0x41, size, 0)]),
        FileSpec::new("game/two.dat", vec![chunk("two", 0x42, size, 0)]),
        FileSpec::new("game/three.dat", vec![chunk("three", 0x43, size, 0)]),
    ]);
    let rig = Rig::start(&spec).await;
    // Everything on disk is stale, and there is a file the manifest does not
    // mention at all.
    for rel in ["game/one.dat", "game/two.dat", "game/three.dat"] {
        rig.write(rel, &vec![0x5Au8; size]);
    }
    rig.write("game/orphan.dat", &vec![0x5Bu8; size]);
    let before = snapshot(&rig.game());

    let run = rig.run_lib(&["--include", "game/one.dat"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(run.num("summary", "scoped"), 1);
    assert_eq!(
        run.num("summary", "total"),
        1,
        "only the selected file is planned"
    );

    let after = snapshot(&rig.game());
    let outside: Vec<&String> = after
        .keys()
        .filter(|k| k.as_str() != "game/one.dat")
        .filter(|k| before.get(*k) != after.get(*k))
        .collect();
    assert!(
        outside.is_empty(),
        "nothing outside the scope may be added, removed or changed: {outside:?}"
    );
    // The selected file was repaired; the rest were not.
    assert_eq!(rig.read("game/one.dat"), lay_out(&spec.new[0].chunks));
    assert_eq!(rig.read("game/two.dat"), vec![0x5Au8; size]);
    assert_eq!(rig.read("game/orphan.dat"), vec![0x5Bu8; size]);
}

/// A path with a **space** in it survives the `--include` glob.
///
/// The glob is compiled and matched against the `/`-separated rel path, so a
/// space is a character in a path and not a separator in a pattern.
#[tokio::test]
async fn a_path_with_a_space_survives_the_include_glob() {
    let size = 64usize;
    let spec = FixtureSpec::new(vec![FileSpec::new(
        "game/with space.dat",
        vec![chunk("spaced", 0x41, size, 0)],
    )]);
    let rig = Rig::start(&spec).await;
    rig.write("game/with space.dat", &vec![0x5Au8; size]);

    let run = rig.run_lib(&["--include", "game/with space.dat"]).await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);
    assert_eq!(run.num("summary", "total"), 1, "the glob matched the path");
    assert_eq!(
        rig.read("game/with space.dat"),
        lay_out(&spec.new[0].chunks),
        "and the file was repaired"
    );
}

/// The trace log's download records agree with the server's request log.
///
/// `src/sophon.rs` documents `chunk downloaded chunk=<id>` as the supported
/// way to see which chunks were requested. This is the check that the
/// documented last resort actually works — and it is the check that catches a
/// reuse path that silently started downloading.
#[tokio::test]
async fn the_trace_logs_download_records_agree_with_the_servers_request_log() {
    let size = 64usize;
    let old = vec![
        chunk("old_a", 0x41, size, 0),
        chunk("old_b", 0x42, size, size as i64),
    ];
    let new = vec![
        chunk("new_a", 0x43, size, 0),
        chunk("new_b", 0x44, size, size as i64),
    ];
    let spec = FixtureSpec::new(vec![FileSpec::new("game/log.dat", new)])
        .with_old(vec![FileSpec::new("game/log.dat", old.clone())])
        .with_disk("game/log.dat", lay_out(&old));

    let rig = Rig::start(&spec).await;
    rig.at_local_version();
    // This is the one run that needs the per-chunk download records, which
    // are emitted at `trace`; everywhere else `debug` is enough.
    let run = rig
        .run_at_level(LogLevel::Trace, &["--max-job-mem-budget-bytes", "0"])
        .await;
    assert_eq!(run.code, 0, "{}\n{}", run.stdout, run.stderr);

    let asked: BTreeSet<String> = rig.mock.chunk_hits().into_iter().collect();
    let logged = downloaded_chunks(run.log());
    assert_eq!(
        logged, asked,
        "the trace log's download records must agree with the server's request log"
    );
    assert!(!asked.is_empty(), "the case has to download something");
}

// ---------------------------------------------------------------------------
// the fused unit window
// ---------------------------------------------------------------------------

/// One dispatcher row: a single 64-byte hotfix at a `StreamingAssets` rel.
/// The digest is the committed `hotfix_a.blk` fixture's, so the download gate
/// is the real one.
fn overlap_manifest() -> Vec<u8> {
    b"{\"remoteName\":\"blocks/00/11111111.blk\",\
      \"md5\":\"b2d3f56bc197fd985d5965079b5e7148\",\
      \"hash\":\"f7c67301db6713f0\",\"fileSize\":64}\n"
        .to_vec()
}

/// The three manifests come from `manifests`; every CDN prefix points at the
/// hotfix server so the one planned asset resolves to a request we can count.
fn overlap_dispatch(
    manifests: &ScriptedServer,
    hotfix_base: &str,
    body: &[u8],
) -> girpr::test_support::DispatchInfo {
    let mut info = persistent_dispatch(
        manifests.base(),
        "GenshinImpact",
        [
            (ManifestKind::Res, "res.ndjson", body),
            (ManifestKind::Data, "data.ndjson", body),
            (ManifestKind::Silence, "silence.ndjson", body),
        ],
    );
    info.client_game_res_url = format!("{hotfix_base}/game_res");
    info.client_design_data_url = format!("{hotfix_base}/design_data");
    info.client_silence_data_url = format!("{hotfix_base}/silence_data");
    info.client_audio_assets_url = format!("{hotfix_base}/audio_assets");
    info
}

/// The gate between the mock hook holding the first chunk body and the test
/// that observes the hotfix route while it is held.
///
/// `held` is set by the hook, `released` by the test, and `run_done` by the
/// run thread when the run ends — whichever the test is waiting on, a
/// notification wakes it.
struct OverlapGate {
    held: bool,
    released: bool,
    run_done: bool,
}

/// Releases the held chunk body when dropped, so a failed assertion in the
/// observing test still lets the hook and the run it is stalling finish
/// instead of leaving them parked on the gate forever.
struct ReleaseHeldChunk(Arc<(Mutex<OverlapGate>, Condvar)>);

impl ReleaseHeldChunk {
    fn release(&self) {
        let (lock, cv) = &*self.0;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        state.released = true;
        cv.notify_all();
    }
}

impl Drop for ReleaseHeldChunk {
    fn drop(&mut self) {
        self.release();
    }
}

/// One run of the fused window: one base chunk that has to be fetched and one
/// hotfix that has to be downloaded. The base chunk's first body is held at a
/// condvar so it stays outstanding while the test observes the hotfix route.
///
/// No wall-clock duration decides the outcome: the hook signals when it is
/// holding the chunk and then waits until the test releases it, the wait for
/// that signal also ends if the run finishes without reaching the chunk, and
/// the overlap observation waits until the hotfix request is recorded or the
/// run finishes. A seam that neither reaches the chunk nor finishes hangs
/// the case, where the runner reports it slow; no deadline is allowed to
/// declare pass or fail.
async fn overlap_case(jobs: usize) {
    const HOTFIX_A: &[u8] =
        include_bytes!("fixtures/persistent_inputs/samples/fixtures/hotfix_a.blk");
    let body = overlap_manifest();
    let spec = FixtureSpec::new(vec![FileSpec::new(
        "game/overlap.dat",
        vec![chunk("overlap_chunk", 0x41, 64, 0)],
    )]);

    // (the first chunk body is stalled, the test has released it, the run
    // has finished)
    let gate = Arc::new((
        Mutex::new(OverlapGate {
            held: false,
            released: false,
            run_done: false,
        }),
        Condvar::new(),
    ));
    let release = ReleaseHeldChunk(Arc::clone(&gate));
    let hook_gate = Arc::clone(&gate);
    let opts = MockOpts {
        on_first_chunk: Some(Arc::new(move || {
            let (lock, cv) = &*hook_gate;
            let mut state = lock.lock().unwrap();
            state.held = true;
            cv.notify_all();
            while !state.released {
                state = cv.wait(state).unwrap();
            }
        })),
        ..Default::default()
    };

    let rig = Rig::start_with(&spec, opts).await;
    let manifests = ScriptedServer::start(vec![
        Reply::new(200, body.clone()),
        Reply::new(200, body.clone()),
        Reply::new(200, body.clone()),
    ]);
    let hotfix = Arc::new(ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]));
    let mut ctx = ctx_for(rig.game(), &rig.mock, jobs);
    ctx.with_persistent = true;
    ctx.persistent_dispatch_override = Some(persistent_override(overlap_dispatch(
        &manifests,
        hotfix.base(),
        &body,
    )));
    // `girpr::run` is not `Send` (its manifest fetch holds a boxed future), so
    // the run gets its own thread and current-thread runtime. The mock servers
    // live on their own runtimes, so the stalled chunk does not stall the run.
    let run_gate = Arc::clone(&gate);
    let run = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let result = rt.block_on(crate::common::run(ctx));
        // Wake any waiter still observing the gate: a run that ends without
        // the chunk (or the hotfix) ever being reached is an outcome the
        // waiters below decide on, not one they hang on.
        let (lock, cv) = &*run_gate;
        lock.lock().unwrap().run_done = true;
        cv.notify_all();
        result
    });

    // Wait for the stall signal, not for a duration. The waiter runs on the
    // blocking pool so it cannot starve the runtime driving the mock and the
    // repair tasks, and it also ends if the run finishes without ever
    // reaching the chunk — which the assertion then reports.
    let waiter = Arc::clone(&gate);
    let held = tokio::task::spawn_blocking(move || {
        let (lock, cv) = &*waiter;
        let mut state = lock.lock().unwrap();
        while !state.held && !state.run_done {
            state = cv.wait(state).unwrap();
        }
        state.held
    })
    .await
    .unwrap();
    assert!(held, "the base chunk body was never reached");

    if jobs == 1 {
        // The sequential order: every persistent unit finished (and its
        // request was issued) before the first base chunk was served.
        assert!(
            hotfix.hits() >= 1,
            "jobs=1: the hotfix request precedes the base chunk"
        );
        assert!(
            rig.game()
                .join("GenshinImpact_Data/StreamingAssets/AssetBundles/blocks/00/11111111.blk")
                .exists(),
            "jobs=1: the hotfix unit finished before the base chunk was served"
        );
    } else {
        // The overlap: the base chunk is still outstanding, yet the hotfix
        // unit has started and its request is observable. A sequential list
        // cannot produce this observation because the base chunk never opens
        // until the hotfix unit is finished.
        //
        // The waiter parks on the gate condvar instead of spinning: the
        // short timeout there is only the poll interval for re-checking the
        // hotfix server's hit counter, which has no signal of its own, and
        // gate changes (the run finishing) wake it immediately. Parking
        // keeps this thread from starving the hotfix server thread it is
        // waiting for. The observation ends when a hit is recorded or the
        // run finishes without one; the assertion decides on that outcome.
        let waiter = Arc::clone(&gate);
        let observed = {
            let hotfix = Arc::clone(&hotfix);
            tokio::task::spawn_blocking(move || {
                let (lock, cv) = &*waiter;
                let mut state = lock.lock().unwrap();
                loop {
                    if hotfix.hits() > 0 {
                        return true;
                    }
                    if state.run_done || state.released {
                        return false;
                    }
                    state = cv.wait_timeout(state, Duration::from_millis(1)).unwrap().0;
                }
            })
            .await
            .unwrap()
        };
        assert!(
            observed,
            "jobs>=2: no hotfix request while the base chunk is held"
        );
    }

    release.release();

    let (summary, code) = run.join().unwrap().expect("the fused run completes");
    assert_eq!(
        code,
        RunExit::Success,
        "{}",
        summary_record(&summary, code.code()).text()
    );
    assert_eq!(hotfix.hits(), 1, "one hotfix asset, one request");
    assert_eq!(rig.mock.chunk_hits(), vec!["overlap_chunk".to_string()]);
    assert_eq!(rig.read("game/overlap.dat"), lay_out(&spec.new[0].chunks));
    assert_eq!(
        rig.read("GenshinImpact_Data/StreamingAssets/AssetBundles/blocks/00/11111111.blk"),
        HOTFIX_A
    );
    assert_eq!(summary.flags.persistent_repaired, Some(1));
    assert_eq!(summary.flags.persistent_failed, Some(0));
    assert_eq!(
        summary
            .files_repaired
            .load(std::sync::atomic::Ordering::Relaxed),
        2
    );
}

/// At `jobs = 1` the flat window is sequential; at `jobs = 2`
/// the hotfix request is observed while a base chunk is still outstanding.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn persistent_and_base_units_overlap_only_above_one_job() {
    overlap_case(1).await;
    overlap_case(2).await;
}
