//! Subcommand implementations and the `Cli` -> command dispatch.

mod compare;
mod compare_self;
mod sync;
mod update;

pub use compare::{cmd_compare, compare_detailed};
pub use compare_self::{cmd_compare_self, compare_self_detailed};
pub use sync::{cmd_sync, cmd_sync_with_hooks};
pub use update::cmd_update;

pub use crate::report::verdict;

use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::Result;
use tracing::info;

use crate::cli::{Cli, Cmd};
use crate::config::{
    CommonOpts, CompareOpts, CompareSelfOpts, LogCtx, SyncOpts, TestHooks, UpdateOpts,
};
use crate::diff::Diff;
use crate::effective::{ScanStats, Side, SideScan};
use crate::report::{Record, Report, ReportSink, visit_verdict};
use crate::util::elapsed_s;

/// The full result of a `compare` computation, before anything is rendered.
///
/// `cmd_compare` and `cmd_compare_self` expose this so an in-process caller can
/// assert on the *same* verdict, resolved maps and counters the commands render,
/// instead of re-deriving the pipeline in a harness. Rendering (stdout records and
/// the `end` log line) stays in the command; the outcome is pure data.
///
/// `src` is the record/left side and `dst` the folder/right side, so a record-vs-
/// folder audit names the record first, exactly as the reporter does. `src_stats`
/// and `dst_stats` are the work counters of those two sides (`src`/`dst` carry the
/// maps they describe); `src_digests`/`dst_digests` are the per-side digest totals
/// the planner asked for — a plan-level fact the resolved counters cannot show.
#[derive(Debug)]
pub struct CompareOutcome {
    /// The verdict buckets the reporter renders.
    pub diff: Diff,
    /// Resolved left side: effective map plus its phase-C counters.
    pub src: SideScan,
    /// Resolved right side: effective map plus its phase-C counters.
    pub dst: SideScan,
    /// The left side's work counters (the `stats` of [`Self::src`]).
    pub src_stats: ScanStats,
    /// The right side's work counters (the `stats` of [`Self::dst`]).
    pub dst_stats: ScanStats,
    /// Digests the planner asked the left side to compute.
    pub src_digests: usize,
    /// Digests the planner asked the right side to compute.
    pub dst_digests: usize,
    /// The process exit code the command resolves to: `0` in step, `4` if drifted.
    pub code: i32,
}

/// What a side is called, in a message and in a log field.
///
/// "record" or "folder" — the word a label is built from and the word a
/// structured log field carries.
pub(super) fn side_kind(side: &Side) -> &'static str {
    match side {
        Side::Record(_) => "record",
        Side::Folder(_) => "folder",
    }
}

/// How a side is named in a coverage error.
///
/// **One spelling for every command**, so the same side is never named two
/// ways: a side is named by what it *is* — a record or a folder — and by its
/// path.
///
/// The planner knows what a side *can do* but not what it *is*, so this is the
/// caller's one chance to put that into the message, and "the dst side cannot
/// supply…" is not something a user can act on where "the record
/// `D:\game\old\girpr-cache` cannot supply…" is.
///
/// The path says the rest. A record's path is `<folder>/girpr-cache`, so the
/// folder it describes is its parent, and that folder is what the remedy the
/// message ends with repopulates. A side is therefore named by its path and
/// nothing else, and two commands reading the same record name it the same
/// way.
///
/// **The side's own path, not the file its rows live in.** A folder side is
/// named by the root the user pointed at, and its cache file is one file
/// inside that root — so the two answers are different places on disk, and a
/// label that named the file would send a reader to the wrong one. The path
/// that goes into a label is [`Side::path`]; the file is [`Side::cache_file`].
///
/// Every command names its sides through here, including `sync`: its two sides
/// are always folders, and the word beside a folder's path is `folder` there
/// too.
///
/// **Public, so that a caller outside the crate names a side the same way.**
/// A test harness that builds the label itself keeps a second spelling of a
/// rule the commands share, and the two drift the moment the wording changes.
///
/// **The wording is pinned, because the harnesses depend on it.** A label is
/// `record <path>` or `folder <path>` — the word for what the side is, a space,
/// and the side's own path — and `a_side_is_named_by_its_kind_and_its_own_path`
/// in `tests/helpers.rs` holds that text. A rewording is therefore a deliberate
/// change rather than a quiet one: the harnesses that build their labels
/// through here cannot drift apart without the pin saying so.
pub fn side_label(side: &Side) -> String {
    format!("{} {}", side_kind(side), side.path().display())
}

/// Emit every record a diff reports — one per difference plus the `SUMMARY` — and
/// return the exit code: `0` when nothing differs, `4` when something does.
///
/// Shared by `compare` and `compare-self` so the two cannot drift apart in
/// vocabulary or exit code. The caller has already logged the span outcome.
///
/// The records come from [`visit_verdict`], which is *data* rather than text, so
/// [`Report`] alone decides whether a human reads lines or a parser reads JSON.
/// That is also why printing and asserting read the same definitions: there is one
/// definition of a `CHANGED` record, not one in the printer and another in each
/// test.
///
/// The reporting flags are threaded in and nothing else is: the exit code is computed
/// from [`Diff`] below, never from the record stream, so neither `--why` nor
/// `--show-identical` can reach it. That is the property that lets a clean tree with
/// `--show-identical` stay exit `0`, and it is why the two flags stop here rather than
/// being read off the emitted records.
pub(super) fn report_diff(diff: &Diff, report: &Report, why: bool, show_identical: bool) -> i32 {
    visit_verdict(diff, why, show_identical, |rec| report.emit(rec));
    if diff.is_empty() { 0 } else { 4 }
}

/// Report a diff and log the run's `"end"` summary line, returning the exit code.
///
/// Both `compare` and `compare-self` finish this way, so the summary fields and the
/// exit rule live in one place: a new count or a changed exit rule cannot land in
/// one command and miss the other. The code still comes from [`report_diff`], which
/// reads [`Diff::is_empty`]; the logged counters are descriptive and never decide it.
pub(super) fn report_and_finish(
    diff: &Diff,
    report: &Report,
    why: bool,
    show_identical: bool,
    t0: Instant,
) -> i32 {
    let code = report_diff(diff, report, why, show_identical);
    info!(
        missing = diff.missing.len(),
        extra = diff.extra.len(),
        changed = diff.changed.len(),
        type_conflict = diff.type_conflict.len(),
        case_mismatch = diff.case_mismatch.len(),
        total_diff = diff.total(),
        elapsed_s = elapsed_s(t0),
        exit = code,
        "end"
    );
    code
}

/// Everything a caller driving the CLI in-process needs to assert on instead
/// of spawning the binary: the exit code, the records the run emitted, and the
/// error string `main` would have logged on failure.
#[derive(Debug, Clone)]
pub struct RunOutcome {
    /// The process exit code the run resolved to: `0`/`4` from the reporter,
    /// or `3` when a command returned an error, mirroring `main`.
    pub code: i32,
    /// The records the run emitted, in emit order, in the run's `Record` form
    /// (the one both `--output` renderings are derived from).
    pub records: Vec<Record>,
    /// `format!("{:#}", e)` when the command failed, `None` on success — the
    /// same string `main` writes as the `fatal` event.
    pub error: Option<String>,
}

/// Build the shared run context for a dispatch, with the given report sink.
fn log_ctx(cli: &Cli, plan: &girpr_log::LogPlan, sink: ReportSink) -> LogCtx {
    LogCtx {
        level: plan.console_level,
        file_level: plan.file_level,
        file: plan.file.clone(),
        output: cli.output,
        report_sink: sink,
    }
}

/// Dispatch a parsed [`Cli`] to its command, returning the process exit code.
///
/// `plan` is the resolved log policy — where the log file went, and at what
/// level each sink runs. It is passed in rather than resolved here, because
/// the subscriber was installed with it and a second resolution would name a
/// second file: the default path carries a timestamp, and two timestamps are
/// two files.
pub fn run(cli: Cli, plan: &girpr_log::LogPlan) -> Result<i32> {
    // The binary's one source of hooks is the environment, as it always was.
    run_with_hooks(cli, plan, TestHooks::from_env())
}

/// [`run`] with the hooks injected as a value instead of resolved from the
/// environment — the stdout-reporting twin of [`run_captured_with_hooks`],
/// for a caller that drives the dispatch in-process and wants its records
/// on stdout exactly as the binary renders them.
pub fn run_with_hooks(cli: Cli, plan: &girpr_log::LogPlan, hooks: TestHooks) -> Result<i32> {
    let log = log_ctx(&cli, plan, ReportSink::Stdout);
    dispatch(cli, &log, &hooks)
}

/// Run a command in-process and capture what a process test would otherwise
/// read off stdout and stderr: the emitted [`Record`]s, the exit code, and the
/// error string `main` logs on failure.
///
/// This shares the dispatch, the reporter and the exit-code mapping with
/// [`run`] and `main`, so a value asserted here cannot drift from the binary's.
/// Parse-error callers build the `Cli` with [`clap::Parser::try_parse_from`]. Hooks come
/// from the environment, the same fallback the binary uses.
pub fn run_captured(cli: Cli, plan: &girpr_log::LogPlan) -> Result<RunOutcome> {
    run_captured_with_hooks(cli, plan, TestHooks::from_env())
}

/// [`run_captured`] with the process-global hooks injected as a value.
///
/// A test that used to spawn a child just to set a `GIRSYNC_TEST_*` variable
/// passes a [`TestHooks`] here instead; the failure points and error strings
/// the command produces are the ones the env hook produced, but no child and
/// no process-global state are involved. Hooks not set on `hooks` stay at their
/// safe [`Default`] values rather than leaking from the environment — so start
/// from [`TestHooks::from_env`] and override the ones a case cares about when
/// it also wants the runner's inherited hooks (e.g. `NO_FSYNC`).
pub fn run_captured_with_hooks(
    cli: Cli,
    plan: &girpr_log::LogPlan,
    hooks: TestHooks,
) -> Result<RunOutcome> {
    let records = Arc::new(Mutex::new(Vec::new()));
    let log = log_ctx(&cli, plan, ReportSink::Capture(Arc::clone(&records)));
    let (code, error) = match dispatch(cli, &log, &hooks) {
        Ok(code) => (code, None),
        Err(e) => (3, Some(format!("{:#}", e))),
    };
    let captured = records.lock().unwrap_or_else(|e| e.into_inner()).clone();
    Ok(RunOutcome {
        code,
        records: captured,
        error,
    })
}

/// The one `Cli` -> command dispatch behind both [`run`] and [`run_captured`].
///
/// This is where raw CLI strings are validated into [`CommonOpts`]; every later
/// layer works with compiled patterns and checked algorithm lists. `hooks` is
/// the resolved test seam, threaded to the one command that reads it (`sync`);
/// the other commands ignore it.
/// The options `TryFrom` built, with the hooks' cache backend applied over
/// the environment's resolution when the caller injected one. The override
/// is the whole point of carrying the backend on [`TestHooks`]: an
/// in-process run states its backend as data, so no process variable is
/// pinned for it and a sibling run cannot flip it between resolution and
/// open.
fn with_cache_override(common: CommonOpts, hooks: &TestHooks) -> CommonOpts {
    let mut common = common;
    if let Some(backend) = hooks.test_cache {
        common.test_cache = backend;
    }
    common
}

fn dispatch(cli: Cli, log: &LogCtx, hooks: &TestHooks) -> Result<i32> {
    match cli.cmd {
        Cmd::Update { dir, common } => cmd_update(
            UpdateOpts {
                dir,
                common: with_cache_override(CommonOpts::try_from(common)?, hooks),
            },
            log,
        ),
        Cmd::Compare {
            src,
            dst,
            trust,
            common,
        } => cmd_compare(
            CompareOpts {
                src,
                dst,
                trust: trust.into(),
                common: with_cache_override(CommonOpts::try_from(common)?, hooks),
            },
            log,
        ),
        Cmd::CompareSelf {
            dir,
            no_trust_cached_hashes,
            common,
        } => cmd_compare_self(
            CompareSelfOpts {
                dir,
                no_trust_cached_hashes,
                common: with_cache_override(CommonOpts::try_from(common)?, hooks),
            },
            log,
        ),
        Cmd::Sync {
            src,
            dst,
            missing_only,
            keep_extra,
            trust,
            common,
        } => cmd_sync_with_hooks(
            SyncOpts {
                src,
                dst,
                trust: trust.into(),
                missing_only,
                keep_extra,
                common: with_cache_override(CommonOpts::try_from(common)?, hooks),
            },
            log,
            hooks,
        ),
    }
}
