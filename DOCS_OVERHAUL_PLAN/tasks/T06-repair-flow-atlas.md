# T06 — REPAIR_FLOW atlas: new home, single diagram owner, phase-glue pointers

- Source: report G4 (lines 190-195), G2 phase-glue aspect (158-175);
  negatives: atlas lookups sample-valid + no-line-numbers policy (320-324).
- Size (revalidate): M. Batch CP5 with T05. After this task the
  orchestrator runs a warnings sweep (STATE.md).
- Depends on: T01 (layout — atlas leaves the root), T03 (diagram ownership
  decided there; this task lands the physical result).

## Goal

Move/align `REPAIR_FLOW.md` into its ratified dev-docs home as the derived
visual atlas it declares itself to be: the single owner of the whole-run
diagram (per T03's decision), the phase-glue map the entry-point table
points at, and nothing else duplicated. Its deliberate policies survive the
move unchanged in substance.

## Suggested commits

1. Commit 1 — move the atlas to its ratified home; update inbound links
   from files already moved (README/manual/dev docs) in the same commit
   series so no commit leaves dangling pointers from landed docs.
2. Commit 2 — dedup pass per T03: remove/replace restatements the atlas
   owns (diagram) or that others own (keep-set/disk rules at value level);
   ensure the atlas defers values the way its §21 deferral pattern already
   does. Phase-glue coverage (plan/execute/persistent phases) pointed to
   from the entry map — coordinate with T02's table decision.
3. Commit 3 (only if needed) — header/preamble alignment with the new home
   (audience, derivation status, symbol-lookup policy restated where a cold
   reader now lands).

## Implementation plan

- Preserve verbatim in substance: the no-line-numbers-for-internal-symbols
  policy, the "derived visual index" self-description, and the §21
  deferral pattern (map derived from `cargo metadata`). These are verified
  healthy (GUARDRAILS); the move must not churn them.
- Spot-verify lookups yourself (symbols the atlas names) before/after the
  move; a move is the moment stale lookups get caught — fix any you prove
  stale and list them, do not bulk-rewrite the atlas prose.
- Apply T03's ownership outcome exactly: if the README graph was deleted in
  favor of the atlas, the atlas diagram is now load-bearing — check it
  against current pipeline code (phase order/names) as part of this task.

## Out of scope / do not do

- Rewriting the atlas into a spec (it is a derived visual index; specs live
  in T04/T05 successors).
- Adding line-number citations for internal symbols (explicit anti-policy).
- Re-deciding diagram ownership (T03 decided; if you find its premise stale,
  stop that part and report — do not silently reverse).

## Validation

- Atlas lookups you sampled resolve; whole-run diagram appears in full
  exactly once workspace-wide (grep); keep-set/disk values not restated at
  value level in the atlas.
- Inbound links from landed docs resolve to the new home.
- Docs-only: state gates run (expect none beyond link/grep checks).

## Stop / skip conditions

- Stop the move (not the dedup) if T01's ratified home conflicts with a
  consumer you cannot update in this task — land dedup/pointer fixes and
  report the blocker with evidence.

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
in files); validation actually run with results; lookups verified/fixed;
deviations and why; follow-up suggestions (suggestions only).
