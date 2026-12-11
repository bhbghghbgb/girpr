//! Consolidated sync-apply integration tests.
//!
//! The sync and symlink cases used to be separate Cargo test targets, each
//! linking the whole lib tree. This root keeps one crate-root `common` shim
//! and pulls the case files in as modules, so the linker work happens once
//! for the group instead of once per file. Each case is still its own
//! `#[test]`; only its fully-qualified path gains the module prefixes.

#[path = "common/mod.rs"]
mod common;

#[path = "symlink.rs"]
mod symlink;
#[path = "sync.rs"]
mod sync;
