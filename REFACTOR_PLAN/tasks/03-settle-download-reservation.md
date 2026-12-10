# 03 — One settle-download-reservation helper

- **Report:** F4A, lines 239–249. Guardrails: assumptions 1, lines 45–52.
- **Classification:** pure refactor (highest-confidence duplicate in F4).
- **Goal:** the verbatim-duplicated settle logic in `temp.rs` and
  `persistent_exec.rs` becomes one helper beside `note_write`/
  `reserve_write` in `file/mod.rs`; both warn spellings survive via a
  context parameter.

## Validate first

Read both copies (report lines 239–249) side by side. Confirm they are
still identical modulo signature (`&FileCtx` vs `&Summary`) and the one
warn word. If they have diverged semantically, stop and report stale.
Also re-check the reserve+stop+warn pair the report notes folds into the
same helper family — include it only if it is still the same shape.

## Plan (commits)

1. **Extract** `settle_download_reservation(summary, reserved, consumed,
   context)` beside `note_write`/`reserve_write` in `file/mod.rs`:
   identical delta-compare → `adjust_download_bytes` → live-vs-limit check
   → `stop(StoppedBy::Download)` + warn. The context parameter carries the
   differing warn word ("a body" / "a persistent body") so log text is
   byte-identical at both sites.
2. **Fold the reserve+stop+warn pair** into the same helper family if
   validation confirms the shape; otherwise leave it and say why.

## Validation

- Repair file/persistent-exec suites (`cargo nextest`), clippy on touched
  crates. Behavior pin: existing tests covering over-limit settlement must
  pass unchanged.

## Out of scope

- The write-charge pair unification (task 08) — related family, separate
  risk profile; do not merge the two extractions.
