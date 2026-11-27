# T02 — Bound target-tree growth (profile, cleanup, profiler targets)

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Stop the unbounded accumulation of dev-profile PDBs and test-binary copies under
`target/debug/build/*/<hash>/out/`, make the periodic cleanup an explicit part of
the HDD workflow, and keep the standalone I/O profiler from building into a
directory that tools walking `tests/` have to traverse.

## Report references (read only these)

- `docs/07-test-run-optimization-research.md:126-143` — F2, the per-build
  archive, PDB distribution, the dev-profile debug lever and cleanup need.
- `docs/07-test-run-optimization-research.md:248-253` — F10, the ignored profiler
  target tree and the out-of-tree target option.
- `docs/07-test-run-optimization-research.md:56-61` — A3, rebuild unit.
- `docs/07-test-run-optimization-research.md:94-97` — A8, host dependence;
  measure before/after.

## Boundary / approach

Three coordinated pieces:

1. Set `debug = "line-tables-only"` on `[profile.dev]` in the root `Cargo.toml`,
   keeping `codegen-units = 4` and leaving `[profile.test]` (`debug = 0`,
   `codegen-units = 1`, `incremental = false`) and `[profile.release]` untouched.
   Add a comment explaining that `CARGO_BIN_EXE_*` copies are dev-profile and
   that line tables keep source mapping without full type information.
2. Document the cleanup workflow in the permanent build/test guidance (the
   README build section is the natural home): a one-time removal of stale
   `target/debug/build/*/<hash>/out/*.pdb` and their associated binary copies,
   followed by a periodic `cargo clean` / `cargo clean -p` step for this HDD
   workflow. Write it self-contained, with no reference to this package or the
   report. The one-time deletion itself is a local action, not a commit.
3. Make the I/O-profiler instructions consistently direct Cargo output outside
   `tests/scripts/io-profile/` — the microbenchmark build already uses
   `--target-dir`; apply the same treatment to the profiler's `cargo check`
   line — and remove the leftover ignored `iot-bench/target/` tree locally.

## Guardrails

- Do not change `[profile.test]`, `[profile.release]`, the pinned toolchain or
  the linker (A7); those are settled decisions.
- Do not delete `target/` output needed by the current gate; cleanup targets
  stale hash-named directories only.
- Do not change what the product binary prints or how it behaves; debug info is
  build metadata, not program policy.
- The documented workflow must not reference the temporary plan files or the
  report.

## Proposed commit breakdown

1. `[profile.dev]` debug setting and its rationale comment.
2. README cleanup workflow note.
3. I/O-profiler target-dir consistency in `tests/scripts/io-profile/README.md`.

The breakdown is a hypothesis; combine or split as convenient.

## Validation

- Measure `target/` size and the PDB count/size distribution before and after
  cleanup; confirm stale copies are gone and current build output still works.
- Build the product and a `CARGO_BIN_EXE_gircap`-style target under the dev
  profile and confirm the resulting PDB is line-tables-only. Check that a
  debugger resolves source lines where one is available; otherwise record that
  it could not be checked here rather than claiming it.
- `cargo check --workspace --all-targets --all-features` is clean.
- No command in `tests/scripts/io-profile/README.md` builds into
  `tests/scripts/io-profile/**/target/`.

## Done when

Dev-profile debug info is line-tables-only, the cleanup workflow is documented
self-contained, the profiler commands keep Cargo output out of the source tree,
the leftover ignored tree is removed, and the full gate is still green.
