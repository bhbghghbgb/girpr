# T4 — Tests: prove overlap with arrival gates instead of 250 ms wall-clock delays

- Source: `docs/07-optimization-research.md` lines 487-497 (§3 T4). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): 0.25-0.5 s each; removes flake-prone assertions / M / medium-low.
- Depends on: coordinate style with T3; independent sites.

## Goal

Convert the three wall-clock overlap proofs (patch streams, persistent downloads, dispatch slow-fetcher) to arrival-gate proofs using the in-tree precedents, keeping a loose wall bound only as backstop.

## Suggested commits

1. One commit per site (patch / persistent / dispatch), each revertable alone.

## Implementation plan

- Revalidate each site's current assertion (wall < bound with N delayed replies) and the arrival precedents (`InFlight::wait_for`-class helpers, manifest arrival gate).
- Arrival alone misses 'both arrive but serially slow' — keep a loose wall backstop as the report specifies, with the bound argued, not copied.

## Out of scope / do not do

- Removing wall bounds entirely.
- New gate machinery if an existing helper fits.

## Validation

- Targeted tests repeated in a loop (these are the suite's flake-prone style — prove the replacement is stabler).

## Stop / skip conditions

- Stop a site if arrival cannot be observed for that transport without new production hooks; record it and move on.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
