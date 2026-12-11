# R5 — PathRoot::join: make the stale-ancestor check allocation-free, without weakening it

- Source: `docs/07-optimization-research.md` lines 114-128 (§1 R5). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): low benefit, high care / S / high if the check is weakened; low for allocation shape only.
- Depends on: none.

## Goal

Remove the per-join `Vec<PathBuf>` of cloned prefixes in the cached-parent stale check via an incremental prefix walk, with byte-identical security semantics.

## Suggested commits

1. Single commit — allocation-free stale check (incremental walk instead of collecting clones). Leaf canonicalization and its extra metadata call stay as-is.

## Implementation plan

- Revalidate `cached_parent_is_stale`, the per-join leaf canonicalize, and every `resolve_rel` caller class (scan/check/repair/disk-plan).
- The stale re-check is a deliberate symlink-swap defence: every ancestor component must still be re-validated per cache hit, in the same order, with the same failure outcome.

## Out of scope / do not do

- Removing or caching across calls the stale check, or caching leaf resolutions per phase (the report's larger, riskier variant) — out of scope for this task.
- Any change to canonicalization results.

## Validation

- util-path path tests, explicitly including symlink-swap/stale cases if present; add one if the stale path lacks coverage.
- Scoped check/clippy.

## Stop / skip conditions

- Stop if an allocation-free walk cannot reproduce the exact check order/semantics; keep the allocating version rather than a weaker check.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
