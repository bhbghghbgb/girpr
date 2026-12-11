# R8 — Purge planning: drop the redundant second sort of candidates

- Source: `docs/07-optimization-research.md` lines 157-165 (§1 R8). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): low / S / low.
- Depends on: none.

## Goal

Remove the duplicate O(n log n) path sort in purge planning (sort once before the parallel stat, assert/reuse in finish), keeping deterministic warnings.

## Suggested commits

1. Single small commit — drop or assert the second sort in `finish_plan`.

## Implementation plan

- Revalidate that the pre-stat sort is the same order `finish_plan` needs, and that nothing between the two sorts mutates candidate order.
- Do not touch the depth sort's existing cached-key form.

## Out of scope / do not do

- Any change to purge keep/marker semantics (see also D8 for the purge docs).

## Validation

- Purge tests.
- Scoped check/clippy.

## Stop / skip conditions

- Stop if an intermediate step can reorder/filter candidates such that the first sort no longer covers the second's input.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
