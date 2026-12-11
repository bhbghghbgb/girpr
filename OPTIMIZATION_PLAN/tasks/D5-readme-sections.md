# D5 — Docs: pointer-ify README's Logging and Testing sections, keeping the user contract

- Source: `docs/07-optimization-research.md` lines 675-690 (§4 D5). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): ~200-280 lines / L / medium (verify canonical homes first).
- Depends on: after D1/D7 (canonical homes settled); own checkpoint.

## Goal

Replace README Logging/Testing boundary essays and restated rationales with pointers to their canonical homes (log plan doc, nextest config, leaf docs, docs/05), while keeping every user-contract fact (flags, defaults, commands, unique skip/env behaviour) in README.

## Suggested commits

1. Commit 1 — Logging section pointer-ified (canonical pointer to the log plan doc kept prominent).
2. Commit 2 — Testing section pointer-ified (lint policy, nextest rationale, tempdir policy, bridge restatement).
3. Commit 3 (if not already handled) — the triple-expanded fast-resume contract collapsed to one home with pointers from the repeats.

## Implementation plan

- For every rule proposed for deletion, verify it exists in its canonical home first and list the verified pairs in the return message; unverifiable rules stay.
- Keep-list from the report: flags/defaults/commands lines, unique skip/env facts. These are README's job; everything leaf-mechanism goes pointer-side.
- REPAIR_FLOW's fast-resume expansion is the third copy — coordinate so exactly one home remains canonical (README contract section is the report-implied keeper; confirm before cutting the other copy).

## Out of scope / do not do

- Wholesale section deletion by line target.
- Moving user-contract facts out of README.

## Validation

- README links resolve; grep spot-checks that each deleted rule still exists exactly once (canonical) plus pointers; `cargo metadata` unaffected (docs only) — say so in the return rather than running code gates.

## Stop / skip conditions

- Stop a subsection if its canonical home does not in fact carry the rule — keep the README text and report the missing home as a follow-up suggestion.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
