# T10 — Shrink oversized pure property payloads

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Reduce allocation and hashing time in pure property fixtures without losing the
digest block-boundary conditions they pin.

## Report references (read only these)

- `docs/07-test-run-optimization-research.md:236-246` — F9, the payload sites,
  the boundary rule and the explicit exclusion.
- `docs/07-test-run-optimization-research.md:94-97` — A8, measure before/after.

## Boundary / approach

At `crates/digest/src/lib.rs:362`, `crates/digest/src/stream.rs:442-455` and
`tools/capture/hash/src/tests.rs:306,480,524`, shrink the payloads to the
smallest size that still crosses the digest block boundaries the comments depend
on. Keep one large case per algorithm family if raw throughput is itself under
test (the ignored throughput cases stay as they are).

Explicit exclusion: do **not** apply this to
`tools/capture/src/manifest/dump.rs:510-524`. Its `10_000_000` argument is a gzip
threshold, not a body size — `captured()` at `:336-378` builds only three
entries. Changing it would weaken the threshold test, not save a payload.

## Guardrails

- Keep each comment's stated boundary condition true; if a comment no longer
  describes the payload, fix the comment to match the case rather than shrinking
  past it.
- No production code change; no change to hash algorithm or output.
- Do not touch the ignored throughput cases or any hand-run command.
- No references to this package or the report.

## Proposed commit breakdown

1. Shrink the `girpr-digest` payloads.
2. Shrink the `gircap-hash` payloads.

The breakdown is a hypothesis; one commit is fine.

## Validation

- Targeted nextest runs for `girpr-digest` and `gircap-hash` are green.
- Confirm each boundary comment still matches the size used.
- Report allocation or time reduction for each changed case.
- Confirm the gzip-threshold case in `tools/capture/src/manifest/dump.rs` was not
  modified.

## Done when

Payloads are minimized with boundary conditions intact, one large case per
algorithm family is retained, and the gzip-threshold case is untouched.
