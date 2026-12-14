use anyhow::{Context, Result};
use futures_util::stream::Stream;
use girpr_chunk_verify::digest_matches;
use girpr_digest::{Algorithms, Md5, Sink};
use prost::Message;
use std::io::{self, Read, Seek, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::bounded::{
    BodyDeadlines, BodyWaitError, HeaderWaitError, await_response_headers, next_piece,
};
use crate::hyp::ChunkManifestMeta;
use crate::retry::{
    BackoffPolicy, Retry, RetryState, retry_after, retry_state, retry_state_with, retry_with,
    send_failure, status_failure,
};
use crate::sophon::proto::{SophonChunkFile, SophonChunkManifest};
use girpr_proto::{
    ensure_chunk_manifest_decoded_counts, ensure_chunk_manifest_entry_counts, next_wire_field,
};

/// Download + zstd-decompress + MD5-verify + protobuf-parse one manifest.
/// NOTE(starward-parity): the checksum is the MD5 of the *decompressed* bytes,
/// verified case-insensitively before parsing. Starward parity at
/// `reference-projects/Starward`
/// @ `ae5fcf9759289d86950ec486cf0daeb9a73616cc`:
/// `HoYoPlayService.DownloadManifestWithCacheAsync` (lines 500-541 of
/// `src/Starward.GameInstall/HoYoPlayService.cs`) checks the post-download
/// decompressed MD5 case-insensitively (lines 531-537) before parsing.
/// `docs/girpr/repair-findings-and-verdict.md` §1 owns that manifest-fetch claim.
///
/// The blob is **streamed**: the compressed body never sits in memory whole,
/// and the decoded bytes land in a buffer that starts modest and grows
/// geometrically, bounded by a hard ceiling instead of the API's size hint.
///
/// Manifests are still never cached inside `game_dir` (V1-SIMPLIFICATION S1,
/// see `docs/girpr/machine-contracts.md`, deliberate simplifications).
/// Starward caches the *decompressed* manifest (a raw copy only when
/// `Compression is 0`, lines 522-525) under `CacheFolder/game/{manifestId}`
/// (`GetManifestCachePath`, lines 545-548); `girpr` does not cache at all —
/// lower disk use, and the manifest is fetched once per run.
pub async fn fetch_manifest(
    client: &reqwest::Client,
    backoff: &BackoffPolicy,
    meta: &ChunkManifestMeta,
) -> Result<Vec<SophonChunkFile>> {
    let id = meta.manifest.id.as_str();
    fetch_verified_blob(
        client,
        backoff,
        meta.manifest_download.url_prefix.as_str(),
        id,
        meta.manifest.checksum.as_str(),
        meta.manifest.uncompressed_size,
        |raw, attempt| {
            // Count the repeated entries on the wire before prost allocates
            // one struct per entry: the byte ceilings above bound the
            // decompressed size, but an empty entry costs two wire bytes and
            // a whole struct of heap, so the count needs its own bound.
            ensure_chunk_manifest_entry_counts(raw)?;
            let m = SophonChunkManifest::decode(raw).context("protobuf decode manifest")?;
            ensure_chunk_manifest_decoded_counts(&m)?;
            let (files, chunks): (usize, usize) = (
                m.chunk_files.len(),
                m.chunk_files.iter().map(|f| f.chunks.len()).sum(),
            );
            tracing::debug!(
                manifest = %id,
                field = %meta.matching_field,
                files,
                chunks,
                attempt,
                "manifest parsed"
            );
            Ok(m.chunk_files)
        },
    )
    .await
}

/// Fetch one zstd manifest blob: join the id under the prefix, stream and
/// decode it under the shared ceilings, verify the **decompressed** MD5, then
/// parse it with the caller's decoder.
///
/// Both manifest families go through here so the URL policy, the size hint,
/// the retry classification and the case-insensitive checksum match cannot
/// drift. `parse` runs inside the attempt: after the checksum has verified the
/// decoded bytes, a protobuf failure is final — the next request would fetch
/// the same bytes. An unverified body is still worth another try, because the
/// origin may have served a torn one — unless the failure is determined by
/// the descriptor or the ceilings rather than by the download: a checksum
/// that is not a plausible MD5 spelling can match no body, and a body past a
/// hard ceiling crosses it again on every attempt. Both are final on the
/// first attempt.
pub(crate) async fn fetch_verified_blob<T, F>(
    client: &reqwest::Client,
    backoff: &BackoffPolicy,
    url_prefix: &str,
    id: &str,
    checksum: &str,
    reported_size: i64,
    parse: F,
) -> Result<T>
where
    F: Fn(&[u8], u32) -> Result<T>,
{
    // The manifest families share the streamed bodies' idle bound for the
    // wait for response headers, exactly as their body waits do.
    fetch_verified_blob_with_header_deadline(
        client,
        backoff,
        url_prefix,
        id,
        checksum,
        reported_size,
        BodyDeadlines::production(MAX_MANIFEST_COMPRESSED).idle(),
        parse,
    )
    .await
}

/// [`fetch_verified_blob`] with the wait for response headers named, for
/// tests that stall headers at a loopback origin instead of spending the
/// production bound.
#[allow(clippy::too_many_arguments)] // the shared inputs plus the named header deadline
async fn fetch_verified_blob_with_header_deadline<T, F>(
    client: &reqwest::Client,
    backoff: &BackoffPolicy,
    url_prefix: &str,
    id: &str,
    checksum: &str,
    reported_size: i64,
    header_deadline: Duration,
    parse: F,
) -> Result<T>
where
    F: Fn(&[u8], u32) -> Result<T>,
{
    // Resolve the prefix once, at the manifest boundary. The API's prefixes end
    // in the build id, not in `/`, and `Url::join` replaces a base's last path
    // segment; a trailing slash makes it append the blob below the prefix.
    // `join_blob` refuses ids that could redirect the join to another origin
    // or path and asserts the result stays under the prefix.
    let base = url_base(url_prefix)?;
    let url = join_blob(&base, id)?;
    // The reported size is a hint, not a promise, and is clamped to a modest
    // start before it can reserve anything. `Vec`'s `Write` impl grows the
    // buffer geometrically; `MAX_MANIFEST_BYTES` is the hard ceiling.
    let hint = manifest_size_hint(reported_size);
    let decoded: Vec<u8> = Vec::with_capacity(hint);
    let url = url.as_str();
    let parse = &parse;
    retry_state(
        ATTEMPTS,
        backoff,
        decoded,
        |mut decoded, attempt| async move {
            match try_fetch_verified_blob(
                client,
                url,
                id,
                checksum,
                attempt,
                header_deadline,
                &mut decoded,
                parse,
            )
            .await
            {
                Retry::Done(v) => RetryState::Done(v),
                Retry::Fatal(e) => {
                    tracing::debug!(
                        blob = %id,
                        attempt,
                        "manifest fetch failed, not retryable: {e:#}"
                    );
                    RetryState::Fatal(e)
                }
                Retry::Retry(e) => {
                    tracing::debug!(blob = %id, attempt, "manifest fetch failed: {e:#}");
                    retry_state_with(decoded, e, None)
                }
                Retry::RetryAfter(delay, e) => {
                    tracing::debug!(blob = %id, attempt, "manifest fetch failed: {e:#}");
                    retry_state_with(decoded, e, Some(delay))
                }
            }
        },
    )
    .await
}

/// A modest upper bound on what the reported size may reserve up front.
///
/// The `uncompressed_size` in the API's `getBuild` body is a raw number and a
/// *hint*, not a promise. Reserving it in full (up to 64 MiB) costs real memory
/// for a blob that may be tiny or fail. Cap the reservation at 64 KiB and let
/// `Vec`'s geometric growth cover a real 16.8 MB manifest in a handful of
/// reallocations; a bogus number costs a reallocation, never an OOM abort.
const MANIFEST_INITIAL_CAPACITY: usize = 64 << 10;

/// Hard ceiling on decoded manifest bytes.
///
/// Comfortably above the largest measured manifest (16,827,424 bytes for the
/// `game` manifest of build 7.1.0, verbatim from the API's `getBuild` body) and
/// below an allocation that would hurt on its own. `stream_body` enforces it
/// as the bytes arrive, so a hostile frame cannot grow the buffer past it.
const MAX_MANIFEST_BYTES: u64 = 64 << 20;

/// Hard ceiling on compressed manifest bytes.
///
/// Above the largest measured compressed manifest (9,007,187 bytes for the
/// same build 7.1.0 body). The cap is a ceiling, not a length: a body that
/// crosses it is refused at the piece that crossed.
const MAX_MANIFEST_COMPRESSED: u64 = 64 << 20;

/// Hard ceilings on one chunk's compressed and decompressed sizes.
///
/// A chunk's two declared sizes come from the manifest, and plan validation
/// bounds a chunk's range only by the file size the same manifest declares,
/// so neither declared number can be trusted to bound a download on its own:
/// a colluding manifest and origin could otherwise stream a single chunk to
/// disk-fill scale under a formally capped limit. These ceilings are the
/// product-level bound [`stream_chunk_to`] enforces before any request,
/// whatever the caller declared; the per-chunk declared sizes remain the
/// tighter, usual bound once a chunk is under them.
///
/// Sized from measurement, in the same spirit as [`MAX_MANIFEST_BYTES`]: the
/// largest measured chunk is 3,689,476 compressed bytes (the reference
/// captures of builds 7.0.0 and 7.1.0), and sampled decompressed chunks run to
/// 1,626,019 bytes. Sixty-four MiB sits well over an order of magnitude above
/// the measured compressed maximum, mirrors the manifest hard caps, and keeps
/// one chunk's on-disk footprint to a single bounded write region.
pub const MAX_CHUNK_COMPRESSED: u64 = 64 << 20;
pub const MAX_CHUNK_UNCOMPRESSED: u64 = 64 << 20;

/// Refuse a chunk whose declared sizes claim more than the product ceilings.
///
/// Checked at the chunk boundary, before the retry loop and before any
/// request: a manifest claiming a larger chunk is a content error, not a
/// download to start and give up on. A size exactly at a ceiling is admitted
/// — the ceilings bound what may arrive, and the declared sizes inside them
/// stay the tighter per-chunk caps `stream_body` enforces as bytes land.
fn ensure_chunk_sizes_within_ceiling(expected: u64, max_compressed: u64) -> Result<()> {
    anyhow::ensure!(
        expected <= MAX_CHUNK_UNCOMPRESSED,
        "chunk uncompressed size {expected} exceeds the maximum of {MAX_CHUNK_UNCOMPRESSED} bytes"
    );
    anyhow::ensure!(
        max_compressed <= MAX_CHUNK_COMPRESSED,
        "chunk compressed size {max_compressed} exceeds the maximum of {MAX_CHUNK_COMPRESSED} bytes"
    );
    Ok(())
}

/// Hard ceiling on the repeated entries one decoded patch manifest may carry,
/// summed over every repeated field in the message.
///
/// A patch manifest is far smaller than a chunk manifest in legitimate
/// traffic (a handful of delete tags, each listing the files a version
/// dropped), so the chunk manifest's chunk cap is already generous here; the
/// point is the same one as [`girpr_proto::MAX_MANIFEST_CHUNKS`] — entries are counted
/// before the structs they become are allocated.
pub(crate) const MAX_PATCH_ENTRIES: usize = 1 << 20;

/// The capacity to give the manifest's decoded buffer, from the size the API
/// reported.
///
/// Clamped to [`MANIFEST_INITIAL_CAPACITY`] and never negative: a wrong number
/// costs a reallocation, not a crash, and the real size is reached by growth.
pub(crate) fn manifest_size_hint(reported: i64) -> usize {
    reported.clamp(0, MANIFEST_INITIAL_CAPACITY as i64) as usize
}

/// Count a patch manifest's repeated entries on the wire, before any struct
/// is allocated for them.
///
/// Every repeated field contributes to the one aggregate: patch files
/// (field 1) and the patch infos inside them (field 4), delete tags
/// (field 2) and the delete files inside their collections (collection
/// field 1). The count is summed because each kind becomes heap in a
/// different struct, and it is the sum a hostile body inflates. As with the
/// chunk walk, counting stops at the first malformed field and the decoder
/// reports the bytes.
pub(crate) fn ensure_patch_manifest_entry_counts(raw: &[u8]) -> Result<()> {
    ensure_patch_manifest_entry_counts_with_cap(raw, MAX_PATCH_ENTRIES)
}

fn ensure_patch_manifest_entry_counts_with_cap(raw: &[u8], max_entries: usize) -> Result<()> {
    let mut entries = 0usize;
    let count = |entries: &mut usize| -> Result<()> {
        *entries += 1;
        anyhow::ensure!(
            *entries <= max_entries,
            "patch manifest entry count {entries} exceeds the maximum of {max_entries}"
        );
        Ok(())
    };
    let mut pos = 0usize;
    while let Some(field) = next_wire_field(raw, &mut pos) {
        match (field.number, field.wire_type) {
            // A patch file, and the patch infos repeated inside it.
            (1, 2) => {
                count(&mut entries)?;
                let mut inner = 0usize;
                while let Some(info_field) = next_wire_field(field.payload, &mut inner) {
                    if info_field.number == 4 && info_field.wire_type == 2 {
                        count(&mut entries)?;
                    }
                }
            }
            // A delete tag, and the delete files repeated inside its
            // collection (the collection itself is a singular field, but
            // every occurrence on the wire is descended into, so repeated
            // occurrences cannot smuggle entries past the count).
            (2, 2) => {
                count(&mut entries)?;
                let mut inner = 0usize;
                while let Some(tag_field) = next_wire_field(field.payload, &mut inner) {
                    if tag_field.number != 2 || tag_field.wire_type != 2 {
                        continue;
                    }
                    let mut collection = 0usize;
                    while let Some(file_field) = next_wire_field(tag_field.payload, &mut collection)
                    {
                        if file_field.number == 1 && file_field.wire_type == 2 {
                            count(&mut entries)?;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// The decoded half of the patch count bound, summed over every repeated
/// field the way the wire walk sums them.
pub(crate) fn ensure_patch_manifest_decoded_counts(
    manifest: &girpr_proto::SophonPatchManifest,
) -> Result<()> {
    let mut entries = manifest
        .patch_files
        .iter()
        .map(|f| f.diffs.len().saturating_add(1))
        .fold(0usize, usize::saturating_add);
    for tag in &manifest.delete_tags {
        entries = entries.saturating_add(1);
        if let Some(collection) = &tag.delete_collection {
            entries = entries.saturating_add(collection.delete_files.len());
        }
    }
    anyhow::ensure!(
        entries <= MAX_PATCH_ENTRIES,
        "patch manifest entry count {entries} exceeds the maximum of {MAX_PATCH_ENTRIES}"
    );
    Ok(())
}

/// Whether `checksum` could ever equal an observed MD5 hex spelling.
///
/// The observed side is always the digest's own hex form — thirty-two hex
/// digits — so the expected side can match it only when it is itself
/// thirty-two hex digits, in either case. Anything else (empty, a different
/// length, a non-hex spelling) mismatches every body identically.
fn checksum_can_match_md5(checksum: &str) -> bool {
    checksum.len() == 32 && checksum.bytes().all(|b| b.is_ascii_hexdigit())
}

/// One attempt at a verified manifest fetch. See [`fetch_verified_blob`] for
/// the shared policy; the only family-specific part is `parse`.
#[allow(clippy::too_many_arguments)] // one attempt's inputs plus its header deadline
async fn try_fetch_verified_blob<T, F>(
    client: &reqwest::Client,
    url: &str,
    id: &str,
    checksum: &str,
    attempt: u32,
    header_deadline: Duration,
    decoded: &mut Vec<u8>,
    parse: F,
) -> Retry<T>
where
    F: Fn(&[u8], u32) -> Result<T>,
{
    tracing::debug!(blob = %id, url = %url, "GET manifest");
    // The send waits for response headers, so it runs under the header
    // deadline: a headerless stall is transport-class and retried, exactly
    // like the body stalls `stream_body` reports below.
    let resp = match await_response_headers(header_deadline, client.get(url).send()).await {
        Ok(r) => r,
        Err(HeaderWaitError::TimedOut(d)) => {
            return Retry::Retry(anyhow::anyhow!(
                "GET manifest {id} timed out after {d:?} waiting for response headers url={url}"
            ));
        }
        Err(HeaderWaitError::Send(e)) => {
            let (err, retryable) = send_failure(e, format!("GET manifest {id}"));
            return if retryable {
                Retry::Retry(err)
            } else {
                Retry::Fatal(err)
            };
        }
    };
    let status = resp.status();
    let delay = retry_after(&resp);
    // Only a 2xx body is a manifest to stream — a 3xx with no `Location`
    // included. `status_failure` keeps the transport's own status error for
    // client and server errors and refuses the rest in the same breath.
    if let Some(e) = status_failure(&resp, format!("manifest status {status} url={url}")) {
        return verdict(e, retryable(status.as_u16()), delay);
    }
    // A retry starts the manifest over: the decoded bytes of the failed
    // attempt are in the buffer, and they are about to be replaced.
    if let Err(e) = decoded.restart() {
        return Retry::Fatal(anyhow::anyhow!("reset the manifest buffer: {e}"));
    }
    // The whole blob is zstd-compressed; the checksum is the MD5 of the
    // DECOMPRESSED bytes. Both ceilings are hard: the decode may not grow the
    // buffer past `MAX_MANIFEST_BYTES`, and the body may not cross
    // `MAX_MANIFEST_COMPRESSED`. `HashingWriter` and `stream_body` enforce them
    // as the bytes arrive, the same way the chunk path caps its blob.
    let digest = match stream_body(
        resp.bytes_stream(),
        Some(MAX_MANIFEST_BYTES),
        Some(MAX_MANIFEST_COMPRESSED),
        decoded,
    )
    .await
    {
        Ok(v) => v,
        Err(f) => {
            return match f.error {
                StreamError::Transport(e) | StreamError::Content(e) => Retry::Retry(e),
                // A body past a hard ceiling crosses it again on every
                // attempt: final here, exactly as the chunk path classes it.
                StreamError::OverCap(e) => Retry::Fatal(e),
            };
        }
    };
    tracing::debug!(blob = %id, compressed_bytes = digest.compressed_bytes, "manifest downloaded");
    tracing::debug!(blob = %id, decompressed_bytes = digest.bytes, expect_md5 = %checksum, actual_md5 = %digest.md5, "manifest checksum check");
    // A checksum mismatch against a well-formed MD5 spelling is worth
    // another try: the origin may have served a torn body, and the next
    // attempt is a fresh one. The case-insensitive comparison is the same
    // primitive the whole-file gate uses; whether this failure is retried
    // stays this site's policy. A checksum that is not a plausible MD5
    // spelling at all (empty, or not thirty-two hex digits) can never equal
    // the observed hex, so every retry would mismatch identically: that
    // mismatch is final on the first attempt, like the persistent
    // descriptor mismatch.
    if !digest_matches(checksum, &digest.md5.to_hex()) {
        let err = anyhow::anyhow!(
            "manifest checksum mismatch id={} expect={} got={}",
            id,
            checksum,
            digest.md5
        );
        return if checksum_can_match_md5(checksum) {
            Retry::Retry(err)
        } else {
            Retry::Fatal(err)
        };
    }
    match parse(decoded.as_slice(), attempt) {
        Ok(v) => Retry::Done(v),
        // The bytes have passed the checksum above, so this parse is
        // deterministic for them: a fresh request cannot make a malformed
        // message well-formed. Report it once instead of spending four more
        // backoffs to learn the same thing (the JSON and persistent paths
        // already treat a verified decode failure as final).
        Err(e) => Retry::Fatal(e),
    }
}

// ---------------------------------------------------------------------------
// The streaming path
//
// The chunk never exists in memory as a whole: the compressed body is decoded
// as it arrives and the decoded bytes are written into the sink as they are
// produced, digested on the way past. What it costs is one thing — the digest
// of a decoded stream is known only when the stream ends, and the stream ends
// *after* the last byte has been written. The check therefore happens one byte
// too late to gate the write, which is the invariant the streaming path
// changes (see `docs/girpr/repair-chunk-spec.md` step 6).
// ---------------------------------------------------------------------------

/// What a streamed blob produced: how many bytes came down, how many landed,
/// and the digest of what landed.
///
/// The digest is of the **decompressed** bytes — the quantity a chunk's
/// `uncompressed_md5` and a manifest's `checksum` name — so it is the same
/// number the buffered path computed, and it is compared against the same
/// thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkDigest {
    /// Compressed bytes that came off the wire.
    pub compressed_bytes: u64,
    /// Decompressed bytes that reached the sink.
    pub bytes: u64,
    /// The MD5 of the decompressed bytes.
    pub md5: Md5,
}

/// A writer that hashes what passes through it, counts it, and refuses to pass
/// more than a limit.
///
/// This is the sink of the streaming path: the decoded bytes are hashed on the
/// way past into the file, so the chunk is never resident as a whole.
///
/// **The limit is checked as the bytes go**, which is stricter than the
/// buffered path's "compare the lengths after the decode" and not looser: a
/// body that decodes to more than the chunk claims is refused at the byte that
/// crosses the line rather than after the whole thing has been written.
pub struct HashingWriter<W: Write> {
    inner: W,
    digest: Sink,
    limit: Option<u64>,
    /// Set when this writer refuses a write for crossing `limit`. The
    /// streaming decoder reports its write failures as plain `io` errors,
    /// indistinguishable from a corrupt frame's, so the refusal is signalled
    /// out of band for the caller to class it as over-cap rather than
    /// content. `None` for writers built by [`HashingWriter::new`], whose
    /// callers only need the refusal itself.
    exceeded_limit: Option<Arc<AtomicBool>>,
}

impl<W: Write> HashingWriter<W> {
    /// A hashing writer over `inner`, with an optional ceiling.
    ///
    /// `limit` is `None` only for callers that deliberately want no ceiling.
    /// Both production paths pass one: for a manifest the reported size is a
    /// capacity hint, so its ceiling is a generous fixed cap, not that hint.
    pub fn new(inner: W, limit: Option<u64>) -> Self {
        Self {
            inner,
            digest: Sink::new(Algorithms::MD5),
            limit,
            exceeded_limit: None,
        }
    }

    /// [`HashingWriter::new`] plus an out-of-band signal, set the moment a
    /// write is refused for crossing `limit` (see the field). The streaming
    /// path owns the signal so it can tell a ceiling refusal from a decode
    /// failure after the decoder has wrapped the write error.
    fn new_with_limit_signal(inner: W, limit: Option<u64>, signal: Arc<AtomicBool>) -> Self {
        Self {
            inner,
            digest: Sink::new(Algorithms::MD5),
            limit,
            exceeded_limit: Some(signal),
        }
    }

    /// How many bytes have passed through.
    pub fn written(&self) -> u64 {
        self.digest.bytes()
    }

    /// The MD5 of the bytes that passed through. Reading it does not end the
    /// sink, so a caller can keep writing afterwards.
    pub fn md5(&self) -> Md5 {
        match self.digest.md5_bytes() {
            Some(bytes) => Md5::from(bytes),
            // `new` always builds the sink with `Algorithms::MD5`.
            None => unreachable!("the MD5 hasher was requested"),
        }
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        // The ceiling is checked *before* the bytes are forwarded: a writer
        // that takes them and complains afterwards has already landed them.
        // It stays here, at the owner — the shared sink has no limit policy.
        if let Some(limit) = self.limit
            && self.digest.bytes().saturating_add(buf.len() as u64) > limit
        {
            if let Some(signal) = &self.exceeded_limit {
                signal.store(true, Ordering::Relaxed);
            }
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("more than the {limit} bytes this blob may hold"),
            ));
        }
        let n = self.inner.write(buf)?;
        // Only the bytes that were really taken are hashed: a short write is
        // the inner writer's business, and the caller retries with the rest.
        // Hashing after the forward, and only the accepted bytes, is the rule
        // that keeps the digest honest; the shared sink just absorbs them.
        self.digest.update(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Restarting a hashing writer starts its digest and byte count over with its
/// inner writer, while its limit stays.
///
/// The digest reset is [`Sink::reset`] on the shared sink (same algorithms,
/// zeroed count); the out-of-band limit signal, when this writer carries one,
/// is cleared too, so a writer reused across attempts cannot misclassify the
/// next attempt's decode failure as over-cap from the last attempt's refusal.
/// The inner writer is restarted first: if that fails, the digest is left as
/// it was and the caller sees the inner failure.
///
/// The bound is the point: `W` must itself be a [`ChunkSink`], so a plain
/// `io::Sink` inner does **not** satisfy it — [`DiscardSink`] is the
/// restartable sinkhole for a caller that only wants the digest. No existing
/// path passes a `HashingWriter` as a chunk sink (the streaming decode wraps
/// the caller's sink in one internally), so this impl is inert until a caller
/// asks for it.
impl<W: ChunkSink> ChunkSink for HashingWriter<W> {
    fn restart(&mut self) -> io::Result<()> {
        self.inner.restart()?;
        self.digest.reset();
        if let Some(signal) = &self.exceeded_limit {
            signal.store(false, Ordering::Relaxed);
        }
        Ok(())
    }
}

/// A restartable sinkhole: accepts every byte and keeps none of them.
///
/// [`io::Sink`] is a `Write` but not a [`ChunkSink`] (the digest leaf
/// implements restart only for `Vec<u8>` and `&mut T`), so a
/// `HashingWriter<io::Sink>` cannot be handed to the streaming decode as its
/// sink. This is that sinkhole with a restart: a no-op, because nothing was
/// retained to throw away — the byte count and digest live in the wrapping
/// `HashingWriter`, whose restart resets them.
pub struct DiscardSink;

impl Write for DiscardSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl ChunkSink for DiscardSink {
    fn restart(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Where a streamed blob's decoded bytes land.
///
/// **A retry has to start the blob over.** A streamed body is written as it
/// decodes, so a failed attempt can leave half a chunk in the sink, and the
/// next attempt must not append to it. [`stream_chunk_to`] therefore asks the
/// sink to restart before it tries again.
///
/// That restart contract is the shared [`ChunkSink`] trait in the digest
/// leaf: the same byte-sink method is used for file bodies elsewhere, so the
/// trait and its `Vec<u8>` / `&mut T` implementations live in one place instead
/// of two. The name stays here as a re-export so callers keep the fetch-side
/// vocabulary and the root crate's public path stays unchanged.
pub use girpr_digest::RestartableWrite as ChunkSink;

/// Why a streamed body could not be delivered.
///
/// The content kinds are the same *kind* of failure — the body arrived and it
/// is not what it should be — but the two callers read them differently, and
/// the difference is deliberate:
///
/// - **a chunk** treats content failures as [`Retry::Fatal`]: the origin
///   answered definitively with a body that does not decode, and the
///   file-level retry is what asks for it again. That is what the buffered
///   path did — a bad frame failed the *file* attempt, not the chunk fetch —
///   so the request counts do not change;
/// - **a manifest** treats a decode failure as [`Retry::Retry`]: a torn body
///   is worth another try of the whole fetch, which is what the manifest
///   path has always done with a decode failure. A body that crosses a hard
///   ceiling is the exception on both paths: the same blob crosses it again
///   on every attempt, so [`StreamError::OverCap`] is final for a manifest
///   exactly as it already was for a chunk.
#[derive(Debug)]
enum StreamError {
    /// The transport failed. Worth another try.
    Transport(anyhow::Error),
    /// The body arrived but is not what it should be.
    Content(anyhow::Error),
    /// The body crossed a hard ceiling (the compressed reservation or the
    /// decoded limit). Determined by these bytes: final on both paths.
    OverCap(anyhow::Error),
}

/// Reusable zstd decompression contexts, shared by the chunk fetches of one
/// repair run.
///
/// `zstd::stream::write::Decoder` has no reset of its own, but its
/// `with_context` constructor resets the borrowed context's *session* and keeps
/// its parameters and dictionary. Chunks all use the default window and no
/// dictionary, so handing a context from one chunk to the next is safe: no
/// frame state, pledged size or dictionary leaks across the reuse. Only the
/// cheap writer wrapper is rebuilt per chunk; the expensive context is not.
///
/// A context is checked out for one attempt and handed back after the stream
/// ends, on both the success and the failure path. The pool never holds a lock
/// across an await: the lock is taken only to pop or push a context.
pub struct DecodePool {
    contexts: Mutex<Vec<zstd::zstd_safe::DCtx<'static>>>,
}

impl Default for DecodePool {
    fn default() -> Self {
        Self::new()
    }
}

impl DecodePool {
    /// An empty pool: contexts are created on first demand and then reused, so
    /// creation cannot fail for a file that never downloads a chunk.
    pub fn new() -> Self {
        Self {
            contexts: Mutex::new(Vec::new()),
        }
    }

    #[cfg(test)]
    fn pooled(&self) -> usize {
        self.contexts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    /// Pop a context or create one when the pool is empty.
    fn acquire(&self) -> io::Result<zstd::zstd_safe::DCtx<'static>> {
        match self
            .contexts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop()
        {
            Some(context) => Ok(context),
            None => zstd::zstd_safe::DCtx::try_create()
                .ok_or_else(|| io::Error::from(io::ErrorKind::OutOfMemory)),
        }
    }

    /// Hand a context back for the next attempt or chunk.
    fn release(&self, context: zstd::zstd_safe::DCtx<'static>) {
        self.contexts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(context);
    }
}

/// The inputs of one streamed chunk fetch.
///
/// The URL prefix and chunk id name the object; `expected` and
/// `max_compressed` are the manifest's two sizes and the reservation made for
/// the body. `consumed`, `sink` and `tap` are the fetch's mutable state,
/// carried across attempts so a retry starts the sink (and tap) over without
/// forgetting the bytes the failed attempt spent.
pub struct ChunkFetch<'a, 't, S: ChunkSink> {
    /// The HTTP client.
    pub client: &'a reqwest::Client,
    /// The retry wait policy.
    pub backoff: &'a BackoffPolicy,
    /// The chunk host's base URL, resolved once by the caller for the whole
    /// file. Every chunk in the file shares it (see `PlannedFile::url_prefix`).
    pub base: &'a reqwest::Url,
    /// The chunk id appended to the prefix.
    pub id: &'a str,
    /// Reusable decode contexts, shared across the run's chunk fetches.
    pub decoders: &'a DecodePool,
    /// The expected decompressed size, enforced as the bytes go.
    pub expected: u64,
    /// The compressed bytes reserved for the body.
    pub max_compressed: u64,
    /// Compressed bytes spent by this call, across attempts.
    pub consumed: &'a mut u64,
    /// Where the decoded bytes land.
    pub sink: &'a mut S,
    /// Where each compressed piece is tapped, verbatim, before it is decoded.
    ///
    /// `None` is the path every pre-existing caller takes, byte-identical.
    /// `Some` is the staging pass's slot: the compressed bytes land in a
    /// truncatable writer (a temp file in the facade) while the decoded bytes
    /// go to `sink`, so one network pass both verifies the chunk and captures
    /// the blob worth keeping. The tap is restarted alongside the sink at the
    /// start of every attempt, its bytes never count toward `consumed` (the
    /// wire count is charged once, from the pieces as they arrive), and a tap
    /// write failure is `StreamError::Content` — fatal for a chunk fetch,
    /// which makes no retry of a disk that just refused a write. The tap
    /// exists only on this chunk path; the manifest path streams through the
    /// same body loop with no tap, so its `Content`-is-retryable rule never
    /// sees a tap error.
    ///
    /// The tap carries its own lifetime `'t`, separate from `'a`: the retry
    /// loop reborrows `consumed` and `sink` for one attempt at a time (short
    /// regions) while the tap reference is moved through every attempt, and
    /// one shared lifetime would force those regions together.
    pub tap: Option<&'t mut (dyn ChunkSink + Send)>,
}

/// Stream one chunk's compressed body, decode it, and write the decoded bytes
/// into the fetch's sink — digested on the way past.
///
/// The chunk is never resident as a whole: the compressed body is decoded as
/// it arrives and the decoded bytes are written into the sink as they are
/// produced. `expected` is the chunk's `uncompressed_size`, and it is enforced
/// as the bytes go.
///
/// `max_compressed` is the chunk's `compressed_size` — the bytes the caller
/// reserved before the fetch. A body that crosses it is refused rather than
/// streamed to an unbounded length: the reservation is a ceiling, and a server
/// that sends more than the manifest claims is a server to stop talking to.
/// The piece that crosses the line has already arrived, so the counter may
/// exceed the cap by up to one transport piece; that is the honest number.
///
/// Either declared size claiming more than the product ceilings
/// (`MAX_CHUNK_COMPRESSED` / `MAX_CHUNK_UNCOMPRESSED`) is refused before the
/// first request: no caller-declared size can authorise a chunk download
/// past them.
///
/// `consumed` accumulates the **compressed** bytes that crossed the wire in
/// this call, across every attempt — the partial bodies of attempts that
/// failed are in it too. That is the quantity the download ceiling is
/// charged against: the bytes are spent whether the attempt succeeds or not,
/// and a caller that refunded its whole reservation on failure would
/// under-report a transport that delivered half a chunk and then dropped.
///
/// The digest is known when the stream ends, which is one byte too late to
/// gate the write — the one thing the streaming path gives up. The file-level
/// gate (the whole-file MD5) is what decides whether the file is good.
///
/// # Blocking-context contract
///
/// Only the network receive is async. The zstd decode and every [`ChunkSink`]
/// call (`write`, `flush`, `restart`) run synchronously on the thread that
/// polls this future, so a sink that performs disk I/O blocks that thread for
/// the whole body. Callers must therefore poll this future from a blocking
/// context — Tokio's blocking pool via `Handle::block_on` — and never from an
/// async runtime worker, where the disk work would starve timers and network
/// polling.
///
/// The future is `Send` and the `reqwest` body is awaited here, outside any
/// blocking task: driving it from a blocking thread does not stop the reactor.
/// Only decoded bytes cross into the sink; no `reqwest` future is ever moved
/// into a blocking closure. A caller that cannot provide a blocking context
/// must bridge the sink side itself rather than poll this future on a worker.
pub async fn stream_chunk_to<S: ChunkSink>(fetch: ChunkFetch<'_, '_, S>) -> Result<ChunkDigest> {
    // The wait for response headers carries the same idle bound as the
    // streamed body pieces, scaled from this chunk's own wire cap exactly
    // as `stream_body_with_context` scales its deadlines.
    let header_deadline = BodyDeadlines::production(fetch.max_compressed).idle();
    stream_chunk_to_with_header_deadline(fetch, header_deadline).await
}

/// [`stream_chunk_to`] with the wait for response headers named, for tests
/// that stall headers at a loopback origin instead of spending the
/// production bound.
async fn stream_chunk_to_with_header_deadline<S: ChunkSink>(
    fetch: ChunkFetch<'_, '_, S>,
    header_deadline: Duration,
) -> Result<ChunkDigest> {
    let ChunkFetch {
        client,
        backoff,
        base,
        id,
        decoders,
        expected,
        max_compressed,
        consumed,
        sink,
        tap,
    } = fetch;
    // The declared sizes are the manifest's word, and no word of theirs may
    // authorise a download past the product ceilings. Refuse here, before
    // the retry loop and before any request goes out.
    ensure_chunk_sizes_within_ceiling(expected, max_compressed)?;
    // The caller resolved the file's prefix once. Resolve the id once too:
    // the security checks and the join are a property of the id and the base,
    // neither of which changes between attempts. Retries reuse this URL rather
    // than re-validating and re-joining the same id.
    let joined = join_blob(base, id)?;
    let url = joined.as_str();
    retry_state(
        ATTEMPTS,
        backoff,
        (consumed, sink, tap),
        |(consumed, sink, mut tap), attempt| async move {
            let result = {
                // The tap reference is *moved* into the attempt's fetch and
                // moved back out afterwards: reborrowing through the `Option`
                // (`as_deref_mut`) would tie its lifetime to this local, and
                // the retry state below could not take it back.
                let mut fetch = ChunkFetch {
                    client,
                    backoff,
                    base,
                    id,
                    decoders,
                    expected,
                    max_compressed,
                    consumed: &mut *consumed,
                    sink: &mut *sink,
                    tap: tap.take(),
                };
                let result =
                    try_stream_chunk(&mut fetch, url, attempt, header_deadline).await;
                tap = fetch.tap.take();
                result
            };
                match result {
                    Retry::Done(d) => RetryState::Done(d),
                    Retry::Fatal(e) => {
                        tracing::debug!(chunk = %id, attempt, "chunk fetch failed, not retryable: {e:#}");
                        RetryState::Fatal(e)
                    }
                    Retry::Retry(e) => {
                        tracing::debug!(chunk = %id, attempt, "chunk fetch failed: {e:#}");
                        retry_state_with((consumed, sink, tap), e, None)
                    }
                    Retry::RetryAfter(delay, e) => {
                        tracing::debug!(chunk = %id, attempt, "chunk fetch failed: {e:#}");
                        retry_state_with((consumed, sink, tap), e, Some(delay))
                    }
                }
            },
    )
    .await
}

/// One attempt at a streamed chunk fetch.
///
/// The retry split is the buffered path's: a transport failure is worth
/// another try, a status that says so is worth another try, and a body that is
/// not what it should be is the origin's definitive answer — the file-level
/// retry is what asks for it again.
///
/// Whatever the attempt delivered is added to `consumed` before it returns,
/// on every path: this is the only place that sees the compressed byte count
/// of an attempt that did not finish.
async fn try_stream_chunk<'f, 'a, 't, S: ChunkSink>(
    fetch: &'f mut ChunkFetch<'a, 't, S>,
    url: &str,
    attempt: u32,
    header_deadline: Duration,
) -> Retry<ChunkDigest> {
    let id = fetch.id;
    // The send waits for response headers, so it runs under the header
    // deadline: a headerless stall is transport-class and retried, exactly
    // like the body stalls the streamed read below reports.
    let resp = match await_response_headers(header_deadline, fetch.client.get(url).send()).await {
        Ok(r) => r,
        Err(HeaderWaitError::TimedOut(d)) => {
            return Retry::Retry(anyhow::anyhow!(
                "GET chunk {id} timed out after {d:?} waiting for response headers url={url}"
            ));
        }
        Err(HeaderWaitError::Send(e)) => {
            let (err, retryable) = send_failure(e, format!("GET chunk {id}"));
            return if retryable {
                Retry::Retry(err)
            } else {
                Retry::Fatal(err)
            };
        }
    };
    let status = resp.status();
    let delay = retry_after(&resp);
    // Only a 2xx body is the chunk: a 3xx with no `Location` is refused on
    // the first attempt, like every other non-transient status.
    if let Some(e) = status_failure(&resp, format!("chunk status {status} url={url}")) {
        return verdict(e, retryable(status.as_u16()), delay);
    }
    // NOTE: this is the operator's documented `--log-file` fallback: a human
    // can parse `chunk downloaded chunk=<id>` from the trace lines to see what
    // was downloaded rather than reused, so it has to say which chunk it was
    // about. The bridge does not parse it — it reads the server's hit log
    // (`chunk_ids_since`) instead (`docs/girpr/artifact-bridge.md`, The request log is not optional, and it is the primary source).
    //
    // **It is emitted as soon as the origin has answered with the chunk**, not
    // when the body has been decoded: the marker means "this chunk was
    // fetched", and a body that turns out to be corrupt was still fetched.
    // The compressed byte count is on the `chunk decoded` line, which is
    // emitted when the stream ends.
    tracing::trace!(chunk = %id, attempt, "chunk downloaded");
    // A retry starts the chunk over: the decoded bytes are written as they are
    // produced, so a failed attempt may have left half a chunk behind.
    if let Err(e) = fetch.sink.restart() {
        return Retry::Fatal(anyhow::anyhow!("reset the chunk sink: {e}"));
    }
    // The tap starts over with the sink: a failed attempt's compressed bytes
    // must not survive into the next attempt's capture. A tap that cannot be
    // truncated is fatal like the sink restart above — retrying against a
    // disk that just refused the reset would only spend the attempt budget
    // learning it again.
    if let Some(tap) = fetch.tap.as_deref_mut()
        && let Err(e) = tap.restart()
    {
        return Retry::Fatal(anyhow::anyhow!("reset the chunk tap: {e}"));
    }
    // The context is checked out for this attempt only. `with_context` resets
    // its session before use (dictionary and parameters are kept), so a retry
    // or the next chunk starts a fresh frame without a fresh allocation.
    let mut context = match fetch.decoders.acquire() {
        Ok(context) => context,
        Err(e) => return Retry::Fatal(anyhow::anyhow!("zstd decoder: {e}")),
    };
    // Take the tap out, reborrow it for the stream, and put it back into
    // the fetch afterwards: the retry closure takes the fetch's tap slot
    // back after the attempt to carry it into the next one, and a slot
    // left empty here would restore `None` — silently untapping every
    // retry. The reborrow (not the taken reference) is what the stream
    // sees, so the taken reference is still here to restore.
    let mut tap = fetch.tap.take();
    let streamed = stream_body_with_context_tapped(
        resp.bytes_stream(),
        Some(fetch.expected),
        Some(fetch.max_compressed),
        &mut *fetch.sink,
        tap.as_deref_mut(),
        &mut context,
        BodyDeadlines::production(fetch.max_compressed),
    )
    .await;
    fetch.tap = tap;
    fetch.decoders.release(context);
    let digest = match streamed {
        Ok(v) => {
            let total = fetch.consumed.saturating_add(v.compressed_bytes);
            *fetch.consumed = total;
            v
        }
        Err(f) => {
            let total = fetch.consumed.saturating_add(f.compressed_bytes);
            *fetch.consumed = total;
            return match f.error {
                StreamError::Transport(e) => Retry::Retry(e),
                StreamError::Content(e) | StreamError::OverCap(e) => Retry::Fatal(e),
            };
        }
    };
    Retry::Done(digest)
}

/// One raw (unframed) body to stream into a seekable sink: a patch
/// bundle object, served verbatim -- unlike a chunk body there is no
/// zstd frame to decode, so the bytes as served are the bytes kept.
/// `max_bytes` is the caller's declared size for the object: the
/// reservation it already charged its download meter against, reused
/// here as the hard ceiling a longer body is refused at. `consumed`
/// accumulates the wire bytes of every attempt, exactly as
/// [`ChunkFetch::consumed`] does for chunk bodies, so the caller
/// settles its reservation against what really crossed the wire on
/// every outcome.
pub struct RawFileFetch<'a, W: Write + Seek + Send> {
    pub client: &'a reqwest::Client,
    pub backoff: &'a BackoffPolicy,
    pub base: &'a reqwest::Url,
    pub id: &'a str,
    pub max_bytes: u64,
    pub consumed: &'a mut u64,
    pub sink: &'a mut W,
}

/// Stream one raw body from `base` + `id` into the sink, verbatim.
///
/// The bounded-body discipline is the chunk path's: the header wait and
/// every body piece run under production [`BodyDeadlines`] scaled from
/// `max_bytes`, a body crossing the cap is refused at the piece that
/// crossed it (the piece counts in `consumed` first, as on the chunk
/// path), and transport failures retry under the shared attempt budget
/// with the sink rewound per attempt. The returned count is the final
/// attempt's written bytes; the sink holds exactly that many bytes
/// from its start (a previous attempt's tail is the caller's to
/// truncate, for a file sink). No digest is taken: the caller's gate
/// (the diff-file MD5) is judged over the fetched object by whoever
/// consumes it, and a refused or short body surfaces here as an error
/// or a short count, never as silent success padding.
pub async fn stream_raw_file<W: Write + Seek + Send>(fetch: RawFileFetch<'_, W>) -> Result<u64> {
    let RawFileFetch {
        client,
        backoff,
        base,
        id,
        max_bytes,
        consumed,
        sink,
    } = fetch;
    let header_deadline = BodyDeadlines::production(max_bytes).idle();
    let joined = join_blob(base, id)?;
    let url = joined.as_str();
    retry_state(
        ATTEMPTS,
        backoff,
        (consumed, sink),
        |(consumed, sink), attempt| async move {
            let result = try_stream_raw_file(
                client,
                url,
                id,
                attempt,
                header_deadline,
                max_bytes,
                &mut *consumed,
                &mut *sink,
            )
            .await;
            match result {
                Retry::Done(n) => RetryState::Done(n),
                Retry::Fatal(e) => {
                    tracing::debug!(raw = %id, attempt, "raw fetch failed, not retryable: {e:#}");
                    RetryState::Fatal(e)
                }
                Retry::Retry(e) => {
                    tracing::debug!(raw = %id, attempt, "raw fetch failed: {e:#}");
                    retry_state_with((consumed, sink), e, None)
                }
                Retry::RetryAfter(delay, e) => {
                    tracing::debug!(raw = %id, attempt, "raw fetch failed: {e:#}");
                    retry_state_with((consumed, sink), e, Some(delay))
                }
            }
        },
    )
    .await
}

/// One attempt at [`stream_raw_file`]. Whatever the attempt delivered
/// is added to `consumed` before it returns, on every path -- the only
/// place that sees the delivered count of an attempt that did not
/// finish, exactly as in [`try_stream_chunk`].
#[allow(clippy::too_many_arguments)] // one attempt's inputs: client, url, meter, sink
async fn try_stream_raw_file<W: Write + Seek + Send>(
    client: &reqwest::Client,
    url: &str,
    id: &str,
    attempt: u32,
    header_deadline: Duration,
    max_bytes: u64,
    consumed: &mut u64,
    sink: &mut W,
) -> Retry<u64> {
    let resp = match await_response_headers(header_deadline, client.get(url).send()).await {
        Ok(r) => r,
        Err(HeaderWaitError::TimedOut(d)) => {
            return Retry::Retry(anyhow::anyhow!(
                "GET raw {id} timed out after {d:?} waiting for response headers url={url}"
            ));
        }
        Err(HeaderWaitError::Send(e)) => {
            let (err, retryable) = send_failure(e, format!("GET raw {id}"));
            return if retryable {
                Retry::Retry(err)
            } else {
                Retry::Fatal(err)
            };
        }
    };
    let status = resp.status();
    let delay = retry_after(&resp);
    if let Some(e) = status_failure(&resp, format!("raw status {status} url={url}")) {
        return verdict(e, retryable(status.as_u16()), delay);
    }
    tracing::trace!(raw = %id, attempt, "raw body downloading");
    // A retry starts over: earlier pieces may have landed from a body
    // that died mid-stream.
    if let Err(e) = sink.seek(io::SeekFrom::Start(0)) {
        return Retry::Fatal(anyhow::anyhow!("reset the raw sink: {e}"));
    }
    let deadlines = BodyDeadlines::production(max_bytes);
    let started = tokio::time::Instant::now();
    let mut body = resp.bytes_stream();
    let mut written = 0u64;
    loop {
        let piece = match next_piece(&mut body, deadlines, started).await {
            Ok(Some(piece)) => piece,
            Ok(None) => break,
            Err(wait) => {
                let message = match wait {
                    BodyWaitError::Idle(idle) => {
                        anyhow::anyhow!("read body stalled: no bytes for {idle:?}")
                    }
                    BodyWaitError::Total(total) => {
                        anyhow::anyhow!("read body exceeded its {total:?} total deadline")
                    }
                };
                *consumed = consumed.saturating_add(written);
                return Retry::Retry(message);
            }
        };
        let bytes = match piece {
            Ok(b) => b,
            Err(e) => {
                *consumed = consumed.saturating_add(written);
                return Retry::Retry(anyhow::anyhow!("read body: {e}"));
            }
        };
        written = written.saturating_add(bytes.len() as u64);
        // The cap refuses at the piece that crossed it, after the piece
        // is counted: the wire bytes are spent whatever happens next,
        // and the crossing piece never reaches the sink.
        if written > max_bytes {
            *consumed = consumed.saturating_add(written);
            return Retry::Fatal(anyhow::anyhow!(
                "raw body exceeded the {max_bytes} bytes reserved for it"
            ));
        }
        if let Err(e) = sink.write_all(&bytes) {
            *consumed = consumed.saturating_add(written);
            return Retry::Fatal(anyhow::anyhow!("write raw body: {e}"));
        }
    }
    *consumed = consumed.saturating_add(written);
    Retry::Done(written)
}

/// Why a streamed body failed, and how much of it had already arrived.
///
/// The compressed count is not a detail: the bytes crossed the wire, and the
/// download meter has to charge them even though the attempt failed. Discarding
/// it is what made a mid-stream failure look like a fetch that delivered
/// nothing.
#[derive(Debug)]
struct StreamFailure {
    error: StreamError,
    /// Compressed bytes the body delivered before the attempt gave up.
    compressed_bytes: u64,
}

/// Feed a compressed body through the decoder into `sink`, hashing on the way
/// past.
///
/// The body is a **stream of pieces**, not a buffer: the compressed bytes are
/// decoded as they arrive and the decoded bytes leave as they are produced, so
/// neither the compressed body nor the decoded blob is ever resident as a
/// whole. `expected` is the ceiling on the decoded size, and `None` means "no
/// ceiling" (used only by direct tests); both production paths pass a hard
/// cap. A manifest's reported size is not a promise, so its cap is a generous
/// fixed ceiling rather than that hint. `max_compressed` is the same ceiling
/// for the compressed body: a body that crosses it is refused instead of
/// being streamed to an unbounded length.
///
/// A failure carries the compressed byte count accumulated before it, so the
/// caller can charge what really arrived.
///
/// The wait for each piece runs under production [`BodyDeadlines`] scaled
/// from `max_compressed` (falling back to `expected`, then zero): an origin
/// that stalls or trickles the body ends the attempt as a transport failure
/// instead of holding the attempt open, and the caller's retry policy
/// decides what happens next.
///
/// Only the wait for the next piece is async: the zstd decode and the writes
/// into `sink` run inline on the thread polling this future. When the sink
/// is a file, the caller must poll from a blocking context — see the contract
/// on [`stream_chunk_to`].
async fn stream_body<S, B, E>(
    body: S,
    expected: Option<u64>,
    max_compressed: Option<u64>,
    sink: &mut impl ChunkSink,
) -> Result<ChunkDigest, StreamFailure>
where
    S: Stream<Item = Result<B, E>> + Unpin,
    B: AsRef<[u8]>,
    E: std::fmt::Display,
{
    // The manifest path and the direct tests fetch one blob at a time; they
    // still pay for a decoder of their own. Chunk fetches share a pooled
    // context through `stream_body_with_context` instead.
    let mut context = zstd::zstd_safe::DCtx::try_create()
        .ok_or_else(|| io::Error::from(io::ErrorKind::OutOfMemory))
        .map_err(|e| StreamFailure {
            error: StreamError::Content(anyhow::anyhow!("zstd decoder: {e}")),
            compressed_bytes: 0,
        })?;
    let deadlines = BodyDeadlines::production(max_compressed.or(expected).unwrap_or(0));
    stream_body_with_context(
        body,
        expected,
        max_compressed,
        sink,
        &mut context,
        deadlines,
    )
    .await
}

/// [`stream_body`] with a caller-owned decode context and explicit deadlines.
///
/// `with_context` resets only the session: no dictionary is loaded and no
/// window parameter is changed here, so the borrowed context is equivalent to
/// a freshly constructed one at this seam. `deadlines` bounds the wait for
/// every piece (see [`next_piece`]): expiry is a transport failure carrying
/// the compressed count accumulated before it, so the bytes that did arrive
/// are still charged.
///
/// This is the no-tap form: the manifest path and the direct tests stream
/// through it unchanged. The chunk path's tap enters through
/// [`stream_body_with_context_tapped`].
async fn stream_body_with_context<S, B, E>(
    body: S,
    expected: Option<u64>,
    max_compressed: Option<u64>,
    sink: &mut impl ChunkSink,
    context: &mut zstd::zstd_safe::DCtx<'static>,
    deadlines: BodyDeadlines,
) -> Result<ChunkDigest, StreamFailure>
where
    S: Stream<Item = Result<B, E>> + Unpin,
    B: AsRef<[u8]>,
    E: std::fmt::Display,
{
    stream_body_with_context_tapped(
        body,
        expected,
        max_compressed,
        sink,
        None,
        context,
        deadlines,
    )
    .await
}

/// [`stream_body_with_context`] with a compressed tap: each piece is written
/// to `tap` verbatim **before** it is decoded, so the caller captures exactly
/// the compressed bytes that were served alongside the decode.
///
/// `tap` is `None` on every path but the chunk fetch's staging slot, and the
/// piece that crosses `max_compressed` is refused before either the tap or
/// the decoder sees it, exactly as it was refused before the decoder before
/// the tap existed — a fatal over-cap piece is in no capture anyone keeps.
/// A tap write failure is [`StreamError::Content`]: fatal for the chunk
/// caller (see the classification on [`StreamError`]), and unreachable from
/// the manifest caller, which passes no tap.
///
/// The decode loop below is mirrored, piece for piece, by the synchronous
/// [`decode_staged_chunk`] for blobs already on disk: keep the two in sync —
/// the limit signal, the ceiling refusals and the `finish` completeness check
/// are one discipline with two drivers (network pieces with deadlines here,
/// file reads without them there).
#[allow(clippy::too_many_arguments)] // one seam's inputs plus the tap slot
async fn stream_body_with_context_tapped<'s, 'c, 'r, 'o, S, B, E>(
    mut body: S,
    expected: Option<u64>,
    max_compressed: Option<u64>,
    sink: &'s mut impl ChunkSink,
    mut tap: Option<&'r mut (dyn ChunkSink + Send + 'o)>,
    context: &'c mut zstd::zstd_safe::DCtx<'static>,
    deadlines: BodyDeadlines,
) -> Result<ChunkDigest, StreamFailure>
where
    S: Stream<Item = Result<B, E>> + Unpin,
    B: AsRef<[u8]>,
    E: std::fmt::Display,
{
    // The hashing writer signals a decoded-limit refusal out of band: the
    // decoder surfaces that refusal and a corrupt frame as the same `io`
    // error shape, and only the signal tells them apart.
    let exceeded_limit = Arc::new(AtomicBool::new(false));
    let hashing =
        HashingWriter::new_with_limit_signal(&mut *sink, expected, Arc::clone(&exceeded_limit));
    let mut compressed = 0u64;
    let mut dec = zstd::stream::write::Decoder::with_context(hashing, context);
    let started = tokio::time::Instant::now();
    while let Some(piece) = match next_piece(&mut body, deadlines, started).await {
        Ok(piece) => piece,
        Err(wait) => {
            let message = match wait {
                BodyWaitError::Idle(idle) => {
                    anyhow::anyhow!("read body stalled: no bytes for {idle:?}")
                }
                BodyWaitError::Total(total) => {
                    anyhow::anyhow!("read body exceeded its {total:?} total deadline")
                }
            };
            return Err(StreamFailure {
                error: StreamError::Transport(message),
                compressed_bytes: compressed,
            });
        }
    } {
        let bytes = match piece {
            Ok(b) => b,
            Err(e) => {
                return Err(StreamFailure {
                    error: StreamError::Transport(anyhow::anyhow!("read body: {e}")),
                    compressed_bytes: compressed,
                });
            }
        };
        compressed = compressed.saturating_add(bytes.as_ref().len() as u64);
        // The reservation is a ceiling: a body that crosses it is refused
        // at the piece that crossed, not decoded and written in full. The
        // piece has already crossed the wire, so it is in `compressed`.
        if let Some(cap) = max_compressed
            && compressed > cap
        {
            return Err(StreamFailure {
                error: StreamError::OverCap(anyhow::anyhow!(
                    "compressed body exceeded the {cap} bytes reserved for it"
                )),
                compressed_bytes: compressed,
            });
        }
        // The tap takes the piece before the decoder does: what is captured
        // is what was served, including pieces of a body that turns out not
        // to decode. The wire count above already charged the piece, and the
        // tap adds nothing to it.
        if let Some(tap) = tap.as_deref_mut()
            && let Err(e) = tap.write_all(bytes.as_ref())
        {
            return Err(StreamFailure {
                error: StreamError::Content(anyhow::anyhow!("write compressed tap: {e}")),
                compressed_bytes: compressed,
            });
        }
        if let Err(e) = dec.write_all(bytes.as_ref()) {
            let error = anyhow::anyhow!("zstd chunk: {e}");
            return Err(StreamFailure {
                error: if exceeded_limit.load(Ordering::Relaxed) {
                    StreamError::OverCap(error)
                } else {
                    StreamError::Content(error)
                },
                compressed_bytes: compressed,
            });
        }
    }
    // The frame has to be *complete*: a truncated body decodes to a short
    // result without an error of its own, and a short result must not
    // pass for a successful download. `finish` reports that as UnexpectedEof
    // and hands the inner writer back so the digest and byte count remain
    // readable.
    let hashing = dec.finish().map_err(|e| {
        let error = anyhow::anyhow!("zstd chunk: {e}");
        StreamFailure {
            error: if exceeded_limit.load(Ordering::Relaxed) {
                StreamError::OverCap(error)
            } else {
                StreamError::Content(error)
            },
            compressed_bytes: compressed,
        }
    })?;
    Ok(ChunkDigest {
        compressed_bytes: compressed,
        bytes: hashing.written(),
        md5: hashing.md5(),
    })
}

/// Decode one staged (already downloaded) compressed chunk file into `sink`,
/// digested on the way past — the consumption-side twin of the network path.
///
/// Synchronous, with no retries and no deadlines: callers are already on
/// blocking threads when they hold a staged blob. The file is refused
/// **before a byte is read** when its length exceeds `max_compressed_cap`
/// (callers pass [`MAX_CHUNK_COMPRESSED`]; the parameter exists so the cap is
/// the caller's named policy and a test can refuse a small file): a larger
/// file is corrupt by definition at this seam, and the length check costs a
/// `stat`, not a read. The loop then re-checks the running compressed count
/// against the same cap as it reads, so a file that grows between the stat
/// and the reads is still refused at the piece that crosses.
///
/// `expected` is the decoded-size limit, enforced as the bytes arrive through
/// the same limit signal the network path uses: a frame that decodes past it
/// is an error, told apart from a corrupt frame only by that signal. Nothing
/// else is gated here — **not the decoded size's equality with `expected` and
/// not the MD5**: a frame of the wrong bytes under the limit returns `Ok`
/// with that content's digest, and the caller gates `digest.bytes` and
/// `digest.md5` against the manifest (the consume seam counts a mismatch as
/// a corrupt blob and falls back to the network). This helper takes no
/// expected digest at all, so it cannot gate on one by accident.
///
/// `compressed_bytes` in the result is the bytes read from the file — the
/// quantity the caller reports as staged bytes. A truncated frame is an
/// error via `Decoder::finish`, the same `UnexpectedEof` discipline as
/// [`stream_body_with_context_tapped`], whose loop this mirrors piece for
/// piece (see the cross-reference there): deadlines apply only there, file
/// reads only here, the decoder/digest discipline is one and the same. The
/// pooled context is handed back on every path, success or failure.
pub fn decode_staged_chunk<S: ChunkSink>(
    path: &Path,
    decoders: &DecodePool,
    expected: u64,
    max_compressed_cap: u64,
    sink: &mut S,
) -> Result<ChunkDigest> {
    let mut file = std::fs::File::open(path)
        .with_context(|| format!("open staged chunk {}", path.display()))?;
    let len = file
        .metadata()
        .with_context(|| format!("stat staged chunk {}", path.display()))?
        .len();
    anyhow::ensure!(
        len <= max_compressed_cap,
        "staged chunk {} is {len} bytes, exceeding the {max_compressed_cap} byte compressed cap",
        path.display()
    );
    let mut context = decoders
        .acquire()
        .map_err(|e| anyhow::anyhow!("zstd decoder: {e}"))?;
    // The hashing writer signals a decoded-limit refusal out of band, exactly
    // as in `stream_body_with_context_tapped`: the message below carries the
    // refusal's own wording either way, so no separate class is needed here.
    let exceeded_limit = Arc::new(AtomicBool::new(false));
    let hashing = HashingWriter::new_with_limit_signal(
        &mut *sink,
        Some(expected),
        Arc::clone(&exceeded_limit),
    );
    let outcome: Result<ChunkDigest> = 'decode: {
        let mut dec = zstd::stream::write::Decoder::with_context(hashing, &mut context);
        let mut compressed = 0u64;
        let mut buf = vec![0u8; 64 << 10];
        loop {
            match file.read(&mut buf) {
                Err(e) => {
                    break 'decode Err(anyhow::anyhow!(
                        "read staged chunk {}: {e}",
                        path.display()
                    ));
                }
                Ok(0) => {
                    // The frame has to be *complete*, as on the network path:
                    // `finish` surfaces a truncation as UnexpectedEof.
                    break 'decode match dec.finish() {
                        Ok(hashing) => Ok(ChunkDigest {
                            compressed_bytes: compressed,
                            bytes: hashing.written(),
                            md5: hashing.md5(),
                        }),
                        Err(e) => Err(anyhow::anyhow!("zstd chunk: {e}")),
                    };
                }
                Ok(n) => {
                    compressed = compressed.saturating_add(n as u64);
                    if compressed > max_compressed_cap {
                        break 'decode Err(anyhow::anyhow!(
                            "compressed body exceeded the {max_compressed_cap} bytes reserved for it"
                        ));
                    }
                    if let Err(e) = dec.write_all(&buf[..n]) {
                        break 'decode Err(anyhow::anyhow!("zstd chunk: {e}"));
                    }
                }
            }
        }
    };
    decoders.release(context);
    outcome
}

/// Attempts per blob fetch. The waits between them come from `BackoffPolicy`:
/// jittered exponential, base 1 s, multiplier 2, ±50 % spread, capped at 30 s.
const ATTEMPTS: u32 = 5;

/// Split an error by whether the status says it can change.
///
/// The three-way split is the retry policy. Collapsing `Fatal` into `Retry` is
/// what makes a standalone loop spend ~15 s of sleep to learn something it
/// already knew (the repair path caps nested loops with a shared budget).
fn verdict<T>(e: anyhow::Error, retryable_status: bool, retry_after: Option<Duration>) -> Retry<T> {
    if retryable_status {
        retry_with(e, retry_after)
    } else {
        Retry::Fatal(e)
    }
}

/// Resolve a URL prefix into a directory-style base URL.
///
/// The API's prefixes end in the build id (`…/chunks/<build>`), so joining an
/// id straight onto them would replace that last segment. Give the base a
/// trailing slash once, here, so every `base.join(id)` appends the blob below
/// the prefix — the same URL the old `{prefix}/{id}` join produced.
///
/// Callers that fetch many blobs under one prefix (a file's chunks) resolve it
/// once and pass the result to each fetch; `join_blob` is the per-blob step.
pub fn url_base(prefix: &str) -> Result<reqwest::Url> {
    let mut base =
        reqwest::Url::parse(prefix).with_context(|| format!("parse blob url prefix {prefix:?}"))?;
    if !base.path().ends_with('/') {
        let path = format!("{}/", base.path());
        base.set_path(&path);
    }
    Ok(base)
}

/// Refuse a server-supplied blob id that could redirect a URL join.
///
/// Ids are opaque path segments out of the API's `getBuild` body, never free
/// URLs. The measured production shapes — `manifest_<16hex>_<32hex>` for a
/// manifest and `<16hex>_<32hex>` for a chunk — are hex digits and `_` only, so
/// none of these rules can reject a real id. They only rule out shapes that
/// let `Url::join` replace the origin, escape the prefix, or inject a query or
/// fragment. [`join_blob`] checks the joined URL as well.
///
/// Two shapes need naming because a literal-only check reads them as
/// harmless. A lone `.` is a current-directory component: joining it
/// resolves to the prefix URL itself, so the fetch would name the prefix
/// rather than a blob below it. And a percent sign never appears in a real
/// id, while `%2f`/`%5c`/`%2e` spellings of separators and dots pass the
/// literal checks untouched and are only decoded downstream of the join —
/// by the origin, or by `Url` itself, which treats `%2e` as a dot segment.
/// Refusing every `%` closes those spellings and their double-encoded forms
/// at once, instead of decoding once and hoping nothing downstream decodes
/// again.
fn validate_blob_id(id: &str) -> Result<()> {
    anyhow::ensure!(!id.is_empty(), "empty blob id");
    anyhow::ensure!(id != ".", "blob id {id:?} is a current-directory component");
    anyhow::ensure!(
        !id.contains('%'),
        "blob id {id:?} contains a percent-encoded character"
    );
    anyhow::ensure!(!id.contains(':'), "blob id {id:?} contains a URL scheme");
    anyhow::ensure!(
        !id.contains('/'),
        "blob id {id:?} contains a path separator"
    );
    anyhow::ensure!(!id.contains('\\'), "blob id {id:?} contains a backslash");
    anyhow::ensure!(
        !id.contains(".."),
        "blob id {id:?} contains a parent component"
    );
    anyhow::ensure!(!id.contains('?'), "blob id {id:?} contains a query");
    anyhow::ensure!(!id.contains('#'), "blob id {id:?} contains a fragment");
    Ok(())
}

/// Join a blob id under a resolved prefix, keeping the fetch on the same
/// origin and under the same path.
///
/// The shape check rejects the obvious redirects; the two assertions are the
/// backstop for anything `Url::join` normalises differently than expected.
pub(crate) fn join_blob(base: &reqwest::Url, id: &str) -> Result<reqwest::Url> {
    validate_blob_id(id)?;
    let url = base
        .join(id)
        .with_context(|| format!("join blob id {id:?}"))?;
    anyhow::ensure!(
        url.origin() == base.origin(),
        "blob id {id:?} would redirect to another origin: {url}"
    );
    anyhow::ensure!(
        url.path().starts_with(base.path()),
        "blob id {id:?} would escape the blob path prefix: {url}"
    );
    // Under the prefix is not enough: a join that normalises back to the
    // prefix itself (a lone `.` is the shape) names no blob at all, so the
    // result must land strictly below the base path, with a segment after it.
    anyhow::ensure!(
        url.path().len() > base.path().len(),
        "blob id {id:?} would not land below the blob path prefix: {url}"
    );
    Ok(url)
}

/// One-shot URL join for the test seam: resolve `prefix`, then append `id`.
///
/// The fetch paths resolve the prefix once at their boundary and use
/// `reqwest::Url::join` per blob; this is the same shape check and join in a
/// single call, so a test can advertise exactly the URL production fetches.
pub fn join_url(prefix: &str, id: &str) -> Result<reqwest::Url> {
    join_blob(&url_base(prefix)?, id)
}

/// Whether a blob status is worth another attempt.
///
/// Retried: `408`, `429`, and any `5xx` — a server that is overloaded or briefly
/// broken may answer again. **Not** retried: every other `4xx`. A server that has
/// decided this URL does not exist will not change its mind, and retrying it only
/// makes the failure take longer and look like a network problem.
///
/// **Why a 404 is safe to give up on, here specifically.** A manifest or chunk id
/// is not invented by this tool: it comes out of the `getBuild` body for the
/// build it is fetched under, and that namespace is published atomically. There
/// is no window in which an id is advertised by `getBuild` but its blob is not yet
/// on the CDN, so a 404 means "this build does not have that object" rather than
/// "ask again in a second". The same id under the *other* build's prefix is also
/// a 404, which is what makes the build id part of a chunk's address.
///
/// The rule itself lives in `girpr_retry::should_retry_status`, shared with
/// capture so the two tools' published retry counts cannot drift apart.
pub fn retryable(status: u16) -> bool {
    girpr_retry::should_retry_status(status)
}

#[cfg(test)]
mod tests {
    use super::super::proto::{SophonChunk, SophonChunkFile, SophonChunkManifest};
    use super::*;
    use crate::test_http::{gated_reply_origin, serve_status, stalled_headers_origin};
    use girpr_loopback_mock::{Reply, ScriptedServer};
    use girpr_proto::MAX_MANIFEST_CHUNKS;

    /// A frame the differential runs over.
    fn frame(payload: &[u8]) -> Vec<u8> {
        zstd::encode_all(payload, 3).expect("encode")
    }

    /// A canned origin that gives every attempt the same compressed frame.
    fn serve_frame(compressed: Vec<u8>) -> ScriptedServer {
        ScriptedServer::start(vec![Reply::new(200, compressed)])
    }

    /// The body as the transport delivers it: pieces, not one buffer.
    fn pieces(bytes: &[u8], size: usize) -> Vec<Result<Vec<u8>, std::io::Error>> {
        bytes.chunks(size).map(|c| Ok(c.to_vec())).collect()
    }

    /// The same body delivered slowly: the first piece at once, each later
    /// piece after `gap`. A `poll_fn` stream, because the gap lives between
    /// polls — an `unfold` future per piece would need the same state with
    /// worse types.
    ///
    /// The callers run on a paused clock, so the gaps and the body deadlines
    /// they race against elapse in virtual time: piece sizes and gap lengths
    /// are unchanged, only the real seconds are not spent. The deadlines in
    /// `next_piece` read the same tokio clock, which is what makes the
    /// virtual race faithful.
    fn dribbled_pieces(
        pieces: Vec<Result<Vec<u8>, std::io::Error>>,
        gap: Duration,
    ) -> impl Stream<Item = Result<Vec<u8>, std::io::Error>> + Unpin {
        use std::collections::VecDeque;
        use std::future::Future;
        use std::pin::Pin;
        use std::task::{Context, Poll};
        let mut queue: VecDeque<_> = pieces.into_iter().collect();
        let mut pending: Option<Pin<Box<tokio::time::Sleep>>> = None;
        futures_util::stream::poll_fn(move |cx: &mut Context<'_>| {
            if let Some(sleep) = &mut pending {
                match Future::poll(sleep.as_mut(), cx) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(()) => pending = None,
                }
            }
            let Some(piece) = queue.pop_front() else {
                return Poll::Ready(None);
            };
            if !queue.is_empty() {
                pending = Some(Box::pin(tokio::time::sleep(gap)));
            }
            Poll::Ready(Some(piece))
        })
    }

    /// A payload that does not compress away, so a frame split into small
    /// pieces stays many pieces long.
    fn incompressible_payload(len: usize) -> Vec<u8> {
        (0..len)
            .map(|i| ((i.wrapping_mul(2_654_435_761) >> 24) & 0xff) as u8)
            .collect()
    }

    /// The streamed decode of a frame, into a fresh sink.
    async fn stream(
        compressed: &[u8],
        expected: Option<u64>,
        max_compressed: Option<u64>,
    ) -> Result<(Vec<u8>, ChunkDigest), StreamError> {
        let mut sink: Vec<u8> = Vec::new();
        let body = futures_util::stream::iter(pieces(compressed, 4096));
        let digest = stream_body(body, expected, max_compressed, &mut sink)
            .await
            .map_err(|f| f.error)?;
        Ok((sink, digest))
    }

    /// The differential: the streamed decode and the buffered decode of the
    /// same frame agree — on the bytes, on the length and on the digest.
    ///
    /// This is the test that keeps the streaming path honest. It hashes what
    /// it wrote and compares against the same MD5 the buffered path computed,
    /// so "the same digest" is a fact about the bytes and not about two
    /// agreeing implementations of the same idea.
    #[tokio::test]
    async fn the_streamed_decode_agrees_with_the_buffered_one() {
        let payload: Vec<u8> = (0..64 * 1024).map(|i| (i % 251) as u8).collect();
        let compressed = frame(&payload);
        let (sink, digest) = stream(
            &compressed,
            Some(payload.len() as u64),
            Some(compressed.len() as u64),
        )
        .await
        .expect("the frame decodes");
        let buffered = zstd::decode_all(&compressed[..]).expect("buffered decode");
        assert_eq!(sink, payload, "the sink got the decoded bytes");
        assert_eq!(sink, buffered, "and they are the buffered decode's bytes");
        assert_eq!(digest.bytes, buffered.len() as u64);
        assert_eq!(
            digest.md5.to_hex(),
            girpr_util_hash::md5::md5_digest(&buffered).to_hex(),
            "the same digest as the buffered path"
        );
        assert_eq!(
            digest.compressed_bytes,
            compressed.len() as u64,
            "the compressed count is what came off the wire"
        );
    }

    /// A context returned to the pool after a *failed* frame is still safe for
    /// a different frame. `with_context` resets the session on checkout, so a
    /// torn body cannot leak window or dictionary state into the next chunk.
    #[tokio::test]
    async fn a_pooled_decoder_resets_after_a_torn_frame() {
        let pool = DecodePool::new();
        let first = frame(&vec![0x11; 2_048]);
        let second_bytes = vec![0x22; 4_096];
        let second = frame(&second_bytes);

        {
            let mut context = pool.acquire().expect("a decode context");
            let mut sink = Vec::new();
            let body = futures_util::stream::iter(pieces(&first[..first.len() - 2], 512));
            assert!(
                stream_body_with_context(
                    body,
                    Some(2_048),
                    Some(first.len() as u64),
                    &mut sink,
                    &mut context,
                    BodyDeadlines::production(first.len() as u64),
                )
                .await
                .is_err(),
                "a truncated frame must fail"
            );
            pool.release(context);
        }
        assert_eq!(pool.pooled(), 1, "the failed context is back in the pool");

        {
            let mut context = pool.acquire().expect("the same decode context");
            let mut sink = Vec::new();
            let body = futures_util::stream::iter(pieces(&second, 512));
            stream_body_with_context(
                body,
                Some(second_bytes.len() as u64),
                Some(second.len() as u64),
                &mut sink,
                &mut context,
                BodyDeadlines::production(second.len() as u64),
            )
            .await
            .expect("the next frame decodes");
            pool.release(context);
            assert_eq!(sink, second_bytes, "no frame state leaked across reuse");
        }
        assert_eq!(pool.pooled(), 1, "no extra context was allocated");
    }

    /// An origin that goes quiet mid-body ends the attempt at the idle
    /// bound: the first piece arrived and was charged, the gap after it is
    /// longer than the injected idle, and the failure is transport-class,
    /// which is the retryable kind. The outer guard only proves the wait
    /// ended bounded; the injected idle deadline is the mechanism.
    #[tokio::test(start_paused = true)]
    async fn a_stalled_body_ends_at_the_idle_deadline() {
        let payload = incompressible_payload(8 * 1024);
        let compressed = frame(&payload);
        let body = dribbled_pieces(pieces(&compressed, 16), Duration::from_millis(300));
        let deadlines = BodyDeadlines::new(Duration::from_millis(60), Duration::from_secs(60));
        let mut sink: Vec<u8> = Vec::new();
        let mut context = zstd::zstd_safe::DCtx::try_create().expect("a decode context");
        let failure = tokio::time::timeout(
            Duration::from_secs(5),
            stream_body_with_context(
                body,
                Some(payload.len() as u64),
                Some(compressed.len() as u64),
                &mut sink,
                &mut context,
                deadlines,
            ),
        )
        .await
        .expect("the injected idle deadline ends the attempt")
        .expect_err("a stalled body is not a download");
        match &failure.error {
            StreamError::Transport(e) => {
                assert!(
                    e.to_string().contains("no bytes for"),
                    "the idle bound is the reported cause: {e}"
                );
            }
            other => panic!("a stall is transport-class, so the attempt is retried: {other:?}"),
        }
        assert_eq!(
            failure.compressed_bytes, 16,
            "only the first piece crossed the wire before the stall"
        );
    }

    /// A body that keeps arriving inside the idle bound but cannot finish
    /// inside the total bound still ends the attempt: the total is a fixed
    /// window from the start of the stream, not a resetting timer. The
    /// failure is transport-class and names the total deadline.
    #[tokio::test(start_paused = true)]
    async fn a_sub_idle_trickle_ends_at_the_total_deadline() {
        let payload = incompressible_payload(8 * 1024);
        let compressed = frame(&payload);
        let body = dribbled_pieces(pieces(&compressed, 16), Duration::from_millis(5));
        let deadlines = BodyDeadlines::new(Duration::from_millis(100), Duration::from_millis(45));
        let mut sink: Vec<u8> = Vec::new();
        let mut context = zstd::zstd_safe::DCtx::try_create().expect("a decode context");
        let failure = tokio::time::timeout(
            Duration::from_secs(5),
            stream_body_with_context(
                body,
                Some(payload.len() as u64),
                Some(compressed.len() as u64),
                &mut sink,
                &mut context,
                deadlines,
            ),
        )
        .await
        .expect("the injected total deadline ends the attempt")
        .expect_err("a trickling body is not a download");
        match &failure.error {
            StreamError::Transport(e) => {
                assert!(
                    e.to_string().contains("total deadline"),
                    "the total bound is the reported cause: {e}"
                );
            }
            other => panic!("a trickle timeout is transport-class: {other:?}"),
        }
        assert!(
            failure.compressed_bytes > 0 && failure.compressed_bytes < compressed.len() as u64,
            "some pieces arrived, the whole body did not: {} of {}",
            failure.compressed_bytes,
            compressed.len()
        );
    }

    /// The other side of the idle bound: pieces arriving steadily inside it
    /// complete the download unchanged, however long the stream runs in
    /// total — the idle timer resets per piece, and the total here is
    /// generous. This is the slow-link shape the deadlines must not break.
    #[tokio::test(start_paused = true)]
    async fn a_steady_dribble_inside_the_idle_bound_completes() {
        let payload = incompressible_payload(8 * 1024);
        let compressed = frame(&payload);
        let body = dribbled_pieces(pieces(&compressed, 64), Duration::from_millis(10));
        let deadlines = BodyDeadlines::new(Duration::from_millis(100), Duration::from_secs(60));
        let mut sink: Vec<u8> = Vec::new();
        let mut context = zstd::zstd_safe::DCtx::try_create().expect("a decode context");
        let digest = tokio::time::timeout(
            Duration::from_secs(10),
            stream_body_with_context(
                body,
                Some(payload.len() as u64),
                Some(compressed.len() as u64),
                &mut sink,
                &mut context,
                deadlines,
            ),
        )
        .await
        .expect("a steady dribble finishes well inside the guard")
        .expect("a steady dribble is a download");
        assert_eq!(sink, payload, "every byte arrived");
        assert_eq!(digest.bytes, payload.len() as u64);
    }

    /// A sink that records the length of each `write` call instead of keeping
    /// the bytes — the structural stand-in for the old heap probe.
    #[derive(Default)]
    struct CountingSink {
        /// Length of each `write` call, in arrival order.
        writes: Vec<usize>,
    }

    impl Write for CountingSink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.writes.push(buf.len());
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl ChunkSink for CountingSink {
        fn restart(&mut self) -> std::io::Result<()> {
            self.writes.clear();
            Ok(())
        }
    }

    /// Scale-free structural invariant replacing a former `#[ignore]`d,
    /// non-asserting peak-heap measurement.
    ///
    /// The streaming path exists because it never holds a whole chunk: decoded
    /// bytes leave for the sink as they are produced. This asserts that shape
    /// directly at the `stream_body` seam that `stream_chunk_to` drives — the
    /// decoded body reaches the sink in more than one write, every byte arrives,
    /// and no single write is the whole body. A change that buffers the decoded
    /// body and writes it once (the risk the old measurement existed to catch)
    /// collapses this to one full-body write and fails here.
    ///
    /// This trades the human-read peak-heap ratio for a structural bound; it is
    /// not a runtime measurement and claims no speedup. The body is in memory,
    /// so there is no socket, counting allocator, TCP server or incompressible
    /// 256 KiB payload.
    #[tokio::test]
    async fn the_streamed_decode_writes_in_pieces_not_one_buffer() {
        // The decoder's write-side buffer is 32 KiB; a body comfortably larger
        // than that must be flushed to the sink in several writes.
        const DECODED: usize = 128 * 1024;
        let payload: Vec<u8> = (0..DECODED).map(|i| (i % 251) as u8).collect();
        let compressed = frame(&payload);
        let mut sink = CountingSink::default();
        let body = futures_util::stream::iter(pieces(&compressed, 1024));

        let digest = stream_body(
            body,
            Some(DECODED as u64),
            Some(compressed.len() as u64),
            &mut sink,
        )
        .await
        .expect("the frame decodes");

        assert_eq!(digest.bytes, DECODED as u64, "the whole body was decoded");
        assert_eq!(
            digest.md5.to_hex(),
            girpr_util_hash::md5::md5_digest(&payload).to_hex(),
            "and the sink hashed the right bytes"
        );
        assert!(
            sink.writes.len() > 1,
            "streaming must write in more than one piece, got {} write(s)",
            sink.writes.len()
        );
        assert_eq!(
            sink.writes.iter().sum::<usize>(),
            DECODED,
            "every decoded byte reached the sink"
        );
        let largest = sink.writes.iter().copied().max().unwrap_or(0);
        assert!(
            largest < DECODED,
            "no single write may be the whole body (a buffering regression)"
        );
    }

    /// A payload that decodes to the wrong bytes is caught by the digest: the
    /// streaming path hashes what it wrote, so the comparison is the same one
    /// the buffered path made — and it is the digest, not the length, that
    /// catches it.
    #[tokio::test]
    async fn a_corrupt_payload_is_detected() {
        let payload: Vec<u8> = (0..8 * 1024).map(|i| (i % 251) as u8).collect();
        let mut corrupt = payload.clone();
        corrupt[100] ^= 0xFF;
        let compressed = frame(&corrupt);
        let (sink, digest) = stream(
            &compressed,
            Some(payload.len() as u64),
            Some(compressed.len() as u64),
        )
        .await
        .expect("the frame decodes");
        assert_eq!(sink, corrupt, "the bytes are the corrupt ones");
        assert_eq!(
            digest.bytes,
            payload.len() as u64,
            "and the length is right"
        );
        assert_ne!(
            digest.md5.to_hex(),
            girpr_util_hash::md5::md5_digest(&payload).to_hex(),
            "a corrupt payload must not carry the wanted digest"
        );
    }

    /// A truncated frame is an error and not a short success.
    ///
    /// Half a frame decodes into bytes without complaining, so the length
    /// check alone would let a torn body through as a smaller chunk. The
    /// decode has to insist that the frame is *complete*.
    #[tokio::test]
    async fn a_truncated_frame_is_an_error_and_not_a_short_success() {
        let payload: Vec<u8> = (0..8 * 1024).map(|i| (i % 251) as u8).collect();
        let compressed = frame(&payload);
        let truncated = &compressed[..compressed.len() / 2];
        let err = stream(truncated, Some(payload.len() as u64), None)
            .await
            .expect_err("a truncated frame is not a download");
        assert!(matches!(err, StreamError::Content(_)), "{err:?}");
    }

    /// A transport that dies mid-body still delivered bytes, and the failure
    /// says how many. The download ceiling is charged against that number, so
    /// discarding it is what made a half-delivered chunk look free.
    #[tokio::test]
    async fn a_mid_stream_transport_failure_reports_what_arrived() {
        let payload: Vec<u8> = (0..8 * 1024).map(|i| (i % 251) as u8).collect();
        let compressed = frame(&payload);
        let half = compressed.len() / 2;
        let mut body = pieces(&compressed[..half], 4096);
        body.push(Err(std::io::Error::other("the connection dropped")));
        let mut sink: Vec<u8> = Vec::new();
        let f = stream_body(
            futures_util::stream::iter(body),
            Some(payload.len() as u64),
            Some(compressed.len() as u64),
            &mut sink,
        )
        .await
        .expect_err("a dropped body is not a download");
        assert!(matches!(f.error, StreamError::Transport(_)), "{f:?}");
        assert_eq!(
            f.compressed_bytes, half as u64,
            "the bytes that crossed the wire are reported, not lost"
        );
    }

    /// The compressed body is capped at what the caller reserved: a server
    /// that sends more than the manifest's `compressed_size` is cut off rather
    /// than streamed to an unbounded length, and the piece that crossed the
    /// line is still counted as spent. Crossing the reservation is an
    /// over-cap refusal, classed apart from a corrupt frame so the manifest
    /// path can make it final instead of re-downloading the same blob.
    #[tokio::test]
    async fn a_body_past_its_reservation_is_refused() {
        let payload: Vec<u8> = (0..8 * 1024).map(|i| (i % 251) as u8).collect();
        let compressed = frame(&payload);
        let mut sink: Vec<u8> = Vec::new();
        let body = futures_util::stream::iter(pieces(&compressed, compressed.len()));
        let f = stream_body(
            body,
            Some(payload.len() as u64),
            Some(compressed.len() as u64 - 1),
            &mut sink,
        )
        .await
        .expect_err("a body past its reservation is a refusal");
        assert!(matches!(f.error, StreamError::OverCap(_)), "{f:?}");
        assert_eq!(
            f.compressed_bytes,
            compressed.len() as u64,
            "the overrunning piece crossed the wire, so it is charged"
        );
    }

    /// The ceiling is enforced as the bytes go: a body that decodes to more
    /// than the chunk claims is refused, rather than written and complained
    /// about afterwards — and classed over-cap, told apart from the corrupt
    /// frame a `Content` refusal carries, even though the decoder reports
    /// both as the same write error shape.
    #[tokio::test]
    async fn a_body_longer_than_its_claim_is_refused() {
        let payload: Vec<u8> = (0..8 * 1024).map(|i| (i % 251) as u8).collect();
        let compressed = frame(&payload);
        let err = stream(&compressed, Some(1024), Some(compressed.len() as u64))
            .await
            .expect_err("too many bytes is a refusal");
        assert!(matches!(err, StreamError::OverCap(_)), "{err:?}");
    }

    /// A retry starts the blob over: the sink is asked to restart, and the
    /// bytes of the failed attempt do not survive into the next one.
    #[tokio::test]
    async fn a_restart_throws_the_failed_attempt_away() {
        let mut sink: Vec<u8> = Vec::new();
        sink.extend_from_slice(b"half a chunk");
        sink.restart().expect("restart");
        assert!(sink.is_empty(), "the failed attempt's bytes are gone");
    }

    /// The manifest's differential: the streamed decode of a manifest frame
    /// yields the same bytes the buffered decode did, the same MD5 of the
    /// **decompressed** bytes, and the same parsed message.
    ///
    /// The sink here is sized exactly to the frame to pin the byte-for-byte
    /// differential. The production path starts modest and grows instead (see
    /// `a_manifest_body_grows_the_buffer_from_a_modest_start`); both go through
    /// the same hard caps.
    #[tokio::test]
    async fn the_streamed_manifest_parses_like_the_buffered_one() {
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
        let mut raw = Vec::new();
        manifest.encode(&mut raw).expect("prost encode");
        let compressed = frame(&raw);
        // A sink sized to the frame for the byte-for-byte differential.
        let mut sink: Vec<u8> = Vec::with_capacity(raw.len());
        let body = futures_util::stream::iter(pieces(&compressed, 4096));
        let digest = stream_body(
            body,
            Some(MAX_MANIFEST_BYTES),
            Some(MAX_MANIFEST_COMPRESSED),
            &mut sink,
        )
        .await
        .expect("the frame decodes");
        assert_eq!(sink, raw, "the decoded bytes are the manifest");
        assert_eq!(
            sink,
            zstd::decode_all(&compressed[..]).expect("buffered decode"),
            "and they are the buffered decode's bytes"
        );
        assert_eq!(
            digest.md5.to_hex(),
            girpr_util_hash::md5::md5_digest(&raw).to_hex(),
            "the checksum is of the decompressed bytes"
        );
        assert_eq!(digest.bytes, raw.len() as u64);
        assert_eq!(digest.compressed_bytes, compressed.len() as u64);
        assert_eq!(
            sink.capacity(),
            raw.len(),
            "the decode fitted the buffer sized for this differential"
        );
        let parsed = SophonChunkManifest::decode(sink.as_slice()).expect("parse");
        assert_eq!(parsed, manifest, "the same message as the buffered one");
    }

    /// The production path starts with a modest reservation and lets the
    /// decoded bytes grow the buffer geometrically. A body larger than the
    /// start must arrive whole and stop well below the hard ceiling.
    #[tokio::test]
    async fn a_manifest_body_grows_the_buffer_from_a_modest_start() {
        let payload: Vec<u8> = (0..128 * 1024).map(|i| (i % 251) as u8).collect();
        let compressed = frame(&payload);
        let mut sink: Vec<u8> = Vec::with_capacity(MANIFEST_INITIAL_CAPACITY);
        let body = futures_util::stream::iter(pieces(&compressed, 4096));
        let digest = stream_body(
            body,
            Some(MAX_MANIFEST_BYTES),
            Some(MAX_MANIFEST_COMPRESSED),
            &mut sink,
        )
        .await
        .expect("the frame decodes");
        assert_eq!(sink, payload, "every decoded byte arrived");
        assert_eq!(digest.bytes, payload.len() as u64);
        assert!(
            sink.capacity() > MANIFEST_INITIAL_CAPACITY,
            "the buffer grew past its modest start"
        );
        assert!(
            sink.capacity() < MAX_MANIFEST_BYTES as usize,
            "growth stops well below the hard ceiling"
        );
    }

    /// The pure policy cases, folded into one process so nextest spawns one
    /// test instead of several. Every assertion and message is kept; a labelled
    /// subcase names the policy that failed.
    #[test]
    fn sophon_pure_policy_contracts() {
        let subcases: &[(&str, &dyn Fn())] = &[
            (
                "the_manifest_size_hint_stays_modest_and_caps_cover_reality",
                &|| {
                    // The verbatim build 7.1.0 `getBuild` body kept in the capture
                    // fixtures declares 16,827,424 decoded bytes and 9,007,187
                    // compressed bytes for the `game` manifest. Both hard caps must
                    // sit above those or they would reject real traffic; the
                    // reservation must stay small or it repeats the up-front cost.
                    const LARGEST_DECODED: u64 = 16_827_424;
                    const LARGEST_COMPRESSED: u64 = 9_007_187;
                    assert_eq!(manifest_size_hint(0), 0, "zero stays zero");
                    assert_eq!(manifest_size_hint(-5), 0, "a negative size is no size");
                    assert_eq!(
                        manifest_size_hint(16_827_424),
                        MANIFEST_INITIAL_CAPACITY,
                        "even the real size reserves only a modest start"
                    );
                    assert_eq!(
                        manifest_size_hint(i64::MAX),
                        MANIFEST_INITIAL_CAPACITY,
                        "a bogus hint cannot ask for an impossible allocation"
                    );
                    const {
                        assert!(
                            MAX_MANIFEST_BYTES > LARGEST_DECODED,
                            "the decode cap must admit the real largest manifest"
                        );
                        assert!(
                            MAX_MANIFEST_COMPRESSED > LARGEST_COMPRESSED,
                            "the compressed cap must admit the real largest manifest"
                        );
                    }
                },
            ),
            ("only_transient_statuses_are_retryable", &|| {
                // Pinned as a table rather than a prose claim: a retryable
                // status must be one where a second identical request could
                // come back different.
                for s in [408, 429, 500, 502, 503, 504, 599] {
                    assert!(retryable(s), "{s} is transient and must be retried");
                }
                // The blob routes answer a missing object with a 404 and an
                // AliyunOSS `NoSuchKey` body. Retrying that cannot change the
                // answer: the id came out of this build's own `getBuild`
                // body, so it is not in a propagation window.
                for s in [400, 401, 403, 404, 405, 410, 418, 451] {
                    assert!(!retryable(s), "{s} is decided; retrying it changes nothing");
                }
            }),
            (
                "a_success_is_not_confused_with_a_retryable_failure",
                &|| {
                    // Success never reaches the verdict, which is only consulted
                    // once a response has already been judged a failure. Pinning
                    // it keeps someone from widening the rule to "not an error".
                    assert!(!retryable(200), "200 is not retryable");
                    assert!(!retryable(204), "204 is not retryable");
                },
            ),
            (
                "verdict_splits_retryable_statuses_from_decided_ones",
                &|| {
                    for status in [408, 429, 500, 503] {
                        assert!(
                            matches!(
                                verdict::<()>(anyhow::anyhow!("{status}"), retryable(status), None),
                                Retry::Retry(_)
                            ),
                            "{status} must be retried"
                        );
                    }
                    for status in [400, 403, 404] {
                        assert!(
                            matches!(
                                verdict::<()>(anyhow::anyhow!("{status}"), retryable(status), None),
                                Retry::Fatal(_)
                            ),
                            "{status} must stop the fetch"
                        );
                    }
                },
            ),
            (
                "a_production_prefix_keeps_its_build_segment_when_an_id_is_joined",
                &|| {
                    // Production `url_prefix` values from `getBuild` end in the
                    // build id, not in a `/`. Appending a blob must keep that
                    // segment and add the id below it — joining straight onto a
                    // slashless base would drop the build id.
                    let prefix = "https://autopatchhk.yuanshen.com/client_app/sophon/chunks/cxhpq4g4rgg0/sMXGW2ll3Fuu";
                    let id = "manifest_671e1a92a6cf53ff_8d4dfb34d2ee2cf64aae45a9b1ecf58d";
                    let url = join_url(prefix, id).expect("the production prefix resolves");
                    assert_eq!(
                        url.as_str(),
                        format!("{prefix}/{id}"),
                        "the build id stays in the path and the blob id is appended below it"
                    );
                },
            ),
            (
                "blob_ids_admit_production_shapes_and_refuse_redirects",
                &|| {
                    let prefix = "https://autopatchhk.yuanshen.com/client_app/sophon/manifests/cxhpq4g4rgg0/sMXGW2ll3Fuu";
                    // The real id from the captured build 7.1.0 body plus the
                    // documented chunk shapes and this crate's test ids: none
                    // may be rejected as a redirect.
                    for id in [
                        "manifest_671e1a92a6cf53ff_8d4dfb34d2ee2cf64aae45a9b1ecf58d",
                        "ddb31a9f",
                        "321c3cf486ed509164edec1e1981fec8",
                        "manifest",
                        "abc123",
                    ] {
                        let url = join_url(prefix, id)
                            .unwrap_or_else(|e| panic!("production id {id:?} refused: {e:#}"));
                        assert_eq!(url.as_str(), format!("{prefix}/{id}"));
                    }
                    for id in [
                        "",
                        "http://evil.test/x",
                        "https:/evil.test/x",
                        "//evil.test/x",
                        "/etc/passwd",
                        "../escape",
                        "a/b/../c",
                        "x?y=1",
                        "x#frag",
                        "a\\b",
                        // A lone current-directory component resolves to the
                        // prefix URL itself, not to a blob below it.
                        ".",
                        // Percent-encoded separators and dots survive a
                        // literal-only check and are decoded downstream of
                        // the join, so the whole encoded shape is refused:
                        // encoded slash/backslash, encoded dot segments,
                        // encoded query/fragment delimiters, and a
                        // double-encoded separator.
                        "%2e",
                        "%2e%2e",
                        ".%2e",
                        "a%2fb",
                        "a%5cb",
                        "%2fetc",
                        "x%3fy=1",
                        "x%23frag",
                        "%252f",
                        "a%252fb",
                    ] {
                        assert!(join_url(prefix, id).is_err(), "{id:?} must be refused");
                    }
                },
            ),
        ];
        for (label, run) in subcases {
            println!("subcase: {label}");
            run();
        }
    }

    fn manifest_meta(base: &str) -> ChunkManifestMeta {
        ChunkManifestMeta {
            category_id: String::new(),
            category_name: String::new(),
            matching_field: "game".into(),
            manifest: crate::hyp::ManifestFile {
                id: "manifest".into(),
                ..Default::default()
            },
            chunk_download: crate::hyp::ManifestUrl::default(),
            manifest_download: crate::hyp::ManifestUrl {
                url_prefix: base.into(),
                ..Default::default()
            },
        }
    }

    /// A checksum-correct body whose protobuf does not parse is the case the
    /// old rule spent a full retry budget on. Identical bytes cannot parse
    /// better on attempt two, so the failure is final at the first request and
    /// keeps its decode context instead of gaining an "after 5 attempts" tail.
    #[tokio::test]
    async fn a_malformed_verified_manifest_is_fatal_on_the_first_attempt() {
        let malformed = b"\x0f".to_vec(); // invalid wire type 7
        let server = serve_frame(frame(&malformed));
        let mut meta = manifest_meta(&server.uri());
        meta.manifest.checksum = girpr_util_hash::md5::md5_digest(&malformed).to_hex();
        let err = fetch_manifest(&reqwest::Client::new(), &BackoffPolicy::none(), &meta)
            .await
            .expect_err("undecodable protobuf is a final answer");
        assert_eq!(
            server.hits(),
            1,
            "verified bytes cannot be fixed by re-requesting them"
        );
        let chain = format!("{err:#}");
        assert!(chain.contains("protobuf decode manifest"), "{chain}");
        assert!(
            !chain.contains("after 5 attempts"),
            "a fatal answer must not be dressed up as exhaustion: {chain}"
        );
    }

    /// The other half of the ordering: bytes that fail the checksum never
    /// reach the parser, and an incomplete body from the origin may be complete
    /// on the next try. A checksum mismatch keeps the full retry budget.
    #[tokio::test]
    async fn an_unverified_manifest_is_still_retried_to_the_cap() {
        let server = serve_frame(frame(b"not protobuf"));
        let mut meta = manifest_meta(&server.uri());
        meta.manifest.checksum = "00000000000000000000000000000000".into();
        let err = fetch_manifest(&reqwest::Client::new(), &BackoffPolicy::none(), &meta)
            .await
            .expect_err("an unverified body cannot be published");
        assert_eq!(
            server.hits(),
            ATTEMPTS as usize,
            "a torn body may arrive whole on a later attempt"
        );
        let chain = format!("{err:#}");
        assert!(chain.contains("manifest checksum mismatch"), "{chain}");
        assert!(chain.contains("after 5 attempts"), "{chain}");
    }

    /// A descriptor checksum that is not a plausible MD5 spelling — empty,
    /// short, or not hex at all — can never equal the observed hex, so the
    /// mismatch is final on the first attempt instead of five identical
    /// re-downloads. A well-formed but wrong spelling (here upper-case, to
    /// pin that plausibility is case-insensitive hex) keeps the full budget,
    /// because a torn body may still arrive whole.
    #[tokio::test]
    async fn a_manifest_checksum_that_cannot_match_is_final_on_the_first_attempt() {
        for garbage in [
            "",
            "not-a-digest",
            "abc123",
            "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
        ] {
            let server = serve_frame(frame(b"not protobuf"));
            let mut meta = manifest_meta(&server.uri());
            meta.manifest.checksum = garbage.into();
            let err = fetch_manifest(&reqwest::Client::new(), &BackoffPolicy::none(), &meta)
                .await
                .expect_err("an unmatchable checksum cannot verify");
            assert_eq!(
                server.hits(),
                1,
                "checksum {garbage:?} can match no body: one attempt, not the cap"
            );
            let chain = format!("{err:#}");
            assert!(chain.contains("manifest checksum mismatch"), "{chain}");
            assert!(
                !chain.contains("after 5 attempts"),
                "a fatal answer must not be dressed up as exhaustion: {chain}"
            );
        }

        let server = serve_frame(frame(b"not protobuf"));
        let mut meta = manifest_meta(&server.uri());
        meta.manifest.checksum = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into();
        let err = fetch_manifest(&reqwest::Client::new(), &BackoffPolicy::none(), &meta)
            .await
            .expect_err("a well-formed wrong checksum cannot verify");
        assert_eq!(
            server.hits(),
            ATTEMPTS as usize,
            "a well-formed wrong checksum keeps the retry budget"
        );
        let chain = format!("{err:#}");
        assert!(chain.contains("manifest checksum mismatch"), "{chain}");
        assert!(chain.contains("after 5 attempts"), "{chain}");
    }

    /// A manifest body that decodes past the decoded ceiling crosses it on
    /// every attempt, so the fetch is final on the first request — the same
    /// answer the chunk path gives an over-cap body — instead of five
    /// re-downloads of a blob that cannot shrink. The payload is one byte
    /// past the ceiling (zeros, so the compressed frame stays small).
    #[tokio::test]
    async fn a_manifest_body_past_the_decoded_ceiling_is_final_on_the_first_attempt() {
        let payload = vec![0u8; (MAX_MANIFEST_BYTES + 1) as usize];
        let server = serve_frame(frame(&payload));
        let mut meta = manifest_meta(&server.uri());
        meta.manifest.checksum = girpr_util_hash::md5::md5_digest(&payload).to_hex();
        let err = fetch_manifest(&reqwest::Client::new(), &BackoffPolicy::none(), &meta)
            .await
            .expect_err("a body past the ceiling cannot be a manifest");
        assert_eq!(server.hits(), 1, "over-cap is final, not five re-downloads");
        let chain = format!("{err:#}");
        assert!(chain.contains("bytes this blob may hold"), "{chain}");
        assert!(
            !chain.contains("after 5 attempts"),
            "a fatal answer must not be dressed up as exhaustion: {chain}"
        );
    }

    #[tokio::test]
    async fn a_retryable_manifest_status_is_retried_to_the_cap() {
        let server = serve_status(500).await;
        let meta = manifest_meta(&server.uri());
        let client = reqwest::Client::new();
        let err = fetch_manifest(&client, &BackoffPolicy::none(), &meta)
            .await
            .expect_err("the origin never recovers");
        assert_eq!(
            server.hits().await,
            ATTEMPTS as usize,
            "a 500 is retried on every allowed attempt"
        );
        let chain = format!("{err:#}");
        assert!(chain.contains("after 5 attempts"), "{chain}");
    }

    #[tokio::test]
    async fn a_terminal_manifest_status_is_not_retried() {
        let server = serve_status(404).await;
        let meta = manifest_meta(&server.uri());
        let client = reqwest::Client::new();
        let err = fetch_manifest(&client, &BackoffPolicy::none(), &meta)
            .await
            .expect_err("the build has no such manifest");
        assert_eq!(server.hits().await, 1, "the origin answered definitively");
        let chain = format!("{err:#}");
        assert!(
            !chain.contains("after "),
            "a fatal answer must not be dressed up as exhaustion: {chain}"
        );
    }

    /// A `3xx` with no `Location` is not a usable blob on either streamed
    /// path: the manifest fetch and the chunk fetch both refuse it on the
    /// first attempt, with the status in the error, instead of feeding a
    /// redirect body to the decoder.
    #[tokio::test]
    async fn a_redirect_without_a_location_is_refused_on_both_streamed_paths() {
        let manifest_server = serve_status(302).await;
        let meta = manifest_meta(&manifest_server.uri());
        let client = reqwest::Client::new();
        let err = fetch_manifest(&client, &BackoffPolicy::none(), &meta)
            .await
            .expect_err("a bare redirect is not a manifest");
        assert_eq!(
            manifest_server.hits().await,
            1,
            "a decided status is final, not five decoder failures"
        );
        let chain = format!("{err:#}");
        assert!(chain.contains("302"), "{chain}");
        assert!(
            !chain.contains("after 5 attempts"),
            "a fatal answer must not be dressed up as exhaustion: {chain}"
        );

        let chunk_server = ScriptedServer::start(vec![Reply::new(302, b"not a chunk")]);
        let (result, sink, _consumed) = chunk_from_server(&chunk_server, 10, 10).await;
        let err = result.expect_err("a bare redirect is not a chunk");
        assert_eq!(chunk_server.hits(), 1, "a decided status is final");
        let chain = format!("{err:#}");
        assert!(chain.contains("302"), "{chain}");
        assert!(!chain.contains("after 5 attempts"), "{chain}");
        assert!(sink.is_empty(), "nothing was written");
    }

    /// A hostile manifest id is refused at the fetch boundary, before any
    /// request: validation is wired into `fetch_manifest`, not only the seam.
    #[tokio::test]
    async fn a_hostile_manifest_id_is_refused_before_a_request() {
        let server = serve_status(200).await;
        let mut meta = manifest_meta(&server.uri());
        meta.manifest.id = "..".into();
        let client = reqwest::Client::new();
        let err = fetch_manifest(&client, &BackoffPolicy::none(), &meta)
            .await
            .expect_err("the id is refused");
        assert!(format!("{err:#}").contains("parent component"), "{err:#}");
        assert_eq!(
            server.hits().await,
            0,
            "no request was sent for a hostile id"
        );
    }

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

    /// A manifest holding one file entry with `empty_chunks` empty chunk
    /// entries: two wire bytes apiece, the cheapest entry a body can carry.
    fn chunk_bomb_raw(empty_chunks: usize) -> Vec<u8> {
        let mut file = Vec::new();
        for _ in 0..empty_chunks {
            wire_len_field(2, &[], &mut file);
        }
        let mut raw = Vec::new();
        wire_len_field(1, &file, &mut raw);
        raw
    }

    /// The patch walk sums every repeated field into one aggregate: two
    /// tags apiece holding one empty delete file apiece is four entries,
    /// so a cap of three refuses it and four admits it. It also resumes
    /// behind a skipped group inside a patch file: one patch file plus two
    /// patch infos behind a group is three entries against the aggregate
    /// cap.
    #[test]
    fn patch_entry_counts_sum_every_repeated_field() {
        let mut patch = Vec::new();
        for _ in 0..2 {
            let mut collection = Vec::new();
            wire_len_field(1, &[], &mut collection);
            let mut tag = Vec::new();
            wire_len_field(2, &collection, &mut tag);
            wire_len_field(2, &tag, &mut patch);
        }
        assert!(ensure_patch_manifest_entry_counts_with_cap(&patch, 4).is_ok());
        let err = ensure_patch_manifest_entry_counts_with_cap(&patch, 3)
            .expect_err("one past the aggregate cap is refused");
        assert!(
            format!("{err:#}").contains("patch manifest entry count 4"),
            "{err:#}"
        );

        // Behind a group inside a patch file, the infos are counted too.
        let mut file = Vec::new();
        wire_group(99, &[], &mut file);
        for _ in 0..2 {
            wire_len_field(4, &[], &mut file);
        }
        let mut raw = Vec::new();
        wire_len_field(1, &file, &mut raw);
        assert!(ensure_patch_manifest_entry_counts_with_cap(&raw, 3).is_ok());
        let err = ensure_patch_manifest_entry_counts_with_cap(&raw, 2)
            .expect_err("patch infos behind a group are counted");
        assert!(
            format!("{err:#}").contains("patch manifest entry count 3"),
            "{err:#}"
        );
    }

    /// Append one group field (start tag, raw contents, end tag) to `out`.
    fn wire_group(number: u64, contents: &[u8], out: &mut Vec<u8>) {
        wire_varint((number << 3) | 3, out);
        out.extend_from_slice(contents);
        wire_varint((number << 3) | 4, out);
    }

    /// The same count bomb hidden behind a skipped group: the decoder
    /// resumes after the group and would allocate a struct per chunk there,
    /// so the count refusal fires on the entries behind it — first attempt,
    /// before any decode, which the trailing garbage byte proves (a decoder
    /// that ran would report it, after allocating for every chunk).
    #[tokio::test]
    async fn a_group_hidden_chunk_bomb_is_refused_before_decode_without_a_retry() {
        let mut file = Vec::new();
        wire_varint((99 << 3) | 3, &mut file);
        wire_varint((99 << 3) | 4, &mut file);
        for _ in 0..MAX_MANIFEST_CHUNKS + 1 {
            wire_len_field(2, &[], &mut file);
        }
        file.push(0x0f); // invalid wire type 7: decode would fail on this
        let mut raw = Vec::new();
        wire_len_field(1, &file, &mut raw);
        let server = serve_frame(frame(&raw));
        let mut meta = manifest_meta(&server.uri());
        meta.manifest.checksum = girpr_util_hash::md5::md5_digest(&raw).to_hex();
        let err = fetch_manifest(&reqwest::Client::new(), &BackoffPolicy::none(), &meta)
            .await
            .expect_err("a chunk bomb behind a group is refused");
        assert_eq!(
            server.hits(),
            1,
            "verified bytes cannot be fixed by re-requesting them"
        );
        let chain = format!("{err:#}");
        assert!(chain.contains("chunk entry count"), "{chain}");
        assert!(
            !chain.contains("protobuf decode"),
            "the count check ran before the decoder: {chain}"
        );
        assert!(
            !chain.contains("after 5 attempts"),
            "a fatal answer must not be dressed up as exhaustion: {chain}"
        );
    }

    /// A body carrying more empty chunk entries than the cap is refused with
    /// the count error on the first attempt — before the decoder runs, which
    /// the trailing garbage byte proves: undecodable bytes would have
    /// reported as a protobuf failure instead. The refusal is fatal because
    /// the verified bytes cannot become acceptable on a retry.
    #[tokio::test]
    async fn a_chunk_count_bomb_is_refused_before_decode_without_a_retry() {
        let mut raw = chunk_bomb_raw(MAX_MANIFEST_CHUNKS + 1);
        raw.push(0x0f); // invalid wire type 7: decode would fail on this
        let server = serve_frame(frame(&raw));
        let mut meta = manifest_meta(&server.uri());
        meta.manifest.checksum = girpr_util_hash::md5::md5_digest(&raw).to_hex();
        let err = fetch_manifest(&reqwest::Client::new(), &BackoffPolicy::none(), &meta)
            .await
            .expect_err("an entry-count bomb is refused");
        assert_eq!(
            server.hits(),
            1,
            "verified bytes cannot be fixed by re-requesting them"
        );
        let chain = format!("{err:#}");
        assert!(chain.contains("chunk entry count"), "{chain}");
        assert!(
            !chain.contains("protobuf decode"),
            "the count check ran before the decoder: {chain}"
        );
        assert!(
            !chain.contains("after 5 attempts"),
            "a fatal answer must not be dressed up as exhaustion: {chain}"
        );
    }

    /// Drive `stream_chunk_to` against a canned origin serving one frame,
    /// returning the outcome, the requests the origin saw and the sink.
    async fn chunk_from_server(
        server: &ScriptedServer,
        expected: u64,
        max_compressed: u64,
    ) -> (Result<ChunkDigest>, Vec<u8>, u64) {
        let client = reqwest::Client::new();
        let backoff = BackoffPolicy::none();
        let pool = DecodePool::new();
        let base = url_base(&server.uri()).expect("the canned origin resolves");
        let mut sink: Vec<u8> = Vec::new();
        let mut consumed = 0u64;
        let result = stream_chunk_to(ChunkFetch {
            client: &client,
            backoff: &backoff,
            base: &base,
            id: "chunk1",
            decoders: &pool,
            expected,
            max_compressed,
            consumed: &mut consumed,
            sink: &mut sink,
            tap: None,
        })
        .await;
        (result, sink, consumed)
    }

    /// A raw body streams verbatim into the sink: no frame is decoded, the
    /// returned count is the file's bytes, and `consumed` charges exactly
    /// what crossed the wire.
    #[tokio::test]
    async fn a_raw_body_streams_verbatim_and_counts_what_crossed() {
        let body = b"raw-bundle-bytes, not a zstd frame at all".to_vec();
        let server = serve_frame(body.clone());
        let client = reqwest::Client::new();
        let backoff = BackoffPolicy::none();
        let base = url_base(&server.uri()).expect("the canned origin resolves");
        let mut sink = std::io::Cursor::new(Vec::new());
        let mut consumed = 0u64;
        let written = stream_raw_file(RawFileFetch {
            client: &client,
            backoff: &backoff,
            base: &base,
            id: "bundle1",
            max_bytes: body.len() as u64,
            consumed: &mut consumed,
            sink: &mut sink,
        })
        .await
        .expect("the raw body streams");
        assert_eq!(written, body.len() as u64);
        assert_eq!(consumed, body.len() as u64);
        assert_eq!(sink.into_inner(), body, "the sink holds the served bytes");
        assert_eq!(server.requests().len(), 1, "one attempt sufficed");
    }

    /// A raw body past the caller's declared cap is refused at the piece
    /// that crossed it: fatal on the first attempt, the crossing piece
    /// counted in `consumed`, nothing of it written.
    #[tokio::test]
    async fn a_raw_body_past_the_declared_cap_is_refused_and_counted() {
        let body = vec![b'x'; 64];
        let server = serve_frame(body.clone());
        let client = reqwest::Client::new();
        let backoff = BackoffPolicy::none();
        let base = url_base(&server.uri()).expect("the canned origin resolves");
        let mut sink = std::io::Cursor::new(Vec::new());
        let mut consumed = 0u64;
        let err = stream_raw_file(RawFileFetch {
            client: &client,
            backoff: &backoff,
            base: &base,
            id: "bundle1",
            max_bytes: 10,
            consumed: &mut consumed,
            sink: &mut sink,
        })
        .await
        .expect_err("a body past the cap must be refused");
        let chain = format!("{err:#}");
        assert!(chain.contains("exceeded the 10 bytes"), "{chain}");
        assert!(!chain.contains("after 5 attempts"), "{chain}");
        assert_eq!(consumed, body.len() as u64, "the crossing piece is counted");
        assert!(
            sink.into_inner().is_empty(),
            "the crossing piece was not written"
        );
        assert_eq!(
            server.requests().len(),
            1,
            "an over-cap body is not retried"
        );
    }

    /// An origin that accepts the connection but never sends response headers
    /// ends each manifest attempt at the named header deadline:
    /// transport-class, so the whole attempt budget is spent and the bound
    /// is the reported cause. Nothing ever arrives in this half, so it
    /// runs on a paused clock: the bound is the only timer in play.
    #[tokio::test(start_paused = true)]
    async fn a_headerless_manifest_response_times_out_and_is_retried() {
        let (uri, hits) = stalled_headers_origin().await;
        let client = reqwest::Client::new();
        let err = tokio::time::timeout(
            Duration::from_secs(5),
            fetch_verified_blob_with_header_deadline(
                &client,
                &BackoffPolicy::none(),
                &uri,
                "manifest1",
                "00000000000000000000000000000000",
                0,
                Duration::from_millis(20),
                |raw: &[u8], _attempt: u32| -> Result<usize> { Ok(raw.len()) },
            ),
        )
        .await
        .expect("the stalled headers must hit the named deadline")
        .expect_err("a headerless response cannot be decoded");
        let chain = format!("{err:#}");
        assert!(
            chain.contains("waiting for response headers"),
            "the header wait must be the reported cause: {chain}"
        );
        assert!(
            chain.contains("timed out after 20ms"),
            "the attempt must end at the bound: {chain}"
        );
        assert!(
            chain.contains("after 5 attempts"),
            "a header timeout is retried, not fatal: {chain}"
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            5,
            "one fresh connection per attempt"
        );
    }

    /// Headers arriving inside the bound succeed unchanged, checksum and
    /// parse included: the reply is held at its gate until the request is
    /// observed there, then let through well inside the two-second bound.
    /// This half stays on a real clock: the bound has to race a real
    /// arrival and release.
    #[tokio::test]
    async fn headers_inside_the_bound_still_decode_a_manifest_on_the_first_attempt() {
        let client = reqwest::Client::new();
        // Headers that arrive inside the bound are unchanged: the reply is
        // held at its gate until the request is observed there, then let
        // through, and the answer verifies and parses on the first attempt.
        let payload = vec![9u8; 4096];
        let compressed = frame(&payload);
        let checksum = girpr_util_hash::md5::md5_digest(&payload).to_hex();
        let mut gated = gated_reply_origin(compressed.clone()).await;
        let uri = gated.uri.clone();
        let client = client.clone();
        let checksum = checksum.clone();
        let payload_len = payload.len() as i64;
        let fetch = tokio::spawn(async move {
            fetch_verified_blob_with_header_deadline(
                &client,
                &BackoffPolicy::none(),
                &uri,
                "manifest1",
                &checksum,
                payload_len,
                Duration::from_secs(2),
                |raw: &[u8], _attempt: u32| -> Result<usize> { Ok(raw.len()) },
            )
            .await
        });
        let arrived = tokio::time::timeout(Duration::from_secs(5), gated.arrivals.recv())
            .await
            .map(|received| received.is_some())
            .unwrap_or(false);
        // Release before asserting, so a failed wait cannot strand the
        // fetch behind a gate nobody opens.
        let _ = gated.release.send(true);
        assert!(arrived, "the request reaches the gated origin");
        let decoded_len = tokio::time::timeout(Duration::from_secs(5), fetch)
            .await
            .expect("the released fetch finishes")
            .expect("the fetch task stays joined")
            .expect("headers inside the bound still succeed");
        assert_eq!(decoded_len, payload.len());
        assert_eq!(gated.hits.load(Ordering::SeqCst), 1, "no retry was spent");
    }

    /// An origin that accepts the connection but never sends response headers
    /// ends each chunk attempt at the named header deadline:
    /// transport-class, so the whole attempt budget is spent, nothing is
    /// written to the sink and nothing is charged as consumed. Nothing
    /// ever arrives in this half, so it runs on a paused clock: the bound
    /// is the only timer in play.
    #[tokio::test(start_paused = true)]
    async fn a_headerless_chunk_response_times_out_and_is_retried() {
        let (uri, hits) = stalled_headers_origin().await;
        let client = reqwest::Client::new();
        let backoff = BackoffPolicy::none();
        let pool = DecodePool::new();
        let base = url_base(&uri).expect("the stalled origin resolves");
        let mut sink: Vec<u8> = Vec::new();
        let mut consumed = 0u64;
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            stream_chunk_to_with_header_deadline(
                ChunkFetch {
                    client: &client,
                    backoff: &backoff,
                    base: &base,
                    id: "chunk1",
                    decoders: &pool,
                    expected: 4096,
                    max_compressed: 4096,
                    consumed: &mut consumed,
                    sink: &mut sink,
                    tap: None,
                },
                Duration::from_millis(20),
            ),
        )
        .await
        .expect("the stalled headers must hit the named deadline");
        let err = result.expect_err("a headerless response cannot be a chunk");
        let chain = format!("{err:#}");
        assert!(
            chain.contains("waiting for response headers"),
            "the header wait must be the reported cause: {chain}"
        );
        assert!(
            chain.contains("timed out after 20ms"),
            "the attempt must end at the bound: {chain}"
        );
        assert!(
            chain.contains("after 5 attempts"),
            "a header timeout is retried, not fatal: {chain}"
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            5,
            "one fresh connection per attempt"
        );
        assert_eq!(consumed, 0, "no body bytes crossed the wire");
        assert!(sink.is_empty(), "nothing was written");
    }

    /// Headers arriving inside the bound succeed unchanged: the reply is
    /// held at its gate until the request is observed there, then let
    /// through well inside the two-second bound, and the answer downloads
    /// on the first attempt. This half stays on a real clock: the bound
    /// has to race a real arrival and release.
    #[tokio::test]
    async fn headers_inside_the_bound_still_download_a_chunk_on_the_first_attempt() {
        let client = reqwest::Client::new();
        // Headers that arrive inside the bound are unchanged: the reply is
        // held at its gate until the request is observed there, then let
        // through, and the answer downloads on the first attempt.
        let payload = vec![7u8; 4096];
        let compressed = frame(&payload);
        let mut gated = gated_reply_origin(compressed.clone()).await;
        let base = url_base(&gated.uri).expect("the gated origin resolves");
        let client = client.clone();
        let expected = payload.len() as u64;
        let max_compressed = compressed.len() as u64;
        let fetch = tokio::spawn(async move {
            let backoff = BackoffPolicy::none();
            let pool = DecodePool::new();
            let mut sink: Vec<u8> = Vec::new();
            let mut consumed = 0u64;
            let result = stream_chunk_to_with_header_deadline(
                ChunkFetch {
                    client: &client,
                    backoff: &backoff,
                    base: &base,
                    id: "chunk1",
                    decoders: &pool,
                    expected,
                    max_compressed,
                    consumed: &mut consumed,
                    sink: &mut sink,
                    tap: None,
                },
                Duration::from_secs(2),
            )
            .await;
            result.map(|digest| (digest, sink, consumed))
        });
        let arrived = tokio::time::timeout(Duration::from_secs(5), gated.arrivals.recv())
            .await
            .map(|received| received.is_some())
            .unwrap_or(false);
        // Release before asserting, so a failed wait cannot strand the
        // fetch behind a gate nobody opens.
        let _ = gated.release.send(true);
        assert!(arrived, "the request reaches the gated origin");
        let (digest, sink, _consumed) = tokio::time::timeout(Duration::from_secs(5), fetch)
            .await
            .expect("the released fetch finishes")
            .expect("the fetch task stays joined")
            .expect("headers inside the bound still succeed");
        assert_eq!(sink, payload, "the sink got the decoded bytes");
        assert_eq!(digest.compressed_bytes, compressed.len() as u64);
        assert_eq!(gated.hits.load(Ordering::SeqCst), 1, "no retry was spent");
    }

    /// The ceiling check itself: exactly at a ceiling is admitted, one byte
    /// past either declared size is refused, and the measured largest chunk
    /// sits comfortably under both ceilings.
    #[test]
    fn chunk_size_ceilings_admit_measured_chunks_and_refuse_absurd_ones() {
        const LARGEST_MEASURED_COMPRESSED: u64 = 3_689_476;
        const LARGEST_SAMPLED_UNCOMPRESSED: u64 = 1_626_019;
        const {
            assert!(
                MAX_CHUNK_COMPRESSED > LARGEST_MEASURED_COMPRESSED,
                "the compressed ceiling must admit the largest measured chunk"
            );
            assert!(
                MAX_CHUNK_UNCOMPRESSED > LARGEST_SAMPLED_UNCOMPRESSED,
                "the decompressed ceiling must admit the sampled measured chunks"
            );
        }
        assert!(
            ensure_chunk_sizes_within_ceiling(MAX_CHUNK_UNCOMPRESSED, MAX_CHUNK_COMPRESSED).is_ok(),
            "exactly at both ceilings is admitted"
        );
        assert!(
            ensure_chunk_sizes_within_ceiling(MAX_CHUNK_UNCOMPRESSED + 1, 1).is_err(),
            "one byte past the decompressed ceiling is refused"
        );
        assert!(
            ensure_chunk_sizes_within_ceiling(1, MAX_CHUNK_COMPRESSED + 1).is_err(),
            "one byte past the compressed ceiling is refused"
        );
        assert!(
            ensure_chunk_sizes_within_ceiling(0, 0).is_ok(),
            "zero is admitted"
        );
    }

    /// A manifest claiming a chunk past the ceilings is refused before any
    /// request is sent, so no declared size can put ~that many bytes on
    /// disk: the origin sees nothing and the sink stays empty. Both declared
    /// sizes are pinned, each on its own.
    #[tokio::test]
    async fn a_chunk_declared_past_the_ceiling_is_refused_before_a_request() {
        for (label, expected, max_compressed) in [
            ("uncompressed", MAX_CHUNK_UNCOMPRESSED + 1, 4096),
            ("compressed", 4096, MAX_CHUNK_COMPRESSED + 1),
            ("both absurd", u64::MAX / 4, u64::MAX / 4),
        ] {
            let payload = vec![7u8; 4096];
            let server = serve_frame(frame(&payload));
            let (result, sink, _consumed) =
                chunk_from_server(&server, expected, max_compressed).await;
            let err = result.expect_err("an over-ceiling declaration is a content error");
            let chain = format!("{err:#}");
            assert!(
                chain.contains("exceeds the maximum of"),
                "{label}: the refusal names the ceiling: {chain}"
            );
            assert_eq!(
                server.hits(),
                0,
                "{label}: no request was sent for an over-ceiling chunk"
            );
            assert!(sink.is_empty(), "{label}: nothing was written");
        }
    }

    /// A normal chunk under the ceilings completes unchanged through
    /// `stream_chunk_to`: same bytes, same digest the buffered decode
    /// computes, and the wire count charged to `consumed`.
    #[tokio::test]
    async fn a_normal_chunk_completes_unchanged() {
        let payload: Vec<u8> = (0..8 * 1024).map(|i| (i % 251) as u8).collect();
        let compressed = frame(&payload);
        let server = serve_frame(compressed.clone());
        let (result, sink, consumed) =
            chunk_from_server(&server, payload.len() as u64, compressed.len() as u64).await;
        let digest = result.expect("a normal chunk downloads");
        assert_eq!(sink, payload, "the sink got the decoded bytes");
        assert_eq!(digest.bytes, sink.len() as u64);
        assert_eq!(digest.compressed_bytes, compressed.len() as u64);
        assert_eq!(
            digest.md5.to_hex(),
            girpr_util_hash::md5::md5_digest(&sink).to_hex(),
            "the same digest as the buffered path"
        );
        assert_eq!(
            consumed,
            compressed.len() as u64,
            "the wire bytes are charged"
        );
        assert_eq!(server.hits(), 1);
    }

    /// A tap that refuses every write, the disk-full shape a staging temp
    /// file presents when the store's volume is out of room.
    struct FailingTap;

    impl Write for FailingTap {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("tap write failed"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl ChunkSink for FailingTap {
        fn restart(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Drive `stream_chunk_to` against `server` with a tap slot supplied by
    /// the caller, returning the outcome and the wire count. The tap arrives
    /// as a `dyn` so each test picks its concrete writer the way the facade
    /// picks its temp-file wrapper.
    async fn chunk_from_server_tapped<'a>(
        uri: &str,
        expected: u64,
        max_compressed: u64,
        sink: &'a mut Vec<u8>,
        tap: Option<&'a mut (dyn ChunkSink + Send)>,
    ) -> (Result<ChunkDigest>, u64) {
        let client = reqwest::Client::new();
        let backoff = BackoffPolicy::none();
        let pool = DecodePool::new();
        let base = url_base(uri).expect("the origin resolves");
        let mut consumed = 0u64;
        let result = stream_chunk_to(ChunkFetch {
            client: &client,
            backoff: &backoff,
            base: &base,
            id: "chunk1",
            decoders: &pool,
            expected,
            max_compressed,
            consumed: &mut consumed,
            sink,
            tap,
        })
        .await;
        (result, consumed)
    }

    /// The tap receives exactly the compressed bytes the origin served, on a
    /// first-attempt success, and charges nothing extra to `consumed`: the
    /// tap is a copy of the wire, not a second wire.
    #[tokio::test]
    async fn the_tap_receives_exactly_the_served_compressed_bytes() {
        let payload: Vec<u8> = (0..8 * 1024).map(|i| (i % 251) as u8).collect();
        let compressed = frame(&payload);
        let server = serve_frame(compressed.clone());
        let mut sink: Vec<u8> = Vec::new();
        let mut tap: Vec<u8> = Vec::new();
        let (result, consumed) = chunk_from_server_tapped(
            &server.uri(),
            payload.len() as u64,
            compressed.len() as u64,
            &mut sink,
            Some(&mut tap),
        )
        .await;
        let digest = result.expect("a normal chunk downloads");
        assert_eq!(tap, compressed, "the tap holds the served frame verbatim");
        assert_eq!(sink, payload, "the sink got the decoded bytes");
        assert_eq!(digest.bytes, payload.len() as u64);
        assert_eq!(digest.compressed_bytes, compressed.len() as u64);
        assert_eq!(
            consumed,
            compressed.len() as u64,
            "the tap does not double-count the wire"
        );
        assert_eq!(server.hits(), 1);
    }

    /// A loopback origin that drops the connection mid-body on its first
    /// hit — headers promise the whole frame, half of it arrives, the socket
    /// goes away — and answers whole on every later hit. Modelled on the
    /// dropped-connection origins in `test_http` and the persistent tests:
    /// each connection gets its own task so the retried attempt opens a
    /// fresh socket while the dropped one settles.
    async fn dropping_once_origin(
        compressed: Vec<u8>,
    ) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let uri = format!("http://{}", listener.local_addr().expect("addr"));
        let hits = Arc::new(AtomicUsize::new(0));
        let accepted = Arc::clone(&hits);
        let compressed = Arc::new(compressed);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                // Count at accept and keep the ordinal for this connection:
                // the first hit is the one that drops.
                let hit = accepted.fetch_add(1, Ordering::SeqCst);
                let compressed = Arc::clone(&compressed);
                tokio::spawn(async move {
                    let mut request = [0u8; 1024];
                    let _ = socket.read(&mut request).await;
                    let mut response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        compressed.len()
                    )
                    .into_bytes();
                    if hit == 0 {
                        response.extend_from_slice(&compressed[..compressed.len() / 2]);
                    } else {
                        response.extend_from_slice(&compressed);
                    }
                    let _ = socket.write_all(&response).await;
                    let _ = socket.flush().await;
                    // The socket drops here: on the first hit that is
                    // mid-body (the headers promised the whole frame).
                });
            }
        });
        (uri, hits)
    }

    /// On a retry the tap restarts with the sink: the partial capture of the
    /// dropped attempt is truncated away, so after the good attempt the tap
    /// holds only that attempt's frame — while `consumed` keeps both
    /// attempts' wire bytes, because both crossed the wire.
    #[tokio::test]
    async fn the_tap_restarts_on_a_retry_after_a_mid_body_drop() {
        let payload = incompressible_payload(8 * 1024);
        let compressed = frame(&payload);
        let half = compressed.len() / 2;
        let (uri, hits) = dropping_once_origin(compressed.clone()).await;
        let mut sink: Vec<u8> = Vec::new();
        let mut tap: Vec<u8> = Vec::new();
        let (result, consumed) = chunk_from_server_tapped(
            &uri,
            payload.len() as u64,
            compressed.len() as u64,
            &mut sink,
            Some(&mut tap),
        )
        .await;
        result.expect("the second attempt delivers the whole frame");
        assert_eq!(
            tap, compressed,
            "only the good attempt's frame survives in the tap"
        );
        assert_eq!(sink, payload, "the sink got the decoded bytes");
        assert_eq!(
            hits.load(Ordering::SeqCst),
            2,
            "one dropped attempt and one good attempt"
        );
        assert_eq!(
            consumed,
            half as u64 + compressed.len() as u64,
            "both attempts' wire bytes are charged"
        );
    }

    /// A tap write failure is fatal-class for a chunk fetch: the fetch
    /// returns on the first request, with the tap named in the error and no
    /// retry-exhaustion tail — a disk that refuses a write is not an origin
    /// to re-ask. The piece that failed crossed the wire, so it is charged.
    #[tokio::test]
    async fn a_tap_io_failure_is_fatal_on_the_first_attempt() {
        let payload: Vec<u8> = (0..8 * 1024).map(|i| (i % 251) as u8).collect();
        let compressed = frame(&payload);
        let server = serve_frame(compressed.clone());
        let mut sink: Vec<u8> = Vec::new();
        let (result, consumed) = chunk_from_server_tapped(
            &server.uri(),
            payload.len() as u64,
            compressed.len() as u64,
            &mut sink,
            Some(&mut FailingTap),
        )
        .await;
        let err = result.expect_err("a refusing tap cannot capture the chunk");
        assert_eq!(server.hits(), 1, "a tap failure spends no retry budget");
        let chain = format!("{err:#}");
        assert!(chain.contains("write compressed tap"), "{chain}");
        assert!(chain.contains("tap write failed"), "{chain}");
        assert!(
            !chain.contains("after 5 attempts"),
            "a fatal answer must not be dressed up as exhaustion: {chain}"
        );
        assert!(consumed > 0, "the refused piece crossed the wire");
        assert!(
            consumed <= compressed.len() as u64,
            "no more than the one body was spent: {consumed}"
        );
    }

    /// Restarting a `HashingWriter` over a restartable inner throws the
    /// failed attempt away on both sides: the inner writer is restarted
    /// (its bytes gone), the digest and count start over, and the limit
    /// stays — a write past it is still refused after the restart, before
    /// any byte is forwarded or hashed. The same restart over the
    /// sinkhole discards the count the same way.
    #[test]
    fn hashing_writer_restart_resets_digest_and_count_but_keeps_the_limit() {
        let mut writer = HashingWriter::new(Vec::new(), Some(10));
        writer.write_all(b"abc").expect("the first bytes land");
        assert_eq!(writer.written(), 3);
        assert_eq!(
            writer.md5().to_hex(),
            girpr_util_hash::md5::md5_digest(b"abc").to_hex()
        );

        writer.restart().expect("restart");
        assert_eq!(writer.written(), 0, "the count starts over");
        assert_eq!(
            writer.md5().to_hex(),
            Md5::EMPTY.to_hex(),
            "the digest starts over"
        );
        assert!(writer.inner.is_empty(), "the inner writer restarted too");

        assert!(
            writer.write_all(&[0u8; 11]).is_err(),
            "the limit survives the restart"
        );
        assert_eq!(writer.written(), 0, "a refused write hashes nothing");
        assert!(writer.inner.is_empty(), "a refused write forwards nothing");

        writer
            .write_all(b"xy")
            .expect("bytes land after the restart");
        assert_eq!(writer.inner, b"xy", "only the new attempt's bytes remain");
        assert_eq!(
            writer.md5().to_hex(),
            girpr_util_hash::md5::md5_digest(b"xy").to_hex(),
            "and only they are digested"
        );

        // The sinkhole form a staging pass hashes decoded bytes into: the
        // restart discards the count exactly as the `Vec` form does.
        let mut discarding = HashingWriter::new(DiscardSink, Some(4));
        discarding.write_all(b"1234").expect("the sinkhole accepts");
        discarding.restart().expect("restart the sinkhole writer");
        assert_eq!(discarding.written(), 0);
        assert_eq!(discarding.md5().to_hex(), Md5::EMPTY.to_hex());
    }

    /// Write `bytes` as the staged blob `name` in a fresh scratch tree and
    /// hand back the tree with its path. The tree guard rides along so the
    /// file outlives the helper.
    fn staged_blob(tag: &str, bytes: &[u8]) -> (girpr_tempdir::TempDir, std::path::PathBuf) {
        let dir = girpr_tempdir::TempDir::new("girpr_test_fetch", tag);
        let path = dir.join("chunk.zst");
        std::fs::write(&path, bytes).expect("write the staged blob");
        (dir, path)
    }

    /// A valid frame round-trips through `decode_staged_chunk`: the sink
    /// gets the payload and the digest is exact — decoded size, MD5 of the
    /// decoded bytes, and the compressed count read from the file.
    #[test]
    fn decode_staged_chunk_round_trips_a_valid_frame() {
        let payload: Vec<u8> = (0..8 * 1024).map(|i| (i % 251) as u8).collect();
        let compressed = frame(&payload);
        let (_dir, path) = staged_blob("staged_decode_valid", &compressed);
        let pool = DecodePool::new();
        let mut sink: Vec<u8> = Vec::new();
        let digest = decode_staged_chunk(
            &path,
            &pool,
            payload.len() as u64,
            MAX_CHUNK_COMPRESSED,
            &mut sink,
        )
        .expect("a valid staged frame decodes");
        assert_eq!(sink, payload, "the sink got the decoded bytes");
        assert_eq!(digest.bytes, payload.len() as u64);
        assert_eq!(
            digest.compressed_bytes,
            compressed.len() as u64,
            "the compressed count is what was read from the file"
        );
        assert_eq!(
            digest.md5.to_hex(),
            girpr_util_hash::md5::md5_digest(&sink).to_hex(),
            "the digest is of the decoded bytes"
        );
        assert_eq!(pool.pooled(), 1, "the decode context went back to the pool");
    }

    /// A truncated staged frame is an error, not a short success — the
    /// `finish` completeness check, the same discipline as the network
    /// path — and the pooled context is still handed back.
    #[test]
    fn decode_staged_chunk_refuses_a_truncated_frame() {
        let payload: Vec<u8> = (0..8 * 1024).map(|i| (i % 251) as u8).collect();
        let compressed = frame(&payload);
        let truncated = &compressed[..compressed.len() / 2];
        let (_dir, path) = staged_blob("staged_decode_truncated", truncated);
        let pool = DecodePool::new();
        let mut sink: Vec<u8> = Vec::new();
        let err = decode_staged_chunk(
            &path,
            &pool,
            payload.len() as u64,
            MAX_CHUNK_COMPRESSED,
            &mut sink,
        )
        .expect_err("a truncated frame is not a chunk");
        let chain = format!("{err:#}");
        assert!(chain.contains("zstd chunk"), "{chain}");
        assert_eq!(
            pool.pooled(),
            1,
            "the context is handed back on the failure path too"
        );
    }

    /// A frame that decodes past `expected` is refused by the limit signal,
    /// as the bytes arrive — the over-delivered shape is an error here, not
    /// a digest the caller compares.
    #[test]
    fn decode_staged_chunk_refuses_bytes_past_the_expected_limit() {
        let payload: Vec<u8> = (0..8 * 1024).map(|i| (i % 251) as u8).collect();
        let compressed = frame(&payload);
        let (_dir, path) = staged_blob("staged_decode_over_limit", &compressed);
        let pool = DecodePool::new();
        let mut sink: Vec<u8> = Vec::new();
        let err = decode_staged_chunk(&path, &pool, 1024, MAX_CHUNK_COMPRESSED, &mut sink)
            .expect_err("more bytes than expected is a refusal");
        assert!(
            format!("{err:#}").contains("more than the 1024 bytes this blob may hold"),
            "{err:#}"
        );
    }

    /// Wrong content under the limit is **not** gated by the helper: it
    /// returns `Ok` with the digest of the bytes actually staged, whose MD5
    /// is not the intended chunk's. Gating that digest is the caller's job
    /// (the consume seam falls back to the network on a mismatch) — pinned
    /// here so nobody “helpfully” moves the gate into the helper and changes
    /// the corrupt-blob fallback into an error the seam must special-case.
    #[test]
    fn decode_staged_chunk_reports_wrong_content_without_gating_it() {
        let intended: Vec<u8> = (0..4 * 1024).map(|i| (i % 251) as u8).collect();
        let mut staged = intended.clone();
        staged[100] ^= 0xFF;
        let compressed = frame(&staged);
        let (_dir, path) = staged_blob("staged_decode_wrong_content", &compressed);
        let pool = DecodePool::new();
        let mut sink: Vec<u8> = Vec::new();
        let digest = decode_staged_chunk(
            &path,
            &pool,
            intended.len() as u64,
            MAX_CHUNK_COMPRESSED,
            &mut sink,
        )
        .expect("wrong content under the limit still decodes");
        assert_eq!(sink, staged, "the staged bytes are what landed");
        assert_eq!(digest.bytes, intended.len() as u64, "the length is right");
        assert_eq!(
            digest.md5.to_hex(),
            girpr_util_hash::md5::md5_digest(&staged).to_hex(),
            "the digest is of the staged content"
        );
        assert!(
            !digest
                .md5
                .matches_hex(&girpr_util_hash::md5::md5_digest(&intended).to_hex()),
            "the caller gate, not this helper, sees the mismatch"
        );
    }

    /// A file past the compressed cap is refused before a byte is read: the
    /// sink stays empty and no decode context is ever checked out. A cap
    /// exactly at the file's length admits it (the refusal is strictly
    /// past), the same boundary the network ceilings use.
    #[test]
    fn decode_staged_chunk_refuses_an_oversized_file_before_reading() {
        let payload: Vec<u8> = (0..8 * 1024).map(|i| (i % 251) as u8).collect();
        let compressed = frame(&payload);
        let (_dir, path) = staged_blob("staged_decode_oversized", &compressed);
        let pool = DecodePool::new();
        let mut sink: Vec<u8> = Vec::new();
        let err = decode_staged_chunk(&path, &pool, payload.len() as u64, 10, &mut sink)
            .expect_err("a file past the cap is refused");
        assert!(
            format!("{err:#}").contains("exceeding the 10 byte compressed cap"),
            "{err:#}"
        );
        assert!(sink.is_empty(), "nothing was read or decoded");
        assert_eq!(
            pool.pooled(),
            0,
            "no decode context was checked out for a refused file"
        );

        let digest = decode_staged_chunk(
            &path,
            &pool,
            payload.len() as u64,
            compressed.len() as u64,
            &mut sink,
        )
        .expect("a file exactly at the cap is admitted");
        assert_eq!(digest.compressed_bytes, compressed.len() as u64);
        assert_eq!(sink, payload);
    }
}
