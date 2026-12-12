# T02 — Point standalone packages at the shared target directory

- Source: report F2 (lines 70-94); method (16-35). Read those sections
  first, then revalidate against current manifests — the report is
  static evidence, not ground truth.
- Size (revalidate): M / own checkpoint (CP2).
- Depends on: T01 (its verification runs use the ratified gate shape).
  Blocks nothing else; T14's bench stands on this if both land.

## Goal

The standalone roots that deliberately sit outside the workspace gate —
`tools/sync/bench`, `tools/capture/manual-tests`, and the two
I/O-profile tools under `tests/scripts/io-profile/` — stop each
compiling the shared dependency tree into a private `target/` on the
same disk, by building into the main workspace `target/` instead, while
provably remaining unreachable from the workspace gate and keeping each
package's own profile settings the ones its build actually uses.

## Suggested commits

1. Commit 1 — the sharing mechanism (`.cargo/config.toml` target-dir
   entry, or `CARGO_TARGET_DIR` in the documented run commands —
   choose deliberately; see plan) plus the matching updates to every
   documented run command for these packages.
2. Commit 2 (only if needed) — per-package manifest comment corrections
   where a comment currently states the private-target assumption.
   Keep mechanism and commentary separable for revert.

## Implementation plan

- Revalidate per package: confirm each is its own workspace root, measure
  its private `target/` footprint in this session (read-only walk), and
  inventory its profile block (the bench manifest's `[profile.bench]`
  in particular) and every documented command that builds it.
- Choose the mechanism by its failure modes, not convenience:
  a repo-level config entry applies to every cargo invocation including
  ones a contributor runs from inside a standalone package — decide
  whether that reach is wanted; a per-command env var misses undocumented
  invocations but cannot surprise. State the choice and its reasoning in
  the living doc that owns the run commands (`docs/girpr/development.md`
  and the tools' own docs where they restate commands).
- Verify the load-bearing property after the change, do not assume it:
  the workspace gate still cannot compile these targets, and a
  bench/manual run now reuses workspace-built deps (fingerprint reuse is
  visible in the build, e.g. no second full dependency compile).
- Check profile fidelity explicitly: run the bench build and confirm by
  the artifacts/flags it uses its own bench profile, not the workspace
  test/dev profile that sharing might tempt. Alternating feature sets
  against one target dir is fingerprint-supported; confirm no stale
  artifact is silently reused across profiles.
- Before/after evidence: private target sizes before, shared-target
  reuse after, and a timed bench/manual build before/after where
  feasible. Return figures to the orchestrator; commit none of them.

## Out of scope / do not do

- Making any standalone package a workspace member, or letting the gate
  compile them (GUARDRAILS: the exclusion is deliberate).
- Relocating `target/` or temp to another disk; no alternate-disk
  proposals anywhere in this work.
- Changing the bench's fixture behavior (T14) or its measured profile
  settings.

## Validation

- Each standalone package builds/runs its documented command clean
  against the shared target dir; the workspace gate still excludes them
  (demonstrated, e.g. by target listing or a gate compile-phase run).
- Bench profile verified as the active profile for the bench build.
- No private `target/` is recreated by the documented commands.

## Stop / skip conditions

- Stop and return `blocked` if sharing proves to change which profile a
  build uses in a way you cannot both keep and verify.
- Return `skipped` if revalidation shows a package's private target is
  already shared, or the duplication no longer exists.

## Standing rules (every task)

- Goal over plan: reduce build time on change, test run time, and
  resource use — especially HDD traffic. Improvise where current code
  proves a better shape; state the deviation for the reviewer.
- Validate against current code first; time/measure the affected gate
  before and after. If a premise is stale or unsupported, stop, make no
  commits for that task/part, and return the evidence.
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
(identifiers passed to the reviewer by the orchestrator, never recorded
in files); validation run with results and before/after measurements;
the chosen mechanism and why; deviations; follow-up suggestions only.
