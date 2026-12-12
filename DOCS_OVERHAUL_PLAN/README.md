# Docs overhaul — implementation plan package

Planning package derived from the docs overhaul research report
(`docs/07-docs-overhaul-research.md`, cited below as "the report"). It contains
no documentation changes itself. Delete this whole directory and the report
together when orchestration is finished (see `ORCHESTRATION.md`, Finish);
implementation must therefore never reference either.

The goal is a complete documentation overhaul of the workspace, including all
projects (`girpr`, `gircap`, `girsync`, plus research/fixtures/test tooling).
A complete rewrite of docs is needed and allowed: do not enforce the current
docs structure or any hierarchy that blocks major changes, and there is no
need to keep any current structure or backwards compatibility. The report's
recommended target (hybrid Option C with Option B's per-tool split, report
lines 115-138) is the starting point to validate in T01, not a cage.

## How to use this package

1. Orchestrator: read `ORCHESTRATION.md` and `STATE.md` only. Work the
   checklist in `STATE.md` in order (respecting dependencies), spawning one
   implementing session per task and one review session per checkpoint. Do
   not recite the report or this package from memory — pass pointers (task
   file + report line ranges + relevant `GUARDRAILS.md` bullets) to each
   session. How sessions are spawned is instructed by the user at
   orchestration time; this package assumes no particular mechanism.
2. Implementing session: read the one task file you were pointed at, the
   report section(s) it cites, and the standing rules. Revalidate every
   claim against current code first; detailed research and validation are
   yours. Improvise where current code proves a better shape than the task
   file proposes — the goal is the overhaul outcome, not literal adherence.
3. Review session: read the batch's task files + report sections and the
   batch's commits (identifiers passed at spawn time, never persisted in
   files). Fix or revert bad tasks; recommend non-blocking follow-ups
   without implementing them.
4. Anyone replacing the orchestrator: `STATE.md` is the whole persistent
   state. Start there and at `ORCHESTRATION.md`; prior conversation is not
   needed and must not be assumed.

## Structure

- `ORCHESTRATION.md` — orchestration guide: workflow, checkpoints,
  follow-ups, warnings sweeps, flaky-test rule, standing context, deletion.
- `STATE.md` — committed checklist state (tasks, checkpoints, follow-ups,
  flaky findings, sweeps, persistent notes). The orchestrator is its only
  writer, in separate STATE-only commits.
- `GUARDRAILS.md` — do-not-churn map from the report's negative findings,
  including findings that deliberately have no task file.
- `tasks/TNN-<slug>.md` — one implementation plan per task (multiple commits
  where the task is large or splittable). Each cites the exact report lines
  to read and contains only that task's plan.

The report sections: §1 assumptions (lines 19-47); §2 inventory + submodule
pins (49-81); §3 target-structure evaluation (83-138); §4 `girpr` findings
G1-G15 (142-335); §4A `gircap` findings (337-549); §5 `girsync` findings
S1-S8 (553-661); §6 research/fixtures/references R1-R6 (665-749);
§7 workspace findings W1-W4 (753-785); §8 open decision (789-798).

## Task index (execution order and checkpoints are in STATE.md)

| Task | Plan file | Depends on | Size |
|---|---|---|---|
| T01 | [tasks/T01-structure-citation-index.md](tasks/T01-structure-citation-index.md) | none; ratifies layout all later tasks follow | M/L |
| T02 | [tasks/T02-girpr-readme-split.md](tasks/T02-girpr-readme-split.md) | T01 | L |
| T03 | [tasks/T03-girpr-single-owner-dedup.md](tasks/T03-girpr-single-owner-dedup.md) | T01, T02 | M |
| T04 | [tasks/T04-girpr-asbuilt-specs.md](tasks/T04-girpr-asbuilt-specs.md) | T01, T02 | L |
| T05 | [tasks/T05-girpr-evidence-chunk-panic.md](tasks/T05-girpr-evidence-chunk-panic.md) | T01, T02 | M |
| T06 | [tasks/T06-repair-flow-atlas.md](tasks/T06-repair-flow-atlas.md) | T01, T03 | M |
| T07 | [tasks/T07-gircap-spec-plan.md](tasks/T07-gircap-spec-plan.md) | T01 | L |
| T08 | [tasks/T08-gircap-schema-owner.md](tasks/T08-gircap-schema-owner.md) | T01 | M |
| T09 | [tasks/T09-gircap-single-owner-dedup.md](tasks/T09-gircap-single-owner-dedup.md) | T01, T07, T08 | L |
| T10 | [tasks/T10-bridge-spec-alignment.md](tasks/T10-bridge-spec-alignment.md) | T01, T09 | S/M |
| T11 | [tasks/T11-gircap-differ-tools.md](tasks/T11-gircap-differ-tools.md) | T01 | M |
| T12 | [tasks/T12-girsync-readme.md](tasks/T12-girsync-readme.md) | T01 | L |
| T13 | [tasks/T13-girsync-design-cachejson.md](tasks/T13-girsync-design-cachejson.md) | T01, T12 | M |
| T14 | [tasks/T14-research-freeze.md](tasks/T14-research-freeze.md) | T01 | L |
| T15 | [tasks/T15-fixtures-io-profile.md](tasks/T15-fixtures-io-profile.md) | T01, T14 | S/M |
| T16 | [tasks/T16-reference-citations.md](tasks/T16-reference-citations.md) | T01, T05, T07 | L |
| T17 | [tasks/T17-crate-headers-manifests.md](tasks/T17-crate-headers-manifests.md) | T02, T07, T13 | M/L |
| T18 | [tasks/T18-volatile-sweep.md](tasks/T18-volatile-sweep.md) | T02, T07-T13, T17 | M |
| T19 | [tasks/T19-anchors-links.md](tasks/T19-anchors-links.md) | T01-T18 moves/edits landed | M/L |
| T20 | [tasks/T20-index-final-polish.md](tasks/T20-index-final-polish.md) | all prior | S/M |

Findings with no dedicated task file (deliberate): every negative finding
(labeled "accurate — do not churn" in the report) lives in `GUARDRAILS.md`;
report §0/§2/§7 are method/inventory/synthesis context, not tasks. Every
non-negative finding (G, C-A/B/C/D/E, S, R, W) maps to exactly one primary
task above; secondary coordination is noted in the task files. The mapping
is a planning aid only — implementing sessions revalidate and may report a
finding stale (stop/skip rule in each task file).

## Suggested checkpoints (detail in STATE.md)

CP1 T01 alone (layout/citation decision — everything rests on it) ·
CP2 T02 alone (README split) · CP3 T03 · CP4 T04 alone (two as-built
rewrites) · CP5 T05+T06 · CP6 T07 alone · CP7 T08 · CP8 T09 alone
(dedup web) · CP9 T10+T11 · CP10 T12 alone · CP11 T13 · CP12 T14 alone
(freeze/moves/deletions) · CP13 T15 · CP14 T16 alone (citation proofing) ·
CP15 T17 · CP16 T18 · CP17 T19 alone (anchor/link sweep) · CP18 T20 +
final review.

Checkpoints are sized by review load: large tasks (T02, T04, T07, T09,
T12, T14, T16) checkpoint alone; small companions may batch. The
orchestrator may insert an earlier checkpoint when a batch's diff grows
past comfortable review size, and must record that in `STATE.md`.

## Standing rules (summary — ORCHESTRATION.md and each task file are authoritative)

- Complete rewrite is allowed and expected: no obligation to keep current
  structure, hierarchy, filenames, or backwards compatibility where a better
  shape serves the goal.
- Separate docs for users and docs for dev/agents. User docs need not be
  dumbed down: the tools projects are explicitly dev tools for the main
  projects, so their manuals may be technical.
- Do not write volatile content into living docs where unnecessary (test
  counts, line numbers, before/after results of optimizations/changes,
  counts, dates, current-version claims). Exceptions only where necessary,
  e.g. a dated example such as a live API result. Living contracts name the
  constant/symbol/selector instead of restating its value.
- When referring to specific referenced (reference-project) sources, always
  use a specific commit hash — with line numbers where a focused scope is
  wanted — and a GitHub link as the source. For this repo's own code, prefer
  symbol + targeted lookup over line numbers.
- One owner per contract: state a fact in full once; every other mention is
  a pointer. Generated/pinned surfaces (`--help` via trycmd, exit table)
  own their values.
- Implementation must not reference this plan directory or the report (no
  paths, task ids, or finding ids in code, comments, docs, tests, or
  manifest comments). Both are deleted when orchestration ends. Commit
  messages: keep them free of plan references too.
- Validate against current code before changing anything. If a premise is
  stale or cannot land safely, stop, make no commits for that task (or for
  the affected part), and return the evidence — the orchestrator marks it
  skipped.
- Never run the built girpr binary with the repo root (or `.`) as
  `--game-path` — fresh temp directory only, `git status` before/after;
  if game artifacts unexpectedly appear at the repo root, stop the writer
  and record it in `STATE.md` instead of proceeding.
- Run the repo gate appropriate to the touch (scoped check/clippy/nextest
  for touched crates; workspace gate when workspace-wide) and state exactly
  what was run. A docs-only task says so instead of running code gates.
