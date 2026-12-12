# T19 — Code-comment anchors and whole-tree link integrity after all moves

- Source: report G14 (lines 285-293), G15 structure aspect (295-301),
  C-E1 aspect (499-505); migration decision ratified in T01.
- Size (revalidate): M/L (wide but mechanical). Own checkpoint (CP17).
- Depends on: T01 (anchor decision), and every move/edit task T02-T18
  landed — this is the anchor pass over the settled tree.

## Goal

No code comment, doc, or manifest points at a pre-overhaul location: every
`docs/NN §x.y`-style anchor is rewritten (or preserved, only where T01
explicitly decided preservation and the target exists), depth-relative links
are fixed, and a whole-tree link check over living Markdown passes.

## Suggested commits

1. Commit 1 — code-comment anchors in `src/` + `crates/` + `app/`:
   rewrite to ratified targets/styles (prefer symbol/file anchors over
   section numbers in anything you newly write; do not churn accurate
   internal-symbol comments beyond retargeting).
2. Commit 2 — code-comment anchors in `tools/` + tests + manifests/config
   comments, incl. any remaining ambiguous short-form references (bare
   "docs/05 §4.4"-class refs that resolved in a different tree).
3. Commit 3 — Markdown link repair: every broken internal link/anchor in
   living docs fixed at the pointer side (targets are the ratified homes;
   do not resurrect old paths to satisfy stale links). Frozen archive
   internal links: fix only where the freeze move broke them; historical
   outbound pointers in records may be struck rather than retargeted —
   record the choice per site class.

## Implementation plan

- Inventory yourself: grep tracked files for old-series path/section
  anchors and for relative Markdown links; classify anchor sites
  code/doc/config. Execute T01's preserves-or-rewrites decision literally;
  if T01 left the choice to this task, decide by target existence after
  the moves and record the decision prominently for the reviewer (it
  becomes a persistent-note worthy outcome via your return).
- Anchor targets must exist: verify each rewritten doc anchor against the
  actual heading/section in the target file (`git grep` the heading text).
  A link that resolves to a file but a dead section is still broken.
- The two depth-relative links the report names are the known-hard class;
  find all of their siblings by link-shape grep, not by the two examples.
- Comment edits must not alter documentation meaning beyond retargeting;
  where a comment's cited section was rewritten (T04/T07-T09), retarget to
  the section carrying the same content now — verify by content, not by
  section number resemblance.

## Out of scope / do not do

- Re-editing moved content for substance (retarget only; substance findings
  become follow-up suggestions).
- Adding redirect/alias files unless T01's decision explicitly requires
  them — and then only as that decision specifies.
- Touching submodule contents or pin values.

## Validation

- Whole-tree internal-link check over living Markdown (state method/tool
  and result: zero broken, or each remainder listed with reason).
- Grep evidence: zero old-series anchors remain outside the frozen archive;
  zero references to this plan package/report anywhere in tracked files
  (pre-deletion completeness check — list the grep you ran).
- Touched crates pass scoped check/clippy (comment-only changes expect
  clean; state exactly what ran per area).

## Stop / skip conditions

- Stop per site where the original target content cannot be located in the
  settled tree: leave the text, list the site, report it — never guess a
  target or resurrect an old file to satisfy the pointer.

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
in files); validation actually run with results incl. link-check method and
plan/report-reference grep; unlocatable-target sites (if any); deviations
and why; follow-up suggestions (suggestions only).
