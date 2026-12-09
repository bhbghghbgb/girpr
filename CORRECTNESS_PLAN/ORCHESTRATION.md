# Orchestration guide

How the orchestrator sequences the correctness work in `CORRECTNESS_PLAN/`.
The orchestrator is a coordinator only: it does not research the code,
write fixes, or recite the plan/report. It dispatches sessions, keeps
`STATE.md` current, and protects its own context.

This guide deliberately says nothing about *how* sessions are spawned.
Use whatever mechanism the operator in charge provides. Never record the
mechanism, session identifiers, timestamps, machine-local paths, or change
history anywhere in this package (see §8).

## 1. Files and roles

- `docs/07-correctness-research.md` — evidence base (findings only, no plan).
  Deleted at the end together with this directory; never reference it from
  retained code, comments, tests or docs meanwhile.
- `tasks/NN-*.md` — one implementation plan per task; a task may be several
  commits. Read by the implementing session, excerpted by the orchestrator.
- `STATE.md` — committed checklist. The orchestrator is its only writer
  during orchestration. Every state change is its own commit touching only
  `STATE.md` (plus, at the very end, the deletion commit in §9).
- Sessions: **implementing** (one task), **review** (one checkpoint batch),
  **sweep** (build/clippy warnings; flaky-test investigation). How a session
  is started is the operator's business, not this guide's.

## 2. Context discipline (load-bearing)

- The orchestrator must **not** preload or recite the report or the task
  files into its own context. It works from `STATE.md`, the index in
  `README.md`, and short dispatch summaries it collects.
- A dispatch brief contains only what that session needs:
  - the task file path (implementing sessions read the file themselves);
  - the relevant report excerpt (the finding text for that task's IDs —
    line ranges are printed in each task file under "Report");
  - the relevant "Negative findings" excerpt named in the task file, as
    do-not-break guardrails;
  - the constraints in §4 that apply to the session kind.
- Review briefs additionally carry the commits/range under review, as
  produced by the work being reviewed. The orchestrator passes identifiers
  at dispatch time only; it does not persist them in `STATE.md` (§8).

## 3. State machine

Task states in `STATE.md`:

- `pending` — not started.
- `pending review` — implementing session finished; waiting for its
  checkpoint review. Set by the orchestrator in a **separate commit**
  immediately after collecting the implementing session's summary, before
  dispatching anything else.
- `done` — reviewed and accepted (reviewer may have fixed it in place).
- `reverted` — reviewed and reverted; reason recorded in one line.
- `skipped` — implementing session validated the finding as stale, already
  fixed, or not applicable; one-line reason recorded. A skip decided by the
  implementing session is confirmed at the checkpoint review like any other
  outcome; the reviewer may resurrect it by fixing instead.
- `blocked` — a decision point the task could not resolve (§6). The
  orchestrator records the question as a follow-up and moves on; it does
  not stall the sequence unless the blocked task is on the critical path
  of later tasks (task files note dependencies where they exist).

Checkpoint states: `pending`, `reviewing`, `done`.

Follow-ups (§6) live in `STATE.md` with their own `open` / `triaged` /
`dropped` / `done` states. A follow-up that is taken up becomes ordinary
work: either a new task file appended to `tasks/` (numbered after the last
existing task, with a `STATE.md` row added in the same commit) or a
dispatched implementing session briefed directly from the follow-up text
for small items. Prefer a task file when the follow-up is more than a
trivial fix.

## 4. Session briefs

### 4.1 Implementing session (one task, strictly one)

Brief contents:

1. Goal: improve correctness for this task; fix, edge-case patch, behaviour
   -pinning tests, and doc sync are all in scope. Deviation from the
   sketched steps is allowed when validation supports it — explain why.
2. Read the task file at the given path, and the report excerpt supplied.
   Validate every claim against the current code first (report line numbers
   are from an older checkout). Reproduce/probe before fixing where the
   task asks for it.
3. **Stop conditions.** If the finding is already fixed, stale, or cannot be
   reproduced/validated: stop, change nothing, and report that with the
   evidence. If a decision point in the task cannot be resolved from the
   repo's contracts (README machine contracts, existing tests, documented
   limitations): stop on that sub-item, finish the rest if separable, and
   report the open question clearly. The orchestrator records skips/blocks;
   the session does not edit `STATE.md`.
4. Suggest follow-ups freely, but a follow-up is a *suggestion to the
   orchestrator*, clearly separated in the session's final summary from
   work actually done. Do not implement follow-ups in the same session.
5. Constraints:
   - No references to this plan, the report, task numbers or finding IDs in
     code, comments, tests, commit messages or surviving docs. Name the
     defect, not its origin.
   - Run the affected suites with `cargo nextest` and clippy on touched
     crates; report exactly what was run and the result. A suite that was
     already failing before the change is reported as such, with evidence,
     not silently absorbed.
   - Keep commits scoped to the task; one concern per commit is preferred
     where the task file suggests a split.
   - Do not touch `STATE.md`, other task files, or unrelated untracked
     files in the worktree.
6. Final summary format: outcome per finding (fixed / pinned / documented /
   stale-skipped / blocked-on-decision), commits made, deviations from the
   task sketch with reasons, tests run, suggested follow-ups.

### 4.2 Review session (one checkpoint batch)

Brief contents: the checkpoint's task list, each task file path, the
relevant report excerpts, the negative-findings guardrails, and the commits
under review.

Mandate — fix or revert, nothing more:

- Review each task's commits against (a) the finding, (b) the current code,
  (c) the negative findings for that area, and (d) the tests added.
- **Fix** defects in the batch directly (small, targeted commits on top).
- **Revert** a task whose change is wrong, unsafe, or unfixable within the
  review session; record a one-line reason for `STATE.md`.
- Confirm or overturn `skipped` outcomes from implementing sessions.
- Recommend non-blocking follow-ups, but **do not implement them**. The
  orchestrator records them in `STATE.md`.
- A review session does not start new tasks, widen scope, or refactor
  beyond fixing the batch.

### 4.3 Sweep session (warnings / flakes)

- Build + clippy warning sweep over the workspace (product and tools):
  fix warnings found, in small commits grouped by crate/concern; if a
  warning's proper fix is not obvious or is risky, record it as a
  follow-up instead of forcing it.
- Flaky test found by any session: investigate and fix it independently,
  even if it predates this orchestration. It is never waved through as
  "known flaky" without a `STATE.md` follow-up entry tracking it, and the
  fix gets the same review path as ordinary work if it lands inside a
  batch window. Repeated flakes in one area are a signal to dispatch a
  dedicated investigation instead of re-running and hoping.

## 5. Main loop and checkpoints

```
repeat:
  next = first `pending` task in STATE.md order
  if none: goto follow-ups phase (§7)
  dispatch implementing session for `next` alone
  on summary: set task `pending review` in STATE.md, commit STATE.md only
  if checkpoint complete (all its tasks done/pending-review/skipped/reverted):
      dispatch review session for the batch
      on summary: apply fix/revert outcomes; mark tasks done/reverted/(skip
        confirmed); record follow-ups; mark checkpoint done; commit STATE.md
  if several checkpoints have passed without a sweep: dispatch sweep (§4.3)
  if open follow-ups are growing faster than tasks complete: dispatch a
      triage review (§6) before continuing
```

Checkpoint plan (from `README.md`): 1: tasks 01–02 · 2: 03–04 · 3: 05–06 ·
4: 07–08 · 5: 09–11 · 6: 12–13 · 7: 14–16 · 8: 17–19 · 9: 20–22 ·
10: 23–25 · 11: 26–28 · 12: 29–30 · 13: 31–33 · 14: 34–35 · 15: 36–37 ·
16: 38–40 · 17: 41 (+ final sweep).

Sizing rule: the plan above is the default. Split a checkpoint when the
batch's diff turns out large, risky, or touches a high-severity area
(data loss, deletion, allocation bounds); combine adjacent checkpoints
only when every task in both was trivial and the combined diff stays
small. Record any split/combine decision in `STATE.md` checkpoint notes.
Hard guidance: never let a batch exceed four tasks, and never review more
than roughly a few hundred lines of fresh logic in one session — when in
doubt, split. Watch for warning sweeps: run one after roughly every third
checkpoint and always once at the end.

Sessions run strictly one at a time in plan order — the next implementing
session starts only after the previous session's summary has been folded
into `STATE.md`. (Parallelism is the operator's call, exercised outside
this guide; if used, keep one task per session and the state commits
serialised through `STATE.md`.)

## 6. Follow-ups and decision points

- Implementing and review sessions suggest follow-ups; the orchestrator
  records each in `STATE.md` (source task, one-line summary, why it was not
  done inline) and sets it `open`. Suggestions are not commitments.
- Decision points flagged in task files (behaviour change vs documented
  limitation vs drop) are recorded the same way, with the options and the
  session's recommendation. The orchestrator never decides these itself
  and never guesses a product answer; it surfaces them in `STATE.md` for
  whoever reads the state (the operator, or a later orchestrator).
- At each checkpoint review, the reviewer may also *drop* existing open
  follow-ups that no longer earn their keep. The orchestrator itself may
  dispatch a follow-up triage review at any time when runaway is suspected
  (heuristic: open follow-ups approaching the number of tasks remaining, or
  follow-ups spawning follow-ups). Triage can only prune, merge, or
  promote follow-ups to tasks — it does not implement them.
- Promoted follow-ups re-enter the main loop as tasks (§3) with their own
  implementing session and checkpoint review, appended after the current
  task list unless the triage notes say they unblock something sooner.

## 7. Follow-ups phase (after the task list is exhausted)

When every task is `done`, `reverted`, or `skipped`:

1. Triage review over the open follow-ups: confirm each is still wanted,
   merge duplicates, drop the rest (recorded in `STATE.md`).
2. Implement the survivors, one session per follow-up (or per promoted
   task file), with a review checkpoint per batch as usual — batching is
   decided by the same sizing rule as §5, and the first follow-ups-phase
   review may re-batch or drop remaining items if the pile is growing.
3. Final warning sweep (§4.3), then a final review session over the
   follow-ups phase and the last checkpoints.
4. Cleanup (§9). `reverted` tasks are only revisited if a follow-up
   explicitly re-proposes them with a new approach.

## 8. What `STATE.md` must never contain

No dates or times, no session identifiers, no spawning-mechanism notes, no
machine-local paths or host details, no commit hashes or other change
history. Status, one-line outcome reasons, checkpoint verdicts, follow-up
text, and standing context/decision notes only. If a fact would not help a
replacement orchestrator who starts with no conversation history, it does
not belong there; if it would help, write it down — persistent context
found during orchestration belongs in `STATE.md` "Standing notes".

## 9. Replacement orchestrators and cleanup

- A replacement orchestrator reads `README.md`, this guide, and `STATE.md`
  — nothing else — and resumes at the first non-terminal entry. It does
  not reconstruct history from diffs or summaries.
- Cleanup, only when §7 is fully complete: one dedicated commit deleting
  `CORRECTNESS_PLAN/` and `docs/07-correctness-research.md`; before
  committing, verify no surviving file references either path (search the
  tree), and run the workspace build/tests once more. The deletion commit
  is the last orchestration commit; `STATE.md` goes away with the directory,
  so record final dispositions in the commit message instead.
