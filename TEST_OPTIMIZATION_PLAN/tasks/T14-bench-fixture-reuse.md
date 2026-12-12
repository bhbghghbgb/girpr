# T14 — Stop the girsync criterion bench rebuilding its whole fixture per sample

- Source: report F13 (lines 344-361). Read it first, then revalidate
  against the current bench sources.
- Size (revalidate): S/M, low priority / checkpoint CP13.
- Depends on: T02 if it landed (the bench builds against the shared
  target dir then; if T02 was skipped, this task still stands alone).

## Goal

The hand-run girsync criterion bench stops paying a full fixture build
(trees of thousands of tiny files / multi-MiB large files, then deletion)
inside every criterion sample, building each shape once per bench
function instead — with the bench header stating plainly what the
changed bench now measures. Developer time only; this package is
outside every gate.

## Suggested commits

1. Commit 1 — the bench restructure (`iter_batched` setup hoisted to
   once-per-shape construction) plus the header/comment correction
   stating the new measurement meaning.
2. Further commits only if verification forces a shape correction.

## Implementation plan

- Revalidate the bench loops yourself: confirm both walk and hash are
  read-only over the fixture tree (the premise that makes reuse sound),
  and inventory every shape/scale the bench builds.
- The validity trade-off is the task, not a footnote: per-sample rebuild
  measures closer to cold reads; build-once measures the OS-cache-hot
  path. Re-walking one tree across samples is only honest if the header
  says so. If you judge the cold-read measurement to be the bench's
  actual purpose, return `skipped` with that argument — preserving a
  measurement's meaning outranks saving hand-run minutes.
- Consider the middle shape the code affords (e.g. build once per bench
  function, still construct fresh per function invocation pattern
  criterion uses) and defend whichever you land in the header in durable
  terms — what is measured, what is excluded, no timing figures in
  committed text.
- Hand-run evidence only: time a bench invocation before/after in this
  session (a bounded run, not a full criterion campaign), and confirm
  the bench still compiles and produces sane relative numbers between
  shapes. Return method + figures to the orchestrator.

## Out of scope / do not do

- Adding the bench to any gate, or moving it into the workspace.
- Changing what walk/hash measure, scales, or assertion content.
- Touching the manual-tests or io-profile packages.

## Validation

- Bench compiles and completes a bounded hand run; relative shape
  ordering sane vs the before run (returned, not committed).
- Header text states the new measurement meaning accurately (reviewer
  checks the claim against the code).
- No gate document changed to imply the bench is gate-run.

## Stop / skip conditions

- Return `skipped` if reuse would silently change what the bench
  measures and no honest header can carry that — or if the walk/hash is
  not in fact read-only over the fixture.
- This task never blocks finish: if skipped, record and move on.

## Standing rules (every task)

- Goal over plan: reduce build time on change, test run time, and
  resource use — especially HDD traffic. Improvise where current code
  proves a better shape; state the deviation for the reviewer.
- Validate against current code first; time the affected hand-run before
  and after. If a premise is stale or unsupported, stop, make no commits
  for that task/part, and return the evidence.
- Implementation must not reference this plan directory or the report
  (no paths, task/finding ids in code, comments, docs, or manifests) —
  both are deleted when orchestration ends. Keep commit messages free of
  plan references too.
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
validation run with results and bounded-run timings; the measurement-
meaning statement as landed (or the skip argument); deviations;
follow-up suggestions only.
