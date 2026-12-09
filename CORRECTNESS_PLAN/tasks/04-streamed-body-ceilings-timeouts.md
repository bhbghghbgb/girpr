# 04 — Absolute chunk-size ceiling and streamed-body timeouts

- **Report:** N-11, lines 131–137; N-04, lines 75–79. Guardrails: negatives,
  lines 899–903, 934–935.
- **Goal:** (a) no caller-declared size can authorise an unbounded chunk
  download to disk; (b) a trickling streamed body cannot hold a budget slot
  and file worker indefinitely.

## Validate first

Re-read `stream_chunk_to` in `app/fetch/src/sophon/stream.rs` (where
`expected`/`max_compressed` originate, and what production clamps exist) and
the persistent streaming loop in `app/fetch/src/persistent.rs`. Confirm there
is still no absolute ceiling and no idle/total deadline beyond connect.
Check how the 30 s buffered-read timeout (task 02) and the retry sleeper
budget interact, so new timeouts compose rather than contradict.

## Plan (commits)

1. **Absolute ceiling.** Introduce a product-level maximum chunk size
   (compressed and decompressed), enforced in `stream_chunk_to` regardless
   of caller-declared sizes: a manifest claiming more is a content error.
   Size it from the largest legitimate chunk the format produces; document
   the derivation in the commit message. Keep per-chunk declared-size checks
   as the tighter, usual bound.
2. **Idle/total timeouts.** Add an idle timeout (no bytes for T) and consider
   a total-attempt deadline for streamed bodies in the sophon stream and the
   persistent/hotfix stream. Implement with the async primitives already in
   use (no new timer thread); on expiry the attempt ends as a retryable
   transport-class error so the existing retry/alternate machinery applies
   (classification refinements are task 05's, but do not make timeouts
   `Fatal` by default — justify if you must).
3. **Tests:** mock server declares a huge chunk → refused before writing
   ~that much to disk; trickle server (byte every T+ε) → attempt fails
   within a bounded time in a *test-controlled* clock where the harness
   allows, otherwise a short configured timeout injected for the test —
   never a multi-second real sleep as the assertion mechanism (see task 36
   for the general rule this anticipates); normal chunk completes unchanged.

## Validation

- `cargo nextest run -p girpr-fetch`; clippy on touched crates.

## Out of scope

- Byte caps on buffered reads (task 02), hotfix retry classification
  details (task 05), budget accounting changes (task 11).
