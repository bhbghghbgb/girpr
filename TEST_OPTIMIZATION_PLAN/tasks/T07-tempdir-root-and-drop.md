# T07 — Trim repeated root/drop syscalls in TempDir

- Source: report F10 (lines 270-293); scratch-policy negative finding
  (404-409). Read those first, then revalidate in
  `crates/tempdir/src/lib.rs`.
- Size (revalidate): S/M / checkpoint CP7 (with T08, same crate).
- Depends on: T01 (gate invocation only).

## Goal

`TempDir::new` stops re-running `create_dir_all(root())` on every call
(the root is never deleted by design, so per-process memoization buys
the same guarantee for one walk), while `TempDir::absent`'s free-name
probe guarantee and the `Drop` leak reporting keep their semantics
unless a narrower, measured change preserves them.

## Suggested commits

1. Commit 1 — root-creation memoization (`Once` or equivalent) in
   `TempDir::new`, with its unit test proving the root exists after the
   call and under concurrent/threaded use.
2. Commit 2 (only if measured and safe) — any justified narrowing of the
   `Drop` leak probe, separately revertible from commit 1.

## Implementation plan

- Revalidate each syscall site yourself: the per-call root creation in
  `new`, the probe create/delete/stat in `absent` (via `uncreated_path`),
  the remove-then-stat sequence in `at`, and the `symlink_metadata` leak
  probe ending every `Drop`. The documented invariants are the spec:
  nothing removes the root; `absent` guarantees the handed-out name was
  free under the root even against a killed run's leftovers.
- Land the `Once` memoization first — it is the low-risk win. Its
  correctness argument must cover: first-call creation still happens;
  a root deleted mid-process by outside actors is out of contract
  (nothing in-repo deletes the root) — state that in the code docs in
  durable terms; threaded `cargo test` use is safe by construction.
- Treat the `Drop` probe and `absent` differently: the probe exists to
  report a leak loudly (a file the test left open on Windows), and
  `absent`'s probe exists for the free-name guarantee. Narrow either
  only with a measurement showing the syscall share matters AND a
  replacement preserving the guarantee; otherwise leave both alone and
  say so. A pid+counter `absent` that weakens the guarantee is out of
  bounds without that defense.
- Time a tempdir-heavy suite (or the tempdir crate's own suite under
  repetition) before/after in this session; small individually, real in
  aggregate — report method + figures to the orchestrator.

## Out of scope / do not do

- Changing the scratch root location, naming scheme, random-name
  collision story, or remove-on-drop policy (GUARDRAILS: isolation is
  the safety mechanism).
- The fixture-writer helpers (T08 owns `wfile`/`write_game_file`).
- Weakening `at`'s clear-the-chosen-path promise.

## Validation

- `girpr-tempdir` suite green, including the documented-usage and
  root-location unit tests, plus a threaded-use sanity run if the memo
  introduces shared state.
- Scoped gate for a tempdir-heavy consumer (e.g. one girsync or girpr
  suite) green.
- Before/after timing evidence returned.

## Stop / skip conditions

- Return `skipped` for the `Drop`/`absent` narrowing if measurement does
  not justify it — the `Once` commit can still land alone.
- Return `blocked` if the memoization cannot be made safe under threaded
  use without changing the crate's contract.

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

State: done / skipped (+evidence, per part) / blocked (+question);
commits made; validation run with results and timings; which syscalls
were trimmed and which deliberately left, with reasons; deviations;
follow-up suggestions only.
