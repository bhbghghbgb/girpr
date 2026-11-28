# T03 — Honor Retry-After and remove unbounded GET stalls

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Remove the unbounded wait in the metadata/blob GET paths and make retry delays
respect `Retry-After`, so a stalled host cannot hang a run and a 429 cannot be
retried prematurely or slept on for too long.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:110-116` — F4, the missing
  `Retry-After`, the untimed `HttpTransport::bytes` GET and the three sequential
  dispatcher GETs.
- `docs/07-workspace-optimization-research.md:50-55` — A6, current concurrency
  and deadline limits.
- `docs/07-workspace-optimization-research.md:28-33` — A3, error text contract.

## Boundary / approach

`HttpTransport::bytes` (`src/repair/persistent.rs:84-111`) does a
`Handle::block_on` GET with no timeout. Give it a bounded deadline while
preserving its deliberately synchronous seam (`:80-83`). In
`app/dispatch/src/metadata.rs:354-409`, bound the three sequential GETs as well;
do not parallelise them here (that is T04's F7 piece).

Add a `Retry-After` reader at the shared retry/driver layer so any retryable
response can extend or shorten the next delay. Respect the header only when it
is parseable and bounded; an unparseable or excessive value must fall back to
the configured policy rather than hang.

Keep dispatcher's `BytesFetcher` seam shape in mind: it is synchronous
(`app/dispatch/src/dispatch.rs:18-31`) and T04 may add a prefetch wrapper above
it. Do not change that seam in this task.

## Guardrails

- No unbounded wait may remain on any GET touched here.
- A 429 must not be retried before its `Retry-After` elapses; an oversized
  header value must be clamped.
- First-error ordering and published failure text stay identical.
- Durability syncs and lock scope are untouched (A8, F33, F55).
- No references to this package or the report.

## Proposed commit breakdown

1. Add the bounded GET/deadline seam and a `Retry-After` parser with tests for
   valid, invalid and oversized values.
2. Wire the dispatcher metadata GETs and `HttpTransport::bytes` to it.

## Validation

- Relevant `cargo nextest run` targets are green.
- A local mock that never responds terminates within the configured deadline
  instead of hanging.
- A 429 with `Retry-After` is retried no earlier than the stated delay; a
  malformed header uses the normal backoff.
- No change to error text or exit codes.

## Done when

Every GET in scope has a finite deadline, `Retry-After` is honored with a
bounded fallback, and a stalled host can no longer hang the run.
