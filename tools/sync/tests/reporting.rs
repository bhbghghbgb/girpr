//! Consolidated reporting integration tests.
//!
//! The stdout-contract, why-tag and sync-plan cases used to be separate
//! Cargo test targets, each linking the whole lib tree. This root keeps one
//! crate-root `common` shim and pulls the case files in as modules, so the
//! linker work happens once for the group instead of once per file. Each
//! case is still its own `#[test]`; only its fully-qualified path gains the
//! module prefixes.

#[path = "common/mod.rs"]
mod common;

#[path = "output.rs"]
mod output;
#[path = "sync_plan/main.rs"]
mod sync_plan;
#[path = "why/main.rs"]
mod why;
