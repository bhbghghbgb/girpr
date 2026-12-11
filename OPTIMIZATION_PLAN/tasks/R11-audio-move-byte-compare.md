# R11 — Audio-move: compare a same-size existing destination by bytes, not two full MD5 hashes

- Source: `docs/07-optimization-research.md` lines 197-205 (§1 R11). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): low-medium, post-phase only / S / low.
- Depends on: depends on R3 (piece size first/concurrently).

## Goal

Replace the double full-file MD5 comparison for same-size existing audio-move destinations with the early-exit byte compare, keeping the identical equality verdict.

## Suggested commits

1. Single commit — use `files_equal` for the same-size-destination case (size still settles the common case with one stat).

## Implementation plan

- Revalidate the size-first logic and the exact branch that hashes both files today.
- Confirm verdict equivalence: byte-inequality (especially early differences) must map to the same outcome MD5-inequality produced.

## Out of scope / do not do

- Changing move/publish behaviour beyond the comparison method.
- Reworking the exempt `std::fs::copy` fallback.

## Validation

- Audio-move tests: identical destination, same-size-different (early and late difference), absent destination.
- Scoped check/clippy.

## Stop / skip conditions

- Stop if any caller-visible verdict differs between hash-equality and byte-equality on a tested case.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
