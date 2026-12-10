# 18 — Split repair/file/inplace.rs

- **Report:** F3, lines 186–233 (inplace split map, line 219; hazards
  227–233). Guardrails: assumption 4, lines 67–73 — `inplace` is the
  report's named example of a nextest-pinned path (lines 67–69).
- **Classification:** pure refactor, move-only.
- **Goal:** `src/repair/file/inplace.rs` (~1,266 prod lines) splits into a
  window submodule and a verify/redo submodule along the reported seams.

## Validate first

Re-derive the window and verify/redo seams from current code. Enumerate
**every** `.config/nextest.toml` override whose filter contains
`repair::file::inplace::tests::…` and every `docs/06-panic-audit.md` site
in this file — this file is the assumption-4 worst case, so the pin list
is written down before any move. If a pinned test's module path cannot be
preserved or correctly retargeted, stop and report.

## Plan (commits)

1. **Window submodule:** move-only; same-commit updates to every nextest
   filter and panic-audit name the move invalidates.
2. **Verify/redo submodule:** move-only; same-commit pin updates.

## Validation

- Root-package suite (`cargo nextest`) green, with explicit proof each
  retargeted filter still matches its test (run the pinned tests by name;
  a silently unmatched filter is a failed validation, not a pass).
- Clippy on the root package; panic-audit grep clean for stale paths.

## Out of scope

- Logic changes in window/verify/redo, including the long parameter list
  at the verify entry (task 25's territory).
- `temp.rs` split (task 17) and `file/mod.rs` drivers (guardrail there).
