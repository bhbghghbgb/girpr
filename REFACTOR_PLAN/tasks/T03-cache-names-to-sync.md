# T03 — Move and rename `cache-names` into the girsync tool

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Make `crates/` contain only genuinely shared crates by relocating the
girsync-only `cache-names` leaf into `tools/sync/` and giving it the owning
project's prefix: `girpr-cache-names` → `girsync-cache-names`. This task also
removes the single test-only edge that forced the leaf into the shared root:
`girpr-tempdir` must stay girsync-free.

## Report references (read only these)

- `docs/10-shared-crate-ownership-findings.md:94` — F1 inventory row (girsync-only).
- `docs/10-shared-crate-ownership-findings.md:177-210` — F4, production
  consumers, the tempdir test-only leak, the dependency-inversion workaround and
  the prefix conflict.
- `docs/10-shared-crate-ownership-findings.md:258-263` — F7, naming drift and the
  distinction between the crate name and the `girpr-cache` reservation string.
- `docs/10-shared-crate-ownership-findings.md:278-281` — F8, the rename surface.
- `docs/10-shared-crate-ownership-findings.md:42-46` — A5, test-only consumers.
- `docs/10-shared-crate-ownership-findings.md:47-51` — A6, policy in leaves.
- `docs/10-shared-crate-ownership-findings.md:76-80` — A11, workspace plumbing.

## Boundary / approach

Move `crates/cache-names/` to `tools/sync/cache-names/`, rename the package and
lib target to `girsync-cache-names` / `girsync_cache_names`, and update the
workspace `members` list, the path dependencies in `tools/sync` and
`tools/sync/cache`, every `use girpr_cache_names` site, and `Cargo.lock` together
(A10, A11). The rename is part of the ownership fix, not a stylistic extra: this
is the only single-project leaf whose prefix names another project (F8).

Then remove the `girpr-cache-names` edge from `crates/tempdir/Cargo.toml`. The
only reader is the girsync-only `test_support::entry_names` helper, so express
that filter on the girsync side instead — for example by having girsync tests
call `entry_names_with(dir, |n| !girsync_cache_names::has_cache_prefix(n))` or by
moving the helper into `girsync-test-support`. Choose the seam that keeps
`girpr-tempdir` girsync-free and does not change the four other
`entry_names_with` callers, which pass `|_| true`. Update tempdir's `test_support`
docs so they no longer point at the removed leaf.

Keep the leaf std-only and keep the Windows-only ASCII-case fold rule exactly as
it is. `CACHE_PREFIX = "girpr-cache"` is a **file-name reservation**, not the
crate name: do not change that string, the recognizers' semantics, or any
published path/state name.

## Guardrails

- No gircap or girpr production crate may gain a dependency on this leaf.
- Do not depend on `girsync-cache` from `girpr-tempdir`; that is the original
  inversion this leaf was created to avoid (F4).
- Do not relocate genuinely shared leaves nearby (F5) and do not touch the
  inverse-direction findings in F6.
- Published bytes and state names are contracts (A7): no spelling change to the
  `girpr-cache*` reservation, backups or `old-*` snapshots.
- README inventory rows and `tools/capture/docs/00-spec.md` are handled by T04.

## Proposed commit breakdown

1. Move and rename the crate; update workspace membership, the two girsync path
   dependencies, all `use` paths and `Cargo.lock`.
2. Remove the tempdir edge and move the girsync-only `entry_names` filter to the
   girsync side; correct tempdir's `test_support` docs.
3. Adopt the new leaf name in girsync production and girsync tests; confirm no
   other project gained an edge.
4. Correct the leaf's own description and header to describe girsync ownership.

The breakdown is a hypothesis; a different split is fine if the done condition
is met and no published byte or file-name reservation changes.

## Validation

- `cargo metadata --no-deps` shows the new member and no `crates/cache-names`
  path; `girpr-tempdir` has no edge to any girsync crate.
- `cargo nextest` for `girsync`, `girsync-cache`, `girsync-cache-json`,
  `girsync-test-support`, `girpr-tempdir` and their integration tests, including
  the Windows-only case-fold behavior where testable.
- Search the tree for stale `girpr-cache-names` / `girpr_cache_names` references.

## Done when

The leaf lives under `tools/sync/` with a `girsync-` prefix, only girsync
projects consume it, `girpr-tempdir` is still girsync-free, and the
`girpr-cache` reservation string is byte-identical.
