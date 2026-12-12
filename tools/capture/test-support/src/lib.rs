//! A local mock of the whole API surface, built by the test.
//!
//! No dependency, no fixture file, and nothing borrowed from the
//! repair binary's own mock: the synthetic manifests, the chunk bodies, the
//! `getBuild` bodies and the four HYP bodies are all *constructed here*,
//! from a [`World`] the test writes. That is the point — a fixture file checked
//! into the tree is a fixture that can only test what it happened to contain,
//! and a mock that shares code with the code under test is a mock that agrees
//! with a bug.
//!
//! ## Why axum serves the mock
//!
//! The mock is the one place where "serve whatever bytes the world says" has to
//! be *obviously* correct, but that is a property of the `World`/`Table` the
//! test builds, not of the wire protocol. `axum` owns the listener, HTTP/1.1
//! parsing, keep-alive, routing and header writing; this module owns only the
//! reply policy (`respond`, `no_such_key`, the fail-once table) that the
//! in-memory `HttpTransport` seam shares byte-for-byte. The listener binds
//! `127.0.0.1:0`, so the no-network property below still holds by construction.
//!
//! ## The bases
//!
//! One listener serves all three families, under different path prefixes:
//!
//! | prefix   | what it answers                                    |
//! |----------|----------------------------------------------------|
//! | `/hyp`   | the four HYP endpoints                             |
//! | `/sophon`| `getBuild`                                          |
//! | `/cdn`   | manifest archives and chunk blobs                  |
//!
//! All three live on `127.0.0.1` with an ephemeral port, so **no test can reach
//! the network even by accident** — there is nothing else to reach. That is the
//! property the suite asserts, so it is enforced by construction rather than by
//! remembering to pass `--hyp-base`.
//!
//! ## Why a library, not an inlined `tests/common` module
//!
//! nextest runs one process per test and skips doctests, so a helper inlined
//! with `mod common;` is compiled into every integration binary. This crate is
//! a public library surface reached through the thin `tests/common/mod.rs`
//! shim: the mock, the world builders and the shared-bundle publisher compile
//! once. It depends on gircap's own public seams (a test-only inversion) and on
//! nothing from the repair binary, so the independence rule in
//! `docs/00-spec.md` §2 still holds.

#![allow(dead_code)]

mod bundle;
mod dispatch;
mod json;
mod python;
mod server;
mod world;

pub use bundle::{BundleVariant, SharedBundle, shared_bundle};
pub use dispatch::{Dispatch, block_on, dispatch, dispatch_with};
pub use json::J;
pub use python::python;
pub use server::{Mock, Recorded};
pub use world::{Archive, Blob, Build, DEGENERATE_PATH, File, World, blob, minimal_bundle};
