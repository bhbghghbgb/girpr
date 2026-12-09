# 12 — Multi-piece upward in-file copies must not corrupt their source

- **Report:** R-01, lines 222–234. Guardrails: negatives, lines 992–996,
  1001–1007.
- **Goal:** for `src < dst < src+len` with `len > PIECE`, the copy is
  byte-identical to a snapshot of the source — no piece overwrites unread
  source bytes — in both the util-io primitive and its repair callers.

## Validate first

Re-read `app/util-io/src/lib.rs` (`copy_bounded`/positioned copy),
`src/repair/reuse.rs`, `src/repair/file/mod.rs` (`PIECE`), and
`src/repair/file/inplace.rs` (window capture ordering). Reproduce with the
report's scaled-down probe (piece=4, src=0, dst=2, len=12) as a failing test
before fixing. Confirm the final whole-file MD5 currently converts this
into wasted work rather than wrong promotion — the fix must remove the
corruption itself, not lean harder on the backstop.

## Plan (commits)

1. **Direction-aware copy in util-io:** when dst > src and ranges overlap,
   copy backwards from the last piece (or buffer the overlap region),
   keeping the forward path untouched for the common cases. Encapsulate the
   rule in the primitive so every caller inherits it; keep `write_all`
   partial-writer semantics (negative, line 994).
2. **Caller audit:** check the reuse/in-place call sites for any assumption
   of forward copying (e.g. the staged window's capture-before-overwrite —
   negatives lines 1004–1007 must stay true). Fix callers only if the
   primitive change doesn't already cover them; prefer primitive-only.
3. **Tests:** the missing shape in existing util-io tests — multi-piece
   upward overlap byte-exactness (several alignments/lengths, incl.
   dst = src+1 and dst near src+len−piece); existing single-piece upward and
   downward cases unchanged. One repair-level test where a multi-piece
   upward reuse copy settles without redo/download.

## Validation

- `cargo nextest run -p girpr-util-io`; repair suites exercising reuse/in-place
  (`cargo nextest run -p girpr --test repair` subsets as applicable); clippy.

## Out of scope

- The salvage-rule soundness question for overlapping *layouts* (task 14) —
  this task is purely about copying bytes faithfully once a copy is chosen.
