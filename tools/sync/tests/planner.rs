//! Consolidated planner and resolution integration tests.
//!
//! The phase-primitive, hash-mode, lazy-resolution and stat-trust cases used
//! to be separate Cargo test targets, each linking the whole lib tree. This
//! root keeps one crate-root `common` shim and pulls the case files in as
//! modules, so the linker work happens once for the group instead of once
//! per file. Each case is still its own `#[test]`; only its fully-qualified
//! path gains the module prefixes.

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
