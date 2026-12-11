# T1 — Tests: stop the 30 s girsync gate test from burning its full timeout on the success path

- Source: `docs/07-optimization-research.md` lines 438-454 (§3 T1). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): high — ~30 s per run, suite floor / M / medium (test-only hook plumbing).
- Depends on: do before T2 (same test file gets regrouped there).

## Goal

Give the girsync concurrency test an explicit release path so its aggressor thread stops when the victim run completes, instead of waiting out the 30 s `GATE_WAIT` on success.

## Suggested commits

1. Commit 1 — explicit release hook on the test-support gate plumbing, fired after the victim run (preferred shape), or make the aggressor fail after victim completion (report's alternative). One shape, not both.

## Implementation plan

- Revalidate the test's doc comment, the gate wait/release conditions in the apply phases, and the test-support hook plumbing.
- Preserve what the test proves: the gate must still release/hold exactly as asserted on the failure path the gate exists for.
- Do not shorten `GATE_WAIT` as the fix — under load the victim runtime is the real bound (report). If a timeout retune rides along it must be argued separately.

## Out of scope / do not do

- Changing production gate timing/semantics to suit the test.
- Regrouping test binaries (T2) inside this task.

## Validation

- The single test with before/after wall-clock in the return message; girsync output tests; a repeat loop of the test to check for newly introduced flakiness (see flaky-test standing rule).

## Stop / skip conditions

- Stop if the release hook cannot be wired without weakening the concurrency assertion; a flaky-fast test is worse than a slow honest one — record and return.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
