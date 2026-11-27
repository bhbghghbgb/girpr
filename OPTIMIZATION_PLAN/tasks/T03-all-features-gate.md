# T03 — Narrow the canonical gate to tests that actually run

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Make the documented canonical nextest gate stop compiling a test binary whose
cases never run, while still exercising every test-support feature the suite
needs.

## Report references (read only these)

- `docs/07-test-run-optimization-research.md:145-159` — F3, the empty
  `bundle_shapes` binary under `--all-features` and the two fix options.
- `docs/07-test-run-optimization-research.md:63-70` — A4, the gate builds more
  than the product.
- `docs/07-test-run-optimization-research.md:94-97` — A8, re-measure.

## Boundary / approach

Preferred: narrow the documented gate at `README.md:382` from
`cargo nextest run --workspace --all-features` to `cargo nextest run --workspace`,
after confirming that the test-support features it needs are already enabled
through dev-dependencies and that no intended test disappears. Keep the
`cargo check` / `cargo clippy --all-features` lines above it as compilation
gates; this task is about the test gate only. Keep the hand-run command for
`bundle_shapes` documented, including its `--run-ignored only` form.

Alternative, only if narrowing loses real coverage: move the manually gated
`bundle_shapes` target so `--all-features` cannot reach it. A crate-level `cfg`
alone is not enough — Cargo still builds and links an empty binary.

## Guardrails

- Do not change test bodies, feature defaults in manifests, or the ignored
  status of the `bundle_shapes` cases.
- Do not drop visibility of host-dependent skips (the nextest overrides in
  `.config/nextest.toml`); do not add ignored control runs.
- Do not change published bytes or CLI output.
- No references to this package or the report in permanent docs.

## Proposed commit breakdown

1. Narrow the gate command in `README.md`, adjusting its surrounding prose.
2. If needed, a manifest/feature adjustment that preserves coverage.
3. Re-state the hand-run `bundle_shapes` command if the gate prose moved.

The breakdown is a hypothesis; the doc-only change may be a single commit.

## Validation

- Compare `cargo nextest list --workspace` with
  `cargo nextest list --workspace --all-features`; every case the gate is meant
  to cover appears in the narrowed set.
- An A/B clean build confirms the `bundle_shapes` link step is absent under the
  new gate and that no required feature was lost.
- The full narrowed gate is green with host-dependent skips still visible.
- `bundle_shapes` is still runnable by hand with its documented command.

## Done when

The canonical gate no longer links a binary whose cases never run, no intended
coverage was lost, and the hand-run path for the ignored cases still works.
