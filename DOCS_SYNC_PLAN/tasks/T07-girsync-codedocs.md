# T07 — girsync code documentation

> Temporary plan: these files and `FINDINGS.md` are deleted at completion. Do
> not reference them from code or permanent docs. Validate every claim against
> the current tree before editing; stop if the task is stale or blocked.

## Goal

Make girsync's Rust comments agree with its prose docs and with the code, with
one canonical, revalidated statement of the tracing-workaround bug and no stale
version claims copied across four sites.

## Findings references (read only these)

- `FINDINGS.md` §11 (sync slice) — tracing comment sites, version claim.
- `FINDINGS.md` §6 — the prose surface this must agree with.
- `FINDINGS.md` §8 — tracing issue/PR availability.

## Boundary / approach

Owns `//!`, `///` and explanatory inline comments under `tools/sync/`
(`src/`, `cache/`, `leaves/`, `test-support/`, `tests/`). Does not edit `.md`
files (T06) or code.

- Revalidate the five tracing issue/PR links and the
  "`tracing-core` 0.1.36, upstream `main` is still affected" claim at
  `crates/log/src/test_support.rs:234` and its three sync mirrors. The URLs
  resolve, but the "still affected" part may not: update all four sites together
  or leave all four with an explicit "as of <date>" qualifier.
- Keep one canonical linked explanation; local short `#3611` forms are acceptable
  only where the canonical entry is linked nearby or the crate owns the
  workaround.
- Convert source-path/line pins in comments to targeted symbol searches; do not
  invent line numbers.
- Preserve labelled historical/measurement comments; do not erase evidence to
  reduce duplication.

## Guardrails

- Comments only: no code, test assertion, fixture byte, CLI output or timestamp
  spelling changes. No invented hash, URL, version or line number.
- Do not add a comment referencing this package or `FINDINGS.md`.

## Proposed commit breakdown

1. `docs: revalidate the tracing workaround comments across girsync` — the four
   mirrors in one unit.
2. `docs: convert girsync source pins to symbol lookups` — parity/provenance
   comments.
3. `docs: final girsync comment consistency pass` — cross-links to T06 prose.

## Validation

- All five tracing URLs resolve; the version claim is consistent across sites.
- `cargo check -p girsync -p girsync-cache-json --all-targets` green; diff is
  comments only.

## Done when

One canonical statement survives, the version claim is revalidated or dated,
and prose and comments agree.
