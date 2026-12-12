# T01 — Ratify target structure, naming, and citation rule; scaffold the docs index

- Source: report §1 assumptions (lines 19-47), §2 inventory/pins (49-81),
  §3 structure evaluation (83-138), §8 open decision (789-798); findings
  G8 (229-237), G14 (285-293), G15 (295-301), C-E1/E2 (498-509), R1
  (670-691), W1 (755-763). The orchestrator points the implementing session
  at this file plus those sections; read them first, then revalidate every
  claim against current code — the report is static evidence, not ground truth.
- Size (revalidate): M/L / own checkpoint (CP1). Everything later rests on
  this decision; a wrong layout here is the most expensive error available.
- Depends on: none. Blocks all later tasks.

## Goal

Decide and ratify, in living docs (not in this plan package): (a) the target
documentation layout for all projects, (b) one naming rule across projects,
(c) the reference-citation rule resolving the §8/R1 conflict, (d) the docs
index skeleton with reading orders, and (e) how the ~96 code-comment anchors
to `docs/NN §x.y` (G14) migrate. Later tasks execute against the ratified
layout; they do not re-decide it.

## Suggested commits

1. Commit 1 — decision record in its living home (index header and/or the
   evidence doc's successor preamble): layout, naming rule, citation rule,
   audience split.
2. Commit 2 — index skeleton: new docs home(s) created with index file(s)
   carrying reading orders (repair chain preserved as an index-ordered
   chain) and per-project entry points; old files still in place, links
   from the index to current locations where a target file does not exist yet.
3. Further commits only if the chosen layout needs stub files to keep the
   index honest. No mass moves in this task — moves belong to the owning
   task per file.

## Implementation plan

- Start from the report's verdict (lines 131-138): hybrid Option C for
  cross-project structure with Option B's README=manual / docs/=developer
  split inside each tool. Validate it against the current tree yourself;
  a complete rewrite is allowed and no current structure or backwards
  compatibility need be preserved — but the ratified result must satisfy:
  per-project colocation, a structural user/dev audience split, lookup docs
  not forced into a reading sequence, frozen research clearly separate from
  living docs, and one learnable naming rule (no colliding numbered series).
  If numbers survive anywhere (e.g. inside the girpr folder only), the index
  must make that unambiguous.
- Audience rule to ratify verbatim in substance: separate user docs from
  dev/agent docs; user docs need not be dumbed down because the tools
  projects are explicitly dev tools for the main projects (their manuals
  may be technical).
- Citation rule to ratify: when referring to specific referenced projects,
  always a specific commit hash (full hash of the current submodule pin),
  with line numbers where a focused scope is wanted, and a GitHub link as
  the source. Resolve §8 explicitly: the report's split-by-claim-weight
  recommendation (R1, lines 688-691) may structure *sequencing* (verdict
  claims first, in T16) but must not weaken the rule for claims presented
  as evidence. State the own-code convention alongside it (symbol +
  targeted lookup, no line numbers) so the two never blur.
- Migration budget: inventory current `docs/NN §x.y` code-comment anchors
  and depth-relative links (G14) yourself; decide preserves-vs-rewrites and
  the anchor style for new comments (prefer symbol/file anchors over section
  numbers). Record the decision; T19 executes it. Note where a
  redirect/alias index for memorized names (`docs/05 §4.1` style) is needed
  during transition — or explicitly decide against one.
- Index skeleton: one docs index (per T01's layout) listing every living
  doc's future home and reading order. The repair chain's order must be
  expressible from the index alone. Do not create empty category files
  speculatively; files are created by their owning tasks.

## Out of scope / do not do

- Moving or rewriting substantive content (T02-T15 own their files).
- Converting reference citations (T16 owns conversion; T01 owns the rule).
- Designing a publishing pipeline/site builder (report §1.5: none; plain
  Markdown only).
- Keeping backwards-compatible paths/redirects beyond what the migration
  decision explicitly records.

## Validation

- The ratified layout covers every tracked Markdown file in the §2 inventory
  (re-inventory yourself; report counts are scale only).
- Every future home named in the index is unambiguous (no colliding numbers,
  no depth-relative assumptions); every submodule pin in §2 is reachable
  from the citation rule as stated.
- Links in files touched by this task resolve. State explicitly that this
  was a decision+skeleton task if no code gates were run.

## Stop / skip conditions

- Stop and return `blocked` (question for the user, via STATE persistent
  notes) if the layout decision requires a product/user decision the tree
  cannot answer — do not guess. Detail-level choices (exact folder names)
  are yours to make and defend; only genuinely open product questions block.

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
(identifiers are passed to the reviewer by the orchestrator — do not record
them in files); validation actually run with results; the ratified layout,
naming rule, and citation rule as landed in living docs; deviations and why;
follow-up suggestions (suggestions only — the reviewer disposes).
