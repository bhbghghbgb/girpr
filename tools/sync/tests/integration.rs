//! Consolidated girsync integration tests.
//!
//! The planner, command, apply and reporting cases live in one crate root
//! under a single crate-root `common` shim, so the linker work happens
//! once for the suite instead of once per group. Each case is still its
//! own `#[test]`; only its fully-qualified path gains the module prefix.

#[path = "common/mod.rs"]
mod common;

#[path = "hash_mode/main.rs"]
mod hash_mode;
#[path = "helpers.rs"]
mod helpers;
#[path = "lazy/main.rs"]
mod lazy;
#[path = "stat_trust/main.rs"]
mod stat_trust;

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

#[path = "symlink.rs"]
mod symlink;
#[path = "sync.rs"]
mod sync;

#[path = "output.rs"]
mod output;
#[path = "sync_plan/main.rs"]
mod sync_plan;
#[path = "why/main.rs"]
mod why;
