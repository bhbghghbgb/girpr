# T03 — Audit girsync file-backend cases and convert those that never read the cache file

- Source: report F8 (lines 224-250); negatives on the mem seam (418-420).
  Read those first, then revalidate per call site — the report's counts
  are scale only.
- Size (revalidate): L / own checkpoint (CP3). The work is reading
  assertions, not mechanical renames; budget accordingly.
- Depends on: T01 (gate invocation only; the audit itself is
  independent).

## Goal

Every girsync case that currently runs against the file-backed cache but
asserts only records/trees (never the `girpr-cache` file itself) runs
against the in-memory backend instead, dropping the per-case 1 MB file
create + durable commits + read-only reopen — and, as a consequence, the
cache backup-publish most of those cases pay today. Cases whose
assertions genuinely need the file stay file-backed, with the reason
visible at the call site.

## Suggested commits

1. One commit per coherent cluster (e.g. per assertion theme or per
   contiguous region of `tools/sync/tests/sync.rs`), never one giant
   rename commit and never a mix of converted and deliberately-kept
   cases without the keep-reason recorded. Each cluster commit must pass
   on its own so the reviewer can revert a cluster.
2. A final commit only if the harness needs a small addition the audit
   proves necessary (e.g. a clearer keep-on-file helper or comment
   convention); harness changes land separately from case conversions.

## Implementation plan

- Revalidate the harness contract yourself in
  `tools/sync/test-support` (the `*_mem` runners, `recs_of` against the
  memory backend, `forget_memory_cache`, and the process-shared,
  path-keyed registry) and the report's measured call-site counts.
- Audit every file-backend `sync(`/`update(` call site in the girsync
  suites individually: what does the case assert — records/trees, or the
  cache file's bytes/existence? Convert only the former. For two-command
  cases on the same folder that must start cold, the conversion must
  include the `forget_memory_cache` call the harness contract requires;
  a converted case that silently inherits a warm cache is a false pass,
  not an optimization.
- Where a case stays file-backed, make the reason legible at the site
  (existing comment conventions first; suggest, do not invent silently).
- Watch for second-order assertion coupling: a case asserting records
  read back through the file it left may still be convertible if
  `recs_of` works against memory — verify per case, do not assume from
  the runner name.
- Time the girsync suites before/after in this session and report method
  + figures to the orchestrator (never committed).

## Out of scope / do not do

- Touching the production cache, publish path, or flush policy (T04 owns
  the scoped question that remains after this conversion).
- Converting cases that assert cache-file bytes/existence, publish
  behavior, or cold-cache-on-second-run semantics without the required
  forget call.
- Any girpr/gircap test changes.

## Validation

- Girsync suites green under the documented gate (scoped nextest for the
  girsync packages plus the workspace gate if the harness changed).
- A grep-level account the reviewer can re-run: remaining file-backend
  call sites, each with its keep-reason; converted sites use the mem
  runners.
- Repeat-run sanity for converted two-command cases (no order-dependent
  warm-cache leakage): run the converted cluster twice in one session.

## Stop / skip conditions

- Stop the affected cluster (not the task) if a case's assertions turn
  out to need the file; record it as kept with reason and continue.
- Return `skipped` only if revalidation shows the mem runners cannot
  express cases the report counted as convertible.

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
cluster-by-cluster; validation run with results and suite timings;
converted-vs-kept accounting with keep-reasons; deviations; follow-up
suggestions only (the reviewer disposes).
