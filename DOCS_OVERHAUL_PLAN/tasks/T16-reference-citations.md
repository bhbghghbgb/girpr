# T16 — Reference-project citations: specific hash + line + GitHub link for verdict claims

- Source: report R1 (lines 670-691), R2 citation aspect (693-697), C-E3
  (510-512), §2 pins (73-81), §8 (789-798). Rule ratified in T01.
- Size (revalidate): L / own checkpoint (CP14). Proofing-dominated work;
  split commits by file/area so any file reverts alone.
- Depends on: T01 (rule ratified), T05 (evidence successor exists), T07
  (capture spec E3 site settled).

## Goal

Every load-bearing reference-project claim in living docs carries an
auditable citation: the specific pinned commit hash, the line where a
focused scope is wanted, and a GitHub link — verified at the pin, not
copied from the report. Bare provenance labels in shipped tables/help-text
prose become pointers instead of evidence-shaped claims.

## Suggested commits

1. Commit 1 — evidence successor (docs/01 successor from T05): inventory
   every reference-project verdict claim; convert each to hash+line+link
   verified in the submodule checkout at its current pin. Commit per
   project-area if the file splits naturally.
2. Commit 2 — remaining living docs with verdict-grade claims (capture
   spec E3 site; any others your grep inventory proves): same conversion,
   or reduction to the measured fact alone where the external claim cannot
   be pinned (E3's stated alternative).
3. Commit 3 — shipped-surface sweep: bare provenance labels in tables/help
   prose stripped to pointers (help-adjacent text changes only with its
   trycmd pin updated in the same commit and the cli-contract gate run).
4. Commit 4 (if the inventory warrants) — code-comment parity claims:
   apply T01's ratified rule proportionately; routine symbol+lookup
   comments for *internal* code are untouched (different convention).

## Implementation plan

- Build the inventory yourself: grep tracked docs/comments/help for
  reference-project names and provenance labels; classify each site
  verdict-claim vs routine parity vs bare label. Your inventory (counts by
  class — for your return, never written into living docs as volatile
  tallies) scopes the commits above.
- Verify every converted citation in the submodule working tree at the
  *current* pin (`git submodule status` first — pins may have moved since
  the report; if a claim no longer holds at the pin, that is a finding:
  correct or delete the claim with evidence, never cite a line you did not
  read). Full 40-hex hash; line(s) where focused; canonical GitHub blob URL.
- Sequencing by claim weight is allowed (verdict claims first — report R1);
  weakening the rule is not (standing rule: always hash+line-where-focused+
  link for specific referenced projects). If the long tail proves too large
  for one task, convert verdict claims fully, list the remaining routine
  sites precisely as follow-up suggestions, and stop — reviewer disposes.
- Owned-code citations stay symbol+lookup throughout (T01 rule); do not add
  line numbers to internal references while converting external ones.

## Out of scope / do not do

- Bumping submodule pins to make citations easier, or editing submodule
  contents (read-only evidence).
- Re-litigating verdicts: if a claim fails at the pin, fix/delete the claim;
  do not change girpr behavior to match a reference project.
- Girsync prose (no external citations exist there — GUARDRAILS; grep proves
  it, then leave it alone).
- Writing the inventory, counts, or conversion history into living docs.

## Validation

- Spot-proof list in return: every converted verdict citation with the
  submodule file/line you read; reviewer re-checks a sample at the pins.
- Grep: no bare provenance label remains presented as evidence in shipped
  docs/help; no citation lacks hash or link; no internal-symbol line numbers
  introduced.
- If help text changed: trycmd/cli-contract gate run and green (state it);
  otherwise docs-only statement explicit.

## Stop / skip conditions

- Stop per claim (not per task) where the pin moved and the claim's truth is
  undecidable cheaply: strike or qualify the claim, list it in your return.
- If pin drift invalidates the report's evidence broadly, finish verdict
  claims you can prove, return the drift evidence, and let the reviewer
  decide scope — do not silently mass-delete verdicts.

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
  instead of restating values. (Citation line numbers for *reference
  projects at a pin* are the sanctioned exception — they are the address,
  not volatile prose.)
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
in files); validation actually run with results; pin set verified, inventory
by class, claims corrected/struck with reasons, remaining tail (if any) as
precise follow-up suggestions; deviations and why.
