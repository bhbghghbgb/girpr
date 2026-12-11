# B7 — Build: take criterion out of the --all-targets gate and give benches a sane profile

- Source: `docs/07-optimization-research.md` lines 353-366 (§2 B7). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): low-medium (gate + bench latency) / S / low.
- Depends on: none.

## Goal

Stop compiling the criterion stack for a measurement aid nothing asserts on during the workspace check/clippy gate, and stop inheriting release's thin-LTO/1-unit/strip profile for bench builds.

## Suggested commits

1. Commit 1 — `[profile.bench]` with `lto = false`, `codegen-units = 4`, `strip = false` (opt-level stays at bench default).
2. Commit 2 — feature-gate or standalone-package the girsync bench (standalone precedent exists in-repo), with the runnable command discoverable from the committed manifest/code itself.

## Implementation plan

- Revalidate the gate commands, the bench declaration, and that nothing asserts on bench output.
- Verify the bench still builds/runs through its new path and that `--all-targets` checks no longer compile criterion's tree.
- Note bench-before/after comparability in commit rationale (profile change makes old numbers non-comparable — that is accepted by the report).

## Out of scope / do not do

- Deleting the bench outright.
- Adding sccache/target-dir machinery (report §5 N7: unmeasured, doubtful on this host class — do not).

## Validation

- Workspace `--all-targets` check; bench build (and a smoke run if feasible).

## Stop / skip conditions

- Stop Commit 2's packaging shape if it breaks the documented gate commands; the profile commit alone still lands.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
