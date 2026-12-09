# 11 — Fetch/retry/request-url leaf hardening

- **Report:** N-17, lines 176–179; N-18, lines 180–187; N-19, lines 188–192;
  N-21, lines 212–218. Guardrails: negatives, lines 924–928, 936–940,
  957–959.
- **Goal:** the small leaf APIs underneath fetch cannot wrap counters,
  accept nonsense schedules, disagree on number parsing, or build malformed
  URLs from plausible inputs — defence in depth for callers beyond today's.

## Validate first

Re-read `app/fetch/src/budget.rs` (charge/drop accounting vs saturating
peak), `crates/retry/src/lib.rs` (`Schedule::exponential` validation,
`retry_after_delay` whole-second comparison), `crates/retry-driver`
(`None` delay = immediate retry), `crates/hyp-wire` (trimmed vs untrimmed
number parsing), `crates/request-url` (`push_pair` fragment search,
`build_query_url` double slash, `replace_query_value` literal keys), and
the digest plain-`+=` counters. Confirm product callers' current safety
margins so fixes can't break them (product constants are sane today —
negatives).

## Plan (commits, one per crate)

1. **Budget (N-17):** make charge/release symmetric under overflow —
   saturating add on charge to match the saturating peak (or checked
   arithmetic with the same semantics as the meter leaf). Keep hint-based
   accounting documented as hint-based at the API.
2. **Retry leaves (N-18):** validate `exponential` factor/jitter (reject or
   clamp NaN/negative — pick the crate's existing error idiom); make
   `retry_after_delay` honour sub-second maxima if the signature promises
   it; `retry-driver` must not spin hot on a `None`-delay custom schedule
   (treat `None` as "use default/local backoff" or enforce a floor — decide
   from the trait's contract docs and pin it).
3. **Number trim (N-19):** unify trimmed parsing between
   `deserialize_number_from_string` and `IntOrStr::as_u64/as_i64`, or
   document + pin the distinction at both sites if some caller depends on
   strictness. Check the `ManifestFile` size path specifically.
4. **Request-url (N-21):** `push_pair` decides `?` vs `&` by the pre-fragment
   part only; `build_query_url` doesn't double-slash; `replace_query_value`
   behaviour with encoded keys is documented/pinned. Plain counters in
   `crates/digest` stream: leave, or saturate — completeness only, don't
   churn hot paths for it.
5. **Tests:** leaf-level unit tests per change incl. NaN/negative schedule,
   overflow charge, `" 42 "` parsing, fragment-bearing base URL.

## Validation

- Affected leaf crates' suites via `cargo nextest run -p <crate>` for each
  touched crate, then `cargo nextest run -p girpr-fetch`; clippy per crate.

## Out of scope

- Changing product retry constants, status sets, or caller behaviour
  beyond what the leaf contract already promises.
