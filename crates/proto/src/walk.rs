//! The chunk-manifest wire walk: count a manifest's file and chunk entries
//! on the encoded bytes, before any struct is allocated for them.
//!
//! The walk is deliberately narrow. It descends only into the two repeated
//! message fields of a chunk manifest — `chunk_files` (field 1) and `chunks`
//! (field 2 of a file entry) — and stops counting at the first malformed
//! field, deferring the refusal to the protobuf decoder that runs next and
//! owns the one error wording for undecodable bytes. What it returns on an
//! over-cap body is a typed [`EntryCountError`]: which cap broke, at what
//! count, is data the caller words in its own idiom.

use crate::SophonChunkManifest;

/// Hard ceilings on the entry counts one decoded chunk manifest may carry.
///
/// The byte ceilings bound decompressed *bytes*, not entries, and the two
/// differ by the struct each entry becomes: an empty chunk entry is two wire
/// bytes but a whole `SophonChunk` of heap, so a body inside the byte
/// ceiling could otherwise decode toward gigabytes of retained structs
/// before any count is ever looked at.
///
/// The caps sit well above the largest measured manifest — build 7.1.0's
/// `game` manifest declares 2,744 files and 113,610 chunks in its `getBuild`
/// stats — while keeping one manifest's retained structs to roughly a
/// hundred MiB. They are counted on the wire before decoding (see
/// [`ensure_chunk_manifest_entry_counts`]), so a body over a cap is refused
/// without the proportional allocation, and re-checked on the decoded value
/// as a belt over whatever the wire walk could not see.
pub const MAX_MANIFEST_FILES: usize = 1 << 18;
pub const MAX_MANIFEST_CHUNKS: usize = 1 << 20;

/// A chunk-manifest entry count past its cap: which cap, the count that
/// broke it, and the cap itself.
///
/// Carried as data so a caller can word the refusal in its own idiom — a
/// context-chained error, a plain string — without parsing rendered text.
/// The `Display` wording is the established one each caller has always
/// emitted, so a caller that simply displays the error keeps byte-identical
/// output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryCountError {
    /// File entries counted past [`MAX_MANIFEST_FILES`] (or a caller's cap).
    FilesExceeded {
        /// The count at which the cap broke.
        count: usize,
        /// The cap that broke.
        max: usize,
    },
    /// Chunk entries counted past [`MAX_MANIFEST_CHUNKS`] (or a caller's cap).
    ChunksExceeded {
        /// The count at which the cap broke.
        count: usize,
        /// The cap that broke.
        max: usize,
    },
}

impl std::fmt::Display for EntryCountError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EntryCountError::FilesExceeded { count, max } => {
                write!(
                    f,
                    "manifest file entry count {count} exceeds the maximum of {max}"
                )
            }
            EntryCountError::ChunksExceeded { count, max } => {
                write!(
                    f,
                    "manifest chunk entry count {count} exceeds the maximum of {max}"
                )
            }
        }
    }
}

impl std::error::Error for EntryCountError {}

/// One field of a protobuf wire walk: its number, wire type, and — for a
/// length-delimited field — the payload slice it names.
pub struct WireField<'a> {
    /// The field number from the tag varint.
    pub number: u64,
    /// The wire type from the tag varint (the low three bits).
    pub wire_type: u64,
    /// The length-delimited payload, or empty for every other wire type.
    pub payload: &'a [u8],
}

/// Read one base-128 varint at `pos`, advancing past it.
///
/// Ten bytes is the most an `int64` varint can occupy; a longer run, or one
/// cut off by the end of the buffer, is malformed and stops the walk. The
/// caller treats a stopped walk as "let the decoder report it" rather than
/// as its own error (see [`next_wire_field`]).
fn read_wire_varint(bytes: &[u8], pos: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    for i in 0..10 {
        let byte = *bytes.get(*pos)?;
        *pos += 1;
        // The tenth byte contributes only its lowest bit at shift 63; any
        // higher bits it carries would overflow the `u64`, so mask to the
        // one bit that fits. A length built from such a varint then fails
        // its bounds check below and stops the walk the same way.
        let bits = if i == 9 {
            u64::from(byte & 0x01) << 63
        } else {
            u64::from(byte & 0x7f) << (7 * i)
        };
        value |= bits;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

/// The next field in a wire-format walk, or `None` at the end of the buffer
/// or at the first malformed field.
///
/// Malformed covers a truncated varint, a length that runs past the buffer,
/// a zero field number, and a wire type outside the six scalar kinds. The
/// walk stops there and the caller stops counting: every entry counted so
/// far was already checked against its cap, and the protobuf decoder —
/// which runs next and reports the malformed bytes properly — can only
/// allocate for the entries the walk already bounded before it reaches the
/// same bad field. That deferral keeps one error wording for undecodable
/// bytes instead of a second one invented here.
///
/// Groups are the one shape the decoder *resumes* after: it skips a group's
/// contents and keeps decoding the fields that follow, so a walk that merely
/// stopped at a start-group tag would leave every entry after the group
/// uncounted while the decoder allocated a struct for each. Group contents
/// are therefore skipped here the same way (see `skip_wire_group`) and the
/// walk continues behind them; a stray end-group, which the decoder refuses,
/// stops the walk like any other malformed field.
pub fn next_wire_field<'a>(bytes: &'a [u8], pos: &mut usize) -> Option<WireField<'a>> {
    loop {
        let field = read_wire_field(bytes, pos)?;
        match field.wire_type {
            // Start group: skip its contents and read the field behind it.
            3 => skip_wire_group(bytes, pos)?,
            // An end group with no open group is malformed; stop and defer.
            4 => return None,
            _ => return Some(field),
        }
    }
}

/// Skip one group's contents, up to and including its matching end-group
/// tag, tracking nesting as a depth counter.
///
/// End-group field numbers are not matched against their start tags: a
/// mismatched end group is malformed and the decoder refuses the message
/// there, so treating it as the group's end can only make the walk count
/// entries the decoder will never allocate — over-counting malformed input,
/// never under-counting decodable input. A counter (rather than a stack of
/// open tags) keeps the skip allocation-free however deeply groups nest.
fn skip_wire_group(bytes: &[u8], pos: &mut usize) -> Option<()> {
    let mut depth = 1usize;
    while depth > 0 {
        let field = read_wire_field(bytes, pos)?;
        match field.wire_type {
            3 => depth += 1,
            4 => depth -= 1,
            _ => {}
        }
    }
    Some(())
}

/// Read one raw field off the wire, group tags included: start- and
/// end-group fields carry no payload slice. Everything the walk cannot make
/// sense of — a truncated varint, a length running past the buffer, a zero
/// field number, a reserved wire type — is `None`, and callers treat that
/// as "stop the walk and let the decoder report it" (see
/// [`next_wire_field`]).
fn read_wire_field<'a>(bytes: &'a [u8], pos: &mut usize) -> Option<WireField<'a>> {
    let tag = read_wire_varint(bytes, pos)?;
    let (number, wire_type) = (tag >> 3, tag & 0x07);
    if number == 0 {
        return None;
    }
    let payload: &'a [u8] = match wire_type {
        // Varint: read and discard.
        0 => {
            read_wire_varint(bytes, pos)?;
            &[]
        }
        // Fixed 64-bit and fixed 32-bit: skip the bytes.
        1 => {
            let end = pos.checked_add(8)?;
            bytes.get(*pos..end)?;
            *pos = end;
            &[]
        }
        // Length-delimited: the payload is the slice the length names.
        2 => {
            let len = usize::try_from(read_wire_varint(bytes, pos)?).ok()?;
            let end = pos.checked_add(len)?;
            let payload = bytes.get(*pos..end)?;
            *pos = end;
            payload
        }
        5 => {
            let end = pos.checked_add(4)?;
            bytes.get(*pos..end)?;
            *pos = end;
            &[]
        }
        // Group tags carry no payload; the caller decides what they mean.
        3 | 4 => &[],
        // The reserved wire types 6 and 7 are not fields this walk (or the
        // decoder) accepts; stop and defer.
        _ => return None,
    };
    Some(WireField {
        number,
        wire_type,
        payload,
    })
}

/// Count a chunk manifest's file and chunk entries on the wire, before any
/// struct is allocated for them.
///
/// Only the two repeated message fields are descended into — `chunk_files`
/// (field 1 of the manifest) and `chunks` (field 2 of a file entry); every
/// other field is skipped by length, so a string payload is never mistaken
/// for structure. Counting stops at the first malformed field for the
/// reason [`next_wire_field`] gives.
fn ensure_chunk_manifest_entry_counts_with_caps(
    raw: &[u8],
    max_files: usize,
    max_chunks: usize,
) -> Result<(), EntryCountError> {
    let mut files = 0usize;
    let mut chunks = 0usize;
    let mut pos = 0usize;
    while let Some(field) = next_wire_field(raw, &mut pos) {
        if field.number != 1 || field.wire_type != 2 {
            continue;
        }
        files += 1;
        if files > max_files {
            return Err(EntryCountError::FilesExceeded {
                count: files,
                max: max_files,
            });
        }
        let mut inner = 0usize;
        while let Some(chunk_field) = next_wire_field(field.payload, &mut inner) {
            if chunk_field.number != 2 || chunk_field.wire_type != 2 {
                continue;
            }
            chunks += 1;
            if chunks > max_chunks {
                return Err(EntryCountError::ChunksExceeded {
                    count: chunks,
                    max: max_chunks,
                });
            }
        }
    }
    Ok(())
}

/// `ensure_chunk_manifest_entry_counts_with_caps` at the production caps.
pub fn ensure_chunk_manifest_entry_counts(raw: &[u8]) -> Result<(), EntryCountError> {
    ensure_chunk_manifest_entry_counts_with_caps(raw, MAX_MANIFEST_FILES, MAX_MANIFEST_CHUNKS)
}

/// The decoded half of the count bound: the same caps applied to the value
/// prost actually built, in case the wire walk stopped early on a field it
/// declined to interpret.
pub fn ensure_chunk_manifest_decoded_counts(
    manifest: &SophonChunkManifest,
) -> Result<(), EntryCountError> {
    if manifest.chunk_files.len() > MAX_MANIFEST_FILES {
        return Err(EntryCountError::FilesExceeded {
            count: manifest.chunk_files.len(),
            max: MAX_MANIFEST_FILES,
        });
    }
    let chunks = manifest
        .chunk_files
        .iter()
        .map(|f| f.chunks.len())
        .fold(0usize, usize::saturating_add);
    if chunks > MAX_MANIFEST_CHUNKS {
        return Err(EntryCountError::ChunksExceeded {
            count: chunks,
            max: MAX_MANIFEST_CHUNKS,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SophonChunk, SophonChunkFile};
    use prost::Message as _;

    /// Append one base-128 varint to `out` (test wire crafting).
    fn wire_varint(mut value: u64, out: &mut Vec<u8>) {
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                break;
            }
            out.push(byte | 0x80);
        }
    }

    /// Append one length-delimited field to `out` (test wire crafting).
    fn wire_len_field(number: u64, payload: &[u8], out: &mut Vec<u8>) {
        wire_varint((number << 3) | 2, out);
        wire_varint(payload.len() as u64, out);
        out.extend_from_slice(payload);
    }

    /// Append one group field (start tag, raw contents, end tag) to `out`.
    fn wire_group(number: u64, contents: &[u8], out: &mut Vec<u8>) {
        wire_varint((number << 3) | 3, out);
        out.extend_from_slice(contents);
        wire_varint((number << 3) | 4, out);
    }

    /// One file entry holding `empty_chunks` empty chunk entries: two wire
    /// bytes apiece, the cheapest entry a body can carry.
    fn chunk_bomb_raw(empty_chunks: usize) -> Vec<u8> {
        let mut file = Vec::new();
        for _ in 0..empty_chunks {
            wire_len_field(2, &[], &mut file);
        }
        let mut raw = Vec::new();
        wire_len_field(1, &file, &mut raw);
        raw
    }

    /// `count` empty file entries at the top level, two wire bytes apiece.
    fn file_bomb_raw(count: usize) -> Vec<u8> {
        let mut raw = Vec::with_capacity(count * 2);
        for _ in 0..count {
            wire_len_field(1, &[], &mut raw);
        }
        raw
    }

    /// The wire walk counts both repeated fields against their caps, accepts
    /// a normally encoded manifest, and stops quietly at malformed bytes so
    /// the decoder keeps the one error wording for them. The production caps
    /// are pinned by their numbers, not by the constants that hold them: a
    /// drift in either constant is a behaviour change this test exists to
    /// catch.
    #[test]
    fn entry_counts_are_bounded_on_the_wire_before_decode() {
        let raw = chunk_bomb_raw(4);
        assert_eq!(raw.len(), 10, "four empty chunks are 2 wire bytes each");
        assert!(
            ensure_chunk_manifest_entry_counts_with_caps(&raw, 8, 4).is_ok(),
            "exactly at the cap is admitted"
        );
        let err = ensure_chunk_manifest_entry_counts_with_caps(&raw, 8, 3)
            .expect_err("one past the chunk cap is refused");
        assert_eq!(
            err,
            EntryCountError::ChunksExceeded { count: 4, max: 3 },
            "the refusal names which cap broke, at what count"
        );
        let err = err.to_string();
        assert!(err.contains("chunk entry count 4"), "{err}");
        assert!(err.contains("maximum of 3"), "{err}");

        let err = ensure_chunk_manifest_entry_counts_with_caps(&file_bomb_raw(2), 1, 8)
            .expect_err("one past the file cap is refused");
        let err = err.to_string();
        assert!(err.contains("file entry count 2"), "{err}");
        assert!(err.contains("maximum of 1"), "{err}");

        // Exactly at the production caps is admitted on the wire; one past
        // is refused with the production numbers. Only the walk runs here —
        // the bodies are never decoded, so this costs the wire bytes, not
        // the structs they would become.
        assert!(ensure_chunk_manifest_entry_counts(&chunk_bomb_raw(MAX_MANIFEST_CHUNKS)).is_ok());
        assert!(ensure_chunk_manifest_entry_counts(&file_bomb_raw(MAX_MANIFEST_FILES)).is_ok());
        let err = ensure_chunk_manifest_entry_counts(&chunk_bomb_raw(MAX_MANIFEST_CHUNKS + 1))
            .expect_err("one past the production chunk cap is refused")
            .to_string();
        assert!(err.contains("chunk entry count 1048577"), "{err}");
        assert!(err.contains("maximum of 1048576"), "{err}");
        let err = ensure_chunk_manifest_entry_counts(&file_bomb_raw(MAX_MANIFEST_FILES + 1))
            .expect_err("one past the production file cap is refused")
            .to_string();
        assert!(err.contains("file entry count 262145"), "{err}");
        assert!(err.contains("maximum of 262144"), "{err}");

        // A normally encoded manifest passes at the production caps, and
        // malformed bytes stop the walk without an error of its own: the
        // decoder that runs next is the one that reports them.
        let manifest = SophonChunkManifest {
            chunk_files: vec![SophonChunkFile {
                file: "a/b.dat".into(),
                chunks: vec![SophonChunk {
                    id: "abc".into(),
                    uncompressed_md5: "d41d8cd98f00b204e9800998ecf8427e".into(),
                    offset: 0,
                    compressed_size: 10,
                    uncompressed_size: 20,
                    unknown: 0,
                    compressed_md5: "x".into(),
                }],
                r#type: 0,
                size: 20,
                md5: "d41d8cd98f00b204e9800998ecf8427e".into(),
            }],
        };
        assert!(ensure_chunk_manifest_entry_counts(&manifest.encode_to_vec()).is_ok());
        assert!(
            ensure_chunk_manifest_entry_counts(b"\x0f").is_ok(),
            "a malformed walk stops and defers to the decoder"
        );
        assert!(
            SophonChunkManifest::decode(&b"\x0f"[..]).is_err(),
            "and the decoder does refuse those bytes"
        );
    }

    /// The decoder skips a group's contents and resumes decoding behind it,
    /// allocating a struct for every entry there — so the walk skips the
    /// group too and keeps counting, at every level it counts: behind a
    /// group inside a file entry, behind one between file entries, and
    /// behind nested groups. A stray end group stops the walk quietly and
    /// leaves the refusal to the decoder, like any other malformed field.
    #[test]
    fn entry_counts_continue_behind_skipped_groups() {
        // One file entry whose chunks sit behind a group: four chunks past a
        // cap of three is refused, at the cap admitted — and the decoder
        // really does decode those chunks, which is why they are counted.
        let mut group_contents = Vec::new();
        wire_varint(1 << 3, &mut group_contents); // wire type 0
        wire_varint(7, &mut group_contents);
        let mut file = Vec::new();
        wire_group(99, &group_contents, &mut file);
        for _ in 0..4 {
            wire_len_field(2, &[], &mut file);
        }
        let mut raw = Vec::new();
        wire_len_field(1, &file, &mut raw);
        assert!(
            ensure_chunk_manifest_entry_counts_with_caps(&raw, 8, 4).is_ok(),
            "exactly at the cap behind a group is admitted"
        );
        let err = ensure_chunk_manifest_entry_counts_with_caps(&raw, 8, 3)
            .expect_err("chunks behind a group are counted")
            .to_string();
        assert!(err.contains("chunk entry count 4"), "{err}");
        let decoded =
            SophonChunkManifest::decode(&raw[..]).expect("the decoder resumes after the group");
        assert_eq!(decoded.chunk_files[0].chunks.len(), 4);

        // A group between file entries: the second file is counted too.
        let mut raw = Vec::new();
        wire_len_field(1, &[], &mut raw);
        wire_group(99, &[], &mut raw);
        wire_len_field(1, &[], &mut raw);
        let err = ensure_chunk_manifest_entry_counts_with_caps(&raw, 1, 8)
            .expect_err("a file behind a top-level group is counted")
            .to_string();
        assert!(err.contains("file entry count 2"), "{err}");

        // Nested groups: entries behind both closes are counted.
        let mut inner = Vec::new();
        wire_group(98, &[], &mut inner);
        let mut file = Vec::new();
        wire_group(99, &inner, &mut file);
        for _ in 0..2 {
            wire_len_field(2, &[], &mut file);
        }
        let mut raw = Vec::new();
        wire_len_field(1, &file, &mut raw);
        let err = ensure_chunk_manifest_entry_counts_with_caps(&raw, 8, 1)
            .expect_err("chunks behind nested groups are counted")
            .to_string();
        assert!(err.contains("chunk entry count 2"), "{err}");

        // A stray end group is malformed: the walk stops without an error
        // of its own and the decoder refuses the bytes.
        let mut file = Vec::new();
        wire_varint((99 << 3) | 4, &mut file);
        for _ in 0..4 {
            wire_len_field(2, &[], &mut file);
        }
        let mut raw = Vec::new();
        wire_len_field(1, &file, &mut raw);
        assert!(
            ensure_chunk_manifest_entry_counts_with_caps(&raw, 8, 1).is_ok(),
            "a stray end group stops the walk and defers to the decoder"
        );
        assert!(
            SophonChunkManifest::decode(&raw[..]).is_err(),
            "and the decoder does refuse those bytes"
        );
    }

    /// The decoded re-check applies the same caps to the value prost built,
    /// in case the wire walk stopped early on a field it declined to
    /// interpret. Exactly at a cap is admitted; one past is refused, by
    /// number.
    #[test]
    fn decoded_counts_are_rechecked_on_the_decoded_value() {
        let empty_chunk = SophonChunk {
            id: String::new(),
            uncompressed_md5: String::new(),
            offset: 0,
            compressed_size: 0,
            uncompressed_size: 0,
            unknown: 0,
            compressed_md5: String::new(),
        };
        let empty_file = SophonChunkFile {
            file: String::new(),
            chunks: Vec::new(),
            r#type: 0,
            size: 0,
            md5: String::new(),
        };

        let at_cap = SophonChunkManifest {
            chunk_files: vec![empty_file.clone(); MAX_MANIFEST_FILES],
        };
        assert!(ensure_chunk_manifest_decoded_counts(&at_cap).is_ok());
        let over = SophonChunkManifest {
            chunk_files: vec![empty_file.clone(); MAX_MANIFEST_FILES + 1],
        };
        let err = ensure_chunk_manifest_decoded_counts(&over)
            .expect_err("one past the production file cap is refused")
            .to_string();
        assert!(err.contains("file entry count 262145"), "{err}");
        assert!(err.contains("maximum of 262144"), "{err}");

        let mut at_cap_file = empty_file.clone();
        at_cap_file.chunks = vec![empty_chunk.clone(); MAX_MANIFEST_CHUNKS];
        let at_cap = SophonChunkManifest {
            chunk_files: vec![at_cap_file],
        };
        assert!(ensure_chunk_manifest_decoded_counts(&at_cap).is_ok());
        let mut over_file = empty_file;
        over_file.chunks = vec![empty_chunk; MAX_MANIFEST_CHUNKS + 1];
        let over = SophonChunkManifest {
            chunk_files: vec![over_file],
        };
        let err = ensure_chunk_manifest_decoded_counts(&over)
            .expect_err("one past the production chunk cap is refused")
            .to_string();
        assert!(err.contains("chunk entry count 1048577"), "{err}");
        assert!(err.contains("maximum of 1048576"), "{err}");
    }

    /// The tenth byte of a varint contributes its lowest bit at shift 63, not
    /// at shift 0: masking without the shift would read a length near 2^63
    /// as a handful of bytes and let the walk continue inside a payload the
    /// decoder never treats as that slice. A length built from such a varint
    /// runs past the buffer, so the walk stops and the decoder reports the
    /// bytes.
    #[test]
    fn a_tenth_varint_byte_lands_at_shift_sixty_three() {
        // Low seven bits set (5), the next eight bytes inert continuations,
        // and a tenth byte of 0x01: the value is (1 << 63) | 5.
        let mut raw = vec![0x85];
        raw.extend(std::iter::repeat_n(0x80, 8));
        raw.push(0x01);
        let mut pos = 0;
        assert_eq!(
            read_wire_varint(&raw, &mut pos),
            Some((1u64 << 63) | 5),
            "the tenth byte's bit lands at shift 63"
        );
        assert_eq!(pos, raw.len());

        // Higher bits in the tenth byte are masked away, leaving the same
        // value: they would overflow the `u64` if they landed anywhere.
        let mut raw = vec![0x85];
        raw.extend(std::iter::repeat_n(0x80, 8));
        raw.push(0x7f);
        let mut pos = 0;
        assert_eq!(read_wire_varint(&raw, &mut pos), Some((1u64 << 63) | 5));

        // As a field length the value stops the walk quietly (the decoder
        // then refuses the bytes) instead of slicing a short payload out of
        // the bytes that follow and counting inside it.
        let mut raw = vec![0x0a]; // field 1, length-delimited
        raw.push(0x85);
        raw.extend(std::iter::repeat_n(0x80, 8));
        raw.push(0x01);
        raw.extend_from_slice(&[0x12, 0x00, 0x12, 0x00, 0x12, 0x00]);
        assert!(
            ensure_chunk_manifest_entry_counts_with_caps(&raw, 8, 1).is_ok(),
            "the huge length stops the walk and defers to the decoder"
        );
        assert!(
            SophonChunkManifest::decode(&raw[..]).is_err(),
            "and the decoder does refuse those bytes"
        );
    }

    /// A ten-byte varint whose first byte carries `first`'s low bits, whose
    /// middle bytes carry no bits, and whose tenth byte is `tenth`, built to
    /// place a chosen byte at the overflow position.
    fn ten_byte_varint(first: u8, tenth: u8) -> Vec<u8> {
        let mut raw = vec![first];
        raw.extend(std::iter::repeat_n(0x80, 8));
        raw.push(tenth);
        raw
    }

    /// Counting stops at the first malformed field: entries behind it are
    /// never counted, however far past a cap they would run, and the walk
    /// itself reports nothing — the decoder that runs next refuses the bytes,
    /// with the one error wording for undecodable input. Entries counted
    /// before the malformed field were already checked, so a body past its
    /// cap there is refused on the count before the bad field is reached.
    #[test]
    fn counting_stops_at_a_malformed_field_and_the_decoder_reports_it() {
        let mut stray_end_group = Vec::new();
        wire_varint((99 << 3) | 4, &mut stray_end_group);
        let mut huge_length = vec![0x0a]; // field 1, length-delimited
        wire_varint(1 << 60, &mut huge_length);
        let malformed_prefixes: Vec<Vec<u8>> = vec![
            vec![0x0f],      // field 1, reserved wire type 7
            vec![0x0e],      // field 1, reserved wire type 6
            vec![0x00],      // field number zero
            stray_end_group, // an end group with no open group
            huge_length,     // a length running past the buffer
        ];
        for prefix in &malformed_prefixes {
            // Each prefix stops the walk at its own last byte, so the file
            // entries appended here are never reached by the walk, and the
            // decoder refuses the bytes at the same field.
            let mut raw = prefix.clone();
            wire_len_field(1, &[], &mut raw);
            wire_len_field(1, &[], &mut raw);
            assert!(
                ensure_chunk_manifest_entry_counts_with_caps(&raw, 1, 8).is_ok(),
                "malformed prefix {prefix:02x?} stops counting and defers \
                 to the decoder"
            );
            assert!(
                SophonChunkManifest::decode(&raw[..]).is_err(),
                "the decoder refuses bytes behind malformed prefix {prefix:02x?}"
            );
        }

        // Fields cut off by the end of the buffer stop the walk the same
        // way, with the decoder refusing them.
        for truncated in [&[0x08, 0x80][..], &[0x09, 0x01, 0x02][..]] {
            assert!(
                ensure_chunk_manifest_entry_counts_with_caps(truncated, 1, 8).is_ok(),
                "a field cut off at {truncated:02x?} stops the walk"
            );
            assert!(
                SophonChunkManifest::decode(truncated).is_err(),
                "and the decoder refuses it"
            );
        }

        let mut raw = file_bomb_raw(2);
        raw.push(0x0f);
        assert_eq!(
            ensure_chunk_manifest_entry_counts_with_caps(&raw, 1, 8),
            Err(EntryCountError::FilesExceeded { count: 2, max: 1 }),
            "entries counted before the malformed field are already checked"
        );
        assert!(SophonChunkManifest::decode(&raw[..]).is_err());
    }

    /// Fields inside a skipped group are skipped, not counted: the decoder
    /// skips the group's contents too. Entries behind the group are the
    /// counted ones, and the decoded value agrees about which they are.
    #[test]
    fn fields_inside_a_skipped_group_are_not_counted_but_following_ones_are() {
        let mut inside = Vec::new();
        for _ in 0..3 {
            wire_len_field(2, &[], &mut inside);
        }
        let mut file = Vec::new();
        wire_group(99, &inside, &mut file);
        for _ in 0..2 {
            wire_len_field(2, &[], &mut file);
        }
        let mut raw = Vec::new();
        wire_len_field(1, &file, &mut raw);
        assert!(
            ensure_chunk_manifest_entry_counts_with_caps(&raw, 8, 2).is_ok(),
            "only the two chunks behind the group are counted"
        );
        assert_eq!(
            ensure_chunk_manifest_entry_counts_with_caps(&raw, 8, 1),
            Err(EntryCountError::ChunksExceeded { count: 2, max: 1 }),
            "and both of them are"
        );
        let decoded =
            SophonChunkManifest::decode(&raw[..]).expect("the decoder skips the group too");
        assert_eq!(decoded.chunk_files[0].chunks.len(), 2);
    }

    /// A group closes by depth, not by matching its end tag to its start
    /// tag, and nesting depth is not bounded: a mismatched end group and
    /// groups nested far deeper than a recursive skip would follow both
    /// resume the walk, so entries behind them are counted. The decoder
    /// refuses both shapes, so counting them can only refuse malformed
    /// input on the count first, never under-count decodable input.
    #[test]
    fn counting_resumes_behind_mismatched_and_deeply_nested_groups() {
        let mut file = Vec::new();
        wire_varint((99 << 3) | 3, &mut file); // start group 99
        wire_varint((98 << 3) | 4, &mut file); // end group 98: no match
        for _ in 0..2 {
            wire_len_field(2, &[], &mut file);
        }
        let mut raw = Vec::new();
        wire_len_field(1, &file, &mut raw);
        assert_eq!(
            ensure_chunk_manifest_entry_counts_with_caps(&raw, 8, 1),
            Err(EntryCountError::ChunksExceeded { count: 2, max: 1 }),
            "the mismatched end group closed the group for counting"
        );
        assert!(
            SophonChunkManifest::decode(&raw[..]).is_err(),
            "and the decoder refuses the mismatched tag"
        );

        let mut file = Vec::new();
        for _ in 0..150 {
            wire_varint((99 << 3) | 3, &mut file);
        }
        for _ in 0..150 {
            wire_varint((99 << 3) | 4, &mut file);
        }
        for _ in 0..2 {
            wire_len_field(2, &[], &mut file);
        }
        let mut raw = Vec::new();
        wire_len_field(1, &file, &mut raw);
        assert_eq!(
            ensure_chunk_manifest_entry_counts_with_caps(&raw, 8, 1),
            Err(EntryCountError::ChunksExceeded { count: 2, max: 1 }),
            "counting resumes behind groups nested 150 deep"
        );
        assert!(
            SophonChunkManifest::decode(&raw[..]).is_err(),
            "and the decoder refuses nesting that deep"
        );
    }

    /// A varint whose tenth byte carries bits beyond shift 63 is masked by
    /// the walk — only the lowest bit lands — instead of being refused
    /// there. Where the masked value still names something the walk can
    /// step over (a short length, a discarded varint value, a tag), counting
    /// continues into the entries behind it; where the lowest bit lands at
    /// shift 63 the value is enormous and the walk stops on its bounds
    /// check instead. The decoder refuses every overflow spelling, so what
    /// changes with the masking is only whether an over-cap body behind one
    /// is reported as a count refusal or left to the decoder's refusal.
    /// Tenth bytes of zero or one carry no bits beyond shift 63, and those
    /// spellings decode exactly as they walk.
    #[test]
    fn the_walk_continues_past_an_overflow_varint_it_masks() {
        // As a length: tenth byte 0x02 masks to no bit at shift 63, so the
        // length is the low bits alone — here zero, an empty file entry —
        // and the file entries behind it are counted.
        let mut raw = vec![0x0a];
        raw.extend(ten_byte_varint(0x80, 0x02));
        wire_len_field(1, &[], &mut raw);
        wire_len_field(1, &[], &mut raw);
        assert_eq!(
            ensure_chunk_manifest_entry_counts_with_caps(&raw, 1, 8),
            Err(EntryCountError::FilesExceeded { count: 2, max: 1 }),
            "the masked zero length steps over one entry and counting continues"
        );
        assert!(
            SophonChunkManifest::decode(&raw[..]).is_err(),
            "and the decoder refuses the overflow length"
        );

        // As a tag: the masked value is the tag, so a tenth byte of 0x02
        // over the low bits of field 1, length-delimited, walks as that
        // field and counts it.
        let mut raw = ten_byte_varint(0x8a, 0x02);
        raw.push(0x00);
        wire_len_field(1, &[], &mut raw);
        assert_eq!(
            ensure_chunk_manifest_entry_counts_with_caps(&raw, 1, 8),
            Err(EntryCountError::FilesExceeded { count: 2, max: 1 }),
            "the masked tag walks as a file entry and counting continues"
        );
        assert!(
            SophonChunkManifest::decode(&raw[..]).is_err(),
            "and the decoder refuses the overflow tag"
        );

        // As a discarded varint value: the masked value is thrown away, so
        // any terminal overflow byte steps over it the same way.
        let mut raw = Vec::new();
        wire_varint(99 << 3, &mut raw); // field 99, wire type 0
        raw.extend(ten_byte_varint(0x87, 0x02));
        wire_len_field(1, &[], &mut raw);
        wire_len_field(1, &[], &mut raw);
        assert_eq!(
            ensure_chunk_manifest_entry_counts_with_caps(&raw, 1, 8),
            Err(EntryCountError::FilesExceeded { count: 2, max: 1 }),
            "the masked value is discarded and counting continues"
        );
        assert!(
            SophonChunkManifest::decode(&raw[..]).is_err(),
            "and the decoder refuses the overflow value"
        );

        // With the lowest bit set the masked value at shift 63 is enormous:
        // as a length it runs past the buffer and the walk stops there,
        // leaving the refusal to the decoder as usual.
        let mut raw = vec![0x0a];
        raw.extend(ten_byte_varint(0x80, 0x03));
        wire_len_field(1, &[], &mut raw);
        assert!(
            ensure_chunk_manifest_entry_counts_with_caps(&raw, 1, 8).is_ok(),
            "the masked huge length stops the walk on its bounds check"
        );
        assert!(
            SophonChunkManifest::decode(&raw[..]).is_err(),
            "and the decoder refuses the overflow length"
        );

        // A tenth byte with its continuation bit set is not masked at all:
        // the varint is longer than ten bytes and the walk stops there.
        let mut raw = Vec::new();
        wire_varint(99 << 3, &mut raw); // field 99, wire type 0
        let mut eleven = ten_byte_varint(0x87, 0x80);
        eleven.push(0x01);
        raw.extend(eleven);
        wire_len_field(1, &[], &mut raw);
        wire_len_field(1, &[], &mut raw);
        assert!(
            ensure_chunk_manifest_entry_counts_with_caps(&raw, 1, 8).is_ok(),
            "an eleven-byte value stops the walk"
        );
        assert!(
            SophonChunkManifest::decode(&raw[..]).is_err(),
            "and the decoder refuses it"
        );

        // Tenth bytes of zero or one are the overflow-free spellings: a
        // ten-byte padded zero length walks and decodes as an empty entry.
        let mut raw = vec![0x0a];
        raw.extend(ten_byte_varint(0x80, 0x00));
        wire_len_field(1, &[], &mut raw);
        assert!(ensure_chunk_manifest_entry_counts_with_caps(&raw, 2, 8).is_ok());
        let decoded =
            SophonChunkManifest::decode(&raw[..]).expect("the padded length decodes normally");
        assert_eq!(decoded.chunk_files.len(), 2);
    }
}
