# 29 — Restructure capture emit/index.rs

- **Report:** F7 bullet 3, lines 454–457. Guardrails: F12 inline-test
  house style, line 705; assumption 1 (published artifact/index bytes),
  lines 45–52.
- **Classification:** pure refactor, move-only.
- **Goal:** `tools/capture/src/emit/index.rs` (2,651 total lines, prod →
  tests → prod again) stops interleaving: the `Manifest` types and
  readme/A17 code living *after* the test module move before the tests
  or into their own module, so the file reads prod-then-tests top to
  bottom.

## Validate first

Re-map the file's current regions (prod / tests / prod) and confirm the
types-after-tests block is still the post-test prod section the report
describes. Check whether the trailing types are used by the first prod
section in ways that make a separate module cleaner than a reorder. If
the file has already been restructured, stop and report stale.

## Plan (commits)

1. **Move the trailing types section** (with readme/A17) into its own
   module or above the test module — implementer's validated choice,
   whichever keeps visibility and imports simplest. Move-only: no item
   renamed, no signature changed.
2. If the result still interleaves anything, a second commit finishes the
   ordering; do not bundle emission-logic edits.

## Validation

- Capture emit/index suites (`cargo nextest`), clippy on touched crates.
  Published index/artifact byte tests pass unchanged.

## Out of scope

- Changing emit/index output, A17 rules, or manifest type definitions.
- Splitting the test module out of the file (inline tests are house
  style; they stay inline, just after all prod code).
