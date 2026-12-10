# 09 — Unify the three-site publish skeleton

- **Report:** F4H, lines 292–298. Guardrails: negative findings,
  lines 735–773.
- **Classification:** careful pure refactor, partial unify only. Risk is
  medium if unified blindly; low for the three named sites.
- **Goal:** the check → skip-if-equal → ensure-parent → atomic-publish
  skeleton shared by `post.rs` (`publish_persistent`/`publish_bytes`
  area), `persistent_exec.rs` (two sites) becomes one internal helper;
  the two look-alike sites the report names are explicitly **not** folded
  in.

## Validate first

Re-read the three named sites and the two exclusions: the raw rename in
`temp.rs` (pre-verified tmp, delete-on-mismatch) and the plan-out write in
`scope/report.rs` (documented symlink/mode semantics). Confirm the three
share the skeleton exactly — same equality check, parent creation, and
atomic publish call — and that none has a site-local extra step the helper
would steamroller.

## Plan (commits)

1. **Extract the skeleton helper** (internal, beside the publish helpers)
   capturing only the shared steps; site-local steps (logging, counters,
   error contexts) stay at call sites.
2. **Migrate the three named sites.** The `temp.rs` rename and
   `scope/report.rs` plan-out write are untouched — if validation shows
   one of the three is actually closer to an excluded site's contract,
   exclude it too and report.

## Validation

- Post/persistent-exec/report suites (`cargo nextest`), clippy on touched
  crates. Symlink/mode and skip-if-equal contract tests pass unchanged.

## Out of scope

- `temp.rs` raw rename and `scope/report.rs` plan-out write (different
  contracts — guardrail, not oversight).
- Splitting `post.rs` (task 19) — sequential; the helper lands wherever
  `post.rs`'s publish code lives after validation.
