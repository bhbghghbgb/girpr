//! Consolidated bundle integration tests.
//!
//! The bundle-consistency, bundle-diff, matrix, measured-fixture,
//! offline-bundle, published-checksums and schema cases used to be separate
//! Cargo test targets, each linking the whole lib tree. This root keeps one
//! crate-root `common` shim and pulls the case files in as modules, so the
//! linker work happens once for the group instead of once per file. Each
//! case is still its own `#[test]`; only its fully-qualified path gains the
//! module prefixes.

#[path = "common/mod.rs"]
mod common;

#[path = "bundle_consistency.rs"]
mod bundle_consistency;
#[path = "bundle_diff.rs"]
mod bundle_diff;
#[path = "matrix.rs"]
mod matrix;
#[path = "measured_fixture.rs"]
mod measured_fixture;
#[path = "offline_bundle.rs"]
mod offline_bundle;
#[path = "published_checksums_symlink.rs"]
mod published_checksums_symlink;
#[path = "schema.rs"]
mod schema;
