# T14 — Freeze the three research trees into the archive; delete pure duplicates

- Source: report R3 (lines 699-724), R6 (744-749); genre direction W3
  (773-778); §1.1 research-as-evidence assumption (21-25).
- Size (revalidate): L / own checkpoint (CP12). Moves+deletions: the
  reviewer must be able to audit preserved evidence item by item.
- Depends on: T01 (archive home ratified). T15 depends on this task
  (fixtures pointer originates from the frozen location).

## Goal

All three `tools/scripts/*-research/` trees become one clearly frozen
research archive at the ratified home: dated headers, past-tense verdicts,
shipped conclusions present only in their living owners, pure-duplicate
files deleted, unique unabsorbed evidence preserved, scripts/fixtures kept
live per T15, and committed/generated discipline intact through the move.

## Suggested commits

1. Commit 1 — renames/moves into the archive home (per tree, so each tree
   reverts alone), with per-tree header updates (frozen, dated-as-record,
   past-tense fixes) in the moved files.
2. Commit 2 — duplicate deletions: the self-declared condensed-derivative
   file, the duplicated `notes-short` summaries, and any file you prove is
   a pure restatement of a surviving sibling/shipped doc. Before deleting,
   run the preservation audit in the plan below and list it in your return.
3. Commit 3 — cross-tree cleanup: conclusions duplicated into shipped docs
   removed from archive copies (shipped owners keep them), stale internal
   pointers fixed or struck, sensitive identifier material redacted if it
   survives anywhere (see plan), archive index/readme stating what is
   frozen vs live (scripts, fixtures).

## Implementation plan

- Preservation audit first (report names the must-survive evidence):
  ablation causality notes, the Sophon==torrent-minus-editor equivalence,
  CDN Range/206 probe results, three-biz byte-identical manifest finding —
  re-derive the list yourself by reading the trees, then verify each item
  exists in the archive after the move. Your return lists preserved items
  with their new locations; the reviewer checks deletions against it.
- Duplication specifics to verify, not assume: the condensed-derivative
  declaration, the minimal-research conclusions duplicating shipped docs,
  the `notes-short` summaries duplicating `notes/`, and the
  generated-vs-handwritten contradiction about `notes-short` (generator
  script decides which files regenerate). Delete only what your own
  comparison proves duplicate; where a "short" file carries anything the
  long form lacks, keep the unique part.
- Genre fixes: present-tense verdicts -> past-tense record voice; machine-
  local paths and exact inventories stay only as dated record content
  inside frozen files (they are evidence there), never as instructions.
  Headers state the freeze plainly.
- R6 discipline: verify committed/generated claims via the trees'
  `.gitignore`s before and after the move; preserve ignore coverage for
  generated material at the new home. If any tracked file contains the
  sensitive-ish identifier material the report flags, redact it if it
  survives; if its only copy was a deleted duplicate, state that proof.
- Scripts stay live (they are tooling, and T15's fixtures pointer needs
  them); only their surrounding prose freezes. Do not delete tooling.

## Out of scope / do not do

- Re-litigating experiment conclusions (frozen records are not re-run).
- Editing shipped conclusions in docs/01-successor/README to match archive
  wording (shipped docs own shipped conclusions; T05/T16 territory).
- Canonicalizing fixture copies (T15) — preserve both copies byte-for-byte
  through the freeze; T15 dedups deliberately.
- Deleting anything your audit cannot prove duplicate or absorbed.

## Validation

- Preservation list: every must-survive evidence item present post-move
  (state locations); every deletion positively justified as duplicate/
  absorbed (state the surviving copy).
- `.gitignore` coverage: generated material still ignored at new home
  (`git check-ignore` spot-checks; tracked-file list diff explained).
- No living doc links into the old research locations anymore (grep);
  archive headers uniformly mark frozen status.
- Docs/moves only: state gates run explicitly (expect none beyond greps;
  if scripts were touched at all, justify and run their scoped checks).

## Stop / skip conditions

- Stop a deletion where uniqueness is doubtful — keep the file frozen,
  report the doubt; the reviewer/orchestrator disposes. A kept duplicate is
  a follow-up; a deleted unique record is unrecoverable.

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
  instead of restating values. Frozen archive records are the dated-example
  exception: clearly marked as records, never as living contracts.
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
in files); validation actually run with results; preservation audit list
(item -> new location) and deletion justifications (item -> surviving copy);
deviations and why; follow-up suggestions (suggestions only).
