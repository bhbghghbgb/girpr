# T16 — Trim girsync serde allocations and guard debug payloads

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Remove two allocations per known digest in the pinned serde format and stop
building unbounded debug strings in girsync when debug logging is enabled.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:351-357` — F34, the full Vec and
  sort/collect on serialize, and the pinned format.
- `docs/07-workspace-optimization-research.md:359-367` — F35, the unbounded
  copy/mkdir plan debug line and the per-file algorithm-name Vec.
- `docs/07-workspace-optimization-research.md:511-514` — F54, the existing
  guarded-logging model to copy.
- `docs/07-workspace-optimization-research.md:28-33` — A3, diagnostic output is
  the one area explicitly allowed to shrink when it skips work.

## Boundary / approach

`tools/sync/cache/src/hash/digestset.rs:440-459` deserializes into a full
`Vec<(String, Vec<u8>)>` and feeds each pair through `insert_named` (`:297`),
then shrinks once; `:421-437` collects and sorts a `Vec<(&str, &[u8])>` for
serialization. Use a visitor that feeds pairs directly and fixed slots for known
algorithms, removing two allocations per known digest per row. The format is
pinned: serialized bytes must stay identical.

For F35, guard `tools/sync/src/commands/sync/mod.rs:488-489`, which formats the
entire copy/mkdir plan into one `debug!` line, and
`tools/sync/src/effective/phase_c.rs:156-160`, which builds an algorithm-name
`Vec` per hashed file under `trace!`. Follow the explicit `STATIC_MAX_LEVEL` /
`enabled!` guards in `tools/sync/src/report/mod.rs:117-153`. A "first N plus a
total count" policy is acceptable; this is the diagnostic area the report
allows to shrink when it avoids work.

## Guardrails

- Serde bytes are byte-identical; no format change.
- Diagnostic output may only shrink where it skips work, and must keep a count
  of omitted entries.
- No benefit is claimed when levels are off; macros are already lazy.
- No change to published non-diagnostic output or error text.
- No references to this package or the report.

## Proposed commit breakdown

1. Replace the digest-set intermediate collections with a visitor and fixed
   slots.
2. Guard or cap the two unbounded debug payloads.

## Validation

- Relevant `cargo nextest run` targets for sync and sync-cache are green.
- Serialize/deserialize round-trips are byte-identical on existing fixtures.
- With debug enabled on a large plan, confirm the log line is bounded and a
  total count is present; with debug off, confirm no extra work is done.
- Report allocation counts before/after for a large cache.

## Done when

Digest-set codec allocations are removed without a format change, and large
debug payloads are bounded or guarded with an omitted count retained.
