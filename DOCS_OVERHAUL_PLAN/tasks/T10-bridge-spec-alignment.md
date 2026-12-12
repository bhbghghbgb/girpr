# T10 — Bridge spec (docs/05 successor): girpr-side alignment only

- Source: report B1 girpr side (lines 410-417), B3 volatile sentence (420-427),
  G13/C5 count (271-283, 468-470); negatives P7/P8 (543-549) and girpr
  bridge negatives (325-328) bound what must not churn.
- Size (revalidate): S/M. Batch CP9 with T11.
- Depends on: T01 (layout), T09 (capture side settled: spec §2 owns the
  enumeration pointer target, spec §8 defers here, schema owns error shape).

## Goal

Align the bridge spec's girpr-side leftovers with the new ownership web —
shrink its shared-leaf enumeration to a pointer, remove its volatile
capture-case count, and confirm its volatile-field sentence stands as the
correct reference the other docs were fixed to match — while preserving
everything the report verified accurate in this file.

## Suggested commits

1. Commit 1 — §10 shared-leaf enumeration shrunk to a link to its single
   owner (per T09's outcome); no other §10 substance changes.
2. Commit 2 — volatile count removed: "capture cases" named as the set, no
   number in the living contract (the count is enumerable from the test
   file if ever needed; do not restate it).
3. Commit 3 (only if your verification finds drift) — volatile-field
   sentence: confirm it matches code and T08/T09's fixed text; change only
   if code proves the bridge copy wrong (report says it is the correct side —
   re-verify, do not assume).

## Implementation plan

- This file is the authority others now defer to (T09): treat preservation
  as the default. Verified-accurate material includes driver claims
  (repair-mode usage, purge-only keying), verify precondition, resolution
  order, module-tree §9, and the delegation of mechanics to
  `artifact_server.rs` docs. Any change beyond the three items above needs
  code evidence in your return.
- Move the file to its ratified home (T01) if T09/T01 sequencing left it in
  place; update the capture spec's new pointer target in the same series.

## Out of scope / do not do

- Rewriting bridge procedure, driver claims, or the delegation style.
- Re-restating capture-side contracts (schema/error shapes) — pointer only.
- Touching test code to make counts true (the count leaves the doc; tests
  are untouched).

## Validation

- Grep: no shared-leaf enumeration and no capture-case count remain in the
  bridge successor; volatile sentence matches code and the fixed spec/schema
  texts (state sites checked).
- Links to/from the bridge successor resolve (capture spec §8 pointer,
  schema pointers).
- Docs-only: state gates run explicitly.

## Stop / skip conditions

- If verification shows a "verified accurate" claim has gone stale since
  the report, fix only that claim with code evidence and flag it prominently
  in your return for the reviewer — do not broaden into a rewrite.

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
in files); validation actually run with results; preservation checklist for
verified claims; deviations and why; follow-up suggestions (suggestions only).
