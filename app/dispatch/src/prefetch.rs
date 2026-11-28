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
//! the stamp, and a pending helper is always joined on drop.

use std::sync::Arc;
use std::sync::Mutex;
use std::thread::JoinHandle;

use crate::dispatch::BytesFetcher;
use crate::metadata::{MASTER_URL, STAMP_URL};
use crate::{DispatchError, Result};

/// A `BytesFetcher` that overlaps the master and stamp metadata reads.
pub struct PrefetchingFetcher<F> {
    inner: Arc<F>,
    pending_stamp: Mutex<Option<JoinHandle<Result<Vec<u8>>>>>,
}

impl<F> PrefetchingFetcher<F> {
    fn take_pending(&self) -> Option<JoinHandle<Result<Vec<u8>>>> {
        self.pending_stamp.lock().ok()?.take()
    }
}

impl<F> PrefetchingFetcher<F>
where
    F: BytesFetcher + Send + Sync + 'static,
{
    /// Wrap a shared fetcher. The shared owner is what the helper thread and
    /// the calling thread both read through.
    pub fn new(inner: Arc<F>) -> Self {
        Self {
            inner,
            pending_stamp: Mutex::new(None),
        }
    }
}

impl<F> BytesFetcher for PrefetchingFetcher<F>
where
    F: BytesFetcher + Send + Sync + 'static,
{
    fn get(&self, url: &str) -> Result<Vec<u8>> {
        if url == MASTER_URL {
            // A poisoned slot or a failed spawn only loses the overlap: the
            // serial path below still answers exactly the same bytes.
            let mut pending = self.pending_stamp.lock().ok();
            let can_start = pending.as_ref().is_some_and(|slot| slot.is_none());
            if can_start {
                let inner = Arc::clone(&self.inner);
                match std::thread::Builder::new()
                    .name("dispatch-stamp-prefetch".to_owned())
                    .spawn(move || inner.get(STAMP_URL))
                {
                    Ok(handle) => {
                        if let Some(slot) = pending.as_mut() {
                            **slot = Some(handle);
                        }
                    }
                    Err(_) => {
                        tracing::debug!("stamp prefetch thread unavailable; reading serially")
                    }
                }
            }
            drop(pending);
            return self.inner.get(MASTER_URL);
        }
        if url == STAMP_URL {
            if let Some(handle) = self.take_pending() {
                return handle.join().unwrap_or_else(|_| {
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
        // A master failure returns before anyone asks for the stamp. Join the
        // helper rather than leaving a GET (and its runtime borrow) behind.
        if let Some(handle) = self.take_pending() {
            let _ = handle.join();
        }
    }
}
