# T04 — Overlap sequential manifest fetches under a bounded budget

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Overlap manifest and metadata GETs that are currently serial inside one
`try_join!` branch, while extending the manifest memory budget so the extra
concurrency does not create an unbounded peak.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:118-125` — F5, three sequential
  persistent manifest GETs and the "first-descriptor error wins" assumption.
- `docs/07-workspace-optimization-research.md:127-134` — F6, sequential patch
  manifests and the audio-manifest caveat.
- `docs/07-workspace-optimization-research.md:136-141` — F7, dispatcher
  master/stamp GETs and the synchronous `BytesFetcher` seam.
- `docs/07-workspace-optimization-research.md:174-181` — F11, the four-permit
  budget that does not cover patch/persistent bodies.
- `docs/07-workspace-optimization-research.md:50-55` — A6, current concurrency
  limits.
- `docs/07-workspace-optimization-research.md:57-60` — A7, first-match ordering
  is published behaviour.

## Boundary / approach

Make the persistent descriptor loop at `app/fetch/src/persistent.rs:174-186`
concurrent, and the patch-build manifest loop at
`app/fetch/src/sophon/patch.rs:52-71` concurrent. Both sit in one of five
`tokio::try_join!` branches (`src/repair/mod.rs:369-447`), so their latency is on
the plan-phase critical path.

For F7, add a prefetch wrapper above the synchronous `BytesFetcher` seam at
`app/dispatch/src/dispatch.rs:18-31` so `config_master.json` and `stamp.json`
can be requested together; only the per-biz config at
`app/dispatch/src/metadata.rs:381-383` depends on the stamp.

Extend `ManifestBudget` (`src/repair/phases/manifest.rs:41-76`) to cover patch
and persistent manifest bodies. Use weighted or separate permits so best-effort
patch fetches cannot starve required persistent ones; do not raise total peak
memory without a knob.

Do not skip audio patch manifests to save bodies: the current code deliberately
does not assume the API shape that would make that safe (F6).

## Guardrails

- First-descriptor error must win in input order; first-match ordering in reuse
  maps is published byte behaviour (A7).
- No unbounded fan-out; all new concurrency stays under the budget.
- Do not change request counts, published output or error text.
- Do not change the `BytesFetcher` trait itself beyond a wrapper above it.
- No references to this package or the report.

## Proposed commit breakdown

1. Concurrent persistent descriptors with error-order tests.
2. Concurrent patch manifests.
3. Dispatcher master/stamp prefetch wrapper.
4. Extend the manifest budget with weighted/separate permits and a peak-memory
   check.

These are independent enough to split; combine where convenient.

## Validation

- Relevant `cargo nextest run` targets are green.
- Injected errors from two descriptors report the first in input order.
- Measure plan-phase latency before/after with a local mock; report both wall
  and cumulative time.
- Confirm peak resident manifest bytes are bounded by the budget and that patch
  fetches cannot consume permits needed by persistent fetches.

## Done when

The three sequential prefixes overlap, all manifest-sized bodies are budgeted,
and error precedence plus published output are unchanged.
