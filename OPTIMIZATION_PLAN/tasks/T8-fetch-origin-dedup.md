# T8 — Tests: dedupe the triplicated stalled-headers origin inside girpr-fetch tests only

- Source: `docs/07-optimization-research.md` lines 537-555 (§3 T8 (safe subset only)). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): maintenance only; no runtime win claimed / M / high for broad unification — scoped subset is low.
- Depends on: none.

## Goal

Collapse the three copies of `stalled_headers_origin` (and sibling dribble/stalled origins where they genuinely coincide) inside girpr-fetch's tests into one shared test helper — the only safe slice of T8.

## Suggested commits

1. Single commit — one shared origin helper for girpr-fetch tests, all three call sites rewired.

## Implementation plan

- Revalidate the three implementations line by line (headers stalled at the same point? same malformed responses?) before deduping; near-identical is not identical.
- Hard scope fence from the report/B11: wiremock vs axum vs hand-rolled TCP stacks have deliberately distinct contracts, and raw sockets are required for malformed Content-Length cases. None of that unification is in this task.

## Out of scope / do not do

- Unifying loopback stacks across crates, or moving raw-socket origins onto a framework server.
- Deduping origins whose malformed-response behaviour differs.

## Validation

- Full girpr-fetch test suite (all three former copy sites exercised through the shared helper).

## Stop / skip conditions

- Stop if the three copies differ in any behaviour a test relies on; then the correct return is 'not duplicates', with the differing lines cited.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
