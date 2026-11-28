# T11 — Reuse one metadata read in lock, hardlink and key paths

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Cut repeated `stat`/`open` calls in shared lock acquisition and hardlink
inspection, and fold the FNV key in one write instead of one per byte, without
changing identity facts or lock scope.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:240-247` — F20, the repeated
  metadata calls in lock acquisition.
- `docs/07-workspace-optimization-research.md:249-255` — F21, three path
  resolutions in `hardlink::info`.
- `docs/07-workspace-optimization-research.md:285-289` — F26, byte-at-a-time
  FNV folding and the duplicate UTF-8 check.
- `docs/07-workspace-optimization-research.md:62-67` — A8, lock scope is a
  contract.

## Boundary / approach

In `app/lock/src/lib.rs:246-294,325-350`, `file.metadata()` at `:251`,
`link_count_of(file)` at `:269` (another `fstat`/`GetFileInformationByHandle`,
see `crates/fs-identity/src/lib.rs:96-108`), `symlink_metadata(path)` at `:276`,
`facts_of(file)` at `:326` (a third metadata call) and another
`symlink_metadata` or reparse-preserving open at `:334-350` all inspect the same
handle/path. Derive the facts from one already-read metadata call and reuse one
path stat.

In `tools/sync/leaves/src/hardlink.rs:64-70`, replace the three resolutions
(`link_count_at`, `std::fs::metadata`, `identity_at`) with one `metadata` plus
raw facts that supply link count, regular-file type, volume and index.
`crates/fs-identity/src/lib.rs:132-134` also duplicates a handle where raw facts
suffice.

For F26, `app/lock/src/lib.rs:140-180` calls `hasher.write(&[byte])` per byte and
revalidates UTF-8 with `to_str()` after `to_string_lossy()`. Fold the bytes in a
single `write` and remove the duplicate UTF-8 check; the resulting key bytes
must be identical.

## Guardrails

- Identity/link-count/type facts are identical; no TOCTOU window is widened.
- Lock scope and durability syncs are unchanged (A8, F33, F55).
- FNV key bytes must remain identical, including lossy-converted paths.
- No change to published output or error text.
- No references to this package or the report.

## Proposed commit breakdown

1. Consolidate metadata reads in lock acquisition.
2. Consolidate path resolution in `hardlink::info` and the duplicate handle in
   `fs-identity`.
3. Fold the FNV key once and remove the duplicate UTF-8 validation.

## Validation

- Relevant `cargo nextest run` targets for lock, fs-identity and sync leaves
  are green.
- Count syscalls/opens per acquire and per copied file before/after.
- Confirm lock identity semantics on symlink and hardlink fixtures are
  unchanged.
- Confirm FNV keys are byte-identical on ASCII, non-UTF-8 and long paths.

## Done when

Each path uses one metadata/stat source, the key bytes are unchanged, and lock
scope and identity semantics still hold.
