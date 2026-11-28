use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use serde::{Serialize, Serializer};

use girpr_digest::encode_hex as hex_bytes;

// The one header list is re-exported at this crate's root by `fetcher`, so the
// request record and the client are built from exactly the same entries.
use crate::shared_req_headers;

/// What a request was for. Recorded so a reader can ask about one class of
/// request without pattern-matching a URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// One of the JSON endpoints.
    Api,
    /// A manifest archive blob.
    Manifest,
    /// A chunk blob.
    Chunk,
    /// A request made to *measure* the API rather than to consume data: a
    /// `getBuild?tag=` tag probe, or a negative probe for `api/error_shapes.json`.
    /// Costs no blob bytes, only JSON — or, for the negative blob probes, only a
    /// `404`.
    ///
    /// **Two paths share this kind, and they differ in retry behaviour.** The tag
    /// probe goes through [`super::Fetcher::get`] and so through [`super::RetryPolicy`]; the
    /// negative probes go through [`super::Fetcher::observe`], which sends once and
    /// records `attempts: 1` unconditionally. A reader of `api/requests.ndjson`
    /// therefore cannot tell them apart from the row alone, and the `kind` was
    /// deliberately not split to fix that — see the note on [`Kind`]'s wire
    /// spelling below.
    Probe,
}

impl Kind {
    /// The wire spelling.
    ///
    /// **This is a closed vocabulary and the schema doc says so**, which is why
    /// the two probe behaviours are answered with documentation rather than
    /// distinct kinds. Splitting `probe` into `tag_probe` and `shape_probe` would
    /// not be additive: it would *remove* the value `probe`, so any reader matching
    /// on it — which is the natural way to ask "what did the metadata cost?" —
    /// would silently start seeing nothing. Widening a closed vocabulary by
    /// subtraction is a breaking change to a recorded field, which is a larger
    /// decision than an ambiguous log row deserves.
    ///
    /// The distinction is recorded instead, on [`Kind::Probe`] and in the schema
    /// doc, and the behaviour it describes is pinned by
    /// `observe_records_a_server_error_once_and_never_retries`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Kind::Api => "api",
            Kind::Manifest => "manifest",
            Kind::Chunk => "chunk",
            Kind::Probe => "probe",
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The request log's RFC 3339 millisecond stamp, held in the record itself.
///
/// A full capture records ~113 k requests and every one needs a `ts`. The old
/// field was an owned `String` built by chrono's `to_rfc3339_opts`, which
/// allocated once per request. The stamp is the same fixed-width ASCII bytes
/// (`YYYY-MM-DDTHH:MM:SS.mmmZ`), so it now lives inline: `girpr-time` writes
/// the current instant straight into these bytes with no heap allocation and
/// serde still emits the identical JSON string. The buffer leaves room for
/// chrono's rare signed-year spelling even though `now()` never produces it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct RequestStamp {
    bytes: [u8; 32],
    len: u8,
}

impl RequestStamp {
    /// The current instant, spelled exactly as `girpr_time::rfc3339_millis_z_now`.
    pub fn now() -> Self {
        let mut bytes = [0u8; 32];
        let len = girpr_time::write_rfc3339_millis_z_now_bytes(&mut bytes);
        Self {
            bytes,
            len: len as u8,
        }
    }

    /// The stamp's bytes as the JSON string the log publishes.
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..self.len as usize]).expect("a stamp is ASCII")
    }
}

impl From<&str> for RequestStamp {
    /// Used by fixtures that pin a literal stamp byte for byte.
    fn from(s: &str) -> Self {
        let mut bytes = [0u8; 32];
        bytes[..s.len()].copy_from_slice(s.as_bytes());
        Self {
            bytes,
            len: s.len() as u8,
        }
    }
}

impl From<String> for RequestStamp {
    fn from(s: String) -> Self {
        Self::from(s.as_str())
    }
}

impl fmt::Debug for RequestStamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl Serialize for RequestStamp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// One row of `api/requests.ndjson`.
#[derive(Debug, Clone, Serialize)]
pub struct RequestRecord {
    /// Issue order, starting at 1. Assigned *before* the request goes out, so
    /// concurrent chunk downloads keep their issue order in the log rather than
    /// their completion order.
    pub seq: u64,
    /// RFC 3339, UTC, millisecond precision.
    pub ts: RequestStamp,
    /// What the request was for.
    pub kind: Kind,
    /// Always `GET`; recorded so a future method is a visible schema change.
    pub method: &'static str,
    /// The URL requested.
    pub url: String,
    /// The literal `Range` header sent, if any.
    pub range: Option<String>,
    /// The status received, or `0` when no response arrived.
    pub status: u16,
    /// Where the body actually came from.
    pub final_url: String,
    /// Whether the client followed a redirect to get there.
    pub redirected: bool,
    /// Wall time across **all** attempts, so a slow retry reads as slowness.
    pub elapsed_ms: u64,
    /// What was sent. Keys lowercased.
    ///
    /// Shared rather than owned per row: the ~113 k chunk requests all carry the
    /// same three base headers, and serde serializes through `Arc` unchanged, so
    /// this keeps the recorded JSON byte-identical while cloning one atomic
    /// count instead of three `String`s and a map per request.
    pub req_headers: Arc<BTreeMap<String, String>>,
    /// What came back. Keys lowercased; values exactly as received. A repeated
    /// name is one key whose values are joined by `\n`.
    pub resp_headers: BTreeMap<String, String>,
    /// Body length in bytes.
    pub bytes_in: u64,
    /// Where the body was stored, filled in by the writer once it has one.
    pub stored_as: Option<String>,
    /// Attempts made, including the first.
    pub attempts: u32,
}

impl RequestRecord {
    /// The headers every request carries, lowercased, for the record.
    ///
    /// Built once per `Fetcher` and cloned per record; see
    /// `Fetcher::base_req_headers`.
    ///
    /// **The record and the client must agree.** reqwest sends an
    /// `accept-encoding` only when its `gzip` feature is on, and it is not, so the
    /// wire carries `identity`. Naming `gzip` instead would be the worse of the
    /// two: adding the header *without* the feature is not a no-op — the CDN would
    /// answer with a gzip body and reqwest, unable to decompress it, would hand
    /// back the compressed bytes, and every manifest digest in the bundle would be
    /// a digest of compressed JSON. So the record states what the wire does, which
    /// is identity, and the client is configured from the same list.
    pub fn default_req_headers(user_agent: &str, range: Option<&str>) -> BTreeMap<String, String> {
        let mut h = shared_req_headers(user_agent);
        if let Some(r) = range {
            h.insert("range".to_string(), r.to_string());
        }
        h
    }

    /// The fetcher's shared headers, plus this request's `Range` when it sent one.
    ///
    /// The only per-request part of [`RequestRecord::default_req_headers`] is
    /// `Range`, so that is the only case that builds a fresh map; the common
    /// case just bumps the `Arc` count.
    pub fn req_headers(
        base: &Arc<BTreeMap<String, String>>,
        range: Option<&str>,
    ) -> Arc<BTreeMap<String, String>> {
        match range {
            None => Arc::clone(base),
            Some(r) => {
                let mut h = (**base).clone();
                h.insert("range".to_string(), r.to_string());
                Arc::new(h)
            }
        }
    }
}

/// The `Accept` the tool sends, and the value it records.
pub const ACCEPT: &str = "*/*";

/// The `Accept-Encoding` the tool sends, and the value it records.
///
/// **`identity`, deliberately.** See `RequestRecord::default_req_headers` for
/// why claiming `gzip` was wrong and why adopting it would be worse: reqwest's
/// `gzip` feature is off, so naming it on the wire would buy compressed bodies
/// this client cannot decompress.
pub const ACCEPT_ENCODING: &str = "identity";

/// Lowercase every header key, keeping the value exactly as received.
///
/// Sorted, because a `BTreeMap` makes two captures of the same request diff
/// cleanly — and an `ETag` is *not* a string this tool parses, so nothing is
/// lost to the normalisation.
///
/// **The keys are already lowercase.** `http::HeaderName` validates and normalises
/// to lowercase on construction and guarantees `as_str()` returns that form, so
/// normalising again would allocate a `String` per header name and discard the
/// distinction it was protecting. The output is unchanged; only the copy is gone.
///
/// A name with several values (repeated `Set-Cookie`, `Link`, `Warning`,
/// `Cache-Control`) becomes **one** key whose value is every value joined by
/// `\n`. A header value cannot contain a raw newline, so the delimiter is
/// unambiguous and does not collide with the commas a single `Set-Cookie` may
/// carry. The order is the order `HeaderMap` yields, which for repeated values
/// is insertion order. A single value is byte-identical to before.
pub fn header_map(h: &reqwest::header::HeaderMap) -> BTreeMap<String, String> {
    // Iterate by key, not by value: `HeaderMap::iter()` yields one entry per
    // value, so collecting it into a map would overwrite every value but the
    // last. `get_all` yields every value for a name.
    h.keys()
        .map(|k| {
            // Build the joined value directly. `collect::<Vec<_>>().join("\n")`
            // allocated one `String` per value plus the joined one; a `push_str`
            // loop allocates only the result. The `first` flag — not
            // `values.is_empty()` — decides the separator, so an empty first
            // value still yields the leading `\n` that `join` would.
            let mut values = String::new();
            let mut first = true;
            for v in h.get_all(k) {
                if !first {
                    values.push('\n');
                }
                first = false;
                match v.to_str() {
                    Ok(s) => values.push_str(s),
                    // A header with non-UTF-8 bytes is recorded as its hex, not
                    // dropped: losing it would make the record incomplete in a
                    // way nobody could see.
                    Err(_) => values.push_str(&hex_bytes(v.as_bytes())),
                }
            }
            (k.as_str().to_string(), values)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

    /// An empty first value must still contribute its separator. The old
    /// `collect::<Vec<_>>().join("\n")` did; a `push_str` loop keyed on
    /// `values.is_empty()` would silently drop the leading `\n`.
    #[test]
    fn an_empty_first_value_still_gets_its_newline_separator() {
        let name: HeaderName = "x-empty-first".parse().expect("header name");
        let mut h = HeaderMap::new();
        h.append(name.clone(), HeaderValue::from_static(""));
        h.append(name, HeaderValue::from_static("second"));

        let map = header_map(&h);
        assert_eq!(
            map.get("x-empty-first").map(String::as_str),
            Some("\nsecond"),
            "the join delimiter is byte-identical even for an empty first value"
        );
    }

    /// A header with two values is recorded under one key, both values joined
    /// by `\n` in insertion order — nothing is dropped.
    #[test]
    fn repeated_response_headers_keep_every_value_joined_by_newline() {
        let name: HeaderName = "x-multi".parse().expect("header name");
        let mut h = HeaderMap::new();
        h.append(name.clone(), HeaderValue::from_static("first"));
        h.append(name, HeaderValue::from_static("second"));

        let map = header_map(&h);
        assert_eq!(map.len(), 1, "one key, not one row per value");
        assert_eq!(
            map.get("x-multi").map(String::as_str),
            Some("first\nsecond"),
            "both values are kept, in order"
        );
    }
}
