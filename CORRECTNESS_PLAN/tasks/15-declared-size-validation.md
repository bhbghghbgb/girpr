# 15 — Declared-size and range validation leftovers

- **Report:** R-04, lines 252–261; R-06, lines 271–277; R-07, lines 278–288.
  Guardrails: negatives, lines 975–986, 987–991.
- **Goal:** malformed-manifest shapes (declared size/md5 mismatch, negative
  or overflowing ranges, negative `compressed_size`) are rejected or handled
  consistently at plan/scan time in both modes — not silently `Skipped`, not
  deferred to stream-time surprises, and never a debug panic / release wrap.

## Validate first

Re-read the skip paths in `inplace.rs`/`temp.rs`/`file/mod.rs` (length
checked against scan length, not `file.size`; `create(true)` materialising
an empty file before scan), the fresh gates in `chunk-verify` (the correct
model), `util-hash` scan sweep (`offset + len` unchecked), `reuse.rs`
negative-offset cast, `chunk-layout` tile verdict (`Negative` not clearing
`gapless`), and `plan.rs` (no `compressed_size` range validation; negative
`file.size` casts in temp/check). Probe each with hand-built plans/maps
including the dry-run validation-skipping path (reachable shape).

## Plan (commits, one per sub-item)

1. **Skip gates check declared size (R-04):** both modes' skip decisions
   require scanned length == declared `file.size` (via the existing
   `nonneg`/fresh-gate helpers) in addition to digest match, so
   `size=100, md5=empty` no longer reports `Skipped` for a missing file.
   Revisit the `create(true)` materialisation: if scan needs the file to
   exist, keep creation but ensure the gate above makes the artefact
   harmless in both modes identically.
2. **Checked sweep arithmetic (R-06):** `checked_add` (or the existing
   `check_range` helpers) in scan sweep and reuse entry points; negative
   offsets become validation errors/empty verdicts, never huge `u64`s.
   Hand-built/dry-run inputs included.
3. **Leaf consistency (R-07):** tile verdict clears `gapless` on `Negative`;
   temp/check paths use the same non-negative size conversion as in-place
   (reject at plan time, exit 2 class); validate `compressed_size` ranges
   at plan time (negative → metadata error) instead of clamping to 0 and
   failing at stream time. Keep production-path behaviour identical for
   consistent manifests — these are malformed-input paths.
4. **Tests:** per sub-item: malformed size/md5 pair not skipped in either
   mode; negative offset in a hand-built map → clean error; `tile([(0,-5)],0)`
   not tiled; negative `compressed_size` rejected at plan time.

## Validation

- `cargo nextest run -p girpr` (repair + contracts roots) and leaf suites
  for `chunk-layout`/`util-hash`/`chunk-verify` if touched; clippy.

## Out of scope

- Manifest-phase content validation proper (task 03) — this task is the
  writer/scan-side leftovers and leaf verdicts. If task 03 already rejects
  a shape at the manifest phase, pin the writer-side behaviour anyway
  (defence in depth) or note the overlap in the summary.
