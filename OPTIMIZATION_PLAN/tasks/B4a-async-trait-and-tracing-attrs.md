# B4a — Build: drop async-trait and the unused tracing `attributes` feature from girpr builds

- Source: `docs/07-optimization-research.md` lines 300-324 (§2 B4 (first two items)). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): low each, independently landable / M / low-medium.
- Depends on: none; checkpoint with B2.

## Goal

Remove two single-user proc-macro/feature drags from the shipped graph: hand-roll the one `Sleep` trait use of async-trait, and trim tracing defaults so `tracing-attributes` only compiles where actually used (girsync).

## Suggested commits

1. Commit 1 — async-trait removal in crates/retry via a `Pin<Box<dyn Future + Send>>` alias (or equivalent), checked at fetch/capture call sites for dyn-compatibility.
2. Commit 2 — tracing workspace trim (`default-features = false`, `features = ['std']`) with `attributes` re-enabled only in girsync. Separate so log-facade interop fallout reverts alone.

## Implementation plan

- Revalidate the single async-trait user and the `#[tracing::instrument]` sites (girsync only per the report; product code uses the `.instrument(span)` method).
- Prove with a girpr-only tree/check that tracing-attributes is gone from that invocation after Commit 2, and still present where girsync needs it.

## Out of scope / do not do

- Removing async-trait/thiserror/strum beyond these two items (that is B4b).
- Changing log facade behaviour (interoperability is the risk to test, not a feature to redesign).

## Validation

- Retry tests; girsync check/tests; girpr check/clippy.
- Feature-resolution evidence (before/after) in the return message.

## Stop / skip conditions

- Stop Commit 2 if log-facade interop breaks in a way that needs design work beyond the feature declaration.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
