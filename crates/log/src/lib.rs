//! The log-file and log-level policy every project in this workspace follows.
//!
//! One crate, three projects: the repair binary (`girpr`), the capture tool
//! (`gircap`) and the mirror (`girsync`). They are separate programs with
//! separate purposes, but they answer the same three questions the same way:
//!
//! - **Where does the log file go?** `<exe-dir>/logs/<project>_<timestamp>.log`,
//!   unless `--log-file` or `<PROJECT>_LOG_FILE` says otherwise — and in a
//!   **debug** build there is no file at all unless one was asked for.
//! - **How loud is each sink?** The console is `info` by default
//!   (`--log-level`); the file is `debug` by default in a debug build and
//!   `info` in a release build (`--log-file-level`, see
//!   [`plan::default_file_level`]).
//! - **What happens when the file cannot be opened?** A warning on stderr,
//!   never a failed run.
//!
//! The rules, and the reasoning behind them, are in [`plan`]; the level names
//! are in [`level`]; the places a broken filter spec is turned into a
//! warning are in [`filter()`] and [`console_filter()`].
//!
//! # What this crate is not
//!
//! It is not a logging *policy*. Each project still owns the guard that keeps
//! its non-blocking writer alive, because each one drains that guard
//! differently, and still chooses its console filter, its file format and its
//! own warning wording. What is shared is the policy — the path, the levels,
//! the precedence, and the names of the environment variables — plus the
//! mechanics in [`install`]: assembling the layer stack, opening the file,
//! making the non-blocking writer and filter, installing the subscriber,
//! and saying where the file went or what went wrong. Two projects that
//! each re-decided those would drift,
//! and the drift would show up as "why does this tool's log file live somewhere
//! else".
//!
//! # Using it
//!
//! ```no_run
//! use girpr_log::{Level, LogOptions, LogPlan};
//!
//! let env = girpr_log::env_options("girpr");
//! let plan = LogPlan::resolve(
//!     "girpr",
//!     LogOptions {
//!         console_level: Level::Info,
//!         file_level: None,
//!         log_file: None,
//!         no_log_file: false,
//!     },
//!     env,
//! );
//! match plan.file_path() {
//!     Some(path) => println!("log file: {}", path.display()),
//!     None => println!("log file: none"),
//! }
//! ```
//!
//! The example is also **run**, as an ordinary test: `cargo nextest` has no
//! doctest support, so a doctest alone would leave the public surface this
//! example uses checked by nothing. See `the_documented_usage_resolves_a_plan`
//! below.

// Unit tests assert with `unwrap`/`expect`; the lint is for code a user runs.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod filter;
pub mod install;
pub mod level;
pub mod plan;

/// Internal mechanics shared by this crate's own unit tests.
#[cfg(test)]
mod test_util;

/// Test-only log-capture helpers (the shared `logs_of` implementation and its
/// JSON-formatted counterpart).
///
/// Public so every test binary can reach them under nextest's one-process-per-
/// test model; off in shipped builds, enabled by each consumer's
/// dev-dependencies. Each consumer keeps a thin `logs_of` shim of its own.
#[cfg(feature = "test-support")]
pub mod test_support;

pub use filter::{console_filter, filter};
pub use install::{
    ConsoleSpec, FileFormat, InstallSpec, InstalledLog, SpanFields, emit_env_warnings, file_sink,
    install_subscriber, open_log_file, subscriber_for, warn_subscriber_install,
};
pub use level::Level;
pub use plan::{
    EnvOptions, LogOptions, LogPlan, default_file_is_written, default_log_path, env_options,
};

/// Parse a level name, for use as a `clap` value parser.
pub fn parse_level(s: &str) -> Result<Level, String> {
    Level::parse(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example in the module docs, **run**.
    ///
    /// `cargo nextest` — the runner this workspace uses — does not support
    /// doctests at all, so the example above would be checked by nothing: the
    /// suite would stay green, and the documentation would be the only place
    /// left claiming otherwise. Mirroring the example here is what keeps it
    /// honest under the runner that is actually used.
    ///
    /// The environment is read rather than assumed: `env_options` may find a
    /// `GIRPR_LOG_FILE` or a `RUST_LOG` in the shell that ran the test, and
    /// what this case is about is the *shape* of the resolution, not the
    /// machine's environment. So the assertions are the ones that hold either
    /// way.
    #[test]
    fn the_documented_usage_resolves_a_plan() {
        let env = env_options("girpr");
        let plan = LogPlan::resolve(
            "girpr",
            LogOptions {
                console_level: Level::Info,
                file_level: None,
                log_file: None,
                no_log_file: false,
            },
            env,
        );
        assert_eq!(plan.project, "girpr");
        assert_eq!(plan.console_level, Level::Info);
        // The console's filter always names the project, whatever `RUST_LOG` said.
        let console = plan.console_filter();
        assert!(console.to_string().ends_with("girpr=info"), "{console}");
        // A file, or the absence of one: both are states the plan can be in,
        // and the example handles both.
        if let Some(path) = plan.file_path() {
            assert!(!path.as_os_str().is_empty(), "{plan:?}");
        }
    }
}
