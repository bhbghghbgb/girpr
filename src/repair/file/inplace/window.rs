use std::sync::Mutex;

use futures_util::StreamExt;

use super::super::temp::{DownloadedChunk, write_downloaded_chunk};
use super::super::{ChunkStats, FileCtx, FileWrites, PlannedFile};
use anyhow::{Context, Result};

/// Open one read+write handle for a window slot.
///
/// `id` names the chunk that first checks this slot out, so an open failure
/// reports the specific chunk whose handle could not be opened rather than one
/// representative id shared by every slot. The target was opened (and possibly
/// created) before the patch began, so a failure here means it became unwritable
/// in between. The test build counts opens so the pool tests can prove the
/// number of opens is the window, not the chunk count.
fn open_window_handle(path: &std::path::Path, id: &str) -> Result<std::fs::File> {
    #[cfg(test)]
    OPEN_COUNT.with(|n| n.set(n.get() + 1));
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .with_context(|| format!("open {} for chunk {}", path.display(), id))
}

#[cfg(test)]
std::thread_local! {
    /// Opens made by *this* thread. A process-global counter would be moved by
    /// a sibling test that opens a window while this test reads its delta:
    /// nextest isolates each test in its own process, but plain `cargo test`
    /// runs them on concurrent threads in one. Both open call sites in the
    /// tests below run on the test's own thread, so a thread-local keeps the
    /// same per-test accounting under either runner.
    static OPEN_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Reusable handles for the bounded download window.
///
/// One handle per window slot is opened before the window starts and checked
/// out by a future for one chunk. `buffered(window)` keeps at most `window`
/// futures alive, so a free handle is always available and no two writers
/// share a cursor. The chunk sink seeks the checked-out handle to the chunk's
/// offset before the first piece, so a reused handle starts at exactly the
/// position a fresh one would.
struct WindowHandles {
    slots: Mutex<Vec<Option<std::fs::File>>>,
}

impl WindowHandles {
    /// `chunk_ids` holds the ids of the window's chunks in order. Slot `k` is
    /// labelled with chunk `k`, the first chunk that checks it out under
    /// `buffered(window)`, so a failed open names the chunk whose slot failed
    /// rather than the window's first chunk for every slot.
    fn open(path: &std::path::Path, window: usize, chunk_ids: &[&str]) -> Result<Self> {
        debug_assert!(
            !chunk_ids.is_empty(),
            "a window needs at least one chunk id to label its slots"
        );
        let slots = (0..window.max(1).min(chunk_ids.len()))
            .map(|k| open_window_handle(path, chunk_ids[k]).map(Some))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            slots: Mutex::new(slots),
        })
    }

    /// Check out a free handle. The returned guard gives it back on every
    /// exit — success, error, or a dropped future — so the pool never runs
    /// dry while the window is bounded.
    #[allow(clippy::expect_used)] // the bounded window never checks out more handles than the pool holds
    fn take(&self) -> WindowHandle<'_> {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let file = slots
            .iter_mut()
            .find_map(Option::take)
            .expect("the bounded window cannot outgrow its handle pool");
        WindowHandle {
            pool: self,
            file: Some(file),
        }
    }
}

/// One checked-out window handle. Independent because it owns a distinct
/// `File` (and therefore a distinct cursor) until it is returned to the pool.
struct WindowHandle<'a> {
    pool: &'a WindowHandles,
    file: Option<std::fs::File>,
}

impl std::ops::Deref for WindowHandle<'_> {
    type Target = std::fs::File;

    #[allow(clippy::expect_used)] // the file is Some for the whole life of a checked-out handle
    fn deref(&self) -> &Self::Target {
        self.file.as_ref().expect("a checked-out handle")
    }
}

impl std::ops::DerefMut for WindowHandle<'_> {
    #[allow(clippy::expect_used)] // the file is Some for the whole life of a checked-out handle
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.file.as_mut().expect("a checked-out handle")
    }
}

impl Drop for WindowHandle<'_> {
    fn drop(&mut self) {
        if let Some(file) = self.file.take() {
            self.pool
                .slots
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(Some(file));
        }
    }
}

/// Fetch+decode+write the download chunks of a disjoint staged layout in a
/// bounded window.
///
/// The window reuses a pool of handles instead of opening the target once per
/// chunk. Each checked-out handle is a separate `File`, so its cursor cannot
/// move another slot's; the sink seeks it to the chunk's own offset before the
/// first piece, which makes a reused handle behave exactly like a fresh one.
/// The layout has already proved the chunks' ranges are disjoint, so the
/// concurrent writes cannot reach the same bytes; the per-chunk reservation
/// and digest checks are the same ones the sequential path uses, and the
/// shared meter is atomic, so settlement is exact regardless of completion
/// order.
///
/// Results are collected in input order and folded only after every task has
/// finished. That keeps the recorded figures and the reported error
/// deterministic, and it drains tasks whose reservation was already charged
/// when a sibling failed — dropping them mid-flight would leak the charge
/// against the download ceiling.
pub(super) async fn window_download_chunks(
    ctx: &FileCtx,
    file: &PlannedFile,
    base: &reqwest::Url,
    final_path: &std::path::Path,
    idxs: &[usize],
    stats: &mut ChunkStats,
    writes: &mut FileWrites,
) -> Result<()> {
    if idxs.is_empty() {
        return Ok(());
    }
    let window = ctx.chunk_window;
    let chunk_ids = idxs
        .iter()
        .map(|&i| file.chunks[i].id.as_str())
        .collect::<Vec<_>>();
    let pool = WindowHandles::open(final_path, window, &chunk_ids)?;
    // The futures share the pool by reference: each one checks out its own
    // handle, so no future owns the pool itself.
    let pool = &pool;
    let futures = idxs.iter().copied().map(|i| {
        let c = &file.chunks[i];
        async move {
            // A checked-out handle has its own cursor, so this task's seek and
            // streamed writes cannot move another slot's cursor. It is
            // returned to the pool when this future completes (or drops).
            let mut out = pool.take();
            // Per-task accumulators: the shared `stats`/`writes` are borrowed
            // mutably by the caller and cannot be captured by a window task.
            // Their settled bytes are folded below once all tasks are done.
            let mut local_stats = ChunkStats::default();
            let mut local_writes = FileWrites::default();
            write_downloaded_chunk(DownloadedChunk {
                ctx,
                base,
                c,
                out: &mut *out,
                stats: &mut local_stats,
                writes: &mut local_writes,
            })
            .await?;
            Ok::<_, anyhow::Error>((local_stats, local_writes))
        }
    });

    let results = bounded_window(window, futures).await;
    let mut first_error = None;
    for result in results {
        match result {
            Ok((chunk_stats, chunk_writes)) => {
                stats.download_bytes += chunk_stats.download_bytes;
                stats.chunks_downloaded += chunk_stats.chunks_downloaded;
                stats.chunks_staged += chunk_stats.chunks_staged;
                stats.staged_bytes += chunk_stats.staged_bytes;
                writes.settled += chunk_writes.settled;
            }
            Err(e) if first_error.is_none() => first_error = Some(e),
            Err(_) => {}
        }
    }
    match first_error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// Drive futures `window` at a time and return their outputs in input order.
///
/// `buffered` keeps at most `window` futures in flight while preserving the
/// order of results, and `collect` runs every future to completion. Both
/// matter here: bounded overlap without losing deterministic accounting, and
/// no in-flight future dropped with an unsettled reservation.
async fn bounded_window<F, T, E>(
    window: usize,
    futures: impl IntoIterator<Item = F>,
) -> Vec<Result<T, E>>
where
    F: std::future::Future<Output = Result<T, E>>,
{
    futures_util::stream::iter(futures)
        .buffered(window.max(1))
        .collect()
        .await
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    /// The bounded window caps the number of futures alive at once and yields
    /// their outputs in input order. Those are the two properties the download
    /// window relies on: bounded network/decompression overlap, and
    /// deterministic per-file accounting and first-error reporting even though
    /// the fetches complete out of order.
    #[tokio::test]
    async fn the_chunk_window_bounds_in_flight_work_and_keeps_order() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let live = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let count = 12;
        let futures: Vec<_> = (0..count)
            .map(|i| {
                let live = Arc::clone(&live);
                let peak = Arc::clone(&peak);
                async move {
                    let now = live.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    tokio::task::yield_now().await;
                    live.fetch_sub(1, Ordering::SeqCst);
                    Ok::<_, ()>(i)
                }
            })
            .collect();

        let out = bounded_window(3, futures).await;
        assert_eq!(out, (0..count).map(Ok).collect::<Vec<_>>());
        assert!(
            peak.load(Ordering::SeqCst) <= 3,
            "more than three futures were in flight at once"
        );
        assert_eq!(live.load(Ordering::SeqCst), 0, "every future was drained");
    }

    /// The window drives every task to completion even when one of them fails,
    /// so a chunk that reserved download bytes before a sibling failed still
    /// settles its reservation. The first error is reported in input order.
    #[tokio::test]
    async fn the_chunk_window_drains_every_task_and_reports_the_first_error() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let finished = Arc::new(AtomicUsize::new(0));
        let futures: Vec<_> = (0..6)
            .map(|i| {
                let finished = Arc::clone(&finished);
                async move {
                    tokio::task::yield_now().await;
                    finished.fetch_add(1, Ordering::SeqCst);
                    if i == 2 { Err(i) } else { Ok(i) }
                }
            })
            .collect();

        let out = bounded_window(2, futures).await;
        assert_eq!(out[2], Err(2), "the failing chunk is reported in its slot");
        assert_eq!(
            finished.load(Ordering::SeqCst),
            6,
            "no task was dropped with an unsettled reservation"
        );
    }

    /// A pooled open failure names the chunk whose slot failed, not one
    /// representative id shared by every slot. The `open <path> for chunk
    /// <id>` wording is an error contract, so both the given id and the
    /// absence of a different chunk label are pinned here.
    #[test]
    fn a_window_open_error_names_the_given_chunk() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_inplace", "window_open_error");
        let path = dir.join("missing-parent").join("pool.dat");
        let err = open_window_handle(&path, "third").expect_err("a missing parent cannot open");
        let text = format!("{err:#}");
        assert!(text.contains("for chunk third"), "{text}");
        assert!(!text.contains("for chunk first"), "{text}");
        assert!(!text.contains("for chunk second"), "{text}");
    }

    /// The pool opens once per window slot and reuses those handles for every
    /// chunk. Each checked-out handle owns its own cursor, so slots can write
    /// different offsets at the same time; a returned handle is repositioned by
    /// its next chunk's sink, so reuse lands at the chunk's offset rather than
    /// at the previous chunk's cursor.
    #[tokio::test]
    async fn the_window_pool_reuses_independently_cursored_handles() {
        use std::io::{Seek, SeekFrom, Write};

        let dir = girpr_tempdir::TempDir::new("girpr_test_inplace", "window_pool");
        let path = dir.join("pool.dat");
        std::fs::write(&path, vec![0u8; 64]).unwrap();

        let before = OPEN_COUNT.with(|n| n.get());
        let pool = WindowHandles::open(&path, 3, &["first", "second", "third"]).unwrap();
        assert_eq!(
            OPEN_COUNT.with(|n| n.get()) - before,
            3,
            "a pool of three opens three handles, not one per chunk"
        );

        // Three slots live at once, each with its own cursor.
        let mut a = pool.take();
        let mut b = pool.take();
        let mut c = pool.take();
        a.seek(SeekFrom::Start(0)).unwrap();
        a.write_all(b"aaa").unwrap();
        b.seek(SeekFrom::Start(10)).unwrap();
        b.write_all(b"bbb").unwrap();
        c.seek(SeekFrom::Start(20)).unwrap();
        c.write_all(b"ccc").unwrap();

        // Returning and checking out again reuses the same handle; the sink's
        // seek gives it a fresh cursor position.
        drop(a);
        let mut a = pool.take();
        assert_eq!(
            OPEN_COUNT.with(|n| n.get()) - before,
            3,
            "checkout after a return must not open another handle"
        );
        a.seek(SeekFrom::Start(30)).unwrap();
        a.write_all(b"ddd").unwrap();
        a.flush().unwrap();
        b.flush().unwrap();
        c.flush().unwrap();
        drop((a, b, c));

        // Twelve more chunk writes through the same three handles: the pool
        // never opens again, and each reused handle is repositioned by its
        // next chunk before the write.
        for n in 0..12u8 {
            let mut out = pool.take();
            out.seek(SeekFrom::Start(40 + n as u64)).unwrap();
            out.write_all(&[n]).unwrap();
        }

        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[0..3], b"aaa");
        assert_eq!(&bytes[10..13], b"bbb");
        assert_eq!(&bytes[20..23], b"ccc");
        assert_eq!(&bytes[30..33], b"ddd");
        assert_eq!(
            OPEN_COUNT.with(|n| n.get()) - before,
            3,
            "sixteen chunk writes used three opens"
        );

        // Every handle is back: another three checkouts still open nothing.
        let _again = (pool.take(), pool.take(), pool.take());
        assert_eq!(OPEN_COUNT.with(|n| n.get()) - before, 3);
    }
}
