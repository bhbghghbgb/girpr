# Optimization plan — index

Planning package derived from the optimization research report. It contains no code changes. Delete this whole directory and the report together when orchestration is finished (see ORCHESTRATION.md, final steps); implementation must therefore never reference either.

## How to use this package

1. Orchestrator: read `ORCHESTRATION.md` and `STATE.md` only. Work the checklist in `STATE.md` in order (respecting dependencies), spawning one implementing session per task and one review session per checkpoint. Do not recite the report or this package from memory — pass pointers (task file + report lines) to each session.
2. Implementing session: read the one task file you were pointed at, the report section it cites, and the standing rules. Revalidate against current code first; detailed research is yours.
3. Review session: read the batch's task files + report sections and the batch's commits (identifiers passed at spawn time). Fix or revert bad tasks; recommend follow-ups without implementing them.
4. Anyone replacing the orchestrator: `STATE.md` is the whole persistent state. Start there and at `ORCHESTRATION.md`; prior conversation is not needed and must not be assumed.

## Structure

- `ORCHESTRATION.md` — the orchestration guide: workflow, checkpoints, follow-up handling, warnings sweeps, flaky-test rule, standing context, deletion.
- `STATE.md` — the committed checklist state file (tasks, checkpoints, follow-ups, flaky findings, sweeps, persistent notes). The orchestrator is its only writer, in separate STATE-only commits.
- `GUARDRAILS.md` — do-not-do map from the report's negative findings, including findings that deliberately have no task file.
- `tasks/<ID>-<slug>.md` — one implementation plan per task (multi-commit where the task is large or splittable). Each cites the exact report lines to read.

The report is `docs/07-optimization-research.md` (§0 method/assumptions lines 8-33; §1 runtime R1-R12; §2 build B1-B11; §3 tests T1-T11; §4 docs D1-D11; §5 negative findings lines 794-882; §6 validation notes lines 884-898). Task files cite section line ranges so a session reads only its slice.

## Task index (execution order is in STATE.md; this index is by area)

| Task | Plan file | Depends on | Size |
|---|---|---|---|
| R1 | [tasks/R1-persistent-hotfix-io.md](tasks/R1-persistent-hotfix-io.md) | R3 preferred first (publisher buffer); R7 depends on this | L |
| R2 | [tasks/R2-buffered-download-writes.md](tasks/R2-buffered-download-writes.md) | none (independent of R1; both touch download paths) | M |
| R3 | [tasks/R3-larger-copy-pieces.md](tasks/R3-larger-copy-pieces.md) | none; do before R11 and preferably before R1 | M |
| R4 | [tasks/R4-default-concurrency-product.md](tasks/R4-default-concurrency-product.md) | none; coordinate help/trycmd snapshots within the task | M |
| R5 | [tasks/R5-pathroot-join-allocation.md](tasks/R5-pathroot-join-allocation.md) | none | S |
| R6 | [tasks/R6-contained-join-root-reuse.md](tasks/R6-contained-join-root-reuse.md) | before R7 | S |
| R7 | [tasks/R7-check-only-persistent-parallel.md](tasks/R7-check-only-persistent-parallel.md) | depends on R1 (done first); benefits from R6 | M |
| R8 | [tasks/R8-purge-double-sort.md](tasks/R8-purge-double-sort.md) | none | S |
| R9 | [tasks/R9-fast-resume-snapshot-reuse.md](tasks/R9-fast-resume-snapshot-reuse.md) | none | S |
| R10 | [tasks/R10-plan-clone-range-checks.md](tasks/R10-plan-clone-range-checks.md) | none | M |
| R11 | [tasks/R11-audio-move-byte-compare.md](tasks/R11-audio-move-byte-compare.md) | depends on R3 (piece size first/concurrently) | S |
| R12 | [tasks/R12-minor-cpu-repetitions.md](tasks/R12-minor-cpu-repetitions.md) | none | M |
| B1 | [tasks/B1-reqwest-features.md](tasks/B1-reqwest-features.md) | before B5 re-measurement; own checkpoint | L |
| B2 | [tasks/B2-prost-generated-code.md](tasks/B2-prost-generated-code.md) | B3's syn-2 hope depends on this; own checkpoint (with B4a) | L |
| B4a | [tasks/B4a-async-trait-and-tracing-attrs.md](tasks/B4a-async-trait-and-tracing-attrs.md) | none; checkpoint with B2 | M |
| B4b | [tasks/B4b-remaining-proc-macros.md](tasks/B4b-remaining-proc-macros.md) | after B2 for the strum/syn-2 judgement; after B4a | M |
| B5 | [tasks/B5-duplicate-version-edges.md](tasks/B5-duplicate-version-edges.md) | depends on B1 and B2 (re-measure after them) | M |
| B6 | [tasks/B6-sole-source-parsers.md](tasks/B6-sole-source-parsers.md) | none; last in the build batch | L |
| B7 | [tasks/B7-bench-gate-and-profile.md](tasks/B7-bench-gate-and-profile.md) | none | S |
| B9 | [tasks/B9-small-fry-manifest-trims.md](tasks/B9-small-fry-manifest-trims.md) | after B1/B2/B4a so attribution is clean; coordinate with B10 (no double-claiming the tracing-subscriber item) | M (grouped trials) |
| B10 | [tasks/B10-feature-unification-trial.md](tasks/B10-feature-unification-trial.md) | coordinate with B9 (the redundant-declaration half lives here); after B4a's tracing trim | S |
| T1 | [tasks/T1-girsync-gate-timeout.md](tasks/T1-girsync-gate-timeout.md) | do before T2 (same test file gets regrouped there) | M |
| T2 | [tasks/T2-test-binary-grouping.md](tasks/T2-test-binary-grouping.md) | after T1; own checkpoint | L |
| T3 | [tasks/T3-buffered-sibling-gates.md](tasks/T3-buffered-sibling-gates.md) | none; coordinate style with T4 | M |
| T4 | [tasks/T4-overlap-arrival-gates.md](tasks/T4-overlap-arrival-gates.md) | coordinate style with T3; independent sites | M |
| T5 | [tasks/T5-paused-clock-sleeps.md](tasks/T5-paused-clock-sleeps.md) | none | M |
| T6 | [tasks/T6-cli-contract-in-process.md](tasks/T6-cli-contract-in-process.md) | none (R4 runs later; coordinate snapshots if it lands first) | S |
| T7 | [tasks/T7-mockserver-manifest-length.md](tasks/T7-mockserver-manifest-length.md) | none | S |
| T8 | [tasks/T8-fetch-origin-dedup.md](tasks/T8-fetch-origin-dedup.md) | none | M |
| T9 | [tasks/T9-python-gate-shared-bundle.md](tasks/T9-python-gate-shared-bundle.md) | none | S |
| T10 | [tasks/T10-nextest-terminate-after.md](tasks/T10-nextest-terminate-after.md) | none; last test-config task | S |
| D1 | [tasks/D1-root-manifest-essays.md](tasks/D1-root-manifest-essays.md) | after D2; before/with D3 coordination; docs batch | M |
| D2 | [tasks/D2-verbatim-boilerplate.md](tasks/D2-verbatim-boilerplate.md) | first docs task; before D1/D3/D9 | M (mechanical) |
| D3 | [tasks/D3-manifest-boundary-essays.md](tasks/D3-manifest-boundary-essays.md) | after D2, D1, and D7's canonical-home decision; own checkpoint | L |
| D4 | [tasks/D4-module-maps.md](tasks/D4-module-maps.md) | with D6 coordination (docs/03 overlap — D4 first, D6 must not redo) | M |
| D5 | [tasks/D5-readme-sections.md](tasks/D5-readme-sections.md) | after D1/D7 (canonical homes settled); own checkpoint | L |
| D6 | [tasks/D6-docs03-docs02.md](tasks/D6-docs03-docs02.md) | after D4 (layout pointer already landed); own checkpoint | L |
| D7 | [tasks/D7-crate-doc-headers.md](tasks/D7-crate-doc-headers.md) | before D3 (establishes the canonical home D3 points at); checkpoint with D1 | L |
| D8 | [tasks/D8-long-function-docs.md](tasks/D8-long-function-docs.md) | independent; coordinate purge-doc pointers with D5/D6 copies if they land first | M |
| D9 | [tasks/D9-template-rationales.md](tasks/D9-template-rationales.md) | after D2 (families differ: D2 is manifests, D9 is code docs + README) | M (mechanical) |
| D10 | [tasks/D10-bridge-spec-dedup.md](tasks/D10-bridge-spec-dedup.md) | after D5 (README bridge restatement is D5's side); coordinate docs/02 spot with D6 | M |
| D11 | [tasks/D11-description-fields.md](tasks/D11-description-fields.md) | last; orchestrator may skip via follow-up triage if churn outweighs value | S |

Findings with no task file (deliberate): B3 (observation — resolves via B2+B4a/B4b, see GUARDRAILS.md), B8 (cross-reference to T2), B11/T11 and §5 N1-N7 (negative — do not re-land), D11 has a task file but is explicitly optional/last. §0/§6 of the report are method/validation context, not tasks.

## Suggested checkpoints (detail in STATE.md)

- Checkpoint 1 — quick wins + 30 s test fix: T1, R3, R2, R8
- Checkpoint 2 — persistent hotfix core: R1, R6, R7
- Checkpoint 3 — reqwest trim (large alone): B1
- Checkpoint 4 — prost codegen + macro trim: B2, B4a
- Checkpoint 5 — test grouping (large alone): T2
- Checkpoint 6 — gated/arrival test proofs: T3, T4
- Checkpoint 7 — paused clocks + CLI spawns + fixture start: T5, T6, T7
- Checkpoint 8 — remaining runtime: R11, R9, R10, R12, R5
- Checkpoint 9 — concurrency default decision (alone): R4
- Checkpoint 10 — remaining build + parser investigation: B4b, B5, B7, B9, B10, B6
- Checkpoint 11 — test hygiene remainder: T8, T9, T10
- Checkpoint 12 — mechanical docs: D2, D9
- Checkpoint 13 — stale-doc fixes + module maps: D8, D4
- Checkpoint 14 — manifest essays + crate headers: D1, D7
- Checkpoint 15 — per-crate manifest essays (large alone): D3
- Checkpoint 16 — README sections (large alone): D5
- Checkpoint 17 — spec dedup: D10, D6
- Checkpoint 18 — optional descriptions + final review: D11

Checkpoints are sized by diff/review load, not task count alone: large tasks (B1, B2, T2, D3, D5) or a known decision (R4) checkpoint alone; trivial tasks batch. The orchestrator may insert an earlier checkpoint when a batch's diff grows past comfortable review size, and must record that in STATE.md.

## Standing rules (summary — ORCHESTRATION.md is authoritative)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

