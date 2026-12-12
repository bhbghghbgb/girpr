# T04 — girpr: rewrite docs/03 and docs/04 as as-built specs

- Source: report G7 (lines 216-227), G12 (264-269); deferral exemplars in
  girpr negatives (329-335); genre direction W3 (773-778).
- Size (revalidate): L / own checkpoint (CP4). One commit per file section
  group so any piece can revert alone.
- Depends on: T01 (layout), T02 (exit/`SUMMARY` owner address after split).

## Goal

Convert the two plan-tense specs into as-built specifications of shipped
behavior at their ratified homes: drop plan tense, proposal-priority labels
(P0/P1), and present-tense problem narration for shipped features; exactly
one "deliberately not shipped" list per file. Substance that is already
as-built (notably the persistent-tier section of docs/03) survives intact.

## Suggested commits

1. Commits per docs/03 section group (CLI/flow material, tables, persistent
   section last as the "already as-built" control): retitle/reframe to
   as-built voice, collapse limit tables into the single not-shipped list,
   fix staleness found in passing (e.g. single-binary heading claim) only
   where you verify it against code.
2. Commits per docs/04 section group: remove P-labels, regroup the §7
   directory diagram by directory (G12: the repair-plan leaf typeset inside
   the `scope/` block), merge the overlapping not-shipped material (E3-E5
   and §8) into one list without losing rationale.
3. Final commit: update cross-references to/from these files for any
   heading/anchor changes your rewrite caused (full anchor sweep is T19;
   keep this task's own links coherent).

## Implementation plan

- Rewrite is allowed wholesale (standing rule) — but preserve knowledge:
  before deleting any statement, check whether its only home is here. The
  report's keepers: docs/03's not-implemented material becomes the single
  not-shipped list; docs/04's deferral discipline (exit/`SUMMARY` owned
  elsewhere) is a pattern to keep, retargeted to T02's new addresses.
- Present tense must describe current behavior. Historical rationale that
  still explains *why* the shipped shape is what it is belongs in as-built
  rationale sentences, not in a proposal narrative.
- Where the two files overlap each other or the README contract, apply the
  single-owner rule (pointer, don't restate) — coordinate with T03's owners
  rather than creating new copies.

## Out of scope / do not do

- Changing shipped behavior or flag semantics to match what a plan once said.
- Rewriting docs/01/02/06 (T05) or the atlas (T06).
- Inventing a not-shipped list from speculation: every "not shipped" claim
  must verify against current code/CLI.

## Validation

- Grep: no plan-tense markers remain (proposal priorities, "not implemented
  yet" for shipped behavior, "cannot yet do" present-tense narration);
  exactly one not-shipped list per file.
- Every deleted statement either moved to a verified owner or is listed in
  your return as deliberately dropped rationale (reviewer adjudicates).
- Links resolve (including retargeted deferral pointers); docs-only gates
  statement explicit.

## Stop / skip conditions

- Stop a section if its claims cannot be verified against current code
  without a behavior decision — keep the section, mark the spot in your
  return as a follow-up suggestion, finish the rest.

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
in files); validation actually run with results; statements dropped without
a new home (if any) with reasons; deviations and why; follow-up suggestions
(suggestions only).
