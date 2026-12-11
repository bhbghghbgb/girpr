//! girsync — dev-only one-way mirror src(old) -> dst(working dir) with a redb hash cache.
//!
//! Layout: `<folder>/girpr-cache` is a redb file.
//! Backups: `<folder>/girpr-cache-backup-<ts>` and `<folder>/girpr-cache-old-<ts>`
//! (file copies; kept all by default, bounded by `--backup-retain N`). A copy
//! is written under `<folder>/girpr-cache-partial-<ts>` and published under its
//! own name once it is complete, so a name in a copy list never holds half a
//! copy. A published copy carries a record of its own beside it —
//! `<folder>/girpr-cache-hold-backup-<ts>` or
//! `<folder>/girpr-cache-hold-old-<ts>` — which says the copy is in use by
//! the run that published it.
//! Record-only inputs: any path whose final component
//! starts with `girpr-cache`.
//!
//! Module map: `tools/sync/README.md`, "Source layout", is the canonical
//! table (a `mod.rs` is a facade where a module is a directory).
//!
//! Two channels, deliberately separate (**stdout** is the answer, **stderr**
//! the narration; nothing is printed raw) — see the same table's note.
//!
//! The log file's *policy* lives in the shared `girpr-log` crate.

// The cache is an upstream crate aliased here so every `crate::cache::X` call
// site and the public `girsync::cache::X` surface keep their names.
// The acyclic leaves are upstream in `girsync-leaves`, re-exported under their
// old module names so no `crate::X` call site moves; the crate is also
// consumed directly by its own integration tests, without this facade.
pub use girsync_cache as cache;
pub use girsync_leaves::{filter, hardlink, link, rw};
pub mod cli;
pub mod commands;
pub mod config;
pub mod diff;
pub mod effective;
pub mod hash;
pub mod logging;
pub mod planner;
pub mod report;
pub mod scan;
pub mod util;

// The log policy crate, re-exported so a caller of [`run`] can name the type
// of the plan it takes without adding a dependency of its own.
pub use girpr_log;

// The globset crate, re-exported for the same reason: [`Filter::includes`] and
// [`Filter::excludes`] hand back `Compiled`, which holds globset matchers, so a
// caller that wants to build its own glob needs no dependency of its own. It
// comes through `girpr-filter`, the single place that pins the globset version
// both filters compile against.
pub use girpr_filter::globset;

pub use cli::{Cli, Cmd, CommonArgs, RwArgs, TrustArgs, TrustSide};
pub use commands::{
    CompareOutcome, RunOutcome, cmd_compare, cmd_compare_self, cmd_sync, cmd_update,
    compare_detailed, compare_self_detailed, run, run_captured, run_captured_with_hooks,
    run_with_hooks,
};
pub use config::{
    BackupPolicy, CommonOpts, CompareOpts, CompareSelfOpts, GateRelease, LogCtx, ScanMode,
    SyncOpts, TestHooks, TrustOpts, UpdateOpts,
};
pub use effective::{EffRec, ScanStats, SideCapability, SideEntry, SideScan};
// The filter's type and the crate's own way to build its patterns, re-exported
// so a caller that builds a [`CommonOpts`] by hand names one module path: the
// options are at the crate root, so the type of one of their fields has to be
// reachable there too.
//
// The crate's own way is not the only way - [`globset::Glob::new`] builds a
// glob too - but it is the one that names the offending glob. [`Compiled`] is
// the type the compiler hands back, re-exported so a caller can name it.
pub use filter::{Filter, compile_patterns};
pub use girpr_filter::Compiled;
pub use girpr_log::Level;
pub use logging::{LogGuard, init_tracing, plan, subscriber_for};
pub use planner::HashPlan;
pub use report::{OutputFormat, Record, Report, ReportSink, verdict, visit_verdict};
pub use rw::{RwLimits, RwPermit, RwRuntime, RwSide};
