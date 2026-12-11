# D10 — Docs: dedupe docs/05 bridge mechanics against the code docs; fix the two stale spec spots

- Source: `docs/07-optimization-research.md` lines 767-781 (§4 D10). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): ~100-150 (docs05) + ~50 (REPAIR_FLOW prose) / M / medium (one canonical home per fact).
- Depends on: after D5 (README bridge restatement is D5's side); coordinate docs/02 spot with D6.

## Goal

Choose one canonical home per bridge fact between docs/05 and the artifact-server code docs (keeping docs/05's unique cross-tool claim), pointer-ify the loser, and fix the stale filter-sharing and persistent-non-goal sentences.

## Suggested commits

1. Commit 1 — docs/05 §4 mechanics pointer-ified to the code-side home (or the reverse, if revalidation shows the spec is the better home — one direction only, defended in the return).
2. Commit 2 — §2.1 thin-shim + README-bridge restatements collapsed (README side only if D5 has not already).
3. Commit 3 — stale spots: the docs/04 filter/budget-sharing sentence; the docs/02 persistent non-goal only if D6 has not landed it (STATE decides ownership — never both).
4. Commit 4 — REPAIR_FLOW diagrams 1-3 duplication vs README action graph + per-diagram footer boilerplate folded to the global note.

## Implementation plan

- Before cutting either side, verify the keeper actually documents the mechanics (replay-server behaviour, citations) — the report's line map is the checklist, revalidate it.
- Keep docs/05 §1.1 verbatim in substance: it is the unique cross-tool claim.

## Out of scope / do not do

- Keeping both full copies 'for safety' (that is the finding).
- Editing docs/02's non-goal if D6 owns it (check STATE before starting Commit 3).

## Validation

- Links resolve across docs/05, README, REPAIR_FLOW, docs/04; grep shows each mechanic described fully exactly once.

## Stop / skip conditions

- Stop a section if neither home verifies complete — keep the fuller copy and report the gap as a follow-up suggestion.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
