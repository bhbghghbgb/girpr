# R7 — Check-only persistent verification: run it on the bounded blocking window, folded in plan order

- Source: `docs/07-optimization-research.md` lines 142-155 (§1 R7). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): medium for large persistent sets / M / medium.
- Depends on: depends on R1 (done first); benefits from R6.

## Goal

Move check-only persistent asset verification off the async worker's synchronous sequential loop onto the same bounded blocking window base files use, dividing wall-clock by jobs and unblocking timers/progress — with results re-folded in plan order.

## Suggested commits

1. Commit 1 — dispatch persistent verification through the bounded window; keep per-asset work (intact check) unchanged apart from R1's cheaper form.

## Implementation plan

- Revalidate the jobs dispatch shape (base files on the window, persistent block synchronous after it) and the deliberate warning/counter ordering rationale.
- Results, warnings, and counters must be re-folded strictly in plan order regardless of completion order.
- Sequence after R1 so the cheaper single-digest check is what gets parallelised.

## Out of scope / do not do

- Changing what counts as intact or any counter/warning wording.
- Parallelising beyond the existing jobs bound.

## Validation

- Jobs/check tests: ordering of warnings/counters under out-of-order completion; check-only persistent tests.
- Scoped check/clippy.

## Stop / skip conditions

- Stop if plan-order folding cannot be preserved exactly; sequential-but-off-worker would be the fallback shape to propose, not silently accept reordering.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
