# T02 — Split the root README into the girpr operator manual and dev/agent docs

- Source: report G1 (lines 144-156), G6 (203-214), G15 (295-301); entry-map
  problems in G2 (158-175). Read §1 (19-47) for the audience assumptions.
- Size (revalidate): L / own checkpoint (CP2).
- Depends on: T01 (ratified layout + index). Before T03/T04/T05, whose
  pointers target the homes created here.

## Goal

Root `README.md` becomes the `girpr` operator manual only: what it is,
install/build, run/usage, a short operator quickstart (install → run → read
`SUMMARY`), flag summary via `--help` pointer, exit/`SUMMARY` summary,
logging, write modes, persistent + fast-resume *operator* summaries. The dev
contract — entry-point map, machine contracts in full, fast-resume record
spec, testing mechanics — moves under the girpr dev-docs home ratified in
T01. No fact is lost; each fact gets exactly one full home.

## Suggested commits

1. Commit 1 — new dev-docs files receive the moved dev contract sections
   (entry map, machine contracts, fast-resume record spec, testing),
   edited per the plan below. Links from old locations still work because
   the README is not yet slimmed.
2. Commit 2 — root README slimmed to the operator manual + quickstart, with
   pointers to the dev docs. (Order may invert if that keeps the tree
   coherent at every commit; keep each commit revertable alone.)
3. Commit 3 (if needed) — fix the entry-point table problems in their new
   home (G2): drop the symbol column (lookup is the stated method) *or*
   complete the missing facade rows and explicitly scope the table; record
   which in the commit/return. Coordinate the phase-glue pointer with T06.

## Implementation plan

- Inventory the README's current sections yourself (report's line map is
  from its checkout). Classify each by audience: operator vs dev/agent.
  Anything an unattended operator needs stays; mechanism/rationale depth
  moves.
- G6 dedup inside the split: values/defaults are owned by `--help`
  (generated, trycmd-pinned) + the flag table as index; machine contracts
  keep semantics and rationale only, quoting values minimally. Logging
  facts stated once in full (the manual), flag rows point. Do not delete
  load-bearing *why* content that has no other home — verify a canonical
  home exists before cutting any restatement, and list verified pairs in
  your return.
- G15: quickstart at the top of the slimmed manual, distinct from the full
  contract; surface the manual-verification operator step (currently buried)
  in the operator path where it belongs.
- Home for exit codes/`SUMMARY` keys: keep exactly one full owner. Today
  the README contract owns them and `docs/04` defers correctly — preserve
  that ownership at its new address and update the deferral pointer's target
  (T04 will align the referring side).
- Preserve healthy mechanisms untouched: do not restate `--help` text or
  exit values by hand anywhere in the new layout (GUARDRAILS).

## Out of scope / do not do

- Rewriting `docs/01`-`06`/atlas content (T03-T06).
- Changing any flag, default, exit code, or help text (docs describe code;
  if you find a docs/code disagreement beyond this task's list, report it as
  a follow-up, do not fix code here).
- Preserving the current section order or headings for compatibility.

## Validation

- Every pre-split README section's content is reachable exactly once in
  full (grep spot-checks per moved section; list the pairs in your return).
- Internal links resolve from both the manual and the dev docs; no
  depth-relative links introduced.
- No volatile content added (no counts/line numbers/dates copied over as
  living facts).
- Docs-only unless you touched comments/help-adjacent files — say exactly
  what gates (if any) you ran.

## Stop / skip conditions

- Stop a section's move if its content has no ratified home under T01 —
  keep it in place, finish the rest, and report the homeless section.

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
in files); validation actually run with results; moved-section/canonical-home
pairs verified; deviations and why; follow-up suggestions (suggestions only).
