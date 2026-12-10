# 08 — Unify the write-charge pair behind one guard

- **Report:** F4B, lines 250–259. Guardrails: negative findings,
  lines 735–773. Prerequisite: task 03 (same helper family in `file/mod.rs`).
- **Classification:** careful API refactor. Risk is medium: the two shapes
  implement one invariant with different refusal handling, and recent git
  history fixed refund bugs here.
- **Goal:** one `WriteCharge` guard in `file/mod.rs` serving both the
  bail-on-refusal shape (`note_write`/`reserve_write`) and the bool-hooks
  shape (`write_charge_hooks` in `persistent_exec.rs`), preserving
  live-reserve-before-bytes, settle-after-gate, and refund-live-on-
  verified-refusal semantics exactly.

## Validate first

Read both implementations and their pinning tests
(`persistent_exec.rs` refund tests, report lines 256–259; plus the
git-history fixes). Write down, per shape, the exact meter movements on:
success, refusal before the gate, verified refusal after a committed
charge, and error paths. If the two shapes' invariants cannot be expressed
by one guard without changing a meter movement, stop and report stale for
the unification (the helper-family adjacency from task 03 still stands).

## Plan (commits)

1. **Introduce the guard** in `file/mod.rs` with the existing tests driving
   — no call-site changes yet, guard proven against the current semantics
   (existing suites green, new tests only if a meter path is unpinned).
2. **Adopt at both call-site families**, keeping each side's error surface
   (bail vs bool hooks) at its boundary. Verified-refusal refunds both
   meters exactly as today.

## Validation

- `file/mod.rs` and `persistent_exec.rs` suites (`cargo nextest`) with the
  refund tests named above passing unchanged; clippy on touched crates.
- Any counter/`SUMMARY` truthfulness tests touching write meters.

## Out of scope

- Download-reservation settlement (task 03).
- Publish skeleton (task 09), even though it shares `persistent_exec.rs`.
