//! A canned-reply loopback origin shared by the unit tests.
//!
//! Several tests need an origin that answers with fixed bytes or a fixed
//! status and counts the requests it saw. The server deliberately has no route
//! logic: the tests that need per-target replies or a gated response own those
//! servers themselves, because that routing is the thing they exercise.
//!
//! The canned replies' listener, response writer and request journal come
//! from the wiremock-backed loopback leaf; those helpers only script the
//! status/body sequence and read back the hit count. The one exception is
//! the stalled-headers origin below: it never writes a response, so it stays
//! a hand-rolled socket that reads the request and holds the connection
//! open in silence. This contract stays local to fetch — the product's and
//! both capture mocks script different replies and pin different parts of
//! the journal.

use girpr_loopback_mock::{Reply, ScriptedServer};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;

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
            let hits = Arc::clone(&accepted);
            tokio::spawn(async move {
                hits.fetch_add(1, Ordering::SeqCst);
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
