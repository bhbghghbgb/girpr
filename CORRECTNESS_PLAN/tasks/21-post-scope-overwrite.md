# 21 — Post-phase scope checks and overwrite safety

- **Report:** P-04, lines 346–350; P-05, lines 351–357; P-07, lines 364–368.
  Guardrails: negatives, lines 1073–1074 (post ordering).
- **Goal:** scope exclusions bind every post-phase file movement and
  publication (destination side and refreshed-marker side, not just the
  source side), and an audio cache move never overwrites a verified `res`
  file with uncompared bytes.

## Validate first

Re-read the audio cache move in `phases/post.rs` (directory-level scope
check, per-file cache-side check, unchecked `res.join(rel_path)`
destination, rename-then-copy-fallback overwrite), the refreshed-marker
insert/publish path (`persistent.rs` plan guard, `post.rs` publish), and
`publish_bytes`' checks. Reproduce: `--exclude "Audio/res/sub/*"` with a
cache file destined into that subtree; marker source absent at plan time,
created by repair, excluded only by its marker path; stale cache file over
a verified `res` file with different bytes.

## Plan (commits, one per sub-finding)

1. **P-04 destination scope:** scope-check each destination
   `res.join(rel_path)` with the same decision used for sources; excluded
   destinations are skipped (counted/logged like other scope skips), source
   left in cache.
2. **P-05 refreshed marker:** apply `scope_decision` to the refreshed
   marker at insert/publish time (not only at plan time), so a marker that
   comes into existence during repair still obeys exclusions naming it.
   Keep containment/atomic-target checks as-is.
3. **P-07 overwrite compare:** in the copy-fallback path, compare bytes
   (size + MD5, the house identity) before replacing an existing `res`
   file: identical → dedup remove source; different → do not overwrite a
   verified file silently — skip + warn (or refuse the move), leaving both
   files. The later `config.ini` bump must not advance on the strength of
   an unverified overwrite.
4. **Tests:** the three reproductions above; in-scope moves and marker
   publication unchanged; dry-run still moves/publishes nothing.

## Validation

- `cargo nextest run -p girpr --test repair_post` and related post-phase
  suites; clippy.

## Out of scope

- Post ordering itself (negative), purge/stale scope rule 0 (task 19),
  audio scan parsing (negative, correct).
