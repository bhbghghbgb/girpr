//! Consolidated capture integration tests.
//!
//! The capture-layout, CLI-contract and recorded-JSON cases used to be
//! separate Cargo test targets, each linking the whole lib tree. This root
//! keeps one crate-root `common` shim and pulls the case files in as
//! modules, so the linker work happens once for the group instead of once
//! per file. Each case is still its own `#[test]`; only its fully-qualified
//! path gains the module prefixes. The recorded-JSON golden strings are a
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
