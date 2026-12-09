# 18 — Dangling-link escape in `contained_join`

- **Report:** P-01, lines 314–326. Guardrails: negatives, lines 1034–1042,
  1065–1069.
- **Goal:** a dangling symlink/junction leaf (or parent component) pointing
  outside the install root is refused by the contained-join APIs exactly
  like an existing outside target — no `create_dir_all`/write can escape
  through an unresolved path.

## Validate first

Re-read `app/util-path/src/path.rs` (`join_clean`, `resolve_existing_prefix`,
the parent-resolution cache) and the write-side callers
(`phases/post.rs` verified-write paths, `atomic.rs` publish). Reproduce:
plant a dangling dir-link inside the install pointing outside, drive a
contained join + write, and confirm the write lands outside today, on the
current platform (junction on Windows, symlink where available). Also
confirm existing-target refusal still works (negative) so the fix stays
scoped to the dangling case.

## Plan (commits)

1. **Leaf resolution:** when the leaf exists as a link but its target does
   not (`symlink_metadata` says link, `canonicalize` says NotFound),
   resolve the link *target* lexically against its parent and require
   containment of the resolved absolute path — refuse, don't fall back to
   "missing leaf". Apply the same treatment to dangling parent components
   in `resolve_existing_prefix` (resolve the link, then continue with the
   remainder under the resolved parent, containment-checked).
2. **Cache window:** the resolved-parent cache widens TOCTOU if a cached
   dir is swapped for a link mid-run. Mitigate proportionately: re-check
   the final parent at write time where a cheap check exists, or bound the
   cache's trust (document + test). Do not redesign the cache in this task
   unless the simple re-check proves insufficient — note the residual in
   the commit message for the reviewer.
3. **Tests:** dangling dir-link leaf → refused, nothing created outside;
   dangling parent component → refused or safely resolved inside; creation
   through genuinely missing dirs still works; existing link tests
   (Unix leaf, Windows junction) unchanged and passing.

## Validation

- `cargo nextest run -p girpr-util-path`; post/atomic-write suites in
  girpr roots (`repair_post`); clippy.

## Out of scope

- TOCTOU-proof open-by-handle redesign, purge-walk containment (negative,
  already correct), `clear_readonly` link following (task 23).
