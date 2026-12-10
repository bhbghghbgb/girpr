# 33 — Typed errors for capture assemble

- **Report:** F10, lines 540–567 (gircap `Result<_, String>` evidence,
  lines 544–548; improvement 558–563). Guardrails: assumption 1 (failure
  wording is published in bundle artifacts), lines 45–52.
- **Classification:** API/type refactor. Risk medium — exclusively from
  error *bytes*: every `Display` rendering must stay byte-identical to
  today's string.
- **Goal:** the assemble subsystem's string errors become a typed enum
  (thiserror, already a dependency), with `String` demoted to a
  `Display`-only rendering at the failure-record boundary
  (`tools/capture/src/failure/mod.rs`).

## Validate first

Enumerate every `Result<_, String>` site in assemble (report names
`assembly.rs` lines — re-derive) and every string constructor feeding
them. Capture today's exact rendered strings: the existing tests pin
wording, so list which tests assert on which strings before changing any
signature. If a string is built by re-wrapping another error's text in a
way the enum would re-word, that variant's `Display` is written to
reproduce it verbatim — checked by diffing rendered output, not by eye.

## Plan (commits)

1. **Introduce the assemble error enum** with `Display` implementations
   reproducing current strings exactly; interior call sites return the
   enum, structure (which condition, which numbers) preserved as fields.
2. **Boundary conversion:** single conversion to the failure record's
   string at the boundary; delete the per-site format!-wrapping.
   If a site's string is load-bearing in the middle of the subsystem
   (matched on by callers), keep that one a string and report why.

## Validation

- Capture assemble and failure/bundle suites (`cargo nextest`), clippy on
  touched crates. Wording-pinning tests pass unchanged — they are the
  byte contract; any intentional wording change makes the task failed
  validation, to be reverted or re-scoped by review.

## Out of scope

- Other subsystems' error types (tasks 34–36) — no shared mega-enum
  unless validation shows the subsystems genuinely share variants; in
  doubt, per-subsystem enums as reported.
- girsync/girpr `anyhow` styles (F10 scope is gircap plus one app sibling
  in task 36).
