//! The staging executor: fetch-to-store mechanics for `--stage-only` and
//! the repair run's best-effort pre-stage pass.
//!
//! A stage unit either finds its blob already in the store (`Present`) or
//! fetches it with the compressed tap: the bytes as served land in a claimed
//! temp inside the blob's shard while the decoded bytes go to a hashing
//! sinkhole, so one network pass both verifies the chunk (decoded size +
//! uncompressed MD5) and captures the blob worth keeping. Only a gated
//! temp is published, by atomic rename, so finals are absent-or-complete.
//!
//! # Blocking-context contract
//!
//! [`stage_one`] is a synchronous function that polls the fetch future with
//! `Handle::block_on`. Only the network receive is async; the zstd decode
//! and the tap writes run synchronously on the calling thread, so a tap
//! that performs disk I/O blocks that thread for the whole body — the same
//! contract [`stream_chunk_to`](girpr_fetch::sophon::stream_chunk_to)
//! states for its sink. The executor therefore runs every unit on Tokio's
//! blocking pool (`spawn_blocking_with` + `handle.block_on` there), exactly
//! like the file tasks in `jobs`: never call `stage_one` from an async
//! runtime worker outside that pool, or the disk work starves timers and
//! network polling.
//!
//! The download reservation discipline mirrors `write_downloaded_chunk`
//! (`file::temp::sink`): reserve the manifest's declared compressed size
//! before the fetch so the ceiling holds with units in flight, then settle
//! against the bytes that really crossed the wire on every path after the
//! fetch attempt — a setup failure before any body refunds the reservation
//! whole, a gated or failed body keeps what it spent.

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::sync::Arc;

use anyhow::{Context, Result};
use futures_util::StreamExt;
use girpr_chunk_cost::nonneg;
use girpr_chunk_identity::IdentityKey;
use girpr_fetch::sophon::{ChunkFetch, DecodePool, DiscardSink, HashingWriter, stream_chunk_to};
use girpr_staging::{STAGE_TEMP_PREFIX, STAGE_TEMP_SUFFIX, StagingStore};
use girpr_util_path::atomic::ClaimedTemp;

use super::diagnostics::{self, DiagnosticsOwner};
use super::file::settle_download_reservation;
use super::install_run_limits;
use super::note_failed;
use super::plan::StageRep;
use crate::config::RunCtx;
use crate::phase::PhaseTimer;
use crate::report::{Outcome, ProgressGuard, StoppedBy, Summary};
use crate::retry::BackoffPolicy;

/// How one stage fetch concluded for the executor's fold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StageOutcome {
    /// The blob was already in the store; nothing was fetched or reserved.
    Present,
    /// The blob was fetched, gated and published; `compressed_bytes` is the
    /// count of bytes as served (the publish's exact size).
    Fetched { compressed_bytes: u64 },
}

/// Which staging pass a run is executing. The passes share the work list,
/// the window and [`stage_one`]; they differ in what a unit's conclusion
/// folds into — ticks and staged bytes for `--stage-only`, silence (plus a
/// diagnostics count on failure) for the best-effort pre-stage pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StageMode {
    /// `--stage-only`: ticks move like files, failures fail the run.
    StageOnly,
    /// Repair/update population: best-effort, never fails the run.
    Prestage,
}

/// What one staging pass tallied, for the caller's exit and flags.
#[derive(Debug, Default)]
pub(super) struct StageRunTallies {
    /// Units that failed for a reason other than the download ceiling. In
    /// prestage mode this counts best-effort population failures (already
    /// recorded in diagnostics); the caller ignores it there.
    pub failed: u64,
    /// The first failure in work-list (input) order, deterministic against
    /// completion order: the window folds counters live but keeps each
    /// unit's error in its input slot and reads the first one back here.
    pub first_error: Option<anyhow::Error>,
    /// The download ceiling stopped the pass (`StoppedBy::Download`).
    pub stopped_download: bool,
}

/// The compressed tap over a claimed temp's file: the served pieces land
/// verbatim, and a retry truncates the temp back to zero before the next
/// attempt, so the published blob is always exactly one attempt's bytes.
struct StageTap<'a>(&'a mut File);

impl Write for StageTap<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

impl girpr_fetch::sophon::ChunkSink for StageTap<'_> {
    fn restart(&mut self) -> std::io::Result<()> {
        self.0.set_len(0)?;
        self.0.seek(SeekFrom::Start(0))?;
        Ok(())
    }
}

/// Stage one blob: present ⇒ done, otherwise fetch, gate and publish.
///
/// Blocking-context contract: see the module doc. Callers run this on the
/// blocking pool; the [`Handle::block_on`] of the fetch below is what makes
/// that a requirement rather than a suggestion.
///
/// The reservation refusal stops the run
/// (`summary.stop(StoppedBy::Download)`) with the sink path's exact wording
/// and fails this unit; the executor reads `stopped_by` back to tell a
/// ceiling-stopped unit apart from a failed one.
#[allow(clippy::too_many_arguments)] // one seam's inputs: store, fetch, gate, meter
pub(super) fn stage_one(
    store: &StagingStore,
    http: &reqwest::Client,
    backoff: &BackoffPolicy,
    decoders: &DecodePool,
    handle: &tokio::runtime::Handle,
    key: IdentityKey,
    rep: &StageRep,
    summary: &Summary,
) -> Result<StageOutcome> {
    // Authoritative over the plan-time enumeration: the store lock is held
    // for the whole run, so this check cannot race a concurrent publish.
    if store.present(key) {
        return Ok(StageOutcome::Present);
    }
    let c = &rep.chunk;
    anyhow::ensure!(
        c.compressed_size >= 0 && c.uncompressed_size >= 0,
        "staged chunk {} has a negative size (compressed {}, uncompressed {})",
        c.id,
        c.compressed_size,
        c.uncompressed_size
    );
    let reserved = nonneg(c.compressed_size);
    let expected = nonneg(c.uncompressed_size);
    if !summary.reserve_download_bytes(reserved) {
        summary.stop(StoppedBy::Download);
        tracing::warn!(
            limit = ?summary.max_download_bytes(),
            have = summary.download.live(),
            "download-bytes ceiling reached -> stopping the run"
        );
        anyhow::bail!("download-bytes ceiling reached before chunk {}", c.id);
    }
    // From here the reservation is live and every exit settles it against
    // `consumed`: zero until the fetch attempt runs, so a setup failure
    // (bad prefix, uncreatable shard, unclaimable temp) refunds it whole —
    // no byte crossed the wire — exactly like the seek failure on the
    // network path.
    let mut consumed = 0u64;
    let base = match girpr_fetch::sophon::stream::url_base(rep.url_prefix.as_ref()) {
        Ok(base) => base,
        Err(e) => {
            settle_download_reservation(summary, reserved, consumed, "a body");
            return Err(e);
        }
    };
    let shard = store.shard_dir(&key.digest);
    if let Err(e) = std::fs::create_dir_all(&shard) {
        settle_download_reservation(summary, reserved, consumed, "a body");
        return Err(e).with_context(|| format!("create staging shard {}", shard.display()));
    }
    let mut tmp = match ClaimedTemp::claim(&shard, STAGE_TEMP_PREFIX, STAGE_TEMP_SUFFIX) {
        Ok(tmp) => tmp,
        Err(e) => {
            settle_download_reservation(summary, reserved, consumed, "a body");
            return Err(e).with_context(|| format!("claim staging temp in {}", shard.display()));
        }
    };
    // Polled here, on the blocking-pool thread the executor spawned: the
    // decode and tap writes below are synchronous. The decoded bytes go to
    // a hashing sinkhole (digest only); the compressed bytes go to the tap.
    let digest = {
        let mut tap = StageTap(tmp.as_file_mut());
        let mut hashing = HashingWriter::new(DiscardSink, Some(expected));
        handle.block_on(stream_chunk_to(ChunkFetch {
            client: http,
            backoff,
            base: &base,
            id: &c.id,
            decoders,
            expected,
            max_compressed: reserved,
            consumed: &mut consumed,
            sink: &mut hashing,
            tap: Some(&mut tap),
        }))
    };
    // Settle before the gates, like the sink path: the wire bytes are spent
    // whatever the gates decide, and a gate failure below must not refund
    // them.
    settle_download_reservation(summary, reserved, consumed, "a body");
    let digest = digest.with_context(|| format!("chunk {}", c.id))?;
    // The gates mirror the network chunk's post-stream checks, in the same
    // order and wording family. Compressed MD5 is not checked (girpr checks
    // it nowhere; the decoded gate is sufficient). Any failure drops the
    // temp, which `ClaimedTemp` removes — nothing is published.
    if digest.bytes != expected {
        anyhow::bail!(
            "chunk {} size mismatch: expect {} got {}",
            c.id,
            c.uncompressed_size,
            digest.bytes
        );
    }
    if !digest.md5.matches_hex(&c.uncompressed_md5) {
        tracing::debug!(
            chunk = %c.id,
            expect_md5 = %c.uncompressed_md5,
            actual_md5 = %digest.md5,
            "chunk md5 mismatch"
        );
        anyhow::bail!("chunk {} md5 mismatch", c.id);
    }
    tmp.as_file_mut().flush().context("flush staging temp")?;
    tmp.as_file()
        .sync_all()
        .with_context(|| format!("sync staging temp {}", tmp.path().display()))?;
    let compressed_bytes = digest.compressed_bytes;
    store.publish(tmp, key).with_context(|| {
        format!(
            "publish staged blob {} for chunk {}",
            store.blob_path(key).display(),
            c.id
        )
    })?;
    Ok(StageOutcome::Fetched { compressed_bytes })
}

/// Run one staging pass over `work` in a bounded window (`ctx.jobs` wide),
/// folding counters as units complete so the ticker sees them live.
///
/// `--stage-only` seeds `summary.total` from the work list (plus any ticks
/// already moved, the `run_units` budget rule), ticks each unit like a
/// file — Present⇒Skipped, Fetched⇒Repaired, Failed⇒Failed with `--fail-fast`
/// aborting new units — and tallies staged bytes per success (declared size
/// for a present blob, served bytes for a fetched one) without counting
/// consumption hits. A ceiling-stopped unit is neither a tick nor a failure
/// in either mode: the stop marker is the run's reason.
///
/// The pre-stage pass moves no ticks and no staged atomics: successes are
/// silent, failures warn and count `staging_populate_failures`, a ceiling
/// stops the remaining population silently, and it never fails the caller —
/// the unit window's network fallback is the backstop.
///
/// A dry-run stage-only pass spawns nothing and fetches nothing: it logs
/// each would-be unit and returns zero tallies (the caller skipped the
/// store prepare, so no directory or lock was ever created).
pub(super) async fn run_staging(
    ctx: &RunCtx,
    mode: StageMode,
    store: Arc<StagingStore>,
    work: Vec<(IdentityKey, StageRep)>,
    http: reqwest::Client,
    mut summary: Summary,
) -> (Summary, StageRunTallies) {
    let timer = PhaseTimer::start("staging");
    // The one ceiling install, before the first unit — the same install
    // `run_units` performs for a repair window. A prestage pass runs it
    // here so its reservations are bounded; the unit window's later install
    // writes the same values over it.
    install_run_limits(ctx, &mut summary);
    if matches!(mode, StageMode::StageOnly) {
        // Ticks moved before the window (a resumed session's survivors) are
        // part of the all-in budget, exactly as in `run_units`.
        summary.total = summary.done() + work.len() as u64;
    }
    if matches!(mode, StageMode::StageOnly) && ctx.dry_run {
        for (key, _rep) in &work {
            tracing::info!("would stage {}_{}", key.digest.to_hex(), key.size);
        }
        timer.finish();
        return (summary, StageRunTallies::default());
    }

    let summary = Arc::new(summary);
    let progress = matches!(mode, StageMode::StageOnly)
        .then(|| ProgressGuard::start(Arc::clone(&summary), ctx.output));
    let decoders: Arc<DecodePool> = Arc::new(DecodePool::new());
    let work: Arc<[(IdentityKey, StageRep)]> = Arc::from(work);

    let handle = tokio::runtime::Handle::current();
    // The dispatcher and the diagnostics owner are captured on the calling
    // thread and adopted onto the blocking pool, as in `run_units`, so a
    // population failure recorded inside a unit is attributed to this run.
    let dispatcher = tracing::dispatcher::get_default(|d| d.clone());
    let diag_owner = std::thread::current().id();
    let wording =
        girpr_async_join::Wording::new("staging unit", girpr_async_join::DEFAULT_FALLBACK);

    let mut tallies = StageRunTallies::default();
    // Each unit's error in its input slot: counters fold on completion for
    // the live ticker, but the reported first error is input-ordered.
    let mut error_slots: Vec<Option<anyhow::Error>> = (0..work.len()).map(|_| None).collect();
    {
        let total = work.len();
        let mut next = 0;
        let mut warned = false;
        let task_summary = Arc::clone(&summary);
        let indices = std::iter::from_fn(move || {
            if matches!(mode, StageMode::StageOnly) && task_summary.aborted() {
                if !warned && next < total {
                    warned = true;
                    tracing::warn!(
                        remaining = total - next,
                        "fail-fast: not starting the remaining units"
                    );
                }
                return None;
            }
            if next >= total {
                return None;
            }
            let idx = next;
            next += 1;
            Some(idx)
        });

        let task_work = Arc::clone(&work);
        let task_store = Arc::clone(&store);
        let task_http = http.clone();
        let task_decoders = Arc::clone(&decoders);
        let task_summary = Arc::clone(&summary);
        let task_backoff = ctx.backoff.clone();
        let mut tasks =
            girpr_async_join::join_iter(indices, ctx.jobs.max(1), wording.clone(), move |idx| {
                let store = Arc::clone(&task_store);
                let http = task_http.clone();
                let backoff = task_backoff.clone();
                let decoders = Arc::clone(&task_decoders);
                let summary = Arc::clone(&task_summary);
                let handle = handle.clone();
                let dispatcher = dispatcher.clone();
                let (key, rep) = task_work[idx].clone();
                let setup = move || {
                    let _dispatch = tracing::dispatcher::set_default(&dispatcher);
                    let _diag = DiagnosticsOwner::adopt(diag_owner);
                    (_dispatch, _diag)
                };
                let result = girpr_async_join::spawn_blocking_with(setup, move || {
                    stage_one(
                        &store, &http, &backoff, &decoders, &handle, key, &rep, &summary,
                    )
                });
                async move { (idx, result.await) }
            });

        while let Some((idx, result)) = tasks.next().await {
            match result {
                Ok(Ok(outcome)) => match outcome {
                    StageOutcome::Present => {
                        if matches!(mode, StageMode::StageOnly) {
                            summary.tick_outcome(Outcome::Skipped);
                            summary.add_staged_bytes(nonneg(work[idx].1.chunk.compressed_size));
                        }
                    }
                    StageOutcome::Fetched { compressed_bytes } => {
                        if matches!(mode, StageMode::StageOnly) {
                            summary.tick_outcome(Outcome::Repaired);
                            summary.add_staged_bytes(compressed_bytes);
                        }
                    }
                },
                Ok(Err(e)) => fold_stage_failure(
                    mode,
                    work[idx].0,
                    e,
                    &summary,
                    &mut tallies,
                    &mut error_slots,
                    idx,
                ),
                Err(girpr_async_join::JoinOutcome::Failed(e)) => {
                    let message = girpr_async_join::join_failure(e, &wording);
                    tracing::error!(error = %message, "staging task failed");
                    fold_stage_failure(
                        mode,
                        work[idx].0,
                        anyhow::anyhow!(message),
                        &summary,
                        &mut tallies,
                        &mut error_slots,
                        idx,
                    );
                }
                Err(girpr_async_join::JoinOutcome::Lost { why }) => {
                    let why = why.unwrap_or_else(|| "the staging unit did not report".to_string());
                    tracing::error!(error = %why, "staging task did not report");
                    fold_stage_failure(
                        mode,
                        work[idx].0,
                        anyhow::anyhow!(why),
                        &summary,
                        &mut tallies,
                        &mut error_slots,
                        idx,
                    );
                }
            }
        }
        // Release the drained window before converting the summary back.
        drop(tasks);
    }
    drop(progress);
    timer.finish();
    let summary = Arc::try_unwrap(summary).unwrap_or_else(|a| a.snapshot());
    tallies.first_error = error_slots.into_iter().find_map(|slot| slot);
    tallies.stopped_download = summary.stopped_by() == StoppedBy::Download;
    (summary, tallies)
}

/// Fold one unit's failure by mode. A download-ceiling stop is not a
/// failure in either mode (the run's stop marker carries it); any other
/// failure ticks `Failed` under `--stage-only` (fail-fast included, the
/// `note_failed` pattern) and warns + counts under prestage.
fn fold_stage_failure(
    mode: StageMode,
    key: IdentityKey,
    error: anyhow::Error,
    summary: &Summary,
    tallies: &mut StageRunTallies,
    error_slots: &mut [Option<anyhow::Error>],
    idx: usize,
) {
    if summary.stopped_by() == StoppedBy::Download {
        return;
    }
    match mode {
        StageMode::StageOnly => {
            tracing::error!("stage failed: {error:#}");
            note_failed(summary, || {});
        }
        StageMode::Prestage => {
            tracing::warn!(
                blob = format!("{}_{}", key.digest.to_hex(), key.size),
                error = %format!("{error:#}"),
                "prestage failed; the unit window falls back to the network"
            );
            diagnostics::record_staging_populate_failure();
        }
    }
    tallies.failed += 1;
    if error_slots[idx].is_none() {
        error_slots[idx] = Some(error);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    use girpr_digest::Md5;
    use girpr_staging::StagingStore;
    use girpr_util_path::atomic::ClaimedTemp;

    /// Compress `plain` into the one-frame shape the chunk endpoint serves.
    fn frame(plain: &[u8]) -> Vec<u8> {
        zstd::encode_all(plain, 0).expect("compress the fixture")
    }

    /// Publish `bytes` as `key`'s blob exactly as the executor does: claim a
    /// temp in the shard, write and sync it, then hand it to the store.
    fn publish_blob(store: &StagingStore, key: IdentityKey, bytes: &[u8]) {
        let shard = store.shard_dir(&key.digest);
        std::fs::create_dir_all(&shard).expect("create the shard");
        let mut tmp =
            ClaimedTemp::claim(&shard, STAGE_TEMP_PREFIX, STAGE_TEMP_SUFFIX).expect("claim");
        tmp.as_file_mut().write_all(bytes).expect("write the temp");
        tmp.as_file().sync_all().expect("sync the temp");
        store.publish(tmp, key).expect("publish");
    }

    /// A representative chunk + identity for `plain`, served (when fetched)
    /// by a frame of `compressed_len` bytes under `prefix`.
    fn rep_for(
        prefix: &str,
        id: &str,
        plain: &[u8],
        compressed_len: usize,
    ) -> (IdentityKey, StageRep) {
        let hex = crate::util::md5::md5_digest(plain).to_hex();
        let key = IdentityKey::new(
            Md5::try_parse_hex(&hex).expect("a test digest"),
            plain.len() as i64,
        );
        (
            key,
            StageRep {
                chunk: crate::sophon::SophonChunk {
                    id: id.into(),
                    uncompressed_md5: hex,
                    offset: 0,
                    compressed_size: compressed_len as i64,
                    uncompressed_size: plain.len() as i64,
                    unknown_field6: 0,
                    compressed_md5: String::new(),
                },
                url_prefix: Arc::from(prefix),
            },
        )
    }

    /// A canned one-shot origin: every request it accepts is counted and
    /// answered with `body` verbatim. Runs on its own thread for the rest of
    /// the test process (nextest isolates each test in its own process).
    fn serve(body: Vec<u8>) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the origin");
        let port = listener.local_addr().expect("the origin port").port();
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&hits);
        std::thread::spawn(move || {
            loop {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut request = [0u8; 4096];
                let _ = stream.read(&mut request);
                counter.fetch_add(1, AtomicOrdering::SeqCst);
                let mut response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                )
                .into_bytes();
                response.extend_from_slice(&body);
                let _ = stream.write_all(&response);
            }
        });
        (format!("http://127.0.0.1:{port}/build"), hits)
    }

    /// Run one `stage_one` on the blocking pool, the only context its
    /// `block_on` contract allows.
    async fn stage_blocking(
        store: Arc<StagingStore>,
        http: reqwest::Client,
        key: IdentityKey,
        rep: StageRep,
        summary: Arc<Summary>,
    ) -> Result<StageOutcome, anyhow::Error> {
        let decoders = Arc::new(DecodePool::new());
        let handle = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || {
            stage_one(
                &store,
                &http,
                &BackoffPolicy::none(),
                &decoders,
                &handle,
                key,
                &rep,
                &summary,
            )
        })
        .await
        .expect("the staging task finishes")
    }

    /// A blob already in the store short-circuits: no reservation, no fetch
    /// (the prefix names a closed port, so any fetch would fail the unit).
    #[tokio::test]
    async fn a_present_blob_is_not_fetched() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_staging_exec", "present");
        let store = Arc::new(StagingStore::open(dir.join("store")));
        let plain = b"already staged content";
        let (key, rep) = rep_for("http://127.0.0.1:1/build", "chunk_present", plain, 17);
        publish_blob(&store, key, &frame(plain));

        let summary = Arc::new(Summary::new());
        let outcome = stage_blocking(
            Arc::clone(&store),
            reqwest::Client::new(),
            key,
            rep,
            Arc::clone(&summary),
        )
        .await
        .expect("a present blob stages trivially");

        assert_eq!(outcome, StageOutcome::Present);
        assert_eq!(
            summary.download.live(),
            0,
            "a present blob reserves nothing"
        );
    }

    /// A fetch publishes the served compressed bytes verbatim, and the
    /// reservation settles against what crossed the wire.
    #[tokio::test]
    async fn a_fetch_publishes_the_served_bytes() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_staging_exec", "fetch");
        let store = Arc::new(StagingStore::open(dir.join("store")));
        let plain = b"fetch me into the store please";
        let served = frame(plain);
        let (prefix, hits) = serve(served.clone());
        let (key, rep) = rep_for(&prefix, "chunk_fetch", plain, served.len());

        let summary = Arc::new(Summary::new());
        let outcome = stage_blocking(
            Arc::clone(&store),
            reqwest::Client::new(),
            key,
            rep,
            Arc::clone(&summary),
        )
        .await
        .expect("the gated fetch publishes");

        match outcome {
            StageOutcome::Fetched { compressed_bytes } => {
                assert_eq!(compressed_bytes, served.len() as u64);
            }
            other => panic!("expected Fetched, got {other:?}"),
        }
        assert_eq!(hits.load(AtomicOrdering::SeqCst), 1, "one fetch");
        assert!(store.present(key), "the blob is in the store");
        assert_eq!(
            std::fs::read(store.blob_path(key)).expect("the blob reads back"),
            served,
            "the published bytes are the served compressed bytes"
        );
        assert_eq!(
            summary.download.live(),
            served.len() as u64,
            "the settled live figure is what crossed the wire"
        );
    }

    /// Wrong content from the origin fails the gate and publishes nothing:
    /// the temp is dropped, never renamed into place.
    #[tokio::test]
    async fn wrong_content_from_the_origin_publishes_nothing() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_staging_exec", "wrong");
        let store = Arc::new(StagingStore::open(dir.join("store")));
        let wanted = b"the content the manifest describes";
        let served_plain = b"a completely different payload!!!!";
        assert_eq!(wanted.len(), served_plain.len());
        let served = frame(served_plain);
        let (prefix, _hits) = serve(served.clone());
        let (key, rep) = rep_for(&prefix, "chunk_wrong", wanted, served.len());

        let summary = Arc::new(Summary::new());
        let err = stage_blocking(
            Arc::clone(&store),
            reqwest::Client::new(),
            key,
            rep,
            Arc::clone(&summary),
        )
        .await
        .expect_err("the md5 gate refuses the wrong content");

        assert!(
            format!("{err:#}").contains("md5 mismatch"),
            "the gate failure is named: {err:#}"
        );
        assert!(!store.present(key), "nothing was published");
        assert_eq!(
            summary.download.live(),
            served.len() as u64,
            "the wire bytes stay charged after the gate failure"
        );
    }

    /// A download ceiling that refuses the reservation stops the run and
    /// spends no fetch: the origin is never contacted.
    #[tokio::test]
    async fn a_ceiling_refusal_stops_without_fetching() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_staging_exec", "ceiling");
        let store = Arc::new(StagingStore::open(dir.join("store")));
        let plain = b"content behind a zero ceiling";
        let served = frame(plain);
        let (prefix, hits) = serve(served.clone());
        let (key, rep) = rep_for(&prefix, "chunk_ceiling", plain, served.len());

        let mut owned = Summary::new();
        owned.set_download_limit(Some(0));
        let summary = Arc::new(owned);
        let err = stage_blocking(
            Arc::clone(&store),
            reqwest::Client::new(),
            key,
            rep,
            Arc::clone(&summary),
        )
        .await
        .expect_err("the zero ceiling refuses the reservation");

        assert!(
            format!("{err:#}").contains("download-bytes ceiling reached"),
            "the ceiling refusal keeps the sink path's wording: {err:#}"
        );
        assert_eq!(summary.stopped_by(), StoppedBy::Download);
        assert_eq!(hits.load(AtomicOrdering::SeqCst), 0, "no fetch was spent");
        assert_eq!(summary.download.live(), 0);
        assert!(!store.present(key));
    }

    /// A dry-run stage-only pass lists its units and moves nothing: no
    /// fetch (the prefix names a closed port), no tick, no staged byte.
    #[tokio::test]
    async fn a_dry_run_stage_only_pass_fetches_nothing() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_staging_exec", "dry");
        let store = Arc::new(StagingStore::open(dir.join("store")));
        let (key, rep) = rep_for("http://127.0.0.1:1/build", "chunk_dry", b"dry content", 11);
        let mut ctx = crate::test_support::ctx_default(dir.to_path_buf());
        ctx.dry_run = true;
        ctx.stage_only = true;

        let (summary, tallies) = run_staging(
            &ctx,
            StageMode::StageOnly,
            store,
            vec![(key, rep)],
            reqwest::Client::new(),
            Summary::new(),
        )
        .await;

        assert_eq!(tallies.failed, 0);
        assert!(tallies.first_error.is_none());
        assert!(!tallies.stopped_download);
        assert_eq!(summary.done(), 0, "a dry run moves no tick");
        assert_eq!(
            summary.staged_bytes.load(AtomicOrdering::Relaxed),
            0,
            "a dry run tallies no staged byte"
        );
        assert_eq!(summary.total, 1, "the budget still names the work list");
    }

    /// The stage-only executor folds a present blob as a skipped tick plus
    /// its declared bytes, without any fetch.
    #[tokio::test]
    async fn stage_only_folds_present_as_skipped_with_declared_bytes() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_staging_exec", "fold_present");
        let store = Arc::new(StagingStore::open(dir.join("store")));
        let plain = b"present through the executor";
        let (key, rep) = rep_for("http://127.0.0.1:1/build", "chunk_fold", plain, 1234);
        publish_blob(&store, key, &frame(plain));
        let ctx = crate::test_support::ctx_default(dir.to_path_buf());

        let (summary, tallies) = run_staging(
            &ctx,
            StageMode::StageOnly,
            Arc::clone(&store),
            vec![(key, rep)],
            reqwest::Client::new(),
            Summary::new(),
        )
        .await;

        assert_eq!(tallies.failed, 0);
        assert_eq!(summary.files_skipped.load(AtomicOrdering::Relaxed), 1);
        assert_eq!(
            summary.staged_bytes.load(AtomicOrdering::Relaxed),
            1234,
            "a present blob tallies its declared compressed size"
        );
        assert_eq!(
            summary.staged_hits.load(AtomicOrdering::Relaxed),
            0,
            "staging tallies bytes without consumption hits"
        );
    }
}
