# T10 — Experiment: merge gircap's capture and bundles roots

- Source: report F4 (lines 117-141); grouped-root negative finding
  (400-403). Read those first, then revalidate against the current
  manifest and nextest config.
- Size (revalidate): M, experiment / own checkpoint (CP9).
- Depends on: T01. Independent of T09 (separate package); do not batch
  the two merges' timing claims.

## Goal

Determine by measurement whether merging gircap's `capture` and
`bundles` roots into one grouped root shortens a gircap-lib
edit-and-test cycle on this host, and land it only if supported —
while the two pinned roots (`case_coverage`, `differ_smoke`) stay
exactly as separate as they are today.

## Suggested commits

1. Commit 1 (only if justified) — the `capture`/`bundles` merge in
   `tools/capture/Cargo.toml` plus root-file rewiring under the
   existing `common` shim pattern, comments updated in durable terms.
2. Separate commit (only if needed) — retargeting any doc/script that
   names the retired binary, in its own commit.

## Implementation plan

- Revalidate the pin map yourself: `.config/nextest.toml` overrides
  naming `binary(=case_coverage)` and `binary(=differ_smoke)` for
  python-gate skips are hard constraints — those two roots do not merge,
  move, or rename in this task, full stop. Inventory every other
  consumer of the `capture`/`bundles` binary names before touching the
  manifest.
- Baseline first, in this session: time a gircap-lib edit rebuild and a
  scoped gircap suite run; then merge and re-time identically. Watch
  peak memory and single-invocation latency as in T09 — one large root
  is one large rustc invocation, and the blast radius argument applies
  here too. Do not merge on faith; the report's own verdict is
  "validate by timing".
- Confirm the surviving python-gate overrides still fire after the
  merge (the cases they name must still report their skips visibly
  under the plain gate) — run the pinned binaries' suites explicitly.
- If the merged root needs a new name, the name choice is yours; what is
  not yours is renaming a pinned binary. State the new name's rationale
  in the manifest comment without referencing this plan.

## Out of scope / do not do

- Touching `case_coverage` or `differ_smoke` roots, their overrides, or
  the python probe (GUARDRAILS: leave the probe alone).
- Merging further, splitting existing groups, or case-content changes
  beyond required rewiring.
- Borrowing T09's timing as evidence for this package.

## Validation

- Gircap suites green; `capture`+`bundles` cases run under the merged
  binary; pinned-binary suites run and their skip overrides demonstrably
  still match (case_coverage/differ_smoke outputs visible as before).
- Before/after edit-cycle timing and memory observations returned.
- Grep account: no dangling references to the retired binary name in
  nextest config, docs, or scripts (except where history is the point).

## Stop / skip conditions

- Return `skipped` if timing/memory does not support the merge — with
  figures. A well-measured skip is a complete outcome.
- Return `blocked` if any pinned consumer of the merged-away names
  cannot be retargeted within this task's scope.

## Standing rules (every task)

- Goal over plan: reduce build time on change, test run time, and
  resource use — especially HDD traffic. Improvise where current code
  proves a better shape; state the deviation for the reviewer.
- Validate against current code first; time the affected cycle before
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
validation run with results; before/after timing method, figures, and
memory observations; pinned-override verification; deviations;
follow-up suggestions only.
