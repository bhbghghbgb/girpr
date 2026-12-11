# Orchestration guide

For whoever/whatever orchestrates this work, including a replacement orchestrator with no prior conversation. `STATE.md` (in this directory) is the persistent state; this file is the standing procedure. If the two ever disagree, STATE.md's task statuses win for 'what is next' and this file wins for 'how'.

## Standing context (recorded here so it survives session replacement)

- **Game-path safety (hard rule):** never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after. If game artifacts unexpectedly appear at the repo root, stop the process writing them and record the incident in STATE.md's persistent notes instead of proceeding against the repo root.
- **Deletion:** when all tasks and triaged follow-ups are done and the final review and warnings sweep pass, delete this whole `OPTIMIZATION_PLAN/` directory and `docs/07-optimization-research.md`. Implementation therefore must not reference either (no paths, task/finding ids) in code, comments, docs, tests, or manifest comments — a reference would dangle after deletion.
- **No ephemeral identifiers in files:** do not record any session-spawning mechanism, session identifiers, dates/times, local machine data, or change-history narration in STATE.md or this package. How the orchestrator spawns sessions is instructed by the user at orchestration time and is deliberately not assumed here. Pass commit identifiers to a reviewer at spawn time; do not persist them in STATE.md.
- **Evidence discipline:** the report's findings are static estimates with file:line evidence from its checkout. Implementing sessions revalidate against current code and re-measure where a claim depends on magnitude (cold-build cost, test wall-clock). A task whose premise no longer holds is skipped, not forced.
- **Goal over plan:** the objective is optimization outcomes — performance/resource use, correctness, runtime/build/test time, and sync/clean/compact/dedupe (or justified rewrite) of docs, code docs, and comments. Sessions may improvise a better shape than a task file proposes; deviations are surfaced to the reviewer, not hidden.

## Roles and context hygiene

- **Orchestrator (you):** owns STATE.md and sequencing only. Do not research the codebase or the report yourself, and do not recite the report/plan into a session's prompt. Give each session: its role, the task file path, the exact report line range to read, any relevant GUARDRAILS.md bullets by name, the standing context above, and what to return. The session reads the slices itself.
- **Implementing session:** one task only. Validates the premise against current code first; implements (possibly several commits) or stops as stale/blocked; returns done/skipped/blocked with validation evidence, deviations, and follow-up *suggestions* (never implements its own suggestions).
- **Review/fix session:** one checkpoint batch only. Reviews the batch's commits against the task goals and report sections, runs validation, and fixes or reverts individual bad tasks. It may recommend non-blocking follow-ups but must not implement them.
- **Follow-up triage session:** convened before follow-ups are implemented (and whenever the follow-up list looks like run-away). Batches, merges, defers, or drops follow-ups; it implements nothing.
- **Warnings-sweep session:** fixes build/clippy warnings only (own commits), ideally at checkpoints and mandatorily at the end. Non-trivial sweep diffs get reviewed like any batch.

## Main loop

1. **Take over:** read this file and STATE.md, check `git status`/`git log` for state the files cannot show (uncommitted work, commits past the last STATE update). Reconcile before picking anything: committed-but-unrecorded task work goes to *pending review*; uncommitted stray work is treated as that task's in-flight output and assessed, never silently discarded or built upon unreviewed.
2. **Pick the next task:** the first `todo` in STATE.md order whose dependencies are `done` (or were `skipped` with the dependency explicitly non-blocking — check the dependency note). One task, one implementing session. Never run two implementing sessions in parallel; the next starts only after the previous returns.
3. **Spawn the implementer** with the pointer-style brief described under Roles. Include the stop-if-stale instruction and the return format from the task files.
4. **On return:**
   - *Done:* update the task to `pending review` in STATE.md in a **separate STATE-only commit**. Record any implementer follow-up suggestions verbatim-ish (short) in STATE.md's follow-ups section as *unevaluated* — the reviewer disposes, not the implementer, not you.
   - *Skipped (stale/blocked premise):* mark `skipped` with a one-line technical reason in STATE.md, separate STATE-only commit. Skipped tasks are listed to the next reviewer for a sanity check but are not re-implemented.
   - *Blocked/needs a decision:* mark `blocked`, write the question in plain text in STATE.md's persistent notes, and surface it to the user through whatever channel the user instructed. Do not guess around product decisions (R4 is the archetype).
5. **Checkpoint:** when the batch boundary in STATE.md is reached (or earlier, per Checkpoint sizing), spawn the review session (below). Only then mark batch tasks `done` or `reverted` (reverted = reviewer undid it; do not retry it in this orchestration unless a triaged follow-up re-scopes it), record the reviewer's follow-up dispositions (accept / reject / defer) in STATE.md, mark the checkpoint done, and commit STATE.md alone.
6. **Repeat** until every task is `done`, `skipped`, or `reverted`, then move to follow-ups.

## Checkpoint sizing

Choose checkpoints by review load, not task count: a batch should be comfortably reviewable in one session. Heuristics recorded in STATE.md's suggested segments:

- Trivial/mechanical tasks (R8, T7, D2-class) may batch 3-5.
- Any large-diff task (B1, B2, T2, D3, D5, D6, D7-class) or a decision task (R4) checkpoints alone or with at most one small companion.
- If a batch's diff surprises (much larger than the task file's size estimate), checkpoint early — an extra review is cheaper than an unreviewable one. Record inserted checkpoints in STATE.md.

## Review sessions (fix or revert only)

Brief the reviewer with: batch task ids, each task file + report line range, the batch's commit identifiers/range (passed at spawn time, never persisted), and STATE.md's follow-up suggestions from implementers. The reviewer:

- checks each task against its goal (did the outcome land? is any premise now stale? are deviations sound?),
- runs the validation the tasks require (spot-repeating flaky-prone test conversions, prior gates for touched crates),
- **fixes** a bad task with its own commit(s) when the fix is contained, or **reverts** the task's commit(s) when it is not — per task, never wholesale-batch,
- evaluates implementer follow-up suggestions: records accept/reject/defer recommendations for STATE.md; implements none of them,
- reports any flaky test encountered (see below) instead of silently re-running past it.

If the reviewer finds a task was landed on a stale premise the implementer missed, revert + STATE note is the correct outcome; that is the checkpoint working, not failing.

## Follow-ups (after the main list)

- Implementers and reviewers propose; only triage disposes. A follow-up enters STATE.md when first suggested (unevaluated), gains a disposition at review/triage, and is implemented only after triage batching.
- Before implementing any follow-up batch, spawn a triage review session: it groups related follow-ups into batch-sized tasks, merges duplicates, drops items whose premise evaporated, and may delete existing follow-ups outright to prevent run-away. Its output is an updated STATE.md follow-up list (batch order + dispositions) — the orchestrator commits that STATE update.
- Then implement follow-up batches through the same loop (one task per session -> pending review -> checkpoint review). New suggestions arising during follow-up work re-enter the list and wait for the next triage; they are never implemented inline.
- The orchestrator may spawn a triage session at any time the list grows suspiciously (many unevaluated items, repeated 'while I'm here' scope) — suspicion of run-away is itself the trigger; no other justification needed. The orchestrator does not triage by itself.
- D11 (description fields) is pre-classified optional: triage may drop it or any other remaining follow-up without ceremony if value/churn no longer justifies it.

## Warnings sweeps

- Once in a while (at checkpoints whose batches touched manifests/features/profiles, or whenever a session reports new warnings) and **mandatorily at the end**, spawn a warnings-sweep session: build + clippy across the workspace per the repo gate, fix every warning it finds in its own commit(s), touch nothing else.
- Record sweep completion in STATE.md (a checkbox, no dates/identifiers). A sweep that fixes non-trivial code goes through a review checkpoint like any batch; a comments-only sweep may be marked done at the next checkpoint review.
- Warnings a sweep deliberately leaves (documented false positives) are recorded in STATE.md persistent notes with the reason, so the final sweep does not re-litigate them.

## Flaky tests

- If any session finds a flaky test — newly introduced or pre-existing — it reports test name, symptom, and reproduction evidence to the orchestrator and does not silently swallow or merely retry past it.
- The orchestrator records it in STATE.md's flaky section and spawns an independent investigation/fix session promptly (ahead of the normal queue if it blocks validation; otherwise at the next checkpoint boundary). Pre-existing flakiness is fixed independently even if it predates this orchestration.
- The fix session's commits go through review like any task. If investigation concludes the test is sound and the flake is environmental beyond repo control, record that conclusion in STATE.md and close the entry — do not leave it as tribal knowledge.

## Persistent notes discipline

STATE.md is the only memory a replacement orchestrator has. Record durable technical context there concisely: skip reasons, revert reasons, triage dispositions, flaky conclusions, sweep leftovers, blocked questions, and any premise correction a session proved (e.g. 'report line map for X moved; premise holds via Y'). Never record: session mechanics/identifiers, dates/times, machine specifics, or a narrative change history (statuses themselves are the record).

## Finish

1. All tasks terminal (`done`/`skipped`/`reverted`), follow-ups implemented or dispositioned by triage, final warnings sweep clean (or leftovers recorded), no open flaky entries without a recorded conclusion.
2. Final checkpoint review over the last batch (and the sweep if non-trivial).
3. Update STATE.md to reflect the final review, commit it alone.
4. Delete `OPTIMIZATION_PLAN/` and `docs/07-optimization-research.md` in a separate commit. After this commit no file in the repo references them (implementation was barred from referencing them throughout) — verify with a grep before committing the deletion.

