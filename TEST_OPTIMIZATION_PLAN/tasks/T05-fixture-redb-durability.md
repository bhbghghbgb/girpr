# T05 — Relax durability only on test-fixture redb setup transactions

- Source: report F6 (lines 166-190). Read it first, then revalidate
  against current code — counts are scale only.
- Size (revalidate): M / own checkpoint (CP5). Mechanical, but the diff
  is wide; the checkpoint is alone for that reason.
- Depends on: T01 (gate invocation only).

## Goal

Test-fixture/setup redb transactions across the workspace stop paying
durable-commit fsyncs for data that is rebuilt per test, via a test-only
fixture helper that sets non-durable commits on setup transactions —
while every production commit path keeps its pinned `Immediate`
durability and its existing pin tests keep passing untouched.

## Suggested commits

1. Commit 1 — the fixture helper itself (in the shared test-support
   home the audit points to), with unit coverage proving what it sets.
2. One commit per adopting area (per crate/module cluster, heaviest
   fixture sites first), each green on its own. Never a single
   workspace-wide rename commit.

## Implementation plan

- Re-inventory `.commit()` fixture call sites yourself (the report's
  count and hotspots are a starting map, not ground truth). Classify
  each site: pure fixture setup (data exists only so the test can run)
  vs a commit that is part of the behavior under test (e.g. a writer's
  own flush/commit). Only the former converts.
- Revalidate the production pins before touching anything: the batched
  writers' explicit `Durability::Immediate` and the leaf tests asserting
  it. Those tests are the guardrail — if your change needs to edit one,
  you are in the wrong place; stop.
- Place the helper where fixture construction already lives for each
  area (shared tempdir test-support, fast-resume test support, redb-batch
  test support) rather than forcing one shape everywhere; the common
  property is "setup transaction, data rebuilt per test, crash not under
  test", named in the helper's docs in durable terms (no volatile
  counts, no plan references).
- Sites exercising crash/durability semantics, recovery, or reopen-after-
  commit behavior stay durable — a fixture helper that hides the very
  fsync a case exists to observe is a false optimization.
- Time a representative db-heavy suite before/after in this session;
  report method + figures to the orchestrator (never committed).

## Out of scope / do not do

- Any production-path commit, durability default, or batching threshold.
- The girpr fast-resume integration seam (T13 owns that design question;
  this task's helpers may inform it, non-blockingly).
- Girsync cache commits (T03/T04 territory).

## Validation

- Suites for every touched crate green; production durability pin tests
  pass unmodified.
- Grep account for the reviewer: converted sites are fixture/setup only;
  production commits unchanged (diff-visible).
- Before/after timings for at least one db-heavy suite returned.

## Stop / skip conditions

- Stop a site/cluster if its commit is under test; keep it durable and
  say why in the return.
- Return `skipped` if re-inventory shows fixture commits are already
  non-durable or negligible.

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

State: done / skipped (+evidence) / blocked (+question); commits made
per cluster; validation run with results and timings; converted-vs-kept
accounting; deviations; follow-up suggestions only.
