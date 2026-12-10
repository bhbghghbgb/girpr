# 39 — Trim derived markdown to links plus diagram-only content

- **Report:** F11 markdown bullet, lines 618–628. Guardrails: authority
  documents stay as-is (lines 624–625); `reference-projects/` provenance
  pointers are specific and useful — keep them (lines 625–628).
- **Classification:** pure docs refactor. No behavior risk.
- **Goal:** the derived copies (`REPAIR_FLOW.md` as a "derived index",
  `tools/sync/DESIGN-NOTES.md` overlapping `tools/sync/README.md`) shrink
  to links plus genuinely diagram-only content, instead of restating the
  same contracts a second time. The authority documents (`README.md`,
  `docs/01`–`06`) are not trim targets.

## Validate first

For each derived document, section by section, classify content as:
contract restatement (→ link to the authority), diagram/flow content
unique to the derived doc (→ keep), or unique decision archaeology with
no authority home (→ stop for that section and report; moving substance
into an authority doc is a separate decision, suggest as follow-up). Check
inbound links from surviving docs/code comments to sections being
removed — a removed section that other files point at must keep its
heading or the pointers must be updated in the same commit. `tools/scripts/*-research/`
notes (dated launch archaeology): validate before touching anything —
the report names them as restatement context, but deleting dated research
notes wholesale is not this task; at most, leave them and report.

## Plan (commits)

One commit per derived document. Each keeps: title/purpose stating it is
derived, links to the authority sections it previously restated, and its
diagram-only content. Contract text that tests or `SUMMARY` documentation
depend on stays in the authority doc untouched.

## Validation

- Link check by grep: every removed heading has no surviving inbound
  link, or the link was retargeted in the same commit.
- Confirm `README.md` and `docs/01`–`06` diffs are empty.

## Out of scope

- Editing authority documents (any content problem found there is a
  follow-up suggestion, not an edit here).
- `reference-projects/` pointers and the `tools/capture/docs/` set beyond
  what validation proves is pure restatement (suggest, don't sweep).
