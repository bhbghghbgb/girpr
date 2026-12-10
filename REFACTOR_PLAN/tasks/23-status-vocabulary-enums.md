# 23 — Enums for the stringly status vocabularies

- **Report:** F5 bullet 4, lines 323–330. Guardrails: assumption 1
  (published strings), lines 45–52; the `stopped=` SUMMARY boundary
  exception, lines 327–330.
- **Classification:** API/type refactor; behavior preserved, with one
  explicit contract string to protect.
- **Goal:** `PersistentState.status`, `StoreOutcome.state`, and
  `note_stopped(flag: &'static str)` stop travelling as `&'static str`
  vocabularies and become enums; the published `stopped=` SUMMARY value
  remains the flag-name string at the emit boundary.

## Validate first

Enumerate every value ever assigned to each of the three fields (report
lists `published/listed/suppressed/skipped` for `PersistentState.status`
set at four `repair/mod.rs` sites — re-derive, post-split locations may
differ) and every reader. Confirm each vocabulary is closed in-tree (no
string constructed from external/record input reaches these fields
unvalidated). For `StoreOutcome.state`, check whether it persists to
disk or crosses a process boundary — if it does, the enum needs an exact
serde/string round-trip and the task scope changes; stop and report if
the mapping is not plainly lossless.

## Plan (commits)

1. **`PersistentState.status` + `StoreOutcome.state` enums** with
   `as_str()`-style rendering at any boundary that emits/persists them;
   assignment and match sites migrated.
2. **`note_stopped`:** type the flag parameter (the enum it already maps
   from, `StoppedBy`, per report lines 328–330). The emit boundary in
   `repair/mod.rs` that maps `StoppedBy::flag()` to the SUMMARY string
   stays exactly as is — do not "simplify" that mapping away; it is the
   contract boundary.

## Validation

- Root-package suite (`cargo nextest`), clippy on touched crates.
  SUMMARY-contract tests (`stopped=` values) pass byte-for-byte unchanged.

## Out of scope

- Lower-priority tuple naming (`owners` map, `tree_rels`, stale
  candidates — report lines 331–335): name when touched by these commits
  only, otherwise leave (task 25 opportunistic territory).
- Any change to SUMMARY keys/values or stored record shape.
