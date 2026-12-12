# Test optimization — implementation plan package

Planning package derived from the test optimization research report
(`docs/test-optimization-research.md`, cited below as "the report"). It
contains no optimization changes itself. Delete this whole directory and
the report together when orchestration is finished (see
`ORCHESTRATION.md`, Finish); implementation must therefore never reference
either.

The goal is to optimize the tests across the whole workspace (`girpr` and
its leaves, `gircap`, `girsync`, `cache-json`, and the standalone bench /
manual-test / I/O-profile packages): reduce build time when a change
occurs, improve test run time, and reduce resource usage during tests —
especially disk traffic on an HDD host, where the repository, `target/`,
and the temp directory may all live on the same spindle. Speedups in the
report are hypotheses to validate by timing the affected gate before and
after each change; counts in it are measured, timings are not. The
report's suggested validation order (report lines 468-481) is the
starting order, not a cage: implementing sessions revalidate against
current code and may improvise a better shape.

## How to use this package

1. Orchestrator: read `ORCHESTRATION.md` and `STATE.md` only. Work the
   checklist in `STATE.md` in order (respecting dependencies), spawning
   one implementing session per task and one review session per
   checkpoint. Do not recite the report or this package from memory —
   pass pointers (task file + report line ranges + relevant
   `GUARDRAILS.md` bullets) to each session. How sessions are spawned is
   instructed by the user at orchestration time; this package assumes no
   particular mechanism.
2. Implementing session: read the one task file you were pointed at, the
   report section(s) it cites, and the standing rules. Revalidate every
   claim against current code first; detailed research, measurement, and
   validation are yours. Improvise where current code proves a better
   shape than the task file proposes — the goal is the optimization
   outcome, not literal adherence. If the premise is stale or trouble
   arises, stop and return the evidence — the task is skipped, not
   forced.
3. Review session: read the batch's task files + report sections and the
   batch's commits (identifiers passed at spawn time, never persisted in
   files). Fix or revert bad tasks; recommend non-blocking follow-ups
   without implementing them.
4. Anyone replacing the orchestrator: `STATE.md` is the whole persistent
   state. Start there and at `ORCHESTRATION.md`; prior conversation is
   not needed and must not be assumed.

## Structure

- `ORCHESTRATION.md` — orchestration guide: workflow, checkpoints,
  follow-ups, warnings sweeps, flaky-test rule, standing context,
  deletion.
- `STATE.md` — committed checklist state (tasks, checkpoints, follow-ups,
  flaky findings, sweeps, persistent notes). The orchestrator is its only
  writer, in separate STATE-only commits.
- `GUARDRAILS.md` — do-not-churn map from the report's negative findings,
  including findings that deliberately have no task file.
- `tasks/TNN-<slug>.md` — one implementation plan per task (multiple
  commits where the task is large, splittable, or experimental). Each
  cites the exact report lines to read and contains only that task's
  plan.

Report map: method and assumptions (lines 16-35); F1 gate compiles three
times (39-68); F2 standalone duplicate targets (70-94); F3 `target` copy
accumulation (96-115); F4 test-binary/root merges (117-141); F5 nextest
parallelism (143-164); F6 fixture redb commits (166-190); F7 fast-resume
durability seam (192-222); F8 girsync file-cache cases (224-250); F9
cache backup-publish flush (252-268); F10 `TempDir` syscalls (270-293);
F11 fixture-writer parents (295-314); F12 fetch deadline wall-clock
(316-342); F13 bench fixture rebuilds (344-361); F14 duplicate test-only
dependency versions (363-387); negative findings (389-466); suggested
validation order (468-481).

## Task index (execution order and checkpoints are in STATE.md)

| Task | Plan file | Depends on | Size |
|---|---|---|---|
| T01 | [tasks/T01-gate-command-shape.md](tasks/T01-gate-command-shape.md) | none; ratifies the gate shape later sweeps use | S/M |
| T02 | [tasks/T02-shared-target-dir.md](tasks/T02-shared-target-dir.md) | T01 | M |
| T03 | [tasks/T03-girsync-mem-backend-audit.md](tasks/T03-girsync-mem-backend-audit.md) | T01 | L |
| T04 | [tasks/T04-girsync-publish-flush.md](tasks/T04-girsync-publish-flush.md) | T03 | S/M, conditional |
| T05 | [tasks/T05-fixture-redb-durability.md](tasks/T05-fixture-redb-durability.md) | T01 | M |
| T06 | [tasks/T06-target-copy-cleanup-wiring.md](tasks/T06-target-copy-cleanup-wiring.md) | T01 | S/M |
| T07 | [tasks/T07-tempdir-root-and-drop.md](tasks/T07-tempdir-root-and-drop.md) | T01 | S/M |
| T08 | [tasks/T08-fixture-writer-parents.md](tasks/T08-fixture-writer-parents.md) | T07 | S, measure first |
| T09 | [tasks/T09-girsync-test-roots-merge.md](tasks/T09-girsync-test-roots-merge.md) | T01; after T03 preferred | M, experiment |
| T10 | [tasks/T10-gircap-test-roots-merge.md](tasks/T10-gircap-test-roots-merge.md) | T01 | M, experiment |
| T11 | [tasks/T11-nextest-parallelism.md](tasks/T11-nextest-parallelism.md) | T09, T10 dispositions | M, experiment |
| T12 | [tasks/T12-paused-clock-deadlines.md](tasks/T12-paused-clock-deadlines.md) | T01 | M, experiment |
| T13 | [tasks/T13-fast-resume-test-seam.md](tasks/T13-fast-resume-test-seam.md) | T05 pattern if landed (non-blocking) | M/L, experiment |
| T14 | [tasks/T14-bench-fixture-reuse.md](tasks/T14-bench-fixture-reuse.md) | T02 | S/M, low priority |
| T15 | [tasks/T15-trycmd-removal.md](tasks/T15-trycmd-removal.md) | T01 | M, low priority |
| T16 | [tasks/T16-mock-stack-unification.md](tasks/T16-mock-stack-unification.md) | T15 disposition; area forced or measured benefit | L, conditional |

Findings with no dedicated task file (deliberate): every negative finding
(report lines 389-466) lives in `GUARDRAILS.md`; report method and
suggested-validation-order sections are context, not tasks. Every
non-negative finding (F1-F14) maps to at least one task above; F4 and F14
split into two tasks each so one half can land or be skipped without
dragging the other. The mapping is a planning aid only — implementing
sessions revalidate and may report a finding stale (stop/skip rule in
each task file).

## Suggested checkpoints (detail in STATE.md)

CP1 T01 alone (gate shape — sweeps and later timings rest on it) ·
CP2 T02 alone (shared target dir) · CP3 T03 alone (per-case audit) ·
CP4 T04 (conditional publish seam) · CP5 T05 alone (fixture durability
sweep) · CP6 T06 · CP7 T07+T08 (same crate) · CP8 T09 alone (merge
experiment) · CP9 T10 alone (merge experiment) · CP10 T11 alone
(parallelism pin decision) · CP11 T12 · CP12 T13 alone (durability seam
design) · CP13 T14 · CP14 T15 · CP15 T16 + final review.

Checkpoints are sized by review load: experiments and design decisions
checkpoint alone; small companions in the same crate may batch. The
orchestrator may insert an earlier checkpoint when a batch's diff grows
past comfortable review size, and must record that in `STATE.md`.

## Standing rules (summary — ORCHESTRATION.md and each task file are authoritative)

- Goal over plan: less build time on change, less test run time, less
  resource use in tests — especially HDD traffic. Improvise where current
  code proves a better shape; deviations are surfaced to the reviewer.
- Validate against current code before changing anything, and time the
  affected gate before and after on the same host/session. If a premise
  is stale, a measurement does not support the change, or it cannot land
  safely, stop, make no commits for that task (or part), and return the
  evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as
  `--game-path` — fresh temp directory only, `git status` before/after;
  if game artifacts unexpectedly appear at the repo root, stop the
  writer and record it in `STATE.md` instead of proceeding.
- File/line citations belong only in temporary report/plan files, never
  in retained documentation. Retained docs cite this repository's own
  code by symbol plus targeted lookup, do not write volatile content
  (counts, timings, before/after results) where unnecessary, and cite
  referenced projects only with a specific commit hash (with line numbers
  where a focused scope is wanted) and a GitHub link — see
  `docs/README.md`, "Citing code".
- Implementation must not reference this plan directory or the report (no
  paths, task ids, or finding ids in code, comments, docs, tests,
  scripts, or manifest comments — the existing rationale stands on its
  own). Both are deleted when orchestration ends. Commit messages: keep
  them free of plan references too.
- Production contracts are not test optimizations: durability pins,
  publish atomicity, pinned test-root names, and exit/output contracts
  stay unless a task file explicitly scopes a test-only seam around them.
- Run the repo gate appropriate to the touch (scoped check/clippy/nextest
  for touched crates; the documented workspace gate when workspace-wide)
  and state exactly what was run. Timing numbers belong in a session's
  return to the orchestrator/reviewer, not in committed files or
  retained docs.
