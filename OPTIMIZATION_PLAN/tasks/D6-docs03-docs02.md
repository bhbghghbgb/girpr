# D6 — Docs: pointer-ify docs/03 section by section and de-duplicate docs/02 against README/model

- Source: `docs/07-optimization-research.md` lines 692-711 (§4 D6). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): ~150-200 (docs03) + ~40-60 (docs02) / L / medium-high if wholesale.
- Depends on: after D4 (layout pointer already landed); own checkpoint.

## Goal

Convert docs/03 from plan-era restatement to a thin pointer document (keeping its unique keepers) and remove docs/02's restated exit/default/constant tables in favour of README/model — fixing the stale persistent non-goal on the way. The docs/02 core procedure stays untouched.

## Suggested commits

1. One commit per docs/03 section (CLI / flow diagrams / persistent) so each can revert alone.
2. Separate commit(s) for docs/02: exit/default tables, §0 constants, disk-argument section, and the stale non-goal line.

## Implementation plan

- Section-by-section: verify each restated fact's canonical home (README tables, REPAIR_FLOW diagrams, docs/01, docs/04) before pointer-ifying; unique keepers stay — docs/03's not-implemented table and crate table, docs/02's procedure section.
- Fix staleness in passing: the single-binary heading claim, docs/02's 'persistent revisions not implemented' non-goal contradicted by its own later text and the shipped tier.
- D4 already pointer-ified the layout section — build on that, do not redo it.

## Out of scope / do not do

- Wholesale rewrite in one commit (the report's medium-high risk is exactly this).
- Editing docs/02's core algorithm procedure.
- Deleting a rationale whose only home is docs/03 (check §7 material against docs/01/docs/04/README before cutting).

## Validation

- Links resolve in both files; grep shows restated tables replaced by pointers; a reader following each pointer lands on the fact (spot-check every pointer in the return).

## Stop / skip conditions

- Stop any section whose facts lack a canonical home; pointer-ify the rest and list the keeper section in the return for the reviewer.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
