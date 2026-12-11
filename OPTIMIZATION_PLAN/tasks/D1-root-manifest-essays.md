# D1 — Docs: cut root Cargo.toml dependency essays to <=1 line per dep, keeping feature-choice rationale

- Source: `docs/07-optimization-research.md` lines 609-623 (§4 D1). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): ~80-110 of 216 comment lines / M / medium if blind (keep rationale).
- Depends on: after D2; before/with D3 coordination; docs batch.

## Goal

Pointer-ify the root manifest's boundary prose (canonical homes are the crates' own docs) down to at most a line per dependency, while preserving every comment that explains a feature/choice decision.

## Suggested commits

1. One commit per manifest section ([dependencies] / [dev-dependencies] / profiles) so kept-vs-cut rationale reviews section by section.

## Implementation plan

- For each essay, verify the same boundary fact exists in the crate's `lib.rs` or manifest before cutting the root copy (the report names the duplicate pairs).
- Keep-list (feature rationale): the tokio feature-list reasoning (shortened, not deleted), futures-util std-only, atomic-publish, test-support gating, and profile rationales.
- The duplicated tokio rationale appears twice in this file plus in tools/capture — collapse to one home here and let D3 handle the tools copy.

## Out of scope / do not do

- Cutting by line count without verifying the canonical home actually carries the fact.
- Compressing profile rationale that prevents known-bad retunes (see guardrails N7).

## Validation

- `cargo metadata` parses; grep for the report's duplicate template phrases shows the root copies gone; scoped check still green (comments only, but prove the manifest parses in all tools that read it).

## Stop / skip conditions

- Stop on any comment whose fact has no verified canonical home — keep it or first ensure the home carries it (within this task's docs-only scope).

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
