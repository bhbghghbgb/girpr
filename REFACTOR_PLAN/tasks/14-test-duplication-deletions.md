# 14 — Delete duplicated test copies (hyp-wire, async-join smoke)

- **Report:** F12 deletion/reduction bullets, lines 644–669 (hyp-wire
  `IntOrStr` copies: 646–651; async-join smoke: 663–668). Guardrails:
  F12 keep verdicts, lines 676–707.
- **Classification:** pure test refactor. No production code changes; if a
  deletion exposes a production gap, stop and report instead of patching
  production here.
- **Goal:** remove test copies whose coverage already exists, strictly
  stronger, in the owning leaf: gircap's four copied hyp-wire `IntOrStr`
  tests, and the cancelled/panic pair of async-join smoke tests re-run
  through gircap-http's shim.

## Validate first

For hyp-wire: confirm the leaf tests (`crates/hyp-wire`) are still
strictly more thorough than gircap's copies, and that gircap tests only
its one-line re-export. For async-join: confirm the leaf scenarios exist
in `crates/async-join` and the shim test file frames its copies as smoke
tests. If either leaf coverage has thinned, stop for that bullet.

## Plan (commits)

1. **Delete gircap's hyp-wire `IntOrStr` copies** (~50 lines). Keep at
   most nothing — the re-export is one line; if validation shows a wiring
   assertion is genuinely missing (not just the same scenarios), keep one
   thin line and say why.
2. **Reduce async-join smoke tests:** keep one wording-passthrough
   assertion through the shim; drop the cancelled/panic pair (~25 lines).

## Validation

- gircap and gircap-http suites plus the leaf suites (`cargo nextest`).
  Test count drops by exactly the deleted copies; no other test changes.

## Out of scope

- Varint test collapse (task 01), chunk-range test trim (task 32),
  `mtime_ns_of` tests (task 24) — each lands with its production change.
- Per-plane report-rendering tests and per-binary log contract tests
  (keep verdicts, lines 669–688) — do not "reduce" them here.
