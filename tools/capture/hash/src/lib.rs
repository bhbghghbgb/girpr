//! Digests and the gzip decision — the logic-free mechanics owned by `gircap`.
//!
//! This crate owns the one-pass/one-shot digests, the hex spelling, the gzip
//! rule and the bounded gzip/zstd decode helpers. It holds no program policy — no exit
//! codes, no version pairs, no artifact writing — and depends on no program
//! crate (only the shared logic-free leaf `girpr-digest` and, in tests,
//! `girpr-tempdir`), and invokes no binary. `gircap` depends on it
//! directly so an edit to `emit`/`blobs`/`manifest` leaves this crate (and its
//! native `zstd` tree) cached.
//!
//! Cross-cutting, and early: the manifest path hashes archives, the blob path
//! hashes chunk bodies, assembly MD5s a rebuilt file, and the index writer
//! digests everything it writes. Four call sites, one rule each ("MD5 what the
//! manifest says, SHA-256 so a reader can verify with a stock tool"), so the
//! helpers live here rather than being re-derived four times.
//!
//! ## Why two algorithms
//!
//! MD5 is what the manifest and the CDN both speak — matching them is the whole
//! point. SHA-256 is what `verify/checksums.json` carries, because a reader
//! checking a bundle should not need a tool that treats MD5 as a digest rather
//! than as a checksum. The bundle carries both and uses each for what it is for.
//!
//! ## The gzip rule
//!
//! A document is gzipped only when its **uncompressed** body exceeds
//! `--gzip-threshold`. The decision is recorded, never inferred from a filename,
//! so a reader never has to guess — and the *decompressed* digest is what
//! `checksums.json` carries for a gzipped file, because `flate2` output is not
//! byte-stable across zlib versions and artifact identity must not depend on
//! which zlib happened to build it.

use std::io::Write as _;
use std::path::{Path, PathBuf};

/// Hex MD5 of `bytes`, lowercase.
pub fn md5_hex(bytes: &[u8]) -> String {
    girpr_digest::md5_hex(bytes)
}

/// Hex SHA-256 of `bytes`, lowercase.
pub fn sha256_hex(bytes: &[u8]) -> String {
    girpr_digest::sha256_hex(bytes)
}

/// What one pass over some bytes says about them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Digests {
    /// How many bytes were fed in.
    pub bytes: u64,
    /// Lowercase hex MD5.
    pub md5: String,
    /// Lowercase hex SHA-256.
    pub sha256: String,
}

/// Both digests, from one pass over the bytes.
///
/// MD5 is the manifest and CDN language; SHA-256 is what `checksums.json`
/// publishes. Nearly every buffer in this crate needs **both**, and the one-shot
/// [`md5_hex`] / [`sha256_hex`] pair turns that into two passes over the same
/// bytes — which for the raw blob path is ~27 MB of chunk bodies read twice per
/// capture, and for a manifest archive another 9 MB.
///
/// It implements [`std::io::Write`] so [`std::io::copy`] drives it: there is no
/// hand-rolled buffer here to get the block boundaries wrong, and it works
/// identically whether the bytes arrive from a file, a gzip decoder or a zstd
/// decoder.
///
/// **One type, because one pass over a buffer is a property of the buffer, not
/// of the caller.** Every consumer here needs MD5 *and* SHA-256 over the same
/// bytes, so the one-shot and the streaming forms have to agree — and a type that
/// both are derived from is what makes that structural rather than a convention.
///
/// Not [`Debug`]: a partial dump of a half-fed hash state is worse than none.
/// [`Digests`] is the thing to print.
///
/// The absorbing mechanics come from the shared `girpr-digest` sink, which runs
/// MD5 and SHA-256 over one pass and counts the bytes. Everything that is a
/// *policy* — which algorithms, when a retry restarts, and the lowercase hex
/// published in [`Digests`] — stays in this crate.
pub struct DualDigest {
    sink: girpr_digest::Sink,
}

impl DualDigest {
    /// An empty pair, ready to be fed.
    pub fn new() -> Self {
        DualDigest {
            sink: girpr_digest::Sink::new(girpr_digest::Algorithms::MD5_SHA256),
        }
    }

    /// How many bytes have gone in so far.
    pub fn len(&self) -> u64 {
        self.sink.bytes()
    }

    /// Whether nothing has gone in yet.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Discard everything fed so far and start a fresh pair.
    ///
    /// The digest half of a retry: [`HashingFile::restart`] still truncates and
    /// rewinds the file itself, since the shared sink owns no file or timing
    /// policy.
    pub fn reset(&mut self) {
        self.sink.reset();
    }

    /// Finish, and take the digests.
    pub fn finish(self) -> Digests {
        let raw = self.sink.finish();
        Digests {
            bytes: raw.bytes,
            md5: raw.md5.map(|d| hex_bytes(&d)).unwrap_or_default(),
            sha256: raw.sha256.map(|d| hex_bytes(&d)).unwrap_or_default(),
        }
    }
}

impl Default for DualDigest {
    fn default() -> Self {
        Self::new()
    }
}

impl std::io::Write for DualDigest {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.sink.update(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Both digests of a buffer already in memory, in one pass.
///
/// The convenience for the common case; [`DualDigest`] is for bytes that are
/// still arriving.
pub fn md5_sha256(bytes: &[u8]) -> Digests {
    let mut d = DualDigest::new();
    // Writing to an in-memory writer of ours cannot fail.
    let _ = d.write_all(bytes);
    d.finish()
}

/// A file that digests every byte written to it, on the way past.
///
/// A chunk blob is 3 689 476 B at its largest, so holding one in a `Vec<u8>`
/// before writing it means up to ~30 MB of bodies resident at `--jobs 8`. This
/// writes as it reads and hashes what passes through: the digests are the same
/// numbers over the same bytes, and no caller ever holds the body — peak memory
/// is one network chunk.
///
/// **Writes the file before it hashes the buffer.** A partial `write` returns
/// `Err` and then hashes nothing, so the digest never counts bytes that did not
/// land. Order only matters because [`Self::restart`] is the other way to lose
/// them.
pub struct HashingFile {
    path: PathBuf,
    file: std::fs::File,
    digests: DualDigest,
}

impl HashingFile {
    /// Create or truncate `path` and start hashing into it.
    pub fn create(path: impl Into<PathBuf>) -> std::io::Result<Self> {
        let path = path.into();
        let file = std::fs::File::create(&path)?;
        Ok(HashingFile {
            path,
            file,
            digests: DualDigest::new(),
        })
    }

    /// The file being written, for the `rename` that follows.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Throw away everything written so far and start again from empty.
    ///
    /// **Every retry must call this, and the reason is not tidy.** A failed
    /// attempt has already written part of its body into the file. Without a
    /// restart the next attempt's bytes land *after* those, and the digests then
    /// cover the concatenation of two responses — a value that looks plausible,
    /// differs from either body, and would be recorded as the blob's md5.
    ///
    /// Three things guard it, because none of them would otherwise notice:
    /// `chunks/index.json`'s A6 checks would catch the md5, but only *after* the
    /// bundle is written, and only if the bytes differ from the manifest's; and
    /// `the_digests_of_a_retried_blob_cover_only_the_body_that_landed` is the
    /// test that fails at the point of the bug.
    pub fn restart(&mut self) -> std::io::Result<()> {
        self.file.set_len(0)?;
        use std::io::Seek as _;
        self.file.rewind()?;
        // The file reset stays here; only the digest state is shared machinery.
        self.digests.reset();
        Ok(())
    }

    /// Flush and take the digests of everything written.
    ///
    /// Consumes the handle because the digests cannot be read out of a
    /// [`DualDigest`] without ending it. The path survives on `self.path`, so the
    /// caller can reopen the file for the decode that follows.
    pub fn finish(mut self) -> std::io::Result<Digests> {
        std::io::Write::flush(&mut self.file)?;
        Ok(self.digests.finish())
    }
}

impl std::io::Write for HashingFile {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.file.write_all(buf)?;
        // Cannot fail, and not `?`'d: the digests are in memory by construction.
        let _ = self.digests.write_all(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

// The narrow seam the fetcher streams through: this crate keeps the file, the
// path and the digests; the HTTP fetcher only writes bytes and restarts on
// retry. The restart method lives on the shared leaf trait — `BodyFile` is the
// `RestartableWrite + Send` view a fetcher holds — so the byte path and the
// retry-discard rule are unchanged.
impl girpr_digest::RestartableWrite for HashingFile {
    fn restart(&mut self) -> std::io::Result<()> {
        HashingFile::restart(self)
    }
}

/// Lowercase hex, two characters per byte.
///
/// A thin shim over the shared digest mechanics so call sites keep one name for
/// "spell these bytes as hex"; the leaf crate does the table-driven,
/// single-allocation work. The hand-rolled versions this replaced called
/// `format!` once per byte.
pub fn hex_bytes(bytes: &[u8]) -> String {
    girpr_digest::encode_hex(bytes)
}

/// Uppercase hex, two characters per byte — the form percent-encoding requires.
pub fn hex_bytes_upper(bytes: &[u8]) -> String {
    girpr_digest::encode_hex_upper(bytes)
}

/// How a stored document is encoded on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Encoding {
    /// Plain bytes. The filename carries no extension.
    Identity,
    /// gzip. The filename ends `.gz`; the digest in `checksums.json` is of the
    /// **decompressed** body.
    Gzip,
}

impl Encoding {
    /// The wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Encoding::Identity => "identity",
            Encoding::Gzip => "gzip",
        }
    }
}

impl std::fmt::Display for Encoding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Whether a body of `len` bytes should be gzipped.
///
/// Strictly greater: a body exactly at the threshold is not compressed, so
/// `--gzip-threshold N` has a readable meaning — "compress anything *larger*
/// than N" — rather than an off-by-one one a reader has to know about.
pub fn should_gzip(len: usize, threshold: u64) -> bool {
    len as u64 > threshold
}

/// gzip a body, in memory. **Test-only: this is the reference, not the path.**
///
/// Production writes through `gircap::emit::write_json_gz`, which streams
/// through the encoder and never holds the whole body. This function is
/// test-only — and that is the point. The signature is
/// `&[u8] -> Vec<u8>`, which is precisely the shape that invites someone to go
/// back to serialising a 27 MB manifest decode into a `String` and compressing it
/// in one shot. The `test-support` feature (or this crate's own `cfg(test)`)
/// turns "please don't" into "you can't" for shipped builds, and this stays
/// available because the gate that proves streaming is byte-equal needs something
/// to compare against.
///
/// The level is the flate2 default and is **not** a promise: nothing in the
/// bundle depends on the compressed bytes being reproducible, which is exactly
/// why the decompressed digest is the one recorded.
#[cfg(any(test, feature = "test-support"))]
pub fn gzip(bytes: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut enc = flate2::write::GzEncoder::new(
        Vec::with_capacity(bytes.len() / 4),
        flate2::Compression::default(),
    );
    enc.write_all(bytes)?;
    enc.finish()
}

/// gunzip a body, in memory. **Test-only: the unbounded reference reader.**
///
/// Kept for the integration tests that read a stored `.gz` back, which is what
/// the gzip-rule assertions are about. Production does not go through here:
/// an unbounded `read_to_end` is a zip-bomb allocation, so the production
/// reader is [`gunzip_bounded`] / [`copy_gunzip_capped`], which refuse past a
/// ceiling. Confined like [`gzip`] so a shipped build cannot reach for it.
#[cfg(any(test, feature = "test-support"))]
pub fn gunzip(bytes: &[u8]) -> std::io::Result<Vec<u8>> {
    use std::io::Read as _;
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes).read_to_end(&mut out)?;
    Ok(out)
}

/// Stream a gzip decoder into `writer`, refusing to produce more than `limit`
/// decompressed bytes.
///
/// **The output is bounded, not just the input** — the same rule the zstd
/// paths enforce with `take(limit + 1)`: a small hostile `.gz` must not make
/// the caller decode (and, for a digest walk, hash) gigabytes. The refusal
/// is an [`std::io::ErrorKind::InvalidData`] naming the limit, raised as soon
/// as the running total passes it, before the rest of the frame is decoded.
/// A write failure from `writer` propagates unchanged. Returns the number of
/// decompressed bytes written.
pub fn copy_gunzip_capped<R: std::io::Read, W: std::io::Write>(
    reader: R,
    writer: &mut W,
    limit: u64,
) -> std::io::Result<u64> {
    use std::io::Read as _;
    let mut dec = flate2::read::GzDecoder::new(reader);
    let mut len = 0_u64;
    let mut buf = [0_u8; 16 * 1024];
    loop {
        let n = dec.read(&mut buf)?;
        if n == 0 {
            break;
        }
        len += n as u64;
        if len > limit {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("the decoded output exceeds the {limit} B decode limit"),
            ));
        }
        writer.write_all(&buf[..n])?;
    }
    Ok(len)
}

/// gunzip a body, in memory, refusing more than `limit` decompressed bytes.
///
/// The buffered form of [`copy_gunzip_capped`]; see it for why the ceiling
/// exists. `limit` is the run's `--max-decompressed-bytes` ceiling, handed in
/// by the caller — this crate enforces whatever ceiling it is given and
/// chooses none of its own.
pub fn gunzip_bounded(bytes: &[u8], limit: u64) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    copy_gunzip_capped(bytes, &mut out, limit)?;
    Ok(out)
}

/// The zstd magic number, `28 B5 2F FD`.
pub const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];

/// Whether a blob is a zstd frame.
///
/// Sniffed rather than assumed: `compression: 1` in the API says what the CDN
/// *should* send, and a blob that arrives as raw bytes would otherwise decode to
/// nothing at all with an error that names neither the cause nor the blob.
pub fn is_zstd(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && bytes[..4] == ZSTD_MAGIC
}

/// The output limit for a decode whose claimed length is `expected`.
///
/// The limit is the declaration itself; the decoder is read through
/// `take(limit + 1)` so the extra byte is what detects a frame longer than it
/// claimed, without materialising the rest of a bomb. `ceiling` is the run's
/// effective decompression ceiling (gircap's `--max-decompressed-bytes` flag)
/// and applies even when the declaration is missing or absurd. This crate only
/// enforces the ceiling it is handed; choosing the default is gircap policy.
pub fn decompression_limit(expected: Option<u64>, ceiling: u64) -> u64 {
    expected.unwrap_or(ceiling).min(ceiling)
}

/// A starting capacity for a decode, never the untrusted declaration itself.
fn decode_capacity(expected: Option<u64>, limit: u64) -> usize {
    /// Grow from a small buffer; the point of the limit is that the upper bound
    /// is known, not that it is reserved up front.
    const INITIAL: u64 = 64 * 1024;
    let bounded = expected.unwrap_or(0).min(limit).min(INITIAL);
    usize::try_from(bounded).unwrap_or(usize::MAX)
}

/// Why a zstd decode or measurement was refused, with the values that decide
/// it as fields.
///
/// Which source the refused bytes came from is the buffered/streamed split
/// the two message shapes have always carried: a buffer can quote its whole
/// length, a reader only the head it sniffed before it was consumed. The
/// `Display` wording is the established one each refusal has always carried,
/// so a caller that renders the error — a failure record, a log, a test
/// assertion, the recorded `decode_error` of a blob row — keeps
/// byte-identical output.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ZstdDecodeError {
    /// A buffered blob would not decode, or decoded past the limit.
    #[error(
        "{what}: not a decodable zstd blob ({len} bytes, magic {magic:02x?} \
         {magic_note}): {detail}"
    )]
    Buffered {
        /// What was being decoded, as the caller named it.
        what: String,
        /// The blob's whole length in bytes.
        len: usize,
        /// The blob's first bytes, for the magic account.
        magic: Vec<u8>,
        /// Whether those bytes are a frame's magic.
        magic_note: &'static str,
        /// The underlying refusal: the decoder's own account, or the
        /// decode-limit refusal.
        detail: String,
    },
    /// A streamed blob would not decode, or decoded past the limit.
    #[error(
        "{what}: not a decodable zstd blob (first {head_len} bytes, magic \
         {magic:02x?} {magic_note}): {detail}"
    )]
    Streamed {
        /// What was being decoded, as the caller named it.
        what: String,
        /// How many head bytes the reader sniffed before being consumed.
        head_len: usize,
        /// Those head bytes, for the magic account.
        magic: Vec<u8>,
        /// Whether those bytes are a frame's magic.
        magic_note: &'static str,
        /// The underlying refusal: the decoder's own account, the missing
        /// frame, or the decode-limit refusal.
        detail: String,
    },
    /// A streamed frame decoded past the size its index declared, below the
    /// run's ceiling: the frame disagrees with the declaration.
    #[error(
        "{what}: not a decodable zstd blob (first {head_len} bytes, magic \
         {magic:02x?} {magic_note}): declared size mismatch: the decoded \
         output (at least {decoded_lower_bound} B) exceeds the declared \
         expected size of {declared} B; decode limit {limit} B reached \
         (absolute ceiling {ceiling} B)"
    )]
    DeclaredSizeMismatch {
        /// What was being decoded, as the caller named it.
        what: String,
        /// How many head bytes the reader sniffed before being consumed.
        head_len: usize,
        /// Those head bytes, for the magic account.
        magic: Vec<u8>,
        /// Whether those bytes are a frame's magic.
        magic_note: &'static str,
        /// The decompressed size the index declared.
        declared: u64,
        /// A lower bound on the frame's real length, from the capped read.
        decoded_lower_bound: u64,
        /// The decode limit that was reached.
        limit: u64,
        /// The run's absolute decompression ceiling.
        ceiling: u64,
    },
    /// A streamed frame decoded past the run's hard ceiling.
    #[error(
        "{what}: not a decodable zstd blob (first {head_len} bytes, magic \
         {magic:02x?} {magic_note}): decode ceiling exceeded: the decoded \
         output (at least {decoded_lower_bound} B) exceeds the {ceiling} B \
         hard ceiling; decode limit {limit} B reached"
    )]
    CeilingExceeded {
        /// What was being decoded, as the caller named it.
        what: String,
        /// How many head bytes the reader sniffed before being consumed.
        head_len: usize,
        /// Those head bytes, for the magic account.
        magic: Vec<u8>,
        /// Whether those bytes are a frame's magic.
        magic_note: &'static str,
        /// A lower bound on the frame's real length, from the capped read.
        decoded_lower_bound: u64,
        /// The run's absolute decompression ceiling.
        ceiling: u64,
        /// The decode limit that was reached.
        limit: u64,
    },
}

/// The magic account the buffered and streamed messages carry.
fn magic_note(bytes: &[u8]) -> &'static str {
    if is_zstd(bytes) {
        "has-zstd-magic"
    } else {
        "no-zstd-magic"
    }
}

/// A buffered blob's refusal: its whole length and first bytes are quotable.
fn buffered_error(bytes: &[u8], what: &str, detail: String) -> ZstdDecodeError {
    ZstdDecodeError::Buffered {
        what: what.to_string(),
        len: bytes.len(),
        magic: bytes[..bytes.len().min(4)].to_vec(),
        magic_note: magic_note(bytes),
        detail,
    }
}

/// A streamed blob's refusal: only the sniffed head is quotable.
fn streamed_error(head: &[u8], what: &str, detail: String) -> ZstdDecodeError {
    ZstdDecodeError::Streamed {
        what: what.to_string(),
        head_len: head.len(),
        magic: head[..head.len().min(4)].to_vec(),
        magic_note: magic_note(head),
        detail,
    }
}

/// Why an over-limit streamed decode was refused: a lying declaration versus a
/// genuine ceiling hit.
///
/// [`zstd_decompress_from`] caps its read at `min(expected, ceiling) + 1`, so the
/// bytes in hand are a *lower bound* on the frame's real length — exactly one
/// past the cap. When that cap came from a declaration below the ceiling, the
/// frame disagrees with the index and is not (as far as this read can tell) a
/// bomb; when it came from the ceiling, the frame really did try to expand past
/// the hard bound. Both keep the "decode limit" token so downstream substring
/// checks still match. The limit itself is untouched.
fn over_limit_streamed(
    head: &[u8],
    what: &str,
    expected: Option<u64>,
    ceiling: u64,
    limit: u64,
    decoded_lower_bound: u64,
) -> ZstdDecodeError {
    let common = (
        what.to_string(),
        head.len(),
        head[..head.len().min(4)].to_vec(),
        magic_note(head),
    );
    match expected {
        Some(declared) if declared < ceiling => ZstdDecodeError::DeclaredSizeMismatch {
            what: common.0,
            head_len: common.1,
            magic: common.2,
            magic_note: common.3,
            declared,
            decoded_lower_bound,
            limit,
            ceiling,
        },
        _ => ZstdDecodeError::CeilingExceeded {
            what: common.0,
            head_len: common.1,
            magic: common.2,
            magic_note: common.3,
            decoded_lower_bound,
            ceiling,
            limit,
        },
    }
}

/// zstd-decompress a blob, refusing to produce more than `limit` bytes.
///
/// **The output is bounded, not just the input.** `zstd::decode_all` expands the
/// whole frame before returning, so a small compressed body could make the
/// process allocate gigabytes (O4). The decoder is streamed through
/// `take(limit + 1)` instead; once it produces one byte past `limit` the answer
/// is a typed error, before the rest of the frame is materialised.
///
/// Fails with a message that names the bytes it was handed, because "zstd error"
/// on a 9 MB blob with no identifier is a useless error report.
pub fn zstd_decompress(bytes: &[u8], what: &str, limit: u64) -> Result<Vec<u8>, ZstdDecodeError> {
    use std::io::Read as _;
    let mut dec = zstd::stream::read::Decoder::new(bytes)
        .map_err(|e| buffered_error(bytes, what, e.to_string()))?;
    let mut out = Vec::with_capacity(decode_capacity(None, limit));
    let read_limit = limit.saturating_add(1);
    (&mut dec)
        .take(read_limit)
        .read_to_end(&mut out)
        .map_err(|e| buffered_error(bytes, what, e.to_string()))?;
    if out.len() as u64 > limit {
        return Err(buffered_error(
            bytes,
            what,
            format!("the decoded output exceeds the {limit} B decode limit"),
        ));
    }
    Ok(out)
}

/// [`zstd_decompress`] over a reader, optionally pre-sized.
///
/// This is what makes a chunk blob measurable without being held: decoding
/// straight from the file drops peak memory from `compressed + decompressed` to
/// the decompressed buffer plus one read window, which on a 22 MB file with a
/// 2 MB blob is the difference between two buffers and one.
///
/// `expected` is the decompressed length when the caller knows it, which for a
/// chunk it does — the index carries it. It is both a capacity hint and the
/// source of the hard output limit ([`decompression_limit`]); a declaration
/// that is smaller than the frame is refused rather than decoded past, and a
/// false huge declaration is clamped by the run's `ceiling`. The returned length
/// is whatever actually decoded within that bound.
///
/// **An over-limit refusal says which bound was hit.** When the cap came from a
/// declaration below the ceiling, the frame disagrees with the index and the
/// error names the declared size; when it came from the ceiling, the frame tried
/// to expand past the run's hard bound and the error names the ceiling. Both
/// name the bytes observed (a lower bound, since the read stops one byte past
/// the cap). This is text only — the limit itself is unchanged, so a real bomb
/// is still stopped at `min(expected, ceiling)`.
pub fn zstd_decompress_from<R: std::io::Read>(
    mut reader: R,
    what: &str,
    expected: Option<u64>,
    ceiling: u64,
) -> Result<Vec<u8>, ZstdDecodeError> {
    use std::io::Read as _;
    // The magic is read up front so a refusal can quote it — a reader being
    // consumed cannot be re-read. Same shape as `zstd_measure_from`.
    let mut first = [0_u8; 4];
    let n =
        read_upto(&mut reader, &mut first).map_err(|e| streamed_error(&[], what, e.to_string()))?;
    let head: &[u8] = &first[..n];
    if !is_zstd(head) {
        return Err(streamed_error(head, what, "not a zstd frame".into()));
    }
    let limit = decompression_limit(expected, ceiling);
    let mut out = Vec::with_capacity(decode_capacity(expected, limit));
    let mut dec = zstd::stream::read::Decoder::new(std::io::Cursor::new(head).chain(reader))
        .map_err(|e| streamed_error(head, what, e.to_string()))?;
    (&mut dec)
        .take(limit.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|e| streamed_error(head, what, e.to_string()))?;
    if out.len() as u64 > limit {
        return Err(over_limit_streamed(
            head,
            what,
            expected,
            ceiling,
            limit,
            out.len() as u64,
        ));
    }
    Ok(out)
}

/// The decode-and-measure body shared by both measurement entry points.
///
/// The error formatter is injected because the two callers know different
/// things: a buffer can quote its whole length, a reader only the head it
/// sniffed before it was consumed. Only this body is shared — the messages stay
/// deliberately distinct, and the offline-bundle assertions on their text are
/// what keep a formatter from quietly flattening one into the other.
fn measure_decoded<R: std::io::Read>(
    dec: &mut R,
    ceiling: u64,
    error: impl Fn(String) -> ZstdDecodeError,
) -> Result<Measure, ZstdDecodeError> {
    let mut sink = girpr_digest::Sink::new(girpr_digest::Algorithms::MD5);
    let mut len = 0_u64;
    let mut buf = [0_u8; 16 * 1024];
    loop {
        let n = dec.read(&mut buf).map_err(|e| error(e.to_string()))?;
        if n == 0 {
            break;
        }
        len += n as u64;
        if len > ceiling {
            return Err(error(format!(
                "the decoded output exceeds the {ceiling} B decode limit"
            )));
        }
        sink.update(&buf[..n]);
    }
    Ok(Measure {
        len,
        md5: sink.finish().md5_hex().unwrap_or_default(),
    })
}

/// What a zstd decode said about the bytes it produced, without keeping them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Measure {
    /// `len(decompressed)`.
    pub len: u64,
    /// `md5(decompressed)`, lowercase hex.
    pub md5: String,
}

/// Measure a zstd blob's contents instead of materialising them.
///
/// [`zstd_decompress`] returns the frame because its callers assemble files and
/// need every byte. Measuring a blob does not: `chunks/index.json` wants a
/// length and a digest and nothing else, and the largest chunk in the reference
/// bundle is 3 689 476 B — so holding those buffers is ~30 MB of peak RSS at
/// `--jobs 8` on top of the eight raw bodies already in flight, for two numbers.
///
/// **Same answers, same errors.** This is `zstd_decompress` with the output
/// buffer replaced by a hasher and a counter, and
/// `a_streaming_measurement_agrees_with_decompressing_the_same_bytes` is what
/// keeps that true rather than merely intended — including for a frame that
/// fails to decode part way through, where both report the same error, **and that
/// equality is asserted on the message text itself**. For a source that is not a
/// buffer, [`zstd_measure_from`], whose error text is deliberately shorter.
///
/// **Bounded by `ceiling`.** Measuring still decodes, so a frame that expands
/// past the run's limit is refused rather than hashed forever. The bound is the
/// absolute ceiling, not the frame's declaration: a measurement exists to say
/// what the frame really contains, so a false declaration has to be measured
/// past and reported, not used to truncate the answer.
pub fn zstd_measure(bytes: &[u8], what: &str, ceiling: u64) -> Result<Measure, ZstdDecodeError> {
    let mut dec = zstd::stream::read::Decoder::new(bytes)
        .map_err(|e| buffered_error(bytes, what, e.to_string()))?;
    // The buffer version knows the whole length: keep quoting it in its errors.
    measure_decoded(&mut dec, ceiling, |detail| {
        buffered_error(bytes, what, detail)
    })
}

/// [`zstd_measure`] over a reader rather than a buffer.
///
/// The reason a chunk blob can be measured without being held: the file it was
/// streamed into is the source, and this walks it with a 16 KB window instead of
/// a 3.7 MB `Vec`.
///
/// **The same answers, and the same refusals — one deliberate difference in the
/// error text.** The buffered refusal quotes the blob's total length, and a reader
/// being consumed cannot supply that without reading all of it, which is the thing
/// being avoided. So the message names what *is* known: the first four bytes, and
/// whether they were a frame's magic. That is the part a reader of the error
/// needs — it separates "the CDN answered with an XML error page" from "a zstd
/// frame arrived and is corrupt".
///
/// **The loop is shared, the formatter is not.** Both measurements walk the
/// decoder through the same body, and each injects the error text it can
/// honestly produce. Sharing the body cannot swap one message for the other:
/// the formatter is a parameter, and the offline-bundle assertions on the
/// distinct texts are what keep it that way.
///
/// `ceiling` is the run's `--max-decompressed-bytes`, for the reason
/// [`zstd_measure`] gives: the measurement bounds the decode, not the frame's
/// declaration.
pub fn zstd_measure_from<R: std::io::Read>(
    mut reader: R,
    what: &str,
    ceiling: u64,
) -> Result<Measure, ZstdDecodeError> {
    use std::io::Read as _;

    // Exactly as many bytes as `is_zstd` looks at, and no more: the magic is at
    // the front of a frame. Read before the decoder so the refusal can quote it —
    // a consumed reader cannot be re-read.
    let mut first = [0_u8; 4];
    let n =
        read_upto(&mut reader, &mut first).map_err(|e| streamed_error(&[], what, e.to_string()))?;
    // `Copy`, so the error paths below can still name the head after the slice has
    // been moved into the decoder.
    let head: &[u8] = &first[..n];
    if !is_zstd(head) {
        return Err(streamed_error(head, what, "not a zstd frame".into()));
    }

    let mut dec = zstd::stream::read::Decoder::new(std::io::Cursor::new(head).chain(reader))
        .map_err(|e| streamed_error(head, what, e.to_string()))?;
    // A reader can only name the head it sniffed; never the whole body.
    measure_decoded(&mut dec, ceiling, |detail| {
        streamed_error(head, what, detail)
    })
}

/// Fill `buf` up to its length, or as far as the reader gets. How many arrived.
///
/// `pub` because gircap's chunk-sniffing path reads a frame's magic through the
/// same helper: a single `read` may return fewer than four bytes, and the two
/// callers must agree on what "filled" means.
pub fn read_upto<R: std::io::Read>(reader: &mut R, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..])? {
            0 => break,
            n => filled += n,
        }
    }
    Ok(filled)
}

#[cfg(test)]
mod tests;
