# T12 — Amortize temp-gate stats and atomic-publish parent checks

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Feed the first metadata result into the temp-path presence/length gate and hash
through the already-open handle, and stop calling `create_dir_all` on every
atomic publish into an already-known parent.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:257-263` — F22, repeated stats
  and reopens in temp skip/promote gates and the scan mtime path.
- `docs/07-workspace-optimization-research.md:279-283` — F25, `create_dir_all`
  on every `write_atomic_with`.
- `docs/07-workspace-optimization-research.md:62-67` — A8, atomic-publish
  fsyncs and crash-safety ordering are contracts.

## Boundary / approach

`src/repair/file/temp.rs:50-77` stats the final path and then stats it again via
`util::file_len` at `:60` before hashing by path at `:76`. The temp path in
`src/repair/file/mod.rs` and `temp.rs:872-879` repeats the pattern at promote.
`src/repair/scan.rs:428-433` stats for mtime then opens by path again. Feed the
first metadata into the presence/length gate and hash through the open handle
where possible; this also closes a small TOCTOU window rather than widening it.

In `app/util-path/src/atomic.rs:163-167`, `create_dir_all` runs for each
`write_atomic_with`. Skip it when the parent is already known to exist, using a
caller-owned set of parents or an equivalent local check. Do not touch the
atomic-publish fsyncs at `:173-192` or the temp-file/rename ordering.

Coordinate with T14, which changes call sites in `src/repair/phases/post.rs`;
this task changes the shared helper, so keep the two sequential as planned.

## Guardrails

- Crash-safety ordering, temp file naming and fsyncs are untouched (A8, F55).
- TOCTOU windows are narrowed, never widened; a file replaced between stat and
  hash must not be silently accepted.
- Published output and error text unchanged.
- No references to this package or the report.

## Proposed commit breakdown

1. Reuse first metadata in the temp skip/promote gates and scan mtime path.
2. Skip redundant `create_dir_all` with a caller-owned parent set.

## Validation

- Relevant `cargo nextest run` targets for repair and util-path are green.
- Count stat/open calls per temp case before/after.
- Confirm atomic publish still creates missing parents on first write and keeps
  its fsync and rename ordering.
- Confirm a race fixture (file replaced between stat and hash) is rejected.

## Done when

The gates use one stat and hash through the open handle, and repeated publishes
into an existing parent no longer call `create_dir_all` without changing
durability guarantees.
