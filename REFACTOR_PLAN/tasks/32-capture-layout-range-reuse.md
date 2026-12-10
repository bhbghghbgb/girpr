# 32 — Reuse the chunk-layout cursor in capture Layout::of

- **Report:** F8 last table row, line 508 (the one partial item); F12
  chunk-range bullet, lines 656–658. Guardrails: assumption 1 (published
  A11 refusal bytes), lines 45–52.
- **Classification:** careful API refactor. Risk medium: A11 refusal bytes
  are published, and `Layout::of` adds A11 rules the leaf lacks.
- **Goal:** `Layout::of` stops re-implementing overflow/gap/short-end
  detection that `crates/chunk-layout::TileCursor` already does, delegating
  those checks to the leaf while keeping its A11-specific extras local
  (zero-length, first-at-0, Σlen overflow semantics vs the leaf's
  `covered` = max-end). Gircap's duplicated chunk-range tests then reduce
  to a thin wiring check that leaf problems map to A11 wording.

## Validate first

Read `Layout::of`, `TileCursor`, and both test sets. Build the exact
mapping table: each A11 refusal condition → leaf condition or local extra,
and each refusal's wording. Pin today's behavior with the existing tests
*before* changing anything (they are the contract). If `covered` vs Σlen
semantics make any A11 case inexpressible via the leaf without changing a
refusal, that case stays local — the mapping table is the deliverable
that proves which cases move.

## Plan (commits)

1. **Delegate the leaf-covered checks** (overflow/gap/short-end) to
   `TileCursor`; keep A11 extras and all refusal wording exactly as-is.
   No refusal appears, disappears, or changes text.
2. **Reduce duplicated range tests** (~45 lines in gircap): delete the
   copies of leaf scenarios, keep at most a thin wiring test per A11
   mapping that the leaf cannot express.

## Validation

- Capture assemble/ranges suites and chunk-layout leaf suite
  (`cargo nextest`), clippy on touched crates. A11 refusal-byte tests pass
  unchanged — any wording diff is a failed validation.

## Out of scope

- Changing `TileCursor` semantics or the leaf's `covered` definition.
- `ByteRange` delegation (already delegates, report line 509) and
  `decode_counts` (already uses the leaf correctly).
