# T6 — Tests: convert remaining per-row binary spawns in girpr CLI-contract tests to the in-process pattern

- Source: `docs/07-optimization-research.md` lines 512-524 (§3 T6). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): <0.5 s; free once pattern extends / S / low-medium.
- Depends on: none. Note: R4 (later in STATE order) may move defaults/help text — if R4 has landed by the time this runs, expect its snapshot updates to already be in; do not redo them.

## Goal

Extend the existing in-process `usage_rejection` pattern to the remaining girpr CLI-contract spawn sites, keeping one real spawn per relevant test as the exit-remapping proof.

## Suggested commits

1. Single commit (or one per test function if the diff reviews better split) — spawns converted, remapping-proof spawn retained.

## Implementation plan

- Revalidate each spawn site and what it uniquely proves (process start, tracing init, exit remapping) vs what the in-process path already proves.
- Explicitly do not copy this to gircap in this task: its spawns are documented as deliberate because exit remapping lives in its `main`; converting there needs the mapping extracted to the lib first (return that as a follow-up suggestion if worthwhile, do not implement it here).

## Out of scope / do not do

- Converting gircap spawns without the extraction.
- Removing the last spawn-based remapping proof.

## Validation

- CLI-contract tests for girpr; full touched test file green.

## Stop / skip conditions

- Stop a site if it proves something only a real process spawn proves; keep that spawn and note why.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
