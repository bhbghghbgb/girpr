//! Persistent manifests and full-file hotfix downloads.
//!
//! Two additions:
//!
//! - the three descriptors from [`girpr_dispatch::DispatchInfo`] are fetched
//!   through the shared reqwest client and retry policy, verified against their descriptor
//!   (size, then MD5) **before** parsing, and kept as raw bytes in memory only.
//!   The plan half never writes a mirror or a marker;
//! - a full-file hotfix downloader streams a body to a temp sibling, gates it
//!   on size + XXH64/MD5, renames that same temp sibling over the target,
//!   then re-reads and re-verifies the published file. The alternate URL is tried
//!   on a 404, or after a URL's transport failures (connect, retryable status,
//!   deadline, mid-body drop) have spent its attempt budget — never on a
//!   digest failure — and retryable statuses (408/429/5xx) are retried on the
//!   same URL with `girpr-retry`'s backoff.
//!
//! Every boundary an offline test needs is injectable: the reqwest client,
//! the backoff policy, the URLs, the target path and the attempt count. Tests
//! point all of them at a loopback origin and a scratch directory; no test
//! opens a production network path.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use std::fmt;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use futures_util::{Stream, StreamExt, stream::FuturesOrdered};
use girpr_chunk_verify::{WholeFileVerdict, verify_whole_file};
use girpr_digest::{Algorithms, DigestBytes, Md5, hash_reader};
use girpr_dispatch::ManifestDescriptor;

use crate::bounded::{
    BodyDeadlines, BodyWaitError, CappedReadError, HeaderWaitError, await_response_headers,
    next_piece, read_capped_body,
};
use crate::budget::{Budgeted, ManifestBudget, ManifestPriority};
use girpr_persistent_plan::{
    ExpectedDigest, ObservedDigest, PersistentRow, expected_digest, parse_rows, verify_observed,
};
use girpr_util_path::atomic::check_atomic_target;
use girpr_util_path::readonly::{ReadOnlyOutcome, clear_readonly};
use tempfile::NamedTempFile;

use crate::retry::{
    BackoffPolicy, Retry, RetryState, retry, retry_after, retry_state, retry_state_with,
    retry_with, send_failure,
};
use crate::sophon::stream::retryable;

/// Attempts per HTTP request. Kept injectable on the download request for
/// tests that count alternate switches rather than spend backoff.
const ATTEMPTS: u32 = 5;
/// Deadline on a small buffered manifest body read, and on the wait for
/// response headers at the send that precedes it: a headerless stall ends
/// the attempt at the same bound instead of holding it open. Large
/// full-file bodies are streamed instead, under the size-scaled
/// streamed-body deadlines ([`BodyDeadlines::production`]) rather than this
/// fixed window.
const MANIFEST_BODY_DEADLINE: Duration = Duration::from_secs(30);
/// Hard ceiling on a raw manifest body. The descriptor's `expected_size` is
/// the gate; this is only the guard against an unbounded hostile response.
/// The capped read enforces it as the pieces arrive, so the buffer never
/// crosses it however fast the origin streams.
///
/// The on-disk mirrors are byte-identical to these bodies, so the local
/// reads of a mirror (and of the same-shape streaming manifest the
/// base-hash marker hashes) share this ceiling: a mirror a fetch could
/// never have accepted is refused locally too, at the same line.
pub const MAX_MANIFEST_BYTES: usize = 16 << 20;
/// The one algorithm a row's gate consults, chosen by the gate's own
/// preference: XXH64 when the row carries a `hash`, MD5 otherwise. Only
/// that algorithm runs, in the stream sink and in the file re-reads alike;
/// the other digest is never consulted for the row, so computing it would
/// spend a full hashing pass over every byte for no decision.
fn digest_algos_for(row: &PersistentRow) -> Algorithms {
    match expected_digest(row) {
        ExpectedDigest::Xxh64(_) => Algorithms::XXHASH64,
        ExpectedDigest::Md5(_) => Algorithms::MD5,
    }
}
/// Capacity of the hotfix temp's write buffer: large enough that the
/// network pieces coalesce into large writes instead of one syscall per
/// piece. A body smaller than the buffer lands in the single flush at the
/// end of the stream, so the capacity is allocation spent once per attempt,
/// not extra writes.
const HOTFIX_BUFFER: usize = 512 * 1024;

// ---------------------------------------------------------------------------
// Manifests: fetch -> verify -> parse, bytes never written
// ---------------------------------------------------------------------------

/// A verified raw manifest, still in memory, paired with its descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedManifest {
    pub descriptor: ManifestDescriptor,
    pub raw: Vec<u8>,
}

/// A descriptor gate failure, kept typed so a caller can log which gate
/// failed without parsing error strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestVerifyError {
    Size { expected: u64, actual: u64 },
    Md5 { expected: String, actual: String },
}

impl fmt::Display for ManifestVerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Size { expected, actual } => {
                write!(
                    f,
                    "manifest size mismatch: expected {expected}, got {actual}"
                )
            }
            Self::Md5 { expected, actual } => write!(
                f,
                "manifest MD5 mismatch: expected {expected}, got {actual}"
            ),
        }
    }
}

impl std::error::Error for ManifestVerifyError {}

/// Size first, then MD5, against the values from the descriptor NDJSON —
/// never against a hardcoded digest.
pub fn verify_manifest_bytes(
    descriptor: &ManifestDescriptor,
    raw: &[u8],
) -> std::result::Result<(), ManifestVerifyError> {
    // In-memory bytes are always present and the digest read cannot fail, so
    // the gate's two other failure arms are unreachable here. The typed error
    // this program publishes is still built from the verdict's own fields.
    match verify_whole_file(
        descriptor.expected_size,
        &descriptor.expected_md5,
        Some(raw.len() as u64),
        || Ok::<_, std::convert::Infallible>(girpr_digest::md5_hex(raw)),
    ) {
        WholeFileVerdict::Match { .. } => Ok(()),
        WholeFileVerdict::LengthMismatch { expected, actual } => {
            Err(ManifestVerifyError::Size { expected, actual })
        }
        WholeFileVerdict::DigestMismatch { expected, actual } => {
            Err(ManifestVerifyError::Md5 { expected, actual })
        }
        WholeFileVerdict::Absent => unreachable!("an in-memory manifest body is always present"),
        WholeFileVerdict::DigestUnavailable(never) => match never {},
    }
}

/// Fetch one manifest. The caller owns concurrency: the fan-out below charges
/// the shared [`ManifestBudget`] before calling here, so the request, its body
/// deadline and its verification stay exactly as they were.
pub async fn fetch_manifest(
    client: &reqwest::Client,
    backoff: &BackoffPolicy,
    descriptor: &ManifestDescriptor,
) -> Result<VerifiedManifest> {
    fetch_manifest_with_header_deadline(client, backoff, descriptor, MANIFEST_BODY_DEADLINE).await
}

/// [`fetch_manifest`] with the wait for response headers named, for tests
/// that stall headers at a loopback origin instead of spending the
/// production bound. The body read keeps [`MANIFEST_BODY_DEADLINE`].
async fn fetch_manifest_with_header_deadline(
    client: &reqwest::Client,
    backoff: &BackoffPolicy,
    descriptor: &ManifestDescriptor,
    header_deadline: Duration,
) -> Result<VerifiedManifest> {
    let url = descriptor.url.as_str();
    retry(ATTEMPTS, backoff, |_attempt| async move {
        // The send waits for response headers, so it runs under the header
        // deadline: a headerless stall is transport-class and retried,
        // exactly like a body-read timeout below.
        let resp = match await_response_headers(header_deadline, client.get(url).send()).await {
            Ok(r) => r,
            Err(HeaderWaitError::TimedOut(d)) => {
                return Retry::Retry(anyhow!(
                    "GET manifest {url} timed out after {d:?} waiting for response headers"
                ));
            }
            Err(HeaderWaitError::Send(e)) => {
                let (err, retryable) = send_failure(e, format!("GET manifest {url}"));
                return if retryable {
                    Retry::Retry(err)
                } else {
                    Retry::Fatal(err)
                };
            }
        };
        let status = resp.status();
        let delay = retry_after(&resp);
        if !status.is_success() {
            let e = anyhow!("manifest status {status} url={url}");
            // A required branch: a retryable status is worth another try, a
            // decided status (including 404) is a final manifest failure.
            return if retryable(status.as_u16()) {
                retry_with(e, delay)
            } else {
                Retry::Fatal(e)
            };
        }
        // Capped as the pieces arrive, under the same deadline as before:
        // the buffer stops at the ceiling instead of after the whole body
        // has landed, and the verified bytes are consumed in place with no
        // second full copy.
        let raw = match tokio::time::timeout(
            MANIFEST_BODY_DEADLINE,
            read_capped_body(resp.bytes_stream(), MAX_MANIFEST_BYTES),
        )
        .await
        {
            Ok(Ok(body)) => body,
            Ok(Err(CappedReadError::TooLarge { cap })) => {
                return Retry::Fatal(anyhow!("manifest body {url} exceeds {cap} bytes"));
            }
            Ok(Err(CappedReadError::Source(e))) => {
                return retry_with(anyhow!("read manifest body {url}: {e}"), delay);
            }
            Err(_) => {
                return retry_with(
                    anyhow!(
                        "read manifest body timed out after {MANIFEST_BODY_DEADLINE:?} url={url}"
                    ),
                    delay,
                );
            }
        };
        // Verify BEFORE parsing. Deterministic for these bytes: a digest
        // mismatch is fatal, not five backoffs to learn the same thing.
        if let Err(e) = verify_manifest_bytes(descriptor, &raw) {
            return Retry::Fatal(anyhow::Error::new(e).context(format!("verify manifest {url}")));
        }
        Retry::Done(VerifiedManifest {
            descriptor: descriptor.clone(),
            raw,
        })
    })
    .await
}

/// Fetch all three descriptors, overlapping their GETs under the shared
/// budget. The caller supplies the three from `DispatchInfo::manifest_digests`;
/// no URL is hardcoded here.
///
/// `FuturesOrdered` yields results in descriptor order even though the fetches
/// run concurrently, so the error returned is the first failure in input
/// order, not the first one to finish. Returning on that error drops the
/// remaining futures instead of waiting out a slow sibling.
///
/// Each fetched body keeps its byte charge until it is consumed, so bytes
/// buffered in the ordered results stay charged through parse. The concurrency
/// slot is released as soon as the fetch finishes, exactly when it was before,
/// letting a waiting descriptor start without losing the charge on the body
/// already in hand.
pub async fn fetch_all_manifests(
    client: &reqwest::Client,
    backoff: &BackoffPolicy,
    descriptors: &[ManifestDescriptor; 3],
    budget: &ManifestBudget,
) -> Result<Vec<Budgeted<VerifiedManifest>>> {
    let mut results = descriptors
        .iter()
        .map(|descriptor| {
            let budget = budget.clone();
            let bytes = usize::try_from(descriptor.expected_size)
                .unwrap_or(MAX_MANIFEST_BYTES)
                .min(MAX_MANIFEST_BYTES);
            Box::pin(async move {
                let permit = budget.acquire(ManifestPriority::Required, bytes).await;
                let manifest = fetch_manifest(client, backoff, descriptor).await?;
                let mut fetched = Budgeted::new(manifest, permit);
                // The fetch is done: free its slot for a waiting descriptor,
                // but keep the byte charge on the body until parse consumes it.
                fetched.release_slot();
                Ok::<_, anyhow::Error>(fetched)
            })
        })
        .collect::<FuturesOrdered<_>>();
    let mut out = Vec::with_capacity(descriptors.len());
    while let Some(result) = results.next().await {
        out.push(result?);
    }
    Ok(out)
}

/// Verify again at the parse boundary and decode the NDJSON into rows.
/// Blank lines are skipped and extra keys are ignored by the pure parser.
pub fn parse_manifest(descriptor: &ManifestDescriptor, raw: &[u8]) -> Result<Vec<PersistentRow>> {
    verify_manifest_bytes(descriptor, raw).context("verify manifest before parse")?;
    parse_rows(raw).context("parse manifest NDJSON")
}

// ---------------------------------------------------------------------------
// Full-file downloader
// ---------------------------------------------------------------------------

/// Hook charging a publish just before the bytes land; `false` aborts it.
///
/// The argument is the verified byte count about to be published. Returning
/// `true` commits the charge: the caller takes responsibility for exactly
/// those bytes, and [`PublishRefundHook`] gives them back if the publish
/// route then fails before any byte lands. Returning `false` refuses the
/// publish and leaves nothing committed: a charge the hook itself made
/// before deciding to refuse is the hook's own to undo, because the refund
/// hook is never called for a refused publish.
pub type BeforePublishHook = Arc<dyn Fn(u64) -> bool + Send + Sync>;
/// Hook giving a committed publish charge back when no byte landed.
///
/// Invoked once, with the charged byte count, when a publish route fails
/// before its bytes reach their destination: the rename failing
/// leaves the target untouched and removes its temp, and a failed temp
/// `keep()` leaves nothing at the sibling. Never invoked when the charge
/// was refused, when the publish succeeded, or when the bytes landed but
/// the mandatory re-read then failed — landed bytes keep their charge.
pub type PublishRefundHook = Arc<dyn Fn(u64) + Send + Sync>;
/// Test seam run after a publish, before the mandatory re-read.
pub type AfterPublishHook = Arc<dyn Fn(&Path) + Send + Sync>;

/// The one injectable input of a hotfix download.
pub struct DownloadRequest<'a> {
    pub client: &'a reqwest::Client,
    pub backoff: &'a BackoffPolicy,
    pub primary_url: &'a str,
    pub alternate_url: &'a str,
    /// The row's size and preferred digest are the gate.
    pub row: &'a PersistentRow,
    /// Cleaned rel path resolved under the game directory by the caller.
    pub target: &'a Path,
    pub attempts: u32,
    /// Write-charging seam: runs inside `publish_verified` immediately before
    /// any publish (the fetched temp's rename over the target, or the
    /// temp-sibling `keep()` when the target cannot be opened). Returning
    /// `false` aborts with the typed
    /// [`WriteCeilingStopped`] signal. Production charges its write meters
    /// here so a ceiling cannot be crossed by a file that has already landed.
    /// `true` commits the charge; `false` must leave nothing committed (see
    /// [`BeforePublishHook`]).
    pub before_publish: Option<BeforePublishHook>,
    /// Give-back seam paired with `before_publish`: when the charge committed
    /// but the publish route fails before any byte lands — the atomic publish
    /// or the temp-sibling `keep()` — this runs once with the charged count
    /// before the error returns, so the caller's meters only keep bytes that
    /// landed (see [`PublishRefundHook`]). `None` reports nothing, leaving a
    /// committed charge in place.
    pub publish_refund: Option<PublishRefundHook>,
    /// Test seam: runs after the atomic publish, before the mandatory re-read.
    /// Production leaves this `None`.
    pub after_publish: Option<AfterPublishHook>,
    /// Wire bytes this download spent, when the caller asks for them. Every
    /// attempt's received count is added here — including partial bodies of
    /// attempts that then fail, and bodies from a URL that is then switched
    /// away from — so the caller can settle a reservation by what actually
    /// crossed the wire rather than by what the manifest promised. `None`
    /// (the default) reports nothing.
    pub consumed: Option<&'a mut u64>,
}

impl<'a> DownloadRequest<'a> {
    pub fn new(
        client: &'a reqwest::Client,
        backoff: &'a BackoffPolicy,
        primary_url: &'a str,
        alternate_url: &'a str,
        row: &'a PersistentRow,
        target: &'a Path,
    ) -> Self {
        Self {
            client,
            backoff,
            primary_url,
            alternate_url,
            row,
            target,
            attempts: ATTEMPTS,
            before_publish: None,
            publish_refund: None,
            after_publish: None,
            consumed: None,
        }
    }
}

/// What a successful download call did. The byte count is the verified
/// on-disk size, which is what the run's meters must charge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadOutcome {
    Written {
        path: PathBuf,
        bytes: u64,
    },
    Skipped {
        path: PathBuf,
        bytes: u64,
    },
    /// The target could not be opened even after clearing read-only, so the
    /// verified bytes stay at their temp sibling instead of failing the run.
    TempFallback {
        path: PathBuf,
        bytes: u64,
    },
}

impl DownloadOutcome {
    pub fn path(&self) -> &Path {
        match self {
            Self::Written { path, .. }
            | Self::Skipped { path, .. }
            | Self::TempFallback { path, .. } => path,
        }
    }

    pub fn bytes(&self) -> u64 {
        match self {
            Self::Written { bytes, .. }
            | Self::Skipped { bytes, .. }
            | Self::TempFallback { bytes, .. } => *bytes,
        }
    }

    /// Whether a fresh copy of the bytes was put down in this call.
    pub fn wrote(&self) -> bool {
        !matches!(self, Self::Skipped { .. })
    }
}

/// Downcast marker for a 404 on one URL: it is the only status that switches
/// to the alternate, and it must survive the retry driver unchanged.
#[derive(Debug)]
struct NotFound(String);

impl fmt::Display for NotFound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "hotfix not found at {}", self.0)
    }
}

impl std::error::Error for NotFound {}

/// Marker that one URL's whole attempt budget was spent on transport-class
/// failures — a failed connect, a retryable status, a body deadline or a
/// connection dropped mid-body. It wraps the attempt's own error as its
/// source, so the chain still reads `after N attempts` over the cause that
/// spent the last attempt, and it is how the downloader knows the next URL
/// may be tried. A decided failure (digest gate, temp write, over-size body,
/// a non-retryable status) never carries this marker and never switches.
#[derive(Debug)]
struct TransportFailure {
    url: String,
    source: anyhow::Error,
}

impl fmt::Display for TransportFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "transport failure at {}", self.url)
    }
}

impl std::error::Error for TransportFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.source.as_ref())
    }
}

/// A transient answer for `url`, marked as transport-spent (see
/// [`TransportFailure`]) so exhausting the budget on it may try the next URL.
/// Carries the shared wire-byte counter to the next attempt.
fn transport_retry_state<'a, T>(
    url: &str,
    consumed: &'a mut u64,
    error: anyhow::Error,
) -> RetryState<T, &'a mut u64> {
    retry_state_with(
        consumed,
        anyhow::Error::new(TransportFailure {
            url: url.to_owned(),
            source: error,
        }),
        None,
    )
}

/// [`transport_retry_state`] with the responder's bounded wait attached.
fn transport_retry_with_state<'a, T>(
    url: &str,
    consumed: &'a mut u64,
    error: anyhow::Error,
    delay: Option<Duration>,
) -> RetryState<T, &'a mut u64> {
    let marked = anyhow::Error::new(TransportFailure {
        url: url.to_owned(),
        source: error,
    });
    retry_state_with(consumed, marked, delay)
}

/// Whether an exhausted fetch failed the way [`TransportFailure`] marks:
/// every attempt on its URL was transient transport trouble.
fn transport_exhausted(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.is::<TransportFailure>())
}

/// Typed stop signal from a caller's `before_publish` charge.
///
/// A write ceiling refusing the bytes is not a failed download: the caller has
/// already tripped its hard-stop marker, and the execute half downcasts this
/// error so the file is not counted as failed (which would change the exit
/// code) and no bytes are published.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteCeilingStopped;

impl fmt::Display for WriteCeilingStopped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("write ceiling stopped the hotfix before publish")
    }
}

impl std::error::Error for WriteCeilingStopped {}

/// A verified body in its temp sibling, with the observation from the stream.
struct FetchedTemp {
    file: NamedTempFile,
    digest: ObservedDigest,
}

/// Stream one attempt into a fresh temp sibling and gate it before returning.
///
/// `deadlines` bounds every streamed body wait inside the attempt (see
/// [`next_piece`]) and the wait for response headers at the send that
/// precedes it (see [`await_response_headers`]): a stall or trickle ends
/// the attempt as a timeout, which is transport-class and retried on this
/// URL like a connect failure. A body
/// stream that fails outright — the connection dropping mid-body — is
/// transport-class too and retried the same way, mirroring the chunk path.
/// Only the temp write and the declared-size refusal stay final here; the
/// digest gate below is final as well. Spending this URL's whole budget on
/// transport failures marks the error (see [`TransportFailure`]) so the
/// caller may try the next URL; a decided failure never does. `consumed`
/// accumulates the body bytes received across every attempt, failed ones
/// included: a partial body crossed the wire even though it never gated.
#[allow(clippy::too_many_arguments)] // one attempt's inputs plus its wire-byte counter
async fn fetch_to_temp(
    client: &reqwest::Client,
    backoff: &BackoffPolicy,
    url: &str,
    row: &PersistentRow,
    parent: &Path,
    attempts: u32,
    deadlines: BodyDeadlines,
    consumed: &mut u64,
) -> Result<FetchedTemp> {
    // The wire-byte counter rides the retry state by reference, so every
    // attempt's received count lands in the caller's total even on the
    // `Done`/`Fatal` answers that drop the state — the same shape the chunk
    // path uses for its consumed count.
    retry_state(
        attempts,
        backoff,
        consumed,
        |consumed, _attempt| async move {
            // The send waits for response headers, so it runs under the
            // same idle bound as the streamed body waits below: a
            // headerless stall is transport-class, retried on this URL and
            // marked transport-spent exactly like a body deadline expiry.
            let resp = match await_response_headers(deadlines.idle(), client.get(url).send()).await
            {
                Ok(r) => r,
                Err(HeaderWaitError::TimedOut(d)) => {
                    return transport_retry_state(
                        url,
                        consumed,
                        anyhow!(
                            "GET hotfix {url} timed out after {d:?} waiting for response headers"
                        ),
                    );
                }
                Err(HeaderWaitError::Send(e)) => {
                    let (err, retryable) = send_failure(e, format!("GET hotfix {url}"));
                    return if retryable {
                        transport_retry_state(url, consumed, err)
                    } else {
                        RetryState::Fatal(err)
                    };
                }
            };
            let status = resp.status();
            let delay = retry_after(&resp);
            if status.as_u16() == 404 {
                return RetryState::Fatal(NotFound(url.to_owned()).into());
            }
            if !status.is_success() {
                let e = anyhow!("hotfix status {status} url={url}");
                return if retryable(status.as_u16()) {
                    transport_retry_with_state(url, consumed, e, delay)
                } else {
                    RetryState::Fatal(e)
                };
            }
            let mut temp = match NamedTempFile::new_in(parent) {
                Ok(t) => t,
                Err(e) => {
                    return RetryState::Fatal(anyhow!(
                        "create hotfix temp in {}: {e}",
                        parent.display()
                    ));
                }
            };
            let mut received = 0u64;
            let digest = match stream_hotfix(
                resp.bytes_stream(),
                row.file_size,
                temp.as_file_mut(),
                digest_algos_for(row),
                deadlines,
                &mut received,
            )
            .await
            {
                Ok(d) => d,
                // A deadline expiry and a body stream that fails outright are
                // both the transport giving up, not the origin answering: worth
                // another try on this URL, exactly like the connect failures
                // above. Spending the budget on either may switch to the
                // alternate (see `TransportFailure`); the write and size
                // refusals below stay final for this download. The bytes this
                // attempt already received crossed the wire either way and are
                // folded into the shared counter before the retry answer.
                Err(HotfixStreamError::Timeout(e) | HotfixStreamError::Transport(e)) => {
                    *consumed = consumed.saturating_add(received);
                    return transport_retry_state(url, consumed, e);
                }
                Err(HotfixStreamError::Failed(e)) => {
                    *consumed = consumed.saturating_add(received);
                    return RetryState::Fatal(e);
                }
            };
            *consumed = consumed.saturating_add(received);
            let verdict = verify_observed(row, &digest);
            if !verdict.is_ok() {
                // A digest failure never switches to the alternate: the body came
                // from this URL and is definitively wrong for this row.
                return RetryState::Fatal(anyhow!("hotfix gate at {url}: {verdict}"));
            }
            RetryState::Done(FetchedTemp { file: temp, digest })
        },
    )
    .await
}

/// Why a streamed hotfix body stopped short, split by who is to blame.
///
/// The transport arms are the connection giving up — a deadline expiring on
/// a stalled or trickling origin, or the body stream failing outright when
/// the connection drops mid-body. Both are worth another try on this URL,
/// exactly as a failed connect is, and the chunk path already classes its
/// mid-body stream failure that way. The remaining arm is local and
/// decided: the temp write failing, or the body crossing the size the row
/// declares, which the same bytes would do again on any retry.
#[derive(Debug)]
enum HotfixStreamError {
    /// The idle or total deadline expired. Transport-class: retryable.
    Timeout(anyhow::Error),
    /// The body stream itself failed (the connection dropped mid-body).
    /// Transport-class: retryable.
    Transport(anyhow::Error),
    /// The temp write or the declared-size gate failed. Final.
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for HotfixStreamError {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}

/// Feed a body into the temp file, hashing on the way past and refusing a
/// body that crosses the row's declared size. `algos` is the one algorithm
/// the row's gate consults (see [`digest_algos_for`]), so the streamed pass
/// hashes each byte once, for that algorithm only.
///
/// Each wait for a piece runs under `deadlines` (see [`next_piece`]): a
/// stall or a sub-idle trickle ends the stream as
/// [`HotfixStreamError::Timeout`] instead of holding the attempt open, and a
/// piece that arrives as a transport error ends it as
/// [`HotfixStreamError::Transport`]. `received` counts every piece that
/// arrived, including one the declared-size refusal then turns away: the
/// piece crossed the wire before the refusal saw it.
async fn stream_hotfix<S, B, E>(
    mut body: S,
    expected: u64,
    file: &mut File,
    algos: Algorithms,
    deadlines: BodyDeadlines,
    received: &mut u64,
) -> Result<ObservedDigest, HotfixStreamError>
where
    S: Stream<Item = std::result::Result<B, E>> + Unpin,
    B: AsRef<[u8]>,
    E: std::error::Error + Send + Sync + 'static,
{
    let mut sink = girpr_digest::Sink::new(algos);
    // Pieces land through a large buffer so they coalesce into big writes;
    // the flush at the end of the stream is what forces the tail out, and a
    // refused flush there fails the attempt instead of leaving the temp
    // short under a successful verdict.
    let mut buffered = BufWriter::with_capacity(HOTFIX_BUFFER, &mut *file);
    let mut size = 0u64;
    let started = tokio::time::Instant::now();
    while let Some(piece) = match next_piece(&mut body, deadlines, started).await {
        Ok(piece) => piece,
        Err(BodyWaitError::Idle(idle)) => {
            return Err(HotfixStreamError::Timeout(anyhow!(
                "read hotfix body stalled: no bytes for {idle:?}"
            )));
        }
        Err(BodyWaitError::Total(total)) => {
            return Err(HotfixStreamError::Timeout(anyhow!(
                "read hotfix body exceeded its {total:?} total deadline"
            )));
        }
    } {
        // A failed piece means the connection gave up mid-body: the
        // transport's error, chained under the read context, not a local
        // refusal — retryable like a deadline expiry above.
        let bytes = match piece {
            Ok(bytes) => bytes,
            Err(e) => {
                return Err(HotfixStreamError::Transport(
                    anyhow::Error::new(e).context("read hotfix body"),
                ));
            }
        };
        let chunk = bytes.as_ref();
        *received = received.saturating_add(chunk.len() as u64);
        let total = size.saturating_add(chunk.len() as u64);
        if total > expected {
            return Err(HotfixStreamError::Failed(anyhow!(
                "hotfix body exceeds the {expected} bytes the manifest declares"
            )));
        }
        buffered.write_all(chunk).context("write hotfix temp")?;
        sink.update(chunk);
        size = total;
    }
    buffered.flush().context("write hotfix temp")?;
    Ok(observed_from(sink.finish()))
}

/// Build the observation from a sink that ran only the preferred algorithm:
/// the unrequested digest field carries a placeholder the gate never
/// consults, because the gate reads only the field its preference named.
fn observed_from(bytes: DigestBytes) -> ObservedDigest {
    ObservedDigest::of_stream(
        bytes.bytes,
        Md5::from(bytes.md5.unwrap_or([0u8; 16])),
        bytes.xxhash64_u64().unwrap_or(0),
    )
}

/// Re-read a file and observe its size and the one digest `row` gates on.
/// The read buffer is the per-thread hash pool's 512 KiB block, borrowed only
/// for this synchronous read: a run of verifications allocates it once per
/// worker, not once per file, and full-file bodies are never resident as a
/// whole.
fn observe_file(row: &PersistentRow, path: &Path) -> Result<ObservedDigest> {
    let mut file =
        File::open(path).with_context(|| format!("open {} for verify", path.display()))?;
    girpr_util_hash::md5::with_hash_scratch(|buf| {
        let bytes = hash_reader(&mut file, digest_algos_for(row), buf)
            .with_context(|| format!("read {} for verify", path.display()))?;
        Ok(observed_from(bytes))
    })
}

/// `Ok(true)` means the file at `path` already satisfies the row.
fn verify_path(row: &PersistentRow, path: &Path) -> Result<bool> {
    let observed = observe_file(row, path)?;
    Ok(verify_observed(row, &observed).is_ok())
}

/// Could this target be opened for writing? A directory or a locked file
/// answers no; that is when the verified temp sibling becomes the deliverable
/// rather than an error.
fn can_open_for_write(path: &Path) -> bool {
    std::fs::OpenOptions::new().write(true).open(path).is_ok()
}

/// Give a committed charge back through `refund`: the publish route failed
/// before any byte landed, so no figure may keep the charged bytes.
fn refund_committed_charge(refund: &Option<PublishRefundHook>, charged: bool, bytes: u64) {
    if charged && let Some(refund) = refund {
        refund(bytes);
    }
}

/// Publish a verified temp file and re-read the result. The caller's charge,
/// when present, runs before either publish route; its `after_publish` hook
/// runs between publish and re-read so a test can corrupt the published bytes
/// and prove the second gate catches them.
///
/// A committed charge is refunded through `publish_refund` exactly when the
/// publish route fails before landing bytes: the temp `keep()` failing
/// persists nothing at the sibling, and a failed rename of the fetched temp
/// leaves the target untouched and drops the temp. Once bytes have landed —
/// a kept temp sibling, or a published target — a re-read that cannot open
/// the file or whose digest no longer matches keeps the charge: the bytes
/// are in the install either way.
fn publish_verified(
    row: &PersistentRow,
    target: &Path,
    fetched: FetchedTemp,
    before_publish: Option<BeforePublishHook>,
    publish_refund: Option<PublishRefundHook>,
    after_publish: Option<AfterPublishHook>,
) -> Result<DownloadOutcome> {
    let bytes = fetched.digest.size;
    let temp = fetched.file;
    // Charge before the bytes land: in the normal path this is immediately
    // before the fetched temp is renamed over the target, and in the temp
    // fallback it is before `keep()` publishes at the sibling. A refusal
    // leaves nothing published and nothing committed to refund: the charge
    // hook undoes any partial charge of its own before returning `false`.
    let mut charged = false;
    if let Some(charge) = &before_publish {
        if !charge(bytes) {
            return Err(anyhow::Error::new(WriteCeilingStopped));
        }
        charged = true;
    }
    if target.exists() {
        // A failed clear is not fatal: the verified temp sibling is still a
        // usable deliverable when the target cannot be opened for writing.
        if let ReadOnlyOutcome::SetFailed(e) = clear_readonly(target) {
            tracing::warn!(
                path = %target.display(),
                error = %e,
                "could not clear read-only before publishing; will try the temp path"
            );
        }
    }
    if target.exists() && !can_open_for_write(target) {
        // Nothing landed at the sibling when `keep()` fails; the error's
        // temp file is dropped with it, removing the bytes. Give the
        // committed charge back before returning.
        let (kept, path) = match temp.keep().context("keep verified hotfix at its temp path") {
            Ok(pair) => pair,
            Err(e) => {
                refund_committed_charge(&publish_refund, charged, bytes);
                return Err(e);
            }
        };
        drop(kept);
        // The bytes landed at the kept sibling: a re-read failure below
        // keeps the charge.
        if !verify_path(row, &path)? {
            bail!("verified temp failed its re-read at {}", path.display());
        }
        return Ok(DownloadOutcome::TempFallback { path, bytes });
    }

    // The fetched temp already sits beside the target, created in the
    // target's parent before the first byte was requested, so publishing
    // is its rename over the target — the same replace-existing rename
    // the atomic publisher performs, with no second temp and no copy.
    // The publisher's target-spelling guard runs first, after the charge
    // exactly as it ran inside the publisher: a refusal lands nothing,
    // the temp drops away with the bytes, and the committed charge is
    // given back. A failed rename is the same landed-nothing failure.
    if let Err(e) =
        check_atomic_target(target).with_context(|| format!("publish hotfix {}", target.display()))
    {
        refund_committed_charge(&publish_refund, charged, bytes);
        return Err(e);
    }
    match temp.persist(target) {
        Ok(file) => drop(file),
        Err(e) => {
            refund_committed_charge(&publish_refund, charged, bytes);
            return Err(e.error).with_context(|| format!("publish hotfix {}", target.display()));
        }
    }
    if let Some(hook) = after_publish {
        hook(target);
    }
    // The publish landed: a re-read failure below keeps the charge.
    if !verify_path(row, target)? {
        bail!(
            "post-publish re-verify failed for {}; refusing to count the file as done",
            target.display()
        );
    }
    Ok(DownloadOutcome::Written {
        path: target.to_path_buf(),
        bytes,
    })
}

/// Whether `target` already satisfies `row` (size + preferred digest).
///
/// The execute half asks this before reserving any bytes, so an intact target
/// is a pure no-op: no download ceiling charge, no write and no HTTP request.
/// A target that cannot be read is simply "not intact" — the download path
/// deals with it, including the read-only/temp fallback.
pub fn hotfix_is_intact(row: &PersistentRow, target: &Path) -> bool {
    target.is_file() && verify_path(row, target).unwrap_or(false)
}

/// Download one full-file hotfix.
///
/// Order: skip if already intact → primary, then alternate on a 404 or after
/// the primary's transport failures spend its attempt budget → temp sibling
/// → digest gate → clear read-only → atomic publish → re-read. A digest
/// failure, a temp-write failure and an over-size body never switch URLs.
pub async fn download_hotfix(request: DownloadRequest<'_>) -> Result<DownloadOutcome> {
    let DownloadRequest {
        client,
        backoff,
        primary_url,
        alternate_url,
        row,
        target,
        attempts,
        before_publish,
        publish_refund,
        after_publish,
        consumed,
    } = request;
    // A caller that did not ask for the count gets a sink it never reads.
    let mut unreported = 0u64;
    let consumed = consumed.unwrap_or(&mut unreported);

    if hotfix_is_intact(row, target) {
        return Ok(DownloadOutcome::Skipped {
            path: target.to_path_buf(),
            bytes: row.file_size,
        });
    }
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    // The temp sibling must live beside the target, so its directory has to
    // exist before the first byte is requested. Idempotent with the execute
    // phase's directory setup.
    std::fs::create_dir_all(parent)
        .with_context(|| format!("create hotfix parent {}", parent.display()))?;

    // Only two failures may move to the next URL: a 404 there, and a budget
    // spent entirely on transport failures (marked by `fetch_to_temp`). The
    // last such failure is kept so exhausting every URL reports its cause
    // instead of a bare availability line; a run where every tried URL
    // answered 404 keeps the original both-missing wording.
    let mut every_failure_was_not_found = true;
    let mut last_failure: Option<anyhow::Error> = None;
    for url in [primary_url, alternate_url] {
        if url.is_empty() {
            continue;
        }
        match fetch_to_temp(
            client,
            backoff,
            url,
            row,
            parent,
            attempts,
            BodyDeadlines::production(row.file_size),
            &mut *consumed,
        )
        .await
        {
            Ok(fetched) => {
                return publish_verified(
                    row,
                    target,
                    fetched,
                    before_publish.clone(),
                    publish_refund.clone(),
                    after_publish.clone(),
                );
            }
            Err(e) if e.downcast_ref::<NotFound>().is_some() => {
                tracing::debug!(url, "hotfix 404; trying the next url");
                last_failure = Some(e);
            }
            Err(e) if transport_exhausted(&e) => {
                tracing::debug!(url, "hotfix transport attempts spent; trying the next url");
                every_failure_was_not_found = false;
                last_failure = Some(e);
            }
            Err(e) => return Err(e).with_context(|| format!("hotfix download {url}")),
        }
    }
    // A transport-spent URL always leaves its failure behind, so reaching
    // here with none recorded means nothing was tried that could spend a
    // budget; keep the both-missing wording for that degenerate case too.
    match (every_failure_was_not_found, last_failure) {
        (false, Some(e)) => Err(e).context("hotfix download failed on every url"),
        _ => bail!(
            "hotfix unavailable: both primary {primary_url} and alternate {alternate_url} returned 404"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_http::{gated_reply_origin, stalled_headers_origin};
    use axum::Router;
    use axum::extract::{Request, State};
    use axum::http::StatusCode;
    use axum::response::{IntoResponse, Response};
    use girpr_dispatch::ManifestKind;
    use girpr_loopback_mock::{Reply, ScriptedServer};
    use girpr_tempdir::TempDir;
    use girpr_test_http::InFlight;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::time::Instant;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    const RES: &[u8] =
        include_bytes!("../../../tests/fixtures/persistent_inputs/samples/fixtures/res.ndjson");
    const DATA: &[u8] =
        include_bytes!("../../../tests/fixtures/persistent_inputs/samples/fixtures/data.ndjson");
    const SILENCE: &[u8] =
        include_bytes!("../../../tests/fixtures/persistent_inputs/samples/fixtures/silence.ndjson");
    const HOTFIX_A: &[u8] =
        include_bytes!("../../../tests/fixtures/persistent_inputs/samples/fixtures/hotfix_a.blk");

    fn client() -> reqwest::Client {
        reqwest::Client::builder().build().unwrap()
    }

    fn descriptor(url: String, raw: &[u8]) -> ManifestDescriptor {
        ManifestDescriptor {
            kind: ManifestKind::Res,
            url,
            expected_md5: girpr_digest::md5_hex(raw),
            expected_size: raw.len() as u64,
            mirror_rel: "GenshinImpact_Data/Persistent/res_versions_persist".into(),
        }
    }

    fn fixture_row() -> PersistentRow {
        parse_rows(RES).unwrap().into_iter().next().unwrap()
    }

    fn target(dir: &TempDir) -> PathBuf {
        dir.join("GenshinImpact_Data/Persistent/blocks/00/11111111.blk")
    }

    /// A loopback origin that answers with hotfix headers, writes two body
    /// bytes, then holds the connection open in silence. Each connection
    /// gets its own task so a retried attempt opens a fresh socket while an
    /// earlier stalled one is still held; the task ends when the timed-out
    /// client closes its side.
    async fn stalled_hotfix_origin() -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let uri = format!("http://{}", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let accepted = Arc::clone(&hits);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let hits = Arc::clone(&accepted);
                tokio::spawn(async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    let mut request = [0u8; 1024];
                    let _ = socket.read(&mut request).await;
                    let _ = socket
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 64\r\nConnection: close\r\n\r\nok",
                        )
                        .await;
                    let _ = socket.flush().await;
                    let mut probe = [0u8; 1];
                    let _ = socket.read(&mut probe).await;
                });
            }
        });
        (uri, hits)
    }

    /// A body that keeps arriving in memory: the first piece at once, each
    /// later piece one byte after `gap`, up to `whole` bytes. A resetting
    /// idle timer never fires inside `gap`; only the total bound ends such
    /// a stream. The caller runs on a paused clock, so the gaps and the
    /// deadlines they race against elapse in virtual time on the same
    /// clock, with no socket scheduling between them.
    fn dribbling_hotfix_pieces(
        gap: Duration,
        whole: usize,
    ) -> impl Stream<Item = Result<Vec<u8>, std::io::Error>> + Unpin {
        use std::collections::VecDeque;
        use std::future::Future;
        use std::pin::Pin;
        use std::task::{Context, Poll};
        let mut queue: VecDeque<_> = (0..whole)
            .map(|_| Ok::<Vec<u8>, std::io::Error>(vec![b'x']))
            .collect();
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

    /// A loopback origin that drops the connection mid-body: headers and
    /// two body bytes, then the socket goes away. The body stream fails
    /// rather than stalling, which is the non-timeout failure shape.
    async fn dropped_hotfix_origin() -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let uri = format!("http://{}", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let accepted = Arc::clone(&hits);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let hits = Arc::clone(&accepted);
                tokio::spawn(async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    let mut request = [0u8; 1024];
                    let _ = socket.read(&mut request).await;
                    let _ = socket
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 64\r\nConnection: close\r\n\r\nok",
                        )
                        .await;
                    let _ = socket.flush().await;
                });
            }
        });
        (uri, hits)
    }

    async fn download(
        server: &ScriptedServer,
        row: &PersistentRow,
        path: &Path,
        backoff: &BackoffPolicy,
    ) -> Result<DownloadOutcome> {
        let http = client();
        let primary = format!("{}/primary/a.blk", server.base());
        let alternate = format!("{}/alternate/a.blk", server.base());
        download_hotfix(DownloadRequest::new(
            &http, backoff, &primary, &alternate, row, path,
        ))
        .await
    }

    /// Simulated paired write figures behind the charge/refund hooks: the
    /// charge adds its bytes to both, the refund takes the same bytes back
    /// off both, exactly as the production meters are charged and given back.
    struct MeterHooks {
        live: Arc<AtomicU64>,
        settled: Arc<AtomicU64>,
        refunds: Arc<AtomicUsize>,
        refunded: Arc<AtomicU64>,
    }

    impl MeterHooks {
        fn new() -> Self {
            Self {
                live: Arc::new(AtomicU64::new(0)),
                settled: Arc::new(AtomicU64::new(0)),
                refunds: Arc::new(AtomicUsize::new(0)),
                refunded: Arc::new(AtomicU64::new(0)),
            }
        }

        fn install(&self, request: &mut DownloadRequest<'_>) {
            let live = Arc::clone(&self.live);
            let settled = Arc::clone(&self.settled);
            request.before_publish = Some(Arc::new(move |bytes: u64| {
                live.fetch_add(bytes, Ordering::SeqCst);
                settled.fetch_add(bytes, Ordering::SeqCst);
                true
            }));
            let live = Arc::clone(&self.live);
            let settled = Arc::clone(&self.settled);
            let refunds = Arc::clone(&self.refunds);
            let refunded = Arc::clone(&self.refunded);
            request.publish_refund = Some(Arc::new(move |bytes: u64| {
                refunds.fetch_add(1, Ordering::SeqCst);
                refunded.fetch_add(bytes, Ordering::SeqCst);
                live.fetch_sub(bytes, Ordering::SeqCst);
                settled.fetch_sub(bytes, Ordering::SeqCst);
            }));
        }

        fn figures(&self) -> (u64, u64) {
            (
                self.live.load(Ordering::SeqCst),
                self.settled.load(Ordering::SeqCst),
            )
        }

        fn refund_calls(&self) -> usize {
            self.refunds.load(Ordering::SeqCst)
        }

        fn refunded_bytes(&self) -> u64 {
            self.refunded.load(Ordering::SeqCst)
        }
    }

    #[tokio::test]
    async fn manifest_fetch_verify_and_parse_the_synthetic_fixtures() {
        let server = ScriptedServer::start(vec![Reply::new(200, RES)]);
        let d = descriptor(format!("{}/res.ndjson", server.base()), RES);
        let fetched = fetch_manifest(&client(), &BackoffPolicy::none(), &d)
            .await
            .unwrap();
        assert_eq!(fetched.raw, RES);
        let rows = parse_manifest(&fetched.descriptor, &fetched.raw).unwrap();
        // `isPatch` and `category` are tolerated; the blank line in data.ndjson
        // is exercised by the second case.
        assert_eq!(rows.len(), 2);
        assert!(rows[0].hash.is_some());

        let server = ScriptedServer::start(vec![Reply::new(200, DATA)]);
        let d = descriptor(format!("{}/data.ndjson", server.base()), DATA);
        let fetched = fetch_manifest(&client(), &BackoffPolicy::none(), &d)
            .await
            .unwrap();
        assert_eq!(parse_manifest(&d, &fetched.raw).unwrap().len(), 2);
    }

    /// Bodies the gated manifest origin answers by path. Every reply waits
    /// on the one gate first, so a test observes how many requests the
    /// client started at once rather than timing them; `hits` counts the
    /// requests that reached the origin.
    struct GatedManifests {
        gate: Arc<InFlight>,
        hits: Arc<AtomicUsize>,
        bodies: Vec<(&'static str, &'static [u8])>,
    }

    async fn gated_manifest_handle(
        State(origin): State<Arc<GatedManifests>>,
        request: Request,
    ) -> Response {
        origin.hits.fetch_add(1, Ordering::SeqCst);
        let path = request.uri().path().to_owned();
        let _held = origin.gate.enter().await;
        match origin
            .bodies
            .iter()
            .find(|(candidate, _)| *candidate == path)
        {
            Some((_, body)) => (StatusCode::OK, body.to_vec()).into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        }
    }

    /// Three descriptors run under the two required slots: while every
    /// reply is held at the gate, exactly the two slotted requests have
    /// arrived — a third arriving there would mean a third slot, and only
    /// one arriving would mean the pair never overlapped. Overlap is read
    /// from the gate's counters, not from how long the fetch took; the
    /// timeouts only guard against hanging, and the wall bound is a loose
    /// backstop (after release the bodies are already in hand, so a
    /// multi-second total means the fetch serialized or stalled after
    /// arrival). Every returned body keeps its byte charge until consumed,
    /// so the budget sees all three resident bodies even though only two
    /// slots are ever held.
    #[tokio::test]
    async fn three_descriptors_overlap_under_the_shared_budget() {
        let gate = Arc::new(InFlight::new());
        let hits = Arc::new(AtomicUsize::new(0));
        let server = girpr_test_http::serve({
            let gate = Arc::clone(&gate);
            let hits = Arc::clone(&hits);
            move |_stopping| {
                let origin = Arc::new(GatedManifests {
                    gate,
                    hits,
                    bodies: vec![
                        ("/res.ndjson", RES),
                        ("/data.ndjson", DATA),
                        ("/silence.ndjson", SILENCE),
                    ],
                });
                Router::new()
                    .fallback(gated_manifest_handle)
                    .with_state(origin)
            }
        })
        .await;
        let base = server.base().to_owned();
        let descriptors = [
            descriptor(format!("{base}/res.ndjson"), RES),
            descriptor(format!("{base}/data.ndjson"), DATA),
            descriptor(format!("{base}/silence.ndjson"), SILENCE),
        ];
        let budget = ManifestBudget::new();
        let client = client();
        let backoff = BackoffPolicy::none();
        let start = Instant::now();
        let mut fetched = Box::pin(fetch_all_manifests(
            &client,
            &backoff,
            &descriptors,
            &budget,
        ));
        // Race the wait for two arrivals against the fetch itself, so the
        // fetch is driven while waiting (awaiting the gate alone would
        // never poll it) and an early finish is reported, not hidden.
        let mut early_finish = false;
        let both_arrived = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::select! {
                () = gate.wait_for(2) => true,
                result = &mut fetched => {
                    early_finish = true;
                    result.is_ok()
                }
            }
        })
        .await
        .unwrap_or(false);
        let at_gate = gate.current.load(Ordering::SeqCst);
        let peak_at_gate = gate.peak.load(Ordering::SeqCst);
        // Release before asserting, so a failed wait cannot strand the fetch
        // (and the handlers behind it) on a gate nobody opens.
        let _ = gate.release.send(true);
        assert!(
            both_arrived && !early_finish,
            "both required slots reach the origin gate together (arrived: {at_gate}, early finish: {early_finish})"
        );
        assert_eq!(
            at_gate, 2,
            "both slotted replies were held at the gate at once"
        );
        assert_eq!(peak_at_gate, 2);
        let got = tokio::time::timeout(Duration::from_secs(5), fetched.as_mut())
            .await
            .expect("the released fetch finishes")
            .expect("all three descriptors verify");
        let wall = start.elapsed();
        assert_eq!(
            got.iter().map(|f| f.raw.len()).collect::<Vec<_>>(),
            vec![RES.len(), DATA.len(), SILENCE.len()]
        );
        assert!(
            wall < Duration::from_secs(5),
            "loose backstop only: the released fetch should settle promptly: {wall:?}"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 3);
        // The third request starts only after a finished fetch frees its
        // slot, and that fetch's handler has already left the gate by then,
        // so the gate's peak never rises above the two required slots.
        assert_eq!(gate.peak.load(Ordering::SeqCst), 2);
        let all = RES.len() + DATA.len() + SILENCE.len();
        assert_eq!(
            budget.peak_bytes(),
            all,
            "all three retained bodies stay charged: {}",
            budget.peak_bytes()
        );
        assert_eq!(
            budget.in_flight_bytes(),
            all,
            "the returned bodies still carry their byte charge"
        );
        drop(got);
        assert_eq!(
            budget.in_flight_bytes(),
            0,
            "consuming the results returns every byte charge"
        );
    }

    /// The first descriptor fails slowly with a body gate; the second fails
    /// immediately with a 404. Completion order is the reverse of input order,
    /// but the reported error is still the first descriptor's.
    #[tokio::test]
    async fn concurrent_descriptors_report_the_first_failure_in_input_order() {
        let mut first = descriptor("http://mock/first.ndjson".into(), RES);
        first.expected_md5 = "00000000000000000000000000000000".into();
        let second = descriptor("http://mock/second.ndjson".into(), DATA);
        let server = ScriptedServer::start_routed(vec![
            (
                "/first.ndjson",
                Reply::delayed(200, RES, Duration::from_millis(200)),
            ),
            ("/second.ndjson", Reply::new(404, "gone")),
            ("/third.ndjson", Reply::new(200, SILENCE)),
        ]);
        let base = server.base().to_owned();
        first.url = format!("{base}/first.ndjson");
        let second_url = format!("{base}/second.ndjson");
        let mut second = second;
        second.url = second_url.clone();
        let third = descriptor(format!("{base}/third.ndjson"), SILENCE);
        let descriptors = [first, second, third];

        let err = fetch_all_manifests(
            &client(),
            &BackoffPolicy::none(),
            &descriptors,
            &ManifestBudget::new(),
        )
        .await
        .expect_err("the first descriptor's body fails its gate");
        let chain = format!("{err:#}");
        assert!(
            chain.contains("/first.ndjson") && chain.contains("manifest MD5 mismatch"),
            "{chain}"
        );
        assert!(!chain.contains("/second.ndjson"), "{chain}");
        assert!(!chain.contains("/third.ndjson"), "{chain}");
    }

    #[tokio::test]
    async fn manifest_gate_runs_before_parsing_and_is_typed() {
        let mut d = descriptor("http://mock/res.ndjson".into(), RES);
        d.expected_md5 = "00000000000000000000000000000000".into();
        let server = ScriptedServer::start(vec![Reply::new(200, RES)]);
        d.url = format!("{}/res.ndjson", server.base());
        let err = fetch_manifest(&client(), &BackoffPolicy::none(), &d)
            .await
            .unwrap_err();
        assert!(
            format!("{err:#}").contains("manifest MD5 mismatch"),
            "{err:#}"
        );
        assert_eq!(server.hits(), 1, "a decided body is not retried");

        let mut d = descriptor("http://mock/res.ndjson".into(), RES);
        d.expected_size = RES.len() as u64 + 1;
        assert_eq!(
            verify_manifest_bytes(&d, RES),
            Err(ManifestVerifyError::Size {
                expected: RES.len() as u64 + 1,
                actual: RES.len() as u64,
            })
        );

        // A malformed NDJSON row with a correct descriptor is a typed parse
        // error, not a panic and not a silent skip.
        let bad = b"{\"remoteName\":\"x\"}\n";
        let d = descriptor("http://mock/bad".into(), bad);
        let err = parse_manifest(&d, bad).unwrap_err();
        assert!(format!("{err:#}").contains("manifest line 1"), "{err:#}");
    }

    /// A manifest URL that cannot be built is decided by its own spelling:
    /// one attempt, no retry exhaustion, and the transport error stays
    /// chained under the request context.
    #[tokio::test]
    async fn an_unbuildable_manifest_url_is_fatal_and_keeps_its_chain() {
        let bad = "http://[::1";
        let d = descriptor(bad.into(), RES);
        let err = fetch_manifest(&client(), &BackoffPolicy::none(), &d)
            .await
            .unwrap_err();
        let chain = format!("{err:#}");
        assert!(chain.contains(&format!("GET manifest {bad}")), "{chain}");
        assert!(
            !chain.contains("after 5 attempts"),
            "a decided request must not spend the retry budget: {chain}"
        );
        assert!(
            err.chain().count() >= 2,
            "the transport cause stays under the context: {chain}"
        );
    }

    /// An origin that accepts the connection but never sends response headers
    /// ends each attempt at the named header deadline: transport-class, so
    /// the whole attempt budget is spent and the bound is the reported
    /// cause. Nothing ever arrives in this half, so it runs on a paused
    /// clock: the bound is the only timer in play.
    #[tokio::test(start_paused = true)]
    async fn a_headerless_manifest_response_times_out_and_is_retried() {
        let (uri, hits) = stalled_headers_origin().await;
        let d = descriptor(format!("{uri}/res.ndjson"), RES);
        let err = tokio::time::timeout(
            Duration::from_secs(5),
            fetch_manifest_with_header_deadline(
                &client(),
                &BackoffPolicy::none(),
                &d,
                Duration::from_millis(20),
            ),
        )
        .await
        .expect("the stalled headers must hit the named deadline")
        .expect_err("a headerless response cannot be verified");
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

    /// Headers arriving inside the bound succeed unchanged: the reply is
    /// held at its gate until the request is observed there, then let
    /// through well inside the two-second bound, and the answer verifies
    /// and parses on the first attempt. This half stays on a real clock:
    /// the bound has to race a real arrival and release.
    #[tokio::test]
    async fn headers_inside_the_bound_still_verify_and_parse_on_the_first_attempt() {
        // Headers that arrive inside the bound are unchanged: the reply is
        // held at its gate until the request is observed there, then let
        // through, and the answer verifies and parses on the first attempt.
        let mut gated = gated_reply_origin(RES.to_vec()).await;
        let d = descriptor(format!("{}/res.ndjson", gated.uri), RES);
        let fetch = tokio::spawn(async move {
            fetch_manifest_with_header_deadline(
                &client(),
                &BackoffPolicy::none(),
                &d,
                Duration::from_secs(2),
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
        let fetched = tokio::time::timeout(Duration::from_secs(5), fetch)
            .await
            .expect("the released fetch finishes")
            .expect("the fetch task stays joined")
            .expect("headers inside the bound still succeed");
        assert_eq!(fetched.raw, RES);
        assert_eq!(gated.hits.load(Ordering::SeqCst), 1, "no retry was spent");
    }

    /// A bare redirect (a `3xx` with no `Location`) is not a success on the
    /// persistent paths either: the manifest fetch refuses it on the first
    /// attempt, and so does the hotfix download — no retry, no alternate,
    /// even though the body behind it would have verified.
    #[tokio::test]
    async fn a_redirect_without_a_location_is_refused_on_both_persistent_paths() {
        let server = ScriptedServer::start(vec![Reply::new(302, RES)]);
        let d = descriptor(format!("{}/res.ndjson", server.base()), RES);
        let err = fetch_manifest(&client(), &BackoffPolicy::none(), &d)
            .await
            .unwrap_err();
        let chain = format!("{err:#}");
        assert!(chain.contains("302"), "{chain}");
        assert!(!chain.contains("after 5 attempts"), "{chain}");
        assert_eq!(server.hits(), 1, "a decided status is final");

        let server = ScriptedServer::start(vec![Reply::new(302, HOTFIX_A)]);
        let dir = TempDir::new("girpr_test_fetch", "hotfix_redirect");
        let row = fixture_row();
        let err = download(&server, &row, &target(&dir), &BackoffPolicy::none())
            .await
            .unwrap_err();
        let chain = format!("{err:#}");
        assert!(chain.contains("302"), "{chain}");
        assert_eq!(
            server.hits(),
            1,
            "a decided status spends no retry and tries no alternate"
        );
        assert!(!target(&dir).exists());
    }

    /// A body past the hard ceiling is refused as it arrives, on the first
    /// attempt, with the same fatal answer the post-buffer check gave. The
    /// descriptor here even agrees with the oversized body, so the ceiling —
    /// not the descriptor gate — is the only thing that can refuse it.
    #[tokio::test]
    async fn a_manifest_body_past_the_ceiling_is_refused_on_the_first_attempt() {
        let body = vec![b'x'; MAX_MANIFEST_BYTES + 1];
        let server = ScriptedServer::start(vec![Reply::new(200, &body)]);
        let d = descriptor(format!("{}/res.ndjson", server.base()), &body);
        let err = fetch_manifest(&client(), &BackoffPolicy::none(), &d)
            .await
            .unwrap_err();
        let chain = format!("{err:#}");
        assert!(
            chain.contains(&format!("exceeds {MAX_MANIFEST_BYTES} bytes")),
            "{chain}"
        );
        assert!(
            !chain.contains("after 5 attempts"),
            "a fatal answer must not be dressed up as exhaustion: {chain}"
        );
        assert_eq!(server.hits(), 1, "over-ceiling is final, not retried");
    }

    /// A body of exactly the ceiling passes the read and the descriptor gate
    /// (size and MD5 both agree with it), so the refusal above is for the
    /// byte that crosses the line, not the one that reaches it. The content
    /// is filler: `fetch_manifest` verifies but does not parse.
    #[tokio::test]
    async fn a_manifest_body_at_exactly_the_ceiling_is_accepted() {
        let body = vec![b'x'; MAX_MANIFEST_BYTES];
        let server = ScriptedServer::start(vec![Reply::new(200, &body)]);
        let d = descriptor(format!("{}/res.ndjson", server.base()), &body);
        let fetched = fetch_manifest(&client(), &BackoffPolicy::none(), &d)
            .await
            .expect("a body at exactly the ceiling verifies");
        assert_eq!(fetched.raw.len(), MAX_MANIFEST_BYTES);
        assert_eq!(server.hits(), 1);
    }

    #[tokio::test]
    async fn good_body_is_gated_and_published_atomically() {
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_test_fetch", "good_body");
        let path = target(&dir);
        let row = fixture_row();
        let outcome = download(&server, &row, &path, &BackoffPolicy::none())
            .await
            .unwrap();
        assert_eq!(
            outcome,
            DownloadOutcome::Written {
                path: path.clone(),
                bytes: 64
            }
        );
        assert_eq!(std::fs::read(&path).unwrap(), HOTFIX_A);
        assert_eq!(server.hits(), 1);
        // A second call sees an intact target and makes no request.
        let outcome = download(&server, &row, &path, &BackoffPolicy::none())
            .await
            .unwrap();
        assert!(matches!(outcome, DownloadOutcome::Skipped { .. }));
        assert_eq!(server.hits(), 1);
    }

    /// A present target with the right size but wrong bytes is repaired:
    /// the fetched temp is renamed over it, the new bytes land, and no
    /// temp sibling survives beside the target.
    #[tokio::test]
    async fn a_present_but_corrupt_target_is_repaired_by_rename() {
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_test_fetch", "corrupt_present");
        let path = target(&dir);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, [0xabu8; 64]).unwrap();
        let row = fixture_row();
        let outcome = download(&server, &row, &path, &BackoffPolicy::none())
            .await
            .unwrap();
        assert_eq!(
            outcome,
            DownloadOutcome::Written {
                path: path.clone(),
                bytes: 64
            }
        );
        assert_eq!(std::fs::read(&path).unwrap(), HOTFIX_A);
        assert_eq!(server.hits(), 1);
        let mut siblings: Vec<String> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        siblings.sort();
        assert_eq!(
            siblings,
            ["11111111.blk"],
            "the rename leaves no temp sibling behind: {siblings:?}"
        );
    }

    /// The charging seam runs once with the verified size, before publish.
    #[tokio::test]
    async fn an_accepted_pre_publish_charge_runs_once_with_the_verified_size() {
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_test_fetch", "charge_once");
        let path = target(&dir);
        let http = client();
        let row = fixture_row();
        let primary = format!("{}/primary/a.blk", server.base());
        let alternate = format!("{}/alternate/a.blk", server.base());
        let backoff = BackoffPolicy::none();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let calls_charge = Arc::clone(&calls);
        let seen_charge = Arc::clone(&seen);
        let refunds = Arc::new(AtomicUsize::new(0));
        let refunds_hook = Arc::clone(&refunds);
        let mut request = DownloadRequest::new(&http, &backoff, &primary, &alternate, &row, &path);
        request.before_publish = Some(Arc::new(move |bytes: u64| {
            calls_charge.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            seen_charge.store(bytes, std::sync::atomic::Ordering::SeqCst);
            true
        }));
        request.publish_refund = Some(Arc::new(move |_bytes: u64| {
            refunds_hook.fetch_add(1, Ordering::SeqCst);
        }));
        let outcome = download_hotfix(request).await.unwrap();
        assert_eq!(outcome, DownloadOutcome::Written { path, bytes: 64 });
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 64);
        assert_eq!(
            refunds.load(Ordering::SeqCst),
            0,
            "a landed publish never refunds its charge"
        );
    }

    /// A refusal is the typed stop signal, not a download error: nothing is
    /// published, not even a temp sibling.
    #[tokio::test]
    async fn a_refused_pre_publish_charge_stops_before_the_atomic_write() {
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_test_fetch", "write_ceiling");
        let path = target(&dir);
        let http = client();
        let row = fixture_row();
        let primary = format!("{}/primary/a.blk", server.base());
        let alternate = format!("{}/alternate/a.blk", server.base());
        let backoff = BackoffPolicy::none();
        let seen = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let seen_charge = Arc::clone(&seen);
        let refunds = Arc::new(AtomicUsize::new(0));
        let refunds_hook = Arc::clone(&refunds);
        let mut request = DownloadRequest::new(&http, &backoff, &primary, &alternate, &row, &path);
        request.before_publish = Some(Arc::new(move |bytes: u64| {
            seen_charge.store(bytes, std::sync::atomic::Ordering::SeqCst);
            false
        }));
        request.publish_refund = Some(Arc::new(move |_bytes: u64| {
            refunds_hook.fetch_add(1, Ordering::SeqCst);
        }));
        let err = download_hotfix(request).await.unwrap_err();
        assert_eq!(
            err.downcast_ref::<WriteCeilingStopped>(),
            Some(&WriteCeilingStopped),
            "a ceiling refusal is typed, not a generic download failure"
        );
        assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 64);
        assert_eq!(
            refunds.load(Ordering::SeqCst),
            0,
            "a refused charge was never committed, so the refund hook stays silent"
        );
        assert!(!path.exists(), "a refused charge publishes nothing");
        let sibling_dir = dir.join("GenshinImpact_Data/Persistent/blocks/00");
        assert_eq!(
            std::fs::read_dir(&sibling_dir).unwrap().count(),
            0,
            "not even a temp sibling is kept"
        );
    }

    #[tokio::test]
    async fn corrupt_body_fails_the_gate_without_publishing() {
        let corrupt = &HOTFIX_A[..32];
        let server = ScriptedServer::start(vec![Reply::new(200, corrupt)]);
        let dir = TempDir::new("girpr_test_fetch", "corrupt_body");
        let path = target(&dir);
        let row = fixture_row();
        let err = download(&server, &row, &path, &BackoffPolicy::none())
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("size mismatch"), "{err:#}");
        assert!(!path.exists(), "a failed gate never publishes");
        let sibling_dir = dir.join("GenshinImpact_Data/Persistent/blocks/00");
        assert_eq!(
            std::fs::read_dir(&sibling_dir).unwrap().count(),
            0,
            "the temp sibling is removed on failure"
        );
        assert_eq!(
            server.hits(),
            1,
            "a digest failure never tries the alternate"
        );
    }

    #[tokio::test]
    async fn primary_404_switches_to_the_alternate_only() {
        let server =
            ScriptedServer::start(vec![Reply::new(404, "missing"), Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_test_fetch", "primary_404");
        let path = target(&dir);
        let row = fixture_row();
        download(&server, &row, &path, &BackoffPolicy::none())
            .await
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), HOTFIX_A);
        let targets: Vec<String> = server.requests().into_iter().map(|r| r.target).collect();
        assert_eq!(targets.len(), 2);
        assert!(targets[0].starts_with("/primary/"), "{targets:?}");
        assert!(targets[1].starts_with("/alternate/"), "{targets:?}");
    }

    #[tokio::test]
    async fn a_retryable_status_is_retried_on_the_same_url_until_it_answers() {
        let server =
            ScriptedServer::start(vec![Reply::new(503, "busy"), Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_test_fetch", "retryable_status");
        let path = target(&dir);
        let row = fixture_row();
        download(&server, &row, &path, &BackoffPolicy::none())
            .await
            .unwrap();
        assert_eq!(server.hits(), 2);
        assert!(
            server
                .requests()
                .iter()
                .all(|r| r.target.starts_with("/primary/")),
            "a 503 that recovers on this url never reaches for the alternate"
        );
    }

    #[tokio::test]
    async fn md5_and_xxh64_gates_are_preferred_exactly_once() {
        let row = fixture_row();
        let good_hash = row.hash.unwrap();
        let good_md5 = row.md5.clone();

        // Correct XXH64 with a deliberately wrong MD5 still passes: the hash
        // field wins.
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_test_fetch", "hash_wins");
        let hash_row = PersistentRow {
            md5: "00000000000000000000000000000000".into(),
            ..row.clone()
        };
        download(&server, &hash_row, &target(&dir), &BackoffPolicy::none())
            .await
            .unwrap();
        assert_eq!(std::fs::read(target(&dir)).unwrap(), HOTFIX_A);

        // Correct MD5 with a wrong XXH64 fails; no fallback to MD5.
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_test_fetch", "wrong_hash");
        let wrong_hash_row = PersistentRow {
            hash: Some(good_hash ^ 1),
            ..row.clone()
        };
        assert!(
            download(
                &server,
                &wrong_hash_row,
                &target(&dir),
                &BackoffPolicy::none()
            )
            .await
            .is_err()
        );
        assert!(!target(&dir).exists());

        // With no hash, MD5 is the gate.
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_test_fetch", "md5_fallback");
        let md5_row = PersistentRow {
            hash: None,
            md5: good_md5,
            ..row
        };
        download(&server, &md5_row, &target(&dir), &BackoffPolicy::none())
            .await
            .unwrap();
        assert_eq!(std::fs::read(target(&dir)).unwrap(), HOTFIX_A);
    }

    /// The algorithm chosen for a row is the one its gate consults, and an
    /// observation built from that single-algorithm sink gates on its own:
    /// the uncomputed digest is a placeholder the gate never reads.
    #[test]
    fn only_the_preferred_digest_is_computed_and_gates() {
        let row = fixture_row();
        assert!(row.hash.is_some(), "the fixture row carries an XXH64 hash");
        assert_eq!(digest_algos_for(&row), Algorithms::XXHASH64);
        let md5_row = PersistentRow {
            hash: None,
            ..row.clone()
        };
        assert_eq!(digest_algos_for(&md5_row), Algorithms::MD5);

        let mut sink = girpr_digest::Sink::new(digest_algos_for(&row));
        sink.update(HOTFIX_A);
        let observed = observed_from(sink.finish());
        assert!(verify_observed(&row, &observed).is_ok());
        let wrong_hash_row = PersistentRow {
            hash: Some(row.hash.unwrap() ^ 1),
            ..row.clone()
        };
        assert!(
            !verify_observed(&wrong_hash_row, &observed).is_ok(),
            "a wrong XXH64 still fails on the single-algorithm observation"
        );

        let mut sink = girpr_digest::Sink::new(digest_algos_for(&md5_row));
        sink.update(HOTFIX_A);
        let observed = observed_from(sink.finish());
        assert!(verify_observed(&md5_row, &observed).is_ok());
    }

    #[tokio::test]
    async fn a_declared_size_that_is_too_small_refuses_the_body() {
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_test_fetch", "size_cap");
        let row = PersistentRow {
            file_size: 63,
            ..fixture_row()
        };
        let err = download(&server, &row, &target(&dir), &BackoffPolicy::none())
            .await
            .unwrap_err();
        assert!(
            format!("{err:#}").contains("exceeds the 63 bytes"),
            "{err:#}"
        );
        assert!(!target(&dir).exists());
        assert_eq!(
            server.hits(),
            1,
            "an over-size body is decided: no retry and no alternate"
        );
    }

    #[tokio::test]
    async fn published_bytes_are_re_read_and_re_verified() {
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_test_fetch", "reverify");
        let path = target(&dir);
        let http = client();
        let row = fixture_row();
        let primary = format!("{}/primary/a.blk", server.base());
        let alternate = format!("{}/alternate/a.blk", server.base());
        let backoff = BackoffPolicy::none();
        let mut request = DownloadRequest::new(&http, &backoff, &primary, &alternate, &row, &path);
        request.after_publish = Some(Arc::new(|p: &Path| {
            std::fs::write(p, b"tampered after publish").unwrap();
        }));
        let err = download_hotfix(request).await.unwrap_err();
        assert!(
            format!("{err:#}").contains("post-publish re-verify"),
            "{err:#}"
        );
    }

    #[tokio::test]
    async fn read_only_target_is_cleared_and_an_unopenable_one_keeps_the_temp() {
        let row = fixture_row();
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_test_fetch", "readonly");
        let path = target(&dir);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"old bytes").unwrap();
        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&path, permissions).unwrap();
        let outcome = download(&server, &row, &path, &BackoffPolicy::none())
            .await
            .unwrap();
        assert!(matches!(outcome, DownloadOutcome::Written { .. }));
        assert_eq!(std::fs::read(&path).unwrap(), HOTFIX_A);

        // A directory at the target cannot be opened for writing: the verified
        // temp sibling stays put instead of failing the run.
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_test_fetch", "temp_fallback");
        let path = target(&dir);
        std::fs::create_dir_all(&path).unwrap();
        // The parent of the directory-target already exists by construction.
        let outcome = download(&server, &row, &path, &BackoffPolicy::none())
            .await
            .unwrap();
        match outcome {
            DownloadOutcome::TempFallback { path: temp, bytes } => {
                assert_eq!(bytes, 64);
                assert_eq!(std::fs::read(&temp).unwrap(), HOTFIX_A);
            }
            other => panic!("expected a temp fallback, got {other:?}"),
        }
        assert!(path.is_dir(), "the unopenable target is left untouched");
    }

    /// A target whose permission write is forced to fail takes the warn-and-
    /// continue branch: the verified temp sibling still becomes the deliverable.
    #[tokio::test]
    async fn a_failed_read_only_clear_warns_and_keeps_the_temp_sibling() {
        let row = fixture_row();
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_test_fetch", "readonly_set_failed");
        let path = target(&dir);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"old bytes").unwrap();
        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&path, permissions).unwrap();

        let guard = girpr_util_path::readonly::inject_set_permissions_failure();
        let outcome = download(&server, &row, &path, &BackoffPolicy::none())
            .await
            .unwrap();
        drop(guard);

        match outcome {
            DownloadOutcome::TempFallback { path: temp, bytes } => {
                assert_eq!(bytes, 64);
                assert_eq!(std::fs::read(&temp).unwrap(), HOTFIX_A);
            }
            other => panic!("expected a temp fallback, got {other:?}"),
        }
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"old bytes",
            "the target was never cleared or overwritten"
        );
    }

    /// A hotfix body that stalls after its first bytes ends the attempt at
    /// the injected idle deadline — and the attempt is *retried*, one fresh
    /// request per attempt, because a stall is transport-class. The outer
    /// guard only proves the wait ended bounded; the injected deadline is
    /// the mechanism. The header wait runs under that same idle bound, so
    /// the bound stays well above a loopback round-trip under suite load:
    /// the stall this case measures is the silence after the first bytes,
    /// and a round-trip that merely arrives late is not it.
    #[tokio::test]
    async fn a_stalled_hotfix_body_times_out_and_is_retried() {
        let (uri, hits) = stalled_hotfix_origin().await;
        let dir = TempDir::new("girpr_test_fetch", "hotfix_stall");
        let path = target(&dir);
        let parent = path.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&parent).unwrap();
        let row = fixture_row();
        let deadlines = BodyDeadlines::new(Duration::from_millis(500), Duration::from_secs(60));
        let mut consumed = 0u64;
        let err = tokio::time::timeout(
            Duration::from_secs(5),
            fetch_to_temp(
                &client(),
                &BackoffPolicy::none(),
                &uri,
                &row,
                &parent,
                2,
                deadlines,
                &mut consumed,
            ),
        )
        .await
        .expect("the injected idle deadline ends every attempt")
        .map(|_| ())
        .expect_err("a stalled body cannot be gated");
        let chain = format!("{err:#}");
        assert!(
            chain.contains("no bytes for"),
            "the idle bound is the reported cause: {chain}"
        );
        assert!(
            chain.contains("after 2 attempts"),
            "a timeout is retried, not fatal: {chain}"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 2, "one request per attempt");
        assert_eq!(
            consumed, 4,
            "the two bytes each stalled attempt received crossed the wire twice"
        );
    }

    /// An origin that accepts the connection but never sends response headers
    /// ends each attempt at the injected idle bound — the same bound the
    /// streamed body waits under — and the attempt is *retried* like a body
    /// stall, marked transport-spent so the alternate URL may be tried once
    /// this URL's budget is spent. Nothing crossed the wire, so the shared
    /// consumed count stays at zero. The outer guard only proves the wait
    /// ended bounded; the injected idle deadline is the mechanism.
    #[tokio::test(start_paused = true)]
    async fn a_headerless_hotfix_response_times_out_and_is_retried() {
        let (uri, hits) = stalled_headers_origin().await;
        let dir = TempDir::new("girpr_test_fetch", "hotfix_header_stall");
        let path = target(&dir);
        let parent = path.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&parent).unwrap();
        let row = fixture_row();
        let deadlines = BodyDeadlines::new(Duration::from_millis(20), Duration::from_secs(60));
        let mut consumed = 0u64;
        let err = tokio::time::timeout(
            Duration::from_secs(5),
            fetch_to_temp(
                &client(),
                &BackoffPolicy::none(),
                &uri,
                &row,
                &parent,
                2,
                deadlines,
                &mut consumed,
            ),
        )
        .await
        .expect("the injected idle deadline ends every attempt")
        .map(|_| ())
        .expect_err("a headerless response cannot be gated");
        let chain = format!("{err:#}");
        assert!(
            chain.contains("waiting for response headers"),
            "the header wait must be the reported cause: {chain}"
        );
        assert!(
            chain.contains("after 2 attempts"),
            "a header timeout is retried, not fatal: {chain}"
        );
        assert!(
            chain.contains("transport failure"),
            "spending the budget this way may switch to the alternate: {chain}"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 2, "one request per attempt");
        assert_eq!(consumed, 0, "no body bytes crossed the wire");
    }

    /// The total bound's half of the same contract: bytes arriving well
    /// inside the idle window still cannot hold the attempt open past the
    /// total deadline. The stream is fed in memory on a paused clock
    /// rather than over a socket, so the race between the 5 ms gaps and
    /// the 45 ms total bound runs on one clock: over a socket the first
    /// trickled byte is a second, real-time race against that bound,
    /// which suite load can win before anything crosses. Two fresh
    /// streams stand for the two attempts the socket shape spent; the
    /// expiry is the transport-class timeout arm the stalled-body case
    /// proves the download loop retries, so each attempt here asserts
    /// that arm and the bytes it received instead.
    #[tokio::test(start_paused = true)]
    async fn a_trickling_hotfix_body_hits_the_total_deadline() {
        let dir = TempDir::new("girpr_test_fetch", "hotfix_trickle");
        let parent = target(&dir).parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&parent).unwrap();
        let row = fixture_row();
        let deadlines = BodyDeadlines::new(Duration::from_millis(100), Duration::from_millis(45));
        let mut consumed = 0u64;
        for attempt in 1..=2u32 {
            let mut file = File::create(parent.join(format!("trickle-{attempt}.bin"))).unwrap();
            let mut received = 0u64;
            let failure = tokio::time::timeout(
                Duration::from_secs(5),
                stream_hotfix(
                    dribbling_hotfix_pieces(Duration::from_millis(5), 64),
                    row.file_size,
                    &mut file,
                    digest_algos_for(&row),
                    deadlines,
                    &mut received,
                ),
            )
            .await
            .expect("the injected total deadline ends every attempt")
            .expect_err("a trickling body cannot be gated");
            match &failure {
                HotfixStreamError::Timeout(e) => {
                    let chain = format!("{e:#}");
                    assert!(
                        chain.contains("total deadline"),
                        "the total bound is the reported cause: {chain}"
                    );
                }
                other => {
                    panic!("a trickle timeout is transport-class, so it is retried: {other:?}")
                }
            }
            assert!(
                received > 0 && received < row.file_size,
                "attempt {attempt}: the trickled bytes arrived before the total bound ended it"
            );
            consumed = consumed.saturating_add(received);
        }
        assert!(
            consumed > 0,
            "the trickled bytes crossed before the total bound ended each attempt"
        );
    }

    /// A body stream that *fails* — the connection drops mid-body — is the
    /// transport giving up, not the origin answering with a decided body:
    /// it is retried on this URL like a connect failure and a deadline
    /// expiry, one fresh request per attempt, and reported only when the
    /// budget is spent. The production deadlines ride along to prove they
    /// do not interfere.
    #[tokio::test]
    async fn a_dropped_hotfix_body_is_retried_like_a_connect_failure() {
        let (uri, hits) = dropped_hotfix_origin().await;
        let dir = TempDir::new("girpr_test_fetch", "hotfix_dropped");
        let path = target(&dir);
        let parent = path.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&parent).unwrap();
        let row = fixture_row();
        let mut consumed = 0u64;
        let err = fetch_to_temp(
            &client(),
            &BackoffPolicy::none(),
            &uri,
            &row,
            &parent,
            2,
            BodyDeadlines::production(row.file_size),
            &mut consumed,
        )
        .await
        .map(|_| ())
        .expect_err("a dropped body cannot be gated");
        let chain = format!("{err:#}");
        assert!(
            chain.contains("read hotfix body"),
            "the stream failure is the reported cause: {chain}"
        );
        assert!(
            chain.contains("after 2 attempts"),
            "a dropped body is retried, not fatal: {chain}"
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            2,
            "one fresh request per attempt"
        );
        assert_eq!(
            consumed, 4,
            "the two bytes each dropped attempt delivered are counted, twice"
        );
    }

    /// When the primary spends its whole budget on mid-body drops, the
    /// download moves to the alternate URL — whose body passes the same
    /// digest gate before it may publish — instead of failing the file.
    #[tokio::test]
    async fn a_primary_that_drops_mid_body_falls_through_to_the_alternate() {
        let (primary_uri, primary_hits) = dropped_hotfix_origin().await;
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_test_fetch", "hotfix_drop_alternate");
        let path = target(&dir);
        let http = client();
        let row = fixture_row();
        let primary = format!("{primary_uri}/primary/a.blk");
        let alternate = format!("{}/alternate/a.blk", server.base());
        let backoff = BackoffPolicy::none();
        let mut request = DownloadRequest::new(&http, &backoff, &primary, &alternate, &row, &path);
        request.attempts = 2;
        let mut consumed = 0u64;
        request.consumed = Some(&mut consumed);
        let outcome = download_hotfix(request).await.unwrap();
        assert_eq!(
            outcome,
            DownloadOutcome::Written {
                path: path.clone(),
                bytes: 64
            }
        );
        assert_eq!(std::fs::read(&path).unwrap(), HOTFIX_A);
        assert_eq!(
            primary_hits.load(Ordering::SeqCst),
            2,
            "the primary spends its two attempts before the switch"
        );
        assert_eq!(server.hits(), 1, "the alternate serves the gated body");
        assert_eq!(
            consumed, 68,
            "the primary's two dropped two-byte attempts and the alternate's \
             whole gated body all crossed the wire"
        );
    }

    /// Both URLs dropping mid-body spends both budgets and reports the
    /// transport cause, with each origin seeing exactly its own attempts.
    #[tokio::test]
    async fn drops_on_both_urls_exhaust_every_attempt_and_report_the_cause() {
        let (primary_uri, primary_hits) = dropped_hotfix_origin().await;
        let (alternate_uri, alternate_hits) = dropped_hotfix_origin().await;
        let dir = TempDir::new("girpr_test_fetch", "hotfix_drop_both");
        let path = target(&dir);
        let http = client();
        let row = fixture_row();
        let primary = format!("{primary_uri}/primary/a.blk");
        let alternate = format!("{alternate_uri}/alternate/a.blk");
        let backoff = BackoffPolicy::none();
        let mut request = DownloadRequest::new(&http, &backoff, &primary, &alternate, &row, &path);
        request.attempts = 2;
        let mut consumed = 0u64;
        request.consumed = Some(&mut consumed);
        let err = download_hotfix(request).await.unwrap_err();
        let chain = format!("{err:#}");
        assert!(chain.contains("read hotfix body"), "{chain}");
        assert!(chain.contains("after 2 attempts"), "{chain}");
        assert!(chain.contains("every url"), "{chain}");
        assert!(!path.exists(), "no gated body, no publish");
        assert_eq!(primary_hits.load(Ordering::SeqCst), 2);
        assert_eq!(alternate_hits.load(Ordering::SeqCst), 2);
        assert_eq!(
            consumed, 8,
            "two delivered bytes on each of the four dropped attempts"
        );
    }

    /// The target-spelling guard refuses a trailing-dot target before the
    /// rename, after the charge committed: no byte landed and no temp
    /// survives, so the committed charge is given back in full.
    #[tokio::test]
    async fn a_failed_atomic_publish_refunds_the_committed_charge() {
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_test_fetch", "atomic_refund");
        // A trailing-dot name is refused lexically before the rename,
        // after the charge and before any byte lands.
        let path = dir.join("11111111.blk.");
        let http = client();
        let row = fixture_row();
        let primary = format!("{}/primary/a.blk", server.base());
        let alternate = format!("{}/alternate/a.blk", server.base());
        let backoff = BackoffPolicy::none();
        let hooks = MeterHooks::new();
        let mut request = DownloadRequest::new(&http, &backoff, &primary, &alternate, &row, &path);
        hooks.install(&mut request);
        let err = download_hotfix(request).await.unwrap_err();
        let chain = format!("{err:#}");
        assert!(
            chain.contains("publish hotfix") && chain.contains("Windows-trailing dot or space"),
            "{chain}"
        );
        assert_eq!(
            hooks.refund_calls(),
            1,
            "the committed charge is given back once"
        );
        assert_eq!(hooks.refunded_bytes(), 64);
        assert_eq!(
            hooks.figures(),
            (0, 0),
            "settled/live return to their pre-charge values when nothing landed"
        );
        assert!(
            !dir.join("11111111.blk").exists(),
            "the aliased name was not published to"
        );
        assert_eq!(
            std::fs::read_dir(dir.as_ref()).unwrap().count(),
            0,
            "no temp survives the failed publish"
        );
    }

    /// A publish that landed but fails its re-read keeps the committed
    /// charge: the bytes are in the install, tampered or not, so neither
    /// figure gives them back.
    #[tokio::test]
    async fn a_re_read_mismatch_after_publish_keeps_the_committed_charge() {
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_test_fetch", "reread_keeps_charge");
        let path = target(&dir);
        let http = client();
        let row = fixture_row();
        let primary = format!("{}/primary/a.blk", server.base());
        let alternate = format!("{}/alternate/a.blk", server.base());
        let backoff = BackoffPolicy::none();
        let hooks = MeterHooks::new();
        let mut request = DownloadRequest::new(&http, &backoff, &primary, &alternate, &row, &path);
        hooks.install(&mut request);
        request.after_publish = Some(Arc::new(|p: &Path| {
            std::fs::write(p, b"tampered after publish").unwrap();
        }));
        let err = download_hotfix(request).await.unwrap_err();
        assert!(
            format!("{err:#}").contains("post-publish re-verify"),
            "{err:#}"
        );
        assert_eq!(hooks.refund_calls(), 0, "landed bytes keep their charge");
        assert_eq!(hooks.figures(), (64, 64));
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"tampered after publish",
            "the published bytes did land at the target"
        );
    }

    /// A publish that landed but whose file cannot be opened at the re-read
    /// is the same landed arm seen from the other side: the charge stands.
    #[tokio::test]
    async fn a_re_read_open_failure_after_publish_keeps_the_committed_charge() {
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_test_fetch", "reread_open_keeps_charge");
        let path = target(&dir);
        let http = client();
        let row = fixture_row();
        let primary = format!("{}/primary/a.blk", server.base());
        let alternate = format!("{}/alternate/a.blk", server.base());
        let backoff = BackoffPolicy::none();
        let hooks = MeterHooks::new();
        let mut request = DownloadRequest::new(&http, &backoff, &primary, &alternate, &row, &path);
        hooks.install(&mut request);
        request.after_publish = Some(Arc::new(|p: &Path| {
            std::fs::remove_file(p).unwrap();
        }));
        let err = download_hotfix(request).await.unwrap_err();
        assert!(
            format!("{err:#}").contains("for verify"),
            "the re-read open failure is the reported cause: {err:#}"
        );
        assert_eq!(hooks.refund_calls(), 0, "landed bytes keep their charge");
        assert_eq!(hooks.figures(), (64, 64));
        assert!(!path.exists(), "the hook removed the published file");
    }

    /// A kept temp sibling is a landed publish: the charge stands, the
    /// refund hook never runs, and the verified bytes stay in the sibling.
    #[tokio::test]
    async fn a_kept_temp_sibling_keeps_the_committed_charge() {
        let server = ScriptedServer::start(vec![Reply::new(200, HOTFIX_A)]);
        let dir = TempDir::new("girpr_test_fetch", "temp_keeps_charge");
        let path = target(&dir);
        std::fs::create_dir_all(&path).unwrap();
        let http = client();
        let row = fixture_row();
        let primary = format!("{}/primary/a.blk", server.base());
        let alternate = format!("{}/alternate/a.blk", server.base());
        let backoff = BackoffPolicy::none();
        let hooks = MeterHooks::new();
        let mut request = DownloadRequest::new(&http, &backoff, &primary, &alternate, &row, &path);
        hooks.install(&mut request);
        let outcome = download_hotfix(request).await.unwrap();
        match outcome {
            DownloadOutcome::TempFallback { path: temp, bytes } => {
                assert_eq!(bytes, 64);
                assert_eq!(std::fs::read(&temp).unwrap(), HOTFIX_A);
            }
            other => panic!("expected a temp fallback, got {other:?}"),
        }
        assert_eq!(hooks.refund_calls(), 0, "landed bytes keep their charge");
        assert_eq!(hooks.figures(), (64, 64));
    }
}
