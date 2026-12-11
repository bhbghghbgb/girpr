# D7 — Docs: trim crate //! headers toward a canonical short form, preserving safety content

- Source: `docs/07-optimization-research.md` lines 713-729 (§4 D7). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): ~250-350 lines workspace-wide / L / medium (safety content unique).
- Depends on: before D3 (establishes the canonical home D3 points at); checkpoint with D1.

## Goal

Bring the 41 product-crate `lib.rs` headers toward a canonical short boundary+safety+example form (keeping the log plan doc as the one long home), so boundary facts have one home other docs can point at.

## Suggested commits

1. One commit per crate group (e.g. log/tempdir/proto/root first as the outliers, then the long tail of templated headers), each revertable alone.

## Implementation plan

- Per crate: boundary paragraph stays short; safety/unique content is untouchable — the report's keepers (proto wire-layout byte notes, lock deletion/DoS reasoning, tempdir random-name reasoning) and any equivalent per-crate safety text found while revalidating.
- Log policy stated four ways collapses to the plan doc as canonical with the other three becoming short pointers (D5 removes the README copy from the other side).
- Do not churn already-short headers (report N6 list) — this task targets the templated tail, not uniform rewriting.

## Out of scope / do not do

- Cutting safety content to hit a line target.
- Rewriting the mirrored doctest examples' code (D9 handles only their prose; the pairs are intentional coverage).
- Expanding short headers to match a template.

## Validation

- Workspace check still green (docs compile paths unchanged); grep template phrases (`logic-free`/`acyclic leaf`/`thin shim` class) shows the templated copies gone outside canonical homes.

## Stop / skip conditions

- Stop a crate if its header carries safety or contract content beyond the template — trim only the templated paragraphs and list the keeper facts in the return.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
