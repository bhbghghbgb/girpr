# 03 — Entry-count bound and content validation for sophon manifests

- **Report:** N-03, lines 69–74; N-13, lines 144–150. Guardrails: negatives,
  lines 904–910, 975–986.
- **Goal:** a latest-manifest that is well-formed protobuf but pathological
  (entry-count amplification) or semantically invalid (overlaps/gaps,
  duplicate chunk ids, zero-size chunks, negative `compressed_size`, invalid
  `uncompressed_md5`) is rejected as a metadata error at fetch/manifest time,
  before any in-place writes, instead of surfacing later as whole-file MD5
  failures or multi-GiB retained heap.

## Validate first

Re-read `app/fetch/src/sophon/stream.rs` (`fetch_manifest` returning
`m.chuncks` unvalidated), `patch.rs` caps, and
`src/repair/phases/manifest.rs` (where validation currently happens
downstream). Probe: craft a manifest of minimal empty chunk entries and
measure entries-per-byte vs retained heap; craft a manifest with overlapping
ranges and one with a negative `compressed_size` and confirm it passes the
fetch layer today. Check where plan validation (`validate_chunk_ranges`)
already rejects what, to avoid duplicating or contradicting it.

## Plan (commits)

1. **Entry-count bound.** Bound decoded chunk entries during/just after
   manifest decode (count cap derived from the byte caps: entries needed to
   describe the largest legitimate file). Exceeding it is a content error.
   Decide the exact layer (stream decode vs `fetch_manifest` return) by
   where the patch-manifest path also gets covered — both callers must be
   bounded.
2. **Content validation at the manifest phase.** Validate the N-13 list
   (overlaps/gaps policy, duplicate ids, zero-size, negative compressed
   size, MD5 hex shape) in `src/repair/phases/manifest.rs`, reusing existing
   validators (`check_range_within`, digest parsing) rather than new ones.
   Invalid shape → metadata error (exit 2 class), before writes. Be careful
   with overlaps: task 14 owns the salvage-rule semantics for overlapping
   layouts in repair writes; here only reject what is unambiguously invalid
   at plan time, and say in the commit message where the line was drawn.
   Zero-size *files* and legitimately empty manifests must keep working.
3. **Tests:** entry-count bomb manifest → rejected without proportional heap;
   each invalid-shape case → metadata error before any file write (assert
   no writes happened); valid manifests incl. edge shapes → unchanged.

## Validation

- `cargo nextest run -p girpr-fetch` and the manifest-phase suites in the
  `repair` test root; clippy on touched crates.

## Out of scope

- Changing `validate_chunk_ranges` semantics for non-manifest entry points
  (task 15), reuse-map decisions downstream of a valid manifest (task 10b).
