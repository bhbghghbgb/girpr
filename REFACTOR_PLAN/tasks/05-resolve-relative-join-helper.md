# 05 — Root-or-contained-join helper

- **Report:** F4E, lines 269–273. Guardrails: negative findings,
  lines 735–773.
- **Classification:** pure refactor.
- **Goal:** the root-or-`contained_join` idiom repeated at eight sites
  becomes one `resolve_rel(game_dir, root, rel)` helper (or
  `FileCtx::join_rel` — implementer's choice after validation).

## Validate first

Re-grep the idiom at the report's sites (`file/mod.rs`, `jobs.rs`,
`phases/check.rs`, `scan.rs` ×2, `session.rs` ×2, `scope/report.rs`).
Confirm each site still has the same shape (empty/absent root falls back
to joining under `game_dir`, otherwise the contained join). If a site's
fallback differs, exclude it and record why.

## Plan (commits)

1. **Add the helper** at the narrowest obviously-right home (beside
   `contained_join`'s existing helpers), then migrate the confirmed sites
   call-site by call-site. One concern per commit is fine if the diff
   grows; do not bundle unrelated cleanups.

## Validation

- Suites for each touched module (`cargo nextest`), clippy on touched
  crates. Path-containment tests (dangling-link escape etc.) must pass
  unchanged — the helper must not weaken `contained_join`'s checks.

## Out of scope

- Changing `contained_join` semantics, error reasons, or any
  first-failure-reason contract.
- Session-prepare helpers (task 04) even where sites overlap in
  `session.rs` — sequential tasks, not one diff.
