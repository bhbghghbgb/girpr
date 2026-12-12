# T11 — Experiment: measure, then decide nextest parallelism for the HDD host

- Source: report F5 (lines 143-164). Read it first, then revalidate the
  current `.config/nextest.toml` yourself.
- Size (revalidate): M, experiment / own checkpoint (CP10) — the pin
  decision (if any) is the deliverable and gets reviewed alone.
- Depends on: T09 and T10 dispositions (done/skipped/reverted) — the
  binary count must be settled before timing run-phase parallelism, so
  the measurement is not confounded by a root-count change landing
  mid-experiment.

## Goal

Replace nextest's unpinned default parallelism with a measured decision:
either a durable profile setting in `.config/nextest.toml` (split by
profile/override if the data supports a split) that demonstrably
improves gate wall-time or reproducibility on this HDD host, or a
documented decision to leave the default — never a blind pin.

## Suggested commits

1. Commit 1 (only if justified) — the profile setting in
   `.config/nextest.toml` with its rationale comment in durable terms
   (why this count for this workload class; no timing figures, no
   machine specifics beyond what the config already states).
2. Commit 2 (only if the split is data-supported) — per-profile or
   override-level differentiation, separately revertible from the
   workspace-wide setting.

## Implementation plan

- Revalidate: confirm no `test-threads`/`threads` setting exists today,
  what nextest's default resolves to on this host, and which suites are
  IO-heavy (scratch trees, loopback servers, tree deletion) vs CPU-bound
  (pure unit tests). The split is the experiment's core: a single number
  for both classes is the failure mode to avoid.
- Measure in this session, same host, repeated runs: time the IO-heavy
  integration binaries and the pure lib suites at the default and at
  candidate thread counts (CLI/env overrides for the experiment; the
  durable form is the profile setting only when landing). Report method,
  run counts, and figures to the orchestrator — figures never enter
  committed files or retained docs. Watch for flakiness appearing under
  contention/load at any setting: a flake found here goes to the
  orchestrator's flaky-test process (ORCHESTRATION.md), not silently
  retried past.
- Decide by the split: pin only where measurement supports it. If the
  classes disagree (IO-heavy wants fewer, CPU-bound wants the default),
  express the split via nextest profiles/overrides if the config
  supports it cleanly; if it does not, prefer the setting that helps
  the gate's dominant cost and say what the other class pays.
- Reproducibility counts as evidence: a setting that merely matches
  mean wall-time but narrows variance under HDD contention is a
  defensible pin — state that argument explicitly if you make it.

## Out of scope / do not do

- Pinning any number before measuring; pinning "because 4 cores" without
  data is the exact anti-pattern this task exists to replace.
- Changing scratch-isolation or process-per-test design (GUARDRAILS).
- Touching root grouping (T09/T10 dispositions are inputs, not levers).

## Validation

- Measurement tables returned (method, repetitions, per-class timings at
  default vs candidate settings).
- If landed: full documented gate runs green at the pinned setting, and
  `.config/nextest.toml` remains valid (nextest accepts the profile).
- If not landed: the skip return carries the measurement that justifies
  leaving the default.

## Stop / skip conditions

- Return `skipped` (leave default) if no candidate setting beats the
  default on either wall-time or reproducibility — with figures.
- Return `blocked` if the split the data demands cannot be expressed in
  nextest config without a tooling decision outside this task.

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
validation run with results; full measurement account (per class, per
setting); the decision and its argument; deviations; follow-up
suggestions only.
