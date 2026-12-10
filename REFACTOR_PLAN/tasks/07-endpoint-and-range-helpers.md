# 07 — Endpoint-pair and bounded-range helpers

- **Report:** F4G, lines 284–291. Guardrails: F5 re-validation note,
  lines 360–366 (endpoint re-validation is deliberate — see below).
- **Classification:** pure refactor. Help text and error wording are
  byte contracts (trycmd snapshots); nothing user-visible changes.
- **Goal:** endpoint resolution (hyp/sophon × flag/env, four copies in
  `cli.rs` plus two in `config.rs::api_bases`) becomes one
  `endpoint_pair(flag, env_name, source)`; the identical-shape range
  checks become `bounded(name, value, 1, max)`.

## Validate first

Re-read `cli.rs` endpoint resolution and range checks and
`config.rs::api_bases`. Confirm the copies still differ only in names and
sources. Note precisely where `RunCtx::api_bases` re-validates: that
re-validation is load-bearing because `RunCtx` fields are `pub` and tests
mutate them post-construction — the helper must not remove or bypass it;
it only deduplicates the resolution shape feeding it.

## Plan (commits)

1. **`bounded` range-check helper** for the identical-shape checks in
   `cli.rs:436-467` (re-validate current lines first). Error wording and
   exit classification unchanged.
2. **`endpoint_pair` helper** used by both `cli.rs` resolution and
   `config.rs::api_bases`, preserving flag-vs-env precedence, source
   labels, and the downstream re-validation untouched.

## Validation

- CLI contract suites (`cargo nextest`), including help-text snapshots —
  they must pass byte-for-byte unchanged. Clippy on touched crates.

## Out of scope

- Removing endpoint re-validation anywhere (typing fix is task 21/25
  territory, and only with the test-seam cost paid deliberately).
- The remaining `into_ctx` section extractions (task 20) — task 20 takes
  only what this task did not already extract.
- `ApiBases` named type (task 21). If validation shows it is trivially in
  the same diff, suggest it as a follow-up instead of doing it here.
