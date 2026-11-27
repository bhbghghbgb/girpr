# REFACTOR_PLAN — package guide

This directory is a **temporary planning package**. It and
`docs/10-shared-crate-ownership-findings.md` are deleted when the work is
finished. No code, test, or permanent documentation may reference either. Any
rationale that must survive is written self-contained at its call site.

The report is an **overview of assumptions and findings only** — it does not
order work or group findings into tasks. The task files below are the plans.

## Layout

| File | Role |
| --- | --- |
| `README.md` | This guide: structure, ordering, coverage, checkpoints, rules. |
| `ORCHESTRATION.md` | The orchestration protocol. Read before orchestrating. |
| `STATE.md` | The committed checklist. Single source of truth for progress. |
| `tasks/T##-*.md` | One implementation plan per task. A task file is the only plan an implementing session needs. |

## How a task file is used

A task file contains **only the implementation plan** for that task. It does not
restate the research. It names:

- the goal and the boundary (which crate moves, which prefix changes, which
  dependency edge is removed),
- the exact report line ranges to read
  (`docs/10-shared-crate-ownership-findings.md:<lines>`),
- guardrails: program policy and invariants that must not change,
- a proposed commit breakdown (one task may be several commits),
- validation guidance and a done condition.

An implementing session is given its task file **by path** plus those specific
report line ranges. It is not given the whole report or the whole package. It
validates every claim against the current tree before editing: if the task is
stale, already done, or blocked, it stops and the task is recorded as skipped.
It may improvise where a better boundary is found; the goal is the ownership
consistency, not literal compliance with the proposed commits.

## Ordering and dependencies

Tasks run one at a time in index order. The order keeps the single-project moves
independent, then handles the rename and dependency inversion, then aligns the
permanent docs once the new locations and names are settled.

- `T01` and `T02` are two small girpr-only moves: independent of each other, but
  both before `T04` because `T04` updates the README rows that name them.
- `T03` is the larger girsync-only move: it combines a directory move, a prefix
  rename and the removal of the `girpr-tempdir` edge. It must finish before
  `T04` updates the README and capture-spec inventories.
- `T04` is last so it describes the final tree, not an intermediate one.

If a dependency turns out to be unnecessary, the implementing agent may say so;
the orchestrator records that in `STATE.md` rather than reordering blindly.

## Coverage map

Every finding in the report is assigned once or marked non-candidate. The
assumptions A1–A11 are cross-cutting guardrails, not tasks.

| Finding | Report lines | Task |
| --- | --- | --- |
| F1 (inventory) | 84-123 | T01, T02, T03 for the three mismatches; rest non-candidate |
| F1 row `cache-names` | 94 | T03 |
| F1 row `line-reader` | 105 | T01 |
| F1 row `test-http` | 116 | T02 |
| F2 | 125-147 | T01 |
| F3 | 149-175 | T02 |
| F4 | 177-210 | T03 |
| F5 | 212-231 | non-candidate: these leaves really are shared |
| F6 | 233-247 | non-candidate: inverse direction, follow-up only |
| F7 | 249-274 | T04; the three crates' own overstated headers go with T01–T03 |
| F8 | 276-287 | T03 (rename), T04 (docs); no rename for T01/T02 |
| F9 | 289-313 | non-candidate: precedent and context |
| A3, A4, A5, A7, A10, A11 | 25-36, 37-41, 42-46, 52-54, 70-75, 76-80 | cross-cutting guardrails in every task |
| A2, A6, A8, A9 | 19-24, 47-51, 55-60, 61-69 | context for judging ownership |

## Checkpoints

A review-and-fix session runs after each checkpoint, before the next task
starts. Batch size is chosen by **amount of work** so the reviewer is not
overwhelmed: the two small girpr moves share one checkpoint; the rename plus
dependency inversion gets its own; the docs sweep gets its own.

| Checkpoint | After task | Reviews tasks |
| --- | --- | --- |
| CP1 | T02 | T01–T02 |
| CP2 | T03 | T03 |
| CP3 | T04 | T04 |

A checkpoint may also be inserted early if `STATE.md` shows an unusual amount
of work or a runaway follow-up list. See `ORCHESTRATION.md`.

## Non-candidates — do not create tasks

- **F5**: the other 24 leaves have direct consumers in two or three projects.
  Do not relocate or rename them for ownership reasons.
- **F6**: `app/util-path` and `app/util-ini` are girpr-located crates consumed by
  tools. The report explicitly says these are *not* candidates for the "move a
  shared crate into its owning project" class. A reviewer may propose a
  follow-up; do not implement one inside these tasks.
- **F9**: an earlier cleanup already applied the same rule. It is precedent,
  not work.
- **A8**: comments claiming a crate is "shared" are intent, not evidence.
  Consumer edges are authoritative; do not "fix" prose by adding consumers.

## Rules for every session

1. Validate against the current code before editing; findings are static
   readings and may be stale.
2. Stop and report instead of forcing a task that is blocked or already done.
3. Published bytes are policy: `--help` text, stdout order, exit codes, golden
   snapshots, NDJSON/bundle schemas and file-name reservations are contracts.
4. Suggest follow-ups rather than implementing them unless your session is the
   designated follow-up implementer.
5. Never reference these plan files or the report from code or permanent docs.
