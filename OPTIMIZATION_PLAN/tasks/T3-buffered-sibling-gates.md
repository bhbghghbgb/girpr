# T3 — Tests: replace scripted 1.5 s delays + quiescence polling with gated replies

- Source: `docs/07-optimization-research.md` lines 475-485 (§3 T3). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): ~1.75 s + 0.25 s per run / M / medium (the quiescence is the proof).
- Depends on: none; coordinate style with T4.

## Goal

Remove the fixed-delay-plus-polling shape from the two 'buffered sibling' tests by gating the slow reply on observation (the manifest test's existing slow-gate shape), keeping the no-early-release proof honest.

## Suggested commits

1. Commit 1 — patch-stream buffered-sibling test: gated reply released on observation instead of 1500 ms scripted delay + 1 ms polls + 50x5 ms sleeps.
2. Commit 2 — manifest-phase twin likewise.

## Implementation plan

- Revalidate what each test actually proves (no early release of the sibling) and design the gate so that proof is state-based (not-yet-released at observation point), not time-based.
- Shortening the quiescence window is trading flake risk, not a fix — the gate must make the window unnecessary, not smaller.

## Out of scope / do not do

- Just shrinking the sleeps.
- Touching the wiremock `set_delay` machinery beyond what the gate needs.

## Validation

- Targeted tests run repeatedly (loop the two tests) to hunt introduced flakiness; any flake found goes through the standing flaky-test rule.

## Stop / skip conditions

- Stop a site if a state-based proof cannot replace the time-based one without weakening the assertion.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
