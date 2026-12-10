# 12 — Merge retry-driver into the retry leaf

- **Report:** F6 table, line 383, and rationale, lines 385–390.
  Guardrails: F8 retry row, line 502 (keep hand policy); assumption 3,
  lines 60–66.
- **Classification:** pure refactor (dependency-graph only), optional
  tidy-up.
- **Goal:** `crates/retry-driver` (455 lines) merges into `crates/retry` —
  its consumers (girpr-fetch, gircap-http) are exactly retry's consumer
  set and the dependency is one-directional, so no cycle risk.

## Validate first

Confirm the consumer set and the one-directional dep still hold from the
manifests, and that retry-driver has not gained a dependency retry does
not already carry (which is where a hidden cycle or dep-cost would come
from). If either changed, stop and report stale — keeping the crate is
harmless.

## Plan (commits)

1. **Merge:** move retry-driver's code into `crates/retry` (module layout
   matching retry's existing structure), repoint fetch/http call sites,
   remove the crate from workspace members and manifests. Retry policy —
   NaN/jitter sanitizing, `SleepBudget`, `Retry-After` handling — is
   untouched (F8 keep verdict).

## Validation

- Retry leaf, girpr-fetch, and gircap-http suites (`cargo nextest`),
  workspace metadata check, clippy on touched crates.

## Out of scope

- Any retry/backoff policy change (explicitly rejected in F8).
- Tasks 10, 11, 13 (same checkpoint family, separate tasks).
