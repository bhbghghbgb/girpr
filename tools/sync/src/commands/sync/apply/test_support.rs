//! Test-only defenses against `tracing`'s process-global callsite interest
//! cache, shared by the two scoped-capture helpers in this module's tests.
//!
//! The girsync consequence: a fresh callsite first reached on a subscriber-less
//! thread can be cached as uninterested and silently missed by a scoped
//! subscriber installed later, so these helpers keep two level-enabling
//! dispatchers registered for the binary's lifetime. The keepers are never
//! installed as defaults, so they capture nothing.
//!
//! The mechanism, the upstream issue and PR links and the locked `tracing-core`
//! version are owned once by `girpr_log::test_support::keep_callsites_interested`
//! (`crates/log/src/test_support.rs`); see there. This crate's prose summary of
//! the consequence is `docs/girsync/design-notes.md`. A product-side twin is the
//! `install_warn_capture` helper in `app/fetch` (search for that symbol).

/// Register (and keep alive) two no-op, everything-enabling dispatchers.
///
/// Idempotent: the `OnceLock` holds them for the lifetime of this test binary,
/// so repeated capture calls from different tests reuse the same pair.
pub(super) fn keep_callsites_interested() {
    static KEEPERS: std::sync::OnceLock<(
        tracing::dispatcher::Dispatch,
        tracing::dispatcher::Dispatch,
    )> = std::sync::OnceLock::new();
    KEEPERS.get_or_init(|| {
        let keeper = || {
            tracing::dispatcher::Dispatch::new(
                tracing_subscriber::fmt()
                    .with_max_level(tracing::Level::TRACE)
                    .with_writer(std::io::sink)
                    .finish(),
            )
        };
        (keeper(), keeper())
    });
}
