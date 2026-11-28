# T17 — Give gircap materialize a rebuild-only path

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Stop running the entire bundle verifier before writing any file when the user
only asked `materialize` to write files, while keeping the verdict explicit
rather than silently dropping contract checks.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:371-383` — F36, the full
  `reverify` call, what it rehashes/re-reads, the rebuild-only primitives and
  the reduced-summary requirement.
- `docs/07-workspace-optimization-research.md:28-33` — A3, diagnostic output
  may shrink here when it skips work; byte contracts stay pinned.
- `docs/07-workspace-optimization-research.md:23-26` — A2, host-dependent wins.

## Boundary / approach

`tools/capture/src/run/mod.rs:792` calls `verify::reverify(bundle)` and uses only
`report.rebuilt` at `:795-822`. That verifier
(`tools/capture/src/verify/report.rs:144-285`) rehashes every file (A16),
re-reads and re-measures every blob (A6), performs rebuild-all, per-pair
A7/A8/A11/A18, config/A17/coverage and agreement checks, and deliberately keeps
the whole rebuilt fixture in memory (~135 MB on the reference).

`tools/capture/src/materialize.rs:101-178,306-330` already provides
`ChunksByFile::build` plus `rebuild_all_with` alone. Add a rebuild-only path for
`materialize` that uses those primitives without the full verifier.

The report is explicit that the `checks_total` / `agrees_with_recording`
verdict (`run/mod.rs:831-849`) is a contract. Provide a reduced-but-explicit
summary or an opt-out flag that states which checks were skipped. This is the
area the brief explicitly permits shrinking, but do not drop the verdict
silently.

## Guardrails

- Written file bytes are identical to the current verifier-backed path.
- A16 proof and the A16 contract table stay intact where the full verification
  path is used; any summary change updates its tests/contracts in the same
  change.
- Skipped checks are named in the output, not hidden.
- The deliberately different full-verify command is untouched.
- No references to this package or the report.

## Proposed commit breakdown

1. Add the rebuild-only path using `ChunksByFile::build` and
   `rebuild_all_with`.
2. Define the reduced summary/opt-out flag and update the contract table/tests.
3. Measure the avoided rehash, blob re-read and `game/`/`expected/` reads.

## Validation

- Relevant `cargo nextest run` targets for capture are green, including
  two-pass convergence and A16 tests.
- Materialized bytes are identical to the current path on the reference bundle.
- Verify the reduced summary names the skipped checks and keeps the verdict
  explicit.
- Report peak RSS and wall/cumulative time before/after.

## Done when

`materialize` writes files without a full reverify, the output explicitly
states what was skipped, and all written bytes and the full-verify path are
unchanged.
