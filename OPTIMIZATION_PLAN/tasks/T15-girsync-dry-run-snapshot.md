# T15 — Use one redb snapshot for girsync dry-run reads

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Stop opening one redb read transaction per file in girsync dry-run phase A,
while preserving the cache-read test seam and the sidecar lock protocol.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:333-342` — F32, the per-file
  transactions, the `get_many_borrowed` seam and the `CACHE_READS` risk.
- `docs/07-workspace-optimization-research.md:344-349` — F33, the sidecar lock
  scope as a negative finding.
- `docs/07-workspace-optimization-research.md:62-67` — A8, lock scope is a
  contract.

## Boundary / approach

`tools/sync/src/effective/phase_a.rs:417-457` calls `cache.get` at `:421` and a
second `cache.get` on alternate-case miss at `:444`;
`tools/sync/cache/src/db/cachedb.rs:596-604` starts a fresh read transaction per
call. The non-dry path uses `CacheWrite::get` inside one open write transaction
(`write.rs:223-230`). Preload the needed entries once with `get_many_borrowed`
(`cachedb.rs:650-780`) into a map and serve lookups from it. A single snapshot is
also more consistent than one transaction per file.

Preserve the `CACHE_READS` test seam (`rename.rs:286-298`,
`cachedb.rs:560-593`); tests observe cache reads through it. Do not shorten the
sidecar lock scope (F33) or change the backup protocol (`open.rs:53-77`).

## Guardrails

- Cache-read counts observed through `CACHE_READS` remain meaningful; update
  only the tests whose premise intentionally changes.
- One consistent snapshot; alternate-case lookup behaviour is identical.
- Sidecar lock scope and durability guarantees untouched (A8, F33, F55).
- No change to published output or error text.
- No references to this package or the report.

## Proposed commit breakdown

1. Preload the phase-A entries with `get_many_borrowed` and serve from the map.
2. Preserve/adjust the `CACHE_READS` seam and add a consistency test.

## Validation

- Relevant `cargo nextest run` targets for girsync are green, especially cache
  read-count tests.
- Count transactions on a many-file dry run before/after.
- Confirm alternate-case lookups still hit the same entries.
- Report wall and cumulative time; the win is portability-limited by A2.

## Done when

Phase A uses one snapshot instead of one transaction per file, the read seam is
intact, and the sidecar lock protocol is unchanged.
