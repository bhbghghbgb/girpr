# 01 — Extract the protobuf wire walk into the proto leaf

- **Report:** F1, lines 88–122 (evidence 92–115, improvement 117–122).
  Guardrails: assumptions 1 and 3, lines 45–52 and 60–66; negative findings,
  lines 735–773.
- **Classification:** pure refactor (extraction). Observable behavior —
  including which malformed inputs the pre-count rejects vs defers to the
  real decoder — must not change. The prost-encoding swap is task 02, not
  this task.
- **Goal:** one implementation of the hand-rolled varint/field/group walk
  and the manifest entry-count caps, owned by `crates/proto`, used by both
  girpr fetch and gircap; the duplicated walk tests collapse with it.

## Validate first

Re-read both walks (`app/fetch/src/sophon/stream.rs` and
`tools/capture/src/manifest/mod.rs` per the report) and diff them line by
line. Confirm the only difference is still the error type, and that the
subtle contract still holds on both sides: stop at first malformed field
and defer to the real decoder, skip groups so post-group entries still
count toward caps, mask the tenth varint byte instead of rejecting
overflow. If the walks have diverged semantically, stop and report stale —
do not silently reconcile.

## Plan (commits)

1. **Extract to `crates/proto`.** Move the walk + counters + cap table into
   the proto leaf, generic over the error type or returning a small typed
   error that each caller maps to its existing wording (`anyhow` contexts
   on the girpr side, `Err(format!(…))` strings on the gircap side —
   wording byte-identical). Deliberately design this error boundary so a
   later typed-error pass in gircap (task 34) does not have to redo it.
   The girpr-only patch-manifest walk has no capture counterpart and stays.
2. **Collapse the duplicated tests.** Move the shared walk tests into the
   proto leaf once (keeping the same test names/coverage), delete the
   copies on both sides, and keep only thin caller wiring tests where a
   caller maps the shared error. The wire-encoder test helper duplicated
   in several places (report lines 110–113) is consolidated only if it
   falls out naturally; otherwise leave it and note a follow-up.

## Validation

- Suites for the proto leaf, girpr fetch, and gircap manifest paths
  (`cargo nextest`), plus clippy on touched crates.
- Existing malformed-input and cap tests pass unchanged — they pin the
  stop-at-first-malformed / group-skip / tenth-byte-mask contract.

## Out of scope

- Replacing the hand walk with prost encoding primitives (task 02).
- Unifying the two programs' error taxonomies beyond the mapping boundary.
