# T09 — Share artifact-server manifest bytes across processes

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Stop re-reading the served manifest archives once per nextest process in the
artifact-server fixture, without changing a served byte or breaking bundle
isolation.

## Report references (read only these)

- `docs/07-test-run-optimization-research.md:224-234` — F8, the process-global
  cache, the cross-process fix options and the validation rule.
- `docs/07-test-run-optimization-research.md:38-46` — A1, one process per test;
  a `OnceLock` cannot reach across them.
- `docs/07-test-run-optimization-research.md:94-97` — A8, measure before/after.

## Boundary / approach

At the served-manifest cache section of
`app/test-fixtures/src/artifact_server.rs` (around lines 821-867), give the
archives a cross-process reuse path: publish decoded bytes once under a
content-keyed path in the ignored `target/` area and let each case read that
file, mirroring capture's shared-bundle fixture pattern. Validate the helper's
current name before copying the report's wording — it may have changed. The
existing per-process `OnceLock` can stay as a fast path if it does not obstruct
cross-process reuse.

Alternative: shrink the manifest set used by the replay fixture while preserving
every assertion that depends on it. Note that the six bridge cases are
`#[ignore]`d, so this cost is paid in the hand-run bridge run rather than the
default gate; validate with that command, not just `cargo nextest run --workspace`.

## Guardrails

- Served bytes are byte-for-byte contracts: no change to archive contents,
  routes, header values or request counts.
- Bundle isolation (`docs/05` §6.2) must remain intact: no mutable state may leak
  between captures.
- Do not enable ignored cases in the default gate.
- Any on-disk cache must live in the ignored `target/` area and be keyed by
  content, not by test name.
- No references to this package or the report.

## Proposed commit breakdown

1. Add the cross-process publish/read path (or the reduced fixture set).
2. Update the fixture call sites and the cache section docs.
3. Confirm the hand-run bridge command and isolation assertions pass.

The breakdown is a hypothesis; combine steps as convenient.

## Validation

- Run the hand-run bridge command and `cargo nextest run --workspace`; both are
  green.
- Compare io-profiler read-byte counters before and after for the bridge run.
- Confirm bundle isolation assertions still pass and served bytes are unchanged.
- Confirm no cache file is written outside the ignored target area.

## Done when

Manifest archives are decoded once per content key across processes (or the
fixture set is reduced with all assertions intact), served bytes are unchanged,
and bundle isolation still holds.
