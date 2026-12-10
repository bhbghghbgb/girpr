# 24 — Extract the shared mtime-nanosecond fold

- **Report:** F9, lines 522–538. Also discharges F12's `mtime_ns_of` test
  bullet (line 659). Guardrails: negative findings, lines 735–773.
- **Classification:** pure refactor if only the fold moves (~8–10 semantic
  lines). The edge *policy* on each side deliberately differs and stays.
- **Goal:** the identical `(unix_seconds() as u128) * 1_000_000_000 +
  nanoseconds() as u128` core fold plus pre-epoch guard lives once, in
  `crates/fs-identity` (the file-identity leaf) or `crates/time` —
  implementer's validated choice; girpr keeps returning `None` on
  unknown/pre-epoch/overflow, girsync keeps returning `0`/clamping to
  `i64::MAX`.

## Validate first

Re-read both implementations (`session.rs` fold and `util.rs` fold) and
both opposite-expectation test pairs. Confirm the cores are still
identical and only the documented edge policies differ. Choose the home
leaf by checking which leaf each caller's crate already depends on and
what the fold needs (a `FileTime` view): the wrong leaf choice could pull
a new dependency edge into a cache-sensitive leaf (assumption 3,
lines 60–66) — if both choices create a bad edge, stop and report.

## Plan (commits)

1. **Extract the fold** into the chosen leaf as a `FileTime → u128`-style
   function with the pre-epoch guard; migrate both call sites, keeping
   each caller's edge policy as a thin wrapper at the call site.
2. **Tests:** one fold test in the leaf; keep both sides' policy tests
   (opposite expectations are the point). Delete only the now-duplicated
   fold-specific assertions.

## Validation

- Suites of the leaf, girpr session, and girsync util (`cargo nextest`),
  clippy on touched crates. Edge-case tests (pre-epoch, overflow, epoch 0)
  pass unchanged on both sides.

## Out of scope

- `path_key` (not duplicated — both sides already delegate to
  `crates/fs-names`, report lines 536–538; leave it).
- Any edge-policy change on either side.
