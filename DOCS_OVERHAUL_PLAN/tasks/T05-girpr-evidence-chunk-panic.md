# T05 — girpr: evidence, chunk-spec, and panic-audit successors (docs/01, 02, 06)

- Source: report G9 (lines 239-245), G11 (256-262), R2 (693-697); chain
  preservation in §3 verdict (131-138); negatives for docs/06 §1 (314-319).
- Size (revalidate): M. Batch CP5 with T06.
- Depends on: T01 (layout — the chain becomes index-ordered), T02 (houses
  the pointers these files defer to).

## Goal

Land the three remaining girpr series files at their ratified homes as the
successors of docs/01 (evidence/verdicts), docs/02 (chunk spec), and
docs/06 (panic audit) — with the repair chain's reading order preserved via
the index, the known factual errors fixed, and no churn to claims the report
verified as accurate.

## Suggested commits

1. Commit 1 — docs/01 successor moved/rewritten as the evidence file: five
   reference-project bullets (R2: the ReleaseRepo source is missing today),
   citation posture aligned with T01's ratified rule (bulk conversion is
   T16; this task makes the file structurally ready and fixes the list).
2. Commit 2 — docs/02 successor: fix the wrong-file claim (G9:
   `window_download_chunks` lives in the `inplace/window` module, not
   `inplace.rs`); keep the core procedure and Step 6/7 substance; apply
   T03's disk-model/keep-set pointers (do not re-restate).
3. Commit 3 — docs/06 successor: fix the §2 framing (G11: production bound
   is the jobs driver, the whole-plan driver is a test seam only). §1 table
   and pinning tests verified accurate — touch nothing there.

## Implementation plan

- Validate each fix against code yourself (symbol lookup for G9/G11; the
  submodule list via `.gitmodules`/`git submodule status` for R2). Report
  line numbers in the source column are checkout-specific evidence.
- The chain (evidence -> chunk spec -> as-built specs) stays one argument:
  do not split these files by document kind. Reading order lives in the
  index (T01/T20), not in filename numbers — unless T01 ratified keeping
  numbers inside the girpr folder, in which case keep them consistent.
- docs/01's own-code convention (symbol + lookup, never line numbers) is
  deliberate — keep it; reference-project verdict citations follow the
  T01/T16 rule. Do not blur them while editing the preamble.
- Any staleness beyond G9/G11/R2 that you prove against code while moving
  these files: fix in place and list it; unproven suspicions become
  follow-up suggestions, not silent rewrites.

## Out of scope / do not do

- Converting reference citations to hash+line+link (T16) — beyond making the
  R2 list correct and the file ready for it.
- Editing docs/03/04 (T04), the atlas (T06), or the bridge spec (T10).
- "Improving" verified-accurate tables/diagrams (GUARDRAILS).

## Validation

- G9/G11 symbols resolve at the stated locations; R2 list matches
  `.gitmodules` exactly (all five projects).
- Chain reading order is expressible from the index; internal links resolve.
- Docs-only touch: state gates run (expect none beyond link/grep checks).

## Stop / skip conditions

- Stop a file's move if T01's layout for it is ambiguous — finish the other
  files and report the ambiguity; do not invent a competing layout.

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
in files); validation actually run with results; any extra proven-stale
fixes made in passing; deviations and why; follow-up suggestions only.
