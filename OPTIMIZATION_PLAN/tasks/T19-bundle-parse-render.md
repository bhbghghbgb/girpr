# T19 — Parse and render bundle documents once per phase

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Stop parsing the same bundle documents twice and stop re-rendering all close-out
documents just to append the A16 row.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:394-402` — F38, double parse of
  `MANIFEST.json` and versioned documents, and the diagnosis order to keep.
- `docs/07-workspace-optimization-research.md:404-412` — F39, two or three
  close-out write passes and the A16 rehash that must stay.
- `docs/07-workspace-optimization-research.md:28-33` — A3, document bytes and
  diagnosis text are contracts.

## Boundary / approach

`tools/capture/src/verify/bundle.rs:99` reads/parses `MANIFEST.json` for
`schema_version` via `probe_manifest` (`:463-505`), then `:112` reads and parses
it again via `read_json` (`:349-352`). `read_versioned_json` (`:381-404`) does the
same for every other required document. Parse once and reuse the bytes/value.
Measure `from_value` versus `from_slice` before choosing; it is not universally
faster. Keep the "version before missing field" diagnosis
(`verify/tests.rs:646-735`) intact.

For F39, `tools/capture/src/emit/closeout.rs:216-221` writes `selfcheck.json`,
`MANIFEST.json`, `README.md` and a first `checksums.json`; `:227` runs full A16;
`:248-260` appends the A16 row, rebuilds `Selfcheck`, rewrites `selfcheck.json`
and `README.md` and re-scans `checksums.json`; `:278-293` may do a third pass.
Mutate only the A16 row instead of re-rendering every assertion and
re-serializing both documents, following `emit/index.rs:478-510` which already
reuses digests for unchanged files (`scan_reusing`). The A16 rehash itself is the
proof and must stay (`closeout.rs:126-141`, `two_passes_converge`).

## Guardrails

- "Version before missing field" diagnosis and its text are unchanged.
- A16 proof and two-pass convergence are intact.
- Final document bytes are identical on the reference bundle.
- No change to published output or error text.
- No references to this package or the report.

## Proposed commit breakdown

1. Parse each required document once with a measured value/slice choice.
2. Update close-out to mutate only the A16 row and avoid repeat renders.
3. Verify pinned diagnosis and document-byte tests.

## Validation

- Relevant `cargo nextest run` targets for capture are green, including
  `two_passes_converge` and diagnosis-order tests.
- Final bundle bytes are identical to the current output on the reference
  bundle.
- Count parses and close-out writes before/after.
- Report peak allocation and wall/cumulative time.

## Done when

Each document is parsed once per phase, close-out avoids full re-renders for the
A16 row, and all document bytes and diagnostics are unchanged.
