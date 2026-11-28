# T09 — Reuse hash buffers instead of allocating per file

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Remove the fresh 512 KiB buffer allocated per copied sync file and the fresh
256 KiB buffer allocated per persistent-file verification, using buffers that
already exist or are pooled elsewhere.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:213-218` — F16, `hash_file`
  allocating `vec![0u8; CHUNK]` while its caller owns a reusable buffer and
  `hash_file_with_buf` already exists.
- `docs/07-workspace-optimization-research.md:220-225` — F17, the fresh
  `verify_path` buffer versus the 512 KiB thread-local pool.
- `docs/07-workspace-optimization-research.md:28-33` — A3, digest bytes are
  contracts.

## Boundary / approach

In `tools/sync/cache/src/hash/stream.rs:90-99`, `hash_file` allocates
`vec![0u8; CHUNK]` on every call. Its hot caller
`tools/sync/src/commands/sync/apply/copy.rs:357-411` already owns a worker-reused
buffer at `:363`, hands it to `copy_and_stamp` at `:377`, and leaves it idle at
`:401`; `hash_file_with_buf` at `:109-117` already accepts a buffer. Thread the
existing buffer through instead of allocating a second one.

In `app/fetch/src/persistent.rs:53-54,413-427`, `verify_path` allocates and
zeroes a new 256 KiB buffer per file. Use the 512 KiB thread-local pool from
`app/util-hash/src/md5.rs:9-35`, which also halves the read syscalls. Keep buffer
ownership per task/thread; do not share a mutable buffer across concurrent
verifications.

## Guardrails

- Digest bytes and verification verdicts are identical.
- Buffers are not shared across threads concurrently; pool lifetime semantics
  stay intact.
- No change to error text or published output.
- No references to this package or the report.

## Proposed commit breakdown

1. Pass the worker-owned buffer into `hash_file_with_buf` in the sync copy path.
2. Switch `verify_path` to the pooled buffer and align it to 512 KiB.

## Validation

- Relevant `cargo nextest run` targets for sync, sync-cache and fetch are green.
- Count allocations per copied/verified file before/after; expect zero fresh
  buffer allocations in these paths.
- Confirm digests and read counts on existing fixtures; the persistent path
  should issue roughly half the reads.

## Done when

Neither path allocates a fresh per-file buffer, and digests and verdicts are
unchanged.
