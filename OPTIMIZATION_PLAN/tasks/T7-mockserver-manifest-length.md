# T7 — Tests: stop MockServer::start re-decoding the fixture manifest just to learn its length

- Source: `docs/07-optimization-research.md` lines 526-535 (§3 T7). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): <0.2 s total; waste removal / S / low.
- Depends on: none.

## Goal

Store `uncompressed_len` at fixture encode time and use it at server start, removing a decode+clone (and any other trivially removable per-start rebuild in the same code) across ~202 starts.

## Suggested commits

1. Single commit — length stored at encode, consumed at start; audit the other per-start steps named in the report and trim only what is trivially safe in the same commit.

## Implementation plan

- Revalidate the three start sites (build_responses, the two decode-for-length sites, JSON body serialization) and the tiny fixture chunk sizes that bound the win.
- Cross-test caching is not the fix (nextest's process-per-test model defeats it) — do not add caches.

## Out of scope / do not do

- Adding cross-process/shared caches around MockServer.
- Refactoring fixture contents.

## Validation

- Test-fixture consumers' tests (fetch tests that start MockServer) on a sample; scoped check/clippy.

## Stop / skip conditions

- Stop if the stored length can drift from the encoded bytes (single source of truth at encode time is the requirement).

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
