# T20 — Final docs index/navigation and operator/dev entry polish

- Source: report G15 (lines 295-301), §3 verdict (131-138), W1 (755-763),
  W4 keep-mechanisms (780-785); skeleton from T01.
- Size (revalidate): S/M. Checkpoint CP18 = final review checkpoint.
- Depends on: all prior tasks (T01-T19). After this task: follow-up triage
  (if any), final warnings sweep, final review, then package deletion
  (ORCHESTRATION.md Finish).

## Goal

The index skeleton from T01 becomes the finished navigation surface: every
living doc reachable from the index in a discoverable reading order per
audience/project, the girpr operator quickstart verified as the cold-start
path, and no leftover scaffolding, stub, or stale pointer from the migration
anywhere in living docs.

## Suggested commits

1. Commit 1 — index completion: every living doc listed at its final home
   with a one-line scope note (no volatile tallies); reading orders per
   audience (operator path, dev/agent path per project, repair chain as
   one index-ordered sequence); archive clearly marked frozen/separate.
2. Commit 2 — entry polish: cold-read fixes you prove necessary (manual
   quickstart lands on install → run → `SUMMARY`; dev entry lands on the
   entry map/testing home; tool manuals state their dev-tool audience where
   a cold reader needs it). Polish only what a cold read demonstrably
   breaks — no gratuitous rewording of settled text.
3. Commit 3 (if needed) — migration residue removal: stub/placeholder files
   created during moves that have no living purpose, empty directories
   left tracked-empty, transitional notes superseded by final homes.

## Implementation plan

- Cold-read test yourself: starting only from the root manual and the
  index, walk (a) the operator path to a first successful run's outputs,
  (b) a dev/agent path to entry map + testing rules, (c) each tool's manual
  entry. Every step must resolve in ≤ a couple of clicks; fix the pointers
  that fail, list the walks in your return.
- Completeness check against your own fresh inventory of tracked Markdown
  (not the report's): index covers all living docs; frozen archive listed
  as archive; nothing living is unindexed; nothing indexed is dead.
- Preserve healthy mechanisms' discoverability (GUARDRAILS W4): `--help`/
  trycmd pinning, exit-table generation, and deferral pointers should be
  *findable* from the index/manual without being re-explained at length.

## Out of scope / do not do

- New substantive content beyond entry/navigation necessity (follow-ups
  exist for that; reviewer disposes).
- Reopening T01's layout or earlier tasks' ownership decisions — if a cold
  read proves one wrong, stop that part and report it as a follow-up
  suggestion with evidence; do not relitigate inside polish commits.
- Touching the plan package/report (orchestrator deletes them at Finish,
  after the final sweep/review — not your commit).

## Validation

- Cold-read walks (a)/(b)/(c) documented in return with any fixes made.
- Full internal-link check passes (re-run after polish; state method).
- Grep: no transitional/stub markers remain in living docs; no references
  to the plan package or report anywhere in tracked files.
- Docs-only expectation: state gates run exactly (expect link/grep only;
  any comment touch in commit 2/3 runs its scoped gate).

## Stop / skip conditions

- Stop a polish item whose fix requires reopening a settled decision —
  record it as a follow-up suggestion and finish the rest. The final
  review (CP18) and triage dispose.

## Standing rules (every task)

- Goal over plan: a complete docs overhaul of the workspace including all
  projects. Improvise where current code proves a better shape — state the
  deviation for the reviewer. Complete rewrite is allowed; no obligation to
  keep current structure or backwards compatibility.
- Separate user docs from dev/agent docs; user docs need not be dumbed down
  (tools projects are dev tools for the main projects).
- No volatile content in living docs where unnecessary (test counts, line
  numbers, before/after results, counts, dates) except where necessary such
  as a dated example (live API result). Name constants/symbols/selectors
  instead of restating values.
- Reference projects: always specific commit hash (line numbers where a
  focused scope is wanted) + GitHub link. Own code: symbol + targeted lookup.
- One owner per contract; restatements become pointers.
- Implementation must not reference this plan directory or the research
  report (no paths, task/finding ids in code, comments, docs, tests, or
  manifest comments) — both are deleted when orchestration ends. Keep commit
  messages free of plan references too.
- Validate against current code before changing anything; if a premise is
  stale, stop, make no commits for that task/part, and return the evidence.
- Never run the built girpr binary with the repo root (or `.`) as
  `--game-path` — fresh temp directory only, `git status` before/after; if
  game artifacts appear at the repo root, stop the writer and record it.
- Run the repo gate appropriate to the touch and state exactly what was run;
  a docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made
(identifiers passed to the reviewer by the orchestrator — never record them
in files); validation actually run with results; cold-read walk outcomes;
residue removed; deviations and why; follow-up suggestions (suggestions
only — the final review/triage disposes, then deletion proceeds).
