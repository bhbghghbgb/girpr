# R12 — Minor per-chunk/per-file CPU repetitions: cherry-pick only what pays

- Source: `docs/07-optimization-research.md` lines 207-219 (§1 R12). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): low (collectively ~1-3% of plan-phase CPU) / M / low-medium each.
- Depends on: none.

## Goal

Evaluate each grouped micro-repetition (sources_for re-parsing, salvage interval-set double-build, per-identity Vec allocations, double JSON parse) and land only the bullets that demonstrably pay, one commit per bullet landed.

## Suggested commits

1. One commit per landed bullet, each independently revertable; skipped bullets need no commit.
2. Likely-skipped by the report's own estimates: the HYP/Sophon double JSON parse (handful of small bodies per run) — land only with contrary evidence.

## Implementation plan

- For each bullet, revalidate the call sites named in the report (scan/estimate/writer; estimate/writer; plan-time map building; hyp parsing) and re-derive the saving before touching code.
- Return a per-bullet done/skipped list with one-line reasons — the reviewer disposes on that list, and unjustified bullets stay out.

## Out of scope / do not do

- Batching all bullets into one commit (defeats per-bullet revert/review).
- Any of the report's negative findings (hash engine single-pass is already optimal — §5 N1).

## Validation

- Tests of each touched area (scan/estimate/reuse/map building).
- Scoped check/clippy.

## Stop / skip conditions

- Skipping a bullet is a normal outcome for this task; churning code for a negligible saving is the failure mode to avoid.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
