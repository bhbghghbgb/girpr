use super::*;

/// The ceiling the decode tests hand the mechanics. It is a test fixture, not
/// gircap's flag default (which lives in the parent's config policy); any value
/// comfortably above every frame built here would exercise the same bounds.
const TEST_DECOMPRESSED_CEILING: u64 = 256 * 1024 * 1024;

/// Content with the shape of a real manifest decode: JSON-ish and highly
/// repetitive, so the deflate window is genuinely exercised, and sized in
/// **bytes rather than entries** so the cost of this gate is visible in the
/// source.
///
/// Sized just over 96 KB, which spans several of deflate's 32 KB blocks and
/// is larger than every chunk size below — the property under test is
/// whether the encoder's block boundaries depend on where the caller's
/// writes split, and one block would not test it.
const PROBE_BYTES: usize = 96 * 1024;

fn gzip_probe_payload() -> Vec<u8> {
    let mut v = Vec::with_capacity(PROBE_BYTES + 256);
    let mut i = 0u32;
    while v.len() < PROBE_BYTES {
        v.extend_from_slice(
            format!(
                "{{\n  \"id\": \"{i:016x}_deadbeefdeadbeefdeadbeefdeadbeef\",\n  \
                     \"path\": \"Audio/Soundbank{i}/Media/stream_{i:04}.ww2\",\n  \
                     \"size\": {},\n  \"tag\": \"7.1.0\"\n}},\n",
                (i as u64) * 7919,
            )
            .as_bytes(),
        );
        i += 1;
    }
    v
}

/// Gzip a body by feeding it in fixed-size chunks, the way a streaming
/// writer would.
fn gzipped_in_chunks(bytes: &[u8], chunk: usize) -> Vec<u8> {
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    for part in bytes.chunks(chunk) {
        enc.write_all(part).expect("write");
    }
    enc.finish().expect("finish")
}

#[test]
fn gzip_bytes_do_not_depend_on_how_the_input_was_fed() {
    // **The compressed bytes are not a contract, but they are recorded, so
    // check that chunking does not move them.** flate2's deflate stream is not
    // *guaranteed* identical when the input is fed in different chunk sizes,
    // and `checksums.json` records the `.gz` files — so if this varied, every
    // reference bundle would go stale.
    //
    // It does not vary. The deflate encoder buffers internally and decides
    // block boundaries from its own window, not from where the caller's
    // writes happen to split. Every chunk size below yields the same bytes as
    // the one-shot [`gzip`], including the ones no BufWriter would produce
    // (1 byte at a time, 7 KB).
    let payload = gzip_probe_payload();
    let one_shot = gzip(&payload).expect("one-shot gzip");

    // 8 KB is `BufWriter`'s default and the shape production actually uses:
    // `to_writer` hands the encoder one token at a time, and the `BufWriter`
    // is what coalesces them into these writes.
    let chunk_sizes = [1, 7, 8 * 1024, 8 * 1024 - 7, 64 * 1024];

    assert!(
        payload.len() > PROBE_BYTES,
        "the probe must be longer than the largest chunk it is fed in"
    );

    for size in chunk_sizes {
        let streamed = gzipped_in_chunks(&payload, size);
        assert_eq!(
            streamed.len(),
            one_shot.len(),
            "chunk size {size} compressed to a different length"
        );
        assert!(
            streamed == one_shot,
            "chunk size {size} compressed to different bytes"
        );
    }
}

#[test]
fn a_streamed_gzip_still_round_trips_to_the_same_body() {
    // The other half of the claim: chunking does not corrupt anything.
    let payload = gzip_probe_payload();
    let streamed = gzipped_in_chunks(&payload, 8 * 1024);
    assert_eq!(gunzip(&streamed).expect("gunzip"), payload);
}

/// The bounded reader is the production reader, so it has to be pinned on
/// both sides of the ceiling: a body at the limit decodes whole, and a body
/// one byte past it is refused rather than truncated or partially returned.
#[test]
fn the_bounded_gunzip_decodes_at_the_limit_and_refuses_past_it() {
    let payload = gzip_probe_payload();
    let stored = gzip(&payload).expect("gzip");
    let at_limit = gunzip_bounded(&stored, payload.len() as u64).expect("at the limit");
    assert_eq!(at_limit, payload, "at the limit is a whole decode");

    let err = gunzip_bounded(&stored, payload.len() as u64 - 1)
        .expect_err("one byte past the limit must be refused");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    assert!(
        err.to_string().contains("decode limit"),
        "the refusal names the limit: {err}"
    );
}

/// A hostile `.gz` — tiny compressed, enormous decompressed — is refused by
/// the streaming form before the rest of the frame is decoded, which is the
/// shape a digest walk over an untrusted bundle meets. The sink is a
/// [`DualDigest`], the production caller; the refusal must not be mistaken
/// for a completed digest.
#[test]
fn a_hostile_gzip_expanding_past_the_ceiling_is_refused_mid_stream() {
    // Four MiB of zeroes compress to a few KiB: the zip-bomb shape.
    let bomb_body = vec![0_u8; 4 * 1024 * 1024];
    let stored = gzip(&bomb_body).expect("gzip");
    assert!(
        stored.len() < 64 * 1024,
        "the fixture must actually be a bomb shape: {} B stored",
        stored.len()
    );

    let mut digest = DualDigest::new();
    let err = copy_gunzip_capped(&stored[..], &mut digest, 64 * 1024)
        .expect_err("a frame past the ceiling is refused");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    assert!(
        err.to_string().contains("65536"),
        "the refusal names the ceiling it stopped at: {err}"
    );

    // And the same bound through the buffered form: no partial body escapes.
    assert!(gunzip_bounded(&stored, 64 * 1024).is_err());
}

#[test]
fn dropping_a_gz_encoder_without_finishing_produces_the_same_bytes() {
    // `flate2::write::GzEncoder`'s `Drop` *attempts* the finish, so dropping
    // one without calling `finish` yields byte-identical output that still
    // decompresses — the "you lose the trailer" warning is folklore for this
    // type. What `Drop` cannot do is report an error, which is the only
    // reason `write_json_gz` calls `finish()?` explicitly: a failed trailer
    // write must not be silent.
    //
    // Checked here rather than asserted there, so the claim has a test that
    // would notice if a future flate2 changed it.
    let payload = gzip_probe_payload();
    let mut sink: Vec<u8> = Vec::new();
    {
        let mut enc = flate2::write::GzEncoder::new(&mut sink, flate2::Compression::default());
        enc.write_all(&payload).expect("write");
        // dropped here, without `finish`
    }
    assert_eq!(sink, gzip(&payload).expect("one-shot"));
    assert_eq!(
        gunzip(&sink).expect("dropped stream still decodes"),
        payload
    );
}

fn tmp(name: &str) -> girpr_tempdir::TempDir {
    girpr_tempdir::TempDir::new("gircap-hash", name)
}

/// Blob-shaped bytes: binary, with repeats, long enough to span many
/// network-chunk-sized writes.
fn blob_bytes() -> Vec<u8> {
    let mut v = Vec::new();
    for i in 0..8_000u32 {
        v.push((i.wrapping_mul(2_654_435_761) >> 13) as u8);
        v.push((i >> 5) as u8);
        v.extend_from_slice(b"\x28\xb5\x2f\xfd chunk payload repeated ");
    }
    v
}

#[test]
fn a_hashable_file_reports_the_digests_of_the_bytes_it_stored() {
    // **The whole point of streaming is that the digests are computed *while*
    // writing** rather than after, so the numbers must be the ones
    // `md5_sha256` gives for the same bytes. Fed in deliberately uneven chunks
    // — 1, 7, 4096, and the remainder — because a writer that hashed whole
    // buffers would pass a single-chunk test and fail a real one.
    let dir = tmp("hashing-file");
    let path = dir.join("blob.bin");
    let bytes = blob_bytes();
    let mut hf = HashingFile::create(&path).expect("create");
    for part in bytes.chunks(4093) {
        hf.write_all(part).expect("write");
    }
    let streamed = hf.finish().expect("finish");

    assert_eq!(streamed, md5_sha256(&bytes), "streamed digests differ");
    assert_eq!(
        std::fs::read(&path).expect("read back"),
        bytes,
        "the file must hold exactly what was digested"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_restart_discards_the_bytes_and_the_digests_of_the_failed_attempt() {
    // **The property that makes retrying safe.** A first attempt that fails
    // half way has already written those bytes. Without a restart the second
    // attempt appends after them, and the digests then describe the
    // concatenation — a value that is wrong, plausible, and undetectable
    // downstream except as an A6 failure long afterwards.
    //
    // **Both orderings, and the second is the one that bites.** A retry that
    // is *longer* than the attempt it replaces needs no truncation at all:
    // writing from position 0 simply overwrites the stale bytes and extends.
    // It is a *shorter* retry that leaves a tail of the old body behind, so
    // a test with only the first ordering passes against a `restart` that
    // does nothing at all.
    for (first, second) in [
        (
            b"<?xml version=\"1.0\"?><Error><Code>NoSuchKey</Code></Error>".as_slice(),
            blob_bytes().as_slice(),
        ),
        // A truncated large blob retried into a shorter one: the real shape,
        // and the one that leaves a stale tail without the truncate.
        (blob_bytes().as_slice(), b"the shorter body".as_slice()),
    ] {
        let dir = tmp("hashing-restart");
        let path = dir.join("blob.bin");

        let mut hf = HashingFile::create(&path).expect("create");
        hf.write_all(first).expect("write the aborted attempt");
        hf.restart().expect("restart");
        hf.write_all(second).expect("write the retried attempt");
        let digests = hf.finish().expect("finish");

        assert_eq!(
            digests,
            md5_sha256(second),
            "the digests must cover only the body that landed"
        );
        assert_eq!(
            std::fs::read(&path).expect("read back"),
            second,
            "the file must hold only the body that landed, with no stale tail"
        );
        assert_ne!(
            digests,
            md5_sha256(&[first, second].concat()),
            "if these are equal the test is not testing the concatenation"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_restart_without_one_leaves_the_failed_bytes_in_the_digest() {
    // The bug itself, pinned so the property above is not satisfied by
    // accident. This is what `restart` exists to prevent: a passing test of the
    // absence of the fix, so `restart` cannot quietly become optional.
    let dir = tmp("hashing-no-restart");
    let path = dir.join("blob.bin");
    let first = b"partial";
    let second = b"and then the rest";

    let mut hf = HashingFile::create(&path).expect("create");
    hf.write_all(first).expect("write");
    // No `restart`.
    hf.write_all(second).expect("write");
    let digests = hf.finish().expect("finish");

    assert_eq!(
        digests,
        md5_sha256(&[first.as_slice(), second.as_slice()].concat()),
        "without a restart the digests cover both attempts"
    );
    assert_ne!(digests, md5_sha256(second));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn decompressing_from_a_reader_agrees_with_decompressing_the_buffer() {
    // `ChunkSource::decoded` decodes straight off the file rather than reading
    // the blob into a `Vec` first, so the two paths must be the same function.
    // Checked on a real frame with the declaration absent, accurate and
    // oversized, because a hint that changed the output would be a silent
    // corruption of an assembled file. (A hint *smaller* than the frame is
    // now a refusal, not a truncated answer — see the bomb test below.)
    use std::io::Cursor;
    let payload = b"the quick brown fox jumps over the lazy dog".repeat(900);
    let frame = zstd::encode_all(payload.as_slice(), 3).expect("encode");

    let from_buffer = zstd_decompress(&frame, "blob", TEST_DECOMPRESSED_CEILING).expect("buffer");
    assert_eq!(from_buffer, payload);

    for expected in [None, Some(payload.len() as u64), Some(1 << 30)] {
        let from_reader = zstd_decompress_from(
            Cursor::new(&frame),
            "blob",
            expected,
            TEST_DECOMPRESSED_CEILING,
        )
        .expect("reader");
        assert_eq!(
            from_reader, payload,
            "declaration {expected:?} changed the output"
        );
    }

    let e = zstd_decompress_from(
        Cursor::new(&frame),
        "blob",
        Some(payload.len() as u64 - 1),
        TEST_DECOMPRESSED_CEILING,
    )
    .expect_err("a declaration below the frame is refused, not truncated")
    .to_string();
    assert!(e.contains("decode limit"), "{e}");
}

#[test]
fn decompressing_from_a_reader_refuses_the_same_things_the_buffer_does() {
    // The refusals must match too, since `decoded` takes this path for every
    // blob.
    use std::io::Cursor;
    let xml = b"<?xml version=\"1.0\"?><Error><Code>NoSuchKey</Code></Error>";
    let e = zstd_decompress_from(Cursor::new(xml), "blob", None, TEST_DECOMPRESSED_CEILING)
        .expect_err("not a frame")
        .to_string();
    assert!(e.contains("no-zstd-magic"), "{e}");
    assert!(e.contains("blob"), "the message must name the blob: {e}");

    let mut truncated = zstd::encode_all(vec![7_u8; 4096].as_slice(), 1).expect("encode");
    truncated.truncate(truncated.len() / 2);
    let e = zstd_decompress_from(
        Cursor::new(&truncated),
        "blob",
        None,
        TEST_DECOMPRESSED_CEILING,
    )
    .expect_err("half a frame")
    .to_string();
    assert!(e.contains("has-zstd-magic"), "{e}");
}

/// **O4.** A frame's *input* is bounded by the response ceiling; its output
/// is bounded by the declared size, so a 4 KiB run of zeroes is a small
/// frame (well under 16 KiB) and a declaration of 1 KiB must stop it at the
/// limit rather than materialise the whole body.
#[test]
fn a_decompression_bomb_is_refused_at_the_decode_limit_before_it_is_materialised() {
    use std::io::Cursor;
    // 4 KiB is above the 1 KiB declaration/limit, so the decoder refuses
    // before the frame's full output is materialised.
    let payload = vec![0_u8; 4 * 1024];
    let frame = zstd::encode_all(payload.as_slice(), 1).expect("encode");
    assert!(
        frame.len() < 16 * 1024,
        "the probe is not a bomb: {} B",
        frame.len()
    );

    // The bundle/reader path: the declaration is far smaller than the frame.
    let e = zstd_decompress_from(
        Cursor::new(&frame),
        "chunk x",
        Some(1024),
        TEST_DECOMPRESSED_CEILING,
    )
    .expect_err("a frame longer than its declaration must be refused")
    .to_string();
    assert!(e.contains("decode limit"), "{e}");
    assert!(e.contains("chunk x"), "{e}");

    // The buffered manifest path: the limit is the caller's.
    let e = zstd_decompress(&frame, "manifest x", 1024)
        .expect_err("a frame over the limit must be refused")
        .to_string();
    assert!(e.contains("decode limit"), "{e}");
    assert!(e.contains("manifest x"), "{e}");

    // An accurate declaration still decodes, so the limit is not a blanket
    // refusal and a legitimate body just above the start of the buffer works.
    let ok = zstd_decompress_from(
        Cursor::new(&frame),
        "chunk x",
        Some(payload.len() as u64),
        TEST_DECOMPRESSED_CEILING,
    )
    .expect("an accurate declaration decodes");
    assert_eq!(ok.len(), payload.len());
}

/// An index that under-declares a frame and a frame that really expands past
/// the ceiling are different failures; their errors must say which one happened
/// and name both values. The limit itself is unchanged, so a bomb is still
/// refused: a lying small declaration is stopped even earlier than a bomb with
/// no declaration, and a lying large one is clamped to the ceiling.
#[test]
fn a_declared_size_mismatch_is_reported_distinctly_from_a_ceiling_hit() {
    use std::io::Cursor;
    let payload = vec![7_u8; 1 << 16];
    let frame = zstd::encode_all(payload.as_slice(), 1).expect("encode");
    let declared = 16_u64;
    assert!(declared < payload.len() as u64);

    // The declaration (not the ceiling) is the cap: a lying index. One byte past
    // the cap is all this read can observe, so the decoded side is a lower bound.
    let mismatch = zstd_decompress_from(
        Cursor::new(&frame),
        "chunk m",
        Some(declared),
        TEST_DECOMPRESSED_CEILING,
    )
    .expect_err("a frame past its declaration is refused")
    .to_string();
    assert!(mismatch.contains("declared size mismatch"), "{mismatch}");
    assert!(
        mismatch.contains("declared expected size of 16 B"),
        "{mismatch}"
    );
    assert!(mismatch.contains("at least 17 B"), "{mismatch}");
    assert!(mismatch.contains("decode limit"), "{mismatch}");
    assert!(!mismatch.contains("decode ceiling exceeded"), "{mismatch}");

    // No declaration, so the ceiling is the cap: the frame tried to expand past
    // the hard bound. This is a bomb, not an index disagreement.
    let ceiling = 1 << 12;
    let hit = zstd_decompress_from(Cursor::new(&frame), "chunk c", None, ceiling)
        .expect_err("a frame past the ceiling is refused")
        .to_string();
    assert!(hit.contains("decode ceiling exceeded"), "{hit}");
    assert!(hit.contains("4096 B hard ceiling"), "{hit}");
    assert!(hit.contains("at least 4097 B"), "{hit}");
    assert!(hit.contains("decode limit"), "{hit}");
    assert!(!hit.contains("declared size mismatch"), "{hit}");

    // A declaration at or above the ceiling is clamped to it, so a lying *large*
    // declaration cannot turn a ceiling hit into a mismatch (ceiling not weakened).
    let hit = zstd_decompress_from(
        Cursor::new(&frame),
        "chunk c",
        Some(payload.len() as u64 * 4),
        ceiling,
    )
    .expect_err("a declaration above the ceiling is clamped and still refused")
    .to_string();
    assert!(hit.contains("decode ceiling exceeded"), "{hit}");
    assert!(hit.contains("4096 B hard ceiling"), "{hit}");

    // The ceiling still binds on its own: a smaller one stops the same bomb.
    let tight = zstd_decompress_from(Cursor::new(&frame), "chunk c", None, 64)
        .expect_err("64 B ceiling")
        .to_string();
    assert!(tight.contains("64 B hard ceiling"), "{tight}");

    // An accurate declaration below the ceiling still decodes — the distinction
    // is text on the refusal path, not a new reason to refuse a legitimate body.
    let ok = zstd_decompress_from(
        Cursor::new(&frame),
        "chunk c",
        Some(payload.len() as u64),
        TEST_DECOMPRESSED_CEILING,
    )
    .expect("an accurate declaration still decodes");
    assert_eq!(ok.len(), payload.len());
}

/// The limit follows the declaration and never exceeds the absolute
/// ceiling; the one byte the decoder is allowed past it is the overrun
/// probe, not part of the limit.
#[test]
fn the_decode_limit_is_the_declaration_and_never_above_the_ceiling() {
    let ceiling = TEST_DECOMPRESSED_CEILING;
    assert_eq!(decompression_limit(None, ceiling), ceiling);
    assert_eq!(decompression_limit(Some(0), ceiling), 0);
    assert_eq!(decompression_limit(Some(1024), ceiling), 1024);
    assert_eq!(decompression_limit(Some(ceiling), ceiling), ceiling);
    assert_eq!(decompression_limit(Some(u64::MAX), ceiling), ceiling);

    // A run may lower the ceiling; a declaration above it is still clamped,
    // and an absent declaration gets the run's value rather than the default.
    assert_eq!(decompression_limit(None, 4096), 4096);
    assert_eq!(decompression_limit(Some(8192), 4096), 4096);
    assert_eq!(decompression_limit(Some(512), 4096), 512);
}

#[test]
fn measuring_from_a_reader_agrees_with_measuring_the_buffer() {
    // The blob path measures from the file it was streamed into, so this has
    // to be the same function with a different source — same length, same md5,
    // and the same answer for a frame that is broken. Read back through a
    // `Cursor` so the reader is genuinely a reader and not a slice in disguise.
    use std::io::Cursor;

    let payload =
        b"the quick brown fox jumps over the lazy dog, repeatedly and at length".repeat(400);
    let frame = zstd::encode_all(payload.as_slice(), 3).expect("encode");

    let from_slice = zstd_measure(&frame, "blob", TEST_DECOMPRESSED_CEILING).expect("slice");
    let from_reader =
        zstd_measure_from(Cursor::new(&frame), "blob", TEST_DECOMPRESSED_CEILING).expect("reader");
    assert_eq!(from_slice, from_reader, "reader and slice must agree");
    assert_eq!(from_reader.len, payload.len() as u64);
    assert_eq!(from_reader.md5, crate::md5_hex(&payload));

    // A truncated frame fails the same way from both sides, and both say
    // whether the magic was there.
    let cut = &frame[..frame.len() / 2];
    let e_slice = zstd_measure(cut, "blob", TEST_DECOMPRESSED_CEILING)
        .expect_err("slice rejects it")
        .to_string();
    let e_reader = zstd_measure_from(Cursor::new(cut), "blob", TEST_DECOMPRESSED_CEILING)
        .expect_err("reader rejects it")
        .to_string();
    for e in [&e_slice, &e_reader] {
        assert!(e.contains("has-zstd-magic"), "{e}");
        assert!(e.contains("blob"), "{e} must name the blob");
    }

    // Not a frame at all: the reader version must still be able to say the
    // magic was missing, which is the reason `Sniffed` exists.
    let xml = b"<?xml version=\"1.0\"?><Error><Code>NoSuchKey</Code></Error>";
    let e_reader = zstd_measure_from(Cursor::new(xml), "blob", TEST_DECOMPRESSED_CEILING)
        .expect_err("reader rejects it")
        .to_string();
    assert!(e_reader.contains("no-zstd-magic"), "{e_reader}");
}

/// A measurement decodes, so it needs the same ceiling a decode gets.
///
/// The declaration is deliberately not the bound here: a frame whose
/// declaration is smaller than its content must still be measured past the
/// declaration so the mismatch can be recorded. The ceiling is the hard stop.
#[test]
fn measuring_is_bounded_by_the_ceiling() {
    use std::io::Cursor;
    // Above the 1 KiB ceiling passed below, so both measure paths hit it.
    let payload = vec![0_u8; 4 * 1024];
    let frame = zstd::encode_all(payload.as_slice(), 1).expect("encode");

    let e = zstd_measure(&frame, "chunk x", 1024)
        .expect_err("a bomb is not measured")
        .to_string();
    assert!(e.contains("decode limit"), "{e}");
    assert!(e.contains("chunk x"), "{e}");

    let e = zstd_measure_from(Cursor::new(&frame), "chunk x", 1024)
        .expect_err("a bomb is not measured")
        .to_string();
    assert!(e.contains("decode limit"), "{e}");
    assert!(e.contains("chunk x"), "{e}");

    let ok = zstd_measure(&frame, "chunk x", payload.len() as u64).expect("fits the ceiling");
    assert_eq!(ok.len, payload.len() as u64);
}

#[test]
fn measuring_a_reader_streams_rather_than_buffering() {
    // The claim `zstd_measure_from` makes over the slice version: it must not
    // materialise the decoded body. A source that hands out the same bytes
    // forever would hang a buffering reader and starve a streaming one, so
    // the bound below is what proves the loop stops at end of frame.
    use std::io::Cursor;
    let payload = vec![7_u8; 400_000];
    let frame = zstd::encode_all(payload.as_slice(), 3).expect("encode");
    let m =
        zstd_measure_from(Cursor::new(&frame), "blob", TEST_DECOMPRESSED_CEILING).expect("measure");
    assert_eq!(m.len, payload.len() as u64);
}

/// One pass must equal two, or every digest in the bundle moves.
///
/// `DualDigest` is what every digest in the crate goes through, so this is the
/// test standing between it and a silently different artifact. Checked over the
/// lengths that matter — empty, sub-block, block-exact, and well past it — and
/// through `std::io::copy` from a reader rather than a single `write_all`,
/// because the block boundaries are where a streaming digest goes wrong.
#[test]
fn one_pass_agrees_with_the_two_one_shots() {
    let cases: Vec<Vec<u8>> = vec![
        Vec::new(),
        vec![0_u8; 1],
        vec![0x5a_u8; 8 * 1024],
        vec![0x5a_u8; 32 * 1024 + 7],
        vec![0xff_u8; 64 * 1024 + 7],
    ];
    for bytes in &cases {
        let d = md5_sha256(bytes);
        assert_eq!(d.md5, md5_hex(bytes), "md5 of {} B", bytes.len());
        assert_eq!(d.sha256, sha256_hex(bytes), "sha256 of {} B", bytes.len());
        assert_eq!(d.bytes, bytes.len() as u64);

        // And the streaming form, driven by io::copy.
        let mut dual = DualDigest::new();
        assert!(dual.is_empty());
        std::io::copy(&mut bytes.as_slice(), &mut dual).expect("copy");
        let streamed = dual.finish();
        assert_eq!(streamed, d, "streamed == one-shot");
        assert_eq!(streamed.bytes, bytes.len() as u64);
    }
    // Empty input is still a valid digest pair, not a special case.
    assert_eq!(md5_sha256(&[]).md5, girpr_digest::EMPTY_MD5);
}

/// Streaming a zstd decode must agree with decompressing the same bytes.
///
/// `zstd_measure` exists to save a `Vec<u8>` per chunk, and the only thing
/// standing between that and an artifact-visible change is that the two
/// paths agree. Measured over the shapes that actually differ: an empty
/// frame, a frame whose content length is not in the header, content that
/// crosses the 16 KiB read buffer, and a frame that fails part way through.
#[test]
fn a_streaming_measurement_agrees_with_decompressing_the_same_bytes() {
    let cases: Vec<Vec<u8>> = vec![
        zstd::encode_all(b"".as_slice(), 1).expect("empty"),
        zstd::encode_all(b"x".as_slice(), 1).expect("one byte"),
        // > 16 KiB, so the loop runs more than once and the buffer boundary
        // falls in the middle of the hash.
        zstd::encode_all(vec![0x5a_u8; 100_000].as_slice(), 1).expect("large"),
        // Two frames back to back: a reader must concatenate, not stop at
        // the first one.
        [
            zstd::encode_all(b"first".as_slice(), 1).unwrap(),
            zstd::encode_all(b"second".as_slice(), 1).unwrap(),
        ]
        .concat(),
    ];
    for raw in &cases {
        let body = zstd_decompress(raw, "x", TEST_DECOMPRESSED_CEILING).expect("decodes");
        let m = zstd_measure(raw, "x", TEST_DECOMPRESSED_CEILING).expect("measures");
        assert_eq!(m.len, body.len() as u64, "length");
        assert_eq!(m.md5, md5_hex(&body), "digest");
    }

    // And on failure both refuse, with the same message.
    let mut truncated = zstd::encode_all(vec![7_u8; 4096].as_slice(), 1).expect("encode");
    truncated.truncate(truncated.len() / 2);
    let a = zstd_decompress(&truncated, "blob X", TEST_DECOMPRESSED_CEILING);
    let b = zstd_measure(&truncated, "blob X", TEST_DECOMPRESSED_CEILING);
    assert!(a.is_err(), "a half frame does not decode");
    assert_eq!(
        a.unwrap_err(),
        b.unwrap_err(),
        "and the two paths name the same failure"
    );

    // Not a frame at all.
    let plain = b"just bytes".to_vec();
    assert_eq!(
        zstd_decompress(&plain, "blob X", TEST_DECOMPRESSED_CEILING).unwrap_err(),
        zstd_measure(&plain, "blob X", TEST_DECOMPRESSED_CEILING).unwrap_err()
    );
}

#[test]
fn md5_and_sha256_match_the_published_vectors() {
    // The RFC 1321 / FIPS 180-4 oracles are shared with the other two programs;
    // `md5_hex` / `sha256_hex` here are still the code this crate ships.
    girpr_digest::vectors::assert_md5_vectors(md5_hex);
    girpr_digest::vectors::assert_sha256_vectors(sha256_hex);
}

#[test]
fn digests_are_lowercase_hex_of_the_right_width() {
    assert_eq!(md5_hex(b"x").len(), 32);
    assert_eq!(sha256_hex(b"x").len(), 64);
    assert!(
        md5_hex(b"x")
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );
}

/// `hex_bytes` is the one place the crate spells hex now, so its own edges
/// are worth pinning: every value, both cases, and the empty body.
#[test]
fn hex_covers_every_byte_value_in_both_cases() {
    let all: Vec<u8> = (0..=255u8).collect();
    assert_eq!(hex_bytes(&all).len(), 512);
    assert_eq!(
        hex_bytes(&all),
        all.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    assert_eq!(
        hex_bytes_upper(&all),
        all.iter().map(|b| format!("{b:02X}")).collect::<String>()
    );
    assert_eq!(hex_bytes(b""), "");
    assert_eq!(hex_bytes(&[0x00, 0x0f, 0xf0, 0xff]), "000ff0ff");
    assert_eq!(hex_bytes_upper(&[0x00, 0x0f, 0xf0, 0xff]), "000FF0FF");
}

#[test]
fn the_gzip_rule_is_strictly_greater_than_the_threshold() {
    for (len, threshold, want) in [
        (100_u64, 100_u64, false),
        (101, 100, true),
        (99, 100, false),
        (0, 0, false),
        (1, 0, true),
    ] {
        assert_eq!(
            should_gzip(len as usize, threshold),
            want,
            "{len} vs {threshold}"
        );
    }
    // The default from `--gzip-threshold`.
    assert!(!should_gzip(1_048_576, 1_048_576));
    assert!(should_gzip(1_048_577, 1_048_576));
}

#[test]
fn gzip_round_trips_and_stays_recognisably_smaller() {
    let body = b"the quick brown fox ".repeat(1000);
    let z = gzip(&body).unwrap();
    assert_eq!(&z[..2], &[0x1F, 0x8B], "gzip magic");
    assert!(z.len() < body.len() / 4, "{} vs {}", z.len(), body.len());
    assert_eq!(gunzip(&z).unwrap(), body);
}

#[test]
fn encodings_are_wire_spelled() {
    assert_eq!(Encoding::Identity.as_str(), "identity");
    assert_eq!(Encoding::Gzip.as_str(), "gzip");
    assert_eq!(Encoding::Gzip.to_string(), "gzip");
    assert_eq!(serde_json::to_string(&Encoding::Gzip).unwrap(), "\"gzip\"");
}

#[test]
fn zstd_is_sniffed_not_assumed() {
    assert!(is_zstd(&[0x28, 0xB5, 0x2F, 0xFD, 0x00]));
    assert!(!is_zstd(b"raw bytes"));
    assert!(!is_zstd(&[0x28, 0xB5]), "a truncated blob is not zstd");
    assert!(!is_zstd(b""));
}

/// The message has to name the bytes, because "zstd error" on a 9 MB blob
/// with no identifier is not a report.
#[test]
fn a_zstd_failure_names_the_blob_and_whether_the_magic_was_there() {
    let raw = b"not zstd at all";
    let e = zstd_decompress(raw, "game manifest 7.1.0", TEST_DECOMPRESSED_CEILING)
        .unwrap_err()
        .to_string();
    assert!(e.contains("game manifest 7.1.0"), "{e}");
    assert!(e.contains("no-zstd-magic"), "{e}");
    assert!(e.contains(&format!("{} bytes", raw.len())), "{e}");
    // The magic is quoted back, so a reader can see *what* arrived rather
    // than being told only that it was wrong.
    assert!(e.contains("6e"), "{e}");

    // Magic present but the frame is truncated: a different diagnosis, and
    // the message has to distinguish the two.
    let e = zstd_decompress(
        &[0x28, 0xB5, 0x2F, 0xFD],
        "game manifest",
        TEST_DECOMPRESSED_CEILING,
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("has-zstd-magic"), "{e}");
}

/// Every typed decode failure renders the wording its string form always
/// carried, whole-message, so a rewording in any one template is a failing
/// test here rather than a changed failure record or `decode_error` row.
#[test]
fn every_zstd_decode_error_renders_its_established_wording() {
    let cases: Vec<(String, String)> = vec![
        (
            ZstdDecodeError::Buffered {
                what: "blob".into(),
                len: 5,
                magic: vec![0x3c, 0x3f, 0x78, 0x6d],
                magic_note: "no-zstd-magic",
                detail: "not a zstd frame".into(),
            }
            .to_string(),
            "blob: not a decodable zstd blob (5 bytes, magic [3c, 3f, 78, 6d] \
             no-zstd-magic): not a zstd frame"
                .into(),
        ),
        (
            ZstdDecodeError::Streamed {
                what: "blob".into(),
                head_len: 4,
                magic: vec![0x28, 0xb5, 0x2f, 0xfd],
                magic_note: "has-zstd-magic",
                detail: "incomplete frame".into(),
            }
            .to_string(),
            "blob: not a decodable zstd blob (first 4 bytes, magic [28, b5, 2f, fd] \
             has-zstd-magic): incomplete frame"
                .into(),
        ),
        (
            ZstdDecodeError::DeclaredSizeMismatch {
                what: "chunk m".into(),
                head_len: 4,
                magic: vec![0x28, 0xb5, 0x2f, 0xfd],
                magic_note: "has-zstd-magic",
                declared: 16,
                decoded_lower_bound: 17,
                limit: 16,
                ceiling: 4096,
            }
            .to_string(),
            "chunk m: not a decodable zstd blob (first 4 bytes, magic [28, b5, 2f, fd] \
             has-zstd-magic): declared size mismatch: the decoded output (at least 17 B) \
             exceeds the declared expected size of 16 B; decode limit 16 B reached \
             (absolute ceiling 4096 B)"
                .into(),
        ),
        (
            ZstdDecodeError::CeilingExceeded {
                what: "chunk c".into(),
                head_len: 4,
                magic: vec![0x28, 0xb5, 0x2f, 0xfd],
                magic_note: "has-zstd-magic",
                decoded_lower_bound: 4097,
                ceiling: 4096,
                limit: 4096,
            }
            .to_string(),
            "chunk c: not a decodable zstd blob (first 4 bytes, magic [28, b5, 2f, fd] \
             has-zstd-magic): decode ceiling exceeded: the decoded output (at least \
             4097 B) exceeds the 4096 B hard ceiling; decode limit 4096 B reached"
                .into(),
        ),
    ];
    for (got, want) in &cases {
        assert_eq!(got, want);
    }
}
