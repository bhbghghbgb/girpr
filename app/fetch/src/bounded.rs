//! Bounded buffering of a small HTTP body.
//!
//! Some responses are legitimately held whole in memory — the JSON wrappers,
//! the persistent manifests, the dispatcher metadata — but "held whole" must
//! not mean "however much the origin chooses to send". A time bound alone
//! does not limit memory: a fast origin can stream gigabytes inside it. So
//! the caller passes a byte cap sized to the payload it expects, and the
//! read refuses the piece that crosses the cap instead of appending it. The
//! buffer therefore never grows past the cap, however fast the bytes arrive.
//!
//! The cap counts the bytes delivered to the caller — for a response the
//! transport decompresses, that is the decompressed count, which is what
//! memory holds.

use std::fmt;
use std::future::Future;
use std::time::Duration;

use futures_util::{Stream, StreamExt};

/// Why a capped body read stopped short.
#[derive(Debug)]
pub enum CappedReadError<E> {
    /// The body crossed the caller's cap. The crossing piece was not
    /// appended, so nothing past the cap is retained.
    TooLarge { cap: usize },
    /// The underlying body stream failed.
    Source(E),
}

impl<E: fmt::Display> fmt::Display for CappedReadError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { cap } => write!(f, "body exceeds {cap} bytes"),
            Self::Source(e) => write!(f, "{e}"),
        }
    }
}

impl<E: fmt::Display + fmt::Debug> std::error::Error for CappedReadError<E> {}

/// Read a body stream whole, refusing to retain more than `cap` bytes.
///
/// A body of exactly `cap` bytes is accepted; the first piece that would
/// take the total past it is refused instead of appended. An empty stream
/// reads as an empty body at any cap, including zero.
pub async fn read_capped_body<S, B, E>(
    mut body: S,
    cap: usize,
) -> Result<Vec<u8>, CappedReadError<E>>
where
    S: Stream<Item = Result<B, E>> + Unpin,
    B: AsRef<[u8]>,
{
    let mut buf: Vec<u8> = Vec::new();
    while let Some(piece) = body.next().await {
        let piece = piece.map_err(CappedReadError::Source)?;
        let chunk = piece.as_ref();
        // `buf.len() <= cap` is the loop invariant, so this subtraction
        // cannot underflow, and the crossing piece is refused before it is
        // copied into the buffer.
        if chunk.len() > cap - buf.len() {
            return Err(CappedReadError::TooLarge { cap });
        }
        buf.extend_from_slice(chunk);
    }
    Ok(buf)
}

/// Production idle bound between pieces of a streamed body.
///
/// The same thirty seconds the buffered body reads use as their whole-read
/// deadline, applied here as a *resetting* bound: every piece that arrives
/// rearms it, so a steady slow link keeps working while an origin that goes
/// quiet mid-body ends the attempt instead of holding its slot open.
pub(crate) const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// The sustained wire rate the total bound assumes, in bytes per second.
///
/// The total deadline for a body is the idle bound plus one second per
/// `STREAM_MIN_RATE_BYTES_PER_SEC` of its wire cap (see
/// [`BodyDeadlines::production`]), so the implied floor is gentler than the
/// buffered reads': a one-mebibyte JSON body inside thirty seconds implies
/// roughly thirty-four kibibytes per second, while a streamed body only has
/// to sustain sixteen. An origin dripping far below that rate is not a slow
/// link worth holding a budget slot for — a game-sized download at that rate
/// would take weeks — so the attempt ends and the retry policy takes over.
const STREAM_MIN_RATE_BYTES_PER_SEC: u64 = 16 << 10;

/// Cap on any computed total deadline.
///
/// A declared wire cap can be absurd even after the absolute chunk ceilings
/// (a hotfix row's declared size is not ceiling-checked the way a chunk's
/// is), and the computed total must stay a real deadline rather than a
/// duration nobody chose. Twenty-four hours is past any legitimate attempt:
/// at the minimum rate above it covers roughly a terabyte of wire bytes.
const STREAM_MAX_TOTAL_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);

/// The two deadlines on one streamed body attempt: an idle bound that resets
/// on every piece, and a total bound from the start of the stream.
///
/// The idle bound is the stall killer — no piece for `idle` ends the
/// attempt however large the body still is. The total bound is the trickle
/// killer — pieces arriving inside the idle window still end the attempt
/// once the whole stream has run past `total`, so a body cannot be held open
/// indefinitely by metering out bytes just under the idle bound. Production
/// totals scale with the body's wire cap ([`BodyDeadlines::production`]), so
/// a large body on a slow-but-steady link gets the time its size needs at the
/// minimum sustained rate, plus the idle bound as headroom.
///
/// Both bounds are per attempt and per body, never client-wide: the retry
/// loop's backoff between attempts is budgeted separately, exactly as it was
/// before these bounds existed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BodyDeadlines {
    idle: Duration,
    total: Duration,
}

impl BodyDeadlines {
    /// Explicit deadlines, for the seams that inject short bounds in tests.
    #[cfg(test)]
    pub(crate) fn new(idle: Duration, total: Duration) -> Self {
        Self { idle, total }
    }

    /// The idle bound: how long one wait may go quiet before the attempt
    /// ends. The wait for response headers uses this same bound (see
    /// [`await_response_headers`]), so a headerless stall is bounded exactly
    /// like a stalled body piece.
    pub(crate) fn idle(self) -> Duration {
        self.idle
    }

    /// Production deadlines for a body whose wire bytes are capped at
    /// `wire_cap`: the idle bound, and a total of one idle bound plus one
    /// second per [`STREAM_MIN_RATE_BYTES_PER_SEC`] wire bytes, saturated
    /// and capped at [`STREAM_MAX_TOTAL_TIMEOUT`].
    ///
    /// `wire_cap` is the caller's own cap on the compressed stream (a
    /// chunk's reserved compressed size, a manifest's compressed ceiling, a
    /// hotfix row's declared size): the tightest bound the attempt already
    /// enforces as bytes arrive, so the total can only be as generous as the
    /// body it times.
    pub(crate) fn production(wire_cap: u64) -> Self {
        let scaled = Duration::from_secs(wire_cap.div_ceil(STREAM_MIN_RATE_BYTES_PER_SEC));
        let total = STREAM_IDLE_TIMEOUT
            .saturating_add(scaled)
            .min(STREAM_MAX_TOTAL_TIMEOUT);
        Self {
            idle: STREAM_IDLE_TIMEOUT,
            total,
        }
    }
}

/// Which of a [`BodyDeadlines`] pair a wait ran past, carrying the bound that
/// fired so the caller's error can name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BodyWaitError {
    /// No piece arrived within the idle bound.
    Idle(Duration),
    /// The stream as a whole ran past the total bound.
    Total(Duration),
}

impl fmt::Display for BodyWaitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Idle(idle) => write!(f, "no bytes for {idle:?}"),
            Self::Total(total) => write!(f, "exceeded its {total:?} total deadline"),
        }
    }
}

/// Why waiting for response headers stopped short.
#[derive(Debug)]
pub(crate) enum HeaderWaitError<E> {
    /// The send itself failed; the transport error is the caller's to
    /// classify, exactly as an unbounded `send()` failure was.
    Send(E),
    /// No response headers arrived within the bound. A transport-class
    /// stall, like a body deadline expiry: retryable wherever body
    /// deadlines already are.
    TimedOut(Duration),
}

/// Run a `send()` future under `deadline` and hand back its response.
///
/// A `send()` future completes when the response headers arrive, so this
/// bounds the wait for headers with the same idle bound the streamed bodies
/// use: an origin that accepts the connection and then stays quiet ends the
/// attempt instead of holding its slot open. The client's own connect
/// timeout still applies inside the send and fires first (every production
/// deadline here is wider than the connect timeout), and cancelling the
/// send on expiry drops the connection, so a retry starts fresh. Body
/// waits are untouched: they keep their own idle/total deadlines once the
/// headers are in.
pub(crate) async fn await_response_headers<Fut, T, E>(
    deadline: Duration,
    send: Fut,
) -> Result<T, HeaderWaitError<E>>
where
    Fut: Future<Output = Result<T, E>>,
{
    match tokio::time::timeout(deadline, send).await {
        Ok(Ok(response)) => Ok(response),
        Ok(Err(error)) => Err(HeaderWaitError::Send(error)),
        Err(_) => Err(HeaderWaitError::TimedOut(deadline)),
    }
}

/// Wait for the next piece of a streamed body under `deadlines`, where
/// `started` is when this attempt's stream began.
///
/// The wait runs to whichever bound falls first: `idle` from now, or `total`
/// from `started`. A piece that arrives in time is handed back untouched —
/// including the stream's own transport errors, which stay the caller's to
/// classify — and `None` is the stream's end. Expiry is reported as a
/// [`BodyWaitError`] naming the bound that fired; both bounds are stalls of
/// the transport, never answers about the body's contents.
///
/// Cancelling the wait drops the `next()` future: the standard body streams
/// behind this seam (reqwest's, and the test streams) lose nothing by it,
/// because a piece is only taken once it is ready.
pub(crate) async fn next_piece<S, B, E>(
    body: &mut S,
    deadlines: BodyDeadlines,
    started: tokio::time::Instant,
) -> Result<Option<Result<B, E>>, BodyWaitError>
where
    S: Stream<Item = Result<B, E>> + Unpin,
{
    let total_deadline = started
        .checked_add(deadlines.total)
        .unwrap_or_else(|| started + STREAM_MAX_TOTAL_TIMEOUT);
    let now = tokio::time::Instant::now();
    let idle_deadline = now.checked_add(deadlines.idle).unwrap_or(total_deadline);
    match tokio::time::timeout_at(idle_deadline.min(total_deadline), body.next()).await {
        Ok(piece) => Ok(piece),
        Err(_) => Err(if tokio::time::Instant::now() >= total_deadline {
            BodyWaitError::Total(deadlines.total)
        } else {
            BodyWaitError::Idle(deadlines.idle)
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;

    #[tokio::test]
    async fn a_body_at_exactly_the_cap_is_accepted_across_pieces() {
        let body = stream::iter([Ok::<_, std::io::Error>(&b"ab"[..]), Ok(&b"cd"[..])]);
        let read = read_capped_body(body, 4).await.expect("exactly at the cap");
        assert_eq!(read, b"abcd");
    }

    #[tokio::test]
    async fn the_piece_that_crosses_the_cap_is_refused() {
        let body = stream::iter([Ok::<_, std::io::Error>(&b"ab"[..]), Ok(&b"cde"[..])]);
        let err = read_capped_body(body, 4).await.expect_err("past the cap");
        assert!(
            matches!(err, CappedReadError::TooLarge { cap: 4 }),
            "{err:?}"
        );
        assert_eq!(format!("{err}"), "body exceeds 4 bytes");
    }

    #[tokio::test]
    async fn a_single_piece_larger_than_the_cap_is_refused() {
        let body = stream::iter([Ok::<_, std::io::Error>(&b"abcde"[..])]);
        let err = read_capped_body(body, 4)
            .await
            .expect_err("one oversized piece");
        assert!(
            matches!(err, CappedReadError::TooLarge { cap: 4 }),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn an_empty_stream_is_an_empty_body_even_at_a_zero_cap() {
        let body = stream::iter(Vec::<Result<&[u8], std::io::Error>>::new());
        let read = read_capped_body(body, 0).await.expect("empty body");
        assert!(read.is_empty());
        let one = stream::iter([Ok::<_, std::io::Error>(&b"x"[..])]);
        let err = read_capped_body(one, 0)
            .await
            .expect_err("one byte past a zero cap");
        assert!(
            matches!(err, CappedReadError::TooLarge { cap: 0 }),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn a_stream_failure_is_reported_as_the_source_error() {
        let body = stream::iter([
            Ok::<_, std::io::Error>(&b"ab"[..]),
            Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                "dropped",
            )),
        ]);
        let err = read_capped_body(body, 16)
            .await
            .expect_err("the stream failed");
        match err {
            CappedReadError::Source(e) => assert_eq!(e.to_string(), "dropped"),
            other => panic!("a transport failure stays a source error: {other:?}"),
        }
    }

    /// The production deadlines: the shared idle bound, a total that grows
    /// one second per minimum-rate chunk of wire cap on top of it, and a cap
    /// that keeps an absurd declared size from computing an absurd deadline.
    #[test]
    fn production_deadlines_scale_with_the_wire_cap_and_stop_at_the_ceiling() {
        let empty = BodyDeadlines::production(0);
        assert_eq!(empty.idle, Duration::from_secs(30));
        assert_eq!(
            empty.total,
            Duration::from_secs(30),
            "an empty body gets just the idle bound as its total"
        );
        assert_eq!(
            BodyDeadlines::production(STREAM_MIN_RATE_BYTES_PER_SEC).total,
            Duration::from_secs(31),
            "one minimum-rate second of wire cap buys one second of total"
        );
        assert_eq!(
            BodyDeadlines::production(64 << 20).total,
            Duration::from_secs(30 + 4096),
            "a 64 MiB wire cap buys 4096 s at the minimum rate, plus the idle bound"
        );
        assert_eq!(
            BodyDeadlines::production(u64::MAX).total,
            STREAM_MAX_TOTAL_TIMEOUT,
            "an absurd wire cap saturates at the total ceiling, never beyond"
        );
    }
}
