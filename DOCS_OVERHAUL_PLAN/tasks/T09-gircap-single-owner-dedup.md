# T09 — gircap: single-owner dedup across spec, plan, README, schema, and bridge pointers

- Source: report C-B items B1-B10 (lines 410-449). Negatives P3-P5
  (531-539) name the delegation patterns to imitate.
- Size (revalidate): L / own checkpoint (CP8). The dedup items interlock;
  splitting commits per item keeps each revertable.
- Depends on: T01 (layout), T07 (spec/plan corrected), T08 (schema owns
  error-shape record + version authority). T10 depends on this task.

## Goal

Every gircap contract stated multiple times gets one full owner and pointers
elsewhere: shared-leaf enumeration, decisions table, error-shape contract,
bridge procedure, output channels, test-runner contract, exit table, gzip
rule, and the plan's bridge-scope restatement. Drifted copies are reconciled
to code at their new single home, not merely deleted.

## Suggested commits

1. Commit 1 — B1: delete the README shared-leaf enumeration (one-line
   pointer to the spec's ownership section); shrink the bridge spec's
   girpr-side enumeration to a link (coordinate the docs/05 side with T10 —
   land the capture side here, list the bridge side for T10).
2. Commit 2 — B2+B10: delete the spec's verbatim decisions table (plan §0
   keeps it or vice versa — exactly one home remains, the other links);
   plan §1 bridge-scope material becomes a two-line pointer.
3. Commit 3 — B3: schema owns the error-shape record (per T08); spec keeps
   one measured table (delete its in-doc repeat); fix the volatile-field
   sentence everywhere to the code-true form (bridge doc was correct).
4. Commit 4 — B4: spec §8 shrinks to the gircap-facing consumer contract +
   pointer to the bridge spec; girpr-internal citations leave the spec.
5. Commit 5 — B5, B6, B7, B8 smaller repeats: one authority each for output channels
   (spec), test-runner contract (one home, other links), exit table (code
   doc owns; spec points — reconcile the writer-error divergence to code),
   gzip rule (schema + hash crate doc own their halves; differ/plan point).

## Implementation plan

- For each item, verify the surviving owner's text against code *before*
  pointer-ifying the copies (copies have drifted: B1 README list rotted,
  B3 volatile sentence, B5-B8 exit-table divergence). Reconcile to code;
  list verified owner/copy pairs in your return.
- Imitate the patterns the report certifies (P3/P5): README already
  delegates CLI facts correctly; design-notes own the gate comparison and
  plan/differ link to it. Same voice, same pointer style.
- Bridge ownership: the bridge spec (`docs/05` successor) is the authority
  for bridge procedure (P7). This task makes the capture spec defer to it;
  T10 aligns the bridge doc's own enumeration/count leftovers.
- Measured tables referenced by B3/C1: if a table's only value is measured
  live-API evidence, T18 owns its date-or-delete disposition — here, ensure
  the spec's surviving table is the schema-pointed one and note the rest
  for T18 rather than silently keeping undated tables as contracts.

## Out of scope / do not do

- Rewriting schema truth (T08) or spec facts (T07) beyond ownership wiring.
- Editing the bridge spec's substance (T10) — enumeration shrink from the
  girpr side is T10's commit, listed explicitly in your return.
- Deleting rationale whose only home is a copy being pointer-ified: move it
  to the owner first.

## Validation

- Grep per contract: full statement appears exactly once; every pointer
  resolves and lands on the fact (spot-check all; say so in return).
- No enumeration of shared leaves, exit values, or error shapes remains
  duplicated in living docs.
- Docs-only (plus any doc-comment touches): state gates run exactly.

## Stop / skip conditions

- Stop an item if the presumed owner lacks the content and you cannot
  verify a correct full statement from code cheaply — keep the best copy
  as interim owner, pointer-ify the rest, report the gap.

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
in files); validation actually run with results; owner/copy pairs verified
per item incl. what T10 must still do on the bridge side; deviations and
why; follow-up suggestions (suggestions only).
