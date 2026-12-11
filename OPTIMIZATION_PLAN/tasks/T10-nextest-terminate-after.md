# T10 — Tests: bound hung tests with a generous nextest terminate-after

- Source: `docs/07-optimization-research.md` lines 569-585 (§3 T10). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): bounds hangs; no normal-run saving claimed / S / low if generous.
- Depends on: none; last test-config task.

## Goal

Add a `terminate-after` several slow-periods generous — set well above the slowest legitimate hand-run suite (the ~63 s bridge suite class) — so a hung test terminates instead of hanging the run forever.

## Suggested commits

1. Commit 1 — nextest `terminate-after` at a generous multiple, with the in-config rationale comment updated/kept honest.
2. Commit 2 (optional, only if trivial) — `Notify`-based wakeup for the wiremock journal hits-counter polls named in the report. Poll-interval retuning alone is negligible: skip it.

## Implementation plan

- Revalidate slow-timeout behaviour, the 'nothing is killed' comment's original concern, and the slowest legitimate suite duration the bound must clear with headroom.
- Verify the config still parses and selects/runs normally (list + a subset run).

## Out of scope / do not do

- Adding `test-threads` limits (report: not recommended without measurement — ephemeral ports avoid collisions, fewer threads = slower wall).
- A tight terminate bound that can kill legitimate slow suites.

## Validation

- Nextest config validation via a list/subset run; confirm the ignored bridge suite's hand-run path is unaffected by construction (ignored excluded by default).

## Stop / skip conditions

- Stop Commit 2 if the journal notification needs wiremock-internal surgery; Commit 1 stands alone.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
