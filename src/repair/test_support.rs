//! Test-only helpers shared by the repair unit tests.
//!
//! A log line is part of the operator contract for the best-effort paths — a
//! refused audio move, a directory the sweep could not remove — so the tests
//! read it. `with_default` scopes the subscriber to the current thread, but
//! `tracing` caches callsite interest **process-globally**: a sibling test that
//! first emits the same callsite under `NoSubscriber` can cache it as
//! `Interest::never()` and silently empty this capture under threaded
//! `cargo test`. The helpers in `girpr_log::test_support` now install callsite
//! keepers and rebuild interest before running the closure, which is why this
//! shim points at them. Nothing in the library installs a global subscriber
//! (only `main` does).
//!
//! The implementation lives once, in [`girpr_log::test_support`], as a public
//! library surface: nextest runs one process per test and skips doctests, so a
//! helper hidden in one test module cannot be reached by the other test
//! binaries. This module is the thin shim that keeps the existing
//! `crate::repair::test_support::logs_of` call sites unchanged.

pub(crate) use girpr_log::test_support::logs_of;
