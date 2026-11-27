# T05 — Fold pure assertion clusters in the capture binaries

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Cut nextest process spawns for the largest tight pure clusters in `gircap` and
`gircap-http`, keeping every assertion, every distinct premise and every
host-dependent skip.

## Report references (read only these)

- `docs/07-test-run-optimization-research.md:175-190` — F5, the unmerged
  clusters, their sizes, the paths and the validation rule.
- `docs/07-test-run-optimization-research.md:38-46` — A1, one process per test.
- `docs/07-test-run-optimization-research.md:48-54` — A2, cold binary load.
- `docs/07-test-run-optimization-research.md:78-87` — A6, small sleeps and
  deadline guards; do not add waits.
- `docs/07-test-run-optimization-research.md:94-97` — A8, measure before/after.

## Boundary / approach

Candidate clusters named by the report (validate counts against the current
tree): `gircap` `verify::tests` (~49 cases) in
`tools/capture/src/verify/tests.rs` and `tools/capture/src/verify/mod.rs`,
`emit::index::tests` (~38) in `tools/capture/src/emit/index.rs`,
`verify::materialize::tests` (~23), and `gircap-http` `http::tests` (~49) in
`tools/capture/http/src/tests.rs`.

Use the labelled-single-test pattern already applied at
`tools/capture/src/config/tests.rs:780`: group tight pure assertions into one
test with a label on each case so a failure still identifies its premise.
Preserve assertion messages and the intent of doc comments. Prioritize by
measured cluster size; a cluster of roughly ten short cases saves about a second
of cumulative time. Folding a bounded, high-value subset is acceptable — explain
the choice rather than forcing every listed cluster.

Do **not** merge tests named in `.config/nextest.toml` overrides, host-dependent
skips that print a skip line (the `verify` module has self-skipping link tests),
log-capture users, or the ignored hand-run `bundle_shapes` cases.

## Guardrails

- No production behaviour change; no new sleeps or longer waits (A6).
- Do not add parameterized macros such as `rstest` to existing loop tables.
- Do not merge cases whose distinct premise needs a separate process (skip
  visibility, log capture, process-wide state).
- Published bytes, golden output and error wording are contracts.
- No references to this package or the report.

## Proposed commit breakdown

1. Fold one `gircap` cluster.
2. Fold the next `gircap` cluster(s).
3. Fold the `gircap-http` cluster.
4. Final assertion-inventory and filter check.

The breakdown is a hypothesis; split by cluster or binary as convenient.

## Validation

- `cargo nextest run -p gircap -p gircap-http` is green, and host-dependent
  skips still report their skip lines.
- Report test counts and cumulative seconds before and after; check that
  cumulative time dropped, not just wall time.
- Inventory every original assertion in the folded clusters and confirm it is
  still present under a label.
- No `.config/nextest.toml` filter dangles after the merge.

## Done when

The largest safe clusters are folded into labelled tests, cumulative seconds
dropped, and no assertion, skip visibility or distinct premise was lost.
