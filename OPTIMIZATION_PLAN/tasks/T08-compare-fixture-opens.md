# T08 — Seed compare fixtures without repeated redb opens

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Remove the repeated file-backed redb opens from the three slow
`girsync::compare` tests without weakening the ordering assertion they protect.

## Report references (read only these)

- `docs/07-test-run-optimization-research.md:206-222` — F7, the three cases,
  the repeated opens, the two fix options and the ordering guardrail.
- `docs/07-test-run-optimization-research.md:72-76` — A5, no-fsync and scratch
  policy already in force.
- `docs/07-test-run-optimization-research.md:94-97` — A8, measure before/after.

## Boundary / approach

In `tools/sync/tests/compare.rs`, the cases around lines 539, 584 and 639 each
call `cmd_update` twice and `cmd_compare` once or twice, and every command opens
a file-backed cache. Replace that chain with direct seeding of the two cache
files through a small test-only `CacheDb` helper (one open per file), keeping one
end-to-end `cmd_compare` assertion per case.

Alternative where the folder cache is not the subject: route the folder-side
commands through the existing in-memory seam
(`tools/sync/test-support/src/lib.rs:93-102`) while keeping the record file real.
The case
`an_uncovered_record_fails_before_the_folder_side_is_resolved` must still observe
a **real read-write folder cache**, so use the seeding approach there if the
in-memory seam would hide the behaviour under test.

## Guardrails

- Do not change production command semantics or cache format.
- Do not lower `GIRSYNC_CACHE_SIZE_MIB`; keep the no-fsync hooks and the shared
  scratch policy.
- Do not scale the fixture down further; it is two directories with one
  five-byte file.
- Preserve the ordering assertion in the uncovered-record case.
- No references to this package or the report.

## Proposed commit breakdown

1. Add the test-only cache-seeding helper.
2. Convert the three cases, keeping one end-to-end assertion each.
3. Verify the ordering case still uses a real read-write folder cache.

The breakdown is a hypothesis; the helper and conversions may be one commit.

## Validation

- Targeted nextest run for the `compare` integration test is green.
- Report per-test seconds before and after for the three named cases.
- Confirm the uncovered-record case still opens a real read-write folder cache
  and its ordering assertion still observes that read.
- No production code or cache-format change.

## Done when

Each case pays at most one file-backed open per cache file, the ordering
assertion is intact, and the measured case times drop.
