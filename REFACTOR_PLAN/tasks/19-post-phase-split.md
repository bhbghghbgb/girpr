# 19 — Split repair/phases/post.rs

- **Report:** F3, lines 186–233 (post split map, lines 220–221; hazards
  227–233). Prerequisite note: task 09's publish helper may have landed in
  this file — it moves with its owning code if it sits in a moved range.
  Guardrails: assumption 4, lines 67–73.
- **Classification:** pure refactor, move-only.
- **Goal:** `src/repair/phases/post.rs` (~1,201 prod lines) splits into
  `audio_move.rs` (the audio-move section) and the purge-after-spawn
  section as its own submodule; `publish_persistent`/`publish_bytes` stay
  in `post.rs`.

## Validate first

Re-derive both seams from current code (post-task-09 shape). Confirm
`publish_persistent`/`publish_bytes` are the residual core as reported.
Grep `.config/nextest.toml` filters and `docs/06-panic-audit.md` sites for
this file and list what the move touches. Note the scope re-decision over
refreshed markers in this file (report lines 360–366): deliberate
re-validation, preserved by the move untouched.

## Plan (commits)

1. **`audio_move.rs`:** move-only extraction of the audio-move section;
   same-commit pin updates.
2. **Purge-after-spawn submodule:** move-only extraction of the
   purge-after section; same-commit pin updates.

## Validation

- Root-package suite (`cargo nextest`) unchanged-green; updated filters
  verified to still match; clippy on the root package.
- Post-phase contract tests (scope re-decision, publish, purge-after)
  pass unchanged.

## Out of scope

- Publish-skeleton unification (task 09, already landed or explicitly not
  redone here).
- `phases/check.rs` test seam (`verify_plan_with` driver): not churned.
