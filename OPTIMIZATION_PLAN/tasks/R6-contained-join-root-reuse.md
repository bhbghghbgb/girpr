# R6 — Uncached contained_join: thread one PathRoot through sequential loops

- Source: `docs/07-optimization-research.md` lines 130-140 (§1 R6). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): low-medium / S / low.
- Depends on: before R7.

## Goal

Stop rebuilding a `PathRoot` (base resolution + link stat) on every `contained_join` call in sequential per-item loops by threading the run's existing root through.

## Suggested commits

1. Commit 1 — check-only persistent loop uses the existing root.
2. Commit 2 — persistent-exec prerequisite joins use the existing root. (Split if the two call sites land in different reviews.)

## Implementation plan

- Revalidate the two form distinction documented at the repair module root: the execute-phase canonical root is the one to pass; do not silently switch a caller to the other form.
- Confirm each converted loop is sequential per-item (the population the report identifies), not the already-rooted parallel paths.

## Out of scope / do not do

- Changing join semantics or containment checks.
- Converting callers that already hold a root correctly.

## Validation

- Check-only and persistent-exec tests for the touched loops.
- Scoped check/clippy.

## Stop / skip conditions

- Stop a call site if the root it would need is not the semantically correct form for that phase.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
