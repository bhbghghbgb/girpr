# R4 — Default concurrency product (jobs x window = 16 writers): make the shipped default safe on seek-heavy drives

- Source: `docs/07-optimization-research.md` lines 101-112 (§1 R4). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): high value, medium confidence — product decision / M / medium (default change).
- Depends on: none; coordinate help/trycmd snapshots within the task.

## Goal

Reduce the seek-hostile default of 16 concurrent in-flight writers (4 jobs x window 4) on HDD-class drives without regressing SSD behaviour, or produce a recorded decision that the current default stands.

## Suggested commits

1. Commit(s) per chosen shape — e.g. lower the product default, cap the product, or drive detection — with help text and user-facing docs updated in the same commit(s) as the default they describe.
2. Snapshot/trycmd updates ride with the change, never as a separate 'fix tests' afterthought.

## Implementation plan

- Revalidate `DEFAULT_JOBS`, `CHUNK_FETCH_WINDOW`, where the window applies (disjoint staged in-place layouts only), and the help text's own HDD warning.
- Evaluate options in the report (lower only the product default vs detecting a rotational/seek-penalty drive). Detection must be reliable on the supported platform or it is not a shape to ship.
- No timing was measured in the report: state what evidence the chosen default rests on. Any probe run of the built binary follows the standing game-path rule in ORCHESTRATION.md.
- If evidence is insufficient for any change, stop and return a recommendation (options, trade-offs) to the orchestrator/reviewer instead of guessing a default.

## Out of scope / do not do

- Per-host or per-drive tuning knobs / new flags unless clearly justified by the chosen shape.
- Changing the window's applicability rules (which layouts it governs).

## Validation

- CLI contract tests and help snapshots; repair tests pinning defaults.
- Grep user-facing docs/help for stale default values after the change.

## Stop / skip conditions

- Stop (skip with recommendation) if the only available shapes are arbitrary guesses or unreliable drive detection. This task is allowed to end in a decision, not a diff.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
