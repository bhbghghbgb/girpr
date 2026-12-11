# D4 — Docs: collapse the three module maps to the README table; fix diagram 21 drift

- Source: `docs/07-optimization-research.md` lines 655-673 (§4 D4). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): ~45 + up to ~70 lines; removes live drift / M / low (docs03) / medium (diagram).
- Depends on: with D6 coordination (docs/03 overlap — D4 first, D6 must not redo).

## Goal

Make README's entry-point table the single module map: docs/03's stale layout becomes a pointer, REPAIR_FLOW's diagram 21 is regenerated correctly or dropped (defended choice), and README's table gains its two missing crate rows.

## Suggested commits

1. Commit 1 — docs/03 layout section replaced by a pointer to the README table (heading-era text corrected insofar as it describes the layout).
2. Commit 2 — diagram 21 regenerated (all nodes defined, production crates present, 'production edges only' claim made true) or removed with its surrounding text adjusted.
3. Commit 3 — README table rows for the omitted production crates.

## Implementation plan

- Re-derive drift against the current workspace member list before editing: which crates each map omits, the undefined diagram node, the heading that predates leaf extraction.
- Regenerate-vs-delete for the diagram is a judgement call the reviewer owns: if kept, it must be verifiably correct against the member list; if dropped, no dangling references may remain.

## Out of scope / do not do

- Maintaining a second/third partial crate list anywhere.
- Redoing in D6 what D4 already pointer-ified (STATE records the hand-off; D6's file says so).

## Validation

- Links/anchors in touched docs resolve; crate lists in touched docs match `cargo metadata` members; grep for omitted crate names now finds them only where intended.

## Stop / skip conditions

- Stop the diagram regeneration half if a correct diagram cannot be produced from the member/dependency graph — dropping it cleanly is the fallback, not a stale diagram.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
