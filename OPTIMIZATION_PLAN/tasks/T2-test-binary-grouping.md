# T2 — Tests: group girsync (16) and gircap (13) test files into few binaries like the root package

- Source: `docs/07-optimization-research.md` lines 456-473 (§3 T2). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): high for workspace test builds (~27 links) / L / medium (pinned nextest filters).
- Depends on: after T1; own checkpoint.

## Goal

Mirror the root package's proven grouping (`autotests = false` with a few declared roots) in tools/sync and tools/capture, removing ~21 large test-binary links while keeping pinned binaries pinned.

## Suggested commits

1. Commit 1 — girsync grouping to ~4 roots (one commit, filters updated with it).
2. Commit 2 — gircap grouping likewise. Separate commits so either tool can revert alone.

## Implementation plan

- Revalidate autodiscovery counts, the root precedent (declared roots + rationale), and the `helpers`-named 15-test suite's real contents.
- Nextest `binary(=...)` filters pin some binaries (case_coverage/differ_smoke class): keep pinned binaries separate exactly as root kept its special ones, and update filter references in the same commit as any rename.
- Capture before/after test-target counts (`cargo metadata`) for the reviewer return.

## Out of scope / do not do

- Merging the pinned special binaries into groups.
- Changing test contents beyond module wiring needed for grouping.

## Validation

- Nextest runs for both tools (at least the grouped suites + the pinned binaries), plus a metadata target-count diff.
- Run the filters the config pins, to prove they still select.

## Stop / skip conditions

- Stop a tool's commit if grouping breaks a pinned filter or a per-binary assumption (env/files) that cannot be fixed inside module wiring.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
