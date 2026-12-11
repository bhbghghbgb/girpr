# D8 — Docs: compact the very long function docs; fix the stale purge-doc claims regardless

- Source: `docs/07-optimization-research.md` lines 731-748 (§4 D8). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): ~100 lines + one correctness-of-docs fix / M / medium (residual-risk content is safety).
- Depends on: independent; coordinate purge-doc pointers with D5/D6 copies if they land first.

## Goal

Target the tail of very long function docs (reusable_verdict, the purge rule trio) by stating each rule once and pointing the repeats, and fix the stale/incorrect purge-doc sentences unconditionally.

## Suggested commits

1. Commit 1 — the stale purge fixes alone (v1-only-manifests claim, dead README heading reference), landable even if compaction is cut.
2. Commit 2 — `reusable_verdict` doc compacted to residual-risk bullets + pointers to the sibling docs it restates.
3. Commit 3 — purge rule trio stated once (+ inline copy folded), cross-doc repeats left to D5/D6-style pointers where they live in README/docs02/REPAIR_FLOW (only touch those if already in flight).

## Implementation plan

- Revalidate the contradictions inside the purge doc itself (its own later lines and the chunk spec contradict the stale sentence) — the fix is evidence-based, not taste.
- Keep the coarse-mtime/clock residual-risk bullets verbatim in substance; they are safety content.

## Out of scope / do not do

- Mass-trimming the 3,563-block doc corpus (only 95 blocks are >=20 lines — target the tail named in the report).
- Letting the stale-sentence fix wait behind compaction debates — Commit 1 is independent.

## Validation

- Doc links resolve; grep proves the stale strings ('only uses {latest Sophon manifest paths} — no dispatcher' class, the nonexistent heading) are gone.

## Stop / skip conditions

- Stop Commit 2/3 compaction for any doc whose long form carries a residual risk not stated elsewhere; Commit 1 proceeds regardless.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
