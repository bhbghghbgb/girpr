//! girpr-internal HDIFF13 slice machinery.
//!
//! This crate applies one HDIFF13 single-file diff (the format produced by
//! `hdiffz` from sisong/HDiffPatch and served, raw, in Sophon patch builds)
//! to an old-data stream, writing the new data as it goes. It is a
//! pure-Rust port of the HDIFF13 subset of upstream
//! `libHDiffPatch/HPatch/patch.c` (`read_diffz_head`, `patchByClip`,
//! `_TBytesRle_load_stream_*`), written from the format description and
//! cross-checked against upstream-generated vectors; the upstream code is
//! MIT-licensed (© HouSisong) and this crate carries that attribution.
//!
//! This is internal girpr machinery, not a published library: there is no
//! stability promise, and `pub` here means workspace-internal by
//! convention — the repair executor is the consumer, and these items may
//! change with girpr's needs. The executor owns eligibility, source and
//! target digest gates, write ceilings, and publishing; this crate owns
//! the slice mechanics. Within that seam, [`apply`] either produces
//! exactly the declared new size from exactly the declared sections, or
//! refuses with an [`Error`].
//!
//! ## Stream contract
//!
//! - `old` is seeked to each cover's position and must be exactly the
//!   header's declared `oldSize` long; a mismatch is refused before any
//!   output (the format carries no in-diff checksum, so this length check
//!   plus the caller's digest gates are the integrity story).
//! - `diff` is the bounded slice the caller already framed (a bounded
//!   reader over a bundle slice, a cursor over slice bytes): sections are
//!   opened as bounded readers at their header-declared offsets and read
//!   forward, and after the last section byte the slice must be exhausted
//!   exactly. Bytes past the handed-over slice are the caller's framing,
//!   never read here. Each section carries its own fixed sliding
//!   cache window over the shared stream, refilled in chunks (the
//!   upstream `TStreamCacheClip` arrangement), so the stream is
//!   sought per window-full, not per read.
//! - `new` receives the produced bytes in order; on any refusal partial
//!   output may already have been written and the caller discards it (the
//!   intended shape is a temp sibling, deleted on failure).
//!
//! ## Raw sections only (this build)
//!
//! A slice is applied only when its compress type is empty and every one
//! of the four sections declares a zero compressed size. Anything else is
//! refused whole-slice — before the first output byte — as
//! [`Error::UnsupportedCompression`] or
//! [`Error::UnsupportedCompressedSection`], which the caller downgrades to
//! its fallback writer. The mixed case (some sections raw, some
//! compressed) is refused the same way, per slice.
//!
//! Section opening goes through one internal factory keyed on `(compress
//! type, section, compressed size)`. In this build it returns the raw
//! bounded reader unchanged, and its non-raw arm is an `Unsupported*`
//! return kept unreachable by the header gate above — never a panic.
//!
//! ## Panic-free on hostile input (internal invariant)
//!
//! A diff slice is server-derived. This crate returns [`Error`] for every
//! malformed shape and never panics, aborts, or pre-allocates from a
//! declared size: buffers are fixed-size and allocated once, all position
//! arithmetic is checked (`u64`/`i128`), varints are capped at ten bytes,
//! and covers and RLE runs are streamed, never materialised. A declared
//! size near `u64::MAX` is refused by exhaustion of the actual streams,
//! promptly and without allocation proportional to the declaration. This
//! guarantee is retained as an internal invariant of girpr's machinery,
//! not as a library promise; `docs/girpr/panic-audit.md` points here.

mod apply;
mod error;
mod varint;

pub use apply::apply;
pub use apply::{
    Header, RleDecoder, SECTION_COUNT, SECTION_COVERS, SECTION_NEW_DATA, SECTION_RLE_CODE,
    SECTION_RLE_CTRL, SectionReader, open_section, read_header,
};
pub use error::Error;
pub use varint::{RleRun, read_plain, read_rle_run, read_signed, read_with_tag};

/// The wire magic every HDIFF13 slice starts with: the format name as a
/// cstring terminated by `&`, immediately followed by the (here empty)
/// compress-type cstring.
///
/// Slices of other formats (`HDIFFSF20`, literal CopyOver bytes, …) do not
/// start with it; [`apply`] refuses those as [`Error::BadMagic`].
pub const MAGIC: &[u8] = b"HDIFF13&";

/// Whether `bytes` starts with the `HDIFF13&` magic — the one check a
/// caller needs to tell an HDIFF13 slice from a literal slice before
/// handing the slice to [`apply`]. Short or empty input is `false`.
pub fn is_hdiff13_slice_prefix(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sniff is a pure prefix test: exact magic, magic plus following
    /// bytes, and every shorter or altered spelling.
    #[test]
    fn magic_prefix_recognises_only_hdiff13() {
        assert!(is_hdiff13_slice_prefix(b"HDIFF13&"));
        assert!(is_hdiff13_slice_prefix(b"HDIFF13&\0rest-of-slice"));
        assert!(!is_hdiff13_slice_prefix(b""));
        assert!(!is_hdiff13_slice_prefix(b"HDIFF13"));
        assert!(!is_hdiff13_slice_prefix(b"HDIFF1"));
        assert!(!is_hdiff13_slice_prefix(b"HDIFF19&"));
        assert!(!is_hdiff13_slice_prefix(b"HDIFFSF20..."));
        assert!(!is_hdiff13_slice_prefix(b"xHDIFF13&"));
    }
}
