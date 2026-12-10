# 27 — Split capture test-support by concern

- **Report:** F7 bullet 1, lines 444–449 (five concerns with ranges).
  Guardrails: F13 independence rationale, lines 720–731 — the capture
  mock stays independent of the repair fixtures; this task only splits
  the file internally.
- **Classification:** pure refactor (test-only crate; zero shipped-behavior
  risk if the seams are real).
- **Goal:** `tools/capture/test-support/src/lib.rs` (2,456 prod lines, the
  largest prod file in `tools/`) splits along its five concern seams:
  in-process dispatch/`block_on`, bundle source-keys + stale-bundle sweep,
  `minimal_bundle`/`World` builders, the axum `Mock` server, and the hand
  JSON builder `J` + `build_table`.

## Validate first

Re-derive the five seams from current code and check for cross-concern
calls that would force a module cycle or a wide `pub(crate)` surface. If
a seam turns out entangled (e.g. builders calling the mock server
internally), keep that pair together and split the rest — partial
completion with reasons is valid. Confirm the crate's public surface used
by capture tests stays source-compatible (this is a test-only crate, but
its consumers' imports should not churn).

## Plan (commits)

One commit per extracted submodule (up to five), each move-only:
re-exports from `lib.rs` preserve the existing public paths. The hand
JSON builder `J` stays hand-rolled (F13: replacing it means accepting
unordered rendering or the `preserve_order` hazard — explicitly not
here).

## Validation

- Capture test suites that consume test-support (`cargo nextest`),
  clippy on the crate. No test assertions change; test count unchanged.

## Out of scope

- Merging any part of the capture mock into repair fixtures or
  `app/test-http` (F13 verdict: leave as-is).
- The "next tier" tool files (report lines 458–463) beyond noting, during
  validation, whether any presents the same obvious-seam pattern; those
  are tasks 28–29's files or follow-ups.
