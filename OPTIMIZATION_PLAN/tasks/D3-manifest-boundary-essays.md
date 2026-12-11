# D3 — Docs: cut per-crate Cargo.toml boundary essays (gircap 87-line header is the worst case)

- Source: `docs/07-optimization-research.md` lines 639-653 (§4 D3). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): ~60-70 lines in tools/capture alone; ~200 total with tools / L / medium (keep feature-choice comments).
- Depends on: after D2, D1, and D7's canonical-home decision; own checkpoint.

## Goal

Strip the 'leaf owns X / caller keeps its own Y' boundary restatement from per-crate manifest essays (app/fetch, test-fixtures, log, util-path, and the extreme tools/capture header + per-dep repeats), keeping only comments that explain feature/optional/default-features choices.

## Suggested commits

1. One commit per file (or per small file group for the zero/low-comment manifests — those need nothing), largest first: tools/capture, app/fetch, then the rest.

## Implementation plan

- Verify each cut fact lives in the crate's `lib.rs` boundary doc (D7's canonical home) before removing the manifest copy; files where `lib.rs` lacks the fact get the pointer treatment per the report, not silent loss.
- Keep-list: comments explaining feature/optional/default-features selections (report examples) stay even when adjacent boundary prose goes.
- The tools/capture boundaries currently repeat in four homes (header, per-dep, lib.rs, spec §2) — collapse the manifest copies; do not edit the spec's own statements beyond dead pointers (that is D10 territory).

## Out of scope / do not do

- Cutting feature-choice rationale by line-count pressure.
- Touching zero/low-comment manifests the report classes as already compact (guardrail N6).

## Validation

- All touched manifests parse (`cargo metadata` root + tools); template-phrase greps (`keeps its own` class) show the manifest copies gone.

## Stop / skip conditions

- Stop a file if its essays carry manifest-local facts with no canonical home — keep those lines and list them in the return.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
