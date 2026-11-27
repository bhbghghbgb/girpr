# T07 — Deduplicate bounded-window and cancellation tests

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Remove exact-duplicate proofs of the same bounded-window / cancellation
mechanics, keeping an authoritative set in `girpr-async-join` and one
consumer-level smoke per tool.

## Report references (read only these)

- `docs/07-test-run-optimization-research.md:192-202` — F6, the four proofs, the
  distinct premises to preserve and the primitive that must be kept.
- `docs/07-test-run-optimization-research.md:38-46` — A1, one process per test.
- `docs/07-test-run-optimization-research.md:78-87` — A6, sleeps and deadline
  guards; do not add waits.
- `docs/07-test-run-optimization-research.md:94-97` — A8, measure before/after.

## Boundary / approach

Compare the cases at `crates/async-join/src/lib.rs:300-326` (ordered window) and
`:359-394` (cancellation), `tools/capture/http/src/tasks.rs:100-115,117-154,156-189`,
`src/repair/file/mod.rs:1210-1240` (20-task window), and
`tools/sync/tests/rw_threads/limiter.rs:261-299`. Keep the authoritative cases
in `girpr-async-join`. In each consumer keep a single smoke case that proves the
consumer actually wires the primitive correctly; drop cases that only repeat the
same indexed bound / deterministic order / cancellation assertion with the same
small sleep or `yield_now` seam.

Explicitly preserve distinct premises rather than deduplicating them away:
thread-pool versus indexed window, panic payload, and scoped-thread admission.
The rw-threads limiter is a different primitive and its cases stay.

This task follows the cluster folds in T05/T06: deduplicate against the final
test set, not a pre-merge one.

## Guardrails

- No production behaviour change; no new sleeps or longer waits (A6).
- Do not remove the only assertion of a distinct premise.
- Do not rename or remove any test named in `.config/nextest.toml` without
  updating its filter in the same change.
- No references to this package or the report.

## Proposed commit breakdown

1. Deduplicate one consumer's cases.
2. Deduplicate another consumer's cases.
3. Final assertion-inventory pass across all four sites.

The breakdown is a hypothesis; one commit per site is fine.

## Validation

- Targeted nextest runs for `girpr-async-join`, `gircap-http`, the root library
  and girsync are green.
- Produce an inventory mapping every removed case to the surviving case that
  still asserts its premise, or an explicit reason it was redundant.
- No nextest override filter dangles.
- Report test counts and cumulative seconds before and after.

## Done when

Exact duplicates are gone, each distinct premise is still asserted somewhere,
each consumer keeps one wiring smoke, and the affected suites are green.
