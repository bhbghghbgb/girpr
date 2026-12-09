# 01 — Bound the unauthenticated Brotli size header

- **Report:** N-01, lines 50–61. Guardrails: negatives, fetch/dispatch, lines 946–951.
- **Goal:** a tampered `decompressed_size` header in the dispatcher metadata
  unwrap path is rejected with a normal `DispatchError`, never an allocation
  abort/OOM, before any capacity is reserved from it.

## Validate first

Re-read `app/dispatch/src/metadata.rs` (unwrap path, master-key pin scope).
Confirm the header is still unauthenticated and still feeds
`Vec::with_capacity` + unbounded `read_to_end` before the size check.
Probe with hand-built fixtures: header claiming a huge size (e.g. near
`usize::MAX`) over a small payload, and a real brotli bomb ratio — observe
whether they error cleanly today. If already bounded, stop and report stale.

## Plan (commits)

1. **Bound before allocating.** Enforce a hard ceiling on
   `decompressed_size` *before* `with_capacity`, and stream the decompression
   with a byte cap at the ceiling so a bomb expanding past it errors instead
   of allocating. Pick the ceiling from what legitimate metadata can be
   (the pinned master blob and preset fields are small); justify the number
   in the commit message from the message shapes, not from the header.
   Keep the existing post-decompression length check as a consistency gate.
   Return the existing error type; do not panic on any header value
   (negative, zero, huge) — negative handling is already claimed correct,
   keep it.
2. **Tests.** Extend the existing happy-path tests: oversized claimed size
   with tiny payload → error, no huge allocation; bomb payload (small
   compressed, expands beyond ceiling) → error; boundary at exactly the
   ceiling → still works. Ensure tests do not actually allocate the claimed
   size.

## Validation

- `cargo nextest run -p girpr-dispatch` (or the crate's suite), plus clippy
  on the touched crate.
- Any product-level metadata-accepting suite that exercises dispatch unwrap.

## Out of scope

- Authenticating the header (master-key coverage) — a bigger design change;
  if validation suggests it is cheap and clearly correct, suggest it as a
  follow-up instead of doing it here.
