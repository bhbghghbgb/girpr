# OPTIMIZATION_PLAN — package guide

This directory is a **temporary planning package**. It and
`docs/07-test-run-optimization-research.md` are deleted when the work is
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

- the goal and the boundary (which test cluster is folded, which profile knob
  changes, which fixture stops opening a file),
- the exact report line ranges to read
  (`docs/07-test-run-optimization-research.md:<lines>`),
- guardrails: contracts and invariants that must not change,
- a proposed commit breakdown (one task may be several commits),
- validation guidance and a done condition.

An implementing session is given its task file **by path** plus those specific
report line ranges. It is not given the whole report or the whole package. It
validates every claim against the current tree before editing: if the task is
stale, already done, or blocked, it stops and the task is recorded as skipped.
It may improvise where a better boundary is found; the goal is the measured
optimization, not literal compliance with the proposed commits.

## Ordering and dependencies

Tasks run one at a time in index order. The order keeps small build/gate hygiene
first, then the two large pure-cluster folds, then the deduplication and fixture
work that can depend on them, then the remaining payload cleanup.

- `T01`–`T03` are build, target-tree and gate hygiene. They are logically
  independent but run in index order; `T02` and `T03` both edit the README
  build/test section, so sequential application avoids overlapping hunks.
- `T04` folds the small girsync-cache parsing cluster before the larger girsync
  test work in `T06`.
- `T05` and `T06` split the pure-cluster work by project boundary (capture tools
  vs girpr/girsync). They are the largest tasks and get their own checkpoints.
- `T07` runs after `T05`/`T06`: those folds decide which duplicate cases remain,
  so deduplication must see the final test set.
- `T08` runs after `T06` to avoid concurrent edits to girsync test code.
- `T09` and `T10` are independent; `T10` is last as a small payload cleanup.

If a dependency turns out to be unnecessary, the implementing agent may say so;
the orchestrator records that in `STATE.md` rather than reordering blindly.

## Coverage map

Every finding in the report is assigned once or folded into a combined task.
Assumptions A1–A9 are cross-cutting guardrails, not tasks.

| Finding | Report lines | Task |
| --- | --- | --- |
| F1 (proto build-script rerun) | 113-124 | T01 |
| F2 (target/PDB growth) | 126-143 | T02 |
| F3 (all-features gate builds an empty binary) | 145-159 | T03 |
| F4 (girsync-cache cold loads) | 163-173 | T04 |
| F5 (unmerged pure clusters) | 175-190 | T05 (capture), T06 (girpr/girsync) |
| F6 (duplicated bounded-window mechanics) | 192-202 | T07 |
| F7 (compare fixture redb opens) | 206-222 | T08 |
| F8 (artifact-server manifest cache) | 224-234 | T09 |
| F9 (oversized pure payloads) | 236-246 | T10 |
| F10 (io-profiler target tree) | 248-253 | T02 |
| Explicit non-candidates | 255-273 | none; see below |
| A1, A2 | 38-46, 48-54 | guardrails in T04–T07, T09 |
| A3, A4 | 56-61, 63-70 | guardrails in T01–T03 |
| A5, A6 | 72-76, 78-87 | guardrails in every task |
| A7, A8 | 89-92, 94-97 | guardrails in every task |
| A9 | 99-107 | context; do not create a task |

## Checkpoints

A review-and-fix session runs after each checkpoint, before the next task
starts. Batch size is chosen by **amount of work** so the reviewer is not
overwhelmed: the small hygiene tasks share one checkpoint, each large cluster
fold gets its own, and the medium tests work in two batches.

| Checkpoint | After task | Reviews tasks |
| --- | --- | --- |
| CP1 | T04 | T01–T04 |
| CP2 | T05 | T05 |
| CP3 | T06 | T06 |
| CP4 | T08 | T07–T08 |
| CP5 | T10 | T09–T10 |

A checkpoint may also be inserted early if `STATE.md` shows an unusual amount
of work or a runaway follow-up list. See `ORCHESTRATION.md`.

## Non-candidates — do not create tasks

From report lines 255-273, and treated as standing policy:

- Do not re-add sleeps or "without fail-fast"/"without terminal 404" control
  runs; the report explains why they are absent.
- Do not scale repair/capture fixtures down further.
- Do not share `OnceLock` fixtures across nextest tests, and do not add
  parameterized macros to existing loop tables.
- Do not lower `GIRSYNC_CACHE_SIZE_MIB`.
- Do not re-recommend already-landed work: no-fsync hooks, shared
  tempdir/test-support crates, leaf extraction, `profile.test` tuning, gated
  `bundle_shapes`, or the merged gircap `config`/`select`/`measured_fixture`
  clusters.
- Do not remove wiremock from `crates/loopback-mock` as build hygiene alone
  (A9); re-establish why it was reintroduced first.
- Do not rename or merge any test named in `.config/nextest.toml` overrides
  without updating those filters in the same change.
- The pinned toolchain and `rust-lld` are settled facts (A7), not candidates.

## Rules for every session

1. Validate against the current code before editing; findings are static
   readings and may be stale.
2. Stop and report instead of forcing a task that is blocked, stale, or
   already done.
3. Program policy is a contract: published bytes, `--help` text, exit codes,
   report/golden output, NDJSON/bundle schemas, file-name reservations and
   host-dependent skip visibility must not change silently.
4. Measure before/after; a result on one host is a hypothesis elsewhere (A8).
   Lower concurrency can trade wall time for cumulative time; report both.
5. Suggest follow-ups rather than implementing them unless your session is the
   designated follow-up implementer.
6. Never reference these plan files or the report from code or permanent docs.
