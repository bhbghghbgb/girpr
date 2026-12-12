# T06 — Wire the existing target-copy cleanup into the session flow

- Source: report F3 (lines 96-115). Read it first, then revalidate
  against the current script and gate docs.
- Size (revalidate): S/M / checkpoint CP6.
- Depends on: T01 (the gate shape this wiring attaches to).

## Goal

The growth of stale per-fingerprint binary/PDB copies under
`target/debug/build/` is bounded by the existing cleanup script being
part of the documented session flow, instead of depending on a human
remembering a periodic manual run — with the script's own safety
constraint (never concurrently with a build/test/debugger) preserved by
construction in wherever it is wired.

## Suggested commits

1. Commit 1 — the wiring itself (gate-end step, cargo alias, or script —
   choose per the plan) plus the matching prose in the doc that owns
   the gate and the script header if its stated usage changes.
2. Further commits only for sequencing fixes verification forces.

## Implementation plan

- Revalidate the script's contract yourself (what it keeps, what it
  refuses to touch, its between-sessions constraint) and measure the
  current copy accumulation in this session (read-only walk) before
  changing anything.
- Choose the wiring point deliberately. Candidates in order of safety:
  documented end-of-gate step in the gate-owning doc; a cargo alias run
  after test sessions; a script wrapper. Whatever you choose, prove it
  cannot run concurrently with a build/test: a gate-end step runs after
  nextest exits, which satisfies the constraint by sequencing — a hook
  that could overlap a live build does not, and is a stop condition.
  Deleting copies a running debugger holds open fails harmlessly on
  Windows, but sequencing must still be "between sessions", not
  "probably fine".
- Preserve the manual path: the standalone script command stays
  documented for between-session use; wiring adds a cadence, it does not
  replace the tool.
- Verify with a dry run in this session (counts before/after from the
  script's own output, returned to the orchestrator, never committed as
  retained-doc content).

## Out of scope / do not do

- Changing what the script keeps or deletes (its newest-pair rule is the
  contract; a correctness concern there is a follow-up suggestion, not a
  drive-by rewrite).
- `cargo clean` automation or any fingerprint-touching cleanup.
- Wiring anything into CI or hooks the repo does not already have.

## Validation

- Dry run shows the wired invocation reaching the script and reporting
  sane keep/remove accounting; a real run between sessions reclaims copies
  and the next build/test recreates what it needs (demonstrate with a
  scoped build if the session's tree allows).
- The gate doc's sequencing prose matches the wired reality exactly.

## Stop / skip conditions

- Return `skipped` if revalidation shows the accumulation is already
  bounded by some existing cadence you can point to.
- Return `blocked` if the only viable wiring point can overlap a live
  build/test/debugger.

## Standing rules (every task)

- Goal over plan: reduce build time on change, test run time, and
  resource use — especially HDD traffic. Improvise where current code
  proves a better shape; state the deviation for the reviewer.
- Validate against current code first; measure before and after. If a
  premise is stale or unsupported, stop, make no commits for that
  task/part, and return the evidence.
- Implementation must not reference this plan directory or the report
  (no paths, task/finding ids in code, comments, docs, scripts, or
  manifests) — both are deleted when orchestration ends. Keep commit
  messages free of plan references too.
- File/line citations belong only in temporary report/plan files, never
  in retained documentation; retained docs cite own code by symbol plus
  targeted lookup, avoid volatile content where unnecessary, and cite
  referenced projects only by pinned commit hash (line numbers where a
  focused scope is wanted) with a GitHub link.
- Never run the built girpr binary with the repo root (or `.`) as
  `--game-path` — fresh temp directory only, `git status` before/after.
- Run the gate appropriate to the touch and state exactly what was run.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made;
validation run with results (including the dry-run accounting); the
chosen wiring point and its non-concurrency argument; deviations;
follow-up suggestions only.
