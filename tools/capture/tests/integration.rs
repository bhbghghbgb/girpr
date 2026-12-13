//! Consolidated gircap integration tests.
//!
//! The capture-layout, CLI-contract, recorded-JSON and bundle cases live
//! in one crate root under a single crate-root `common` shim, so the
//! linker work happens once for the suite instead of once per group.
//! Each case is still its own `#[test]`; only its fully-qualified path
//! gains the module prefix. The recorded-JSON golden strings are a
//! module of this root rather than a target of their own.

#[path = "common/mod.rs"]
mod common;

#[path = "capture_layout.rs"]
mod capture_layout;
#[path = "cli_contract.rs"]
mod cli_contract;
#[path = "recorded_json_fixture.rs"]
mod recorded_json_fixture;
#[path = "recorded_json_golden.rs"]
mod recorded_json_golden;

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
