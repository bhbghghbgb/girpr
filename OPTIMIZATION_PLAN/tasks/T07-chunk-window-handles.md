# T07 — Reuse chunk-window handles and make the window configurable

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Stop opening the target file once per chunk in the in-place repair window, and
let the window be tuned for hosts where overlapping decode/network pays off,
while keeping HDD hosts at the current width.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:183-188` — F12, the hard-coded
  window of 4, the per-chunk reopen and the handle-pool idea.
- `docs/07-workspace-optimization-research.md:23-26` — A2, host dependence;
  HDD hosts should keep 4.
- `docs/07-workspace-optimization-research.md:28-33` — A3, published output and
  help text are contracts.

## Boundary / approach

`src/repair/file/inplace.rs:34-42,508-556,638-712` opens the target again at
`:647-657` inside each window future to obtain an independent cursor. Replace
that with a pool of `window` handles reused by slots; the independent-cursor
invariant is what must survive, not the open per chunk.

Make the window size configurable if a safe seam exists (a CLI flag or a
bounded derivation from existing concurrency settings). Keep the default at 4
so HDD behaviour is unchanged. If adding a flag changes `--help`, update the
help contract and its tests in the same change.

Do not touch the durability syncs or the single-writer lock scope (A8, F55).

## Guardrails

- Each window slot keeps an independent cursor; written bytes are identical.
- No new unbounded concurrency; any new knob is bounded and documented.
- `--help` and published output unchanged unless updated with tests in the same
  change.
- Durability and lock scope untouched.
- No references to this package or the report.

## Proposed commit breakdown

1. Replace per-chunk opens with a handle pool preserving cursors.
2. Add the configurable window with default 4 and contract updates, only if it
   measures as useful.
3. Record before/after open counts and timings.

## Validation

- Relevant `cargo nextest run` targets for repair are green.
- Count open/close pairs on a many-chunk fixture before/after; expect roughly
  `chunks` → `window`.
- Compare wall and cumulative time at default and raised window; keep the
  raised setting only if it helps on the target workload without hurting HDD
  behaviour.
- Written file bytes are identical.

## Done when

Window handles are reused across chunks, the default width stays 4, and any
configuration change is bounded, documented and measured.
