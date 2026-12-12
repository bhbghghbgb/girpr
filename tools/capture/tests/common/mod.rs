//! Thin shim over the gircap test-support library.
//!
//! The mock, world builders and shared-bundle publisher live once in the
//! `gircap-test-support` library, reached through this shim. The mock still
//! constructs every byte locally and borrows nothing from the repair binary
//! (Independence in `docs/gircap/spec.md`); it only depends on gircap's own public seams.

#![allow(dead_code, unused_imports)]

pub use gircap_test_support::*;
