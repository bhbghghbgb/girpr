# T05 — Skip redundant manifest work on an already-current install

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

On an up-to-date install, stop downloading and decoding the local manifest when
its version already equals `latest`, and avoid building a reuse map that the
execute phase does not need — without changing plan estimates or the published
plan bytes.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:143-152` — F8, the unconditional
  `chunk_build(local)`, the tag-match check, the scan assumption and the
  `--print-plan` caveat.
- `docs/07-workspace-optimization-research.md:57-60` — A7, first-sighting order
  in reuse maps is published behaviour.
- `docs/07-workspace-optimization-research.md:28-33` — A3, stdout record stream
  is a contract.

## Boundary / approach

`src/repair/phases/metadata.rs:419-439` issues `chunk_build(local)` whenever a
local version is known. Add an equality gate against `latest` after the tag
match at `:421-432`. Then avoid the unconditional reuse-map build at
`src/repair/mod.rs:400-412` and `src/repair/phases/manifest.rs:245-279` when the
result would be empty or unused.

Validate the report's assumption that the scan's `dest_ok` / `source_ok`
already finds misplaced-but-correct chunks for a same-version build. If it does
not, keep the reuse map; skipping it would change repair behaviour.

`--print-plan` estimates consume the reuse map (`src/repair/mod.rs:924-931`),
so keep the map where exact estimates are required. Identify that path before
editing rather than assuming the gate is universally safe.

## Guardrails

- Published plan bytes, stdout record stream and key order are unchanged.
- Same-version, misplaced-file cases must still be repaired correctly.
- `--print-plan` estimates stay exact.
- Do not change the tag-match check or its failure text.
- No references to this package or the report.

## Proposed commit breakdown

1. Add the `local == latest` gate with a test for both branches.
2. Skip the reuse-map build where unused, preserving the `--print-plan` path,
   with a test for the estimate case.

## Validation

- Relevant `cargo nextest run` targets are green.
- Compare manifest request counts and decoded memory on an up-to-date fixture
  before/after.
- A same-version tree with a misplaced chunk is still repaired.
- `--print-plan` output is byte-identical on the same fixture.

## Done when

An up-to-date install issues no redundant local manifest request and builds no
unused reuse map, with plan bytes and estimates unchanged.
