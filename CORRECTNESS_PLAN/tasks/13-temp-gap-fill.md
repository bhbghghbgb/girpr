# 13 — Temp mode fills layout gaps and always reaches full length

- **Report:** R-02, lines 235–242. Guardrails: negatives, lines 1014–1030.
- **Goal:** temp-mode repair produces a file of exactly the declared length
  with layout gaps zero-filled (matching in-place semantics), a tail gap or
  chunkless positive-size file promotes or fails cleanly — never a retry
  loop that fails forever on the same short temp, and never a promoted
  short file.

## Validate first

Re-read `src/repair/file/temp.rs` (chunk iteration, oversize-only
`set_len`, promotion `LengthMismatch` without temp deletion) vs
`inplace.rs` gap-fill + `set_len`. Reproduce: (a) manifest with an interior
gap and a tail gap; (b) positive-size file with no chunks. Observe temp-mode
behaviour today, including what a second run does with the leftover temp.

## Plan (commits)

1. **Gap fill + final length:** in temp mode, zero-fill layout gaps between
   chunks (seek-and-write zeros or `set_len` after last chunk then explicit
   gap writes — match in-place's observable semantics for sparse reads) and
   set the final length to the declared size on the success path, so tail
   gaps and chunkless files are complete. Preserve resume/rollback behaviour
   (negatives lines 1018–1021): a failed chunk still truncates `_tmp` to its
   offset; a resumed temp's pre-existing gap bytes must not be trusted
   beyond what current resume semantics promise — if gaps could hold stale
   bytes from a prior layout, rewrite them.
2. **Failure hygiene:** on promotion `LengthMismatch` (or any final-gate
   failure after the fix), delete the temp, matching the digest-mismatch
   path, so retries can't resume into the same failure. Keep the final
   length+MD5 gates themselves unchanged.
3. **Tests:** interior-gap and tail-gap manifests promote to byte-exact
   expected files (zeros in gaps, cross-checked against in-place mode);
   positive-size/chunkless file completes; injected length-mismatch failure
   leaves no `_tmp`; interrupted-then-resumed temp with gaps still promotes
   correctly.

## Validation

- Repair file-mode suites in the `repair` test root; `cargo nextest run -p
  girpr` subsets for temp mode; clippy.

## Out of scope

- Writing zeroes for *skipped*/valid regions (already-correct files are not
  rewritten), durability sync (task 17).
