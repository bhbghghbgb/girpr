# 16 — Split repair/session.rs along its concern seams

- **Report:** F3, lines 186–233 (session split map, lines 214–216;
  hazards 227–233). Depends on task 04 (prepare helpers land first and
  stay with the lifecycle core). Guardrails: assumption 4, lines 67–73.
- **Classification:** pure refactor, move-only.
- **Goal:** `src/repair/session.rs` (~1,762 prod lines) splits into
  `observations.rs`, `recorder.rs`, `gate.rs`, and `identity.rs` along the
  report's seams; `prepare`/`store` stay in `session.rs` as the lifecycle
  core.

## Validate first

Re-derive each seam from current code: confirm the observation types,
recorder, gate, and identity items still occupy the reported ranges and
that `prepare` (including task 04's helpers) and `store` are the residual
core. Grep `.config/nextest.toml` and `docs/06-panic-audit.md` for every
pinned test/site this move touches. Note the `String`-is-a-URL-prefix
warning the report quotes (lines 304–309) — it is a comment-level hazard
for task 21, not something to fix here.

## Plan (commits)

One commit per extracted module (four commits), each move-only:

1. `observations.rs` — the observation types/recording surface.
2. `recorder.rs` — the recorder.
3. `gate.rs` — the gate logic.
4. `identity.rs` — identity/fingerprint items.

Each commit updates the nextest filters and panic-audit names for tests
that moved with that module, in the same commit. Visibility changes only
where the move forces them (`pub(crate)`), never widened silently.

## Validation

- Root-package suite (`cargo nextest`) passing unchanged; verify each
  updated nextest filter still matches a test (assumption 4: a filter
  matching nothing fails silently).
- Session/resume contract tests (the task 04 pin) green; clippy on the
  root package.

## Out of scope

- Logic edits inside `prepare`/`store` beyond moving them (they do not
  move — they are the core that stays).
- Naming the URL-prefix tuple (task 21).
