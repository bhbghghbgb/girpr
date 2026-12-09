# 14 — Sound salvage rule for overlapping chunk layouts

- **Report:** R-03, lines 243–251. Guardrails: negatives, lines 1001–1012.
  Interacts with task 03 (manifest-phase validation) — read its outcome
  note in `STATE.md` if present.
- **Goal:** the "source still live" salvage rule never copies from bytes an
  earlier write has already overwritten, for overlapping layouts; estimates
  and settled-byte accounting stop overstating reuse in that case.

## Validate first

Re-read the rule in `src/repair/reuse.rs`, plan-time validation in
`app/repair-plan/src/plan.rs` (bounds-only, overlaps warned), the in-place
writer's ordering/staging (`inplace.rs` ordered tier, window capture), and
`scan.rs` usage. Reproduce the report's counterexample (ascending
A[0,100) B[50,60) C[60,70), C-source at 90) as a failing unit/input-level
test at the smallest layer that decides liveness.

## Plan (commits)

1. **Decide the sound rule.** Options to evaluate against actual writer
   ordering: (i) compute liveness against the union of *all* earlier writes
   (not just the immediately preceding chunk's end); (ii) restrict salvage
   to disjoint layouts and fall back to staged capture/download for
   overlapping ones; (iii) capture-before-overwrite for salvage sources the
   way the staged window already does (negatives lines 1004–1007). Pick the
   smallest rule that is provably sound for the writer's real execution
   order — including the concurrent window, not just the sequential tier.
   Correct the misleading "validated at plan time" comment to state the
   real precondition.
2. **Accounting:** ensure copies the rule now declines are not counted as
   settled/reused anywhere (estimates may stay conservative-wrong in the
   safe direction; settled counts must not overstate).
3. **Tests:** the counterexample and variants (source inside earlier write,
   source straddling an earlier write's end, disjoint layouts unchanged);
   a repair-level overlapping-layout case settles byte-exact without redo
   where salvage is retained.

## Validation

- `cargo nextest run -p girpr` repair/reuse subsets + `girpr-repair-plan`
  suite if touched; clippy.

## Out of scope

- Rejecting overlapping layouts at plan time outright (task 03 may already
  reject the worst shapes; if it does, this task shrinks to making the
  writer rule sound for whatever overlaps remain allowed — say so in the
  summary).
