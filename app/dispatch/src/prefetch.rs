//! Overlap the two independent metadata GETs without changing `BytesFetcher`.
//!
//! `load_dispatch_keys_with_pin` asks for `config_master.json` and `stamp.json`
//! before it can resolve the per-biz config URL. Both answers are synchronous
//! GETs through the injected [`BytesFetcher`]. This wrapper starts the stamp
//! GET on a short-lived helper thread when the master URL is requested, then
//! performs the master GET on the calling thread. The stamp answer is collected
//! when the caller asks for it.
//!
//! The wrapper changes no URL, body, error text or call order at the trait
//! seam: the caller still sees the master GET settle first, so a master failure
//! still wins. A helper-thread failure is invisible until the caller asks for
//! the stamp.
//!
//! Three edges are handled explicitly:
//!
//! * Once the stamp has been requested — collected from the helper or read
//!   serially — a later master request spawns no further speculative stamp
//!   fetch. Without that, a stamp-before-master caller would pay for a
//!   second, never-collected stamp GET.
//! * The helper reports through a channel instead of a join handle, so
//!   dropping the wrapper can bound its wait: it awaits a pending helper for
//!   at most the drop timeout, then detaches it with a warning rather than
//!   hanging forever on a fetcher that never returns. The trait carries no
//!   deadline, so the bound lives here; the detached thread owns an `Arc`
//!   clone of the fetcher and its late result goes nowhere.
//! * A poisoned state lock is recovered (with a warning) instead of treated
//!   as "no pending helper", which would silently detach the helper thread
//!   and lose its result.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use crate::dispatch::BytesFetcher;
use crate::metadata::{MASTER_URL, STAMP_URL};
use crate::{DispatchError, Result};

/// How long dropping a [`PrefetchingFetcher`] waits for a pending stamp
/// helper before detaching it. One metadata GET in the product transport is
/// already deadline-bounded at this scale; the bound here keeps a fetcher
/// with no deadline of its own from hanging the drop forever.
pub const DEFAULT_DROP_JOIN_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Default)]
struct PrefetchState {
    pending: Option<Receiver<Result<Vec<u8>>>>,
    stamp_seen: bool,
}

/// A `BytesFetcher` that overlaps the master and stamp metadata reads.
pub struct PrefetchingFetcher<F> {
    inner: Arc<F>,
    state: Mutex<PrefetchState>,
    drop_join_timeout: Duration,
}

impl<F> PrefetchingFetcher<F> {
    /// Lock the shared state, recovering a poisoned lock instead of giving
    /// up on it: the guarded state is a plain pending slot plus a flag, so
    /// recovery cannot resurrect a torn value, and abandoning the slot
    /// would detach a live helper thread.
    fn lock_state(&self) -> std::sync::MutexGuard<'_, PrefetchState> {
        match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                tracing::warn!("stamp prefetch state lock poisoned; recovering it");
                poisoned.into_inner()
            }
        }
    }

    fn take_pending(&self) -> Option<Receiver<Result<Vec<u8>>>> {
        self.lock_state().pending.take()
    }
}

impl<F> PrefetchingFetcher<F>
where
    F: BytesFetcher + Send + Sync + 'static,
{
    /// Wrap a shared fetcher with the default drop-join timeout. The shared
    /// owner is what the helper thread and the calling thread both read
    /// through.
    pub fn new(inner: Arc<F>) -> Self {
        Self::with_drop_join_timeout(inner, DEFAULT_DROP_JOIN_TIMEOUT)
    }

    /// Wrap a shared fetcher with an explicit bound on how long `Drop`
    /// waits for a pending stamp helper before detaching it.
    pub fn with_drop_join_timeout(inner: Arc<F>, drop_join_timeout: Duration) -> Self {
        Self {
            inner,
            state: Mutex::new(PrefetchState::default()),
            drop_join_timeout,
        }
    }
}

impl<F> BytesFetcher for PrefetchingFetcher<F>
where
    F: BytesFetcher + Send + Sync + 'static,
{
    fn get(&self, url: &str) -> Result<Vec<u8>> {
        if url == MASTER_URL {
            // A failed spawn only loses the overlap: the serial path below
            // still answers exactly the same bytes. No stamp fetch is
            // spawned once the stamp has been requested, or while one is
            // already in flight.
            let mut state = self.lock_state();
            if !state.stamp_seen && state.pending.is_none() {
                let inner = Arc::clone(&self.inner);
                let (sender, receiver) = channel();
                match std::thread::Builder::new()
                    .name("dispatch-stamp-prefetch".to_owned())
                    .spawn(move || {
                        let result = inner.get(STAMP_URL);
                        let _ = sender.send(result);
                    }) {
                    Ok(_detached) => {
                        state.pending = Some(receiver);
                    }
                    Err(_) => {
                        tracing::debug!("stamp prefetch thread unavailable; reading serially")
                    }
                }
            }
            drop(state);
            return self.inner.get(MASTER_URL);
        }
        if url == STAMP_URL {
            let pending = {
                let mut state = self.lock_state();
                state.stamp_seen = true;
                state.pending.take()
            };
            if let Some(receiver) = pending {
                // Collecting the stamp waits exactly as long as the serial
                // GET would have; only the drop path is time-bounded.
                return receiver.recv().unwrap_or_else(|_| {
                    Err(DispatchError::Transport(
                        "stamp prefetch thread panicked".to_owned(),
                    ))
                });
            }
        }
        self.inner.get(url)
    }
}

impl<F> Drop for PrefetchingFetcher<F> {
    fn drop(&mut self) {
        // A master failure returns before anyone asks for the stamp. Wait
        // for the helper up to the bound rather than leaving a GET (and its
        // fetcher clone) behind unboundedly: a fetcher that never returns
        // must not hang the drop, so past the bound the helper is detached
        // and the detachment is logged.
        if let Some(receiver) = self.take_pending() {
            match receiver.recv_timeout(self.drop_join_timeout) {
                Ok(_) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    tracing::warn!(
                        timeout = ?self.drop_join_timeout,
                        "stamp prefetch did not finish within the drop timeout; detaching it"
                    );
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    tracing::debug!("stamp prefetch thread ended without a result");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;
    use std::time::Instant;

    /// Counts calls per URL; optionally sleeps on the stamp URL.
    struct CountingFetcher {
        stamp_delay: Duration,
        calls: StdMutex<Vec<String>>,
    }

    impl CountingFetcher {
        fn new(stamp_delay: Duration) -> Self {
            Self {
                stamp_delay,
                calls: StdMutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<String> {
            let mut calls = self.calls.lock().expect("call journal").clone();
            calls.sort_unstable();
            calls
        }
    }

    impl BytesFetcher for CountingFetcher {
        fn get(&self, url: &str) -> Result<Vec<u8>> {
            self.calls
                .lock()
                .expect("call journal")
                .push(url.to_owned());
            if url == STAMP_URL {
                std::thread::sleep(self.stamp_delay);
            }
            Ok(url.as_bytes().to_vec())
        }
    }

    #[test]
    fn stamp_before_master_spawns_no_second_stamp_fetch() {
        let inner = Arc::new(CountingFetcher::new(Duration::ZERO));
        let fetcher = PrefetchingFetcher::new(Arc::clone(&inner));
        // Stamp first: read serially, and remember it was served.
        assert_eq!(fetcher.get(STAMP_URL).expect("stamp"), STAMP_URL.as_bytes());
        // A later master request must not spawn a speculative second stamp
        // fetch whose result nobody collects.
        assert_eq!(
            fetcher.get(MASTER_URL).expect("master"),
            MASTER_URL.as_bytes()
        );
        assert_eq!(inner.calls(), [MASTER_URL, STAMP_URL]);
    }

    #[test]
    fn master_stamp_master_fetches_the_stamp_once() {
        let inner = Arc::new(CountingFetcher::new(Duration::ZERO));
        let fetcher = PrefetchingFetcher::new(Arc::clone(&inner));
        assert_eq!(
            fetcher.get(MASTER_URL).expect("master"),
            MASTER_URL.as_bytes()
        );
        assert_eq!(fetcher.get(STAMP_URL).expect("stamp"), STAMP_URL.as_bytes());
        // The stamp was already collected, so this master request reads
        // serially and spawns nothing.
        assert_eq!(
            fetcher.get(MASTER_URL).expect("master"),
            MASTER_URL.as_bytes()
        );
        assert_eq!(inner.calls(), [MASTER_URL, MASTER_URL, STAMP_URL]);
    }

    #[test]
    fn drop_detaches_a_hung_helper_after_the_bound() {
        let inner = Arc::new(CountingFetcher::new(Duration::from_secs(10)));
        let fetcher = PrefetchingFetcher::with_drop_join_timeout(
            Arc::clone(&inner),
            Duration::from_millis(50),
        );
        assert_eq!(
            fetcher.get(MASTER_URL).expect("master"),
            MASTER_URL.as_bytes()
        );
        let started = Instant::now();
        drop(fetcher);
        let waited = started.elapsed();
        assert!(
            waited < Duration::from_secs(2),
            "drop must detach the hung helper instead of joining it: {waited:?}"
        );
        assert_eq!(inner.calls(), [MASTER_URL, STAMP_URL]);
    }

    #[test]
    fn poisoned_state_lock_neither_detaches_nor_refetches() {
        let inner = Arc::new(CountingFetcher::new(Duration::from_millis(20)));
        let fetcher = PrefetchingFetcher::new(Arc::clone(&inner));
        assert_eq!(
            fetcher.get(MASTER_URL).expect("master"),
            MASTER_URL.as_bytes()
        );
        // Poison the state lock while the stamp helper is in flight.
        let poisoned = std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let _guard = fetcher.state.lock().expect("unpoisoned lock");
                    panic!("poison the prefetch state lock");
                })
                .join()
                .is_err()
        });
        assert!(poisoned, "the poisoning thread must have panicked");
        // The pending stamp result is still collected exactly once: the
        // recovered lock hands over the helper's channel instead of
        // detaching the thread and fetching the stamp a second time.
        assert_eq!(fetcher.get(STAMP_URL).expect("stamp"), STAMP_URL.as_bytes());
        assert_eq!(inner.calls(), [MASTER_URL, STAMP_URL]);
    }
}
