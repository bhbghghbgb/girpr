# T5 — Tests: remove the real 1 s Retry-After sleep and ~1.3 s dribble sleeps via paused time / gated pieces

- Source: `docs/07-optimization-research.md` lines 499-510 (§3 T5). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): ~2.3 s combined / M / medium (paused clock vs loopback tasks).
- Depends on: none.

## Goal

Stop spending real seconds in fetch tests: run the Retry-After case on tokio's paused auto-advancing clock (assertions switched to tokio time), and deliver dribbled-stream pieces by gate/count instead of 10 ms real gaps.

## Suggested commits

1. Commit 1 — Retry-After test on `start_paused` with tokio-time assertions (precedent in app/report tests).
2. Commit 2 — dribble helper/cases fed by gated or counted pieces preserving partial-delivery semantics, minus the wall-clock gaps.

## Implementation plan

- Revalidate the elapsed>=1s assertion's move from std Instant to tokio time, and the dribble cases' piece-size/gap arithmetic (the 64-byte-pieces case) so semantics (many small pieces) survive while time does not.
- Keep the existing multi-second timeout guards — paused clocks plus loopback server tasks need them.

## Out of scope / do not do

- Just deleting the assertions' time component without a paused-clock replacement.
- Speeding pieces by enlarging them (changes what the test exercises).

## Validation

- Fetch tests (hyp + sophon stream) repeated in a loop; confirm no case depends on real elapsed time anymore.

## Stop / skip conditions

- Stop Commit 1 if paused time deadlocks against the loopback server tasks in a way that needs production hooks; stop Commit 2 per-case if gated delivery changes stream semantics.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
