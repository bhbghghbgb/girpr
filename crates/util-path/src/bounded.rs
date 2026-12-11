//! Bounded local file reads and streamed comparisons.
//!
//! A whole-file local read must not allocate in proportion to whatever a
//! file on disk happens to contain: a replaced or planted file could be
//! gigabytes. So a read the caller intends to hold whole passes a byte cap
//! and refuses the piece that crosses it instead of appending it — the
//! buffer never grows past the cap, however large the file is. A comparison
//! the caller only needs as a yes/no answer never holds either side whole:
//! it streams both sides in fixed-size pieces and stops at the first
//! difference. The expected side of a comparison against in-memory bytes
//! bounds the read by construction: at most the expected length plus one
//! piece is ever read from disk.
//!
//! The cap is the caller's checked size for the file it expects (a
//! manifest ceiling, a config bound); over-cap is reported, never a silent
//! truncation, so each caller maps it onto its own error class.

use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

/// The piece every stream here moves at a time: heap-sized, so a compare or
/// copy of a GiB-scale file is a few thousand pieces rather than a hundred
/// thousand. It is a fixed ceiling — a read the caller bounds sizes its
/// piece to that bound instead (see [`bounded_piece`]) — so memory stays
/// flat however large the file on disk is. This crate's streamed piece is
/// its own sizing, independent of the piece size the repair writers copy in.
const STREAM_PIECE: usize = 512 * 1024;

/// The piece for a read bounded by `limit`: one past the limit so the
/// crossing is seen in a single read, but never more than a whole stream
/// piece, and never zero (an empty limit still has to see its first byte).
fn bounded_piece(limit: usize) -> usize {
    limit.saturating_add(1).clamp(1, STREAM_PIECE)
}

/// Why a capped whole-file read stopped short.
#[derive(Debug)]
pub enum BoundedReadError {
    /// The file crossed the caller's cap. The crossing piece was not
    /// appended, so nothing past the cap is retained.
    TooLarge { cap: usize },
    /// The underlying open/read failed. The concrete error is kept so a
    /// caller can still tell absence (`NotFound`) from any other failure.
    Io(io::Error),
}

impl fmt::Display for BoundedReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { cap } => write!(f, "file exceeds {cap} bytes"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for BoundedReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::TooLarge { .. } => None,
            Self::Io(e) => Some(e),
        }
    }
}

impl From<io::Error> for BoundedReadError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Read a file whole, refusing to retain more than `cap` bytes.
///
/// A file of exactly `cap` bytes is accepted; the first piece that would
/// take the total past it is refused instead of appended. An empty file
/// reads as empty at any cap, including zero.
pub fn read_capped(path: &Path, cap: usize) -> Result<Vec<u8>, BoundedReadError> {
    let mut file = File::open(path)?;
    read_capped_from(&mut file, cap)
}

/// [`read_capped`] over a reader the caller already holds, so the piece
/// loop can be exercised against readers a real file never imitates.
fn read_capped_from<R: Read>(reader: &mut R, cap: usize) -> Result<Vec<u8>, BoundedReadError> {
    let mut out: Vec<u8> = Vec::new();
    let mut buf = vec![0u8; bounded_piece(cap)];
    loop {
        // An interrupted read is retried, as the whole-file read this
        // replaces retried it, rather than surfacing as a spurious
        // unreadable file.
        let n = match reader.read(&mut buf) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(BoundedReadError::Io(e)),
        };
        if n == 0 {
            return Ok(out);
        }
        // `out.len() <= cap` is the loop invariant, so this subtraction
        // cannot underflow, and the crossing piece is refused before it is
        // copied into the buffer.
        if n > cap - out.len() {
            return Err(BoundedReadError::TooLarge { cap });
        }
        out.extend_from_slice(&buf[..n]);
    }
}

/// [`read_capped`] as text, with the same UTF-8 validity rule
/// `read_to_string` applies: invalid UTF-8 is an `InvalidData` I/O error,
/// never a lossy conversion.
pub fn read_capped_to_string(path: &Path, cap: usize) -> Result<String, BoundedReadError> {
    let bytes = read_capped(path, cap)?;
    String::from_utf8(bytes)
        .map_err(|e| BoundedReadError::Io(io::Error::new(io::ErrorKind::InvalidData, e)))
}

/// Whether the file at `path` is byte-for-byte `expected`.
///
/// Only the expected length plus one piece is ever read: a longer file is
/// refused as soon as a piece takes the read past the expected end, and a
/// shorter one as soon as the stream ends. A missing or unreadable file is
/// the caller's `Err` to classify, like any other open failure.
pub fn file_equals_bytes(path: &Path, expected: &[u8]) -> io::Result<bool> {
    let mut file = File::open(path)?;
    let mut buf = vec![0u8; bounded_piece(expected.len())];
    let mut offset = 0usize;
    loop {
        let n = fill(&mut file, &mut buf)?;
        if n == 0 {
            return Ok(offset == expected.len());
        }
        if n > expected.len() - offset {
            return Ok(false);
        }
        if buf[..n] != expected[offset..offset + n] {
            return Ok(false);
        }
        offset += n;
    }
}

/// Whether two files carry the same bytes, streamed piece by piece so
/// neither side is ever held whole. The read stops at the first differing
/// piece; an open failure on either side propagates, first file first.
pub fn files_equal(a: &Path, b: &Path) -> io::Result<bool> {
    let mut fa = File::open(a)?;
    let mut fb = File::open(b)?;
    readers_equal(&mut fa, &mut fb)
}

/// [`files_equal`] over readers the caller already holds open. Each side is
/// read in [`STREAM_PIECE`] pieces through `fill`, so a short read from an
/// interruptible source is completed rather than mistaken for a difference
/// of length.
pub fn readers_equal(a: &mut dyn Read, b: &mut dyn Read) -> io::Result<bool> {
    let mut bufa = vec![0u8; STREAM_PIECE];
    let mut bufb = vec![0u8; STREAM_PIECE];
    loop {
        let na = fill(a, &mut bufa)?;
        let nb = fill(b, &mut bufb)?;
        if na != nb {
            return Ok(false);
        }
        if na == 0 {
            return Ok(true);
        }
        if bufa[..na] != bufb[..nb] {
            return Ok(false);
        }
    }
}

/// Copy everything `reader` yields into `writer` in [`STREAM_PIECE`]
/// pieces, returning how many bytes were copied. An interrupted read is
/// retried rather than reported as the end of the stream. A writer handed
/// pieces this large flushes them as large writes instead of buffering
/// them through small ones, so neither side pays a syscall per small chunk
/// on a file that may be GiB-scale.
pub fn copy_stream<R: Read + ?Sized, W: Write + ?Sized>(
    reader: &mut R,
    writer: &mut W,
) -> io::Result<u64> {
    let mut buf = vec![0u8; STREAM_PIECE];
    let mut copied: u64 = 0;
    loop {
        let n = match reader.read(&mut buf) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if n == 0 {
            return Ok(copied);
        }
        writer.write_all(&buf[..n])?;
        copied += n as u64;
    }
}

/// Fill `buf` as far as the reader will go, returning how many bytes were
/// read (zero only at end of stream). An interrupted read is retried, as
/// `read_exact` retries it, so the count means "this much of the stream",
/// not "this much arrived in one syscall".
fn fill(r: &mut dyn Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut done = 0;
    while done < buf.len() {
        match r.read(&mut buf[done..]) {
            Ok(0) => break,
            Ok(n) => done += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn write(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    /// A patterned byte string longer than one read piece, so the piece
    /// boundaries are exercised as well as the ends.
    fn long_pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn a_file_at_exactly_the_cap_is_accepted_whole() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_bounded_path", "at_cap");
        let p = write(&dir, "f.bin", b"abcd");
        assert_eq!(read_capped(&p, 4).unwrap(), b"abcd");
        // Across pieces: exactly the cap, with the last piece short.
        let data = long_pattern(STREAM_PIECE + 16);
        let p = write(&dir, "g.bin", &data);
        assert_eq!(read_capped(&p, data.len()).unwrap(), data);
    }

    #[test]
    fn the_piece_that_crosses_the_cap_is_refused() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_bounded_path", "over_cap");
        let p = write(&dir, "f.bin", b"abcd");
        match read_capped(&p, 3) {
            Err(BoundedReadError::TooLarge { cap }) => assert_eq!(cap, 3),
            other => panic!("past the cap is refused: {other:?}"),
        }
        // One piece larger than the cap is refused whole, not truncated.
        let p = write(&dir, "g.bin", b"abcde");
        assert!(matches!(
            read_capped(&p, 4),
            Err(BoundedReadError::TooLarge { cap: 4 })
        ));
        // Crossing in a later piece, past one whole piece of file.
        let data = long_pattern(STREAM_PIECE + 16);
        let p = write(&dir, "h.bin", &data);
        assert!(matches!(
            read_capped(&p, data.len() - 1),
            Err(BoundedReadError::TooLarge { .. })
        ));
    }

    #[test]
    fn an_empty_file_is_accepted_even_at_a_zero_cap() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_bounded_path", "empty");
        let p = write(&dir, "f.bin", b"");
        assert_eq!(read_capped(&p, 0).unwrap(), Vec::<u8>::new());
        let p = write(&dir, "g.bin", b"x");
        assert!(matches!(
            read_capped(&p, 0),
            Err(BoundedReadError::TooLarge { cap: 0 })
        ));
    }

    #[test]
    fn absence_stays_an_io_error_so_callers_can_tell_it_apart() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_bounded_path", "absent");
        match read_capped(&dir.join("missing.bin"), 16) {
            Err(BoundedReadError::Io(e)) => {
                assert_eq!(e.kind(), io::ErrorKind::NotFound)
            }
            other => panic!("a missing file stays NotFound: {other:?}"),
        }
    }

    #[test]
    fn the_text_reader_refuses_over_cap_and_invalid_utf8() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_bounded_path", "text");
        let p = write(&dir, "f.txt", b"abcd");
        assert_eq!(read_capped_to_string(&p, 4).unwrap(), "abcd");
        assert!(matches!(
            read_capped_to_string(&p, 3),
            Err(BoundedReadError::TooLarge { cap: 3 })
        ));
        let p = write(&dir, "g.txt", &[0xff, 0xfe]);
        match read_capped_to_string(&p, 16) {
            Err(BoundedReadError::Io(e)) => {
                assert_eq!(e.kind(), io::ErrorKind::InvalidData)
            }
            other => panic!("invalid UTF-8 stays InvalidData: {other:?}"),
        }
    }

    #[test]
    fn file_equals_bytes_compares_without_holding_the_file() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_bounded_path", "equals_bytes");
        let data = long_pattern(STREAM_PIECE + 16);
        let p = write(&dir, "f.bin", &data);
        assert!(file_equals_bytes(&p, &data).unwrap(), "identical");
        // One byte different, in the last piece.
        let mut changed = data.clone();
        *changed.last_mut().unwrap() ^= 0xff;
        assert!(!file_equals_bytes(&p, &changed).unwrap());
        // Shorter and longer files are just not equal.
        assert!(!file_equals_bytes(&p, &data[..data.len() - 1]).unwrap());
        let mut longer = data.clone();
        longer.push(0);
        assert!(!file_equals_bytes(&p, &longer).unwrap());
        // The empty expectations.
        let empty = write(&dir, "e.bin", b"");
        assert!(file_equals_bytes(&empty, b"").unwrap());
        assert!(!file_equals_bytes(&empty, b"x").unwrap());
        assert!(!file_equals_bytes(&p, b"").unwrap());
        // Absence propagates as the open error.
        let err = file_equals_bytes(&dir.join("missing.bin"), b"").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn files_equal_streams_both_sides() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_bounded_path", "files_equal");
        let data = long_pattern(STREAM_PIECE * 2 + 7);
        let a = write(&dir, "a.bin", &data);
        let b = write(&dir, "b.bin", &data);
        assert!(files_equal(&a, &b).unwrap(), "identical, several pieces");

        let mut changed = data.clone();
        changed[STREAM_PIECE + 3] ^= 0xff;
        let c = write(&dir, "c.bin", &changed);
        assert!(
            !files_equal(&a, &c).unwrap(),
            "a difference in a later piece"
        );

        let shorter = write(&dir, "d.bin", &data[..data.len() - 1]);
        assert!(!files_equal(&a, &shorter).unwrap(), "same prefix, shorter");
        assert!(!files_equal(&shorter, &a).unwrap(), "same prefix, longer");

        let empty_a = write(&dir, "e.bin", b"");
        let empty_b = write(&dir, "f.bin", b"");
        assert!(files_equal(&empty_a, &empty_b).unwrap(), "both empty");

        let err = files_equal(&a, &dir.join("missing.bin")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn readers_equal_survives_one_byte_reads() {
        struct Dribble<'a> {
            inner: &'a [u8],
        }
        impl Read for Dribble<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.inner.is_empty() || buf.is_empty() {
                    return Ok(0);
                }
                buf[0] = self.inner[0];
                self.inner = &self.inner[1..];
                Ok(1)
            }
        }
        let data = long_pattern(100);
        let mut a = Dribble { inner: &data };
        let mut b = Cursor::new(data.clone());
        assert!(readers_equal(&mut a, &mut b).unwrap());
        let short = long_pattern(99);
        let mut a = Dribble { inner: &short };
        let mut b = Cursor::new(long_pattern(100));
        assert!(!readers_equal(&mut a, &mut b).unwrap());
    }

    #[test]
    fn an_interrupted_read_is_retried_not_reported_unreadable() {
        struct Flaky<'a> {
            inner: &'a [u8],
            interruptions_left: usize,
        }
        impl Read for Flaky<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.interruptions_left > 0 {
                    self.interruptions_left -= 1;
                    return Err(io::Error::from(io::ErrorKind::Interrupted));
                }
                if self.inner.is_empty() || buf.is_empty() {
                    return Ok(0);
                }
                let n = self.inner.len().min(buf.len());
                buf[..n].copy_from_slice(&self.inner[..n]);
                self.inner = &self.inner[n..];
                // Interrupt again between pieces, as a signal arriving
                // mid-read would.
                self.interruptions_left = 1;
                Ok(n)
            }
        }
        let data = long_pattern(100);
        let mut flaky = Flaky {
            inner: &data,
            interruptions_left: 2,
        };
        assert_eq!(
            read_capped_from(&mut flaky, data.len()).unwrap(),
            data,
            "interruptions are retried until the stream ends"
        );

        let mut flaky = Flaky {
            inner: &data,
            interruptions_left: 1,
        };
        assert!(
            matches!(
                read_capped_from(&mut flaky, data.len() - 1),
                Err(BoundedReadError::TooLarge { .. })
            ),
            "the cap still refuses the crossing piece after a retry"
        );
    }

    #[test]
    fn copy_stream_moves_large_pieces_and_retries_interruptions() {
        struct Wide<'a> {
            inner: &'a [u8],
            widest: usize,
            interruptions_left: usize,
        }
        impl Read for Wide<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.interruptions_left > 0 {
                    self.interruptions_left -= 1;
                    return Err(io::Error::from(io::ErrorKind::Interrupted));
                }
                self.widest = self.widest.max(buf.len());
                let n = self.inner.len().min(buf.len());
                buf[..n].copy_from_slice(&self.inner[..n]);
                self.inner = &self.inner[n..];
                Ok(n)
            }
        }
        let data = long_pattern(STREAM_PIECE + 16);
        let mut wide = Wide {
            inner: &data,
            widest: 0,
            interruptions_left: 1,
        };
        let mut out: Vec<u8> = Vec::new();
        assert_eq!(
            copy_stream(&mut wide, &mut out).unwrap(),
            data.len() as u64,
            "every byte is copied"
        );
        assert_eq!(out, data, "the bytes land whole and in order");
        assert_eq!(
            wide.widest, STREAM_PIECE,
            "the stream is read in whole pieces, not small chunks"
        );

        // An empty stream copies nothing, and a read failure propagates
        // instead of looking like the end of the stream.
        let mut empty = Cursor::new(Vec::<u8>::new());
        assert_eq!(copy_stream(&mut empty, &mut Vec::new()).unwrap(), 0);
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "injected read failure",
                ))
            }
        }
        let err = copy_stream(&mut Broken, &mut Vec::new()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    }
}
