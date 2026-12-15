//! The streaming HDIFF13 apply loop: header validation, section readers,
//! the RLE delta state machine, and exact end-of-slice validation.

use std::cell::RefCell;
use std::io::{self, Read, Seek, SeekFrom, Write};

use crate::MAGIC;
use crate::error::Error;
use crate::varint::{self, RleRun};

/// Section indices in wire order. The header's four
/// `(uncompressedSize, compressedSize)` pairs — and the section bodies that
/// follow the header — are always in this order: covers, RLE control, RLE
/// code, new-data literals.
pub const SECTION_COVERS: usize = 0;
pub const SECTION_RLE_CTRL: usize = 1;
pub const SECTION_RLE_CODE: usize = 2;
pub const SECTION_NEW_DATA: usize = 3;
pub const SECTION_COUNT: usize = 4;

/// The compress-type name is read byte-wise with this hard bound: a name
/// longer than 64 bytes, or input that ends before the NUL terminator, is
/// [`Error::BadCompressType`].
const MAX_COMPRESS_TYPE_BYTES: usize = 64;

/// The one fixed copy buffer, allocated (on the stack) once per apply and
/// reused for literal chunks, cover chunks, and RLE copy-code chunks. No
/// buffer is ever sized by a declared field.
const COPY_BUFFER_SIZE: usize = 64 * 1024;

/// Scratch for discarding or adding copy-code RLE bytes in bounded pieces.
const RLE_SCRATCH_SIZE: usize = 8 * 1024;

/// The parsed header fields the apply loop runs on. Section sizes are kept
/// as the declared `(uncompressed, compressed)` pairs; the raw-only gate
/// has already refused every shape where a compressed size is non-zero by
/// the time these are used.
pub struct Header {
    pub new_size: u64,
    pub old_size: u64,
    pub cover_count: u64,
    pub sections: [(u64, u64); SECTION_COUNT],
}

/// A bounded forward reader over one section of the diff slice: the slice
/// is seekable, sections are clips at their header-declared offsets, and
/// this reader serves at most the declared bytes from its base, tracking
/// its own consumption so exact-consumption is checkable at the end.
///
/// All section readers in one apply share the diff stream through a
/// `RefCell`: each `read` seeks the shared stream to this section's next
/// byte, reads once, and releases the borrow before returning, so the
/// borrows never overlap (section reads are never nested inside one
/// another).
pub struct SectionReader<'a, 'b, D: Read + Seek> {
    src: &'a RefCell<&'b mut D>,
    base: u64,
    len: u64,
    pos: u64,
}

impl<'a, 'b, D: Read + Seek> SectionReader<'a, 'b, D> {
    /// Bytes served so far from this section.
    pub fn consumed(&self) -> u64 {
        self.pos
    }

    /// The section's declared length: the most this reader will serve.
    pub fn declared_len(&self) -> u64 {
        self.len
    }
}

impl<D: Read + Seek> Read for SectionReader<'_, '_, D> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len || buf.is_empty() {
            return Ok(0);
        }
        let remaining = self.len - self.pos;
        let want = usize::try_from(remaining)
            .unwrap_or(usize::MAX)
            .min(buf.len());
        let at = self.base.checked_add(self.pos).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "section offset overflow")
        })?;
        let mut src = self.src.borrow_mut();
        src.seek(SeekFrom::Start(at))?;
        let n = src.read(&mut buf[..want])?;
        self.pos += u64::try_from(n).unwrap_or(u64::MAX);
        Ok(n)
    }
}

/// Open one section's bounded reader — the seam a future decompressor
/// plugs into.
///
/// Keyed on `(compress_type, index, compressed_size)`. This build is
/// raw-only: the returned reader is the section's raw clip unchanged, and
/// either non-raw condition is an `Unsupported*` return. `apply`'s header
/// gate refuses every non-raw shape before opening anything, so those
/// returns are unreachable on the apply path and exist to keep the seam
/// total (no panic arm) if it is ever called differently.
pub fn open_section<'a, 'b, D: Read + Seek>(
    src: &'a RefCell<&'b mut D>,
    base: u64,
    size: u64,
    index: usize,
    compress_type: &str,
    compressed_size: u64,
) -> Result<SectionReader<'a, 'b, D>, Error> {
    if compressed_size != 0 {
        return Err(Error::UnsupportedCompressedSection { index });
    }
    if !compress_type.is_empty() {
        return Err(Error::UnsupportedCompression {
            compress_type: compress_type.to_string(),
        });
    }
    Ok(SectionReader {
        src,
        base,
        len: size,
        pos: 0,
    })
}

/// `read_exact` with the crate's vocabulary: end-of-input is
/// [`Error::Truncated`], anything else is the underlying [`Error::Io`].
fn read_exact_mapped<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<(), Error> {
    reader.read_exact(buf).map_err(|err| {
        if err.kind() == io::ErrorKind::UnexpectedEof {
            Error::Truncated
        } else {
            Error::Io(err)
        }
    })
}

/// Read the 8-byte magic. A short read whose bytes so far match the magic
/// prefix is [`Error::Truncated`]; any mismatch is [`Error::BadMagic`] —
/// including a short read that already diverged, and every other format's
/// magic.
fn read_magic<D: Read>(diff: &mut D) -> Result<(), Error> {
    let mut buf = [0u8; 8];
    let mut filled = 0usize;
    while filled < buf.len() {
        match diff.read(&mut buf[filled..]) {
            Ok(0) => {
                return Err(if buf[..filled] == MAGIC[..filled] {
                    Error::Truncated
                } else {
                    Error::BadMagic
                });
            }
            Ok(n) => filled += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(Error::Io(err)),
        }
    }
    if &buf[..] == MAGIC {
        Ok(())
    } else {
        Err(Error::BadMagic)
    }
}

/// Read the compress-type cstring into a fixed buffer: at most
/// [`MAX_COMPRESS_TYPE_BYTES`] name bytes, then a NUL. Input ending first,
/// or a 65th name byte, is [`Error::BadCompressType`].
fn read_compress_type<D: Read>(
    diff: &mut D,
) -> Result<([u8; MAX_COMPRESS_TYPE_BYTES], usize), Error> {
    let mut name = [0u8; MAX_COMPRESS_TYPE_BYTES];
    let mut len = 0usize;
    loop {
        let mut byte = [0u8; 1];
        match diff.read_exact(&mut byte) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => {
                return Err(Error::BadCompressType);
            }
            Err(err) => return Err(Error::Io(err)),
        }
        if byte[0] == 0 {
            return Ok((name, len));
        }
        if len == MAX_COMPRESS_TYPE_BYTES {
            return Err(Error::BadCompressType);
        }
        name[len] = byte[0];
        len += 1;
    }
}

/// Parse and validate everything the header carries — magic, compress
/// type, sizes, section pairs, the raw-only gate, and section offsets —
/// before a single output byte is produced. Returns the header, the
/// compress-type name (lossy, already gated empty on the success path),
/// the absolute section bases, and the slice end (all absolute in `diff`).
pub fn read_header<D: Read + Seek>(
    diff: &mut D,
) -> Result<(Header, String, [u64; SECTION_COUNT], u64), Error> {
    read_magic(diff)?;
    let (name_buf, name_len) = read_compress_type(diff)?;
    let compress_type = String::from_utf8_lossy(&name_buf[..name_len]).into_owned();
    let new_size = varint::read_plain(diff)?;
    let old_size = varint::read_plain(diff)?;
    let cover_count = varint::read_plain(diff)?;
    let mut sections = [(0u64, 0u64); SECTION_COUNT];
    for pair in &mut sections {
        let uncompressed = varint::read_plain(diff)?;
        let compressed = varint::read_plain(diff)?;
        *pair = (uncompressed, compressed);
    }

    // The raw-only gate, whole-slice, before any output: a named compress
    // type refuses the slice even if every section is raw, and any
    // compressed section refuses it even when the type is empty.
    if !compress_type.is_empty() {
        return Err(Error::UnsupportedCompression { compress_type });
    }
    for (index, &(_, compressed)) in sections.iter().enumerate() {
        if compressed != 0 {
            return Err(Error::UnsupportedCompressedSection { index });
        }
    }

    // Section bases follow the header contiguously. The arithmetic is
    // checked: hostile declarations near u64::MAX refuse here, promptly,
    // rather than wrapping into a plausible layout.
    let body_start = diff.stream_position()?;
    let mut bases = [0u64; SECTION_COUNT];
    let mut cursor = body_start;
    for (index, &(uncompressed, _)) in sections.iter().enumerate() {
        bases[index] = cursor;
        cursor = cursor
            .checked_add(uncompressed)
            .ok_or(Error::SectionSizeMismatch)?;
    }
    Ok((
        Header {
            new_size,
            old_size,
            cover_count,
            sections,
        },
        compress_type,
        bases,
        cursor,
    ))
}

/// One in-flight RLE run. `Fill` adds one byte value at every position
/// (0 and 255 are the common cases and cost no code-stream bytes);
/// `Copy` adds the code stream's own bytes.
#[derive(Clone, Copy)]
enum PendingRun {
    None,
    Fill { value: u8, remaining: u64 },
    Copy { remaining: u64 },
}

/// The streaming RLE delta decoder. Runs are loaded lazily from the
/// control section as output positions demand them; literal positions
/// drive it with [`skip`](RleDecoder::skip) (deltas computed and
/// discarded — the run structure still has to be walked), cover positions
/// with [`add`](RleDecoder::add) (deltas added into the old bytes in
/// place, wrapping).
pub struct RleDecoder<'a, 'b, D: Read + Seek> {
    ctrl: SectionReader<'a, 'b, D>,
    code: SectionReader<'a, 'b, D>,
    pending: PendingRun,
    scratch: [u8; RLE_SCRATCH_SIZE],
}

impl<'a, 'b, D: Read + Seek> RleDecoder<'a, 'b, D> {
    /// Start a decoder over the RLE control and code section readers.
    pub fn new(ctrl: SectionReader<'a, 'b, D>, code: SectionReader<'a, 'b, D>) -> Self {
        RleDecoder {
            ctrl,
            code,
            pending: PendingRun::None,
            scratch: [0u8; RLE_SCRATCH_SIZE],
        }
    }

    /// Load the next run header. A fill-byte run reads its fill byte from
    /// the code stream now; control-stream exhaustion surfaces as
    /// [`Error::Truncated`] from the varint reader.
    fn load_next_run(&mut self) -> Result<(), Error> {
        match varint::read_rle_run(&mut self.ctrl)? {
            RleRun::FillZero(length) => {
                self.pending = PendingRun::Fill {
                    value: 0,
                    remaining: length,
                };
            }
            RleRun::Fill255(length) => {
                self.pending = PendingRun::Fill {
                    value: 0xff,
                    remaining: length,
                };
            }
            RleRun::FillByte(length) => {
                let mut byte = [0u8; 1];
                read_exact_mapped(&mut self.code, &mut byte)?;
                self.pending = PendingRun::Fill {
                    value: byte[0],
                    remaining: length,
                };
            }
            RleRun::CopyCode(length) => {
                self.pending = PendingRun::Copy { remaining: length };
            }
        }
        Ok(())
    }

    /// Consume `count` output positions' worth of deltas, discarding them
    /// (literal positions). Runs are fast-forwarded arithmetically — a
    /// fill run never iterates per position — while copy-code bytes are
    /// still read (and discarded) in bounded pieces, so a code section
    /// that ends early refuses.
    pub fn skip(&mut self, count: u64) -> Result<(), Error> {
        let mut left = count;
        while left > 0 {
            match self.pending {
                PendingRun::None => self.load_next_run()?,
                PendingRun::Fill { value, remaining } => {
                    let take = remaining.min(left);
                    left -= take;
                    self.pending = if take == remaining {
                        PendingRun::None
                    } else {
                        PendingRun::Fill {
                            value,
                            remaining: remaining - take,
                        }
                    };
                }
                PendingRun::Copy { remaining } => {
                    let step = remaining
                        .min(left)
                        .min(u64::try_from(self.scratch.len()).unwrap_or(u64::MAX));
                    let step_usize = usize::try_from(step).unwrap_or(0);
                    read_exact_mapped(&mut self.code, &mut self.scratch[..step_usize])?;
                    left -= step;
                    self.pending = if step == remaining {
                        PendingRun::None
                    } else {
                        PendingRun::Copy {
                            remaining: remaining - step,
                        }
                    };
                }
            }
        }
        Ok(())
    }

    /// Add the next `buf.len()` delta bytes into `buf` in place (cover
    /// positions), wrapping per byte.
    pub fn add(&mut self, buf: &mut [u8]) -> Result<(), Error> {
        let mut filled = 0usize;
        while filled < buf.len() {
            match self.pending {
                PendingRun::None => self.load_next_run()?,
                PendingRun::Fill { value, remaining } => {
                    let avail = u64::try_from(buf.len() - filled).unwrap_or(u64::MAX);
                    let take_u64 = remaining.min(avail);
                    let take = usize::try_from(take_u64).unwrap_or(buf.len());
                    if value != 0 {
                        for byte in &mut buf[filled..filled + take] {
                            *byte = byte.wrapping_add(value);
                        }
                    }
                    filled += take;
                    self.pending = if take_u64 == remaining {
                        PendingRun::None
                    } else {
                        PendingRun::Fill {
                            value,
                            remaining: remaining - take_u64,
                        }
                    };
                }
                PendingRun::Copy { remaining } => {
                    let avail = u64::try_from(buf.len() - filled).unwrap_or(u64::MAX);
                    let step = remaining
                        .min(avail)
                        .min(u64::try_from(self.scratch.len()).unwrap_or(u64::MAX));
                    let step_usize = usize::try_from(step).unwrap_or(0);
                    read_exact_mapped(&mut self.code, &mut self.scratch[..step_usize])?;
                    for (dst, src) in buf[filled..filled + step_usize]
                        .iter_mut()
                        .zip(self.scratch[..step_usize].iter())
                    {
                        *dst = dst.wrapping_add(*src);
                    }
                    filled += step_usize;
                    self.pending = if step == remaining {
                        PendingRun::None
                    } else {
                        PendingRun::Copy {
                            remaining: remaining - step,
                        }
                    };
                }
            }
        }
        Ok(())
    }

    /// Whether the delta stream is exactly spent: no run in flight and
    /// both sections consumed to their declared sizes. Checked once the
    /// declared new size has been produced; a run that overclaims the
    /// remaining output leaves `remaining > 0` and fails here.
    pub fn is_exhausted(&self) -> bool {
        matches!(self.pending, PendingRun::None)
            && self.ctrl.consumed() == self.ctrl.declared_len()
            && self.code.consumed() == self.code.declared_len()
    }
}

/// Copy `count` literal bytes from the new-data section to the writer,
/// driving the RLE decoder past their positions (their deltas are
/// consumed and discarded).
fn copy_literals<D: Read + Seek, W: Write>(
    literals: &mut SectionReader<'_, '_, D>,
    rle: &mut RleDecoder<'_, '_, D>,
    count: u64,
    new: &mut W,
    buf: &mut [u8],
) -> Result<(), Error> {
    let mut left = count;
    while left > 0 {
        let chunk_u64 = left.min(u64::try_from(buf.len()).unwrap_or(u64::MAX));
        let chunk = usize::try_from(chunk_u64).unwrap_or(buf.len());
        read_exact_mapped(literals, &mut buf[..chunk])?;
        new.write_all(&buf[..chunk])?;
        rle.skip(chunk_u64)?;
        left -= chunk_u64;
    }
    Ok(())
}

/// Emit one cover: seek the old stream to `old_pos`, read `cover_len`
/// bytes in bounded pieces, add each piece's RLE deltas in place, and
/// write it out.
fn add_cover<R: Read + Seek, D: Read + Seek, W: Write>(
    old: &mut R,
    old_pos: u64,
    cover_len: u64,
    rle: &mut RleDecoder<'_, '_, D>,
    new: &mut W,
    buf: &mut [u8],
) -> Result<(), Error> {
    old.seek(SeekFrom::Start(old_pos))?;
    let mut left = cover_len;
    while left > 0 {
        let chunk_u64 = left.min(u64::try_from(buf.len()).unwrap_or(u64::MAX));
        let chunk = usize::try_from(chunk_u64).unwrap_or(buf.len());
        read_exact_mapped(old, &mut buf[..chunk])?;
        rle.add(&mut buf[..chunk])?;
        new.write_all(&buf[..chunk])?;
        left -= chunk_u64;
    }
    Ok(())
}

/// Apply one HDIFF13 slice from `diff` to the `old` stream, writing the
/// new data to `new`, and return the number of bytes produced (the
/// header's declared new size, on success).
///
/// `old` must be seekable and positioned anywhere (it is seeked per
/// cover) and exactly the header's declared old size long. `diff` must be
/// seekable and positioned at the slice's first byte; it is read through
/// bounded section clips, and the caller frames the slice inside it (for
/// example a bounded reader over one bundle slice), so bytes past the
/// slice's exact end are that framing's business — while bytes *inside*
/// the handed-over reader past the declared end refuse as
/// [`Error::TrailingBytes`]. `new` is written sequentially; on refusal,
/// bytes already written stay written and the caller discards the target.
///
/// The wire order per cover is signed old-position delta (tagBit 1),
/// literal `copyLength`, then `coverLength`, with the delta taken against
/// the previous cover's `oldPos + coverLength`. Literal segments are
/// written verbatim; cover segments are the old bytes plus the RLE delta
/// stream (wrapping `u8` addition), which spans every output position —
/// literals consume and discard their deltas. Raw sections only: a named
/// compress type or any non-zero compressed size refuses the whole slice
/// before the first output byte (see the crate header).
///
/// ```
/// use std::io::Cursor;
///
/// // The smallest literal-only slice: empty old, no covers, new = "hi".
/// // Header: magic, empty compress type, newSize=2, oldSize=0, covers=0,
/// // sections (0,0) (1,0) (0,0) (2,0); then one RLE ctrl byte (fill-0 run
/// // of length 2) and the two literal bytes.
/// let diff: &[u8] = &[
///     0x48, 0x44, 0x49, 0x46, 0x46, 0x31, 0x33, 0x26, 0x00, // HDIFF13& + ""
///     0x02, 0x00, 0x00, // newSize=2, oldSize=0, coverCount=0
///     0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x02, 0x00, // section pairs
///     0x01, b'h', b'i', // RLE ctrl (fill-0 x2), literals
/// ];
/// let mut old = Cursor::new(Vec::new());
/// let mut new: Vec<u8> = Vec::new();
/// let produced = girpr_hdiffpatch::apply(&mut old, &mut Cursor::new(diff), &mut new);
/// assert_eq!(produced.ok(), Some(2));
/// assert_eq!(new, b"hi".to_vec());
/// ```
pub fn apply<R: Read + Seek, D: Read + Seek, W: Write>(
    old: &mut R,
    diff: &mut D,
    new: &mut W,
) -> Result<u64, Error> {
    // `diff` is positioned at the slice's first byte by the caller; every
    // offset below is absolute in `diff`, so a bounded clip over a larger
    // file works as long as its seek origin is the slice start.
    let (header, compress_type, bases, slice_end) = read_header(diff)?;

    // The header declares the old size; upstream refuses a stream whose
    // actual length disagrees, and so does this crate — before output,
    // which also refuses a huge declared old size promptly.
    let actual_old_size = old.seek(SeekFrom::End(0))?;
    if actual_old_size != header.old_size {
        return Err(Error::OldSizeMismatch {
            declared: header.old_size,
            actual: actual_old_size,
        });
    }

    // All four section readers share the one diff stream (see
    // SectionReader). The header gate already refused every non-raw shape,
    // so the factory's Unsupported arms are unreachable here.
    let shared = RefCell::new(&mut *diff);
    let mut covers = open_section(
        &shared,
        bases[SECTION_COVERS],
        header.sections[SECTION_COVERS].0,
        SECTION_COVERS,
        &compress_type,
        header.sections[SECTION_COVERS].1,
    )?;
    let rle_ctrl = open_section(
        &shared,
        bases[SECTION_RLE_CTRL],
        header.sections[SECTION_RLE_CTRL].0,
        SECTION_RLE_CTRL,
        &compress_type,
        header.sections[SECTION_RLE_CTRL].1,
    )?;
    let rle_code = open_section(
        &shared,
        bases[SECTION_RLE_CODE],
        header.sections[SECTION_RLE_CODE].0,
        SECTION_RLE_CODE,
        &compress_type,
        header.sections[SECTION_RLE_CODE].1,
    )?;
    let mut literals = open_section(
        &shared,
        bases[SECTION_NEW_DATA],
        header.sections[SECTION_NEW_DATA].0,
        SECTION_NEW_DATA,
        &compress_type,
        header.sections[SECTION_NEW_DATA].1,
    )?;

    let mut rle = RleDecoder::new(rle_ctrl, rle_code);
    let mut buf = [0u8; COPY_BUFFER_SIZE];

    // `out_pos <= new_size` and `old_pos_back <= old_size` are maintained
    // by the per-cover checks below; every subtraction is thereby safe.
    let mut out_pos: u64 = 0;
    let mut old_pos_back: u64 = 0;
    for _ in 0..header.cover_count {
        let delta = varint::read_signed(&mut covers)?;
        let copy_length = varint::read_plain(&mut covers)?;
        let cover_length = varint::read_plain(&mut covers)?;

        let candidate = i128::from(old_pos_back) + delta;
        if candidate < 0 || candidate > i128::from(header.old_size) {
            return Err(Error::CoverOutOfBounds);
        }
        let old_pos = u64::try_from(candidate).map_err(|_| Error::CoverOutOfBounds)?;
        if cover_length > header.old_size - old_pos {
            return Err(Error::CoverOutOfBounds);
        }
        let remaining = header.new_size - out_pos;
        if copy_length > remaining || cover_length > remaining - copy_length {
            return Err(Error::OutputOverrun);
        }

        copy_literals(&mut literals, &mut rle, copy_length, new, &mut buf)?;
        out_pos += copy_length;
        add_cover(old, old_pos, cover_length, &mut rle, new, &mut buf)?;
        out_pos += cover_length;
        old_pos_back = old_pos
            .checked_add(cover_length)
            .ok_or(Error::CoverOutOfBounds)?;
    }

    let tail = header.new_size - out_pos;
    copy_literals(&mut literals, &mut rle, tail, new, &mut buf)?;

    // Exact end, all of it: covers read (a leftover byte is a mismatch),
    // literals consumed to the byte, the RLE stream spent with no run in
    // flight, and nothing at all after the slice's declared end inside
    // the handed-over reader.
    if covers.consumed() != covers.declared_len() {
        return Err(Error::SectionSizeMismatch);
    }
    if literals.consumed() != literals.declared_len() {
        return Err(Error::SectionSizeMismatch);
    }
    if !rle.is_exhausted() {
        return Err(Error::SectionSizeMismatch);
    }
    {
        let mut shared = shared.borrow_mut();
        shared.seek(SeekFrom::Start(slice_end))?;
        let mut extra = [0u8; 1];
        loop {
            match shared.read(&mut extra) {
                Ok(0) => break,
                Ok(_) => return Err(Error::TrailingBytes),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(Error::Io(err)),
            }
        }
    }

    Ok(header.new_size)
}
