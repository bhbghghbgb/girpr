# T9 — Tests: dedupe the python probe and point python-gate tests at the shared bundle

- Source: `docs/07-optimization-research.md` lines 557-567 (§3 T9). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): small (2 captures + 1 probe copy) / S / low-medium.
- Depends on: none.

## Goal

Remove the duplicated `python()` probe and the two fresh in-memory captures in the python-gate tests by reusing the existing disk-cached shared bundle — after confirming the python instrument treats it read-only.

## Suggested commits

1. Commit 1 — single shared probe in test-support, both call sites rewired.
2. Commit 2 — case_coverage/differ_smoke consume the shared bundle instead of capturing fresh per section.

## Implementation plan

- Revalidate that the python instrument path never writes into the bundle tree (read-only confirmation is the gating evidence for Commit 2).
- Check the shared bundle's lock-guarded construction semantics fit these tests' isolation needs.

## Out of scope / do not do

- Touching the bundle-building machinery itself.
- Caching per-process captures (defeated by process-per-test).

## Validation

- Capture tests (schema/matrix unaffected; the python-gated ones run where python exists — state in the return whether they ran or skipped).

## Stop / skip conditions

- Stop Commit 2 if the instrument writes anywhere in the bundle; Commit 1 (probe dedup) still lands.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
