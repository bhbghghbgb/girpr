use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};

use anyhow::{Context, Result};
use girpr_chunk_cost::nonneg;

use super::super::{COPY_BUF, FileCtx, FileWrites, note_write, reserve_write};
use super::ChunkOutcome;
use girpr_util_io::{Capture, CopyEnd, capture_bounded, copy_bounded, scratch as scratch_buf};

use crate::repair::diagnostics;
use crate::sophon::{FileReuse, SophonChunk};
use crate::util;

/// One chunk's reuse attempt and the per-file state it shares.
///
/// The chunk, its manifest pair, and its validated end are per chunk; `out`,
/// `scratch`, `src_handle`, and `writes` live across the file's
/// chunks. Naming them keeps the copy path's inputs readable at the call site.
/// `out` is read as well as written: the resume branch re-reads the chunk's
/// slice from the temp file to re-validate it before keeping it. The
/// production handle is opened read+write already.
pub(super) struct ReuseCall<'a, W: Read + Write + Seek> {
    pub(super) ctx: &'a FileCtx,
    pub(super) src: &'a std::path::Path,
    pub(super) c: &'a SophonChunk,
    pub(super) end: u64,
    /// The temp file's length at open, after the oversize clamp — an
    /// immutable snapshot that never grows during the run. Only bytes at or
    /// below it were present before this run started, so only they are
    /// resume candidates; the caller's mutable `tmp_len` keeps its rollback
    /// meaning and may move, but is not passed in — nothing here reads it.
    pub(super) resume_prefix_len: u64,
    pub(super) reuse_entries: Option<&'a FileReuse>,
    pub(super) out: &'a mut W,
    pub(super) scratch: &'a mut Vec<u8>,
    /// The whole-slice staging buffer, reused across chunks.
    pub(super) slice_buf: &'a mut Vec<u8>,
    pub(super) src_handle: &'a mut Option<File>,
    pub(super) writes: &'a mut FileWrites,
}

/// How the single capture read of a reuse slice ended.
enum SliceCapture {
    /// The whole slice was read into the staging buffer.
    Complete,
    /// The source ended before the slice did. The bytes read are still in the
    /// buffer; the caller must not treat them as a verified slice.
    Short { have: u64, want: u64 },
    /// A seek or read failed. The concrete `io::Error` is kept so the caller
    /// can surface it instead of collapsing it to "no candidate".
    Failed(std::io::Error),
}

/// Read a reuse slice once, into `buf`, and report how it ended.
///
/// The old path hashed the slice with `md5_reader_slice_digest` and then sought
/// back and read the same bytes again for the copy. Here one read fills the
/// staging buffer; the digest and the copy both consume those bytes, so a
/// reused slice costs one source read. The leaf owns the reserved-capacity
/// capture loop; this wrapper only seeks to the slice start and maps the
/// outcome into this path's distinct `SliceCapture` vocabulary.
fn capture_slice<R: Read + Seek>(
    sf: &mut R,
    offset: u64,
    len: u64,
    buf: &mut Vec<u8>,
) -> SliceCapture {
    if let Err(e) = sf.seek(SeekFrom::Start(offset)) {
        return SliceCapture::Failed(e);
    }
    match capture_bounded(sf, len, buf) {
        Capture::Complete => SliceCapture::Complete,
        Capture::Short { have, want } => SliceCapture::Short { have, want },
        Capture::Failed(e) => SliceCapture::Failed(e),
    }
}

/// S2: copy `c` from a hash-verified slice of the same local file. Returns
/// [`ChunkOutcome::Reused`] when the copy lands, and
/// [`ChunkOutcome::Download`] when there is no candidate or the slice does not
/// verify, so the caller falls back to downloading.
///
/// V1-SIMPLIFICATION (S2, see `docs/girpr/machine-contracts.md`,
/// deliberate simplifications): same-file-only salvage, kept by design.
/// Starward-next repair (`ChunkStepBase.DownloadSophonChunkFileAsync` in
/// `reference-projects/Starward-next/src/Starward.GameInstall/Step/ChunkStepBase.cs`
/// @ `ae5fcf9759289d86950ec486cf0daeb9a73616cc`) has no salvage; its update
/// path reuses cross-file. Girpr adopts neither — the same-file slice is
/// girpr's own deviation, documented as S2 there.
pub(super) fn try_reuse_slice<W: Read + Write + Seek>(
    call: &mut ReuseCall<'_, W>,
) -> Result<ChunkOutcome> {
    let c = call.c;
    // Resume validation (temp mode only): a chunk whose end lies inside the
    // at-open snapshot (`resume_prefix_len`) was present before this run, so
    // it is a resume candidate — but only after its slice re-validates.
    // Re-reading the slice from the temp handle and comparing its MD5
    // (hex, via `matches_hex`, the same comparison the salvage gate below
    // uses) replaces the old trust-by-length: match keeps the chunk as
    // `Resumed`; mismatch / short / read-failure counts one
    // `resume_md5_fallbacks` and falls through to salvage → download for
    // this chunk only. Validation never truncates, deletes, or assigns
    // `tmp_len`; the download path seeks and overwrites, and a failed
    // download still rolls back to the chunk offset. The cursor movement
    // is harmless: both successor paths reseek (`ChunkFileSink::new` for a
    // download, the seek before `copy_reuse_pieces` for a salvage copy).
    // Shape follows Starward-next `ChunkStepBase.cs`
    // `DownloadSophonChunkFileAsync` (lines 65, 72-73 of
    // `reference-projects/Starward-next/src/Starward.GameInstall/Step/ChunkStepBase.cs`
    // @ `ae5fcf9759289d86950ec486cf0daeb9a73616cc`): seek to the chunk
    // offset in the `.tmp` file and `CheckStreamMD5Async` the slice,
    // downloading only on failure.
    if call.end <= call.resume_prefix_len {
        let valid = match (
            u64::try_from(c.offset).ok(),
            u64::try_from(c.uncompressed_size).ok(),
        ) {
            (Some(offset), Some(len)) => {
                match capture_slice(&mut *call.out, offset, len, &mut *call.slice_buf) {
                    SliceCapture::Complete => {
                        util::md5::md5_digest(call.slice_buf).matches_hex(&c.uncompressed_md5)
                    }
                    SliceCapture::Short { .. } | SliceCapture::Failed(_) => false,
                }
            }
            _ => false,
        };
        if valid {
            tracing::trace!(chunk = %c.id, offset = c.offset, size = c.uncompressed_size, "chunk already complete -> keep");
            return Ok(ChunkOutcome::Resumed);
        }
        diagnostics::record_resume_md5_fallback();
        tracing::debug!(chunk = %c.id, offset = c.offset, size = c.uncompressed_size, "resumed chunk md5 mismatch -> salvage/download");
    }

    let candidate = call.reuse_entries.and_then(|reuse| reuse.get(c));
    let Some(entry) = candidate else {
        tracing::trace!(chunk = %c.id, offset = c.offset, size = c.uncompressed_size, "no local reuse candidate -> download");
        return Ok(ChunkOutcome::Download);
    };
    // A hand-built entry can carry a negative offset, and the chunk's own
    // validated end (see `chunk_end`, applied by the caller) does not bound
    // the *source* offset. Widening a negative offset would seek to a huge
    // `u64`; such an entry is simply no candidate.
    let Some(ro) = u64::try_from(entry.offset).ok() else {
        tracing::debug!(chunk = %c.id, src_offset = entry.offset, "reuse offset is negative -> download");
        return Ok(ChunkOutcome::Download);
    };
    let Some(len) = u64::try_from(c.uncompressed_size).ok() else {
        tracing::debug!(chunk = %c.id, size = c.uncompressed_size, "chunk size is negative -> download");
        return Ok(ChunkOutcome::Download);
    };

    // Take the file out while it is in use. A failed read leaves the slot
    // empty, so the next chunk tries a fresh open once rather than holding on
    // to a handle that is known to be unusable.
    let mut sf = match call.src_handle.take() {
        Some(sf) => sf,
        None => {
            // Stat before opening, as in `open_final_for_check`: a
            // non-regular source must never be opened read-only (a FIFO
            // would block this slot), and it holds no slice worth copying
            // anyway. `metadata` follows links, so a symlink to a regular
            // file still opens through the link.
            if matches!(
                util::classify_metadata(std::fs::metadata(call.src)),
                util::MetadataFact::Found { is_file: false, .. }
            ) {
                tracing::warn!(
                    chunk = %c.id,
                    path = %call.src.display(),
                    "reuse source is not a regular file -> download"
                );
                diagnostics::record_reuse_io_fallback();
                return Ok(ChunkOutcome::Download);
            }
            match File::open(call.src).with_context(|| format!("open {}", call.src.display())) {
                Ok(sf) => sf,
                Err(e) => {
                    // An unreadable source is not "no candidate": it is an I/O
                    // failure worth surfacing. Keep the concrete error text and
                    // the download fallback, but do not hide the cause at debug.
                    tracing::warn!(
                        chunk = %c.id,
                        path = %call.src.display(),
                        error = %format!("{e:#}"),
                        "reuse source cannot be opened -> download"
                    );
                    diagnostics::record_reuse_io_fallback();
                    return Ok(ChunkOutcome::Download);
                }
            }
        }
    };
    // One source read for both the digest and the copy. The old code hashed the
    // slice, sought back and read it a second time; here the bytes land in a
    // per-file staging buffer that both passes consume.
    let digest = match capture_slice(&mut sf, ro, len, &mut *call.slice_buf) {
        SliceCapture::Complete => util::md5::md5_digest(call.slice_buf),
        SliceCapture::Short { have, want } => {
            // A truncated source is still readable, so keep the handle for the
            // next chunk; only a failed read or seek drops it.
            *call.src_handle = Some(sf);
            tracing::info!(
                chunk = %c.id,
                src_offset = ro,
                have,
                want,
                "reuse slice is short -> download"
            );
            diagnostics::record_reuse_io_fallback();
            return Ok(ChunkOutcome::Download);
        }
        SliceCapture::Failed(e) => {
            tracing::warn!(
                chunk = %c.id,
                src_offset = ro,
                error = %format!("{e:#}"),
                "reuse slice cannot be read -> download"
            );
            diagnostics::record_reuse_io_fallback();
            return Ok(ChunkOutcome::Download);
        }
    };
    if !digest.matches_hex(&c.uncompressed_md5) {
        *call.src_handle = Some(sf);
        // The expected outcome: this candidate simply does not hold the
        // chunk's bytes. Debug is right here, unlike the I/O cases above.
        tracing::debug!(chunk = %c.id, slice_md5 = %digest, "reuse slice md5 mismatch -> download");
        return Ok(ChunkOutcome::Download);
    }
    tracing::trace!(chunk = %c.id, src_offset = ro, "reuse slice md5 ok -> copy");
    // Position the sink only on the copy path. The download path does not need
    // it: `write_downloaded_chunk` builds a `ChunkFileSink`, whose constructor
    // seeks this same file to the chunk's offset before the stream starts. The
    // bytes come from the staging buffer now, so there is no seek back on the
    // source and no second read of the slice.
    call.out.seek(SeekFrom::Start(nonneg(c.offset)))?;
    match copy_reuse_pieces(
        call.ctx,
        &mut *call.writes,
        &mut &call.slice_buf[..],
        &mut *call.out,
        &mut *call.scratch,
        c,
    )? {
        ReuseCopy::Complete => {
            *call.src_handle = Some(sf);
            Ok(ChunkOutcome::Reused)
        }
        // A short slice falls through to the download, which re-seeks to
        // `c.offset` and overwrites the partial copy. The handle is still
        // usable, so the next chunk keeps it.
        ReuseCopy::Truncated => {
            *call.src_handle = Some(sf);
            Ok(ChunkOutcome::Download)
        }
        // A failed read leaves the slot empty, so the next chunk tries a fresh
        // open once rather than holding on to a handle known to be unusable.
        ReuseCopy::ReadFailed => Ok(ChunkOutcome::Download),
    }
}

/// How far the copy of a verified reuse slice got.
enum ReuseCopy {
    /// Every byte of the slice landed in the sink.
    Complete,
    /// The source ended before the slice did; the caller falls back to the
    /// download with the handle still usable.
    Truncated,
    /// A read failed; the caller falls back to the download and drops the
    /// handle so the next chunk opens the path once more.
    ReadFailed,
}

/// The staged slice as a reader and the file as a writer, in one object so the
/// shared copy loop can drive both without two competing borrows of the file.
struct SliceSink<'a, R: Read, W: Write> {
    src: &'a mut R,
    out: &'a mut W,
}

impl<R: Read, W: Write> Read for SliceSink<'_, R, W> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.src.read(buf)
    }
}

impl<R: Read, W: Write> Write for SliceSink<'_, R, W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.out.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// Copy a verified reuse slice into the sink, one piece at a time.
///
/// The shared leaf reads a piece, charges it, writes it and settles it; the
/// write ceiling is charged at the same granularity as the download sink.
/// This call site keeps the distinct `ReuseCopy` vocabulary: a short slice,
/// a read error and a completed copy each keep their own fallback policy.
fn copy_reuse_pieces<R: Read, W: Write>(
    ctx: &FileCtx,
    writes: &mut FileWrites,
    src: &mut R,
    out: &mut W,
    scratch: &mut Vec<u8>,
    c: &SophonChunk,
) -> Result<ReuseCopy> {
    let buf = scratch_buf(scratch, COPY_BUF);
    let mut rw = SliceSink { src, out };
    // The write ceiling counts *this* copy: it goes into `*.tmp` and appears in
    // neither `download_bytes` nor the plan's estimate.
    match copy_bounded(
        &mut rw,
        nonneg(c.uncompressed_size),
        buf,
        |n| reserve_write(ctx, n),
        |n| note_write(ctx, writes, n),
    )? {
        CopyEnd::Complete => Ok(ReuseCopy::Complete),
        CopyEnd::Short { .. } => {
            tracing::debug!(chunk = %c.id, "reuse slice truncated -> download");
            Ok(ReuseCopy::Truncated)
        }
        CopyEnd::Failed(e) => {
            tracing::debug!(chunk = %c.id, "reuse slice unreadable ({e:#}) -> download");
            Ok(ReuseCopy::ReadFailed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{chunk_at, test_ctx};
    #[cfg(unix)]
    use super::super::tests::{completes_within, make_fifo};
    use super::super::{chunk_end, rollback_failed_chunk};
    use super::*;

    use crate::sophon::ReuseEntry;
    use crate::util::Md5;

    fn reuse_at(md5: &str, size: i64, offset: i64) -> FileReuse {
        FileReuse::new(vec![ReuseEntry {
            md5: Md5::parse_hex(md5).unwrap(),
            size,
            offset,
        }])
    }

    fn temp_out(path: &std::path::Path) -> File {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
            .unwrap()
    }
    /// The per-file state a reuse test shares across its calls: one scratch
    /// buffer, the lazily opened source handle, the tracked resume point, and
    /// the write counter. Bundling it keeps each call down to the pieces the
    /// test varies.
    struct ReuseState<'a> {
        ctx: &'a FileCtx,
        scratch: Vec<u8>,
        slice_buf: Vec<u8>,
        src_handle: Option<File>,
        tmp_len: u64,
        resume_prefix_len: u64,
        writes: FileWrites,
    }

    impl<'a> ReuseState<'a> {
        fn new(ctx: &'a FileCtx) -> Self {
            Self {
                ctx,
                scratch: Vec::new(),
                slice_buf: Vec::new(),
                src_handle: None,
                tmp_len: 0,
                resume_prefix_len: 0,
                writes: FileWrites::default(),
            }
        }

        /// A call for `c` against `src` and `out`. The chunk's end is derived
        /// from its offset and size, and there is no reuse entry until a test
        /// adds one with [`ReuseCall::with_reuse`].
        fn call<'b, W: Read + Write + Seek>(
            &'b mut self,
            src: &'b std::path::Path,
            c: &'b SophonChunk,
            out: &'b mut W,
        ) -> ReuseCall<'b, W> {
            ReuseCall {
                ctx: self.ctx,
                src,
                c,
                end: chunk_end(c).expect("test chunk has a valid offset and size"),
                resume_prefix_len: self.resume_prefix_len,
                reuse_entries: None,
                out,
                scratch: &mut self.scratch,
                slice_buf: &mut self.slice_buf,
                src_handle: &mut self.src_handle,
                writes: &mut self.writes,
            }
        }
    }

    impl<'a, W: Read + Write + Seek> ReuseCall<'a, W> {
        /// Point the lookup at `entries`.
        fn with_reuse(mut self, entries: &'a FileReuse) -> Self {
            self.reuse_entries = Some(entries);
            self
        }
    }
    /// A sink that records every seek it is asked for, so a test can assert
    /// that a path did not position the file instead of inferring it from the
    /// final cursor value.
    struct SeekRecording<'a> {
        file: &'a mut File,
        seeks: Vec<SeekFrom>,
        write_calls: usize,
        bytes: usize,
    }

    impl<'a> SeekRecording<'a> {
        fn new(file: &'a mut File) -> Self {
            Self {
                file,
                seeks: Vec::new(),
                write_calls: 0,
                bytes: 0,
            }
        }
    }

    impl Write for SeekRecording<'_> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let n = self.file.write(buf)?;
            self.write_calls += 1;
            self.bytes += n;
            Ok(n)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.file.flush()
        }
    }

    impl Seek for SeekRecording<'_> {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.seeks.push(pos);
            self.file.seek(pos)
        }
    }

    impl Read for SeekRecording<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.file.read(buf)
        }
    }
    /// A reader that hands back exactly what the caller asked for, up to what
    /// is left. The copy loop's piece boundaries then come from the loop
    /// itself, not from how the OS chose to split a regular-file read.
    struct ExactReads {
        data: Vec<u8>,
        pos: usize,
        reads: usize,
    }

    impl ExactReads {
        fn new(data: Vec<u8>) -> Self {
            Self {
                data,
                pos: 0,
                reads: 0,
            }
        }
    }

    impl Read for ExactReads {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.reads += 1;
            let n = buf.len().min(self.data.len() - self.pos);
            buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }
    /// A reader that records every seek and every byte handed back, so a test
    /// can tell a single capture read from the old hash-then-seek-back pair.
    struct CountingReader<'a> {
        file: &'a mut File,
        seeks: Vec<SeekFrom>,
        bytes_read: u64,
    }

    impl<'a> CountingReader<'a> {
        fn new(file: &'a mut File) -> Self {
            Self {
                file,
                seeks: Vec::new(),
                bytes_read: 0,
            }
        }
    }

    impl Read for CountingReader<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.file.read(buf)?;
            self.bytes_read += n as u64;
            Ok(n)
        }
    }

    impl Seek for CountingReader<'_> {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.seeks.push(pos);
            self.file.seek(pos)
        }
    }
    /// A reader that fails every read, standing in for an I/O error in the
    /// middle of a reuse copy.
    struct FailingReads;

    impl Read for FailingReads {
        fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("read failed"))
        }
    }
    /// The recorder's byte count is the bytes that landed, not the writes that
    /// carried them: a chunk larger than one copy piece is written in two
    /// pieces, and the count is still the chunk's size.
    #[test]
    fn a_reused_slice_is_counted_by_the_bytes_it_writes() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "reuse_bytes");
        let src = dir.join("source.bin");
        let size = COPY_BUF + 4;
        let source: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
        std::fs::write(&src, &source).unwrap();
        let md5 = util::md5::md5_file_slice(&src, 0, size as u64).unwrap();
        let reuse = reuse_at(&md5, size as i64, 0);
        let c = chunk_at("c0", &md5, 0, size as i64);
        let out_path = dir.join("out.bin");
        let mut file = temp_out(&out_path);
        let mut out = SeekRecording::new(&mut file);
        let ctx = test_ctx();
        let mut state = ReuseState::new(&ctx);

        let outcome =
            try_reuse_slice(&mut state.call(&src, &c, &mut out).with_reuse(&reuse)).unwrap();

        assert!(matches!(outcome, ChunkOutcome::Reused));
        assert!(
            out.write_calls >= 2,
            "a chunk larger than one copy piece takes more than one write"
        );
        assert_eq!(
            out.bytes, size,
            "the count is the bytes written, not the number of writes"
        );
        out.flush().unwrap();
        assert_eq!(std::fs::read(&out_path).unwrap(), source);
    }
    /// The copy loop asks for one piece at a time and writes each piece it
    /// reads. This source returns exactly the requested length, so the pieces
    /// come from the loop's `COPY_BUF` boundary rather than from how a
    /// regular-file read happened to split.
    #[test]
    fn a_reuse_copy_writes_one_piece_per_read() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "reuse_pieces");
        let size = COPY_BUF + 4;
        let source: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
        let mut src = ExactReads::new(source.clone());
        let out_path = dir.join("out.bin");
        let mut file = temp_out(&out_path);
        let mut out = SeekRecording::new(&mut file);
        let c = chunk_at("c0", "", 0, size as i64);
        let ctx = test_ctx();
        let mut scratch = Vec::new();
        let mut writes = FileWrites::default();

        let copied =
            copy_reuse_pieces(&ctx, &mut writes, &mut src, &mut out, &mut scratch, &c).unwrap();

        assert!(
            matches!(copied, ReuseCopy::Complete),
            "the whole slice is available"
        );
        assert_eq!(
            src.reads, 2,
            "the loop asks for COPY_BUF and then the remainder"
        );
        assert_eq!(out.write_calls, 2, "one write per read piece");
        assert_eq!(
            out.bytes, size,
            "the count is the bytes written, not the number of writes"
        );
        out.flush().unwrap();
        assert_eq!(std::fs::read(&out_path).unwrap(), source);
    }
    /// IO-02: a reuse slice is captured in one read. The old path hashed the
    /// slice, sought back and read it again to copy it; the capture helper now
    /// seeks once to the slice start and hands back exactly the slice's bytes,
    /// which both the digest and the copy consume.
    #[test]
    fn a_reuse_slice_is_captured_in_one_read() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "capture_once");
        let src = dir.join("source.bin");
        let size = COPY_BUF + 4;
        let source: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
        std::fs::write(&src, &source).unwrap();
        let mut file = File::open(&src).unwrap();
        let mut reader = CountingReader::new(&mut file);
        let mut buf = Vec::new();

        let outcome = capture_slice(&mut reader, 0, size as u64, &mut buf);

        assert!(matches!(outcome, SliceCapture::Complete));
        assert_eq!(
            reader.seeks,
            vec![SeekFrom::Start(0)],
            "one seek to the slice start, no seek-back for a second pass"
        );
        assert_eq!(
            reader.bytes_read, size as u64,
            "the slice is read exactly once"
        );
        assert_eq!(buf, source, "the single read captured the whole slice");
    }
    /// A short source is a failure condition, not a digest to trust: it is
    /// reported with how much was actually available, and it still costs only
    /// the one read.
    #[test]
    fn a_short_reuse_source_is_reported_without_a_second_read() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "capture_short");
        let src = dir.join("source.bin");
        std::fs::write(&src, b"0123").unwrap();
        let mut file = File::open(&src).unwrap();
        let mut reader = CountingReader::new(&mut file);
        let mut buf = Vec::new();

        let outcome = capture_slice(&mut reader, 0, 8, &mut buf);

        assert!(matches!(outcome, SliceCapture::Short { have: 4, want: 8 }));
        assert_eq!(reader.seeks.len(), 1, "a short slice does not seek back");
        assert_eq!(reader.bytes_read, 4, "only the available bytes were read");
    }
    /// The spare-capacity capture returns exactly the slice bytes with no
    /// zero-fill and no stale tail, and reuses one buffer across calls.
    #[test]
    fn a_captured_slice_contains_only_the_bytes_that_were_read() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "capture_spare");
        let src = dir.join("source.bin");
        let data: Vec<u8> = (0..COPY_BUF + 16).map(|i| (i % 251) as u8).collect();
        std::fs::write(&src, &data).unwrap();
        let mut f = File::open(&src).unwrap();
        // Pre-filled with garbage: `clear` resets the length and the read must
        // admit only initialized bytes, never a padding or stale byte.
        let mut buf = vec![0xAAu8; 8];

        let outcome = capture_slice(&mut f, 3, (COPY_BUF + 4) as u64, &mut buf);
        assert!(matches!(outcome, SliceCapture::Complete));
        assert_eq!(buf, &data[3..3 + COPY_BUF + 4]);

        let outcome = capture_slice(&mut f, 0, 5, &mut buf);
        assert!(matches!(outcome, SliceCapture::Complete));
        assert_eq!(buf, &data[..5], "no stale bytes from the longer slice");
    }
    /// A local manifest can lie about `f.size` and let a reuse offset past the
    /// real EOF pass the map's declared-size range check (warn + skip, no
    /// clamp). This extends that same scenario to the temp path: the real-length
    /// re-check in `capture_slice` must refuse to capture the bad offset, so the
    /// chunk falls back to a download instead of earning an intact/copy verdict.
    /// The identical entry against a source whose real length *does* cover the
    /// offset verifies — showing it is the real length, not the declared one,
    /// that decides. Neither the map nor the downstream guards change.
    #[test]
    fn a_lying_declared_size_cannot_make_a_bad_offset_an_intact_temp_reuse() {
        use crate::hyp::ChunkManifestMeta;
        use crate::sophon::{SophonChunkFile, WantedManifest, build_local_chunk_map};

        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "lying_size_temp");
        let real_len = 16u64;
        let declared_size = 4096i64; // the local manifest lies
        let bad_offset = 2048i64; // past the real EOF, inside the declared size
        let chunk_len = 8i64;

        // Genuine bytes that verify `target` if they were present at the
        // declared offset. They sit at 0 in the short file so the digest is real
        // and the only thing that can reject the reuse is the real length.
        let good: Vec<u8> = (0..chunk_len as usize)
            .map(|i| (i as u8).wrapping_mul(7).wrapping_add(1))
            .collect();
        let md5 = util::md5::md5_digest(&good).to_hex();
        let target = chunk_at("target", &md5, 0, chunk_len);

        let local = WantedManifest {
            meta: ChunkManifestMeta {
                category_id: "game".into(),
                category_name: "game".into(),
                matching_field: "game".into(),
                manifest: Default::default(),
                chunk_download: Default::default(),
                manifest_download: Default::default(),
            },
            files: vec![SophonChunkFile {
                file: "game/foo.dat".into(),
                chunks: vec![chunk_at("stale", &md5, bad_offset, chunk_len)],
                r#type: 0,
                size: declared_size,
                md5: "m1".into(),
            }],
        };
        let map = build_local_chunk_map(&[local]);
        let reuse = map
            .get("game/foo.dat")
            .expect("the declared size admits the bad range");
        assert_eq!(
            reuse.get(&target).map(|entry| entry.offset),
            Some(bad_offset),
            "the map keeps the bad offset: warn + skip, no clamp"
        );

        // Short real source: the offset is past EOF, so the real-length re-check
        // reports a short capture, never a complete one.
        let short_path = dir.join("short.bin");
        std::fs::write(&short_path, vec![0u8; real_len as usize]).unwrap();
        let mut short_file = File::open(&short_path).unwrap();
        let mut buf = Vec::new();
        match capture_slice(
            &mut short_file,
            bad_offset as u64,
            chunk_len as u64,
            &mut buf,
        ) {
            SliceCapture::Short { have, want } => {
                assert_eq!(have, 0, "no bytes exist past the real EOF");
                assert_eq!(want, chunk_len as u64);
            }
            SliceCapture::Complete => panic!("a past-EOF offset cannot be a complete capture"),
            SliceCapture::Failed(e) => panic!("seeking past EOF is not an I/O failure: {e}"),
        }

        // End to end on the temp path: the bad offset earns a download and
        // nothing is copied into the sink.
        let short_out = dir.join("short.out");
        let mut file = temp_out(&short_out);
        let mut out = SeekRecording::new(&mut file);
        let ctx = test_ctx();
        let mut state = ReuseState::new(&ctx);
        let outcome =
            try_reuse_slice(&mut state.call(&short_path, &target, &mut out).with_reuse(reuse))
                .unwrap();
        assert!(
            matches!(outcome, ChunkOutcome::Download),
            "a lying declared size cannot turn a past-EOF reuse into an intact copy"
        );
        assert_eq!(
            out.bytes, 0,
            "no bytes were copied from the past-EOF offset"
        );

        // Contrast: the same entry against a source whose real length covers
        // the offset captures and verifies, so the real length is the guard.
        let long_len = (bad_offset + chunk_len) as usize;
        let mut long_data = vec![0u8; long_len];
        long_data[bad_offset as usize..].copy_from_slice(&good);
        let long_path = dir.join("long.bin");
        std::fs::write(&long_path, &long_data).unwrap();
        let mut long_file = File::open(&long_path).unwrap();
        let mut long_buf = Vec::new();
        let captured = capture_slice(
            &mut long_file,
            bad_offset as u64,
            chunk_len as u64,
            &mut long_buf,
        );
        assert!(matches!(captured, SliceCapture::Complete));
        assert_eq!(long_buf, good);

        let long_out = dir.join("long.out");
        let mut file = temp_out(&long_out);
        let mut out = SeekRecording::new(&mut file);
        let mut state = ReuseState::new(&ctx);
        let outcome =
            try_reuse_slice(&mut state.call(&long_path, &target, &mut out).with_reuse(reuse))
                .unwrap();
        assert!(
            matches!(outcome, ChunkOutcome::Reused),
            "with real bytes present the same entry verifies"
        );
        out.flush().unwrap();
        assert_eq!(std::fs::read(&long_out).unwrap(), good);
    }
    /// A reuse entry with a negative offset is no candidate: the chunk
    /// downloads instead of seeking to the widened huge offset.
    #[test]
    fn a_negative_reuse_offset_downloads_instead_of_seeking() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "reuse_negative_offset");
        let src = dir.join("source.bin");
        std::fs::write(&src, b"0123456789abcdef").unwrap();
        let md5 = util::md5::md5_file_slice(&src, 0, 4).unwrap();
        let reuse = reuse_at(&md5, 4, -1);
        let out_path = dir.join("out.bin");
        let mut file = temp_out(&out_path);
        let mut out = SeekRecording::new(&mut file);
        let c = chunk_at("c0", &md5, 0, 4);
        let ctx = test_ctx();
        let mut state = ReuseState::new(&ctx);
        let outcome =
            try_reuse_slice(&mut state.call(&src, &c, &mut out).with_reuse(&reuse)).unwrap();
        assert!(
            matches!(outcome, ChunkOutcome::Download),
            "a negative reuse offset has no usable slice"
        );
        assert!(
            state.src_handle.is_none(),
            "the source is never opened for a negative offset"
        );
        assert!(
            out.seeks.is_empty() && out.write_calls == 0,
            "nothing is positioned or written on the download fallback"
        );
    }
    /// An unreadable reuse source is an unexpected I/O failure and is
    /// recorded in the structured diagnostics; the ordinary MD5 mismatch is
    /// the expected "candidate did not verify" outcome and is not counted.
    #[test]
    fn unexpected_reuse_io_fallbacks_are_recorded_but_digest_mismatches_are_not() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "reuse_diag");
        let src = dir.join("source.bin");
        std::fs::write(&src, b"0123456789abcdef").unwrap();
        let md5 = util::md5::md5_file_slice(&src, 0, 4).unwrap();
        let reuse = reuse_at(&md5, 4, 0);
        let out_path = dir.join("out.bin");
        let ctx = test_ctx();
        let _ = diagnostics::take();

        {
            let mut file = temp_out(&out_path);
            let mut out = SeekRecording::new(&mut file);
            let mismatching = chunk_at("c0", "00000000000000000000000000000000", 0, 4);
            let mut state = ReuseState::new(&ctx);
            let outcome =
                try_reuse_slice(&mut state.call(&src, &mismatching, &mut out).with_reuse(&reuse))
                    .unwrap();
            assert!(matches!(outcome, ChunkOutcome::Download));
        }
        assert_eq!(
            diagnostics::take().reuse_io_fallbacks,
            0,
            "an MD5 mismatch is expected and stays at debug"
        );

        {
            let mut file = temp_out(&out_path);
            let mut out = SeekRecording::new(&mut file);
            let c = chunk_at("c1", &md5, 0, 4);
            let mut state = ReuseState::new(&ctx);
            let outcome = try_reuse_slice(
                &mut state
                    .call(&dir.join("missing.bin"), &c, &mut out)
                    .with_reuse(&reuse),
            )
            .unwrap();
            assert!(matches!(outcome, ChunkOutcome::Download));
        }
        assert_eq!(
            diagnostics::take().reuse_io_fallbacks,
            1,
            "an unreadable source is surfaced"
        );
    }
    /// The reuse read stats its source before opening it too: a FIFO source
    /// falls back to a download (counted, like the other reuse read
    /// failures) in bounded time instead of parking on the open.
    #[cfg(unix)]
    #[test]
    fn a_fifo_reuse_source_falls_back_to_download_without_opening_it() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "reuse_fifo");
        let fifo = dir.join("f.dat");
        if !make_fifo(&fifo) {
            eprintln!("skip: mkfifo unavailable on this host");
            return;
        }
        let out_path = dir.join("out.bin");
        let result = completes_within(move || {
            let ctx = test_ctx();
            let mut state = ReuseState::new(&ctx);
            let mut out = temp_out(&out_path);
            let c = chunk_at("c0", "d41d8cd98f00b204e9800998ecf8427e", 0, 4);
            let reuse = reuse_at("d41d8cd98f00b204e9800998ecf8427e", 4, 0);
            let outcome =
                try_reuse_slice(&mut state.call(&fifo, &c, &mut out).with_reuse(&reuse)).unwrap();
            let downloaded = matches!(outcome, ChunkOutcome::Download);
            (downloaded, diagnostics::take().reuse_io_fallbacks)
        })
        .expect("the reuse read must not block opening a FIFO source");
        assert_eq!(
            result,
            (true, 1),
            "a FIFO reuse source downloads, counted as a reuse read failure"
        );
    }
    /// A read error and a short slice both send the chunk to the download, but
    /// only the short slice leaves a handle the caller can keep. The copy
    /// helper reports them apart so the caller can drop a handle whose read
    /// failed.
    #[test]
    fn a_reuse_copy_tells_a_read_error_from_a_short_slice() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "reuse_copy_errors");
        let out_path = dir.join("out.bin");
        let mut file = temp_out(&out_path);
        let mut out = SeekRecording::new(&mut file);
        let c = chunk_at("c0", "", 0, 4);
        let ctx = test_ctx();
        let mut scratch = Vec::new();
        let mut writes = FileWrites::default();

        let mut failing = FailingReads;
        let failed =
            copy_reuse_pieces(&ctx, &mut writes, &mut failing, &mut out, &mut scratch, &c).unwrap();
        assert!(matches!(failed, ReuseCopy::ReadFailed));

        let mut short = ExactReads::new(vec![0; 2]);
        let truncated =
            copy_reuse_pieces(&ctx, &mut writes, &mut short, &mut out, &mut scratch, &c).unwrap();
        assert!(matches!(truncated, ReuseCopy::Truncated));
    }
    /// The source is one file for the whole attempt: the first reuse opens it,
    /// and later chunks are served from the same handle. Removing the path is
    /// allowed to fail while the handle is open; either way the bytes come out
    /// the same.
    #[test]
    fn a_held_source_handle_serves_later_chunks() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "reuse_handle");
        let src = dir.join("source.bin");
        std::fs::write(&src, b"0123456789abcdef").unwrap();
        let md5 = util::md5::md5_file_slice(&src, 8, 4).unwrap();
        let reuse = reuse_at(&md5, 4, 8);
        let tmp_path = dir.join("out.bin");
        let mut out = temp_out(&tmp_path);
        let ctx = test_ctx();
        let mut state = ReuseState::new(&ctx);

        let first = chunk_at("c0", &md5, 0, 4);
        let outcome =
            try_reuse_slice(&mut state.call(&src, &first, &mut out).with_reuse(&reuse)).unwrap();
        assert!(matches!(outcome, ChunkOutcome::Reused));
        assert!(
            state.src_handle.is_some(),
            "the first reuse keeps the source handle"
        );

        // The removal is allowed to fail on a platform that will not unlink an
        // open file; the held handle is what the next chunk must use either way.
        let _ = std::fs::remove_file(&src);
        let second = chunk_at("c1", &md5, 4, 4);
        let outcome =
            try_reuse_slice(&mut state.call(&src, &second, &mut out).with_reuse(&reuse)).unwrap();
        assert!(
            matches!(outcome, ChunkOutcome::Reused),
            "the held handle serves the later chunk"
        );
        out.flush().unwrap();
        assert_eq!(std::fs::read(&tmp_path).unwrap(), b"89ab89ab");
    }
    /// A read error while hashing the held source drops the handle, the same
    /// way one during the copy does: the chunk falls back to the download and
    /// the next chunk opens the readable path again instead of trusting a
    /// handle whose read already failed.
    ///
    /// The fault is a handle opened without read access: it seeks fine and
    /// refuses every read, which is a deterministic read error on a regular
    /// file on every host. The digest-mismatch case keeps the handle; this one
    /// must not.
    #[test]
    fn a_read_error_on_the_held_source_drops_it() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "reuse_read_error");
        let src = dir.join("source.bin");
        std::fs::write(&src, b"0123456789abcdef").unwrap();
        let md5 = util::md5::md5_file_slice(&src, 0, 4).unwrap();
        let reuse = reuse_at(&md5, 4, 0);
        let out_path = dir.join("out.bin");
        let mut file = temp_out(&out_path);
        let mut out = SeekRecording::new(&mut file);
        let ctx = test_ctx();
        let mut state = ReuseState::new(&ctx);
        state.src_handle = Some(
            std::fs::OpenOptions::new()
                .write(true)
                .open(&src)
                .expect("the source exists"),
        );
        let first = chunk_at("c0", &md5, 0, 4);

        let outcome =
            try_reuse_slice(&mut state.call(&src, &first, &mut out).with_reuse(&reuse)).unwrap();

        assert!(matches!(outcome, ChunkOutcome::Download));
        assert!(
            state.src_handle.is_none(),
            "a failed read leaves no handle for the next chunk"
        );
        assert!(
            out.seeks.is_empty(),
            "the read fails before the download path positions the sink"
        );
        assert_eq!(out.bytes, 0, "a failed read must not write to the sink");
        assert_eq!(
            std::fs::metadata(&out_path).unwrap().len(),
            0,
            "a failed read must not leave bytes behind in the sink"
        );

        // The dropped handle costs one open, not the file's reuse: the next
        // chunk takes the same readable path and copies from it.
        let second = chunk_at("c1", &md5, 4, 4);
        let outcome =
            try_reuse_slice(&mut state.call(&src, &second, &mut out).with_reuse(&reuse)).unwrap();
        assert!(matches!(outcome, ChunkOutcome::Reused));
        assert!(
            state.src_handle.is_some(),
            "the reopened handle is kept for later chunks"
        );
        out.flush().unwrap();
        let written = std::fs::read(&out_path).unwrap();
        assert_eq!(written.len(), 8);
        assert_eq!(&written[4..], b"0123");
    }
    /// A source that cannot be opened is not a file failure: the chunk is
    /// downloaded, and the empty slot lets the next chunk try a fresh open.
    #[test]
    fn a_missing_reuse_source_falls_back_to_download() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "reuse_missing");
        let src = dir.join("never-written.bin");
        let md5 = "d41d8cd98f00b204e9800998ecf8427e";
        let reuse = reuse_at(md5, 4, 8);
        let c = chunk_at("c0", md5, 4, 4);
        let mut file = temp_out(&dir.join("out.bin"));
        let mut out = SeekRecording::new(&mut file);
        let ctx = test_ctx();
        let mut state = ReuseState::new(&ctx);

        let outcome =
            try_reuse_slice(&mut state.call(&src, &c, &mut out).with_reuse(&reuse)).unwrap();
        assert!(matches!(outcome, ChunkOutcome::Download));
        assert!(
            state.src_handle.is_none(),
            "a failed open leaves no handle behind"
        );
        assert!(
            out.seeks.is_empty(),
            "the download path must not position the sink; the streaming sink places it"
        );
        assert_eq!(
            out.bytes, 0,
            "the download path must not write into the sink"
        );
    }
    /// A chunk with no local reuse candidate is downloaded, and the failed
    /// lookup must not touch the sink: the download path builds its own
    /// streaming sink, which positions the file when it starts.
    #[test]
    fn a_chunk_with_no_reuse_candidate_falls_back_without_touching_the_sink() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "reuse_none");
        let md5 = "d41d8cd98f00b204e9800998ecf8427e";
        // An entry for a different chunk identity: the lookup finds nothing.
        let reuse = reuse_at("00000000000000000000000000000000", 4, 0);
        let c = chunk_at("c0", md5, 0, 4);
        let out_path = dir.join("out.bin");
        let mut file = temp_out(&out_path);
        let mut out = SeekRecording::new(&mut file);
        let ctx = test_ctx();
        let mut state = ReuseState::new(&ctx);

        let outcome = try_reuse_slice(
            &mut state
                .call(&dir.join("never-written.bin"), &c, &mut out)
                .with_reuse(&reuse),
        )
        .unwrap();

        assert!(matches!(outcome, ChunkOutcome::Download));
        assert!(
            state.src_handle.is_none(),
            "there is no source to hold open"
        );
        assert!(
            out.seeks.is_empty(),
            "the download path must not position the sink for a missing candidate"
        );
        assert_eq!(
            out.bytes, 0,
            "the download path must not write into the sink"
        );
        assert_eq!(
            std::fs::metadata(&out_path).unwrap().len(),
            0,
            "nothing may land in the sink before the download starts"
        );
    }
    /// A reuse candidate whose local slice does not hash to the chunk's digest
    /// is downloaded. The mismatch is found before the sink is positioned, so
    /// the sink must not move or receive bytes — and the verified handle is
    /// kept for the next chunk, since the file itself is readable.
    #[test]
    fn a_reuse_slice_digest_mismatch_falls_back_without_touching_the_sink() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "reuse_mismatch");
        let src = dir.join("source.bin");
        std::fs::write(&src, b"0123456789abcdef").unwrap();
        // The chunk claims the first slice's digest, but the candidate points
        // at the fourth slice, which hashes differently.
        let md5 = util::md5::md5_file_slice(&src, 0, 4).unwrap();
        let reuse = reuse_at(&md5, 4, 8);
        let c = chunk_at("c0", &md5, 0, 4);
        let out_path = dir.join("out.bin");
        let mut file = temp_out(&out_path);
        let mut out = SeekRecording::new(&mut file);
        let ctx = test_ctx();
        let mut state = ReuseState::new(&ctx);

        let outcome =
            try_reuse_slice(&mut state.call(&src, &c, &mut out).with_reuse(&reuse)).unwrap();

        assert!(matches!(outcome, ChunkOutcome::Download));
        assert!(
            state.src_handle.is_some(),
            "a readable source stays open for the next chunk when only the slice digest failed"
        );
        assert!(
            out.seeks.is_empty(),
            "the mismatch must be found before the sink is positioned"
        );
        assert_eq!(out.bytes, 0, "a mismatching slice must not be written");
        assert_eq!(
            std::fs::metadata(&out_path).unwrap().len(),
            0,
            "nothing may land in the sink when the slice does not verify"
        );
    }
    /// The resume gate reads the at-open snapshot, so a chunk the failed
    /// download rolled back out of the `.tmp` must be downloaded again rather
    /// than kept as complete: after the truncation its slice no longer
    /// validates (the bytes are gone), so validation falls through.
    #[test]
    fn a_rollback_moves_the_resume_point_back_to_the_failed_chunk() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "rollback_resume");
        let tmp = dir.join("foo.dat.tmp");
        std::fs::write(&tmp, b"01234567").unwrap();
        let mut out = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&tmp)
            .unwrap();
        let ctx = test_ctx();
        let md5 = util::md5::md5_digest(b"4567").to_hex();
        let c = chunk_at("c1", &md5, 4, 4);
        let missing = dir.join("never-written.bin");
        let mut state = ReuseState::new(&ctx);
        state.tmp_len = 8;
        state.resume_prefix_len = 8;

        let outcome = try_reuse_slice(&mut state.call(&missing, &c, &mut out)).unwrap();
        assert!(
            matches!(outcome, ChunkOutcome::Resumed),
            "the chunk's end is inside the tmp"
        );

        // The rollback and the tracked resume point move together; the update
        // is the caller's, not a value the test sets by hand.
        rollback_failed_chunk(&mut out, &tmp, &c, &mut state.tmp_len).unwrap();
        assert_eq!(state.tmp_len, 4, "the tracked point follows the truncation");
        let outcome = try_reuse_slice(&mut state.call(&missing, &c, &mut out)).unwrap();
        assert!(
            matches!(outcome, ChunkOutcome::Download),
            "the rolled-back chunk must not be resumed"
        );
        assert_eq!(std::fs::metadata(&tmp).unwrap().len(), 4);
    }
    /// A good resume prefix re-validates: the chunk is kept as `Resumed`
    /// with no fallback counted and nothing written.
    #[test]
    fn a_good_resume_prefix_is_resumed_without_a_fallback() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "resume_good");
        let _ = diagnostics::take();
        let tmp = dir.join("foo.dat.tmp");
        std::fs::write(&tmp, b"01234567").unwrap();
        let mut file = temp_out(&tmp);
        // `temp_out` truncated the file; rewrite through the handle.
        file.seek(SeekFrom::Start(0)).unwrap();
        file.write_all(b"01234567").unwrap();
        file.flush().unwrap();
        let mut out = SeekRecording::new(&mut file);
        let ctx = test_ctx();
        let md5 = util::md5::md5_digest(b"4567").to_hex();
        let c = chunk_at("c1", &md5, 4, 4);
        let mut state = ReuseState::new(&ctx);
        state.tmp_len = 8;
        state.resume_prefix_len = 8;

        let outcome =
            try_reuse_slice(&mut state.call(&dir.join("never-written.bin"), &c, &mut out)).unwrap();
        assert!(matches!(outcome, ChunkOutcome::Resumed));
        assert_eq!(out.bytes, 0, "a resumed chunk writes nothing");
        let diag = diagnostics::take();
        assert_eq!(diag.resume_md5_fallbacks, 0);
        assert_eq!(diag.reuse_io_fallbacks, 0);
    }
    /// A corrupt resume prefix falls through to a verified salvage slice:
    /// `Reused`, one resume fallback counted, and the salvage MD5 mismatch
    /// contract is untouched (`reuse_io_fallbacks` stays zero — a salvage
    /// mismatch counts in neither counter).
    #[test]
    fn a_corrupt_resume_prefix_falls_through_to_salvage() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "resume_corrupt_salvage");
        let _ = diagnostics::take();
        let src = dir.join("source.bin");
        std::fs::write(&src, b"01234567").unwrap();
        let tmp = dir.join("foo.dat.tmp");
        std::fs::write(&tmp, b"0123XXXX").unwrap();
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&tmp)
            .unwrap();
        let mut out = SeekRecording::new(&mut file);
        let ctx = test_ctx();
        let md5 = util::md5::md5_digest(b"4567").to_hex();
        let reuse = reuse_at(&md5, 4, 4);
        let c = chunk_at("c1", &md5, 4, 4);
        let mut state = ReuseState::new(&ctx);
        state.tmp_len = 8;
        state.resume_prefix_len = 8;

        let outcome =
            try_reuse_slice(&mut state.call(&src, &c, &mut out).with_reuse(&reuse)).unwrap();
        assert!(matches!(outcome, ChunkOutcome::Reused));
        let diag = diagnostics::take();
        assert_eq!(diag.resume_md5_fallbacks, 1);
        assert_eq!(diag.reuse_io_fallbacks, 0);
        out.flush().unwrap();
        drop(out);
        assert_eq!(std::fs::read(&tmp).unwrap(), b"01234567");
    }
    /// A corrupt resume prefix with no salvage candidate downloads: one
    /// resume fallback counted, nothing written by this path, and the
    /// temp file itself is never truncated by validation.
    #[test]
    fn a_corrupt_resume_prefix_without_a_candidate_downloads() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_temp", "resume_corrupt_download");
        let _ = diagnostics::take();
        let tmp = dir.join("foo.dat.tmp");
        std::fs::write(&tmp, b"0123XXXX").unwrap();
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&tmp)
            .unwrap();
        let mut out = SeekRecording::new(&mut file);
        let ctx = test_ctx();
        let md5 = util::md5::md5_digest(b"4567").to_hex();
        let c = chunk_at("c1", &md5, 4, 4);
        let mut state = ReuseState::new(&ctx);
        state.tmp_len = 8;
        state.resume_prefix_len = 8;

        let outcome =
            try_reuse_slice(&mut state.call(&dir.join("never-written.bin"), &c, &mut out)).unwrap();
        assert!(matches!(outcome, ChunkOutcome::Download));
        assert_eq!(out.bytes, 0, "validation itself writes nothing");
        assert_eq!(state.tmp_len, 8, "validation never assigns tmp_len");
        let diag = diagnostics::take();
        assert_eq!(diag.resume_md5_fallbacks, 1);
        assert_eq!(diag.reuse_io_fallbacks, 0);
        drop(out);
        assert_eq!(
            std::fs::read(&tmp).unwrap(),
            b"0123XXXX",
            "validation never truncates or deletes the temp file"
        );
    }
}
