//! A canned-reply loopback origin shared by the unit tests.
//!
//! Several tests need an origin that answers with fixed bytes or a fixed
//! status and counts the requests it saw. The server deliberately has no route
//! logic: the tests that need per-target replies or a gated response own those
//! servers themselves, because that routing is the thing they exercise.
//!
//! The canned replies' listener, response writer and request journal come
//! from the wiremock-backed loopback leaf; those helpers only script the
//! status/body sequence and read back the hit count. The exceptions are the
//! hand-rolled sockets below: the stalled-headers origin never writes a
//! response, so it reads the request and holds the connection open in
//! silence, and the gated-reply origin holds its one reply until the test
//! releases it, so a slow-but-steady answer is observed by arrival instead
//! of being modelled with a timed delay. This contract stays local to
//! fetch — the product's and both capture mocks script different replies
//! and pin different parts of the journal.

use girpr_loopback_mock::{Reply, ScriptedServer};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};

/// A canned server. The hit count is the only record fetch's tests read.
pub(crate) struct Mock {
    server: ScriptedServer,
}

impl Mock {
    /// How many requests reached the server.
    pub(crate) async fn hits(&self) -> usize {
        self.server.hits()
    }

    /// `http://127.0.0.1:<port>`.
    pub(crate) fn uri(&self) -> String {
        self.server.uri()
    }
}

/// A throwaway HTTP server that answers the nth request with the nth body,
/// repeating the last one, and counts the requests it saw.
///
/// Every reply is `200 OK` with the body as its bytes.
pub(crate) async fn serve_bodies(bodies: Vec<&'static str>) -> Mock {
    serve(200, bodies).await
}

/// A throwaway HTTP server that answers every request with `status` and an
/// empty body, and counts the requests it saw.
///
/// The status is fixed: this server never changes its mind between attempts.
pub(crate) async fn serve_status(status: u16) -> Mock {
    serve(status, vec![""]).await
}

/// A throwaway HTTP server that answers the nth request with `status` and the
/// nth body, repeating the last one, and counts the requests it saw.
///
/// Used where a caller must prove a status is decided before its body is read
/// (for example a non-2xx carrying a JSON wrapper that used to be trusted).
pub(crate) async fn serve_with_status(status: u16, bodies: Vec<&'static str>) -> Mock {
    serve(status, bodies).await
}

/// The canned-response setup the two servers above share.
///
/// The script walks `bodies` in order, repeating the last one once it runs out.
async fn serve(status: u16, bodies: Vec<&'static str>) -> Mock {
    let replies = bodies
        .into_iter()
        .map(|body| Reply::new(status, body))
        .collect();
    Mock {
        server: ScriptedServer::start(replies),
    }
}

/// A loopback origin that accepts the connection, reads the request, then
/// never sends response headers: it holds the socket open in silence until
/// the timed-out client closes its side. Each connection gets its own task
/// so a retried attempt opens a fresh socket while an earlier stalled one
/// is still held.
pub(crate) async fn stalled_headers_origin() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let uri = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let accepted = Arc::clone(&hits);
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            // Count at accept, before the handler task runs: the hit is
            // recorded as soon as the connection lands, not whenever the
            // handler happens to be scheduled.
            accepted.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut request = [0u8; 1024];
                let _ = socket.read(&mut request).await;
                // No response is ever written: the client's send can only
                // finish by hitting its header deadline, which drops the
                // connection and ends this read.
                let mut probe = [0u8; 1];
                let _ = socket.read(&mut probe).await;
            });
        }
    });
    (uri, hits)
}

/// A loopback origin whose one reply is held behind a gate the test opens.
///
/// Each accepted connection is counted at accept, reported on `arrivals`
/// once its request has been read, and answered only after `release` is
/// sent `true` — so a test that needs headers to arrive *inside* its bound
/// observes the arrival and lets the reply through, instead of delaying
/// the reply by a fixed span and hoping the bound stays wider. Release
/// before asserting on the arrival: a failed wait must not strand the
/// fetch behind a gate nobody opens. Dropping the origin's handles ends
/// the wait, so a handler cannot outlive its test.
pub(crate) struct GatedReply {
    /// `http://127.0.0.1:<port>`.
    pub uri: String,
    /// Connections accepted so far, counted at accept.
    pub hits: Arc<AtomicUsize>,
    /// One message per request read, in arrival order.
    pub arrivals: mpsc::UnboundedReceiver<()>,
    /// Send `true` to let every held reply through.
    pub release: watch::Sender<bool>,
}

/// Start a [`GatedReply`] origin answering every request with `body`.
pub(crate) async fn gated_reply_origin(body: Vec<u8>) -> GatedReply {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let uri = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let accepted = Arc::clone(&hits);
    let (arrivals_tx, arrivals) = mpsc::unbounded_channel();
    let (release, _) = watch::channel(false);
    let body = Arc::new(body);
    let release_loop = release.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            accepted.fetch_add(1, Ordering::SeqCst);
            let body = Arc::clone(&body);
            let arrivals_tx = arrivals_tx.clone();
            let mut held = release_loop.subscribe();
            tokio::spawn(async move {
                let mut request = [0u8; 1024];
                let _ = socket.read(&mut request).await;
                let _ = arrivals_tx.send(());
                while !*held.borrow() {
                    if held.changed().await.is_err() {
                        return;
                    }
                }
                let mut response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .into_bytes();
                response.extend_from_slice(&body);
                let _ = socket.write_all(&response).await;
                let _ = socket.flush().await;
            });
        }
    });
    GatedReply {
        uri,
        hits,
        arrivals,
        release,
    }
}
