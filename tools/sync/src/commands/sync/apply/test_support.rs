//! Test-only defenses against `tracing`'s process-global callsite interest
//! cache, shared by the two scoped-capture helpers in this module's tests.
//!
//! `tracing` caches a callsite's interest the first time it is reached. A
//! sibling test that registers a *fresh* callsite on a thread with no
//! subscriber caches it as `Interest::never()`; a scoped subscriber installed
//! later then silently misses that event. Rebuilding the interest cache when
//! the subscriber is installed heals callsites that are already known, but a
//! sibling can register another one afterwards. With exactly one registered
//! dispatcher, `tracing-core` computes a fresh callsite's interest from the
//! *registering thread's* default (issue #3611, #2874, #2400); with more than
//! one it consults the registry instead. Keeping two level-enabling dispatchers
//! registered for the whole test binary therefore makes registration consult
//! the registry, where these keepers enable every level. They are never
//! installed as defaults, so they capture nothing.
//!
//! Mirrors `girpr_log::test_support::keep_callsites_interested` and the local
//! helper in `app/fetch/src/sophon/patch.rs`. Can go away once a fixed
//! `tracing-core` is upgraded here (current lock: 0.1.36).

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
