# T12 — Experiment: move fetch deadline-logic cases to paused clocks

- Source: report F12 (lines 316-342); paused-clock precedent (421-425).
  Read those first, then revalidate each named case in current code.
- Size (revalidate): M, experiment / checkpoint CP11.
- Depends on: T01 (gate invocation only).

## Goal

The fetch deadline-logic cases that currently burn their real deadline
per case (the HYP byte-dribble and stalled-body cases) run on paused
tokio clocks — removing both the wall-clock cost and the load-sensitive
timing flake — provided each converted case proof-runs reliably against
real loopback TCP, and at least one real-socket dribble case stays
real-time as the end-to-end witness.

## Suggested commits

1. One commit per converted case (or per tightly-related pair sharing a
   fixture), each proof-run green on its own. Never one commit hiding
   several conversions behind a single run.
2. A final commit only if a shared fixture (the dribble server) needs a
   paused-clock-safe shape; fixture changes land separately from the
   cases that consume them.

## Implementation plan

- Revalidate each candidate case yourself: the HYP dribble fixture and
  its deadline case, the stalled-body cases against real short
  deadlines, and the fetch/sophon + report-ticker `start_paused`
  precedents that show the pattern this task copies. The dispatch
  prefetch `SlowFetcher` real-sleep case is in scope only if you touch
  that file anyway — otherwise leave it and say so.
- The known hazard is the design center: paused-clock auto-advance
  interacts with real loopback TCP tasks, and a case can stall until
  its outer real-time timeout if the runtime never goes idle waiting.
  Each conversion needs a proof run (repeated, under the suite's normal
  parallelism, not once in isolation) before it counts as converted.
  A case that stalls is reverted to real-time in its own commit scope —
  do not paper over a stall by widening timeouts.
- Keep the outer real-time guards (the multi-second `tokio::time::timeout`
  bounds) as the only real-time waits; do not shrink them to manufacture
  a timing win.
- Keep at least one real-socket dribble case on a real clock as the
  end-to-end witness that the deadline logic works against a live
  socket; name which case you kept and why in your return.
- Time the affected suites before/after in this session; report method,
  repetitions, and figures to the orchestrator (never committed). A
  flake observed during proof runs goes to the orchestrator's flaky
  process with its evidence — it is a finding, not noise to retry past.

## Out of scope / do not do

- Converting cases whose subject is real-clock behavior itself, or any
  case you cannot proof-run repeatedly.
- Shrinking deadlines further on the real-clock path (a prior pass
  already took that win; the floor is what remains).
- Touching production deadline logic to make a test conversion easier;
  a production seam need is a follow-up suggestion for the reviewer.

## Validation

- Each converted case passes repeated proof runs (state the repetition
  count), including under the suite's normal nextest parallelism.
- Converted suites' wall-time before/after returned; the kept
  real-socket witness case identified and passing.
- No case converted by timeout-widening (reviewer greps the timeouts).

## Stop / skip conditions

- Stop a case (keep it real-time) if paused-clock proof runs stall or
  flake; continue with the remaining candidates.
- Return `skipped` overall if no candidate converts cleanly — with the
  proof-run evidence.

## Standing rules (every task)

- Goal over plan: reduce build time on change, test run time, and
  resource use — especially HDD traffic. Improvise where current code
  proves a better shape; state the deviation for the reviewer.
- Validate against current code first; time the affected suites before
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

State: done / skipped (+evidence, per case) / blocked (+question);
commits made per case; validation run with results, proof-run counts,
and timings; the kept real-socket witness; deviations; follow-up
suggestions only.
