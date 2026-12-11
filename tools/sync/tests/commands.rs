//! Consolidated command integration tests.
//!
//! The compare, compare-self, update, CLI-dispatch, cache-backend,
//! rw-limiter and library-surface cases used to be separate Cargo test
//! targets, each linking the whole lib tree. This root keeps one crate-root
//! `common` shim and pulls the case files in as modules, so the linker work
//! happens once for the group instead of once per file. Each case is still
//! its own `#[test]`; only its fully-qualified path gains the module
//! prefixes.

#[path = "common/mod.rs"]
mod common;

#[path = "cli_dispatch.rs"]
mod cli_dispatch;
#[path = "compare.rs"]
mod compare;
#[path = "compare_self.rs"]
mod compare_self;
#[path = "migration_lock.rs"]
mod migration_lock;
#[path = "public_surface.rs"]
mod public_surface;
#[path = "rw_threads/main.rs"]
mod rw_threads;
#[path = "update.rs"]
mod update;
