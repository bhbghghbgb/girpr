# T03 — girpr: one owner each for the purge keep-set, whole-run diagram, and disk model

- Source: report G3 (lines 177-188), G4 (190-195), G5 (197-201); synthesis
  W2 single-owner direction (765-771).
- Size (revalidate): M. Batch with nothing; checkpoint CP3.
- Depends on: T01 (layout), T02 (README split — owners may live in its new
  homes). T06 depends on this task's diagram-ownership decision.

## Goal

Three duplicated contracts each get exactly one full statement; every other
mention becomes a pointer that keeps the rule *shape* where a reader needs
it: (1) the purge keep-set, currently restated in full at least four times
with granularity drift; (2) the whole-run diagram, currently two diverging
hand-maintained copies; (3) the disk model, stated in the README table and
again in the chunk spec despite its own deferral sentence.

## Suggested commits

1. Commit 1 — purge keep-set: full statement in its single owner (the
   machine-contract home established by T02, or the `purge::keep_set` docs
   if you judge code the better owner — decide once, record why); specs and
   atlas reduced to rule shape + pointer.
2. Commit 2 — disk model: one owner (report direction: chunk-spec successor
   owns the model; operator manual keeps per-mode peak-extra-disk summary
   rows only). Remove the defer-then-restate contradiction.
3. Commit 3 — whole-run diagram: decide the single owner (report direction:
   the atlas, README keeps a link or deletes its graph) and apply the
   losing side. Coordinate the physical move with T06 — this task decides
   ownership, T06 moves/aligns the atlas file.

## Implementation plan

- Before cutting any restatement, verify the surviving owner's text is
  complete and correct against current code (keep-set membership, disk
  numbers per mode) — the copies have already drifted in granularity, so
  do not assume the declared authority is the accurate copy. Reconcile
  differences deliberately; where copies disagree, code decides.
- Keep the rule shape at pointer sites ("expected set + keeps; else purge";
  disk-mode table headers) so a reader mid-spec is not forced away for the
  gist — but no member lists, no duplicated values.
- Follow the tree's own deferral exemplars (GUARDRAILS): `docs/04`'s
  exit/`SUMMARY` deferral and the atlas §21 pattern are the voice to match.

## Out of scope / do not do

- Changing purge behavior, disk modes, or pipeline structure (docs only).
- Rewriting the atlas wholesale (T06) or the chunk spec's procedure (T05).
- Deleting a rationale whose only home is a restatement site — move it to
  the owner first, then pointer-ify.

## Validation

- Grep: keep-set member lists, disk-model values, and whole-run diagram
  each appear in full exactly once; all other sites are shape + working link.
- Each pointer lands on the fact (spot-check every one; state this in return).
- Links resolve; docs-only gates statement is explicit.

## Stop / skip conditions

- Stop an item if the copies disagree in a way code cannot adjudicate
  cheaply — keep the fullest accurate copy as interim owner, pointer-ify
  the rest, and report the unresolved discrepancy as a follow-up suggestion.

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
in files); validation actually run with results; the chosen owner for each
of the three contracts and how drift between copies was reconciled;
deviations and why; follow-up suggestions (suggestions only).
