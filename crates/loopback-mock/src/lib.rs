//! A wiremock-backed loopback HTTP server for canned test replies.
//!
//! Each [`ScriptedServer`] owns a `wiremock` `MockServer` on its own ephemeral
//! loopback port, answers a scripted sequence of replies (the last one repeats)
//! and records the requests it saw. Listener, HTTP parsing, keep-alive, header
//! writing and shutdown all belong to the library; this crate keeps only the
//! small scripting contract its callers share: reply order, the invocation
//! count and the request journal.
//!
//! The server deliberately knows nothing about what a reply or a request means
//! to any program that uses it. Each caller keeps its own canned-server
//! contract on top — which statuses and headers it scripts, which hit counts it
//! pins and which parts of the journal it asserts — so the repair, fetch and
//! capture tests do not end up sharing a single fake-server policy.
//!
//! A bind or mutex failure here is a broken test rather than a condition a
//! caller can recover from, so the test-only `expect`/`unwrap` style used by the
//! other fixture helpers applies to this crate too.
#![allow(clippy::expect_used, clippy::unwrap_used)]

#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tokio::runtime::Handle;
use wiremock::http::HeaderMap;
use wiremock::matchers::any;
use wiremock::{Match, Mock, MockServer, Request, Respond, ResponseTemplate};

/// One scripted reply: a status, a body and the response headers to send with
/// it. Header names are lowercased when they are added, so every caller spells
/// the same header the same way on the wire. Repeating a name appends another
/// header line, in the order the values were added.
#[derive(Clone, Debug)]
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
    pub headers: Vec<(String, String)>,
    /// An async delay applied by the mock before the response is written. It
    /// models an origin that is slow to answer, so a caller's overlap is
    /// observable without a guard or a sleep in the responder itself.
    pub delay: Option<Duration>,
}

impl Reply {
    /// A reply with the given status and body bytes and no extra headers.
    pub fn new(status: u16, body: impl AsRef<[u8]>) -> Self {
        Self {
            status,
            body: body.as_ref().to_vec(),
            headers: Vec::new(),
            delay: None,
        }
    }

    /// The same reply, answered only after `delay`. The wait happens in the
    /// mock's async response path, so several delayed replies still overlap.
    pub fn delayed(status: u16, body: impl AsRef<[u8]>, delay: Duration) -> Self {
        Self {
            delay: Some(delay),
            ..Self::new(status, body)
        }
    }

    /// Append a response header. A name with several values produces several
    /// header lines, in the order they were appended.
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers
            .push((name.to_ascii_lowercase(), value.to_owned()));
        self
    }
}

/// One request the server received, as recorded in its journal.
#[derive(Clone, Debug)]
pub struct RecordedRequest {
    pub method: String,
    pub target: String,
    pub headers: HeaderMap,
}

/// Turns a scripted reply into a wiremock response and records the incoming
/// request synchronously. wiremock's own journal is async to read; recording in
/// the responder keeps `hits()` and `requests()` on the same synchronous API the
/// callers already use, and counts exactly the requests that a mock answered.
struct RecordingRespond {
    template: ResponseTemplate,
    journal: Arc<Mutex<Vec<RecordedRequest>>>,
}

impl Respond for RecordingRespond {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let target = format!(
            "{}{}",
            request.url.path(),
            request
                .url
                .query()
                .map(|query| format!("?{query}"))
                .unwrap_or_default()
        );
        self.journal.lock().unwrap().push(RecordedRequest {
            method: request.method.as_str().to_owned(),
            target,
            headers: request.headers.clone(),
        });
        self.template.clone()
    }
}

impl Reply {
    /// The reply's bytes as a wiremock response. An empty mime leaves the
    /// caller's own `content-type` headers (if any) untouched.
    fn into_template(self) -> ResponseTemplate {
        let mut template = ResponseTemplate::new(self.status);
        if let Some(delay) = self.delay {
            template = template.set_delay(delay);
        }
        for (name, value) in self.headers {
            template = template.append_header(name, value);
        }
        template.set_body_raw(self.body, "")
    }
}

/// Match one recorded target, including its query string. Unlike the scripted
/// replies, a routed reply does not depend on which request arrives first: two
/// concurrent fetches can be answered by distinct bodies.
#[derive(Clone)]
struct TargetMatcher(String);

impl Match for TargetMatcher {
    fn matches(&self, request: &Request) -> bool {
        let target = format!(
            "{}{}",
            request.url.path(),
            request
                .url
                .query()
                .map(|query| format!("?{query}"))
                .unwrap_or_default()
        );
        target == self.0
    }
}

/// Counts runtime setups so a test can pin that many servers share one.
#[cfg(test)]
static RUNTIME_BUILDS: AtomicUsize = AtomicUsize::new(0);

/// The one Tokio runtime this process uses to drive wiremock's async
/// constructors. wiremock runs each listener on its own thread, so this
/// runtime only has to drive `start`/`mount` futures; keeping it alive for the
/// process means every server shares a single setup and dropping a server
/// never has to wait for a runtime to wind down. The runtime is held in a
/// static, so it is never shut down while a server is still being dropped, and
/// process exit does not join it.
fn runtime_handle() -> &'static Handle {
    static HANDLE: OnceLock<Handle> = OnceLock::new();
    HANDLE.get_or_init(|| {
        #[cfg(test)]
        RUNTIME_BUILDS.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("girpr-loopback-mock".to_owned())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("build loopback mock runtime");
                sender
                    .send(runtime.handle().clone())
                    .expect("publish loopback mock runtime handle");
                runtime.block_on(std::future::pending::<()>());
            })
            .expect("spawn loopback mock runtime thread");
        receiver.recv().expect("start loopback mock runtime")
    })
}

/// Run `build` on the shared runtime and wait here for its result. The leaf's
/// callers are frequently already inside another Tokio runtime, where
/// `Handle::block_on` would panic; a synchronous channel keeps the API usable
/// from both async and synchronous tests, and blocks the caller for exactly as
/// long as the old per-server helper-thread join did.
fn drive<F, T>(build: F) -> T
where
    F: std::future::Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    let (sender, receiver) = std::sync::mpsc::channel();
    runtime_handle().spawn(async move {
        let _ = sender.send(build.await);
    });
    receiver
        .recv()
        .expect("loopback mock constructor did not finish")
}

/// A canned server on its own ephemeral loopback port.
///
/// Dropping it drops the underlying wiremock server, but that does not stop
/// its listener before returning: wiremock pools the server started here,
/// and the listener can keep answering on the same port after the drop. Do
/// not rely on the port being closed — or on a dropped server having stopped
/// answering — once drop has returned. A server built by
/// [`ScriptedServer::start_expecting`] also verifies its exact hit count on
/// drop.
pub struct ScriptedServer {
    base: String,
    // Kept for its `Drop`: dropping it verifies wiremock's (empty)
    // expectation set, then returns the pooled server to wiremock's pool
    // without stopping its listener.
    _server: MockServer,
    journal: Arc<Mutex<Vec<RecordedRequest>>>,
    expected: Option<u64>,
}

impl ScriptedServer {
    /// Start a server that answers `replies` in order, repeating the last one.
    pub fn start(replies: Vec<Reply>) -> Self {
        Self::start_inner(replies, None)
    }

    /// Start a server that also verifies the request count on drop. A caller
    /// that scripts an answer it must **not** consume uses this form to pin the
    /// exact number of requests the test was supposed to make.
    pub fn start_expecting(replies: Vec<Reply>, expected: u64) -> Self {
        Self::start_inner(replies, Some(expected))
    }

    /// Start a server that answers each exact target with its own reply,
    /// regardless of arrival order. Each route repeats for every hit, so a
    /// retried request sees the same answer; unrouted targets get a recorded
    /// 404. This is the form a concurrent fan-out needs: body selection must
    /// not depend on which request the origin happens to see first. A target
    /// listed twice is answered by its first registration every time — do
    /// not script two bodies for one target expecting a choice between them.
    pub fn start_routed(routes: Vec<(&str, Reply)>) -> Self {
        assert!(
            !routes.is_empty(),
            "a routed server needs at least one reply"
        );
        let journal = Arc::new(Mutex::new(Vec::new()));
        let mounted: Vec<(String, ResponseTemplate)> = routes
            .into_iter()
            .map(|(target, reply)| (target.to_owned(), reply.into_template()))
            .collect();

        let mock_journal = Arc::clone(&journal);
        let server = drive(async move {
            let server = MockServer::start().await;
            for (target, template) in mounted {
                Mock::given(TargetMatcher(target))
                    .respond_with(RecordingRespond {
                        template,
                        journal: Arc::clone(&mock_journal),
                    })
                    .mount(&server)
                    .await;
            }
            Mock::given(any())
                .respond_with(RecordingRespond {
                    template: ResponseTemplate::new(404),
                    journal: Arc::clone(&mock_journal),
                })
                .mount(&server)
                .await;
            server
        });

        Self {
            base: server.uri(),
            _server: server,
            journal,
            expected: None,
        }
    }

    fn start_inner(replies: Vec<Reply>, expected: Option<u64>) -> Self {
        assert!(
            !replies.is_empty(),
            "a canned server needs at least one reply"
        );
        let journal = Arc::new(Mutex::new(Vec::new()));
        let last = replies.len() - 1;
        let templates: Vec<ResponseTemplate> =
            replies.into_iter().map(Reply::into_template).collect();

        // wiremock's constructors are async and need a Tokio reactor, but they
        // only register mocks: wiremock runs each listener on a thread it owns.
        // Drive them on the process-wide runtime so they can be called from
        // synchronous and async tests alike.
        let mock_journal = Arc::clone(&journal);
        let server = drive(async move {
            let server = MockServer::start().await;
            for (index, template) in templates.into_iter().enumerate() {
                let mut mock = Mock::given(any()).respond_with(RecordingRespond {
                    template,
                    journal: Arc::clone(&mock_journal),
                });
                // Equal-priority mocks are tried in registration
                // order. Every reply answers once except the last,
                // which has no cap — that is "last reply repeats".
                if index != last {
                    mock = mock.up_to_n_times(1);
                }
                mock.mount(&server).await;
            }
            server
        });

        Self {
            base: server.uri(),
            _server: server,
            journal,
            expected,
        }
    }

    /// `http://127.0.0.1:<port>` for this instance.
    pub fn base(&self) -> &str {
        &self.base
    }

    /// The same base URL under the name the canned-server helpers use.
    pub fn uri(&self) -> String {
        self.base.clone()
    }

    /// How many requests reached this server.
    pub fn hits(&self) -> usize {
        self.journal.lock().unwrap().len()
    }

    /// Every request recorded so far, in arrival order.
    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.journal.lock().unwrap().clone()
    }
}

impl Drop for ScriptedServer {
    fn drop(&mut self) {
        if let Some(expected) = self.expected {
            let got = self.hits() as u64;
            assert_eq!(
                got, expected,
                "unexpected number of requests reached the mock"
            );
        }
        // `self._server` is dropped next: wiremock verifies its own
        // expectations (none are registered here) and returns the pooled
        // server to its pool; its listener is not stopped by the drop.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpStream;

    fn port_of(server: &ScriptedServer) -> u16 {
        server
            .base()
            .rsplit(':')
            .next()
            .expect("base has a port")
            .parse()
            .expect("numeric port")
    }

    /// Status and body of one raw GET, so the script can be pinned without
    /// taking a dependency on an HTTP client in this leaf.
    fn get(base_port: u16) -> (u16, String) {
        get_path(base_port, "/x")
    }

    /// [`get`] for an explicit target, query string included.
    fn get_path(base_port: u16, path: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", base_port)).expect("connect");
        stream
            .write_all(
                format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .expect("write request");
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).expect("read response");
        let text = String::from_utf8_lossy(&bytes);
        let status = text
            .split_whitespace()
            .nth(1)
            .expect("status line")
            .parse()
            .expect("numeric status");
        let body = text
            .split_once("\r\n\r\n")
            .expect("end of headers")
            .1
            .trim()
            .to_owned();
        (status, body)
    }

    /// Replies are consumed in script order, then the last one repeats.
    #[test]
    fn scripted_replies_run_in_order_and_the_last_repeats() {
        let server =
            ScriptedServer::start(vec![Reply::new(201, "first"), Reply::new(202, "second")]);
        let port = port_of(&server);
        let seen: Vec<_> = (0..4).map(|_| get(port)).collect();
        assert_eq!(
            seen,
            vec![
                (201, "first".to_owned()),
                (202, "second".to_owned()),
                (202, "second".to_owned()),
                (202, "second".to_owned()),
            ]
        );
        assert_eq!(server.hits(), 4);
        assert_eq!(server.requests().len(), 4);
    }

    /// One runtime answers every server in the process, and dropping every
    /// server leaves that runtime usable: a server started afterwards is
    /// answered normally. Returning from the drop at all is part of the
    /// assertion — the shared runtime runs a pending future forever, so a
    /// drop that waited for it to wind down would never return — and no
    /// wall-clock bound is involved.
    #[test]
    fn many_servers_share_one_runtime_and_drop_leaves_it_usable() {
        let servers: Vec<_> = (0..8)
            .map(|_| ScriptedServer::start(vec![Reply::new(200, "ok")]))
            .collect();
        assert_eq!(RUNTIME_BUILDS.load(Ordering::Relaxed), 1);
        for server in &servers {
            assert_eq!(get(port_of(server)), (200, "ok".to_owned()));
            assert_eq!(server.hits(), 1);
            assert_eq!(server.requests().len(), 1);
        }
        drop(servers);
        let server = ScriptedServer::start(vec![Reply::new(200, "ok")]);
        assert_eq!(get(port_of(&server)), (200, "ok".to_owned()));
        assert_eq!(server.hits(), 1);
        assert_eq!(RUNTIME_BUILDS.load(Ordering::Relaxed), 1);
    }

    /// Routed replies are chosen by exact target, not arrival order, and
    /// each route repeats: the second hit on `/b` gets `/b`'s body again,
    /// however the requests were interleaved.
    #[test]
    fn routed_replies_follow_the_target_not_the_arrival_order() {
        let server = ScriptedServer::start_routed(vec![
            ("/a", Reply::new(201, "for-a")),
            ("/b?x=1", Reply::new(202, "for-b")),
        ]);
        let port = port_of(&server);
        assert_eq!(get_path(port, "/b?x=1"), (202, "for-b".to_owned()));
        assert_eq!(get_path(port, "/a"), (201, "for-a".to_owned()));
        assert_eq!(get_path(port, "/b?x=1"), (202, "for-b".to_owned()));
        assert_eq!(server.hits(), 3);
        let recorded = server.requests();
        let targets: Vec<&str> = recorded.iter().map(|r| r.target.as_str()).collect();
        assert_eq!(targets, vec!["/b?x=1", "/a", "/b?x=1"]);
    }

    /// An unrouted target gets the recorded 404 fallthrough: the miss is
    /// journalled like any other request, so a test can see that the
    /// request arrived and matched nothing.
    #[test]
    fn a_routed_miss_is_a_recorded_404() {
        let server = ScriptedServer::start_routed(vec![("/a", Reply::new(200, "for-a"))]);
        let port = port_of(&server);
        let (status, _) = get_path(port, "/nowhere");
        assert_eq!(status, 404);
        assert_eq!(server.hits(), 1);
        assert_eq!(server.requests()[0].target, "/nowhere");
        // And the routed target still answers after a miss.
        assert_eq!(get_path(port, "/a"), (200, "for-a".to_owned()));
    }

    /// Duplicate targets: both routes are mounted, and the first
    /// registration answers every time (wiremock tries equal-priority
    /// mocks in registration order). Callers must not script two bodies
    /// for one target and expect either to be chosen deliberately — this
    /// pins the de facto behaviour so a wiremock change is a visible test
    /// change rather than a silent swap of scripted bodies.
    #[test]
    fn duplicate_routed_targets_answer_from_one_route() {
        let server = ScriptedServer::start_routed(vec![
            ("/dup", Reply::new(201, "first")),
            ("/dup", Reply::new(202, "second")),
        ]);
        let port = port_of(&server);
        let first = get_path(port, "/dup");
        let second = get_path(port, "/dup");
        assert_eq!(first, second, "one route answers both hits");
        assert_eq!(first, (201, "first".to_owned()));
        assert_eq!(server.hits(), 2);
    }

    /// A scripted answer that was never consumed fails the pinned count on drop.
    #[test]
    #[should_panic(expected = "unexpected number of requests reached the mock")]
    fn start_expecting_asserts_hit_count_on_drop() {
        let server = ScriptedServer::start_expecting(vec![Reply::new(200, "ok")], 1);
        assert_eq!(server.hits(), 0);
    }
}
