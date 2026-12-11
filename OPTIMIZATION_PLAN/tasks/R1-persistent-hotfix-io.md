# R1 — Persistent hotfix path: stop re-reading/re-hashing up to 4x and copying before publish

- Source: `docs/07-optimization-research.md` lines 39-63 (§1 R1). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): high — report's largest runtime saving / L / medium.
- Depends on: R3 preferred first (publisher buffer); R7 depends on this.

## Goal

Cut the redundant full-file reads/hashes and the copy in the persistent hotfix path so a repaired asset costs roughly one read/hash on the intact path and drops at least one read and one write on the corrupt-present path.

## Suggested commits

1. Commit 1 — single-digest observation: compute only the preferred digest (or reuse the first intact-check result) instead of dual-hashing on every check.
2. Commit 2 — publish the fetched temp directly (rename within the target parent, following the audio-move precedent) instead of copy into the atomic publisher's second temp + verification re-read. Keep this separable so it can be reverted alone if replace semantics misbehave.

## Implementation plan

- Revalidate against current code: both `hotfix_is_intact` call sites and the reservation ordering that is why the first exists, `observe_file`/`DIGEST_ALGOS`, the digest gate (XXH64 if row hash present else MD5), `download_hotfix` charge/refund hook ordering, `verify_path`, and the fetched temp's location in the target parent.
- Preserve `--max-download-bytes` semantics: an already-intact file must not trip the cap because a check was dropped.
- Preserve Windows replace-existing atomic-publish semantics; if direct rename cannot guarantee them, land only Commit 1 and report the remainder as a follow-up suggestion for the reviewer.
- Re-check the arithmetic (reads/writes of size S) on the present-corrupt, present-intact, and absent paths after the change.

## Out of scope / do not do

- Reworking the download sink buffering (R2) or the check-only dispatch (R7); those are separate tasks.
- Weakening corruption detection to save the reads.

## Validation

- Existing persistent/fetch tests plus repair persistent integration tests.
- Targeted cases: present-but-corrupt asset is repaired; present-intact asset is not re-downloaded and does not trip `--max-download-bytes`; absent asset downloads and publishes.
- Scoped clippy/check for touched crates per the repo gate in README's Testing section.

## Stop / skip conditions

- Stop the publish-by-rename part if charge/refund ordering or atomic replace cannot be preserved; ship the digest part or return the task as skipped with the blocker stated.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
