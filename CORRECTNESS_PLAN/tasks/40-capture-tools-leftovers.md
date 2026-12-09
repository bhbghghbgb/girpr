# 40 — Capture gzip bound, fetcher edges, uncovered tool surfaces

- **Report:** T-10, lines 780–787; T-13, lines 804–811; T-02 (tools part),
  lines 699–713; T-14, lines 812–834. Guardrails: negatives, lines 1217–1224.
- **Goal:** capture's gzip path gets the same decompressed-size bound its
  zstd paths already enforce; fetcher redirect/failure recording matches
  what artifacts contain; tool-tree timing flakes lose their wall-clock
  verdicts; and the uncovered surfaces either gain tests or stop passing
  silently when unchecked.

## Validate first

Re-read `tools/capture/src/emit/index.rs` + `hash/src/lib.rs` gzip paths vs
the bounded zstd paths (the in-repo model, incl. `--max-decompressed-bytes`
plumbing); `fetcher.rs`/`transport.rs` redirect recording; the T-02 tool
sites (`leaves/heartbeat.rs` 30 ms tick, `cache/open.rs` poll budget,
raw-socket 5 s deadlines dying as broken-pipe `unwrap()`,
`tools/capture/http` in-memory timer bounds); and T-14's list
(`start_routed`, `test-http` signal-first `Drop`, python tools +
`case_coverage` pass-without-python, `manual-tests` ignored/hardcoded,
`io-profile` crates, benches, host-skip visibility). For T-14, "gain a test"
is preferred only where a test is cheap and stable; otherwise the outcome
is making the non-coverage loud (gate fails without python, manual-tests
asserts its binary path, etc.) — decide per surface, don't blanket-add
tests.

## Plan (commits, one per sub-item)

1. **Gzip bound (T-10):** stream `GzDecoder` through the same capped reader
   the zstd paths use (cap from `--max-decompressed-bytes`); `gunzip()`
   gets the bound or is removed/confined to tests with a cap. Test: hostile
   `.gz` expanding past cap → clean refusal (no unbounded memory/CPU burn),
   legitimate gzip unchanged. No oversized-gzip test exists — add it.
2. **Fetcher edges (T-13):** redirect recorded on host-case-only changes
   (compare normalised URLs); one loopback-302 recording test; mid-body
   failure accounting matches the comment's intent or is corrected to what
   the artifact contains (bytes_in vs stored body) — pin whichever is
   chosen; `get_json` retcode tolerance aligned with girpr's `IntOrStr` or
   pinned as deliberate strictness with a test.
3. **Tools timing (T-02 tools):** heartbeat test uses an injected/shortened
   tick or a generous bound derived from its constants; raw-socket servers
   report deadline expiry as a clean timeout error, not broken-pipe panic;
   cache poll budget and http timer bounds: convert wall-clock assertions
   to event/state assertions where the harness allows (task 36's rule).
4. **Uncovered surfaces (T-14):** leaf tests for `start_routed` miss/
   duplicate behaviour and `test-http` signal-first `Drop`; `case_coverage`
   gate fails (not passes) when no python is available *if* CI always has
   one — check how the gate is invoked first, else document the skip in
   test output visibly; manual-tests absolutise `$CARGO_TARGET_DIR` or
   assert loudly; io-profile/benches: either wire into a documented manual
   gate or label them explicitly as not-gated in their README/manifests;
   host-dependent skip visibility under plain `cargo test` only if cheap
   (nextest overrides already cover the supported runner).

## Validation

- `cargo nextest run --manifest-path tools/capture/Cargo.toml`,
  `tools/sync` affected suites, loopback-mock/test-http leaf suites;
  repeated runs for the de-flaked timing tests; clippy per crate.

## Out of scope

- Capture bundle/cache keys and growth (task 38), girpr-side timing tests
  (task 36), new product features for capture.
