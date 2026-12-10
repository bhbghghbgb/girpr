# 11 — Merge exit and value-ranges into the cli leaf

- **Report:** F6 table, lines 381–382 (exit and value-ranges rows) and
  rationale, lines 385–390. Guardrails: assumption 3, lines 60–66.
- **Classification:** pure refactor (dependency-graph only), optional
  tidy-ups — keeping either crate is harmless, so stop conditions below
  are cheap to trigger.
- **Goal:** `crates/exit` (77 lines, macro only, no tests) and
  `crates/value-ranges` (254 lines, one generic fn) merge into
  `crates/cli`, which both programs' consumers already depend on; saves
  two rustc invocations, zero dep cost, same single spelling of the code.

## Validate first

Confirm each crate's consumer set is still only programs already depending
on `girpr-cli` (girpr and gircap for exit; all three programs via CLI flag
checks for value-ranges), and that neither has gained dependencies, tests,
or a second spelling that sinking would duplicate. If either no longer
fits, merge only the one that does and report the other.

## Plan (commits)

1. **Merge exit into cli:** move the macro (and its doc contract on exit
   codes — a machine contract, report assumption 1) into `crates/cli`,
   repoint the two `use`/macro sites, remove the crate from workspace
   members and manifests. Exit-code values and spellings byte-identical.
2. **Merge value-ranges into cli:** same shape; the one generic fn moves,
   flag-check call sites updated, messages unchanged.

## Validation

- Suites of `crates/cli` and its consumers (`cargo nextest`), workspace
  metadata check, clippy on touched crates. Exit-code contract tests pass
  unchanged.

## Out of scope

- util-counter sink (task 10), retry-driver merge (task 12).
- Moving `hyp-wire`'s `terminal_retcode` (report line 415–417:
  opportunistic only — note as follow-up if touched, do not do it here).
