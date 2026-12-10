# 26 — Shared redb batched-write leaf for fast-resume and girsync-cache

- **Report:** F2, lines 138–184. Guardrails: assumption 3 (new leaf must
  not become a cache poison — heavy deps stay in the leaf, callers stay
  light), lines 60–66; assumption 1 (stored row bytes), lines 45–52.
- **Classification:** API/type refactor; **behavior must be preserved
  byte-for-byte, including commit timing.** Risk medium and specific
  (report lines 178–184): `COMMIT_BATCH`/`COMMIT_BYTES`/
  `COMMIT_INTERVAL` and `Durability::Immediate` placement decide what
  survives a kill.
- **Goal:** one shared leaf (e.g. `crates/redb-batch`, or extension of an
  existing leaf if validation favors it) owning the batched-write state
  machine parameterized by table names and limits, the generic postcard
  row-codec skeleton, and the sidecar-lock open/lock mapping. Each program
  keeps its schema, row types, error taxonomy (leaf errors mapped at the
  boundary), limits values, and published bytes. Schemas are genuinely
  different and are **not** unified.

## Validate first

Re-read both write paths, wire codecs, sidecar locks, and handle/begin_read
pairs (report lines 146–166). Confirm the identical constants and shapes
still hold, and pin down every place the two sides intentionally differ:
sync's legacy bare-meta decode, fast-resume's non-creating lock probe,
the error taxonomies. Parameterize — never re-tune — the commit constants;
both crates' existing constant-pin tests must end up pinning the shared
implementation.

## Plan (commits)

1. **Leaf skeleton: codec + lock + handle.** Carry over the generic
   postcard row-codec skeleton (same `postcard` calls in the same order,
   `FMT_V2` behavior, trailing-bytes refusal), the `"-lock"` sidecar
   open/`WouldBlock→Taken` mapping (probe differences stay caller-side),
   and the handle/`begin_read` shape. Adopt in both crates; row bytes
   unchanged (sync keeps its legacy decode).
2. **Batched-write state machine.** Parameterized `CommitLimits` (values
   stay per-caller data), `with_policy` fixing `Durability::Immediate`,
   threshold predicate `dirty>=max_ops || bytes>=max_bytes ||
   elapsed>=max_interval`, and the take-commit-reopen-reset sequence.
   Adopt in both write paths; error mapping at each boundary keeps its
   existing taxonomy and wording.
3. **Test consolidation:** keep both crates' constant pins against the
   shared code; collapse the mirrored commit-threshold tests where the
   leaf now owns the scenario, keeping one wiring test per caller.

## Validation

- fast-resume and girsync-cache suites (`cargo nextest`), clippy on touched
  crates. Byte pins: stored-row fixtures decode identically; commit-timing
  tests (batch/bytes/interval thresholds, kill-survival semantics) pass
  unchanged on both sides.

## Out of scope

- Unifying schemas, row types, or error taxonomies.
- Changing constants, durability placement, or gate evaluation order.
- `tools/sync/cache/src/open.rs` split (task 28 — sequential, based on
  the post-leaf shape).
