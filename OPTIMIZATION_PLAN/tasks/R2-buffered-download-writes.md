# R2 — Downloaded chunks: buffer writes instead of a raw File write per <=32 KiB piece

- Source: `docs/07-optimization-research.md` lines 65-82 (§1 R2). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): medium / M / low-medium.
- Depends on: none (independent of R1; both touch download paths).

## Goal

Stop paying a ceiling-charge atomic plus a write syscall per small piece on download paths by writing through a buffered writer sized well above 32 KiB, while keeping byte accounting identical.

## Suggested commits

1. Commit 1 — wrap the chunk sink's file in a buffered writer (flush-before-seek/restart/finish made exact).
2. Commit 2 (if it does not share Commit 1's sink) — same treatment for the hotfix stream's per-piece writes.

## Implementation plan

- Revalidate: sink `write`/`flush`/`restart`, the 32 KiB zstd write-side piece size, the hotfix stream piece loop, and the 512 KiB reuse-copy precedent.
- Keep `reserve_write` charging on logical bytes exactly as before; only syscalls are coalesced.
- Decide error surfacing: write errors will surface at flush points — make flush-on-restart and flush-on-finish propagate errors, never swallow them.

## Out of scope / do not do

- Changing the producer's piece size instead of buffering the sink (the sink is the stated fix shape).
- Dropping or weakening the byte-ceiling accounting.

## Validation

- Sink/fetch-stream/repair-file tests, including restart-after-partial-write and flush-error cases.
- Scoped check/clippy for touched crates.

## Stop / skip conditions

- Stop if flush-before-seek exactness cannot be maintained on any path; a buffered writer that seeks dirty is a correctness bug, not a saving.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
