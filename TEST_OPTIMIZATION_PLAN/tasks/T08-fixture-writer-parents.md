# T08 — Stop fixture file writers re-creating parent directories per file

- Source: report F11 (lines 295-314); F10 (270-293) for the sibling
  TempDir costs. Read those first, then revalidate in
  `crates/tempdir/src/test_support.rs`.
- Size (revalidate): S, measure first / checkpoint CP7 (with T07, same
  crate).
- Depends on: T07 (same crate; sequenced so the two diffs do not
  collide).

## Goal

Fixture trees written through `wfile` / `write_game_file` pay one
parent-directory walk per directory instead of one per file, without
ever handing a test a path whose parents were deleted mid-flight — or,
if no shape achieves that safely, a measured skip with the evidence.

## Suggested commits

1. Commit 1 (only if justified) — the memoization/builder-scoped change
   in the two helpers, with unit tests covering repeat-write and
   delete-then-rewrite sequences.
2. No commit if the measurement says skip; the skip evidence is the
   deliverable.

## Implementation plan

- Revalidate the helpers' current shape (`create_dir_all(parent)` before
  every write) and inventory their call patterns: single writes vs
  whole-tree builders. The report's caution is the design constraint:
  a process-wide memo keyed by parent path must not cache across roots a
  test deletes mid-flight (`TempDir::at` clears chosen paths), and
  threaded `cargo test` use needs synchronization.
- Prefer the safer shape the report points at: memoize within a single
  builder call that writes a whole tree, where invalidation is by
  construction, over a process-global cache whose invalidation is
  guesswork. If you conclude a synchronized process memo is safe,
  defend the delete-then-rewrite case explicitly (test it).
- Measure first, per the report: instrument or time a fixture-heavy
  suite's tree-building phase before/after in this session. This is a
  small win; if the delta is inside noise, return `skipped` with the
  figures — a small win not worth its risk is a correct outcome here.
- Under nextest each test is its own process, so any memo's lifetime
  matches the test's; under `cargo test` threads share it. Both
  executions must be correct, not just fast under one.

## Out of scope / do not do

- Changing `TempDir` itself (T07), public helper signatures beyond what
  the optimization strictly needs, or any call-site rewrites outside the
  two helpers.
- Caching across `TempDir::at` clears or across test processes/runs.

## Validation

- `girpr-tempdir` suite green plus new unit coverage for the
  delete-then-rewrite sequence the design claims safe.
- A fixture-heavy consumer suite green and timed before/after; figures
  returned to the orchestrator.
- Threaded (`cargo test`) sanity run of the touched crate if shared
  state was introduced.

## Stop / skip conditions

- Return `skipped` if measurement does not support the change, or if
  the only safe shape is builder-scoped and no builder calls the helpers
  in a pattern that benefits — with evidence either way.
- Return `blocked` if correctness requires changing the helpers'
  contracts beyond this task's scope.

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

State: done / skipped (+evidence) / blocked (+question); commits made if
any; validation run with results and the before/after measurement that
justified landing or skipping; deviations; follow-up suggestions only.
