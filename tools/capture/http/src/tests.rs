use super::*;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

fn the_record_claims_exactly_the_headers_the_client_is_configured_with() {
    // **The defect in one assertion.** A record that names headers the client
    // was not configured with makes a false claim about its own request, in
    // the one field a reader would use the log for. Both sides are now built
    // from one list, so this cannot drift by editing one of them — asserted
    // rather than assumed, because the whole failure mode was two lists that
    // nobody compared.
    let ua = "test-agent/1.0";
    let recorded = RequestRecord::default_req_headers(ua, None);
    let configured = client_default_headers(ua).expect("header map");

    let mut from_client: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in configured.iter() {
        from_client.insert(
            name.as_str().to_string(),
            value.to_str().expect("ascii header").to_string(),
        );
    }
    assert_eq!(
        recorded, from_client,
        "the bundle's claim about the request and the request must be the same"
    );
    assert!(recorded.contains_key("accept"), "accept is sent");
    assert!(recorded.contains_key("user-agent"), "user-agent is sent");
}

fn the_record_does_not_claim_a_compression_it_cannot_decode() {
    // Naming `gzip` on the wire without reqwest's `gzip` feature is not a
    // no-op: the CDN would answer compressed and reqwest, unable to
    // decompress, would hand back the compressed bytes — so every manifest
    // digest in the bundle would be a digest of compressed JSON. This is the
    // half of the choice that a "just send gzip" fix would get wrong.
    assert_eq!(
        ACCEPT_ENCODING, "identity",
        "the tool offers no compression, so it must not claim any"
    );
    let headers = RequestRecord::default_req_headers("ua", None);
    assert_eq!(headers["accept-encoding"], "identity");
}

fn a_range_is_recorded_and_is_not_part_of_the_shared_set() {
    // `Range` is the one per-request header, so it is the one the shared
    // list must not carry — a client-wide `Range` would make every request a
    // byte range.
    assert!(
        !shared_req_headers("ua").contains_key("range"),
        "a client-wide Range would break every request but the first"
    );
    let with = RequestRecord::default_req_headers("ua", Some("bytes=0-1023"));
    assert_eq!(with["range"], "bytes=0-1023");
}

fn a_repeated_header_is_one_key_with_values_joined_by_newline() {
    let name: HeaderName = "set-cookie".parse().expect("header name");
    let mut h = HeaderMap::new();
    h.append(name.clone(), HeaderValue::from_static("a=1; Path=/"));
    h.append(name.clone(), HeaderValue::from_static("b=2; HttpOnly"));
    h.append(name, HeaderValue::from_static("c=3; SameSite=Lax"));

    let map = header_map(&h);
    assert_eq!(map.len(), 1, "one key for the repeated name");
    assert_eq!(
        map.get("set-cookie").map(String::as_str),
        Some("a=1; Path=/\nb=2; HttpOnly\nc=3; SameSite=Lax"),
        "every value is kept, in insertion order"
    );
}

fn a_single_header_value_is_unchanged() {
    let mut h = HeaderMap::new();
    h.insert(
        HeaderName::from_static("etag"),
        HeaderValue::from_static("\"313EA8\""),
    );
    let map = header_map(&h);
    assert_eq!(map.get("etag").map(String::as_str), Some("\"313EA8\""));
    assert!(!map["etag"].contains('\n'), "no delimiter for one value");
}

fn a_non_utf8_header_value_is_still_recorded_as_hex() {
    let name = HeaderName::from_static("x-binary");
    let mut h = HeaderMap::new();
    h.append(
        name.clone(),
        HeaderValue::from_bytes(&[0xff, 0x80, 0xfe]).expect("binary value"),
    );
    h.append(name, HeaderValue::from_static("tail"));
    let map = header_map(&h);
    assert_eq!(
        map.get("x-binary").map(String::as_str),
        Some("ff80fe\ntail"),
        "hex fallback is per value and the values are still joined"
    );
}

/// `content_type` is deliberately read from the joined response header map
/// (`resp_headers.get("content-type")`), not from the first `Content-Type` wire
/// value. For the single ASCII header a real origin sends the two are identical,
/// which is why the recorded-JSON golden fixture cannot tell them apart. An
/// origin that repeats the header exposes the difference: the derived value is
/// every value joined by `\n`. Pin it here so a future reader does not "fix" it
/// back to first-value semantics.
async fn content_type_is_the_joined_value_when_the_origin_repeats_it() {
    use girpr_loopback_mock::{Reply, ScriptedServer};
    let reply = Reply::new(200, b"body")
        .header("content-type", "application/json")
        .header("content-type", "text/plain");
    let server = ScriptedServer::start(vec![reply]);
    let f = fetcher(1, Arc::new(RecordingSleep::default()));
    let url = format!("{}/content-type", server.uri());

    let obs = f
        .observe(&url, Kind::Probe)
        .await
        .expect("a 200 is observed");
    assert_eq!(obs.status, 200);
    assert_eq!(
        obs.content_type.as_deref(),
        Some("application/json\ntext/plain"),
        "content_type is the joined header value, not the first one"
    );
    // The provenance row records the same joined value under resp_headers, so
    // the field the reader sees and the field the code branches on agree.
    assert_eq!(
        recorded(&f)
            .resp_headers
            .get("content-type")
            .map(String::as_str),
        Some("application/json\ntext/plain")
    );
}

/// The other half of the same edge: a non-UTF-8 `Content-Type` value is recorded
/// as lowercase hex, not dropped. The joined-map derivation is pinned end to end
/// by [`content_type_is_the_joined_value_when_the_origin_repeats_it`]; this pins
/// the encoding a non-UTF-8 value contributes to that joined map.
fn content_type_from_non_utf8_bytes_is_hex_encoded_in_the_joined_value() {
    let name: HeaderName = "content-type".parse().expect("header name");
    let mut h = HeaderMap::new();
    h.append(
        name,
        HeaderValue::from_bytes(&[0xff, 0x80]).expect("binary value"),
    );
    let map = header_map(&h);
    assert_eq!(map.get("content-type").map(String::as_str), Some("ff80"));
}

// ---------------------------------------------------------------- URLs --

// --------------------------------------------------------------- retry --

fn the_backoff_is_exponential_from_the_second_attempt_and_capped() {
    // The schedule is the leaf's exponential one with jitter disabled, so the
    // delays are exact, not a range. The first call is the delay *before*
    // attempt 2; attempt 1 never waits (the loop does not call next_delay).
    let mut b = RetryPolicy::new(10).backoff();
    assert_eq!(b.next_delay(), Some(Duration::from_millis(500)));
    assert_eq!(b.next_delay(), Some(Duration::from_millis(1000)));
    assert_eq!(b.next_delay(), Some(Duration::from_millis(2000)));
    assert_eq!(b.next_delay(), Some(Duration::from_millis(4000)));
    assert_eq!(b.next_delay(), Some(Duration::from_millis(8000)));
    assert_eq!(b.next_delay(), Some(Duration::from_secs(10)), "capped");
    // Doubling past the cap must stay clamped, not overflow or grow past 10 s.
    for _ in 0..57 {
        assert_eq!(b.next_delay(), Some(Duration::from_secs(10)));
    }
}

fn at_least_one_attempt_is_always_made() {
    assert_eq!(RetryPolicy::new(0).attempts, 1);
    assert_eq!(RetryPolicy::new(1).attempts, 1);
    assert_eq!(RetryPolicy::new(5).attempts, 5);
}

/// `ZeroSleep` is the sleeper the test-only hook selects, and its whole contract
/// is that it returns immediately no matter what delay it is handed. The
/// assertion is a first-poll state check, not a timer verdict: the future
/// handed a 60-second delay must be `Ready` on its first poll, with no
/// clock involved — a 100 ms timeout around it raced a scheduler pause
/// and failed a sleeper that had in fact returned at once.
async fn zero_sleep_returns_immediately_even_for_a_long_delay() {
    use std::task::{Context, Poll, Waker};
    let sleeper = ZeroSleep;
    let mut fut = Box::pin(sleeper.sleep(Duration::from_secs(60)));
    match fut.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(()) => {}
        Poll::Pending => {
            panic!("ZeroSleep must never wait, even for a 60 second delay")
        }
    }
}

/// The whole retry policy in one test: a `404` is not worth retrying, a
/// `503` is, and a timeout is.
fn only_overload_and_server_faults_are_retryable() {
    for s in [408, 429, 500, 502, 503, 504, 599] {
        assert!(RetryPolicy::should_retry_status(s), "{s} should retry");
    }
    for s in [200, 204, 206, 301, 302, 400, 401, 403, 404, 410, 451] {
        assert!(!RetryPolicy::should_retry_status(s), "{s} must not retry");
    }
}

// ----------------------------------------------------------------- log --

fn sequence_numbers_are_reserved_at_issue_time_and_stay_unique() {
    let log = RequestLog::new();
    let a = log.reserve();
    let b = log.reserve();
    assert_eq!((a, b), (1, 2));
    // Reserving before pushing is what keeps concurrent fetches in issue
    // order; the log stays sorted even if records arrive out of order.
    let mk = |seq, url: &str| RequestRecord {
        seq,
        ts: RequestStamp::now(),
        kind: Kind::Chunk,
        method: "GET",
        url: url.to_string(),
        range: None,
        status: 200,
        final_url: url.to_string(),
        redirected: false,
        elapsed_ms: 1,
        req_headers: Arc::new(BTreeMap::new()),
        resp_headers: BTreeMap::new(),
        bytes_in: 10,
        stored_as: None,
        attempts: 1,
    };
    log.push(mk(b, "/second"));
    log.push(mk(a, "/first"));
    // Pushed out of order, read back in **seq** order: a `--jobs 8` capture
    // lands its chunk fetches whenever the network finishes, so completion
    // order and `seq` order differ in exactly the run that has the most of
    // them.
    let records = log.records();
    let seqs: Vec<u64> = records.iter().map(|r| r.seq).collect();
    assert_eq!(seqs, vec![a, b], "records come back in seq order");
    let urls: Vec<&str> = records.iter().map(|r| r.url.as_str()).collect();
    assert_eq!(
        urls,
        vec!["/first", "/second"],
        "so issue order is recoverable"
    );
    assert_eq!(log.bytes_in(), 20);
    assert_eq!(log.len(), 2);
    assert!(!log.is_empty());
}

fn stored_as_is_filled_in_by_sequence_number() {
    let log = RequestLog::new();
    let seq = log.reserve();
    log.push(RequestRecord {
        seq,
        ts: RequestStamp::now(),
        kind: Kind::Manifest,
        method: "GET",
        url: "https://x/m".into(),
        range: None,
        status: 200,
        final_url: "https://x/m".into(),
        redirected: false,
        elapsed_ms: 1,
        req_headers: Arc::new(BTreeMap::new()),
        resp_headers: BTreeMap::new(),
        bytes_in: 5,
        stored_as: None,
        attempts: 1,
    });
    log.set_stored_as(seq, "manifests/7.1.0/game.manifest.zst");
    assert_eq!(
        log.records()[0].stored_as.as_deref(),
        Some("manifests/7.1.0/game.manifest.zst")
    );
    // An unknown seq is ignored rather than appended: a typo must not create
    // a phantom record.
    log.set_stored_as(999, "nowhere");
    assert_eq!(log.len(), 1);
}

/// `set_stored_as` reaches the right row **whatever order the rows landed
/// in** — which is the property the `by_seq` index buys, and the one a
/// `--jobs 8` capture actually depends on.
///
/// A linear scan that returned the *first* match rather than the one with
/// the matching `seq` would pass the single-row test above and fail this.
fn stored_as_finds_its_row_among_rows_that_landed_out_of_order() {
    let log = RequestLog::new();
    let mk = |seq: u64, url: &str| RequestRecord {
        seq,
        ts: RequestStamp::now(),
        kind: Kind::Chunk,
        method: "GET",
        url: url.to_string(),
        range: None,
        status: 200,
        final_url: url.to_string(),
        redirected: false,
        elapsed_ms: 1,
        req_headers: Arc::new(BTreeMap::new()),
        resp_headers: BTreeMap::new(),
        bytes_in: 7,
        stored_as: None,
        attempts: 1,
    };
    let seqs: Vec<u64> = (0..64).map(|_| log.reserve()).collect();
    // Land them backwards, as a saturated chunk fetcher would.
    for &s in seqs.iter().rev() {
        log.push(mk(s, &format!("/chunk/{s}")));
    }
    assert_eq!(log.len(), 64);

    for &s in seqs.iter() {
        log.set_stored_as(s, format!("chunks/blobs/{s}.zst"));
    }

    for &s in seqs.iter() {
        let row = log
            .records()
            .into_iter()
            .find(|r| r.seq == s)
            .expect("the row is there");
        assert_eq!(
            row.stored_as.as_deref(),
            Some(format!("chunks/blobs/{s}.zst").as_str()),
            "seq {s} got someone else's path"
        );
    }
}

fn the_log_renders_as_ndjson_with_every_field_present() {
    let log = RequestLog::new();
    let seq = log.reserve();
    log.push(RequestRecord {
        seq,
        ts: "2026-10-14T10:15:02.117Z".into(),
        kind: Kind::Api,
        method: "GET",
        url: "https://x/getGameConfigs".into(),
        range: Some("bytes=0-9".into()),
        status: 200,
        final_url: "https://x/getGameConfigs".into(),
        redirected: false,
        elapsed_ms: 418,
        req_headers: Arc::new(BTreeMap::from([(
            "user-agent".to_string(),
            "UnityPlayer/2019.4.40f1 (UnityWebRequest/1.0, libcurl/7.80.0-DEV)".to_string(),
        )])),
        resp_headers: BTreeMap::from([("etag".to_string(), "\"313EA8\"".to_string())]),
        bytes_in: 1529,
        stored_as: Some("api/getGameConfigs.json".into()),
        attempts: 2,
    });
    let text = log.to_ndjson().expect("the log renders");
    assert_eq!(text.lines().count(), 1);
    let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    for key in [
        "seq",
        "ts",
        "kind",
        "method",
        "url",
        "range",
        "status",
        "final_url",
        "redirected",
        "elapsed_ms",
        "req_headers",
        "resp_headers",
        "bytes_in",
        "stored_as",
        "attempts",
    ] {
        assert!(v.get(key).is_some(), "missing {key} in {text}");
    }
    assert_eq!(v["kind"], "api");
    assert_eq!(v["seq"], 1);
    assert_eq!(v["attempts"], 2);
    assert_eq!(v["resp_headers"]["etag"], "\"313EA8\"");
    assert!(text.ends_with('\n'), "ndjson must be newline-terminated");
}

fn a_repeated_header_round_trips_as_one_string_with_the_newline_delimiter() {
    let log = RequestLog::new();
    let seq = log.reserve();
    log.push(RequestRecord {
        seq,
        ts: "2026-10-17T12:33:35.971Z".into(),
        kind: Kind::Api,
        method: "GET",
        url: "https://x/set-cookie".into(),
        range: None,
        status: 200,
        final_url: "https://x/set-cookie".into(),
        redirected: false,
        elapsed_ms: 1,
        req_headers: Arc::new(BTreeMap::new()),
        resp_headers: BTreeMap::from([("set-cookie".to_string(), "a=1\nb=2".to_string())]),
        bytes_in: 0,
        stored_as: None,
        attempts: 1,
    });
    let text = log.to_ndjson().expect("the log renders");
    let v: serde_json::Value =
        serde_json::from_str(text.lines().next().expect("one row")).expect("valid json");
    let value = v["resp_headers"]["set-cookie"]
        .as_str()
        .expect("one JSON string, not an array");
    assert_eq!(value, "a=1\nb=2", "the delimiter survives the round trip");
    assert_eq!(value.split('\n').collect::<Vec<_>>(), vec!["a=1", "b=2"]);
}

/// A writer that announces it has entered `write`, then blocks there until
/// the test releases it — a rendezvous, so the lock's state can be observed
/// with no timing assumption.
///
/// Only the first `write` call takes part: the pair is `take`n, so later calls
/// pass straight through. A single release therefore cannot deadlock if
/// `write_ndjson_to` calls `write` more than once. The release wait still has
/// a timeout as a deadlock guard, so a panicking test fails rather than hangs.
struct SlowWrite {
    rendezvous: Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>,
}

impl std::io::Write for SlowWrite {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Some((entered, release)) = self.rendezvous.take() {
            let _ = entered.send(());
            // The test is alive and sends after its `try_lock`; the timeout
            // only stops a failing test from hanging the runner.
            let _ = release.recv_timeout(std::time::Duration::from_secs(5));
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A writer that accepts `ok` bytes, then fails.
struct FailsAfter {
    left: usize,
}

impl std::io::Write for FailsAfter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.left == 0 {
            return Err(std::io::Error::other("no space left on device"));
        }
        let n = self.left.min(buf.len());
        self.left -= n;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A disk that fills mid-write must **not** be reported as a successful log.
///
/// The log is streamed, which introduces a hazard a whole-document write does not
/// have: a partially written `requests.ndjson` is a file that exists and is
/// short. `write_ndjson_to` propagates the write error instead of returning a
/// count, so the run fails loudly — and the count it *would* have returned is
/// exactly the number of records that made it to disk, which is why the error
/// must not be swallowed.
fn a_write_that_fails_mid_stream_is_an_error_not_a_short_log() {
    let log = RequestLog::new();
    for _ in 0..20 {
        let seq = log.reserve();
        log.push(RequestRecord {
            seq,
            ts: RequestStamp::now(),
            kind: Kind::Chunk,
            method: "GET",
            url: "/x".into(),
            range: None,
            status: 200,
            final_url: "/x".into(),
            redirected: false,
            elapsed_ms: 1,
            req_headers: Arc::new(BTreeMap::new()),
            resp_headers: BTreeMap::new(),
            bytes_in: 1,
            stored_as: None,
            attempts: 1,
        });
    }

    // Enough for a few rows, nowhere near all twenty.
    let mut w = FailsAfter { left: 40 };
    let err = log
        .write_ndjson_to(&mut w)
        .expect_err("a failing writer must not look like a short success");
    assert!(
        err.to_string().contains("no space left"),
        "the OS error must survive, not be replaced: {err}"
    );

    // And a sink that never fails still gets everything.
    let mut ok: Vec<u8> = Vec::new();
    assert_eq!(log.write_ndjson_to(&mut ok).unwrap(), 20);
    assert_eq!(ok.iter().filter(|&&b| b == b'\n').count(), 20);
}

/// The write happens **outside** the lock.
///
/// A byte-for-byte test cannot see this — moving the `write_all` calls inside
/// the locked scope produces identical output — and it matters because the log
/// is shared with the fetchers: a slow disk holding the log lock would stall
/// every in-flight request's bookkeeping.
///
/// So it is checked directly. The writer signals from inside `write` and then
/// blocks there until the test releases it; if the lock were held across that
/// window, `try_lock` could not succeed while the writer waits. Correct code
/// releases the lock before writing, so `try_lock` succeeds on the first
/// attempt — and the rendezvous means that is observed, not assumed.
fn the_write_happens_with_the_log_lock_released() {
    use std::sync::mpsc;

    let log = RequestLog::new();
    for _ in 0..4 {
        let seq = log.reserve();
        log.push(RequestRecord {
            seq,
            ts: RequestStamp::now(),
            kind: Kind::Chunk,
            method: "GET",
            url: "/x".into(),
            range: None,
            status: 200,
            final_url: "/x".into(),
            redirected: false,
            elapsed_ms: 1,
            req_headers: Arc::new(BTreeMap::new()),
            resp_headers: BTreeMap::new(),
            bytes_in: 1,
            stored_as: None,
            attempts: 1,
        });
    }

    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let writer_log = log.clone();
    let handle = std::thread::spawn(move || {
        let mut w = SlowWrite {
            rendezvous: Some((entered_tx, release_rx)),
        };
        writer_log.write_ndjson_to(&mut w).expect("write");
    });

    entered_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the writer should have entered write()");

    // The writer is inside `write` and parked there, on the other thread.
    let free = log.0.try_lock().is_ok();
    release_tx.send(()).expect("the writer is waiting");
    handle.join().expect("writer thread");

    assert!(
        free,
        "the log lock is held across the write, so a slow disk would stall \
         every fetch that is still logging"
    );
}

fn an_empty_log_is_an_empty_file() {
    let log = RequestLog::new();
    assert!(log.is_empty());
    assert_eq!(log.to_ndjson().expect("an empty log renders"), "");
    assert_eq!(log.bytes_in(), 0);
}

/// `write_ndjson_to` sorts indices rather than sorting cloned records, so it
/// has to reproduce `records()`'s ordering **exactly**.
///
/// Two properties, and the second is the one a mutation would break:
///
/// 1. Records land out of order (a saturated chunk fetcher) and come out in
///    `seq` order — an unsorted writer passes on a log pushed in order, which
///    is why the push order here is deliberately reversed.
/// 2. A **duplicate `seq` loses no row.** `records()` refuses to read through
///    `by_seq` for exactly this reason; sorting indices keeps that property,
///    and a writer that deduplicated by `seq` would quietly drop a row from
///    the audit log this tool exists to produce. Three rows share `seq` 2, so
///    a length assertion alone is not enough — every row is matched by its
///    URL too.
fn the_streaming_writer_orders_by_seq_and_drops_nothing() {
    let log = RequestLog::new();
    let mk = |seq: u64, url: &str| RequestRecord {
        seq,
        ts: RequestStamp::now(),
        kind: Kind::Chunk,
        method: "GET",
        url: url.to_string(),
        range: None,
        status: 200,
        final_url: url.to_string(),
        redirected: false,
        elapsed_ms: 1,
        req_headers: Arc::new(BTreeMap::new()),
        resp_headers: BTreeMap::new(),
        bytes_in: 7,
        stored_as: None,
        attempts: 1,
    };
    // Push order is the reverse of seq order, plus a three-way seq collision.
    for (seq, url) in [(3_u64, "/c"), (2, "/a"), (1, "/z"), (2, "/b"), (2, "/d")] {
        log.push(mk(seq, url));
    }

    let mut out: Vec<u8> = Vec::new();
    let n = log.write_ndjson_to(&mut out).unwrap();
    assert_eq!(n, 5, "every row must be written, duplicates included");

    let got = String::from_utf8(out).expect("utf8");
    let rows: Vec<serde_json::Value> = got
        .lines()
        .map(|l| serde_json::from_str(l).expect("a row"))
        .collect();
    assert_eq!(rows.len(), 5);

    // Sorted by seq...
    let seqs: Vec<u64> = rows.iter().map(|r| r["seq"].as_u64().unwrap()).collect();
    assert_eq!(seqs, vec![1, 2, 2, 2, 3], "rows must come out in seq order");

    // ...and stable within a collision, so all three seq-2 rows survive with
    // distinct URLs. A dedup-by-seq writer fails here, not on `n`.
    let dup_urls: Vec<&str> = rows
        .iter()
        .filter(|r| r["seq"] == 2)
        .map(|r| r["url"].as_str().unwrap())
        .collect();
    assert_eq!(dup_urls, vec!["/a", "/b", "/d"]);

    // And it agrees with the document `records()` would have produced.
    let expected: String = log
        .records()
        .iter()
        .map(|r| serde_json::to_string(r).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(got, format!("{expected}\n"));
}

/// `write_ndjson` goes through `BufWriter`, so its output has to equal
/// `to_ndjson`'s — a buffer boundary inside the file would be the kind of
/// thing only a byte comparison catches.
fn the_buffered_file_write_equals_the_string() {
    let log = RequestLog::new();
    for _ in 0..300 {
        let seq = log.reserve();
        log.push(RequestRecord {
            seq,
            ts: RequestStamp::now(),
            kind: Kind::Chunk,
            method: "GET",
            url: format!("/chunk/{seq}/{}", "x".repeat(900)),
            range: Some(format!("bytes={seq}-")),
            status: 200,
            final_url: format!("/chunk/{seq}"),
            redirected: false,
            elapsed_ms: 3,
            req_headers: Arc::new(BTreeMap::new()),
            resp_headers: BTreeMap::new(),
            bytes_in: 1000 + seq,
            stored_as: None,
            attempts: 1,
        });
    }
    // 300 rows of ~950 B is ~285 KB, past the 256 KB BufWriter, so the
    // write really does cross a flush boundary mid-document.
    let dir = girpr_tempdir::TempDir::new("gircap-http-ndjson", "crosses_a_flush");
    let path = dir.join("api").join("requests.ndjson");
    let n = log.write_ndjson(&path).expect("write");
    assert_eq!(n, 300);
    assert_eq!(
        std::fs::read(&path).expect("read"),
        log.to_ndjson().expect("the log renders").into_bytes(),
        "the buffered file must be byte-identical to the string"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// --------------------------------------------------------- mock servers --

// Two test servers with deliberately different jobs.
//
// `canned` feeds `reqwest` a scripted status/body pair through the
// wiremock-backed loopback leaf, which owns the listener, the invocation
// counts and the request journal. `malformed` stays a small raw-socket
// helper, because a well-behaved mock server cannot announce a
// `Content-Length` larger than the body it sends, or omit the header
// entirely — and those two shapes are the whole point of those tests.

/// Canned replies, served on a wiremock-backed loopback server.
mod canned {
    use girpr_loopback_mock::{RecordedRequest, Reply, ScriptedServer};

    /// A canned server. wiremock owns the listener and reply writing; the
    /// loopback leaf keeps only reply order, the invocation count and the
    /// request journal. This module keeps gircap-http's own scripting
    /// contract (which headers are sent and which counts are pinned).
    pub struct Mock {
        server: ScriptedServer,
    }

    impl Mock {
        /// How many requests reached the server.
        pub async fn hits(&self) -> usize {
            self.server.hits()
        }

        /// The requests recorded, for asserting what went on the wire.
        pub async fn requests(&self) -> Vec<RecordedRequest> {
            self.server.requests()
        }

        /// `http://127.0.0.1:<port>`.
        pub fn uri(&self) -> String {
            self.server.uri()
        }
    }

    /// Serve `statuses` in order, one reply per request, on any path.
    ///
    /// `extra` are response headers the product records (`content-range`,
    /// `set-cookie`, ...) but that are not part of the canned body. Every
    /// reply also carries the `content-type` and `etag` the tests pin.
    pub async fn spawn(
        statuses: Vec<(u16, &'static [u8])>,
        extra: &[(&'static str, &'static str)],
    ) -> Mock {
        let expected = statuses.len() as u64;
        spawn_expect(statuses, expected, extra).await
    }

    /// [`spawn`] with an explicit expected request count. Used by the tests
    /// that deliberately script an answer they must **not** consume: the
    /// count is verified when the server is dropped.
    pub async fn spawn_expect(
        statuses: Vec<(u16, &'static [u8])>,
        expect: u64,
        extra: &[(&'static str, &'static str)],
    ) -> Mock {
        let replies = statuses
            .into_iter()
            .map(|(status, body)| {
                let mut reply = Reply::new(status, body)
                    .header("content-type", "application/octet-stream")
                    .header("etag", "\"abc\"");
                for (name, value) in extra {
                    reply = reply.header(name, value);
                }
                reply
            })
            .collect();
        Mock {
            server: ScriptedServer::start_expecting(replies, expect),
        }
    }
}

/// The one raw-socket helper that stays: malformed responses.
mod malformed {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};

    /// One scripted answer, and how much of it is actually delivered.
    ///
    /// `claim` is the `Content-Length` the server announces. Setting it
    /// larger than `body.len()` makes the server promise more than it sends
    /// and then hang up — **a truncated response**, the one failure a real
    /// CDN produces and the only way to exercise the retry path from
    /// *mid-body*. `omit_length` sends no header at all, the one shape a
    /// `Content-Length` pre-check cannot see.
    pub struct Answer {
        pub status: u16,
        pub body: &'static [u8],
        pub claim: Option<usize>,
        pub omit_length: bool,
    }

    pub struct Mock {
        pub port: u16,
        hits: Arc<AtomicU32>,
    }

    impl Mock {
        pub async fn hits(&self) -> usize {
            self.hits.load(Ordering::SeqCst) as usize
        }
    }

    pub fn spawn_answers(answers: Vec<Answer>) -> Mock {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicU32::new(0));
        let h = Arc::clone(&hits);
        std::thread::spawn(move || {
            for a in answers {
                let Ok((stream, _)) = listener.accept() else {
                    return;
                };
                h.fetch_add(1, Ordering::SeqCst);
                serve_one(stream, a.status, a.body, a.claim, a.omit_length);
            }
            // The script is exhausted. A well-behaved client stops here, but a
            // regression that makes one more request must fail fast rather than
            // hang until the client's timeout: keep accepting and close any
            // extra connection immediately so the caller sees EOF at once
            // instead of an unanswered socket sitting in the listen backlog.
            while let Ok((stream, _)) = listener.accept() {
                drop(stream);
            }
        });
        Mock { port, hits }
    }

    fn serve_one(
        mut stream: TcpStream,
        status: u16,
        body: &'static [u8],
        claim: Option<usize>,
        omit_length: bool,
    ) {
        // Read the request off the socket so the client does not see a response
        // before it has written one. Only the status line is needed here;
        // the malformed tests do not assert on the request journal.
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).ok();

        let head = format!(
            "HTTP/1.1 {status} X\r\n{}Content-Type: application/octet-stream\r\nETag: \"abc\"\r\nServer: MockOSS\r\nConnection: close\r\n\r\n",
            if omit_length {
                String::new()
            } else {
                format!("Content-Length: {}\r\n", claim.unwrap_or(body.len()))
            }
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body);
        let _ = stream.flush();
    }
}

use canned::{spawn, spawn_expect};
use malformed::{Answer, spawn_answers};

/// The base URL of either mock, so one `url` helper serves both.
trait BaseUrl {
    fn base(&self) -> String;
}

impl BaseUrl for canned::Mock {
    fn base(&self) -> String {
        self.uri()
    }
}

impl BaseUrl for malformed::Mock {
    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

fn url<M: BaseUrl>(mock: &M, path: &str) -> String {
    format!("{}{path}", mock.base())
}

fn fetcher(retries: u32, sleeper: Arc<dyn Sleep>) -> Fetcher {
    fetcher_with(retries, sleeper, DEFAULT_MAX_RESPONSE_BYTES)
}

/// [`fetcher`] with an explicit body ceiling, for the ceiling's own tests.
fn fetcher_with(retries: u32, sleeper: Arc<dyn Sleep>, max_response_bytes: u64) -> Fetcher {
    Fetcher::with_sleeper(
        Transport {
            retries,
            timeout: Duration::from_secs(5),
            max_response_bytes,
        },
        RequestLog::new(),
        sleeper,
    )
    .expect("client builds")
}

/// [`fetcher`] with an explicit error-body retention budget.
fn fetcher_with_error_budget(retries: u32, sleeper: Arc<dyn Sleep>, budget: u64) -> Fetcher {
    Fetcher::with_sleeper_and_error_budget(
        Transport {
            retries,
            timeout: Duration::from_secs(5),
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
        },
        RequestLog::new(),
        sleeper,
        budget,
    )
    .expect("client builds")
}

/// The provenance row a fetch logged, for asserting what was **recorded**.
///
/// `Fetched` carries only a `seq`, so the assertions read the log instead —
/// which is the thing that actually reaches the bundle.
///
/// Returns the **last** row, because a retried request logs every attempt:
/// the row carrying the final `attempts` count is the last one.
fn recorded(f: &Fetcher) -> RequestRecord {
    let v = f.log().records();
    assert!(!v.is_empty(), "nothing was recorded");
    v.into_iter().next_back().expect("at least one row")
}

/// A panicking metadata job keeps its index and carries its own cause.
///
/// The slot string reaches `fetch_errors` and the summary, so reporting
/// only "a request task panicked" loses the one text that says why.
/// The loop carries each future's index through the panic boundary and
/// downcasts its payload, so the cause reaches this error with its slot.
async fn a_panicking_request_task_keeps_its_index_and_cause() {
    let f = fetcher(1, Arc::new(RecordingSleep::default()));
    let items = [0usize, 1, 2];
    let got = f
        .map_concurrently(&items, 2, |_fetcher, i, _item| async move {
            if i == 1 {
                panic!("metadata job exploded");
            }
            (i, Ok::<usize, String>(i * 10))
        })
        .await;

    assert_eq!(got.len(), 3);
    assert_eq!(got[0].as_ref().ok(), Some(&0));
    let why = got[1]
        .as_ref()
        .expect_err("the middle job panicked")
        .to_string();
    assert!(why.contains("item 1"), "the index is context: {why}");
    assert!(
        why.contains("metadata job exploded"),
        "the cause must survive: {why}"
    );
    assert_eq!(got[2].as_ref().ok(), Some(&20), "the rest still runs");
}

/// A panic in one fetch must not take the log — or the run — with it.
///
/// Poisoning was genuinely reachable, not theoretical: the log's lock sits
/// inside the concurrent chunk fetcher, so one task panicking while it holds
/// this lock poisons it for every other task. The old
/// `.expect("request log is not poisoned")` at eight sites then made every
/// later writer panic too, so a single panic anywhere turned into a run that
/// could not even record its own failure — while `Store::one` was explicitly
/// built to tolerate a panicking fetch task and carry on.
fn a_poisoned_request_log_still_takes_records() {
    let other = RequestLog::new();
    let log = RequestLog::new();
    assert_eq!(log.reserve(), 1, "issue order starts at 1");

    // Poison it exactly the way a panicking fetch task would.
    let panicker = log.clone();
    let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _held = panicker.0.lock().expect("held only in order to poison");
        panic!("a fetch task died holding the log");
    }));
    assert!(died.is_err(), "the panic is the point");
    assert!(log.0.is_poisoned(), "and it did poison the lock");

    // Which is the whole claim: the next writer carries on.
    let seq = log.reserve();
    assert_eq!(seq, 2, "a poisoned log still numbers");
    let r = RequestRecord {
        seq,
        ts: "2026-01-01T00:00:00.000Z".into(),
        kind: Kind::Chunk,
        method: "GET",
        url: "https://example.invalid/x".into(),
        range: None,
        status: 200,
        final_url: String::new(),
        redirected: false,
        elapsed_ms: 1,
        req_headers: Arc::new(BTreeMap::new()),
        resp_headers: BTreeMap::new(),
        bytes_in: 0,
        stored_as: None,
        attempts: 1,
    };
    log.push(r);
    log.set_stored_as(seq, "somewhere");
    assert_eq!(log.len(), 1, "and still records");
    assert_eq!(log.bytes_in(), 0);
    let back = log.records();
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].stored_as.as_deref(), Some("somewhere"));
    // Poisoning is per-lock, not global: an unrelated log is unaffected.
    assert_eq!(other.len(), 0);
}
async fn waiting_for_a_retry_yields_the_runtime_rather_than_blocking_it() {
    // `#[tokio::test]` runs a current-thread runtime: one worker, and
    // everything on it. A *synchronous* sleep in the retry backoff would hold
    // that worker for its whole duration — which is what makes `--jobs 64` on
    // a 4-core box stall with every worker asleep.
    //
    // The assertion is completion order, not elapsed time: a 10 ms sleep
    // must complete while the long waiter is still asleep. If the waiter
    // held the only worker, the 10 ms sleep could not even start until the
    // waiter finished, so it would be recorded first. The waiter's ten
    // seconds is the margin a scheduling pause would have to exceed to
    // blur the order — and it costs the suite nothing, because the waiter
    // is detached and the runtime drops it at the end of the aggregate
    // test. (The old form asserted the 10 ms sleep took <200 ms of wall
    // clock, which a loaded machine could violate without any blocking.)
    use std::sync::atomic::AtomicBool;
    let finished = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&finished);
    let _waiter = tokio::spawn(async move {
        RealSleep.sleep(Duration::from_secs(10)).await;
        flag.store(true, Ordering::SeqCst);
    });
    // Let the waiter reach its sleep before starting ours.
    tokio::task::yield_now().await;
    tokio::time::sleep(Duration::from_millis(10)).await;

    assert!(
        !finished.load(Ordering::SeqCst),
        "the 10 ms sleep completed only after the long waiter finished: \
             the waiter held the only worker"
    );
}

async fn a_first_attempt_success_records_attempts_one_and_no_waiting() {
    let mock = spawn(vec![(200, b"hello")], &[]).await;
    let sleeper = Arc::new(RecordingSleep::default());
    let f = fetcher(3, sleeper.clone());
    let got = f
        .get(&url(&mock, "/x"), Kind::Chunk, None)
        .await
        .expect("200");

    assert_eq!(got.body, b"hello");
    assert_eq!(recorded(&f).attempts, 1);
    assert_eq!(recorded(&f).status, 200);
    assert_eq!(recorded(&f).bytes_in, 5);
    assert_eq!(recorded(&f).method, "GET");
    assert_eq!(recorded(&f).kind, Kind::Chunk);
    assert!(!recorded(&f).redirected);
    assert_eq!(recorded(&f).req_headers["user-agent"], user_agent());
    assert_eq!(
        sleeper.delays(),
        Vec::<Duration>::new(),
        "no backoff on success"
    );
    assert_eq!(mock.hits().await, 1);
}

async fn a_server_fault_is_retried_and_the_recovered_record_says_so() {
    let mock = spawn(
        vec![(503, b"busy"), (503, b"busy"), (200, b"recovered")],
        &[],
    )
    .await;
    let sleeper = Arc::new(RecordingSleep::default());
    let f = fetcher(3, sleeper.clone());
    let got = f
        .get(&url(&mock, "/x"), Kind::Api, None)
        .await
        .expect("third attempt succeeds");

    assert_eq!(got.body, b"recovered");
    assert_eq!(
        recorded(&f).attempts,
        3,
        "the provenance row must show the retries"
    );
    assert_eq!(mock.hits().await, 3);
    assert_eq!(
        sleeper.delays(),
        vec![Duration::from_millis(500), Duration::from_millis(1000)],
        "exactly one wait between attempts, exponential, none before the first"
    );

    // Every attempt is logged, including the two that failed. A capture that
    // hit a throttle and recovered must show the 429s.
    let records = f.log().records();
    assert_eq!(records.len(), 3, "the failed attempts are part of the log");
    assert_eq!(
        records.iter().map(|r| r.status).collect::<Vec<_>>(),
        vec![503, 503, 200]
    );
    assert_eq!(
        records.iter().map(|r| r.seq).collect::<Vec<_>>(),
        vec![1, 2, 3],
        "seq is reserved at issue time, so the log stays in order"
    );
}

async fn exhausting_the_attempts_fails_and_logs_every_one() {
    let mock = spawn(vec![(503, b"a"), (503, b"b"), (503, b"c")], &[]).await;
    let sleeper = Arc::new(RecordingSleep::default());
    let f = fetcher(3, sleeper.clone());
    let err = f
        .get(&url(&mock, "/x"), Kind::Api, None)
        .await
        .expect_err("all three failed");

    match &err {
        ApiError::Status { attempts, .. } => assert_eq!(*attempts, 3),
        other => panic!("expected a status error, got {other:?}"),
    }
    assert_eq!(mock.hits().await, 3);
    assert_eq!(sleeper.delays().len(), 2, "no wait after the last attempt");
    assert_eq!(f.log().len(), 3);
}

async fn a_transport_failure_is_retried_and_reported_as_transport() {
    // Port 0 is not connectable, so every attempt is refused immediately:
    // on Windows a closed high port would instead wait ~2 s for its SYN
    // retry. The error under test is still a transport failure, not a status.
    let sleeper = Arc::new(RecordingSleep::default());
    let f = fetcher(2, sleeper.clone());
    let err = f
        .get("http://127.0.0.1:0/x", Kind::Api, None)
        .await
        .expect_err("nothing is listening");

    match &err {
        ApiError::Transport { attempts, .. } => {
            assert_eq!(*attempts, 2);
        }
        other => panic!("expected a transport error, got {other:?}"),
    }
    assert_eq!(sleeper.delays().len(), 1);
    let records = f.log().records();
    assert_eq!(records.len(), 2);
    assert!(
        records.iter().all(|r| r.status == 0),
        "no response means no status: {:?}",
        records.iter().map(|r| r.status).collect::<Vec<_>>()
    );
    assert!(err.url().unwrap().contains("127.0.0.1:0"));
}

/// The mock serves &'static [u8] from its own thread, so a generated body has
/// to outlive the test. Leaking is the honest way to say so in a test; a
/// Cow would borrow instead and not compile.
fn leak(v: &[u8]) -> &'static [u8] {
    Box::leak(v.to_vec().into_boxed_slice())
}

/// A body the mock will send, `n` bytes of it.
fn big_body(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 251) as u8).collect()
}

async fn a_body_over_the_ceiling_is_refused_rather_than_buffered() {
    // **The whole point of the ceiling.** Without one, a broken or hostile
    // origin that keeps sending fills RAM until the process dies. A timeout
    // does not help: a server streaming a gigabyte steadily for ten minutes
    // never trips one.
    let body = big_body(4096);
    let mock = spawn_expect(vec![(200, leak(&body))], 1, &[]).await;
    let f = fetcher_with(
        1,
        Arc::new(RecordingSleep::default()),
        body.len() as u64 - 1,
    );

    let u = url(&mock, "/big");
    let err = f
        .get(&u, Kind::Chunk, None)
        .await
        .expect_err("a body over the ceiling must not be buffered");
    assert!(
        matches!(
            err,
            ApiError::TooBig {
                seen: 4096,
                cap: 4095,
                ..
            }
        ),
        "the refusal must carry the bytes seen and the ceiling, got {err:?}"
    );
    assert_eq!(err.url(), Some(u.as_str()));
    assert_eq!(
        err.to_string(),
        format!(
            "{u}: the response body reached 4096 B, over the 4095 B ceiling \
             (--max-response-bytes); raise it with --max-response-bytes if this \
             origin is one you meant to trust"
        ),
        "the whole message, byte for byte, names the ceiling and how to raise it"
    );
    // **Not retried.** An origin that sent too much will send too much again.
    assert_eq!(
        mock.hits().await,
        1,
        "a `TooBig` is not retried, so one attempt is all it gets"
    );
}

async fn a_body_under_the_ceiling_is_untouched() {
    // The other half, or the ceiling would be a tool that fetches nothing.
    // Byte-for-byte equality, so this also pins that routing the buffered path
    // through `drain_capped` did not alter what a caller receives.
    let body = big_body(4096);
    let mock = spawn(vec![(200, leak(&body))], &[]).await;
    let f = fetcher_with(1, Arc::new(RecordingSleep::default()), body.len() as u64);

    let got = f
        .get(&url(&mock, "/ok"), Kind::Chunk, None)
        .await
        .expect("a body exactly at the ceiling is allowed");
    assert_eq!(got.body, body, "the bytes must be exactly what was served");
    assert_eq!(got.body.len() as u64, body.len() as u64);
}

async fn a_declared_length_over_the_ceiling_is_refused_without_reading_it() {
    // The cheap half of the two checks: an origin that *says* it is sending
    // 10 GiB is refused before a byte is transferred, rather than after this
    // tool has spent the time and the bandwidth receiving it.
    //
    // Driven with `Content-Length` set to more than the body actually sent —
    // which is what the raw-socket helper's `claim` is for, and is also the
    // shape of a lying origin.
    let body = big_body(64);
    let mock = spawn_answers(vec![Answer {
        status: 200,
        body: leak(&body),
        claim: Some(body.len() * 1000),
        omit_length: false,
    }]);
    let f = fetcher_with(1, Arc::new(RecordingSleep::default()), body.len() as u64);

    let err = f
        .get(&url(&mock, "/lying"), Kind::Chunk, None)
        .await
        .expect_err("a declared length over the ceiling must be refused");
    assert!(
        err.to_string().contains("ceiling"),
        "the message must name the ceiling: {err}"
    );
}

async fn a_declared_length_far_beyond_the_ceiling_is_a_typed_refusal_not_an_allocation() {
    // **O1.** The buffered path used the declared `Content-Length` as a
    // `Vec::with_capacity` size *before* `drain_capped` applied the ceiling.
    // A loopback origin could therefore make the process request 10 GiB (and
    // a declaration at or above `isize::MAX` panicked with a capacity
    // overflow) instead of returning the promised typed refusal.
    //
    // Both cases matter: the first is the review's 10 GiB header, the second
    // the declaration at or above `isize::MAX`. The reservation is now clamped,
    // so neither reaches the allocator as a size.
    let cases = [(isize::MAX as u64) + 1, 10 * 1024 * 1024 * 1024];
    for claim in cases {
        let Ok(claim) = usize::try_from(claim) else {
            continue;
        };
        let body = big_body(64);
        let mock = spawn_answers(vec![Answer {
            status: 200,
            body: leak(&body),
            claim: Some(claim),
            omit_length: false,
        }]);
        let f = fetcher_with(1, Arc::new(RecordingSleep::default()), body.len() as u64);

        let err = f
            .get(&url(&mock, "/huge"), Kind::Chunk, None)
            .await
            .expect_err("a declared length over the ceiling must be a typed refusal");
        let text = err.to_string();
        assert!(
            text.contains("ceiling"),
            "Content-Length {claim} must be refused by the ceiling, not the allocator: {text}"
        );
        assert_eq!(mock.hits().await, 1, "a Shape refusal is not retried");
    }
}

async fn a_body_over_the_ceiling_is_stopped_even_with_no_content_length() {
    // **The second check, on its own.** Found by mutation: with an accurate
    // `Content-Length` the pre-check always fires first, so disabling the running
    // total changed nothing — all 37 http tests passed. An origin that omits the
    // header is the only shape the pre-check cannot see, and without the running
    // total it is unbounded exactly as before this change.
    let body = big_body(4096);
    let mock = spawn_answers(vec![Answer {
        status: 200,
        body: leak(&body),
        claim: None,
        omit_length: true,
    }]);
    let f = fetcher_with(
        1,
        Arc::new(RecordingSleep::default()),
        body.len() as u64 - 1,
    );

    let err = f
        .get(&url(&mock, "/no-length"), Kind::Chunk, None)
        .await
        .expect_err("with no Content-Length the running total is the only defence");
    assert!(
        err.to_string().contains("ceiling"),
        "the message must name the ceiling: {err}"
    );
}

async fn a_failed_request_counts_the_body_it_threw_away() {
    // `bytes_in` must price every request, not only the successful ones: a
    // `429` carrying a few KB of XML envelope is transferred, and the requests
    // it would under-report are the retried ones — the expensive ones.
    //
    // The same body is now **kept** as well as counted (F5): the status alone
    // says the origin refused, and the envelope says why.
    let envelope = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error>\n  \
                         <Code>TooManyRequests</Code>\n  <Message>Slow down.</Message>\n\
                         </Error>\n";
    let mock = spawn(vec![(429, envelope)], &[]).await;
    let f = fetcher(1, Arc::new(RecordingSleep::default()));

    let err = f
        .get(&url(&mock, "/blob"), Kind::Chunk, None)
        .await
        .expect_err("429 is not a success");
    assert!(
        matches!(err, ApiError::Status { status: 429, .. }),
        "{err:?}"
    );

    let rows: Vec<_> = f.log().records();
    assert_eq!(rows.len(), 1, "the failure must still be recorded");
    assert_eq!(
        rows[0].bytes_in,
        envelope.len() as u64,
        "bytes_in must count the body that arrived, not report the failure as free"
    );
    assert_eq!(rows[0].status, 429);

    let kept = f.error_bodies().snapshot();
    assert_eq!(kept.len(), 1, "one row per failed response");
    assert_eq!(kept[0].seq, rows[0].seq, "the row joins the request log");
    assert_eq!(kept[0].body, envelope, "the body is kept byte-exact");
    assert_eq!(kept[0].bytes_received, envelope.len() as u64);
    assert_eq!(kept[0].retained_bytes(), envelope.len() as u64);
    assert!(!kept[0].truncated);
    assert_eq!(kept[0].status, 429);
    assert_eq!(
        kept[0].content_type.as_deref(),
        Some("application/octet-stream"),
        "the content type is what the origin sent"
    );
}

async fn a_body_over_the_run_budget_is_kept_in_part_and_marked_truncated() {
    // A throttled run can fail thousands of chunks; keeping every page would
    // make the evidence larger than the artifact. The row survives, the body
    // is cut, and `truncated` says which.
    let envelope = b"0123456789";
    let mock = spawn(vec![(404, envelope)], &[]).await;
    let f = fetcher_with_error_budget(1, Arc::new(RecordingSleep::default()), 4);

    f.get(&url(&mock, "/gone"), Kind::Chunk, None)
        .await
        .expect_err("404 is not a success");

    let kept = f.error_bodies().snapshot();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].body, b"0123", "the budget bounds retention");
    assert_eq!(
        kept[0].bytes_received, 10,
        "the count is still what the request cost"
    );
    assert!(kept[0].truncated, "the row must not claim it kept it all");
    assert_eq!(f.error_bodies().remaining(), 0);
}

async fn a_rejected_request_is_priced_at_every_attempt_it_cost() {
    // The shape the module doc promises: a run that was throttled and retried
    // paid for every response it received, and the summary's total has to say
    // so. Two `429`s and a `200` is a run that cost three bodies.
    let envelope = b"<Error><Code>TooManyRequests</Code></Error>";
    let payload = b"the blob, at last";
    let mock = spawn(
        vec![(429, envelope), (503, envelope), (200, leak(payload))],
        &[],
    )
    .await;
    let f = fetcher(3, Arc::new(RecordingSleep::default()));

    let got = f
        .get(&url(&mock, "/blob"), Kind::Chunk, None)
        .await
        .expect("the third attempt succeeds");

    assert_eq!(got.body, payload, "the successful body is the third one");
    assert_eq!(mock.hits().await, 3, "it retried twice");

    // Every attempt is logged — a run that recovered from a throttle must
    // show the 429s, or `attempts` is a claim nobody can check.
    let rows: Vec<_> = f.log().records();
    assert_eq!(rows.len(), 3, "all three attempts are recorded");
    let failed: u64 = rows[..2].iter().map(|r| r.bytes_in).sum();
    assert_eq!(
        failed,
        envelope.len() as u64 * 2,
        "both throttled responses must be priced, not reported as free"
    );
    assert_eq!(rows[2].bytes_in, payload.len() as u64);
    assert_eq!(
        f.log().bytes_in(),
        envelope.len() as u64 * 2 + payload.len() as u64,
        "the run's total is every body it received"
    );
}

async fn a_declared_oversized_error_body_is_not_read_at_all() {
    // A `503` that *says* it is sending 10 MiB is refused on the header, so
    // the failure costs the status line and nothing else. Before this, the
    // error body was drained with no ceiling at all, so a hostile origin could
    // hold the request open until the timeout — once per retry.
    let body = big_body(4096);
    let mock = spawn_answers(vec![Answer {
        status: 503,
        body: leak(&body),
        claim: Some(10 * 1024 * 1024),
        omit_length: false,
    }]);
    let f = fetcher_with(1, Arc::new(RecordingSleep::default()), 1024);

    let err = f
        .get(&url(&mock, "/busy"), Kind::Chunk, None)
        .await
        .expect_err("503 is not a success");
    assert!(
        matches!(err, ApiError::Status { status: 503, .. }),
        "the status is the failure, not the body: {err:?}"
    );

    let rows: Vec<_> = f.log().records();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].bytes_in, 0,
        "a declared length over the ceiling is refused before a byte is read"
    );
}

/// A `2xx` body that fails after N bytes is priced at **N**, not zero.
///
/// The 404 twin below has pinned this for an error body since F5; the
/// success branch had the same hole. `drain_capped` knew the running total
/// when the origin hung up, and `Fetcher::attempt` discarded it and recorded
/// `0`, so a retried 200 reported the first attempt as free in a log whose
/// contract is "every body received".
async fn a_truncated_success_body_is_priced_at_what_arrived() {
    let sent = b"\x28\xb5\x2f\xfdpartial frame that stops";
    let full = b"\x28\xb5\x2f\xfdthe whole frame on the retry";
    let mock = spawn_answers(vec![
        Answer {
            status: 200,
            body: sent,
            // Promise more than is sent, then hang up: a mid-body close.
            claim: Some(sent.len() * 10),
            omit_length: false,
        },
        Answer {
            status: 200,
            body: full,
            claim: None,
            omit_length: false,
        },
    ]);
    let f = fetcher(3, Arc::new(RecordingSleep::default()));

    let got = f
        .get(&url(&mock, "/blob"), Kind::Chunk, None)
        .await
        .expect("a read failure is retried, and the retry succeeds");
    assert_eq!(got.body, full, "the second attempt's body is returned");

    let rows = f.log().records();
    assert_eq!(rows.len(), 2, "the failed attempt is part of the log");
    assert_eq!(rows[0].status, 200);
    assert_eq!(
        rows[0].bytes_in,
        sent.len() as u64,
        "the bytes that arrived before the close are the attempt's cost"
    );
    assert_eq!(rows[1].bytes_in, full.len() as u64);
}

async fn a_truncated_error_body_keeps_its_status_and_is_not_retried() {
    // The regression the reverted `f9352f7` patch introduced: routing the
    // error body through `drain_capped` turned a mid-read failure into a
    // `Transport`, which the retry policy then retried. A `404` with a
    // truncated body would be fetched again, three times, for the same answer.
    let sent = b"<?xml version=\"1.0\"?><Error><Code>NoSuchKey</Code></Error>";
    let mock = spawn_answers(vec![Answer {
        status: 404,
        body: sent,
        // Promise more than is sent, then hang up: a truncated body.
        claim: Some(sent.len() * 10),
        omit_length: false,
    }]);
    let f = fetcher(3, Arc::new(RecordingSleep::default()));

    let err = f
        .get(&url(&mock, "/gone"), Kind::Chunk, None)
        .await
        .expect_err("404 is not a success");
    assert!(
        matches!(err, ApiError::Status { status: 404, .. }),
        "a truncated error body must not replace the status: {err:?}"
    );
    assert_eq!(
        mock.hits().await,
        1,
        "a 404 is not retryable, and a broken body does not make it one"
    );

    let rows: Vec<_> = f.log().records();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].bytes_in,
        sent.len() as u64,
        "the bytes that did arrive are still priced"
    );
}

async fn an_oversized_error_body_is_counted_only_as_far_as_it_arrived() {
    // The second check, for an error body that omits `Content-Length`: the
    // running total has to stop it too, or the ceiling has a hole exactly
    // where a hostile origin would aim.
    //
    // The body is far larger than a socket read, so "stopped early" is
    // observable: `bytes_in` is over the ceiling but nowhere near the body.
    let body = big_body(1024 * 1024);
    let cap = 64 * 1024;
    let mock = spawn_answers(vec![Answer {
        status: 503,
        body: leak(&body),
        claim: None,
        omit_length: true,
    }]);
    let f = fetcher_with(1, Arc::new(RecordingSleep::default()), cap);

    let err = f
        .get(&url(&mock, "/endless"), Kind::Chunk, None)
        .await
        .expect_err("503 is not a success");
    assert!(
        matches!(err, ApiError::Status { status: 503, .. }),
        "the ceiling must not turn the status into a `Shape`: {err:?}"
    );

    let rows: Vec<_> = f.log().records();
    assert_eq!(rows.len(), 1);
    assert!(
        rows[0].bytes_in > cap,
        "the count must include the chunk that crossed the ceiling: {}",
        rows[0].bytes_in
    );
    assert!(
        rows[0].bytes_in < body.len() as u64,
        "reading must stop at the ceiling, not drain a megabyte: {}",
        rows[0].bytes_in
    );
}

async fn a_write_failure_is_not_retried_as_if_it_were_the_network() {
    // A disk that will not take the bytes must stop the run, not spend the
    // retry budget rediscovering that a full disk stays full. Reported as a
    // `Transport` it would be retried, because a transport failure is
    // retryable by policy.
    //
    // **Tested at the classifier rather than through a real full disk.** A
    // portable way to make one is not available, and the decision is a
    // two-line branch: what matters is that the two causes land on different
    // variants, and that the policy then treats them differently.
    let read = body_failure("http://x/blob", 2, true, "connection reset");
    assert!(
        matches!(read, ApiError::Transport { .. }),
        "a read failure is the network's fault and must be retryable, got {read:?}"
    );

    let write = body_failure("http://x/blob", 2, false, "no space left on device");
    assert!(
        matches!(write, ApiError::Shape { .. }),
        "a write failure is the disk's fault and must not be retried, got {write:?}"
    );

    // The two halves of the claim: the policy keys off the variant, and the
    // variants differ. (A `Transport` retries; a `Shape` does not — see
    // `run`.)
    let retryable = |e: &ApiError| match e {
        ApiError::Transport { .. } => true,
        ApiError::Shape { .. } | ApiError::TooBig { .. } | ApiError::Retcode { .. } => false,
        ApiError::Status { .. } => true,
    };
    assert!(retryable(&read));
    assert!(!retryable(&write));
    assert!(
        write.to_string().contains("no space left on device"),
        "the local cause must survive into the message a reader sees: {write}"
    );
}

async fn a_range_request_sends_the_literal_header_and_records_it() {
    let mock = spawn(
        vec![(206, b"0123456789")],
        &[("content-range", "bytes 0-9/100")],
    )
    .await;
    let sleeper = Arc::new(RecordingSleep::default());
    let f = fetcher(1, sleeper.clone());
    let got = f
        .get(&url(&mock, "/m"), Kind::Manifest, Some("bytes=0-9"))
        .await
        .expect("206");

    assert_eq!(got.body, b"0123456789");
    assert_eq!(recorded(&f).status, 206, "a partial response is a success");
    assert_eq!(recorded(&f).range.as_deref(), Some("bytes=0-9"));
    assert_eq!(recorded(&f).req_headers["range"], "bytes=0-9");
    assert_eq!(recorded(&f).resp_headers["content-range"], "bytes 0-9/100");
    assert_eq!(recorded(&f).bytes_in, 10);

    let seen = mock.requests().await;
    assert_eq!(
        seen[0].headers.get("range").map(|v| v.to_str().unwrap()),
        Some("bytes=0-9"),
        "the header never reached the server: {seen:?}"
    );
}

async fn a_response_without_a_range_sends_no_range_header() {
    let mock = spawn(vec![(200, b"whole")], &[]).await;
    let f = fetcher(1, Arc::new(RecordingSleep::default()));
    f.get(&url(&mock, "/m"), Kind::Manifest, None)
        .await
        .unwrap();
    let got = recorded(&f);
    assert_eq!(got.range, None);
    assert!(!got.req_headers.contains_key("range"));
    assert!(
        !mock.requests().await[0].headers.contains_key("range"),
        "an absent --range must not be sent as an empty header"
    );
}

async fn response_headers_are_lowercased_and_kept_verbatim() {
    let mock = spawn(vec![(200, b"x")], &[]).await;
    let f = fetcher(1, Arc::new(RecordingSleep::default()));
    f.get(&url(&mock, "/x"), Kind::Api, None).await.unwrap();
    let got = recorded(&f);
    assert!(
        got.resp_headers
            .keys()
            .all(|k| k.chars().all(|c| !c.is_ascii_uppercase()))
    );
    // Incidental transport headers, when present, are not the product's; only
    // the headers it actually reads are pinned here.
    assert_eq!(got.resp_headers["etag"], "\"abc\"", "quotes are kept");
    assert_eq!(
        got.resp_headers["content-type"], "application/octet-stream",
        "the canned body's type is recorded verbatim"
    );
}

async fn repeated_response_headers_are_joined_in_the_recorded_evidence() {
    let mock = spawn(
        vec![(200, b"x")],
        &[
            ("set-cookie", "a=1; Path=/"),
            ("set-cookie", "b=2; HttpOnly"),
        ],
    )
    .await;
    let f = fetcher(1, Arc::new(RecordingSleep::default()));
    f.get(&url(&mock, "/x"), Kind::Api, None).await.unwrap();
    let got = recorded(&f);
    assert_eq!(
        got.resp_headers["set-cookie"].as_str(),
        "a=1; Path=/\nb=2; HttpOnly",
        "every Set-Cookie value reaches api/requests.ndjson"
    );
}

/// A response that is not a wrapper fails, and is **not** retried: a `200` that
/// is an HTML error page is a wrong answer, and asking again makes it a
/// slower wrong answer.
async fn a_body_that_is_not_a_wrapper_is_an_error_not_a_silent_pass() {
    let mock = spawn(vec![(200, b"<html>404</html>")], &[]).await;
    let f = fetcher(1, Arc::new(RecordingSleep::default()));
    let err = f.get_json(&url(&mock, "/g"), Kind::Api).await.unwrap_err();
    assert!(err.to_string().contains("retcode"), "{err}");
    assert_eq!(mock.hits().await, 1);
}

/// A `200` whose wrapper reports a failure is refused with the code and the
/// wrapper's own message, whole and byte for byte.
async fn a_nonzero_retcode_is_refused_with_its_code_and_message() {
    let mock = spawn(
        vec![(
            200,
            br#"{"retcode":-202,"message":"not found","data":null}"#.as_slice(),
        )],
        &[],
    )
    .await;
    let f = fetcher(1, Arc::new(RecordingSleep::default()));
    let u = url(&mock, "/g");
    let err = f.get_json(&u, Kind::Api).await.unwrap_err();
    assert!(
        matches!(err, ApiError::Retcode { retcode: -202, .. }),
        "the refusal must carry the reported retcode, got {err:?}"
    );
    assert_eq!(err.url(), Some(u.as_str()));
    assert_eq!(
        err.to_string(),
        format!("{u}: retcode -202 (not found)"),
        "the whole message, byte for byte"
    );
    assert_eq!(mock.hits().await, 1);
}

/// A `302` the client follows is recorded as a redirect to the landing URL:
/// `final_url` says where it ended and `redirected` says it moved. Every
/// other recording assertion in this suite is the `false` half; this is the
/// loopback case that exercises the `true` half through the real client.
async fn a_followed_redirect_is_recorded_with_its_final_url() {
    use girpr_loopback_mock::{Reply, ScriptedServer};
    let server = ScriptedServer::start(vec![
        Reply::new(302, b"").header("location", "/target"),
        Reply::new(200, b"landed"),
    ]);
    let f = fetcher(1, Arc::new(RecordingSleep::default()));
    let got = f
        .get(&format!("{}/start", server.uri()), Kind::Chunk, None)
        .await
        .expect("the redirect is followed to the 200");
    assert_eq!(got.body, b"landed");
    let row = recorded(&f);
    assert!(row.redirected, "a followed 302 must record redirected=true");
    assert!(
        row.final_url.ends_with("/target"),
        "final_url names the landing URL: {}",
        row.final_url
    );
    assert_eq!(row.status, 200);
    assert_eq!(server.hits(), 2, "one request to /start and one to /target");
}

/// An `observe` whose body fails mid-read records an **empty** body priced
/// at the bytes that arrived. Deliberate (see `Fetcher::observe`): the
/// status and content-type are the observation; a partial body would be
/// recorded as if it were whole. This pins both halves — the artifact
/// contains no body bytes, and the log does not price the attempt at zero
/// or at the promised length.
async fn an_observed_body_that_fails_mid_read_is_empty_but_priced() {
    let sent = b"partial observation body";
    let mock = spawn_answers(vec![Answer {
        status: 200,
        body: sent,
        // Promise more than is sent, then hang up: a mid-body close.
        claim: Some(sent.len() * 10),
        omit_length: false,
    }]);
    let f = fetcher(1, Arc::new(RecordingSleep::default()));
    let obs = f
        .observe(&url(&mock, "/probe"), Kind::Probe)
        .await
        .expect("a read failure is an empty observation, not an error");
    assert_eq!(obs.status, 200);
    assert!(
        obs.body.is_empty(),
        "no partial body is recorded as the observation: {:?}",
        String::from_utf8_lossy(&obs.body)
    );
    let row = recorded(&f);
    assert_eq!(
        row.bytes_in,
        sent.len() as u64,
        "the bytes that arrived are still priced"
    );
}

/// A string-spelled `retcode` is not an API wrapper (see `get_json`): it is
/// refused by the same check that refuses a missing one, for `"0"` and for
/// a failure code alike. The integer spelling is the only acceptance.
async fn a_string_retcode_is_refused_as_not_a_wrapper() {
    let mock = spawn(
        vec![
            (
                200,
                br#"{"retcode":"0","message":"OK","data":{}}"#.as_slice(),
            ),
            (
                200,
                br#"{"retcode":"-202","message":"not found","data":null}"#.as_slice(),
            ),
        ],
        &[],
    )
    .await;
    let f = fetcher(1, Arc::new(RecordingSleep::default()));
    for _ in 0..2 {
        let err = f.get_json(&url(&mock, "/g"), Kind::Api).await.unwrap_err();
        assert!(
            err.to_string().contains("no `retcode`"),
            "a string retcode is not a wrapper retcode: {err}"
        );
    }
    assert_eq!(mock.hits().await, 2, "neither string spelling was accepted");
}

async fn the_log_is_written_to_disk_as_ndjson() {
    let dir = girpr_tempdir::TempDir::new("gircap-http", "written_to_disk_as_ndjson");
    let path = dir.join("api").join("requests.ndjson");

    let mock = spawn(vec![(200, b"body")], &[]).await;
    let f = fetcher(1, Arc::new(RecordingSleep::default()));
    f.get(&url(&mock, "/x"), Kind::Api, None).await.unwrap();
    let n = f.log().write_ndjson(&path).unwrap();

    assert_eq!(n, 1);
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.lines().count(), 1);
    let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(v["kind"], "api");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Redirect detection compares normalised URLs: host/scheme case and a
/// default port are spelling, a path-case change is a different resource.
/// The old whole-string case-insensitive compare conflated the two.
fn redirect_detection_compares_normalised_urls() {
    use crate::fetcher::was_redirected;
    // Same URL, however spelled.
    assert!(!was_redirected(
        "http://example.com/x",
        "http://example.com/x"
    ));
    assert!(!was_redirected(
        "http://EXAMPLE.com/x",
        "http://example.com/x"
    ));
    assert!(!was_redirected(
        "HTTP://example.com/x",
        "http://example.com/x"
    ));
    assert!(!was_redirected(
        "http://example.com:80/x",
        "http://example.com/x"
    ));
    // A different destination, including one that differs only by case in
    // the path or query — those are case-sensitive and must count.
    assert!(was_redirected(
        "http://example.com/X",
        "http://example.com/x"
    ));
    assert!(was_redirected(
        "http://example.com/x?A=1",
        "http://example.com/x?a=1"
    ));
    assert!(was_redirected(
        "http://example.com/x",
        "http://example.com/y"
    ));
    assert!(was_redirected(
        "http://example.com/x",
        "https://example.com/x"
    ));
    // Unparseable stand-ins (an in-memory transport) compare exactly.
    assert!(!was_redirected("/x", "/x"));
    assert!(was_redirected("/x", "/X"));
}

fn kinds_are_wire_spelled() {
    assert_eq!(Kind::Api.as_str(), "api");
    assert_eq!(Kind::Manifest.to_string(), "manifest");
    assert_eq!(Kind::Chunk.to_string(), "chunk");
    assert_eq!(Kind::Probe.to_string(), "probe");
    assert_eq!(serde_json::to_string(&Kind::Probe).unwrap(), "\"probe\"");
}

#[test]
fn record_and_log_cases() {
    // Each original case runs under its own label so a failure still names
    // the premise it checked; one process replaces 22 spawns.
    check_sync_case(
        "the_record_claims_exactly_the_headers_the_client_is_configured_with",
        the_record_claims_exactly_the_headers_the_client_is_configured_with,
    );
    check_sync_case(
        "the_record_does_not_claim_a_compression_it_cannot_decode",
        the_record_does_not_claim_a_compression_it_cannot_decode,
    );
    check_sync_case(
        "a_range_is_recorded_and_is_not_part_of_the_shared_set",
        a_range_is_recorded_and_is_not_part_of_the_shared_set,
    );
    check_sync_case(
        "a_repeated_header_is_one_key_with_values_joined_by_newline",
        a_repeated_header_is_one_key_with_values_joined_by_newline,
    );
    check_sync_case(
        "a_single_header_value_is_unchanged",
        a_single_header_value_is_unchanged,
    );
    check_sync_case(
        "a_non_utf8_header_value_is_still_recorded_as_hex",
        a_non_utf8_header_value_is_still_recorded_as_hex,
    );
    check_sync_case(
        "content_type_from_non_utf8_bytes_is_hex_encoded_in_the_joined_value",
        content_type_from_non_utf8_bytes_is_hex_encoded_in_the_joined_value,
    );
    check_sync_case(
        "the_backoff_is_exponential_from_the_second_attempt_and_capped",
        the_backoff_is_exponential_from_the_second_attempt_and_capped,
    );
    check_sync_case(
        "at_least_one_attempt_is_always_made",
        at_least_one_attempt_is_always_made,
    );
    check_sync_case(
        "only_overload_and_server_faults_are_retryable",
        only_overload_and_server_faults_are_retryable,
    );
    check_sync_case(
        "sequence_numbers_are_reserved_at_issue_time_and_stay_unique",
        sequence_numbers_are_reserved_at_issue_time_and_stay_unique,
    );
    check_sync_case(
        "stored_as_is_filled_in_by_sequence_number",
        stored_as_is_filled_in_by_sequence_number,
    );
    check_sync_case(
        "stored_as_finds_its_row_among_rows_that_landed_out_of_order",
        stored_as_finds_its_row_among_rows_that_landed_out_of_order,
    );
    check_sync_case(
        "the_log_renders_as_ndjson_with_every_field_present",
        the_log_renders_as_ndjson_with_every_field_present,
    );
    check_sync_case(
        "a_repeated_header_round_trips_as_one_string_with_the_newline_delimiter",
        a_repeated_header_round_trips_as_one_string_with_the_newline_delimiter,
    );
    check_sync_case(
        "a_write_that_fails_mid_stream_is_an_error_not_a_short_log",
        a_write_that_fails_mid_stream_is_an_error_not_a_short_log,
    );
    check_sync_case(
        "the_write_happens_with_the_log_lock_released",
        the_write_happens_with_the_log_lock_released,
    );
    check_sync_case(
        "an_empty_log_is_an_empty_file",
        an_empty_log_is_an_empty_file,
    );
    check_sync_case(
        "the_streaming_writer_orders_by_seq_and_drops_nothing",
        the_streaming_writer_orders_by_seq_and_drops_nothing,
    );
    check_sync_case(
        "the_buffered_file_write_equals_the_string",
        the_buffered_file_write_equals_the_string,
    );
    check_sync_case(
        "a_poisoned_request_log_still_takes_records",
        a_poisoned_request_log_still_takes_records,
    );
    check_sync_case("kinds_are_wire_spelled", kinds_are_wire_spelled);
    check_sync_case(
        "redirect_detection_compares_normalised_urls",
        redirect_detection_compares_normalised_urls,
    );
}

/// The inline stamp must render exactly the JSON string the owned `String`
/// field rendered, and `now()` must keep the pinned 24-byte spelling.
#[test]
fn request_stamp_keeps_the_owned_string_spelling() {
    let stamp: RequestStamp = "2026-10-14T10:15:02.117Z".into();
    assert_eq!(stamp.as_str(), "2026-10-14T10:15:02.117Z");
    assert_eq!(
        serde_json::to_string(&stamp).expect("the stamp renders"),
        "\"2026-10-14T10:15:02.117Z\""
    );
    assert_eq!(format!("{stamp:?}"), "\"2026-10-14T10:15:02.117Z\"");

    let now = RequestStamp::now();
    assert_eq!(now.as_str().len(), 24, "{}", now.as_str());
    assert_eq!(now.as_str().as_bytes()[19], b'.');
    assert!(now.as_str().ends_with('Z'));
    assert!(now.as_str().bytes().all(|b| b.is_ascii()));
}

fn check_sync_case(label: &str, case: fn()) {
    println!("case: {label}");
    case();
}

#[tokio::test]
async fn fetch_and_body_cases() {
    // Each original case runs under its own label so a failure still names
    // the premise it checked; one process replaces 27 spawns.
    check_async_case(
        "content_type_is_the_joined_value_when_the_origin_repeats_it",
        content_type_is_the_joined_value_when_the_origin_repeats_it(),
    )
    .await;
    check_async_case(
        "zero_sleep_returns_immediately_even_for_a_long_delay",
        zero_sleep_returns_immediately_even_for_a_long_delay(),
    )
    .await;
    check_async_case(
        "a_panicking_request_task_keeps_its_index_and_cause",
        a_panicking_request_task_keeps_its_index_and_cause(),
    )
    .await;
    check_async_case(
        "waiting_for_a_retry_yields_the_runtime_rather_than_blocking_it",
        waiting_for_a_retry_yields_the_runtime_rather_than_blocking_it(),
    )
    .await;
    check_async_case(
        "a_first_attempt_success_records_attempts_one_and_no_waiting",
        a_first_attempt_success_records_attempts_one_and_no_waiting(),
    )
    .await;
    check_async_case(
        "a_server_fault_is_retried_and_the_recovered_record_says_so",
        a_server_fault_is_retried_and_the_recovered_record_says_so(),
    )
    .await;
    check_async_case(
        "exhausting_the_attempts_fails_and_logs_every_one",
        exhausting_the_attempts_fails_and_logs_every_one(),
    )
    .await;
    check_async_case(
        "a_transport_failure_is_retried_and_reported_as_transport",
        a_transport_failure_is_retried_and_reported_as_transport(),
    )
    .await;
    check_async_case(
        "a_body_over_the_ceiling_is_refused_rather_than_buffered",
        a_body_over_the_ceiling_is_refused_rather_than_buffered(),
    )
    .await;
    check_async_case(
        "a_body_under_the_ceiling_is_untouched",
        a_body_under_the_ceiling_is_untouched(),
    )
    .await;
    check_async_case(
        "a_declared_length_over_the_ceiling_is_refused_without_reading_it",
        a_declared_length_over_the_ceiling_is_refused_without_reading_it(),
    )
    .await;
    check_async_case(
        "a_declared_length_far_beyond_the_ceiling_is_a_typed_refusal_not_an_allocation",
        a_declared_length_far_beyond_the_ceiling_is_a_typed_refusal_not_an_allocation(),
    )
    .await;
    check_async_case(
        "a_body_over_the_ceiling_is_stopped_even_with_no_content_length",
        a_body_over_the_ceiling_is_stopped_even_with_no_content_length(),
    )
    .await;
    check_async_case(
        "a_failed_request_counts_the_body_it_threw_away",
        a_failed_request_counts_the_body_it_threw_away(),
    )
    .await;
    check_async_case(
        "a_body_over_the_run_budget_is_kept_in_part_and_marked_truncated",
        a_body_over_the_run_budget_is_kept_in_part_and_marked_truncated(),
    )
    .await;
    check_async_case(
        "a_rejected_request_is_priced_at_every_attempt_it_cost",
        a_rejected_request_is_priced_at_every_attempt_it_cost(),
    )
    .await;
    check_async_case(
        "a_declared_oversized_error_body_is_not_read_at_all",
        a_declared_oversized_error_body_is_not_read_at_all(),
    )
    .await;
    check_async_case(
        "a_truncated_success_body_is_priced_at_what_arrived",
        a_truncated_success_body_is_priced_at_what_arrived(),
    )
    .await;
    check_async_case(
        "a_truncated_error_body_keeps_its_status_and_is_not_retried",
        a_truncated_error_body_keeps_its_status_and_is_not_retried(),
    )
    .await;
    check_async_case(
        "an_oversized_error_body_is_counted_only_as_far_as_it_arrived",
        an_oversized_error_body_is_counted_only_as_far_as_it_arrived(),
    )
    .await;
    check_async_case(
        "a_write_failure_is_not_retried_as_if_it_were_the_network",
        a_write_failure_is_not_retried_as_if_it_were_the_network(),
    )
    .await;
    check_async_case(
        "a_range_request_sends_the_literal_header_and_records_it",
        a_range_request_sends_the_literal_header_and_records_it(),
    )
    .await;
    check_async_case(
        "a_response_without_a_range_sends_no_range_header",
        a_response_without_a_range_sends_no_range_header(),
    )
    .await;
    check_async_case(
        "response_headers_are_lowercased_and_kept_verbatim",
        response_headers_are_lowercased_and_kept_verbatim(),
    )
    .await;
    check_async_case(
        "repeated_response_headers_are_joined_in_the_recorded_evidence",
        repeated_response_headers_are_joined_in_the_recorded_evidence(),
    )
    .await;
    check_async_case(
        "a_body_that_is_not_a_wrapper_is_an_error_not_a_silent_pass",
        a_body_that_is_not_a_wrapper_is_an_error_not_a_silent_pass(),
    )
    .await;
    check_async_case(
        "a_nonzero_retcode_is_refused_with_its_code_and_message",
        a_nonzero_retcode_is_refused_with_its_code_and_message(),
    )
    .await;
    check_async_case(
        "a_followed_redirect_is_recorded_with_its_final_url",
        a_followed_redirect_is_recorded_with_its_final_url(),
    )
    .await;
    check_async_case(
        "an_observed_body_that_fails_mid_read_is_empty_but_priced",
        an_observed_body_that_fails_mid_read_is_empty_but_priced(),
    )
    .await;
    check_async_case(
        "a_string_retcode_is_refused_as_not_a_wrapper",
        a_string_retcode_is_refused_as_not_a_wrapper(),
    )
    .await;
    check_async_case(
        "the_log_is_written_to_disk_as_ndjson",
        the_log_is_written_to_disk_as_ndjson(),
    )
    .await;
}

async fn check_async_case(label: &str, case: impl std::future::Future<Output = ()>) {
    println!("case: {label}");
    case.await;
}
