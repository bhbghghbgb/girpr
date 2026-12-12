//! Thin entry point: parse, install tracing, run the pipeline, print `SUMMARY`,
//! flush the log, return the exit code. All behavior lives in the library.

use std::process::ExitCode;

use clap::Parser;

use girpr::{
    Args, RunCtx, RunExit, RunFailure, flush_log, init_tracing, log_file_announcement,
    run as repair_run,
};
// The binary is a direct consumer of the report plane, not just of the facade's
// re-export: an edit to repair leaves this crate and its tests cached.
use girpr_report::{emit, summary_record};

fn main() -> ExitCode {
    let args = parse_args();
    // Logging first: everything after this point is diagnosable from the file.
    // Read off `args` before `into_ctx` consumes it — the flag layer is live
    // even for a run that is about to fail validation.
    let plan = init_tracing(
        args.globals.log_level,
        args.globals.log_file_level,
        args.globals.log_file.as_deref(),
        args.globals.no_log_file,
    );
    // `init_tracing` already announced the path into the file. But the caller who
    // passed `--log-file` (or `GIRPR_LOG_FILE`) asked for *this* file and never
    // saw the timestamped default, so acknowledge it outside the tracing layers:
    // a `tracing::info!` would be filtered out of stderr by the very
    // `--log-level` the caller chose, and an unfiltered run means a caller who
    // lost the log can still find it. A file that could not be opened was
    // already warned about on raw stderr and cleared from the plan, so this
    // echo stays silent for it rather than naming a file never written to.
    if let Some(line) = log_file_announcement(&plan) {
        eprintln!("{line}");
    }

    // The one production env read: the process environment is handed to
    // `into_ctx` as the endpoint source, which resolves and validates the
    // `GIRPR_*_BASE` values there; nothing downstream re-reads them.
    let ctx = match args.into_ctx(&|name: &str| std::env::var_os(name)) {
        Ok(c) => c,
        Err(e) => {
            // Post-parse validation failures are usage errors
            // (`RunExit::Usage`, `docs/girpr/machine-contracts.md` / `docs/girpr/repair-chunk-spec.md`, Inputs / outputs), with one typed
            // exception: a `--resume` record that cannot be opened or read
            // for I/O reasons arrives as a `RunFailure` inside the error
            // and keeps the write class it was raised with.
            let failure = RunFailure::from_context_error(e);
            let label = if failure.exit_code == RunExit::Usage {
                "usage error"
            } else {
                "error"
            };
            tracing::error!("{label}: {:#}", failure.source);
            eprintln!("ERROR {:#}", failure.source);
            flush_log();
            return exit_code(failure.exit_code);
        }
    };

    // Repair file tasks do their synchronous disk I/O on the blocking pool,
    // so async workers are free for timers and network polling no matter how
    // many files are in flight. Size the runtime from the host alone; `--jobs`
    // bounds the file window, not the worker set.
    let available = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let workers = worker_threads(available);
    tracing::info!(
        worker_threads = workers,
        jobs = ctx.jobs,
        "runtime sized independently of the file window"
    );

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            // A runtime that cannot start (resource exhaustion, host thread
            // limits) is an environment failure, not a usage error: the
            // caller did nothing wrong. It takes the write class, the
            // documented status for failures outside the request.
            let (status, message) = runtime_start_failure(e);
            eprintln!("ERROR {message}");
            flush_log();
            return exit_code(status);
        }
    };

    let code = runtime.block_on(run(ctx));
    flush_log();
    exit_code(code)
}

/// Classify a failure to build the async runtime.
///
/// Resource exhaustion while starting worker threads is an environment
/// failure: it is named as such and takes the write class (`3`), the status
/// reserved for failures that are not a bad request, not metadata/network,
/// and not a caller-requested ceiling.
fn runtime_start_failure(e: std::io::Error) -> (RunExit, String) {
    (
        RunExit::Write,
        format!("failed to start runtime (environment/resource failure): {e:#}"),
    )
}

/// Map a documented exit status to what the process returns.
///
/// [`RunExit`] is the pipeline's only exit type; this is where it becomes the
/// process status. `#[repr(u8)]` makes the byte conversion infallible, so a
/// documented variant cannot wrap into an unrelated status.
fn exit_code(status: RunExit) -> ExitCode {
    ExitCode::from(status.process_status())
}

/// Worker threads for the async runtime.
///
/// A function of host parallelism only: repair file work runs on the blocking
/// pool, so the worker set never scales with the `--jobs` file window. Keep a
/// small floor and one spare worker for the run's own orchestration, timers
/// and network polling. The addition saturates so a pathological host count
/// cannot overflow the thread count.
fn worker_threads(available: usize) -> usize {
    available.max(2).saturating_add(1)
}

/// Run the pipeline and return the process exit code.
///
/// The caller builds the runtime first, so nothing here decides *how* the
/// pipeline is scheduled.
async fn run(ctx: RunCtx) -> RunExit {
    // `output` is logged with the rest of the run's shape because every data-plane
    // line in the file after this one is rendered in it. A log file with no
    // record of the plane is a log file whose `SUMMARY` line cannot be parsed
    // by the same reader that parses stdout.
    let output = ctx.output;
    tracing::info!(
        "girpr start game_path={} biz={} jobs={} purge_after={} purge_before={} check_only={} dry_run={} output={}",
        ctx.game_dir.display(),
        ctx.biz.as_str(),
        ctx.jobs,
        ctx.purge_after,
        ctx.purge_before,
        ctx.check_only,
        ctx.dry_run,
        output
    );

    match repair_run(ctx).await {
        Ok((summary, code)) => {
            // The run's last record. This is the only `SUMMARY` call site: a
            // phase never emits it, so every non-fatal return path ends with
            // exactly one. A fatal `Err` below prints `FATAL` and no `SUMMARY`.
            // stdout for parsing + log so a stderr-only capture still keeps it.
            emit(&summary_record(&summary, code.code()), output);
            code
        }
        Err(f) => {
            tracing::error!("fatal(exit={}): {:#}", f.exit_code.code(), f.source);
            eprintln!("FATAL {:#}", f.source);
            RunExit::from(f)
        }
    }
}

/// Parse the command line, mapping every argument-level failure to
/// [`RunExit::Usage`].
///
/// `clap`'s own `parse()` exits `2` on a bad flag, which would collide with
/// [`RunExit::Metadata`]; only `--help` / `--version` keep the conventional
/// `0`. The shared `parse_or_report_error` prints clap's message and maps the
/// error kind with this binary's own usage status. This runs before
/// `init_tracing`, so a usage error creates no log file and there is no
/// non-blocking worker to drain: `process::exit` skipping destructors is
/// harmless here. Every path that does install logging flushes the worker
/// through `flush_log` before returning (see below), so the explicit seam
/// covers all exits that have a log tail to lose.
fn parse_args() -> Args {
    girpr_cli::parse_or_report_error(Args::try_parse(), RunExit::Usage.process_status(), |code| {
        std::process::exit(i32::from(code))
    })
}

#[cfg(test)]
mod tests {
    use super::{exit_code, runtime_start_failure, worker_threads};
    use girpr::RunExit;
    use std::process::ExitCode;

    #[test]
    fn worker_threads_arithmetic() {
        // (host parallelism, expected worker count). A small floor keeps at
        // least two workers on a single-CPU host; the spare one is for timers
        // and network polling. A pathological host count saturates, no overflow.
        for (available, expected) in [(1usize, 3usize), (2, 3), (8, 9), (usize::MAX, usize::MAX)] {
            assert_eq!(
                worker_threads(available),
                expected,
                "worker_threads({available})"
            );
        }
    }

    #[test]
    fn a_runtime_that_cannot_start_is_an_environment_failure_not_usage() {
        // Injected at the mapping point: actually exhausting host threads to
        // make the builder fail is neither portable nor kind to the runner.
        let (status, message) = runtime_start_failure(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "cannot spawn worker thread",
        ));
        assert_eq!(status, RunExit::Write);
        assert_eq!(exit_code(status), ExitCode::from(3));
        assert!(message.contains("failed to start runtime"), "{message}");
        assert!(message.contains("environment/resource"), "{message}");
        assert!(message.contains("cannot spawn worker thread"), "{message}");
        assert!(!message.contains("usage"), "{message}");
    }

    #[test]
    fn the_runtime_is_sized_by_the_host_not_the_file_window() {
        // The worker count is a function of host parallelism alone, with a
        // small fixed floor and one spare — never the `--jobs` file window.
        for (available, expected) in [(1usize, 3usize), (4, 5), (64, 65)] {
            assert_eq!(worker_threads(available), expected);
        }
        // Stable across calls: no hidden dependence on mutable state.
        assert_eq!(worker_threads(4), worker_threads(4));
    }

    /// The documented exit statuses, in numeric order.
    ///
    /// `RunExit`'s exhaustive list is crate-internal, so this binary target,
    /// unlike the crate's own unit tests, cannot read it and names the
    /// statuses itself. The wildcard-free `match` is generated from the same
    /// list: a new `RunExit` variant stops the build here until it is added,
    /// and the numeric pin in the test then holds it to its documented number.
    /// That makes the duplicate list deliberate — only a `pub` item crosses
    /// the target boundary, and widening the API for one test list is not
    /// worth it.
    ///
    /// The type is spelled `RunExit` because it is the only enum with this
    /// process-status guard. A second one would make the type a parameter
    /// (`$ty:ident`, used as `fn($ty)` and `$ty::$variant`) so the call site
    /// names the enum it pins.
    macro_rules! documented_exit_codes {
        ($($variant:ident),+ $(,)?) => {{
            let _: fn(RunExit) = |status| match status {
                $(RunExit::$variant => {}),+
            };
            [$(RunExit::$variant),+]
        }};
    }

    #[test]
    fn the_documented_exit_codes_reach_the_process_unchanged() {
        let codes = documented_exit_codes!(Success, Usage, Metadata, Write, CheckFailed, Limit,);
        for (number, status) in codes.into_iter().enumerate() {
            assert_eq!(
                exit_code(status),
                ExitCode::from(number as u8),
                "{status:?}"
            );
        }
    }
}
