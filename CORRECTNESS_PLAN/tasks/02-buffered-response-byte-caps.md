# 02 — Byte caps on buffered JSON/manifest reads

- **Report:** N-02, lines 62–68. Guardrails: negatives, lines 899–910.
- **Goal:** every fully-buffered HTTP response read has a byte bound enforced
  *while streaming*, not just a 30 s time bound and a post-buffer size check.

## Validate first

Inventory the three cited sites and re-verify each still buffers unboundedly:
`app/fetch/src/hyp.rs` (JSON routes, `timeout(30s, resp.bytes())`),
`app/fetch/src/persistent.rs` (manifest fetch; `MAX_MANIFEST_BYTES` checked
after buffering, plus the `body.to_vec()` doubling), and
`src/repair/persistent.rs` (dispatcher/meta fetch). Note each site's
legitimate maximum response size from its message type — caps must be sized
per route, not copied blindly.

## Plan (commits, one per site/crate area)

1. `app/fetch/src/hyp.rs`: stream chunks with a running cap (reuse whatever
   incremental-read helper the sophon blob path already uses — see
   negatives, lines 899–903 — rather than inventing a new one). Over-cap →
   the same content-error classification the route already uses for
   oversize bodies; keep the 30 s timeout as a second bound.
2. `app/fetch/src/persistent.rs`: check `MAX_MANIFEST_BYTES` during
   streaming; consume the buffered body without the extra `to_vec()` copy
   (move/convert in place) where ownership allows.
3. `src/repair/persistent.rs`: apply the same bounded read to the
   dispatcher/meta fetch with a cap sized to that payload.
4. **Tests per site:** a loopback/mock server streaming more than the cap
   (fast, within the time bound) → clean classified error, bounded memory;
   a body exactly at the cap → accepted. Reuse existing test servers/fixtures.

## Validation

- `cargo nextest run -p girpr-fetch` plus the girpr-level persistent/meta
  suites touching the third site (`cargo nextest run -p girpr` subsets as
  applicable); clippy on touched crates.

## Out of scope

- Entry-count amplification inside the caps (task 03) and streamed-body
  timeouts (task 04). Retry classification of the new over-cap errors beyond
  matching each route's existing convention — task 05 owns classification.
