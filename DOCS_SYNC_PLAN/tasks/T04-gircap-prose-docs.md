# T04 — `gircap` prose documentation

> Temporary plan: these files and `FINDINGS.md` are deleted at completion. Do
> not reference them from code or permanent docs. Validate every claim against
> the current tree before editing; stop if the task is stale or blocked.

## Goal

Make the gircap documentation set one consistent source: the spec owns
semantics, the artifact schema owns bytes, the README is orientation only, and
the plan/design/differ documents own structure, rationale and the differ. Fix
the known broken anchors and label, and revalidate the example values and CLI
claims against the current tool.

## Findings references (read only these)

- `FINDINGS.md` §5 — the seven gircap prose files, authority ranking, duplication
  and fragile ranges.
- `FINDINGS.md` §8.3 — redacted example URLs in `01-artifact-schema.md`.
- `FINDINGS.md` §10 — contract surfaces.

## Boundary / approach

This task owns `tools/capture/README.md`, `tools/capture/docs/00-spec.md`,
`01-artifact-schema.md`, `02-plan.md`, `03-design-notes.md`,
`04-bundle-differ.md` and `tools/capture/tools/README.md`. It does not edit
gircap code comments (T05), core docs (T01–T03), or girsync (T06/T07).

- **Authority and duplication.** Keep `00-spec.md` as semantics (it honestly
  says "where this document and the code disagree, the code is right" at
  `:6–8`), `01-artifact-schema.md` as bytes, README as orientation. Collapse or
  point-at rather than duplicate: `README:41–49`/`:212–215`, `README:145–167`
  vs spec §4/6/7, `README:179–204` vs spec `:978–1158`, A-IDs in spec §6 vs
  schema §16 vs plan `:344`, gate blind-spots in plan `:287–307` vs design §3
  vs differ §1–3.
- **Broken links.** `tools/capture/tools/README.md:15` claims `§4.1` but links
  to a spec file with no such anchor; `02-plan.md:304` has a stray backtick in a
  link label. Fix both by pointing at a real anchor/heading or by making the
  reference plain text, as appropriate. Check every remaining Markdown link and
  anchor in the set.
- **Byte/schema facts.** Verify `schema_version: 3` (README `:133–143`, schema
  `:5,118`, `:1206–1209`) against `SCHEMA_VERSION` in code, plus defaults at
  schema `:16–21,138–139,426,488,503`. The worked examples naming
  `HoYoChannel.dll` and `00664172.blk` come from an older bundle; either mark
  them explicitly as illustrative or update them from a real current bundle —
  do not mix the two conventions in one document.
- **Spec facts.** Revalidate the live endpoints at spec `:106,117`, the
  failure shapes `:139–148`, wire/zstd/MD5 facts `:188–241`, A1–A23 `:637–664`,
  CLI defaults `:781–851` and bridge procedure `:978–1158` against the code.
  Availability-check the URLs; redacted `https://…` placeholders in the schema
  are deliberate and must stay recognisably placeholders.
- A full rewrite of any one document is allowed; keep the document roles and
  the A-ID vocabulary stable across rewrites.

## Guardrails

- No change to artifact bytes, schema version, CLI defaults, exit codes, A-ID
  meanings, published JSON key order or test names. Report a code/doc mismatch
  as a follow-up instead of changing code.
- Do not hand-edit the generated `artifacts/**/README.md`; it is a rendering of
  `MANIFEST.json` and `selfcheck.json`.
- Apply `README.md` § "Volatility policy": `schema_version` is a contract that
  the schema doc owns (with a pointer to `SCHEMA_VERSION` in code), not a number
  to repeat in every document. Do not carry forward file inventories, "largest
  module" counts or example file-name lists as durable facts; use section names
  and targeted searches, and mark illustrative examples as such.
- Do not turn a redacted URL into an invented concrete one.

## Proposed commit breakdown

1. `docs(capture): reduce the README to verified orientation` — README links,
   status table, gate commands, duplication.
2. `docs(capture): revalidate the spec and schema against the current tool` —
   `00-spec.md` and `01-artifact-schema.md`, including checked endpoints and
   example provenance.
3. `docs(capture): fix plan/design/differ anchors and duplication` — `02-plan`,
   `03-design-notes`, `04-bundle-differ`, `tools/README.md`.

## Validation

- Every Markdown link and anchor in the set resolves; the false `§4.1` label
  and stray backtick are gone.
- `SCHEMA_VERSION` and all quoted defaults match the code; example file names
  are either marked illustrative or taken from a real verified bundle.
- `cargo check -p gircap --all-targets` and the gircap unit tests are green.

## Done when

Each of the seven documents has one clear role, no duplicated contract
statement disagrees with another, and all links, anchors and byte-level claims
have been checked against the current tool.
