# T04 — Scope the girsync cache backup-publish flush for tests that do not assert publish durability

- Source: report F9 (lines 252-268); F8 (224-250) for what T03 already
  removed. Read those first, then revalidate against current code.
- Size (revalidate): S/M, conditional / checkpoint CP4.
- Depends on: T03 outcome (done, or skipped with its audit evidence
  available). If T03 was skipped, this task re-derives the remaining
  exposure itself before touching anything.

## Goal

Whatever file-backend cache publishes remain after T03 stop paying a
full-file `sync_all` in tests that do not assert publish durability —
via a test-only seam mirroring the existing flush-skip patterns — while
production publish behavior, including flush-before-final-name ordering,
is byte-for-byte unchanged.

## Suggested commits

1. Commit 1 (only if justified) — the seam itself (test-only carrier,
   following the harness's existing injected-data pattern rather than a
   new env hook; see plan) with its production-default behavior pinned
   by an existing or new assertion.
2. Commit 2 (only if justified) — wiring the remaining non-publish-
   focused cache tests onto the seam, per coherent cluster.

## Implementation plan

- First quantify what is left: after T03, which tests still publish a
  cache file, and of those which assert publish durability/atomicity
  vs merely needing a published file to proceed. If measurement shows
  the remaining fsyncs are negligible or every remaining publisher
  asserts durability, return `skipped` with that evidence — conversion-
  first was the report's order, and a seam built for nothing is churn.
- Revalidate the publish path (`flush_copy` and its callers in the cache
  crate's backup publish) and the existing no-fsync precedents
  (girsync `TestHooks`, util-ini env hook) before choosing the carrier.
  The injected-data precedent is the starting point; girsync's own
  design notes argue against env hooks for its binary — engage that
  argument explicitly wherever you land.
- The seam must be incapable of leaking into production defaults: unset
  means flush, exactly as today. Keep at least one test asserting the
  production-default flush at the publish boundary.
- Time the affected cache/girsync suites before/after in this session;
  report method + figures to the orchestrator (never committed).

## Out of scope / do not do

- Changing publish atomicity, ordering, naming, or the copy itself in
  production configuration — any such need is `blocked`, not a drive-by.
- Re-auditing T03's conversions or converting more cases to the mem
  backend (that task is closed; suggest follow-ups instead).
- Relaxing durability anywhere outside the cache publish seam.

## Validation

- Cache-crate and girsync suites green; a production-default flush pin
  exists and passes with the seam unset.
- Grep account: every remaining unconditional publish-time `sync_all` is
  either production code (intended) or a test asserting durability
  (intended) — the reviewer can re-run it.
- Before/after suite timings returned.

## Stop / skip conditions

- Return `skipped` if post-T03 exposure is negligible or all remaining
  publishers assert durability — with the measurement as evidence.
- Return `blocked` if the only workable seam would alter production
  publish semantics.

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

State: done / skipped (+evidence) / blocked (+question); commits made;
validation run with results and timings; the remaining-exposure account;
deviations; follow-up suggestions only.
