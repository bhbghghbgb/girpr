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
}
