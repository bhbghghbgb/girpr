# T10 — Remove redundant seeks in zero-fill and in-file copy

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Eliminate seeks that are redundant because the I/O is already contiguous, while
preserving the overlapping read-before-write contract of in-file copies.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:234-238` — F19, `zero_bounded`
  seeking before every 512 KiB piece.
- `docs/07-workspace-optimization-research.md:265-270` — F23, in-file copy
  seeking twice per piece and the overlap contract at `:51-58`.
- `docs/07-workspace-optimization-research.md:62-67` — A8, durability syncs are
  contracts.
- `docs/07-workspace-optimization-research.md:23-26` — A2, host-dependent wins.

## Boundary / approach

In `app/util-io/src/lib.rs:164-190`, `zero_bounded` seeks to `pos` inside the
loop even though writes are contiguous. Move the seek before the loop; the
shared zero block at `:20-26` is already correct. A 1 GiB hole currently costs
about 2047 redundant seeks.

In `app/util-io/src/lib.rs:94-157`, each piece seeks to `read_at`, reads exactly,
seeks to `write_at`, then writes all (with a possible further seek on a short
write). Evaluate replacing the two fds at one position with separate read and
write cursors advanced sequentially. This only pays for large overlapping
copies, so measure before committing it; if it does not win, leave the seek
version and report the idea as a follow-up. Preserve the read-before-write
overlap contract at `:51-58` — a naive switch to simultaneous cursors will break
copies whose source and destination ranges overlap.

Do not touch any `sync_all`/fsync calls (A8, F55).

## Guardrails

- Resulting bytes are identical for all overlap cases, including exact
  overlap and source-after-destination copies.
- Durability syncs and their ordering are untouched.
- A two-fd variant is kept only with a measured win on the target workload.
- No references to this package or the report.

## Proposed commit breakdown

1. Move `zero_bounded`'s seek outside the loop with a regression test.
2. Evaluate the sequential-cursor in-file copy; keep with measurement or
   revert and report as a follow-up.

## Validation

- Relevant `cargo nextest run` targets for util-io are green, including overlap
  cases.
- Count seeks on a large zero-fill and a large overlapping copy before/after.
- Report wall and cumulative time; discard the second change if it only helps
  on one host.

## Done when

`zero_bounded` seeks once, and in-file copy either avoids redundant seeks with
identical overlap behaviour and a measured win, or is left unchanged with the
idea recorded as a follow-up.
