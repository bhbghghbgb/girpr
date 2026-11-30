# T04 — gircap prose docs

> Temporary plan: these files and `FINDINGS.md` are deleted at completion. Do
> not reference them from code or permanent docs. Validate every claim against
> the current tree before editing; stop if the task is stale or blocked.

## Goal

Make gircap's spec/schema/plan/design stack one accurate, self-consistent
description of the artifact format and the tool, preserving the deliberate
distinction between contract, rationale and illustrative measurement.

## Findings references (read only these)

- `FINDINGS.md` §5 — gircap prose surface.
- `FINDINGS.md` §8 — external reference policy for the API literals.
- `FINDINGS.md` §1 — authority ranking (gircap owns its format, not girpr's CLI).

## Boundary / approach

Owns `tools/capture/README.md`, `tools/capture/docs/00-spec.md`,
`tools/capture/docs/01-artifact-schema.md`, `tools/capture/docs/02-plan.md`,
`tools/capture/docs/03-design-notes.md`, `tools/capture/docs/04-bundle-differ.md`,
`tools/capture/tools/README.md`. Does not edit Rust comments (T05).

- Revalidate the artifact schema and byte contracts against the code that emits
  and verifies them (`tools/capture/src/emit`, `verify`, `manifest`); rewrite
  stale tables rather than patching rows.
- Keep `03-design-notes.md:3-8`'s "nothing here is a contract" framing and its
  illustrative measurements; keep `04-bundle-differ.md`'s list of volatile
  fields. Status `200`/`404` and byte values in `01-artifact-schema.md` are CLI
  defaults/examples, not live measurements.
- Endpoint URLs at `00-spec.md:106,117` are API literals; revalidate against
  code, do not freelance-update. `tools/capture/README.md:201` is a local
  loopback URL and stays.
- Check all cross-links between `00`–`04`, to `tools/capture/README.md`, to
  `tools/capture/tools/README.md`, and to README / `docs/05` in the main project.
- Verify the tools README still describes scripts that exist. Replace measured
  counts with rule statements or a pointer to the generator/test, unless the
  number is the measurement's point, in which case date and scope it.

## Guardrails

- No changes to artifact bytes, schema version, key order, CLI help/goldens,
  tests or timestamps. No invented URLs or counts.

## Proposed commit breakdown

1. `docs: revalidate the gircap spec and artifact schema` — `00`, `01`.
2. `docs: align the gircap plan, design notes and differ doc` — `02`, `03`, `04`.
3. `docs: fix gircap cross-links and sweep volatile numbers` — all owned files.

## Validation

- Schema tables match the code's byte layout; all anchors between `00`–`04`
  resolve; tools README names existing scripts.
- `cargo check -p gircap --all-targets` is green (docs-only change).

## Done when

Format claims are revalidated, contract/rationale/illustration boundaries are
preserved, and no link is broken.
