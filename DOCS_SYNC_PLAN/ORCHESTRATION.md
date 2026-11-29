# Orchestration plan — workspace-wide docs sync

This document describes how the docs-sync work is driven. The orchestrator does
**not** research the docs itself: it reads `DOCS_SYNC_PLAN/STATE.md`, dispatches
sessions, and keeps the state file current. The operator supplies the
session-spawning mechanism; this plan intentionally names no tool, command or
API for it.

## 1. Source of truth

`DOCS_SYNC_PLAN/STATE.md` is committed and updated by the orchestrator. It
holds:

- the task checklist (id, task file, status, commits, notes),
- the checkpoint review records,
- the follow-up list (id, source, recommendation, status),
- the final-sweep record,
- a persistent-context section (decisions, discovered constraints, skip reasons,
  follow-up accept/decline/removal decisions).

An orchestrator that has lost all conversation history starts by reading
`STATE.md`, `README.md`, `ORCHESTRATION.md`, `FINDINGS.md` and the line ranges
named by the next task file. No other memory is assumed. Everything that must
survive a handoff is written into `STATE.md` before the next session is
dispatched.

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
Final-sweep status: `todo`, `in progress`, `done`.

## 3. Briefing rule

Give each session only what it needs. Never paste the whole findings report or
the whole plan into a brief; the agent reads the named sections itself.

An **implementing** brief consists of:

- the path to its task file (`DOCS_SYNC_PLAN/tasks/T##-*.md`),
- the exact `FINDINGS.md` line ranges named in that task file,
- the path to `STATE.md` and the rule that it must not edit the state file,
- the standing session rules in section 7.

A **checkpoint review** brief consists of:

- the task files for the batch (by path) and their named `FINDINGS.md` ranges,
- the commit subjects/scopes recorded in `STATE.md` for the batch,
- the standing review rules in section 8.

The **final changes review sweep** brief consists of:

- the paths to `README.md`, `ORCHESTRATION.md`, `STATE.md`, `FINDINGS.md`,
- the list of all task files and all terminal statuses,
- the standing sweep rules in section 9.

## 4. Main loop

Repeat until every task is `completed`, `reverted`, or `skipped` and no follow-up
remains active:

1. **Read state.** Open `STATE.md`. Determine the next task: the first `todo`
   task in index order whose recorded dependencies are resolved.
2. **Brief the implementing session** using section 3.
3. **Wait for the session to finish.** One task at a time: no next session
   starts until the previous one is done. The implementing agent validates the
   findings against the current tree and the live web, does the work, and
   commits it with its own validation result in the message. It may propose
   follow-ups; it does not record them itself.
4. **Update state in its own commit.** If implementation succeeded, set the task
   to `pending review`, record the commit scope/subjects and any proposed
   follow-ups. If the agent reported the task stale, already done, or blocked,
   set it to `skipped` with the reason and do not create a review item. This
   state change is a separate commit, never mixed with implementation commits.
5. **At a checkpoint boundary** (see `README.md`), run section 8 before
   dispatching the next task.
6. **When all tasks are terminal**, run section 5 for follow-ups, then section 9
   for the final changes review sweep.

If more than one task is blocked, keep moving to the next `todo` task rather
than waiting on the blocked one; a skipped task is terminal.

## 5. Follow-up treatment

After all tasks are terminal:

1. Dispatch a **batching review session**. Brief it with the entire follow-up
   list and the relevant findings/plan ranges only. It decides which
   follow-ups are worth doing, groups the accepted ones into batches, may
   create new follow-ups, and may remove existing ones to avoid runaway growth.
   It implements nothing.
2. The orchestrator records the decisions in `STATE.md` (`accepted`, `declined`,
   `done`; removed entries are deleted with a one-line reason in persistent
   context below).
3. For each accepted batch, dispatch **one** implementing session following the
   same rules as section 4 (a batch is implemented as a unit, not task by task),
   then a review-and-fix session as in section 8.
4. If the follow-up list keeps growing after a review, dispatch another
   batching review session to shrink it. The orchestrator may spawn review
   sessions at any time to evaluate and reduce follow-ups when runaway is
   suspected, but it never researches the docs to make that judgement itself.

Follow-ups are bounded: a follow-up that merely restates an already-correct
statement is declined without implementation.

## 6. External-reference revalidation (applies to every session)

No external reference is updated from memory or from the findings report alone.

- **Check availability** of each URL/link in scope with a real HTTP request
  (fetch or HEAD where supported). Record only the outcome that affects the
  edit: live, redirected, moved, or dead. A dead link is replaced with a live
  equivalent, archived with an explicit archive URL, or removed with its
  information folded into the local doc — never left as a silent 404.
- **Check the newest revision** when a reference pins a commit, branch, tag or
  line range. Query the upstream default branch head (`git ls-remote`, GitHub
  API, or the repository page) and compare it with the pinned revision. Update
  to the newest revision only when the referenced file still exists and the
  cited claim still holds there; if the file moved, follow the move; if the
  claim no longer holds, rewrite the claim against the current source.
- **Cross-check local clones** for references to `reference-projects/*`: the
  submodule's checked-out commit is the local ground truth. Never claim a
  local clone contains code that only exists upstream, and never edit submodule
  working trees as part of a docs task.
- **Prefer a stable reference over a pinned literal.** A SHA-pinned link is
  acceptable when a claim genuinely needs a specific historical revision, but
  if the same code can be found at the current revision by a symbol name or a
  targeted `rg`/`git grep` query, use that instead. Do not chase a "latest"
  commit merely to refresh a line number that a targeted search would make
  unnecessary.
- **Do not invent** a commit hash, tag, date, line number, URL or version. Every
  new fact needs a source the session actually read. When a revision cannot be
  verified (offline, rate limited, renamed repository), leave the reference
  untouched and report it as a follow-up instead of guessing.
- **Preserve attribution and licences** when copying wording or examples from
  an external source into a local doc.

## 7. Standing rules for implementing sessions

These go into every implementing brief:

- The plan and the findings report are **hypotheses**. Validate every named
  line, claim, path and link against the current tree and the live web before
  editing. If a task is stale, already done, or blocked, **stop** and report;
  the orchestrator will mark it skipped.
- You may improvise. The objective is an accurate, self-consistent documentation
  surface for the assigned subsystem, not a literal patch of every line named
  in the findings. A document may be rewritten wholesale, folded into another
  document, split, or replaced by a new file when that is the cleaner result.
  Explain any structural decision in your report.
- Docs include prose files, README/spec/design/findings/notes files, and code
  documentation (`//!`, `///`, inline comments that explain a contract). Treat
  all of them as one surface: a factual change in one must be reflected in the
  others.
- **Program contracts are not documentation**: published bytes, key order,
  wire/JSON schemas, `--help` and golden output, exit codes, error and warning
  text, timestamp spellings, file names and test names never change silently.
  If a doc correction reveals a real code/contract mismatch, stop and report it
  as a follow-up rather than changing behaviour inside a docs task.
- Do not delete evidence: research notes, recorded findings and sample-failure
  documents may be condensed, merged or marked historical, but the evidence
  they carry must survive somewhere in the workspace. Record where it went.
- **Do not create volatile documentation.** When rewriting or adding prose or
  comments, prefer semantic anchors (function/type/section names, headings,
  contract names) and a targeted search string that survives edits and moves
  over bare `path:line` pointers, bare counts, file inventories and "latest"
  labels. A SHA-pinned link is allowed when a claim must refer to a particular
  historical revision, but avoid it when a symbol/query finds the same code at
  the current revision. If a number is genuinely load-bearing (a schema version,
  an exit code, a pinned measurement), let one authority own it and state how
  to re-derive it; do not copy it into several documents, and do not introduce a
  new count merely to describe something a search or a pointer can identify.
- Do not add comments, tests, or permanent docs that reference these plan files
  or `FINDINGS.md`; both are temporary.
- Do not edit `STATE.md` or other orchestration files.
- Suggest follow-ups instead of implementing them.

## 8. Standing rules for checkpoint review sessions

- Review only the assigned batch and its commits.
- Fix or revert; do not expand scope into other tasks.
- Verify that external references touched by the batch were actually checked
  (live URL, newest revision, correct claim) and that no link was broken by a
  rewrite or a file move.
- Verify cross-document agreement: the same claim must not appear with two
  different numbers, spellings or authority levels in the batch's subsystem.
- Check that the batch did not introduce new volatile facts: bare counts,
  `path:line` pointers that could be symbol names, duplicated version/measurement
  values, or SHA pins used where a targeted search would be more durable.
- Recommendations are non-blocking follow-ups only; do not implement them.
- Report which tasks are kept, fixed, or reverted so state can be updated.

## 9. Final changes review sweep

After all tasks are terminal and follow-ups have been treated, dispatch **one**
final changes review sweep session. It is a whole-workspace review, not a task:
it may fix small defects itself and record everything in its report, but it does
not start new implementation batches.

The sweep must:

1. Read the full diff of the completed work (`git diff` against the state at
   which this package was created, plus the commit subjects recorded in
   `STATE.md`) and the current tree, not just the per-task reports.
2. Re-check every external reference that was added, rewritten or retargeted
   in the whole effort, including links that were merely carried over by a
   rewrite. Report any dead link, moved file or superseded revision.
3. Re-validate every factual claim that changed: numbers, versions, flags,
   code paths, file names, commit hashes and "latest" statements. Compare
   against the current code and the upstream source, not against `FINDINGS.md`.
4. Check whole-workspace consistency: one authority per fact, no contradictory
   duplicates, no dangling relative links or anchors after a move/fold/split,
   no orphan document that nothing references, and no doc that still points at
   a deleted file or an old path.
5. Check the code-documentation surface for drift against the prose docs and
   the actual code: module ownership claims, shared-crate boundary claims,
   retry/exit/log/report contracts and flag descriptions.
6. Confirm that no code or permanent document references this plan package or
   `FINDINGS.md`, and that no behaviour, published output or test contract was
   changed by a docs-only effort.
7. Check that the effort did not create a new class of volatile documentation:
   count-heavy inventories, newly added `path:line` pointers where a symbol
   would do, repeated version/measurement literals, or SHA pins that exist only
   to preserve a line number. Turn a volatile reference into a stable one where
   that is small and unambiguous; otherwise record a follow-up.
8. Run the documentation-adjacent gates the repository defines (for example
   CLI help snapshots/goldens and the relevant `cargo nextest` targets) and
   report their outcome.
9. Fix small, unambiguous problems in place with one dedicated commit; turn
   anything structural into a follow-up for the orchestrator instead.

The orchestrator records the sweep outcome and commit scope in `STATE.md` under
Final sweep and sets its status to `done`.

## 10. Replacement resilience

Because the orchestrator may be replaced at any point, every decision that
affects later work is committed in `STATE.md` before the next session starts:

- why a task was skipped or reverted,
- constraints discovered during implementation that change later tasks,
- external references that could not be verified and why,
- dependency changes,
- follow-up accept/decline/removal decisions and their reasons,
- checkpoint outcomes, follow-up batch outcomes and the final-sweep result.

A new orchestrator reads the state file and resumes; it does not need the prior
conversation. Record decisions, never session or machine metadata.

## 11. Finishing

When all tasks are terminal, follow-ups are treated and the final sweep is
`done`:

1. Verify no code or permanent documentation references this package or
   `FINDINGS.md` (search for `DOCS_SYNC_PLAN`).
2. Delete `DOCS_SYNC_PLAN/` in a final commit together with any leftover
   references found in step 1. If the operator explicitly asks to keep the
   package as a record, keep it and skip the deletion instead.
3. Stop orchestration. The corrected documentation must stand on its own
   without the temporary documents.
