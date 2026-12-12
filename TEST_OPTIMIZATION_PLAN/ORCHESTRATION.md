# Orchestration guide

For whoever/whatever orchestrates this work, including a replacement
orchestrator with no prior conversation. `STATE.md` (in this directory)
is the persistent state; this file is the standing procedure. If the two
ever disagree, STATE.md's task statuses win for "what is next" and this
file wins for "how".

## Standing context (recorded here so it survives session replacement)

- **Game-path safety (hard rule):** never run the built girpr binary with
  the repo root (or `.`) as `--game-path`. Any probe or run must use a
  fresh temp directory as the game path, with `git status` checked
  before and after. If game artifacts unexpectedly appear at the repo
  root, stop the process writing them and record the incident in
  STATE.md's persistent notes instead of proceeding against the repo
  root.
- **Goal:** optimize tests across the whole workspace — reduce build
  time when a change occurs, improve test run time, and reduce resource
  usage during tests, especially on HDD. Sessions may improvise a better
  shape than a task file proposes; the goal outranks literal adherence,
  and deviations are surfaced to the reviewer, not hidden.
- **Deletion:** when all tasks and triaged follow-ups are done and the
  final review and warnings sweep pass, delete this whole
  `TEST_OPTIMIZATION_PLAN/` directory and
  `docs/test-optimization-research.md`. Implementation therefore must
  not reference either (no paths, task/finding ids) in code, comments,
  docs, tests, scripts, or manifest comments — a reference would dangle
  after deletion. Keep commit messages free of plan references too.
- **No ephemeral identifiers in files:** do not record any
  session-spawning mechanism, session identifiers, dates/times, local
  machine data, or change-history narration in STATE.md or this package.
  How the orchestrator spawns sessions is instructed by the user at
  orchestration time and is deliberately not assumed here. Pass commit
  identifiers and timing figures to a reviewer at spawn time; do not
  persist them in STATE.md.
- **Evidence discipline:** the report's findings are static evidence with
  file:line citations from its checkout. No test suite was run for the
  report and no wall-clock timings were taken: every benefit is a
  hypothesis. Implementing sessions revalidate against current code
  first, time the affected gate before and after on the same host and
  session, and do the detailed research/validation themselves. A task
  whose premise no longer holds, or whose measurement does not support
  the change, is skipped, not forced.

## Standing citation and living-docs rules (every session)

Carried from `docs/README.md`, "Citing code" — that index owns the full
rules; this is the standing summary every implementing and review
session works under:

1. **Temporary files vs retained docs.** File/line citations belong only
   in temporary report/plan files (the research report and this
   directory), never in retained documentation. Retained docs, code
   comments, and manifest comments cite without line numbers.
2. **This repository's own code:** cite by symbol plus targeted lookup —
   name the file or module and the symbol, then find it with a targeted
   search. Line numbers rot on every edit; commit hashes are never used
   for own code.
3. **Referenced projects:** cite only with a specific commit hash (with
   line numbers where a focused scope is wanted) and a GitHub link to
   that passage at that hash. A bare provenance label is never evidence.
4. **No volatile content where unnecessary.** Do not write counts,
   timings, before/after optimization results, dates, or current-version
   claims into retained docs or committed state. Living text names the
   constant/symbol/selector instead of restating its value. Exceptions
   only where necessary, and then clearly frozen/dated.
5. **Anchors:** documents cite each other by path and heading; a move
   updates its inbound anchors in the same change (see the index's
   "Anchors between documents and code").

## Roles and context hygiene

- **Orchestrator (you):** owns STATE.md and sequencing only. Do not
  research the codebase, the report, or timings yourself, and do not
  recite the report/plan into a session's prompt. Give each session: its
  role, the task file path, the exact report line range(s) to read, any
  relevant `GUARDRAILS.md` bullets by name, the standing context and
  citation rules above, and what to return. The session reads the slices
  itself.
- **Implementing session:** one task only. Validates the premise against
  current code first; implements (possibly several commits) or stops as
  stale/blocked/unsupported-by-measurement; returns
  done/skipped/blocked with validation evidence (including its
  before/after timing method), deviations, and follow-up *suggestions*
  (never implements its own suggestions).
- **Review/fix session:** one checkpoint batch only. Reviews the batch's
  commits against the task goals and report sections, runs validation,
  and fixes or reverts individual bad tasks. It may recommend
  non-blocking follow-ups but must not implement them.
- **Follow-up triage session:** convened before follow-ups are
  implemented (and whenever the follow-up list looks like run-away).
  Batches, merges, defers, or drops follow-ups; it implements nothing.
- **Warnings-sweep session:** fixes build/clippy warnings only (own
  commits). Scheduled at the points in STATE.md and mandatorily at the
  end. Non-trivial sweep diffs get reviewed like any batch.

## Main loop

1. **Take over:** read this file and STATE.md, check `git status`/`git log`
   for state the files cannot show (uncommitted work, commits past the
   last STATE update). Reconcile before picking anything: committed-but-
   unrecorded task work goes to *pending review*; uncommitted stray work
   is treated as that task's in-flight output and assessed, never
   silently discarded or built upon unreviewed.
2. **Pick the next task:** the first `todo` in STATE.md order whose
   dependencies are `done` (or were `skipped`/`reverted` with the
   dependency explicitly non-blocking — check the dependency note). One
   task, one implementing session. Never run two implementing sessions
   in parallel; the next starts only after the previous returns.
3. **Spawn the implementer** with the pointer-style brief described under
   Roles. Include the stop-if-stale/unsupported instruction and the
   return format from the task files.
4. **On return:**
   - *Done:* update the task to `pending review` in STATE.md in a
     **separate STATE-only commit**. Record any implementer follow-up
     suggestions (short) in STATE.md's follow-ups section as
     *unevaluated* — the reviewer disposes, not the implementer, not you.
   - *Skipped (stale/blocked premise, or measurement did not support
     it):* mark `skipped` with a one-line technical reason in STATE.md,
     separate STATE-only commit. Skipped tasks are listed to the next
     reviewer for a sanity check but are not re-implemented.
   - *Blocked/needs a decision:* mark `blocked`, write the question in
     plain text in STATE.md's persistent notes, and surface it to the
     user through whatever channel the user instructed. Do not guess
     around product or contract decisions (a durability-seam design, a
     parallelism pin) — later tasks follow a ratified decision, they do
     not re-decide it silently.
5. **Checkpoint:** when the batch boundary in STATE.md is reached (or
   earlier, per Checkpoint sizing), spawn the review session (below).
   Only then mark batch tasks `done` or `reverted` (reverted = reviewer
   undid it; do not retry it in this orchestration unless a triaged
   follow-up re-scopes it), record the reviewer's follow-up dispositions
   (accept/reject/defer) in STATE.md, mark the checkpoint done, and
   commit STATE.md alone.
6. **Repeat** until every task is `done`, `skipped`, or `reverted`, then
   move to follow-ups.

## Checkpoint sizing

Choose checkpoints by review load, not task count: a batch should be
comfortably reviewable in one session. STATE.md's suggested segments are
the default:

- Experiments (root merges, parallelism pin, paused clocks) and design
  decisions (gate shape, durability seam) checkpoint alone — their
  before/after evidence is part of the review.
- Large mechanical audits (T03 per-case conversion, T05 fixture sweep)
  checkpoint alone.
- Small companions in the same crate may batch (T07+T08).
- If a batch's diff surprises (much larger than the task file's size
  estimate, or a measurement contradicts the premise mid-task),
  checkpoint early — an extra review is cheaper than an unreviewable
  one. Record inserted checkpoints in STATE.md.

## Review sessions (fix or revert only)

Brief the reviewer with: batch task ids, each task file + report line
range, the batch's commit identifiers/range (passed at spawn time, never
persisted), the implementers' before/after timing summaries (passed at
spawn time, never persisted), STATE.md's follow-up suggestions from
implementers, and the relevant GUARDRAILS.md bullets. The reviewer:

- checks each task against its goal (did the outcome land? is any
  premise now stale? was the measurement sound and reproduced? are
  deviations justified? did production contracts stay intact? did any
  volatile content, retained line citation, unpinned reference
  citation, or reference to this package/report slip in?),
- runs the validation the tasks require (scoped gates for touched
  crates, the documented workspace gate, grep sweeps for plan/report
  references in implementation, re-timing where a task's claim rests on
  it),
- **fixes** a bad task with its own commit(s) when the fix is contained,
  or **reverts** the task's commit(s) when it is not — per task, never
  wholesale-batch (per-commit splits in the task files exist so a
  contained revert is possible),
- evaluates implementer follow-up suggestions: records
  accept/reject/defer recommendations for STATE.md; implements none of
  them,
- reports any flaky test encountered (see below) instead of silently
  re-running past it.

If the reviewer finds a task was landed on a stale premise or
unsupported measurement the implementer missed, revert + STATE note is
the correct outcome; that is the checkpoint working, not failing.

## Follow-ups (after the main list)

- Implementers and reviewers propose; only triage disposes. A follow-up
  enters STATE.md when first suggested (unevaluated), gains a disposition
  at review/triage, and is implemented only after triage batching.
- Before implementing any follow-up batch, spawn a triage review
  session: it groups related follow-ups into batch-sized tasks, merges
  duplicates, drops items whose premise evaporated, and may delete
  existing follow-ups outright to prevent run-away. Its output is an
  updated STATE.md follow-up list (batch order + dispositions) — the
  orchestrator commits that STATE update.
- Then implement follow-ups through the same loop (one task per session
  -> pending review -> checkpoint review; a session may implement one
  triaged batch). New suggestions arising during follow-up work re-enter
  the list and wait for the next triage; they are never implemented
  inline.
- The orchestrator may spawn a triage (review) session at any time the
  list grows suspiciously (many unevaluated items, repeated "while I'm
  here" scope) — suspicion of run-away is itself the trigger; no other
  justification needed. The orchestrator does not triage, research, or
  dispose follow-ups by itself.

## Warnings sweeps

- Once in a while (STATE.md schedules sweeps after the build-config
  batch, after the durability/tempdir batches, after the experiments,
  and mandatorily at the end) and whenever a session reports new
  warnings, spawn a warnings-sweep session: build + clippy per the
  documented gate as ratified by T01, fix every warning it finds in its
  own commit(s), touch nothing else. A sweep honors a task's measured
  scope decisions; it does not re-litigate them.
- Record sweep completion in STATE.md (a checkbox, no dates/identifiers/
  timings). A sweep that fixes non-trivial code goes through a review
  checkpoint like any batch; a comments-only sweep may be marked done
  at the next checkpoint review.
- Warnings a sweep deliberately leaves (documented false positives) are
  recorded in STATE.md persistent notes with the reason, so the final
  sweep does not re-litigate them.

## Flaky tests

- If any session finds a flaky test — newly introduced or pre-existing —
  it reports test name, symptom, and reproduction evidence to the
  orchestrator and does not silently swallow or merely retry past it.
- The orchestrator records it in STATE.md's flaky section and spawns an
  independent investigation/fix session promptly (ahead of the normal
  queue if it blocks validation; otherwise at the next checkpoint
  boundary). Pre-existing flakiness is fixed independently even if it
  predates this orchestration.
- The fix session's commits go through review like any task. If
  investigation concludes the test is sound and the flake is
  environmental beyond repo control, record that conclusion in STATE.md
  and close the entry — do not leave it as tribal knowledge.

## Persistent notes discipline

STATE.md is the only memory a replacement orchestrator has. Record
durable technical context there concisely: skip/revert reasons, triage
dispositions, flaky conclusions, sweep leftovers, blocked questions,
ratified decisions (gate shape, any parallelism pin, seam designs),
measurement *conclusions* in words (never the timing figures
themselves), and any premise correction a session proved. Never record:
session mechanics/identifiers, dates/times, machine specifics, timing
figures, or a narrative change history (statuses themselves are the
record).

## Finish

1. All tasks terminal (`done`/`skipped`/`reverted`), follow-ups
   implemented or dispositioned by triage, final warnings sweep clean
   (or leftovers recorded), no open flaky entries without a recorded
   conclusion.
2. Final checkpoint review over the last batch (and the sweep if
   non-trivial).
3. Update STATE.md to reflect the final review, commit it alone.
4. Delete `TEST_OPTIMIZATION_PLAN/` and
   `docs/test-optimization-research.md` in a separate commit. After this
   commit no file in the repo references them (implementation was barred
   from referencing them throughout) — verify with a grep before
   committing the deletion.
