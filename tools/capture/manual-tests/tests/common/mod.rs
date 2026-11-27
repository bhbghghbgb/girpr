//! Thin shim over the gircap test-support library.
//!
//! The mock, world builders and shared-bundle publisher live once in the
//! `gircap-test-support` library. This hand-run package reaches them through
//! the same shim the workspace's capture tests use.

#![allow(dead_code, unused_imports)]

pub use gircap_test_support::*;
