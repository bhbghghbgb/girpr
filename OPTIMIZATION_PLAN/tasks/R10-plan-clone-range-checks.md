# R10 — RepairPlan: cheap range-check trim now, filter-clone index view only if it pays

- Source: `docs/07-optimization-research.md` lines 178-195 (§1 R10). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): low / M / medium (error wording/exit class per layer).
- Depends on: none.

## Goal

Take the cheap plan-time trim (drop the per-attempt range re-validation that `build_plan` already guarantees) and evaluate — not assume — an index view for `filter` to avoid deep-cloning every file/chunk on the fast-resume path.

## Suggested commits

1. Commit 1 — drop the per-attempt re-validation if the build-time guarantee is airtight; preserve user-visible error wording/exit class or update tests deliberately where the layer legitimately changes.
2. Commit 2 (optional, gated) — index-view `filter` replacing the deep clone. Only land if the implementer can show the plan-time saving justifies the invasiveness; otherwise stop after Commit 1 with the reasoning returned for the reviewer.

## Implementation plan

- Revalidate the three validation layers (wire walk, manifest phase map, build_plan + per-attempt) and which errors each layer can still produce.
- Confirm the fingerprint caching in `RepairPlan::new` is not re-broken by the filtered view (it is already cached per plan — keep that).
- The pre-decode wire-count walk is a deliberate security bound (report negative finding N4) — it is not one of the layers to trim.

## Out of scope / do not do

- Removing the wire walk or any allocation bound.
- Caching the fingerprint differently (already optimal per plan).

## Validation

- Repair-plan, session (fast-resume), and file-attempt tests, including range-error cases asserting wording/exit class.
- Scoped check/clippy.

## Stop / skip conditions

- Stop Commit 2 if the index view's benefit is tens of milliseconds against seconds of IO/network (the report's own estimate) — record that as the skip reason.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
