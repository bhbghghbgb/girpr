# 15 — Split repair/mod.rs into plan and execute modules

- **Report:** F3, lines 186–233 (sizes 191–196, split map 209–213,
  hazards 227–233). Guardrails: assumption 4, lines 67–73.
- **Classification:** pure refactor, move-only. No logic edits: if a move
  seems to require a logic change, that is a stop-and-report, not an
  improvisation.
- **Goal:** `src/repair/mod.rs` (~2,179 prod lines) splits at its existing
  plan/execute seam: `mod.rs` keeps `run`/`PlanPhase`/`PlanOutcome`;
  `plan.rs` takes fetch/build/scan/estimate/publish/deprecated-fetch;
  `execute.rs` takes execute/finish/store/lock/stale-sweep/purge-before/
  post/flags.

## Validate first

Re-derive the seam from current code (report line ranges are pointers):
confirm the named items still sit on the stated sides and that
`build_and_assert_plan` / `execute_phase` remain the large functions the
report measured. Grep `.config/nextest.toml` for pinned test paths under
`repair::` and `docs/06-panic-audit.md` for `repair/mod.rs` sites — list
every pin this move touches before moving anything. Note any test module
or `#[cfg(test)]` driver interleaved in the moved ranges.

## Plan (commits)

1. **Move to `plan.rs`** (items above), keeping visibility semantics
   (`pub(crate)` where that is what the code had), updating `mod`
   declarations and `use` paths. Update nextest filters + panic-audit
   site names for any pinned test that moved, in the same commit.
2. **Move to `execute.rs`** similarly, same-commit pin updates.
3. If a third commit is needed (e.g. a test module that must move with
   cfg intact), keep it move-only and say so in its message. Describe the
   change itself; no plan/report references in messages or comments.

## Validation

- Full girpr root-package suite (`cargo nextest` for the root package) —
  move-only means the suite passes unchanged, including the pinned tests
  whose filters were updated (verify each updated filter still matches:
  a filter matching nothing is a silent failure, assumption 4).
- Clippy on the root package; grep `docs/06-panic-audit.md` for stale
  `repair/mod.rs` site names.

## Out of scope

- Extracting sections out of `build_and_assert_plan`/`execute_phase`
  (logic-adjacent; separate follow-up if suggested).
- Any named-type change at the seam (`FetchedManifest`, task 21 — lands
  after this split deliberately).
