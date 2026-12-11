# B4b — Build: evaluate the remaining single-user macros (thiserror, strum, redundant clap derives)

- Source: `docs/07-optimization-research.md` lines 300-324 (§2 B4 (remaining items)). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): low / M / low-medium.
- Depends on: after B2 for the strum/syn-2 judgement; after B4a.

## Goal

Cherry-pick the remaining B4 items that still pay after B4a/B2: hand-written error impls for the one in-path thiserror user, hand tables for strum enums, and dropping redundant optional clap derives in leaves.

## Suggested commits

1. One commit per landed item (thiserror-for-async-join; strum tables per crate; clap-derive leaf trims), each revertable alone.
2. Skipped items need no commit; return a per-item done/skipped list like R12.

## Implementation plan

- Revalidate users and byte-pinned spellings (log level names are pinned by tests — hand tables must reproduce them exactly).
- Strum watch-out: removing strum_macros does not remove syn 2 while prost-derive lives; after B2/B4a re-derive whether it still pays before landing.
- Clap watch-out: leaf derives are redundant at graph level only because binaries enable clap_derive anyway, and help bytes are trycmd-pinned — update snapshots deliberately if output moves.

## Out of scope / do not do

- Removing thiserror from out-of-path tools users (capture/http/hash) where it costs no girpr build time.
- Any spelling/behaviour drift in enum string forms.

## Validation

- Tests of touched crates (log level spellings, model, async-join errors) and CLI contract tests if clap declarations move.
- Scoped check/clippy per touched crate.

## Stop / skip conditions

- Skip any item whose only saving is a macro crate that other in-graph users immediately re-add.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
