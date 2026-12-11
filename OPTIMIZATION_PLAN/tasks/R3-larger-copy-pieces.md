# R3 — Compare/copy helpers: move from 8 KiB pieces to heap buffers of 128-512 KiB

- Source: `docs/07-optimization-research.md` lines 84-99 (§1 R3). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): medium (enables R11) / M / low.
- Depends on: none; do before R11 and preferably before R1.

## Goal

Raise the piece size on the GiB-scale compare/copy paths (bounded helpers, atomic publisher, stranded-AV/prerequisite moves) from 8 KiB to large heap buffers, cutting read/write operations up to ~64x there.

## Suggested commits

1. Commit 1 — bounded helpers (`read_capped_from`, `file_equals_bytes`, `readers_equal`): heap buffers at 128-512 KiB instead of stack arrays.
2. Commit 2 — atomic publisher buffer capacity raised for publishes (small artifacts unaffected).

## Implementation plan

- Revalidate both unrelated `PIECE` constants (8 KiB here vs 512 KiB copy piece in app/util-io) and rename/document so they are not confused.
- Replace stack arrays with heap allocation because the larger size is the constraint, per the report; keep early-exit-on-first-difference in compares.
- Check the stranded-AV/prerequisite move (compare + `io::copy` inside `write_atomic_with`) benefits rather than double-buffering uselessly.

## Out of scope / do not do

- The audio-move fallback via `std::fs::copy` (already OS-level, exempt).
- Any semantic change to capping/equality verdicts.

## Validation

- util-path tests and AV/prerequisite move tests.
- Scoped check/clippy for touched crates.

## Stop / skip conditions

- Stop a sub-part if a caller has a hard stack-derived bound that a heap buffer would break (e.g. recursion-adjacent use); keep that caller as-is and note it.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
