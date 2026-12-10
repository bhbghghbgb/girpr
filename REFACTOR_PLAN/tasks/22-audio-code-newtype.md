# 22 — Canonical audio-code newtype

- **Report:** F5 bullet 3, lines 316–322. Guardrails: `crates/audio-language`
  keep verdict (F6, lines 402–404: the code/display table is a byte
  contract); assumption 1, lines 45–52.
- **Classification:** API/type refactor; behavior preserved if
  normalization stays at exactly the same boundaries.
- **Goal:** audio codes stop travelling end-to-end as plain `String`;
  a canonical-code newtype (constructed only via the existing
  normalizer/parser) makes "already canonical" a type fact instead of a
  repeated runtime re-check.

## Validate first

Trace every audio-code `String` from parsing (`cli.rs` normalizer/parser)
through config/metadata to its sinks (scan file bytes, request building),
and locate the runtime re-checks (`validate_recorded_consistency`
family, report lines 320–321). Identify where recorded/loaded codes enter
the system — those boundaries keep runtime validation (record tampering
is a stated threat model, report lines 360–366); only the
construction-internal re-checks are candidates to become type facts. If
a boundary cannot be classified confidently, stop for that boundary.

## Plan (commits)

1. **Newtype + construction sites:** define the canonical type next to the
   existing normalizer; route all parse/construct sites through it.
   Normalization rules and accepted spellings unchanged.
2. **Sink migration:** thread the newtype to sinks, keeping byte output
   (scan file content, fingerprints) identical; remove only the runtime
   re-checks that are now type-guaranteed on construction-internal paths,
   keeping re-validation at load/record boundaries. If a re-check cannot
   be proven redundant this way, it stays — deleting a deliberate check
   to "finish" the refactor is a failure mode, not a goal.

## Validation

- Root-package and audio suites (`cargo nextest`), clippy on touched
  crates. Byte-level pins: scan-file bytes and any fingerprint/consistency
  tests pass unchanged.
- The `crates/audio-language` table itself is not modified.

## Out of scope

- Changing accepted audio spellings, normalization rules, or display text.
- `parse_audio_selection` bool (task 21, already landed).
