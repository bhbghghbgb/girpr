//! Shared CLI mechanics: the clap-error/exit decision, the five global flag
//! declarations, the log-file announcement, the exit-table generation
//! mechanism, and the inclusive-range check.
//!
//! A clap parse error has two kinds of outcome: `--help` and `--version` are
//! answers and map to `0`; every other error is a usage error and maps to the
//! caller's own usage code. This crate decides only that number and prints
//! clap's message — it holds no program's exit table and no process boundary.
//! The caller injects the exit, so a tool that flushes stdout before
//! `process::exit` and one that returns `ExitCode` to let destructors run keep
//! their own boundary while sharing the mechanism.
//!
//! An exit table's mechanism — the enum/`ALL`/code mapping and its
//! compile-time pin — is shared here as [`define_exit_table!`]; the codes,
//! meanings and helper methods are each program's own contract. See the macro
//! for the invocation shape.
//!
//! The inclusive-range check for numeric flag values is shared here as
//! [`check_in_range`]; each caller passes its own bounds and keeps its own
//! error wording and exit class.
//!
//! The global flags are declared once as a macro with the caller's published
//! help text passed in as data. See [`global_args!`] for why an item-level
//! macro rather than a flattened struct.

mod argv;
mod exit_table;
mod global;
mod shims;
mod value_ranges;

pub use argv::argv_with_program;
pub use girpr_log::{Level, parse_level};
pub use girpr_report_core::OutputFormat;
pub use global::output_format_parser;
pub use shims::{clap_error_code, log_file_announcement, parse_or_report_error};
pub use value_ranges::{RangeBound, RangeFact, check_in_range};
