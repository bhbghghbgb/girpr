# 17 — Split repair/file/temp.rs

- **Report:** F3, lines 186–233 (temp split map, line 217; hazards
  227–233). Guardrails: assumption 4, lines 67–73; F3 hazard (c) on
  `#[cfg(test)]` drivers, lines 230–233.
- **Classification:** pure refactor, move-only.
- **Goal:** `src/repair/file/temp.rs` (~1,091 prod lines) splits its
  reuse-slice and sink/write sections into submodules of `temp`;
  `src/repair/reuse.rs` already exists, so the reuse submodule takes a
  different name (e.g. `reuse_slice`) — validate the name does not collide
  in module paths.

## Validate first

Re-derive the two seams (reuse-slice and sink/write per the report) from
current code, and check what task 03's settle helper and task 08's guard
(left in `file/mod.rs`) mean for the remaining content — this task moves
what is still in `temp.rs`, it does not re-extract those. Grep
`.config/nextest.toml` and `docs/06-panic-audit.md` for pinned temp tests
and sites. Confirm no `#[cfg(test)]` driver interleaved in `temp.rs`
needs its `#[cfg]` preserved verbatim (drivers move with their cfg).

## Plan (commits)

1. **Reuse-slice submodule:** move-only, same-commit nextest/panic-audit
   updates for moved pinned tests.
2. **Sink/write submodule:** move-only, same-commit pin updates.

## Validation

- Root-package suite (`cargo nextest`) unchanged-green; verify updated
  nextest filters still match; clippy on the root package.
- The raw-rename contract in `temp.rs` (task 09 exclusion) is untouched.

## Out of scope

- `file/mod.rs`'s interleaved `#[cfg(test)]` drivers (lines 395–737 per
  report): labeled test seams with a wiring-test rationale — not cleaned
  up, not moved here.
- Fold-change to salvage/reuse logic (that logic stays as-is; this is a
  file split).
