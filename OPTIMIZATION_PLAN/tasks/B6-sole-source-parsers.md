# B6 — Build (investigate-gated): globset / rust-ini stacks — semantic suites first, replacement only on proof

- Source: `docs/07-optimization-research.md` lines 340-351 (§2 B6). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): medium/low-medium if replaced; low confidence / L / high (glob) / medium-high (ini).
- Depends on: none; last in the build batch.

## Goal

Decide, with evidence, whether the sole-source heavy parser stacks (globset's regex stack; rust-ini's ordered-multimap stack) can be replaced — gated on dedicated semantic test suites that pin current behaviour first. A well-evidenced 'do not replace' is a successful outcome of this task.

## Suggested commits

1. Commit(s) 1..n — semantic suites pinning glob/filter behaviour (including error wording) and config.ini compatibility, landed only if they faithfully pass against current code.
2. Replacement commit(s) only after the suites exist and pass on both implementations. If the suites cannot be made faithful/complete, stop before replacement.

## Implementation plan

- Revalidate usage and user-facing surfaces: filter compile path and error wording (glob), config.ini parsing compatibility (rust-ini).
- Build the suites from the crates' current contracts and callers' expectations, not from a replacement's convenience.
- The reviewer decides whether suites landed without replacement are kept (they may be valuable alone) or dropped — return that question explicitly.

## Out of scope / do not do

- Replacing url/icu (not actionable while reqwest is used — report negative).
- Landing a replacement against thin tests, or changing error wording as a side effect.

## Validation

- The new suites against current code; then against any replacement; filter/util-ini tests.
- Scoped check/clippy.

## Stop / skip conditions

- Stop before replacement if suite coverage of edge/error semantics is incomplete. Expectation-setting: 'investigated, suites landed/skipped, replacement rejected with reasons' is a complete return.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
