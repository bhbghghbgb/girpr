# 33 — Async-join panic payloads and leaf hazards

- **Report:** S-07, lines 598–609. Guardrails: negatives, lines 1172–1177.
- **Goal:** a panicked check/scan task surfaces its real panic payload in
  the fatal error (like the repair arm already does), and the async-join
  leaf cannot be panicked or corrupted by a misbehaving future constructor
  or a wrong returned index.

## Validate first

Re-read `crates/async-join/src/lib.rs` (`join_failure`, future construction
outside `catch_unwind`, slot restoration trusting returned index,
non-string payload collapse) and the three call arms (`jobs.rs` repair —
the correct model; check and scan arms formatting `{e}`). Confirm which
leaf hazards are reachable from in-tree callers vs latent-for-future-
callers; latent-but-cheap-to-guard still gets fixed here, latent-and-
expensive gets pinned with a debug assertion/documented contract.

## Plan (commits)

1. **Payloads at call sites:** check (`phases/check.rs`) and scan
   (`scan.rs`) arms use `join_failure` like the repair arm; fatal error
   text includes the recovered payload. Exit classes unchanged (negative
   lines 1168–1171: payload path = fatal 3, not damage 4).
2. **Leaf construction (S-07):** move future construction `f(i)` inside the
   caught region (or document + debug-assert why it cannot be); a panic
   constructing the future becomes a normal `Failed` outcome with payload.
3. **Slot restoration:** validate the returned index (in-range, not
   double-filled) — mismatch becomes a `Failed` outcome for that slot,
   never overwrite/panic. Keep the happy-path contract (callers return the
   captured index) and input-order restoration.
4. **Payload kinds:** non-`&str`/`String` payloads (`panic_any`) surface a
   marker that a non-string payload existed (type name if available)
   instead of silently looking like the generic fallback.
5. **Tests:** leaf tests per hazard (panicking constructor, wrong/duplicate/
   out-of-range index, `panic_any` payload); girpr-level test that a
   panicking verifier's payload text appears in the fatal check error.

## Validation

- `cargo nextest run -p girpr-async-join` (exact package per manifest) and
  girpr jobs/check/scan suites; clippy.

## Out of scope

- Changing panic-is-failure counting semantics (negative, correct),
  R-10's silent fold catch-all (task 17 owns the jobs-arm half; coordinate
  so the two don't both edit the fold — 17 is earlier, so build on it).
