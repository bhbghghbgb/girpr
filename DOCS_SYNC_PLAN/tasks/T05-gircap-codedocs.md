# T05 — gircap code documentation

> Temporary plan: these files and `FINDINGS.md` are deleted at completion. Do
> not reference them from code or permanent docs. Validate every claim against
> the current tree before editing; stop if the task is stale or blocked.

## Goal

Make gircap's Rust comments agree with its prose docs and with the code they
sit on, without changing any behavior or golden output.

## Findings references (read only these)

- `FINDINGS.md` §11 (capture slice) — line pins, measured observations, incident
  notes, upstream spellings.
- `FINDINGS.md` §5 — the prose surface this must agree with.

## Boundary / approach

Owns `//!`, `///` and explanatory inline comments under `tools/capture/`
(`src/`, `http/`, `hash/`, `test-support/`, `tests/`, `manual-tests/`). Does not
edit `.md` files (T04) or code.

- Convert upstream `File.cs:NNN`-style line pins in comments to targeted symbol
  searches; keep any pinned-checkout caveat once per file group, not per comment.
- Revalidate the measured observations that are already labelled as such
  (`tools/capture/src/hyp/types.rs`, `src/measured_fixture.rs`,
  `http/src/tests.rs`, and the frozen fixture comments). Keep them labelled;
  verify none is presented as a current value.
- Keep short incident-hash notes (`d745680`, `f9352f7`) as historical explanations
  or link them; do not delete the explanation and do not invent a hash.
- Do not "fix" real upstream names such as
  `GetAvaliableGameSophonPatchManifests` — the misspelling is load-bearing.
- Check any tracing-issue short forms against the canonical entry maintained by
  T07/T09; keep one linked entry, not several copies.

## Guardrails

- Comments only: no code, test assertion, fixture byte, CLI output or timestamp
  spelling changes. No invented date, hash, URL or line number.
- Do not add a comment that references this package or `FINDINGS.md`.

## Proposed commit breakdown

1. `docs: convert gircap source-path and line pins to symbol lookups` — parity
   and provenance comments.
2. `docs: qualify gircap measured observations and incident notes` — labelled
   historical comments.
3. `docs: final gircap comment consistency pass` — cross-links to prose docs.

## Validation

- No `:NNN` source pin remains in a comment unless it pins wire bytes.
- `cargo check -p gircap --all-targets` and `cargo nextest run -p gircap` green.
- Diff contains only comment lines.

## Done when

Every claim resolves against the current code or pinned clone, and prose and
comments describe the same artifact format.
