use std::io::{BufWriter, Seek, SeekFrom, Write};

use anyhow::{Context, Result};
use girpr_chunk_cost::nonneg;

use super::super::{
    COPY_BUF, ChunkStats, FileCtx, FileWrites, note_write, reserve_write,
    settle_download_reservation,
};

use crate::repair::scope::ledger::StoppedBy;
use crate::sophon::{self, SophonChunk};

/// The sink of a streamed chunk: the decoded bytes go straight into the
/// target file, at the chunk's offset.
///
/// Both repair modes download through this sink: the temp path writes the
/// `_tmp`, and the in-place path writes the target itself.
///
/// **The write ceiling is charged per piece**, the way each mode's reuse copy
/// charges it: the temp path copies from a verified local slice in
/// [`super::reuse_slice::try_reuse_slice`], while the in-place path copies inside the file in
/// [`copy_within`](super::super::copy_within). Both reserve every piece before it
/// lands, so a chunk is written piece by piece and a ceiling that trips in the
/// middle of a chunk stops the run in the middle of a chunk.
/// `docs/girpr/machine-contracts.md` (resource ceilings) already documents
/// that a runtime hard stop leaves the work done in place,
/// and the next run re-verifies and continues.
/// Capacity of the sink's write buffer: the repair writers' shared piece
/// size, so the pieces arriving from the decoder coalesce into large writes
/// instead of one syscall per piece. The write ceiling is still charged per
/// piece on the logical bytes; only the syscalls coalesce.
const SINK_BUFFER: usize = COPY_BUF;

struct ChunkFileSink<'a, W: Write + Seek> {
    ctx: &'a FileCtx,
    file: BufWriter<&'a mut W>,
    offset: u64,
    written: u64,
}

impl<'a, W: Write + Seek> ChunkFileSink<'a, W> {
    /// Position the file at the chunk's offset once. The sink then writes
    /// sequentially: it holds the only `&mut W` for the stream, so no other
    /// writer can move the cursor behind it.
    fn new(ctx: &'a FileCtx, file: &'a mut W, offset: u64) -> std::io::Result<Self> {
        file.seek(SeekFrom::Start(offset))?;
        Ok(Self {
            ctx,
            file: BufWriter::with_capacity(SINK_BUFFER, file),
            offset,
            written: 0,
        })
    }

    /// How many bytes have landed in the file.
    fn written(&self) -> u64 {
        self.written
    }
}

impl<W: Write + Seek> Write for ChunkFileSink<'_, W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        // The write ceiling counts this piece: it goes into the install, and
        // the ceiling counts what lands there.
        reserve_write(self.ctx, buf.len() as u64).map_err(std::io::Error::other)?;
        // The cursor was placed at the chunk's offset in `new`, and this sink
        // is the only writer for the stream, so the piece lands where the
        // previous one ended. The buffer coalesces pieces into large writes;
        // `restart` and `flush` are what force them out, so a write error
        // surfaces at those points rather than at the piece that failed.
        // `restart` is what repositions the cursor.
        self.file.write_all(buf)?;
        self.written += buf.len() as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

impl<W: Write + Seek> sophon::ChunkSink for ChunkFileSink<'_, W> {
    fn restart(&mut self) -> std::io::Result<()> {
        // Flush first: the failed attempt's buffered tail must land at its
        // sequential position before the cursor moves back to the offset, or
        // the seek would reposition a dirty buffer and the retry's bytes
        // would land at the wrong place. A refused flush fails the restart
        // here rather than seeking over unwritten bytes.
        self.file.flush()?;
        // A retry starts the chunk over. The failed attempt's bytes are in the
        // file, and they are about to be overwritten by the same chunk's
        // bytes — the region was wrong before the write and it is wrong now.
        self.written = 0;
        self.file.get_mut().seek(SeekFrom::Start(self.offset))?;
        Ok(())
    }
}

/// One chunk to download into a file: where it comes from, where its decoded
/// bytes land, and the per-file counters the write updates.
pub(in super::super) struct DownloadedChunk<'a, W: Write + Seek> {
    pub(in super::super) ctx: &'a FileCtx,
    /// The file's base URL, resolved once for the whole file.
    pub(in super::super) base: &'a reqwest::Url,
    pub(in super::super) c: &'a SophonChunk,
    pub(in super::super) out: &'a mut W,
    pub(in super::super) stats: &'a mut ChunkStats,
    pub(in super::super) writes: &'a mut FileWrites,
}

/// Download → zstd decode → digest → write at the chunk offset.
///
/// The chunk is **streamed**: the compressed body is decoded as it arrives and
/// the decoded bytes are written into the target as they are produced, so the
/// chunk is never resident as a whole. The digest is therefore known when the
/// stream ends — one byte too late to gate the write, which is the invariant
/// the file module's doc answers for.
///
/// NOTE(starward-parity): Starward writes the decompressed chunk straight into
/// the file and gates on the whole-file MD5; this is the same shape.
/// Starward parity (pinned checkout): the stream-into-file branch of
/// `GameInstallHelper.DownloadChunksToFileAsync` in
/// `reference-projects/Starward/src/Starward.RPC/GameInstall/GameInstallHelper.cs`.
///
/// # Threading
///
/// This future is polled by the file task that owns it, and that task is
/// driven with `Handle::block_on` on Tokio's blocking pool (see
/// `join_file_tasks` in the file module). The zstd decode and the
/// `ChunkFileSink` writes therefore already run on a blocking thread. Keep the
/// stream call there: an extra `spawn_blocking` hop would be redundant, and
/// moving it back onto a runtime worker would put the disk work where it
/// starves timers and network polling. `stream_chunk_to` needs no wrapper here
/// because its blocking-context contract is already met.
pub(in super::super) async fn write_downloaded_chunk<W: Write + Seek>(
    chunk: DownloadedChunk<'_, W>,
) -> Result<()> {
    let DownloadedChunk {
        ctx,
        base,
        c,
        out,
        stats,
        writes,
    } = chunk;
    // Reserve before fetching, not after: the pre-flight estimate is a *lower
    // bound* (a reuse slice whose MD5 fails falls back to a download), so this
    // compare-and-swap is what actually bounds the run. Reserving the manifest's
    // `compressed_size` keeps the stop exact under `--jobs N` instead of
    // overshooting by up to N-1 chunks, and the real byte count is folded back
    // in below so `SUMMARY download_bytes` stays the true figure.
    let reserved = nonneg(c.compressed_size);
    if !ctx.summary.reserve_download_bytes(reserved) {
        ctx.summary.stop(StoppedBy::Download);
        tracing::warn!(
            limit = ?ctx.summary.max_download_bytes(),
            have = ctx.summary.download.live(),
            "download-bytes ceiling reached -> stopping the run"
        );
        anyhow::bail!("download-bytes ceiling reached before chunk {}", c.id);
    }
    let expected = nonneg(c.uncompressed_size);
    // The seek is the only thing that can fail before the fetch starts. It
    // happens after the reservation, so a failure refunds it: no byte crossed
    // the wire, and a leaked reservation would count against the ceiling for
    // the rest of the run.
    let mut sink = match ChunkFileSink::new(ctx, &mut *out, nonneg(c.offset)) {
        Ok(sink) => sink,
        Err(e) => return Err(settle_seek_failure(ctx, reserved, &c.id, e)),
    };
    // What the fetch really spent, across every attempt: the checks below run
    // after the stream ends, so on failure the bytes of the attempt that died
    // mid-body would otherwise be lost. A chunk can therefore spend up to
    // ATTEMPTS × reserved in this call, and up to ATTEMPTS × MAX_ATTEMPTS
    // partial bodies per chunk per run. They crossed the wire, and the
    // ceiling is a ceiling: a settle that pushes the live figure past it trips
    // the stop right there, even if this was the run's last chunk.
    let mut consumed = 0u64;
    // Polled on the file task's blocking-pool thread; the decode and sink
    // writes below are synchronous. No spawn_blocking wrapper here — that
    // would duplicate the context the file task already provides.
    let digest = match sophon::stream_chunk_to(sophon::ChunkFetch {
        client: &ctx.http,
        backoff: &ctx.backoff,
        base,
        id: &c.id,
        decoders: &ctx.decoders,
        expected,
        max_compressed: reserved,
        consumed: &mut consumed,
        sink: &mut sink,
        tap: None,
    })
    .await
    {
        Ok(d) => d,
        Err(e) => {
            settle_download_reservation(&ctx.summary, reserved, consumed, "a body");
            return Err(e).with_context(|| format!("chunk {}", c.id));
        }
    };
    // The decoded bytes are buffered in the sink, so the stream ending is not
    // the chunk landing: force the tail out now, and let a refused flush fail
    // the chunk here — with the reservation settled on the wire bytes —
    // instead of leaving the bytes unwritten under a successful verdict.
    // Callers read the file back through their own handle after this returns,
    // so nothing may still be sitting in the sink's buffer.
    if let Err(e) = sink.flush() {
        settle_download_reservation(&ctx.summary, reserved, consumed, "a body");
        return Err(e).with_context(|| format!("chunk {}", c.id));
    }
    // The body may not exceed its reservation (`stream_chunk_to` refuses one
    // that does), and a failed attempt's partial body is in `consumed` too, so
    // the live figure is what crossed the wire rather than the manifest's claim.
    settle_download_reservation(&ctx.summary, reserved, consumed, "a body");
    let actual = digest.compressed_bytes;
    stats.download_bytes += actual;
    tracing::trace!(chunk = %c.id, compressed_bytes = actual, decompressed_bytes = digest.bytes, "chunk decoded");
    // The size and the digest are checked **after** the stream ends, which is
    // after the last byte has been written. A mismatch fails the attempt, and
    // the attempt's bytes are handed back by the caller.
    //
    // The write is counted **after** the checks, so a chunk that never
    // validated contributes nothing to the reported `write_bytes`. The bytes
    // are still spent — the live counter the ceiling reads has them — but the
    // run's answer to "how much did the repair rewrite" does not move because
    // the network was flaky.
    if digest.bytes != expected {
        anyhow::bail!(
            "chunk {} size mismatch: expect {} got {}",
            c.id,
            c.uncompressed_size,
            digest.bytes
        );
    }
    if !digest.md5.matches_hex(&c.uncompressed_md5) {
        tracing::debug!(chunk = %c.id, expect_md5 = %c.uncompressed_md5, actual_md5 = %digest.md5, "chunk md5 mismatch");
        anyhow::bail!("chunk {} md5 mismatch", c.id);
    }
    note_write(ctx, writes, sink.written())?;
    stats.chunks_downloaded += 1;
    Ok(())
}

/// Settle a chunk whose sink could not be positioned, then report the seek
/// failure.
///
/// The reservation is taken before the seek, so a failed seek must give it
/// back whole: no byte crossed the wire, and a reservation left behind would
/// count against the ceiling for the rest of the run. Keeping the refund and
/// the error together is what makes that invariant hold on this path.
fn settle_seek_failure(
    ctx: &FileCtx,
    reserved: u64,
    chunk: &str,
    error: std::io::Error,
) -> anyhow::Error {
    settle_download_reservation(&ctx.summary, reserved, 0, "a body");
    anyhow::Error::new(error).context(format!("seek to chunk {chunk} offset"))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{chunk_at, test_ctx};
    use super::*;

    use std::sync::Arc;

    use crate::report::Summary;
    use crate::sophon::ChunkSink;

    /// A sink that can be written but not positioned: every seek is refused,
    /// the way a stream that cannot be rewound presents itself. It records
    /// what the writer attempted, so a test can tell a refused seek from a
    /// path that never ran.
    ///
    /// Each refused seek also records the live download figure it saw. That
    /// pins the order: the figure after the failure is zero whether the chunk
    /// was reserved and then refunded or never reserved at all, so only the
    /// value *while the seek runs* tells the two apart.
    struct RefusingSeek {
        bytes: Vec<u8>,
        seeks: usize,
        summary: Arc<Summary>,
        live_at_seek: Vec<u64>,
    }

    impl RefusingSeek {
        /// Refuse every seek while watching `summary`'s download figure.
        fn watching(summary: Arc<Summary>) -> Self {
            Self {
                bytes: Vec::new(),
                seeks: 0,
                summary,
                live_at_seek: Vec::new(),
            }
        }
    }

    impl Write for RefusingSeek {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.bytes.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Seek for RefusingSeek {
        fn seek(&mut self, _pos: SeekFrom) -> std::io::Result<u64> {
            self.seeks += 1;
            self.live_at_seek.push(self.summary.download.live());
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "seek refused",
            ))
        }
    }
    /// The seek is the only failure between the download reservation and the
    /// fetch, so it must give the whole reservation back: no byte crossed the
    /// wire. The seam is the production helper, driven with a synthetic seek
    /// error instead of a file whose cursor cannot move.
    #[test]
    fn a_sink_that_cannot_be_positioned_refunds_its_reservation() {
        let mut summary = Summary::new();
        summary.set_download_limit(Some(1_000));
        let mut ctx = test_ctx();
        ctx.summary = Arc::new(summary);
        assert!(ctx.summary.reserve_download_bytes(400));
        assert_eq!(ctx.summary.download.live(), 400);

        let err = settle_seek_failure(
            &ctx,
            400,
            "c7",
            std::io::Error::new(std::io::ErrorKind::Unsupported, "seek refused"),
        );

        assert_eq!(
            ctx.summary.download.live(),
            0,
            "no byte crossed the wire, so the whole reservation comes back"
        );
        let chain = format!("{err:#}");
        assert!(
            chain.contains("seek to chunk c7 offset") && chain.contains("seek refused"),
            "the seek failure is still named with its chunk: {chain}"
        );
    }
    /// The whole download path over a sink that refuses to be positioned: the
    /// reservation is taken, the seek fails, and no byte is fetched, written,
    /// or left reserved. The sink reads the ledger at seek time, so the test
    /// asserts the reservation was live *before* the seek and gone after it —
    /// a final figure of zero alone would also fit a path that never reserved.
    /// The seek failure is named with its chunk.
    #[tokio::test]
    async fn a_download_into_an_unseekable_sink_refunds_and_writes_nothing() {
        let mut summary = Summary::new();
        summary.set_download_limit(Some(1_000));
        let mut ctx = test_ctx();
        ctx.summary = Arc::new(summary);
        let c = chunk_at("c9", "d41d8cd98f00b204e9800998ecf8427e", 8, 16);
        let mut out = RefusingSeek::watching(Arc::clone(&ctx.summary));
        let mut stats = ChunkStats::default();
        let mut writes = FileWrites::default();

        let base = crate::sophon::stream::url_base("http://chunk.test/build").expect("base url");
        let err = write_downloaded_chunk(DownloadedChunk {
            ctx: &ctx,
            base: &base,
            c: &c,
            out: &mut out,
            stats: &mut stats,
            writes: &mut writes,
        })
        .await
        .expect_err("the sink refuses to be positioned");

        assert_eq!(out.seeks, 1, "the writer asks to position the sink once");
        assert_eq!(
            out.live_at_seek,
            vec![c.compressed_size as u64],
            "the chunk's reservation is live before the seek is attempted"
        );
        assert!(
            out.bytes.is_empty(),
            "no byte may be written after the seek fails"
        );
        assert_eq!(
            ctx.summary.download.live(),
            0,
            "the reservation is given back after the seek fails, with no byte fetched"
        );
        assert_eq!(stats.chunks_downloaded, 0);
        assert_eq!(stats.download_bytes, 0);
        assert_eq!(writes.settled, 0);
        let chain = format!("{err:#}");
        assert!(
            chain.contains("seek to chunk c9 offset") && chain.contains("seek refused"),
            "the seek failure is still named with its chunk: {chain}"
        );
    }
    /// The sink positions the file once and then writes sequentially: two
    /// pieces land at `offset..offset+len`, and `written` reports their total.
    /// A retry restarts the chunk at its offset instead of appending to what
    /// the failed attempt left behind.
    #[test]
    fn the_sink_writes_from_its_offset_and_restarts_over_it() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "sink_offset");
        let path = dir.join("out.bin");
        std::fs::write(&path, b"0123456789abcdef").unwrap();
        let mut out = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let ctx = test_ctx();

        let mut sink = ChunkFileSink::new(&ctx, &mut out, 4).expect("seek to the chunk offset");
        sink.write_all(b"ab").unwrap();
        sink.write_all(b"cd").unwrap();
        assert_eq!(sink.written(), 4, "the count is the bytes that landed");
        sink.flush().unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"0123abcd89abcdef",
            "the two pieces are contiguous from the chunk offset"
        );

        sink.restart().unwrap();
        assert_eq!(sink.written(), 0, "a retry starts the chunk over");
        sink.write_all(b"XY").unwrap();
        assert_eq!(sink.written(), 2);
        sink.flush().unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"0123XYcd89abcdef",
            "the retry overwrites from the offset rather than appending"
        );
    }

    /// A restart with a still-buffered tail: the tail lands at its sequential
    /// position before the cursor moves back, so the retry overwrites from
    /// the offset instead of flushing the old bytes behind the new ones.
    /// No explicit `flush` intervenes — `restart` alone must force the tail
    /// out, or the buffered bytes would be written at the retried position.
    #[test]
    fn a_restart_flushes_the_buffered_tail_before_repositioning() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "sink_restart_buffer");
        let path = dir.join("out.bin");
        std::fs::write(&path, b"0123456789abcdef").unwrap();
        let mut out = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let ctx = test_ctx();

        let mut sink = ChunkFileSink::new(&ctx, &mut out, 4).expect("seek to the chunk offset");
        sink.write_all(b"ab").unwrap();
        assert_eq!(sink.written(), 2, "the buffered piece is already counted");
        sink.restart().unwrap();
        assert_eq!(sink.written(), 0, "a retry starts the chunk over");
        sink.write_all(b"Z").unwrap();
        sink.flush().unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"0123Zb6789abcdef",
            "the failed attempt's tail landed at its own position, then the retry overwrote from the offset"
        );
    }

    /// A writer that refuses every write but seeks freely, so a small piece
    /// sits in the sink's buffer untouched until a flush forces it out.
    struct RefusingWrites {
        seeks: Arc<std::sync::atomic::AtomicUsize>,
        pos: u64,
    }

    impl Write for RefusingWrites {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("write refused"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Seek for RefusingWrites {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.seeks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if let SeekFrom::Start(n) = pos {
                self.pos = n;
            }
            Ok(self.pos)
        }
    }

    /// Buffering moves write failures to the flush points: a refused flush
    /// surfaces from `flush` itself, and a restart whose flush is refused
    /// fails without seeking — repositioning over an unflushed tail would
    /// put the retry's bytes at a position the failed attempt never reached.
    #[test]
    fn a_sink_surfaces_a_refused_flush_at_flush_and_at_restart() {
        let ctx = test_ctx();

        let seeks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut out = RefusingWrites {
            seeks: Arc::clone(&seeks),
            pos: 0,
        };
        let mut sink = ChunkFileSink::new(&ctx, &mut out, 4).expect("seek to the chunk offset");
        sink.write_all(b"ab").unwrap();
        let err = sink.flush().expect_err("the buffered tail cannot land");
        assert_eq!(err.to_string(), "write refused");

        let seeks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut out = RefusingWrites {
            seeks: Arc::clone(&seeks),
            pos: 0,
        };
        let mut sink = ChunkFileSink::new(&ctx, &mut out, 4).expect("seek to the chunk offset");
        let seeks_after_new = seeks.load(std::sync::atomic::Ordering::SeqCst);
        sink.write_all(b"ab").unwrap();
        let err = sink.restart().expect_err("a restart cannot skip its flush");
        assert_eq!(err.to_string(), "write refused");
        assert_eq!(
            seeks.load(std::sync::atomic::Ordering::SeqCst),
            seeks_after_new,
            "the refused flush stops the restart before it repositions"
        );
        assert_eq!(
            sink.written(),
            2,
            "the failed attempt's count survives until a restart actually repositions"
        );
    }
}
