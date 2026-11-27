# T04 — Collapse the girsync-cache cold-load cluster

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Make one nextest process pay the large-binary load for the pure
`parse_cache_size_mib` assertions instead of several concurrent processes,
without dropping a single case.

## Report references (read only these)

- `docs/07-test-run-optimization-research.md:163-173` — F4, the cold loads, the
  fold candidate and the concurrency trial.
- `docs/07-test-run-optimization-research.md:38-46` — A1, one process per test.
- `docs/07-test-run-optimization-research.md:48-54` — A2, cold load charged to
  the first processes of a suite.
- `docs/07-test-run-optimization-research.md:94-97` — A8, measure both wall and
  cumulative time.

## Boundary / approach

Fold the pure parsing cases in the `#[cfg(test)] mod tests` of
`tools/sync/cache/src/db/backend.rs` (around lines 146-228) into a single labelled
test. Preserve each original input and expected result as a labelled assertion
or a table-driven case with a message that identifies the premise; preserve the
intent of the per-case doc comments. Do not change `parse_cache_size_mib`,
`CACHE_SIZE_ENV`, `DEFAULT_CACHE_SIZE_MIB` or any production code.

Optional second piece, kept only if measured: trial a lower nextest concurrency
for that binary (a `threads-required` override in `.config/nextest.toml` or a
`--test-threads` setting in the documented command). Compare serialized and
parallel timings; keep the change only if cumulative time drops without an
unacceptable wall-time regression on a low-core host, otherwise revert it and
report it as a follow-up rather than leaving a speculative setting behind.

## Guardrails

- No sleeps and no longer waits; no change to production behaviour.
- Do not lower `GIRSYNC_CACHE_SIZE_MIB`; redb treats it as a budget.
- Do not rename or merge any test named in `.config/nextest.toml` without
  updating the filter in the same change (validate which filters apply to this
  binary).
- Keep the no-fsync hooks and the in-memory cache seam untouched.
- No references to this package or the report.

## Proposed commit breakdown

1. Merge the parsing cases into one labelled test, preserving all assertions.
2. Optional: concurrency trial with the measurement rationale recorded in the
   commit message and config comment; revert instead of committing if it does
   not measure as a win.

The breakdown is a hypothesis; the merge may be a single commit.

## Validation

- `cargo nextest run -p girsync-cache` is green; count tests before and after.
- Confirm every original input/expected pair is still asserted, with a label
  that identifies it.
- Compare cumulative and wall timings (serialized and parallel), not wall time
  alone.
- Any nextest override filter still matches what it did before.

## Done when

One process pays the binary load for the parsing cluster, every original case is
still asserted, and any concurrency change is backed by measured timings or was
reverted.
