# 35 — Typed errors for capture verify/blobs

- **Report:** F10, lines 540–567 (verify sites named at lines 546–547:
  `verify/bundle.rs`, `verify/list.rs`; blob-adjacent sites per current
  tree). Prerequisites: task 33 (pattern). Guardrails: assumption 1,
  lines 45–52 (bundle artifact wording published).
- **Classification:** API/type refactor; Display bytes pinned.
- **Goal:** the verify (including bundle/list) and blob subsystems' string
  errors become typed enum(s), with `String` demoted to `Display` at the
  failure-record boundary — the same treatment as tasks 33–34, applied
  subsystem by subsystem.

## Validate first

Re-enumerate the verify/blob string-error sites from the current tree
(validate whether "blobs" is its own module or part of verify — scope the
task to what exists). List the wording-pinning tests per site. Blob
errors may name artifact paths/ids in their strings; those interpolations
become enum fields, rendered identically.

## Plan (commits)

1. **Verify enum** for bundle/list verification failures; migrate sites;
   boundary conversion at the failure record.
2. **Blob enum** (or the same enum if validation shows one module owns
   both) for blob read/write/verify failures; migrate sites.

Either commit can complete independently; a subsystem whose strings prove
not cleanly enumerable stops at its enum-introduction step with a report.

## Validation

- Capture verify/blob and failure/bundle suites (`cargo nextest`), clippy
  on touched crates. Wording tests unchanged-green; bundle artifact bytes
  unchanged.

## Out of scope

- Assemble/manifest/http errors (tasks 33, 34, 36).
- Any change to verify verdicts, bundle contents, or failure records —
  only their error *representation* changes.
