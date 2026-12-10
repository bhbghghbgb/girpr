//! Bounded byte I/O mechanics shared by the two repair writers.
//!
//! The in-place writer copies bytes inside one file and zero-fills its holes;
//! the temp writer copies a verified slice into the `_tmp`. Both assemble their
//! output in pieces of at most [`PIECE`] bytes, and both charge the write
//! ceiling at the same points. This crate owns those piece loops; the callers
//! keep the policy — the ceiling checks, the settled-byte accounting, and the
//! distinct "short / read failed / done" vocabularies each path reports.
//!
//! The reserved-capacity bounded read is *not* reimplemented here:
//! [`capture_bounded`] composes `girpr_util_hash::read_up_to`, so there is one implementation of
//! the "reserve spare capacity, read through a bounded `Take`" mechanics.

use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::OnceLock;

use anyhow::Result;

/// The piece both repair writers copy and zero in.
pub const PIECE: usize = 512 * 1024;

/// The shared zero block for a hole fill: [`PIECE`] zero bytes, allocated once.
pub fn zeros() -> &'static [u8] {
    static ZEROS: OnceLock<Vec<u8>> = OnceLock::new();
    ZEROS.get_or_init(|| vec![0u8; PIECE])
}

/// Grow a reusable scratch buffer to at least `want` bytes and hand back that
/// prefix. A file's pieces are written one at a time, so one buffer per file
/// is enough and is never shrunk between calls.
pub fn scratch(buf: &mut Vec<u8>, want: usize) -> &mut [u8] {
    if buf.len() < want {
        buf.resize(want, 0);
    }
    &mut buf[..want]
}

/// How a bounded copy ended. A caller maps these to its own vocabulary; the
/// leaf deliberately does not guess whether a short source or a read error
/// should fall back to a download.
#[derive(Debug)]
pub enum CopyEnd {
    /// Every byte was read and written.
    Complete,
    /// The source ended before `want` bytes were copied; `have` landed.
    Short { have: u64, want: u64 },
    /// A read failed. The concrete error is kept for the caller to surface.
    Failed(std::io::Error),
}

/// Copy `len` bytes through `rw` in pieces of at most `piece.len()`.
///
/// Each piece is read **before** it is charged, written and settled, so a
/// source that overlaps the destination in the same handle survives the write
/// of its own piece. `charge(n)` runs before the piece lands (the live write
/// ceiling), and `settle(n)` after it lands (the verified write ceiling);
/// both are the caller's policy. A short read or a read error is reported as
/// [`CopyEnd::Short`] / [`CopyEnd::Failed`] with no policy attached.
pub fn copy_bounded<RW>(
    rw: &mut RW,
    len: u64,
    piece: &mut [u8],
    mut charge: impl FnMut(u64) -> Result<()>,
    mut settle: impl FnMut(u64) -> Result<()>,
) -> Result<CopyEnd>
where
    RW: Read + Write,
{
    let mut done = 0u64;
    while done < len {
        let want = ((len - done) as usize).min(piece.len());
        let n = match rw.read(&mut piece[..want]) {
            Ok(n) => n,
            Err(e) => return Ok(CopyEnd::Failed(e)),
        };
        if n == 0 {
            return Ok(CopyEnd::Short {
                have: done,
                want: len,
            });
        }
        charge(n as u64)?;
        rw.write_all(&piece[..n])?;
        settle(n as u64)?;
        done += n as u64;
    }
    Ok(CopyEnd::Complete)
}

/// A single handle with independent read and write cursors. Each operation
/// seeks before touching the handle, so the two cursors cannot disturb one
/// another and an overlapping source is read in full before its piece is
/// written.
struct Positioned<'a, T> {
    inner: &'a mut T,
    read_at: u64,
    write_at: u64,
}

impl<T: Read + Seek> Read for Positioned<'_, T> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.inner.seek(SeekFrom::Start(self.read_at))?;
        // Read the whole piece, exactly as the in-file copy's `read_exact`
        // did: a short source is an error, not a partial piece.
        self.inner.read_exact(buf)?;
        self.read_at += buf.len() as u64;
        Ok(buf.len())
    }
}

impl<T: Write + Seek> Write for Positioned<'_, T> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.inner.seek(SeekFrom::Start(self.write_at))?;
        let n = self.inner.write(buf)?;
        self.write_at += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// How an in-file copy ended on its **source** side.
///
/// The split mirrors [`copy_bounded`]'s `Ok(CopyEnd)` policy: a source that
/// cannot be read whole — a failed seek to the source, a read error, or a
/// source that ends early — is an `Ok` ending the caller may fall back on
/// (for example by downloading the chunk instead), while a failed write
/// (including the seek to the destination), a refused `charge`, and a refused
/// `settle` stay the function's `Err`, because those failures are not about
/// the source and no fallback can answer them.
#[derive(Debug)]
pub enum CopyWithinEnd {
    /// Every byte was read and written.
    Complete,
    /// The source ended before `len` bytes were copied; `have` landed.
    Short { have: u64, want: u64 },
    /// Seeking to the source or reading from it failed. The concrete error
    /// is kept for the caller to surface.
    Failed(std::io::Error),
}

/// Copy `len` bytes from `src` to `dst` inside one handle, in pieces, and
/// report a source-side failure apart from a write-side one.
///
/// This is the in-place writer's copy: the source and destination offsets live
/// in the same file, so every piece is read before it is written. See
/// [`CopyWithinEnd`] for which failures come back as an `Ok` ending and which
/// stay the `Err`.
///
/// Reading a piece before writing it is enough for one piece, and for every
/// shape whose destination is at or below the source. It is not enough when
/// the destination sits **above** the source, the ranges overlap, and the
/// copy spans several pieces: the first piece's write then lands on source
/// bytes a later piece has not read yet, and those bytes are copied corrupted.
/// That shape walks backwards from the last piece instead, so each write
/// lands above every source byte that is still unread and the result is the
/// source exactly as it was before the copy began.
pub fn copy_within_classified<T>(
    rw: &mut T,
    src: u64,
    dst: u64,
    len: u64,
    piece: &mut [u8],
    mut charge: impl FnMut(u64) -> Result<()>,
    mut settle: impl FnMut(u64) -> Result<()>,
) -> Result<CopyWithinEnd>
where
    T: Read + Write + Seek,
{
    if len == 0 {
        return Ok(CopyWithinEnd::Complete);
    }
    // The destination is above the source (`dst - src`, taken only once
    // `dst > src` is known, so it cannot wrap), the ranges overlap
    // (`dst - src < len`), and one piece cannot hold the whole copy. A
    // single piece is safe forwards — it is read in full before it is
    // written — so it keeps the forward path below, as does every other
    // shape.
    if !piece.is_empty() && dst > src && dst - src < len && len > piece.len() as u64 {
        let mut remaining = len;
        while remaining > 0 {
            let n = remaining.min(piece.len() as u64);
            // This piece's offset within the copied range. Walking it down
            // from the last piece to the first keeps every write clear of
            // the source bytes below `src + within`, which are the ones
            // still to be read.
            let within = remaining - n;
            // Seeking to and reading the source are the source side: a
            // failure there is a `Failed` ending. The seek to the
            // destination below is positioning for the write, so its failure
            // stays the `Err` with the write that follows it.
            if let Err(e) = rw.seek(SeekFrom::Start(src + within)) {
                return Ok(CopyWithinEnd::Failed(e));
            }
            if let Err(e) = rw.read_exact(&mut piece[..n as usize]) {
                return Ok(CopyWithinEnd::Failed(e));
            }
            charge(n)?;
            rw.seek(SeekFrom::Start(dst + within))?;
            rw.write_all(&piece[..n as usize])?;
            settle(n)?;
            remaining -= n;
        }
        return Ok(CopyWithinEnd::Complete);
    }
    let mut positioned = Positioned {
        inner: rw,
        read_at: src,
        write_at: dst,
    };
    match copy_bounded(&mut positioned, len, piece, charge, settle)? {
        CopyEnd::Complete => Ok(CopyWithinEnd::Complete),
        CopyEnd::Short { have, want } => Ok(CopyWithinEnd::Short { have, want }),
        CopyEnd::Failed(e) => Ok(CopyWithinEnd::Failed(e)),
    }
}

/// Copy inside one handle, with every failure as a hard error.
///
/// The contract [`copy_within_classified`] existed before it did: a short
/// source or a read error is the `Err`, exactly like a write failure or a
/// refused charge/settle, matching the old `read_exact` loop. Callers that
/// keep that all-or-nothing vocabulary stay on this function; a caller that
/// falls back when the source cannot be read uses the classified sibling.
pub fn copy_within_bounded<T>(
    rw: &mut T,
    src: u64,
    dst: u64,
    len: u64,
    piece: &mut [u8],
    charge: impl FnMut(u64) -> Result<()>,
    settle: impl FnMut(u64) -> Result<()>,
) -> Result<()>
where
    T: Read + Write + Seek,
{
    match copy_within_classified(rw, src, dst, len, piece, charge, settle)? {
        CopyWithinEnd::Complete => Ok(()),
        CopyWithinEnd::Short { have, want } => {
            anyhow::bail!("in-file copy ended after {have} of {want} bytes")
        }
        CopyWithinEnd::Failed(e) => Err(e.into()),
    }
}

/// Write `len` zero bytes at `offset` in pieces from the shared zero block.
///
/// The whole length is charged once, before the first piece lands — a hole is
/// reserved as a whole, so a ceiling that trips cannot leave it half-filled.
/// Each piece is then written and settled at the call site's chosen points.
pub fn zero_bounded<W>(
    out: &mut W,
    offset: u64,
    len: u64,
    charge: impl FnOnce(u64) -> Result<()>,
    mut settle: impl FnMut(u64) -> Result<()>,
) -> Result<()>
where
    W: Write + Seek,
{
    if len == 0 {
        return Ok(());
    }
    charge(len)?;
    let zeros = zeros();
    // `write_all` advances the cursor by exactly the bytes it wrote, so one
    // positioning up front makes every following piece contiguous. Re-seeking
    // per piece would only re-state the position the previous write left.
    out.seek(SeekFrom::Start(offset))?;
    let mut left = len;
    while left > 0 {
        let n = (left as usize).min(zeros.len());
        out.write_all(&zeros[..n])?;
        settle(n as u64)?;
        left -= n as u64;
    }
    Ok(())
}

/// How a bounded capture read ended. A caller classifies a short source or a
/// failed seek/read in its own terms; the leaf only reports what happened.
#[derive(Debug)]
pub enum Capture {
    /// The whole range was read into `buf`.
    Complete,
    /// The source ended before the range did. Bytes read so far are in `buf`.
    Short { have: u64, want: u64 },
    /// A seek or read failed. The concrete error is kept for the caller.
    Failed(std::io::Error),
}

/// Read up to `len` bytes into reserved spare capacity, in [`PIECE`] pieces.
///
/// The reserved-capacity read itself is `girpr_util_hash::read_up_to`: each
/// piece is appended through a bounded `Take` so spare capacity is never
/// zero-filled before the read overwrites it. `buf` is cleared first, so a
/// reused staging buffer carries only the bytes of the current range. An
/// unrepresentable length or a failed reservation is a short capture, so the
/// caller falls back rather than aborting on a corrupt manifest.
pub fn capture_bounded<R: Read>(f: &mut R, len: u64, buf: &mut Vec<u8>) -> Capture {
    let want = match usize::try_from(len) {
        Ok(n) => n,
        Err(_) => return Capture::Short { have: 0, want: len },
    };
    if girpr_util_hash::reserve_exact(buf, want).is_err() {
        return Capture::Short { have: 0, want: len };
    }
    buf.clear();
    let mut remaining = len;
    while remaining > 0 {
        let piece = (remaining as usize).min(PIECE);
        let start = buf.len();
        let n = match girpr_util_hash::read_up_to(f, buf, piece) {
            Ok(n) => n,
            Err(e) => {
                buf.truncate(start);
                // A genuine read failure is the `io::Error` `read_to_end`
                // returned; keep it intact so this path's `Failed` variant is
                // still the concrete error the caller can surface.
                let e = match e.downcast::<std::io::Error>() {
                    Ok(e) => e,
                    Err(e) => std::io::Error::other(e.to_string()),
                };
                return Capture::Failed(e);
            }
        };
        if n == 0 {
            return Capture::Short {
                have: len - remaining,
                want: len,
            };
        }
        remaining -= n as u64;
    }
    Capture::Complete
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn noop(_: u64) -> Result<()> {
        Ok(())
    }

    #[test]
    fn a_bounded_copy_keeps_read_before_write_for_an_overlapping_piece() {
        // One piece, source and destination overlapping: the read must finish
        // before the write, or the destination would clobber the source.
        let original: Vec<u8> = (0..16).map(|i| i as u8).collect();
        let mut rw = Cursor::new(original.clone());
        let mut piece = [0u8; 8];
        let charged = std::cell::RefCell::new(Vec::new());
        let settled = std::cell::RefCell::new(Vec::new());
        copy_within_bounded(
            &mut rw,
            0,
            2,
            4,
            &mut piece,
            |n| {
                charged.borrow_mut().push(n);
                Ok(())
            },
            |n| {
                settled.borrow_mut().push(n);
                Ok(())
            },
        )
        .unwrap();
        let mut want = original.clone();
        want[2..6].copy_from_slice(&original[0..4]);
        assert_eq!(rw.into_inner(), want);
        assert_eq!(charged.into_inner(), vec![4]);
        assert_eq!(settled.into_inner(), vec![4]);
    }

    #[test]
    fn a_bounded_copy_preserves_exact_and_source_after_destination_overlaps() {
        let original: Vec<u8> = (0..24).map(|i| (i as u8) * 7 + 1).collect();

        // Exact overlap, several pieces: source and destination are the same
        // range, so each read-before-write piece lands back where it came from.
        {
            let mut rw = Cursor::new(original.clone());
            let mut piece = [0u8; 8];
            copy_within_bounded(&mut rw, 0, 0, 24, &mut piece, noop, noop).unwrap();
            assert_eq!(rw.into_inner(), original);
        }

        // Source after destination: the write lands on an earlier range and
        // cannot clobber a source piece that has not been read yet.
        {
            let mut rw = Cursor::new(original.clone());
            let mut piece = [0u8; 8];
            copy_within_bounded(&mut rw, 8, 2, 16, &mut piece, noop, noop).unwrap();
            let mut want = original.clone();
            want[2..18].copy_from_slice(&original[8..24]);
            assert_eq!(rw.into_inner(), want);
        }
    }

    #[test]
    fn a_multi_piece_upward_copy_matches_a_snapshot_of_the_source() {
        // Destination above source, ranges overlapping, and the copy spanning
        // several pieces: an earlier piece's write lands on source bytes a
        // later piece has not read yet, so the result must still be exactly
        // the source as it was before the copy began.
        let original: Vec<u8> = (0..64).map(|i| ((i * 7 + 1) % 256) as u8).collect();
        // (piece length, source, destination, length)
        let cases = [
            (4usize, 0u64, 2u64, 12u64),
            (4, 0, 1, 12),  // destination one byte above the source
            (4, 0, 9, 12),  // destination near the end of the source range
            (4, 5, 6, 10),  // length not a whole number of pieces
            (8, 3, 11, 24), // a shift of exactly one piece, still overlapping
            (8, 0, 8, 20),
        ];
        for (piece_len, src, dst, len) in cases {
            let mut rw = Cursor::new(original.clone());
            let mut piece = vec![0u8; piece_len];
            let charged = std::cell::RefCell::new(Vec::new());
            let settled = std::cell::RefCell::new(Vec::new());
            copy_within_bounded(
                &mut rw,
                src,
                dst,
                len,
                &mut piece,
                |n| {
                    charged.borrow_mut().push(n);
                    Ok(())
                },
                |n| {
                    settled.borrow_mut().push(n);
                    Ok(())
                },
            )
            .unwrap();
            let mut want = original.clone();
            want[dst as usize..(dst + len) as usize]
                .copy_from_slice(&original[src as usize..(src + len) as usize]);
            assert_eq!(
                rw.into_inner(),
                want,
                "piece={piece_len} src={src} dst={dst} len={len}"
            );
            let charged = charged.into_inner();
            let settled = settled.into_inner();
            assert_eq!(charged, settled, "each piece is charged before it settles");
            assert_eq!(charged.iter().sum::<u64>(), len);
        }
    }

    /// The backward walk for an upward overlapping multi-piece copy writes
    /// each piece with `write_all` directly on the seekable handle, rather
    /// than through `copy_bounded`'s positioned adapter. A handle that only
    /// accepts part of a piece per `write` must still land every byte:
    /// `write_all` drains the remainder at the advancing cursor, and each
    /// piece is charged and settled once, in backward piece order.
    #[test]
    fn a_backward_copy_drains_short_writes_and_matches_the_source_snapshot() {
        struct ShortWritingCursor {
            inner: Cursor<Vec<u8>>,
            max_per_write: usize,
            write_calls: usize,
        }
        impl Read for ShortWritingCursor {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.inner.read(buf)
            }
        }
        impl Write for ShortWritingCursor {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.write_calls += 1;
                let n = buf.len().min(self.max_per_write);
                self.inner.write(&buf[..n])
            }
            fn flush(&mut self) -> std::io::Result<()> {
                self.inner.flush()
            }
        }
        impl Seek for ShortWritingCursor {
            fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
                self.inner.seek(pos)
            }
        }

        let original: Vec<u8> = (0..64).map(|i| ((i * 7 + 1) % 256) as u8).collect();
        // (piece length, source, destination, length, max bytes per write).
        // Every case takes the backward branch: the destination is above the
        // source, the ranges overlap, and the copy spans several pieces.
        let cases = [
            (4usize, 0u64, 1u64, 12u64, 1usize), // dst one byte above the source
            (4, 0, 2, 12, 2),
            (4, 0, 9, 12, 3),  // destination near the end of the source range
            (4, 5, 6, 10, 1),  // length not a whole number of pieces
            (8, 3, 11, 24, 2), // a shift of exactly one piece, still overlapping
            (8, 0, 8, 20, 3),
            (3, 5, 7, 10, 2), // tail piece smaller than the per-write cap
            (5, 2, 9, 13, 2),
            (2, 0, 1, 7, 1),
            (7, 4, 5, 15, 3),
        ];
        for (piece_len, src, dst, len, max_per_write) in cases {
            assert!(
                dst > src && dst - src < len && len > piece_len as u64,
                "case must take the backward branch: piece={piece_len} src={src} dst={dst} len={len}"
            );
            assert!(
                max_per_write < piece_len,
                "case must short-write whole pieces: piece={piece_len} cap={max_per_write}"
            );
            let mut rw = ShortWritingCursor {
                inner: Cursor::new(original.clone()),
                max_per_write,
                write_calls: 0,
            };
            let mut piece = vec![0u8; piece_len];
            let charged = std::cell::RefCell::new(Vec::new());
            let settled = std::cell::RefCell::new(Vec::new());
            copy_within_bounded(
                &mut rw,
                src,
                dst,
                len,
                &mut piece,
                |n| {
                    charged.borrow_mut().push(n);
                    Ok(())
                },
                |n| {
                    settled.borrow_mut().push(n);
                    Ok(())
                },
            )
            .unwrap();
            let write_calls = rw.write_calls;
            let mut want = original.clone();
            want[dst as usize..(dst + len) as usize]
                .copy_from_slice(&original[src as usize..(src + len) as usize]);
            assert_eq!(
                rw.inner.into_inner(),
                want,
                "piece={piece_len} src={src} dst={dst} len={len} cap={max_per_write}"
            );

            // Piece sizes in the order the backward walk lands them: whole
            // pieces from the end of the range, then any tail piece.
            let mut expected = Vec::new();
            let mut remaining = len;
            while remaining > 0 {
                let n = remaining.min(piece_len as u64);
                expected.push(n);
                remaining -= n;
            }
            let expected_calls: usize = expected
                .iter()
                .map(|&n| (n as usize).div_ceil(max_per_write))
                .sum();
            assert_eq!(
                write_calls, expected_calls,
                "write_all drains each piece at the capped handle: \
                 piece={piece_len} src={src} dst={dst} len={len} cap={max_per_write}"
            );
            assert!(
                write_calls > expected.len(),
                "partial writes really happened: piece={piece_len} cap={max_per_write}"
            );
            assert_eq!(
                charged.into_inner(),
                expected,
                "each piece is charged once, in backward order"
            );
            assert_eq!(
                settled.into_inner(),
                expected,
                "each piece is settled once, paired with its charge"
            );
        }
    }

    #[test]
    fn a_bounded_copy_reports_a_short_source_and_a_read_error_apart() {
        struct Failing;
        impl Read for Failing {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("read failed"))
            }
        }
        impl Write for Failing {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let mut short = Cursor::new(vec![1u8, 2, 3]);
        let mut piece = [0u8; 8];
        match copy_bounded(&mut short, 5, &mut piece, noop, noop).unwrap() {
            CopyEnd::Short { have, want } => {
                assert_eq!((have, want), (3, 5));
            }
            other => panic!("expected a short copy, got {other:?}"),
        }
        let mut failing = Failing;
        assert!(matches!(
            copy_bounded(&mut failing, 5, &mut piece, noop, noop).unwrap(),
            CopyEnd::Failed(_)
        ));
    }

    /// A handle whose reads always fail, for pinning where a read error lands
    /// in the classified in-file copy.
    struct FailingReads {
        inner: Cursor<Vec<u8>>,
    }

    impl Read for FailingReads {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("read failed"))
        }
    }

    impl Write for FailingReads {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Seek for FailingReads {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(pos)
        }
    }

    /// A handle whose writes always fail.
    struct FailingWrites {
        inner: Cursor<Vec<u8>>,
    }

    impl Read for FailingWrites {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.inner.read(buf)
        }
    }

    impl Write for FailingWrites {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("write failed"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Seek for FailingWrites {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(pos)
        }
    }

    /// A handle that refuses one absolute seek target, so a test can fail the
    /// seek to the source and the seek to the destination apart.
    struct UnseekableAt {
        inner: Cursor<Vec<u8>>,
        fail_at: u64,
    }

    impl Read for UnseekableAt {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.inner.read(buf)
        }
    }

    impl Write for UnseekableAt {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.inner.write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Seek for UnseekableAt {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            if matches!(pos, SeekFrom::Start(n) if n == self.fail_at) {
                return Err(std::io::Error::other("seek failed"));
            }
            self.inner.seek(pos)
        }
    }

    /// The classification is the split a fallback-eligible failure needs: a
    /// source that cannot be read whole is an `Ok` ending on both copy
    /// shapes, and the concrete error rides along.
    #[test]
    fn a_classified_within_copy_reports_a_source_ending_apart() {
        // A read error forwards.
        let mut failing = FailingReads {
            inner: Cursor::new(vec![0u8; 16]),
        };
        let mut piece = [0u8; 8];
        match copy_within_classified(&mut failing, 0, 4, 5, &mut piece, noop, noop).unwrap() {
            CopyWithinEnd::Failed(e) => assert_eq!(e.to_string(), "read failed"),
            other => panic!("expected a failed source read, got {other:?}"),
        }

        // A source that ends early forwards as the `read_exact` failure it is.
        let mut short = Cursor::new(vec![1u8, 2, 3]);
        match copy_within_classified(&mut short, 0, 0, 5, &mut piece, noop, noop).unwrap() {
            CopyWithinEnd::Failed(e) => {
                assert_eq!(e.kind(), std::io::ErrorKind::UnexpectedEof);
            }
            other => panic!("expected a short source read, got {other:?}"),
        }

        // An empty piece reads nothing and ends short, with the byte counts.
        let mut cur = Cursor::new(vec![0u8; 16]);
        let mut empty: [u8; 0] = [];
        match copy_within_classified(&mut cur, 0, 4, 5, &mut empty, noop, noop).unwrap() {
            CopyWithinEnd::Short { have, want } => assert_eq!((have, want), (0, 5)),
            other => panic!("expected a short copy, got {other:?}"),
        }

        // A seek to the source forwards.
        let mut unseekable = UnseekableAt {
            inner: Cursor::new(vec![0u8; 16]),
            fail_at: 0,
        };
        match copy_within_classified(&mut unseekable, 0, 8, 4, &mut piece, noop, noop).unwrap() {
            CopyWithinEnd::Failed(e) => assert_eq!(e.to_string(), "seek failed"),
            other => panic!("expected a failed source seek, got {other:?}"),
        }

        // The backward shape classifies its source side the same way: a read
        // error, a short source, and a failed seek to the source (the first
        // piece read is the last one, at offset 8) are all `Failed`.
        let mut failing = FailingReads {
            inner: Cursor::new(vec![0u8; 64]),
        };
        let mut piece4 = [0u8; 4];
        match copy_within_classified(&mut failing, 0, 2, 12, &mut piece4, noop, noop).unwrap() {
            CopyWithinEnd::Failed(e) => assert_eq!(e.to_string(), "read failed"),
            other => panic!("expected a failed backward read, got {other:?}"),
        }
        let mut short = Cursor::new(vec![7u8; 6]);
        match copy_within_classified(&mut short, 0, 1, 12, &mut piece4, noop, noop).unwrap() {
            CopyWithinEnd::Failed(e) => {
                assert_eq!(e.kind(), std::io::ErrorKind::UnexpectedEof);
            }
            other => panic!("expected a short backward read, got {other:?}"),
        }
        let mut unseekable = UnseekableAt {
            inner: Cursor::new(vec![0u8; 64]),
            fail_at: 8,
        };
        match copy_within_classified(&mut unseekable, 0, 2, 12, &mut piece4, noop, noop).unwrap() {
            CopyWithinEnd::Failed(e) => assert_eq!(e.to_string(), "seek failed"),
            other => panic!("expected a failed backward source seek, got {other:?}"),
        }

        // And a copy that lands reports `Complete`.
        let mut cur = Cursor::new(vec![0u8; 16]);
        let mut piece8 = [0u8; 8];
        match copy_within_classified(&mut cur, 0, 8, 4, &mut piece8, noop, noop).unwrap() {
            CopyWithinEnd::Complete => {}
            other => panic!("expected a completed copy, got {other:?}"),
        }
    }

    /// The other side of the split: a failed write, a seek to the destination,
    /// a refused charge and a refused settle are the `Err` on both shapes.
    /// No source fallback may swallow them.
    #[test]
    fn a_classified_within_copy_keeps_write_side_failures_as_errors() {
        let mut piece8 = [0u8; 8];
        let mut failing = FailingWrites {
            inner: Cursor::new(vec![0u8; 16]),
        };
        let err =
            copy_within_classified(&mut failing, 0, 8, 4, &mut piece8, noop, noop).unwrap_err();
        assert_eq!(err.to_string(), "write failed");

        let mut piece4 = [0u8; 4];
        let mut failing = FailingWrites {
            inner: Cursor::new(vec![0u8; 64]),
        };
        let err =
            copy_within_classified(&mut failing, 0, 2, 12, &mut piece4, noop, noop).unwrap_err();
        assert_eq!(err.to_string(), "write failed");

        // The seek to the destination is write positioning, in both shapes.
        let mut unseekable = UnseekableAt {
            inner: Cursor::new(vec![0u8; 16]),
            fail_at: 8,
        };
        let err =
            copy_within_classified(&mut unseekable, 0, 8, 4, &mut piece8, noop, noop).unwrap_err();
        assert_eq!(err.to_string(), "seek failed");
        let mut unseekable = UnseekableAt {
            inner: Cursor::new(vec![0u8; 64]),
            fail_at: 10,
        };
        let err =
            copy_within_classified(&mut unseekable, 0, 2, 12, &mut piece4, noop, noop).unwrap_err();
        assert_eq!(err.to_string(), "seek failed");

        // A refused charge stops before its piece lands, in both shapes.
        let original: Vec<u8> = (0..16).map(|i| i as u8).collect();
        let mut cur = Cursor::new(original.clone());
        let refuse = |_: u64| Err(anyhow::anyhow!("write ceiling reached"));
        let err = copy_within_classified(&mut cur, 0, 8, 4, &mut piece8, refuse, noop).unwrap_err();
        assert_eq!(err.to_string(), "write ceiling reached");
        assert_eq!(cur.into_inner(), original);

        let original: Vec<u8> = (0..64).map(|i| i as u8).collect();
        let mut cur = Cursor::new(original.clone());
        let refuse = |_: u64| Err(anyhow::anyhow!("write ceiling reached"));
        let err =
            copy_within_classified(&mut cur, 0, 2, 12, &mut piece4, refuse, noop).unwrap_err();
        assert_eq!(err.to_string(), "write ceiling reached");
        assert_eq!(cur.into_inner(), original);

        // A refused settle is reported after its piece landed, in both shapes.
        let mut cur = Cursor::new((0..16).map(|i| i as u8).collect::<Vec<u8>>());
        let refuse = |_: u64| Err(anyhow::anyhow!("verified-write ceiling reached"));
        let err = copy_within_classified(&mut cur, 0, 8, 4, &mut piece8, noop, refuse).unwrap_err();
        assert_eq!(err.to_string(), "verified-write ceiling reached");
        assert_eq!(&cur.into_inner()[8..12], &[0, 1, 2, 3]);

        let mut cur = Cursor::new((0..64).map(|i| i as u8).collect::<Vec<u8>>());
        let refuse = |_: u64| Err(anyhow::anyhow!("verified-write ceiling reached"));
        let err =
            copy_within_classified(&mut cur, 0, 2, 12, &mut piece4, noop, refuse).unwrap_err();
        assert_eq!(err.to_string(), "verified-write ceiling reached");
        assert_eq!(&cur.into_inner()[10..14], &[8, 9, 10, 11]);
    }

    /// The pre-classification entry point keeps its contract: a source ending
    /// is a hard error with the same message, and a refused charge still is
    /// one.
    #[test]
    fn the_hard_error_within_copy_keeps_its_contract() {
        let mut piece8 = [0u8; 8];
        let mut failing = FailingReads {
            inner: Cursor::new(vec![0u8; 16]),
        };
        let err = copy_within_bounded(&mut failing, 0, 4, 5, &mut piece8, noop, noop).unwrap_err();
        assert_eq!(err.to_string(), "read failed");

        let mut short = Cursor::new(vec![1u8, 2, 3]);
        let err = copy_within_bounded(&mut short, 0, 0, 5, &mut piece8, noop, noop).unwrap_err();
        assert_eq!(err.to_string(), "failed to fill whole buffer");

        let mut cur = Cursor::new(vec![0u8; 16]);
        let mut empty: [u8; 0] = [];
        let err = copy_within_bounded(&mut cur, 0, 4, 5, &mut empty, noop, noop).unwrap_err();
        assert_eq!(err.to_string(), "in-file copy ended after 0 of 5 bytes");

        let mut cur = Cursor::new(vec![0u8; 16]);
        let refuse = |_: u64| Err(anyhow::anyhow!("write ceiling reached"));
        let err = copy_within_bounded(&mut cur, 0, 8, 4, &mut piece8, refuse, noop).unwrap_err();
        assert_eq!(err.to_string(), "write ceiling reached");
    }

    /// A writer that accepts only part of a piece still gets the whole copy:
    /// `write_all` drains it, while charge and settle stay once per read piece.
    /// A refused charge stops before the next piece lands, so the ceiling is
    /// charged at exactly the boundary the caller chose.
    #[test]
    fn a_bounded_copy_survives_short_writes_and_refuses_after_a_charge_failure() {
        struct ShortWrites {
            data: Vec<u8>,
            calls: usize,
        }
        impl Write for ShortWrites {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.calls += 1;
                let n = buf.len().min(2);
                self.data.extend_from_slice(&buf[..n]);
                Ok(n)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        struct Pair<'a, R: Read, W: Write> {
            r: &'a mut R,
            w: &'a mut W,
        }
        impl<R: Read, W: Write> Read for Pair<'_, R, W> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.r.read(buf)
            }
        }
        impl<R: Read, W: Write> Write for Pair<'_, R, W> {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.w.write(buf)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                self.w.flush()
            }
        }

        let source: Vec<u8> = (0..8).map(|i| i as u8).collect();
        let mut piece = [0u8; 4];
        let charged = std::cell::RefCell::new(Vec::new());
        let settled = std::cell::RefCell::new(Vec::new());
        {
            let mut src = Cursor::new(source.clone());
            let mut out = ShortWrites {
                data: Vec::new(),
                calls: 0,
            };
            let mut rw = Pair {
                r: &mut src,
                w: &mut out,
            };
            let end = copy_bounded(
                &mut rw,
                8,
                &mut piece,
                |n| {
                    charged.borrow_mut().push(n);
                    Ok(())
                },
                |n| {
                    settled.borrow_mut().push(n);
                    Ok(())
                },
            )
            .unwrap();
            assert!(matches!(end, CopyEnd::Complete));
            assert!(out.calls > 2, "write_all drains a partial writer");
            assert_eq!(out.data, source);
        }
        assert_eq!(charged.into_inner(), vec![4, 4]);
        assert_eq!(settled.into_inner(), vec![4, 4]);

        let mut src = Cursor::new(source.clone());
        let mut out = ShortWrites {
            data: Vec::new(),
            calls: 0,
        };
        let mut rw = Pair {
            r: &mut src,
            w: &mut out,
        };
        let mut charges = 0;
        let refused = copy_bounded(
            &mut rw,
            8,
            &mut piece,
            |_| {
                charges += 1;
                if charges == 2 {
                    Err(anyhow::anyhow!("write ceiling reached"))
                } else {
                    Ok(())
                }
            },
            noop,
        );
        assert!(refused.is_err());
        assert_eq!(
            out.data,
            source[..4],
            "the charged piece landed; the refused one did not"
        );
    }

    /// A writer that records each seek target and discards the bytes, so a
    /// test can count positioning calls without materialising a large hole.
    #[derive(Default)]
    struct SeekRecorder {
        seeks: Vec<u64>,
        pos: u64,
        written: u64,
    }

    impl Write for SeekRecorder {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.written += buf.len() as u64;
            self.pos += buf.len() as u64;
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Seek for SeekRecorder {
        fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
            self.pos = match from {
                SeekFrom::Start(n) => n,
                SeekFrom::End(n) => (self.pos as i64 + n) as u64,
                SeekFrom::Current(n) => (self.pos as i64 + n) as u64,
            };
            self.seeks.push(self.pos);
            Ok(self.pos)
        }
    }

    #[test]
    fn a_zero_fill_seeks_once_then_writes_contiguous_pieces() {
        let mut out = SeekRecorder::default();
        let len = 3 * PIECE as u64 - 7; // several whole pieces plus a short tail
        zero_bounded(&mut out, 11, len, noop, noop).unwrap();
        assert_eq!(
            out.seeks,
            vec![11],
            "one seek positions the whole contiguous run"
        );
        assert_eq!(out.written, len);
        assert_eq!(out.pos, 11 + len);
    }

    #[test]
    fn a_zero_fill_charges_once_and_settles_each_piece() {
        let mut out = Cursor::new(vec![0xAAu8; 16]);
        let charged = std::cell::RefCell::new(Vec::new());
        let settled = std::cell::RefCell::new(Vec::new());
        zero_bounded(
            &mut out,
            2,
            10,
            |n| {
                charged.borrow_mut().push(n);
                Ok(())
            },
            |n| {
                settled.borrow_mut().push(n);
                Ok(())
            },
        )
        .unwrap();
        let bytes = out.into_inner();
        assert_eq!(&bytes[2..12], &[0u8; 10]);
        assert_eq!(&bytes[..2], &[0xAA, 0xAA]);
        assert_eq!(charged.into_inner(), vec![10]);
        assert_eq!(settled.into_inner(), vec![10]);
    }

    #[test]
    fn a_capture_reads_only_the_range_through_reserved_capacity() {
        let data: Vec<u8> = (0..PIECE + 16).map(|i| (i % 251) as u8).collect();
        let mut f = Cursor::new(data.clone());
        let mut buf = vec![0xAAu8; 4];
        match capture_bounded(&mut f, (PIECE + 4) as u64, &mut buf) {
            Capture::Complete => {}
            other => panic!("expected a complete capture, got {other:?}"),
        }
        assert_eq!(buf, &data[..PIECE + 4]);
    }
}
