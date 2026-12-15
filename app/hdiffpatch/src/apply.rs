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

/// Per-section sliding-cache window size, allocated once per section
/// reader (never sized by a declared length). This is upstream's
/// `hpatch_kStreamCacheSize` default: its four monotonic section cursors
/// each carry a fixed window refilled in chunks, so the shared diff
/// stream is sought once per window-full instead of once per read —
/// per byte, for varints, in the seek-per-read shape this replaces.
const SECTION_CACHE_SIZE: usize = 4096;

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
/// Each reader carries its own fixed sliding cache window over the shared
/// diff stream — upstream's `TStreamCacheClip` arrangement for its four
/// monotonic section cursors. The window is refilled in one chunk
/// whenever the caller wants bytes past its end (any unconsumed remainder
/// slides to the front first), and a read at least one window long with
/// an empty window bypasses the window straight into the caller's
/// buffer. The shared stream is therefore sought only on a refill or a
/// bypass, not per read.
///
/// All section readers in one apply share the diff stream through a
/// `RefCell`: the borrow is held only for a refill/bypass fetch and
/// released before `read` returns, so the borrows never overlap (section
/// reads are never nested inside one another). `pos` counts bytes
/// served; `fetched` counts bytes pulled from the stream into the window
/// or bypassed past it; the unconsumed window bytes are
/// `cache[cache_begin..cache_end]` (`fetched - pos` of them). Both
/// counters stay within `len`.
pub struct SectionReader<'a, 'b, D: Read + Seek> {
    src: &'a RefCell<&'b mut D>,
    base: u64,
    len: u64,
    pos: u64,
    fetched: u64,
    cache: Box<[u8; SECTION_CACHE_SIZE]>,
    cache_begin: usize,
    cache_end: usize,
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

    /// Refill the window from the shared stream: slide any unconsumed
    /// remainder to the front, then fetch up to the freed space (capped
    /// at the section's unfetched remainder, so a fetch never crosses
    /// into the next section) starting at `base + fetched`. Bytes
    /// fetched before an error stay fetched — the counters below commit
    /// whatever landed, so a retry serves them instead of losing them.
    fn refill(&mut self) -> io::Result<()> {
        let cached = self.cache_end - self.cache_begin;
        if self.cache_begin > 0 {
            self.cache.copy_within(self.cache_begin..self.cache_end, 0);
            self.cache_begin = 0;
            self.cache_end = cached;
        }
        if self.fetched >= self.len {
            return Ok(());
        }
        let space = self.cache.len() - self.cache_end;
        if space == 0 {
            return Ok(());
        }
        let fetch = usize::try_from(
            (self.len - self.fetched).min(u64::try_from(space).unwrap_or(u64::MAX)),
        )
        .unwrap_or(usize::MAX)
        .min(space);
        let at = self.base.checked_add(self.fetched).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "section offset overflow")
        })?;
        let mut src = self.src.borrow_mut();
        src.seek(SeekFrom::Start(at))?;
        let mut filled = 0usize;
        let mut outcome = Ok(());
        loop {
            match src.read(&mut self.cache[self.cache_end + filled..self.cache_end + fetch]) {
                Ok(0) => break,
                Ok(n) => {
                    filled += n;
                    if filled >= fetch {
                        break;
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => {
                    outcome = Err(err);
                    break;
                }
            }
        }
        drop(src);
        self.fetched += u64::try_from(filled).unwrap_or(u64::MAX);
        self.cache_end += filled;
        outcome
    }

    /// Serve one large read straight from the shared stream into the
    /// caller's buffer, past the window. Precondition (the caller's
    /// check): the window is empty, so `fetched == pos`, and `buf` is
    /// already capped at the section remainder — the single underlying
    /// read therefore cannot cross the section end, and both counters
    /// advance by the same `n`.
    fn read_bypass(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let at = self.base.checked_add(self.fetched).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "section offset overflow")
        })?;
        let mut src = self.src.borrow_mut();
        src.seek(SeekFrom::Start(at))?;
        let n = src.read(buf)?;
        self.fetched += u64::try_from(n).unwrap_or(u64::MAX);
        self.pos += u64::try_from(n).unwrap_or(u64::MAX);
        Ok(n)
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
        let cached = self.cache_end - self.cache_begin;
        if cached == 0 {
            if want >= SECTION_CACHE_SIZE {
                return self.read_bypass(&mut buf[..want]);
            }
            self.refill()?;
        } else if want > cached && want <= SECTION_CACHE_SIZE && self.fetched < self.len {
            // One top-up fetch (sliding the remainder forward) so this
            // read can serve its whole want from the window; a larger
            // want simply takes what is cached now and refills (or
            // bypasses) on the caller's next read.
            self.refill()?;
        }
        let cached = self.cache_end - self.cache_begin;
        let n = want.min(cached);
        buf[..n].copy_from_slice(&self.cache[self.cache_begin..self.cache_begin + n]);
        self.cache_begin += n;
        if self.cache_begin == self.cache_end {
            self.cache_begin = 0;
            self.cache_end = 0;
        }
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
        fetched: 0,
        cache: Box::new([0u8; SECTION_CACHE_SIZE]),
        cache_begin: 0,
        cache_end: 0,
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use std::cell::Cell;
    use std::io::Cursor;
    use std::rc::Rc;

    /// A cursor that counts `SeekFrom::Start` seeks and reads, so a test
    /// can pin the sliding windows' fetch economy (the whole point of the
    /// windows is that the shared stream is sought per window-full, not
    /// per read).
    struct CountingCursor {
        inner: Cursor<Vec<u8>>,
        seeks: Rc<Cell<usize>>,
        reads: Rc<Cell<usize>>,
    }

    impl CountingCursor {
        fn new(data: Vec<u8>) -> (Self, Rc<Cell<usize>>, Rc<Cell<usize>>) {
            let seeks = Rc::new(Cell::new(0));
            let reads = Rc::new(Cell::new(0));
            (
                CountingCursor {
                    inner: Cursor::new(data),
                    seeks: Rc::clone(&seeks),
                    reads: Rc::clone(&reads),
                },
                seeks,
                reads,
            )
        }
    }

    impl Read for CountingCursor {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.reads.set(self.reads.get() + 1);
            self.inner.read(buf)
        }
    }

    impl Seek for CountingCursor {
        fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
            if matches!(from, SeekFrom::Start(_)) {
                self.seeks.set(self.seeks.get() + 1);
            }
            self.inner.seek(from)
        }
    }

    /// Two sections read strictly alternately, one byte at a time (the
    /// varint shape): each must serve its own bytes across several window
    /// refills, and the shared stream must be sought per window-full —
    /// a handful of seeks for 18,000 one-byte reads, not one per read.
    #[test]
    fn interleaved_one_byte_reads_refill_per_window_not_per_byte() {
        let payload_a: Vec<u8> = (0..9_000u32).map(|i| (i % 251) as u8).collect();
        let payload_b: Vec<u8> = (0..9_000u32).map(|i| ((i * 7) % 251) as u8).collect();
        let mut data = vec![0xEEu8; 3];
        data.extend_from_slice(&payload_a);
        data.extend_from_slice(&payload_b);

        let (mut counting, seeks, reads) = CountingCursor::new(data);
        let shared = RefCell::new(&mut counting);
        let mut a = open_section(&shared, 3, payload_a.len() as u64, 0, "", 0).unwrap();
        let mut b = open_section(
            &shared,
            3 + payload_a.len() as u64,
            payload_b.len() as u64,
            1,
            "",
            0,
        )
        .unwrap();

        let mut got_a = Vec::new();
        let mut got_b = Vec::new();
        for _ in 0..payload_a.len() {
            let mut byte = [0u8; 1];
            a.read_exact(&mut byte).unwrap();
            got_a.push(byte[0]);
            b.read_exact(&mut byte).unwrap();
            got_b.push(byte[0]);
        }
        assert_eq!(got_a, payload_a);
        assert_eq!(got_b, payload_b);
        assert_eq!(a.consumed(), payload_a.len() as u64);
        assert_eq!(b.consumed(), payload_b.len() as u64);
        // Three window-fulls per section at the current window size; the
        // bound stays loose so a window resize cannot make it brittle.
        let windows = payload_a.len() / SECTION_CACHE_SIZE + 2;
        assert!(
            seeks.get() <= 2 * windows,
            "expected per-window seeks, got {} for {} one-byte reads",
            seeks.get(),
            2 * payload_a.len()
        );
        assert!(
            reads.get() <= 2 * windows,
            "expected per-window reads, got {}",
            reads.get()
        );
    }

    /// Mixed read sizes over one section — single bytes, sub-window,
    /// exactly-window and multi-window reads — must reproduce the section
    /// bytes exactly across every refill, slide and bypass boundary.
    #[test]
    fn mixed_read_sizes_match_the_section_bytes_across_refills() {
        let payload: Vec<u8> = (0..20_000u32).map(|i| ((i * 31 + 7) % 256) as u8).collect();
        let (mut counting, seeks, _reads) = CountingCursor::new(payload.clone());
        let shared = RefCell::new(&mut counting);
        let mut reader = open_section(&shared, 0, payload.len() as u64, 3, "", 0).unwrap();

        let sizes = [1usize, 3, 4095, 4096, 17, 8192, 100, 2];
        let mut got = Vec::new();
        let mut step = 0usize;
        while got.len() < payload.len() {
            let size = sizes[step % sizes.len()].min(payload.len() - got.len());
            step += 1;
            let mut buf = vec![0u8; size];
            reader.read_exact(&mut buf).unwrap();
            got.extend_from_slice(&buf);
        }
        assert_eq!(got, payload);
        assert_eq!(reader.consumed(), payload.len() as u64);
        let mut extra = [0u8; 1];
        assert_eq!(reader.read(&mut extra).unwrap(), 0);
        assert!(
            seeks.get() <= 32,
            "mixed reads sought {} times for {} bytes",
            seeks.get(),
            payload.len()
        );
    }

    /// A window-or-larger read with an empty window bypasses the cache:
    /// one seek and one underlying read serve it whole, and the next
    /// byte read refills normally.
    #[test]
    fn a_large_read_bypasses_the_window() {
        let payload: Vec<u8> = (0..10_000u32).map(|i| (i % 253) as u8).collect();
        let (mut counting, seeks, reads) = CountingCursor::new(payload.clone());
        let shared = RefCell::new(&mut counting);
        let mut reader = open_section(&shared, 0, payload.len() as u64, 3, "", 0).unwrap();

        let mut buf = vec![0u8; payload.len()];
        let n = reader.read(&mut buf).unwrap();
        assert_eq!(n, payload.len());
        assert_eq!(buf, payload);
        assert_eq!(seeks.get(), 1);
        assert_eq!(reads.get(), 1);
        assert_eq!(reader.consumed(), payload.len() as u64);
    }

    /// A declared length shorter than the stream behind it caps the
    /// reader (the next section's bytes never leak in), and a stream
    /// shorter than the declared length serves what it holds, then EOF.
    #[test]
    fn the_declared_len_caps_reads_and_a_short_stream_reads_as_eof() {
        let data: Vec<u8> = (0..10u32).map(|i| i as u8).collect();

        let (mut counting, _seeks, _reads) = CountingCursor::new(data.clone());
        let shared = RefCell::new(&mut counting);
        let mut capped = open_section(&shared, 0, 5, 0, "", 0).unwrap();
        let mut got = Vec::new();
        let mut byte = [0u8; 1];
        while capped.read(&mut byte).unwrap() == 1 {
            got.push(byte[0]);
        }
        assert_eq!(got, data[..5]);
        assert_eq!(capped.consumed(), 5);

        let (mut counting, _seeks, _reads) = CountingCursor::new(data.clone());
        let shared = RefCell::new(&mut counting);
        let mut short = open_section(&shared, 0, 100, 0, "", 0).unwrap();
        let mut got = Vec::new();
        while short.read(&mut byte).unwrap() == 1 {
            got.push(byte[0]);
        }
        assert_eq!(got, data);
        assert_eq!(short.consumed(), data.len() as u64);
    }
}
