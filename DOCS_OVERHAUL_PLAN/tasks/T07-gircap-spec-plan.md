# T07 — gircap: spec/plan factual fixes, missing contract docs, module map

- Source: report §4A stale claims A1-A3, A7-A11 (lines 348-359, 381-402),
  missing docs D3-D5 (487-496), structure notes E1/E2 for these files
  (499-509); scope read (339-345).
- Size (revalidate): L / own checkpoint (CP6).
- Depends on: T01 (layout/naming — capture docs drop the colliding numbers
  per the ratified rule). T09 depends on this task.

## Goal

Make the gircap spec and plan successors *true and complete* at their
ratified homes: every stale enumeration/claim in A1-A3/A7-A11 corrected
against manifests and code, the missing env/help/SUMMARY contract material
(D3/D4) added, small coverage gaps (D5) closed, and exactly one module map
(`lib.rs`) that the plan links to instead of restating.

## Suggested commits

1. Commit 1 — spec successor: A1/A2 dependency clauses rewritten (prefer
   deleting enumerations and pointing at manifests — that is also T09's
   single-owner outcome; do the factual correction fully here), A3 recorded-id
   set sentence fixed against `selfcheck` code, D3 env/help/exit mapping
   added to the CLI section, D4 SUMMARY field tables (or an explicit
   code-authority declaration) added.
2. Commit 2 — plan successor: A7 test-tree rewritten in terms of the actual
   `[[test]]` roots or deleted (the plan itself says to search symbols, not
   judge by the tree), A8 `bounded_store` covered via the A2 fix, plan's
   module coverage replaced by a link to the single `lib.rs` map.
3. Commit 3 — `lib.rs` module-map completion (A9: `encoding`, `pathmap`,
   `rejections`, `tasks` rows) plus A10 README bundle-tree comment
   fix-or-delete and A11 design-notes filename labels, wherever those files
   live after T01. Freeze note for letter-suffixed sections (E2) in the
   spec successor header.

## Implementation plan

- Verify every claim against its manifest/code site yourself (the report
  names both sides for each item). Where the report says "delete the
  enumeration, point at the manifest", prefer that over maintaining a
  corrected-but-rotting list — T09 will finish the ownership wiring, you
  leave no false enumeration behind.
- D3 material is currently only in code: `GIRCAP_LOG_FILE_LEVEL`,
  `GIRCAP_TEST_ZERO_BACKOFF`, `--help`/`--version` -> 0, missing-subcommand
  -> 1. Document from code (`src/cli/mod.rs`, `src/run/mod.rs` sites named
  in the report), not from memory.
- D4: compact field tables from `src/run/mod.rs` SUMMARY construction, or
  an explicit "code owns the field list" declaration with a pointer. Either
  closes the gap; prose-only is what exists today and is the finding.
- The A-ID vocabulary stays single-sourced here (GUARDRAILS): fix A3's
  sentence only, never touch the vocabulary or its test.
- Naming: apply T01's rule (unambiguous project-prefixed or foldered names);
  capture README's docs table must use paths that resolve in exactly one
  tree (E1).

## Out of scope / do not do

- Schema-owned fixes A4/A12/B9 (T08) and the dedup web B1-B10 (T09) —
  do not pre-empt them beyond leaving no false statements behind.
- Differ-doc fixes A5/A6/D1/D2 (T11) and volatile tables C1/C4/C5 (T18
  sweep; if a table you must rewrite for A-claims contains volatile
  material, date-or-delete it then and note it).
- Changing capture behavior, exit codes, or env vars to match docs.

## Validation

- Each A/D item greps clean at its site (false clause gone; new material
  present and code-accurate — spot-check constants/values you wrote).
- `lib.rs` map covers every declared module; plan contains no second map.
- Links resolve under the new names; if you touched `lib.rs` doc comments,
  run the scoped gate for the capture crate (check/clippy/doc as the repo
  testing docs prescribe) and state it.

## Stop / skip conditions

- Stop an item whose code/manifests contradict both the report and the doc
  in a way you cannot adjudicate — keep the doc's safest accurate form,
  finish the rest, report the discrepancy.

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
in files); validation actually run with results; enumeration-delete-vs-fix
choices per item; deviations and why; follow-up suggestions (suggestions only).
