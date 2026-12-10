# 06 — Recorder-gate and fail-fast-fold helpers

- **Report:** F4C, lines 260–264; F4D, lines 265–268. Guardrails: negative
  findings, lines 735–773.
- **Classification:** pure refactor (two small helpers, two commits).
- **Goal:** the recorder gate sequence duplicated in `jobs.rs` (twice,
  identical for Skipped/Repaired) and the fail-fast fold idiom repeated
  five times each become one helper, placed beside the existing
  `note_outcome`/`gate_snapshot_for` and `note_stopped` code.

## Validate first

Re-read the named sites in `jobs.rs`, `file/mod.rs`, and
`persistent_exec.rs`. Confirm the Skipped/Repaired gate sequences are
still identical and the fail-fast fold still has the same shape
(`tick_outcome(Failed)` + tally + `if fail_fast() { abort() }`). Note the
per-site log lines — they stay at the call sites.

## Plan (commits)

1. **Recorder-gate helper** beside `session.rs`'s `note_outcome` /
   `gate_snapshot_for`: snapshot-if-recorder + `Repaired→RecorderOutcome`
   match. Migrate the `jobs.rs` pair; the `file/mod.rs` test-driver site
   migrates only if it is the same shape (test drivers are seams — see
   task 17 guardrail).
2. **Fail-fast-fold helper** near `note_stopped` in `repair/mod.rs`:
   encapsulates outcome tick + tally + conditional abort; per-site log
   lines remain at callers.

## Validation

- Jobs/file/persistent-exec suites (`cargo nextest`), clippy on touched
  crates. Abort-timing and tally tests must pass unchanged.

## Out of scope

- Extracting `run_units` sections (task 20) — this task creates helpers
  that task may then reuse; do not restructure `run_units` here.
