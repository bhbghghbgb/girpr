# 04 — Session-prepare discard/read helpers

- **Report:** F4F, lines 274–283. Guardrails: negative findings,
  lines 735–773 (session/resume discipline); README "Fast resume" contract.
- **Classification:** pure refactor, local to `session::prepare`.
- **Goal:** the repeated warn + `discard_strict` + `fresh` sequence and the
  three near-identical DB-read matches inside `prepare` become local
  helpers; every branch's outcome mapping stays explicit.

## Validate first

Re-read `prepare` in `src/repair/session.rs`. Confirm the seven
discard-fresh sites and the three read matches still differ only in call
and label, and map each branch to its `--fast-resume` / `--resume` / plain
discard outcome before touching anything. If the branches have grown
genuinely different outcomes, scope the helpers to the sites that are
still identical and report the rest.

## Plan (commits)

1. **Local helpers inside `prepare`:** a `discard_fresh(session, current,
   why)` closure/helper and a `read_or_discard` helper capturing the
   shared warn/discard/fresh shape, with each branch's outcome mapping
   (keep/discard-fresh/propagate) passed explicitly as parameters — never
   inferred. Target ~60 lines removed, semantics untouched.
2. No signature changes outside `prepare`; no behavior or log-text change.

## Validation

- Session/resume suites (`cargo nextest`), clippy on touched crates.
- The `--fast-resume`/`--resume`/plain discard contract tests must pass
  unchanged — they are the pin for this refactor.

## Out of scope

- Splitting `session.rs` into modules (task 16, which keeps `prepare` as
  the lifecycle core — these helpers move with it later).
- The fingerprint round-trip re-validation in `prepare` (deliberate race
  guard, report lines 360–366): preserve exactly.
