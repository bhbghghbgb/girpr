# Orchestration plan

This document describes how the optimization work is driven. The orchestrator
does **not** research code itself: it reads `OPTIMIZATION_PLAN/STATE.md`,
dispatches sessions, and keeps the state file current. The **operator supplies
the session-spawning mechanism**; this plan intentionally names no tool,
command or API for it.

## 1. Source of truth

`OPTIMIZATION_PLAN/STATE.md` is committed and updated by the orchestrator. It
holds:

- the task checklist (id, task file, status, commits, notes),
- checkpoint review records,
- the follow-up list (id, source, recommendation, status),
- the maintenance record (clippy/build-warning sweeps, flaky-test fixes),
- a persistent-context section (decisions, discovered constraints, skip and
  revert reasons, follow-up accept/decline/removal decisions).

An orchestrator that has lost all conversation history starts by reading
`STATE.md`, `README.md`, `ORCHESTRATION.md` and the referenced line ranges. No
other memory is assumed. Everything that must survive a handoff is written into
the state file before the next session is dispatched.

Never record in the plan files or state file: dates/times, session identifiers,
commit hashes, local machine paths, or a log of which session did what. The
state file records **task status and commits by subject/scope**, not history
metadata.

## 2. State vocabulary

Task statuses:

| Status | Meaning |
| --- | --- |
| `todo` | Not started, in index order. |
| `in progress` | An implementing session is working on it. |
| `pending review` | Implementation commits exist; awaiting the checkpoint reviewer. |
| `completed` | Reviewed and kept. |
| `reverted` | Reviewed and undone (record why). |
| `skipped` | Never implemented: stale, already done, or blocked (record why). |

Follow-up statuses: `proposed`, `accepted`, `declined`, `done`.

Checkpoint status per review: `open` or `done`.

## 3. Briefing rule

Give each session only what it needs. Never paste the report or the whole plan
into a brief; the agent reads the named sections itself.

An implementing brief consists of:

- the path to its task file (`OPTIMIZATION_PLAN/tasks/T##-*.md`),
- the exact report line ranges named in that task file,
- the path to `STATE.md` and the rule that it must not edit the state file,
- the standing session rules in section 7.

A review brief consists of:

- the task files for the batch (by path) and their named report line ranges,
- the commit subjects/scopes recorded in `STATE.md` for the batch,
- the standing review rules in section 8.

## 4. Main loop

Repeat until every task is `completed`, `reverted`, or `skipped` and no follow-up
remains active:

1. **Read state.** Open `STATE.md`. Determine the next task: the first `todo`
   task in index order whose recorded dependencies are resolved.
2. **Brief the implementing session** using section 3.
3. **Wait for the session to finish.** Work is done one task at a time: no next
   session starts until the previous one is done. The implementing agent
   validates against current code, implements, and commits its work. It may
   propose follow-ups; it does not record them itself.
4. **Update state in its own commit.** If implementation succeeded, set the task
   to `pending review`, record the commit scope/subjects and any proposed
   follow-ups. If the agent reported the task stale, already done, or blocked,
   set it to `skipped` with the reason and do not create a review item. This
   state change is a separate commit, never mixed with implementation commits.
5. **At a checkpoint boundary** (see `README.md`), run section 5 before
   dispatching the next task.
6. **When all tasks are terminal**, run section 6 for follow-ups.

If more than one task is blocked, keep moving to the next `todo` task rather
than waiting on the blocked one; a skipped task is terminal.

## 5. Checkpoint review-and-fix sessions

At each checkpoint, dispatch one review session for the batch since the previous
checkpoint. The reviewer may:

- fix defects in the batch,
- revert a bad task entirely,
- record **non-blocking recommendations only** as follow-ups (it does not
  implement them),
- mark the checkpoint done by reporting the outcome to the orchestrator.

The reviewer does not implement follow-ups and does not decide new work outside
the batch. It may note that a task is mis-scoped; the orchestrator records that
as persistent context.

After the reviewer finishes, the orchestrator updates `STATE.md` in its own
commit: each task becomes `completed` or `reverted`, the review record becomes
`done`, and recommended follow-ups are appended with `proposed` status. A
reverted task is terminal; its commits are undone in the review batch. The
orchestrator evaluates each proposed follow-up for worth before acting on it.

A checkpoint may be inserted early when `STATE.md` shows unusually large
batches or a growing follow-up list; the orchestrator decides this only from
state, not from code inspection.

## 6. Follow-up treatment

After all tasks are terminal:

1. Dispatch a **batching review session**. Brief it with the entire follow-up
   list and the relevant report/plan line ranges only. It decides which
   follow-ups are worth doing, groups the accepted ones into batches, may
   create new follow-ups, and may remove existing ones to avoid runaway growth.
   It implements nothing.
2. The orchestrator records the decisions in `STATE.md` (`accepted`, `declined`,
   `done`; removed entries are deleted with a one-line reason in persistent
   context below).
3. For each accepted batch, dispatch **one** implementing session following the
   same rules as section 4 (a batch is implemented as a unit, not task by task),
   then a review-and-fix session as in section 5.
4. If the follow-up list keeps growing after a review, dispatch another
   batching review session to shrink it. The orchestrator may spawn review
   sessions at any time to evaluate and reduce follow-ups when runaway is
   suspected, but it never researches the code to make that judgement itself.

Follow-ups are bounded: a follow-up that merely restates a non-candidate in
`README.md` is declined without implementation.

## 7. Standing rules for implementing sessions

These go into every implementing brief:

- The plan is a hypothesis. Validate every line reference against the current
  tree. If the task is stale, already implemented, or blocked, **stop** and
  report instead of guessing; the orchestrator will mark it skipped.
- You may improvise. The objective is the measured optimization described by
  the goal, not literal reproduction of the proposed commit breakdown. If a
  different boundary is better, take it and explain in your report.
- Measure before/after and report both wall and cumulative time where relevant;
  a host-specific win is not proof for another host (A2). Report syscall and
  allocation counts where wall time is noisy.
- Keep program policy at call sites: published bytes and key order, wire and
  JSON schemas, `--help` output, timestamp spellings, warning/error text, exit
  codes, report/golden output and diagnostic contracts. A contract change
  updates its tests and contract table in the same change.
- Durability syncs, lock scope and case-folding rules are correctness
  contracts, not free wins (A8, F27, F33, F55).
- Suggest follow-ups instead of implementing them.
- Do not edit `STATE.md` or other orchestration files.
- Do not add comments, tests, or docs that reference these plan files or the
  report; both are deleted when the work finishes.

## 8. Standing rules for review sessions

- Review only the assigned batch and its commits.
- Fix or revert; do not expand scope into other tasks.
- Recommendations are non-blocking follow-ups only; do not implement them.
- Report which tasks are kept, fixed, or reverted so state can be updated.

## 9. Periodic maintenance and flaky tests

- Run a **clippy and build-warning sweep** every few checkpoints and once at the
  end, as a separate piece of work with its own commit if it changes anything.
  Record the outcome in `STATE.md` under Maintenance. Do not mix it into an
  implementation or review commit.
- A **flaky test** is investigated and fixed independently as soon as it is
  observed, even if it predates this orchestration. Record the finding and the
  fix in `STATE.md` so a replacement orchestrator does not re-discover it.

Neither activity is a task and neither consumes a task slot.

## 10. Replacement resilience

Because the orchestrator may be replaced at any point, every decision that
affects later work is committed in `STATE.md` before the next session starts:

- why a task was skipped or reverted,
- constraints discovered during implementation that change later tasks,
- dependency changes,
- follow-up accept/decline/removal decisions and their reasons,
- checkpoint outcomes and maintenance results.

A new orchestrator reads the state file and resumes; it does not need the prior
conversation. Record decisions, never session or machine metadata.

## 11. Finishing

When all tasks are terminal and no follow-up remains:

1. Verify no code or permanent documentation references the plan files or the
   report (search for `OPTIMIZATION_PLAN` and
   `07-workspace-optimization-research`).
2. Delete `OPTIMIZATION_PLAN/` and
   `docs/07-workspace-optimization-research.md` in a final commit, together with
   any leftover references found in step 1.
3. Stop orchestration. Implementation work must stand on its own without the
   temporary documents.
