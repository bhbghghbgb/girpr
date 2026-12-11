# B10 — Build: one trial-sized feature-unification trim (exact tracing-subscriber features in girpr-log)

- Source: `docs/07-optimization-research.md` lines 399-412 (§2 B10). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): low / S / low-medium.
- Depends on: coordinate with B9 (the redundant-declaration half lives here); after B4a's tracing trim.

## Goal

Trial declaring exact `tracing-subscriber` features in crates/log so `tracing-log`/`smallvec` leave girpr-only builds — and otherwise leave the by-design multi-member unification alone.

## Suggested commits

1. Single trial commit — exact feature declaration at the leaf (and removal of redundant direct declarations only if the trial proves them redundant in the same breath).

## Implementation plan

- Revalidate the measured baseline first: girpr alone (normal edges) already lacks json/process/test-util/futures-macro per the report — do not 'fix' what is confined to multi-member invocations by design.
- The `--all-features` gate enabling log's optional deps is intended coverage; keep it intact.

## Out of scope / do not do

- Restructuring workspace feature unification, test-support features, or the all-features gate.
- Claiming workspace-build savings from a girpr-only measurement.

## Validation

- `cargo check -p girpr` (the trial's whole claim) plus log-related tests; girpr-only tree before/after in the return.

## Stop / skip conditions

- Stop if log-facade interop breaks under the exact feature set — the report rates this needs a trial check, not a landing at all costs.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
