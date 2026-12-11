# B5 — Build: re-measure duplicate versions after B1/B2 and land the rand/backoff removal if it still pays

- Source: `docs/07-optimization-research.md` lines 326-338 (§2 B5). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): low-medium, mostly via B1/B2 / M / medium.
- Depends on: depends on B1 and B2 (re-measure after them).

## Goal

After B1/B2 collapse their hashbrown edges, re-measure the lock's duplicate versions and land the one remaining actionable edge — hand-rolling the backoff delay sequence to drop backoff + rand 0.8 (+ rand_core/getrandom elders) from shipped builds — if its pinned behaviour can be preserved or deliberately re-pinned.

## Suggested commits

1. Commit 1 — hand-rolled exponential delay in crates/retry using the existing seam, with delay-distribution tests updated only where the contract legitimately changes.
2. (No commit for hashbrown/base64 — verify-only after B1/B2/T8-scope; see plan.)

## Implementation plan

- Re-measure duplicates first (`cargo tree`/`metadata --locked`): which duplicates remain, and which traces are upstream pins. The report's remainder list (core-foundation, windows-sys via ring, getrandom 0.4, itertools via criterion, shlex) is not directly actionable — do not chase it.
- Revalidate the backoff behaviour contract and its tests before replacing the sequence; the delay seam in crates/retry is the intended surgical point.

## Out of scope / do not do

- Version pinning/dedup heroics against upstream-forced duplicates.
- Touching rand 0.10 (workspace) — the target is the elder rand 0.8 arriving only via backoff.

## Validation

- Retry tests (delay behaviour) and a girpr-only tree diff proving the elder rand stack left the shipped graph.
- Scoped check/clippy.

## Stop / skip conditions

- Stop if the delay distribution/behaviour contract cannot be preserved or honestly re-pinned; a duplicate in the lock is cheaper than changed retry behaviour.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
