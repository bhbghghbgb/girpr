# B2 — Build: commit prost-generated code and delete build.rs/protoc from the workspace build

- Source: `docs/07-optimization-research.md` lines 267-286 (§2 B2). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): medium, cold builds only / L / medium.
- Depends on: B3's syn-2 hope depends on this; own checkpoint (with B4a).

## Goal

Remove the workspace's only build-dependency tree (prost-build + vendored protoc, nine platform crates) by committing the generated code for the one small schema, guarded against drift.

## Suggested commits

1. Commit 1 — generated code committed at the chosen home, with a drift-guard test that fails when the schema and generated code disagree.
2. Commit 2 — delete `build.rs` and both build-dependencies; lockfile update rides along.

## Implementation plan

- Revalidate: the sole build-deps block, generation inputs (the 87-line schema), the existing rerun limitation (already optimal — irrelevant once generation is gone), and the dump-key regression test's coverage.
- The drift guard must actually bite: editing the schema without regenerating must fail a test/gate. Design it from what the repo already has (the dump-key style regression) rather than inventing heavy machinery.
- Keep the safety documentation about the wire layout (see D7 keepers) — committing code does not erase the need to explain the format.
- Measure the girpr-proto closure before/after (report baseline: 15 normal-only vs 72 normal+build) for the reviewer return.

## Out of scope / do not do

- Hand-maintaining generated code by editing it directly (regen path must be documented in the committed code's own header area, without referring to this plan).
- Chasing syn dedup as a standalone goal (B3 — upstream-bound; it falls out of B2+B4 or not at all).

## Validation

- Proto tests (including dump-key regression) and fetch/sophon stream tests.
- Workspace check/clippy scoped to proto + girpr.

## Stop / skip conditions

- Stop if a credible drift guard cannot be built with repo-local means; unguarded committed codegen trades build time for silent-drift risk the manifest explicitly chose against.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
