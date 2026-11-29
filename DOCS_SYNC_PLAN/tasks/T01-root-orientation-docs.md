# T01 — Root orientation docs: `README.md` and `REPAIR_FLOW.md`

> Temporary plan: these files and `FINDINGS.md` are deleted at completion. Do
> not reference them from code or permanent docs. Validate every claim against
> the current tree before editing; stop if the task is stale or blocked.

## Goal

Make the two root-facing documents one accurate, self-consistent entry point:
a `README.md` with no duplicated contract statements and a complete test map,
and a `REPAIR_FLOW.md` whose 22 diagrams point at the symbols that exist today.
This task also fixes the shared terminology and reference-citation convention
that T02–T10 follow.

## Findings references (read only these)

- `FINDINGS.md` §1 — surface map and authority ranking.
- `FINDINGS.md` §2.1 — README duplication, incomplete test table, exact claims.
- `FINDINGS.md` §2.2 — the 15 verified stale `path:line` anchors in FLOW.
- `FINDINGS.md` §9 — reference-project pin vs upstream-head decision.
- `FINDINGS.md` §10 — cross-cutting risks.

## Boundary / approach

This task owns `README.md` and `REPAIR_FLOW.md` only; it does not edit `docs/*`
or tool docs. In particular it does **not** rewrite `docs/04`'s B4 wording —
that belongs to T03 — but it records in its report which wording it treats as
authoritative so T03 can converge on it.

- `README.md`: collapse the duplicated `docs/01 §6` + `docs/03 §7` links
  (`:464`, `:501–502`) and the duplicated resume paragraph (`:354–358` vs
  `:974–979`) into one location with a pointer from the other. Re-derive the
  entry-point table (`:99–106`) from the current `[[test]]` roots in
  `Cargo.toml` and the actual files under `tests/`; the current table omits
  twelve existing roots. Revalidate the exact claims at `:259–273` (exit
  codes), `:277–279`, `:330`, `:342`, `:362–366`, `:374–383`, `:450–451`,
  `:719`, `:738–751`, `:780–784`, `:797–800`, `:802–830`, `:933–935`,
  `:483–508` and the manual verification at `:504–508` against code. Correct
  only what the code proves wrong; a help/golden change needs its own work.
- `REPAIR_FLOW.md`: it declares at `:4` that anchors point at the current
  checkout, which is the root cause of the drift in §2.2. Convert the atlas to
  **semantic anchors**: name the function/event in each node and, where a reader
  needs to find it, include a targeted `rg -n '<symbol>' <path>` lookup that
  survives edits and moves. Keep a literal `path:line` only where the diagram
  genuinely needs an exact location, and pair it with the symbol name so the
  line can be re-derived. Do not publish the 15-line offset table from the
  findings. Verify the structural counts (`:3`, `:13`, `:39`, `:954–958`) but
  prefer removing them or stating how to derive them over restating a bare
  number that will drift again. Preserve the unique `--scan` caveat at
  `:1111–1113`.
- Rewriting either document wholesale is allowed; if the flow atlas is
  restructured, keep the zoom-level index (`:33–58`) and the sources list
  (`:1127–1138`) accurate.
- Establish the convention used by later tasks: a claim about a reference
  project names the pinned local checkout (and its commit when a web link is
  present), and a claim about CLI/exit/report behaviour points at README as
  authority.

## Guardrails

- `--help` output, `tests/cmd/help.trycmd`, exit-code values, flag defaults,
  report key order and published bytes do not change. If a doc claim disagrees
  with code, confirm from the code and change the doc only; if the code itself
  is wrong, stop and report a follow-up.
- Prefer symbols and targeted searches to `path:line` pointers, and remove bare
  inventory counts rather than refreshing them. A retained line number must name
  a symbol that exists at that line today and be re-derivable; no placeholders
  or invented line numbers. Apply `README.md` § "Volatility policy".
- Both docs have no external URLs today; do not add one unless it is checked
  under `ORCHESTRATION.md` §6 and actually needed.
- No changes to the reference-project submodules.

## Proposed commit breakdown

1. `docs: deduplicate the root README and complete its entry-point map` — the
   contract revalidation and table rebuild in one reviewable unit.
2. `docs: replace REPAIR_FLOW line anchors with stable lookups` — the semantic
   anchor conversion, removal of bare counts and the preserved `--scan` caveat.
3. `docs: align the two root docs on shared terminology` — only if the first
   two commits leave a cross-document mismatch (optional).

## Validation

- Every markdown link in `README.md` resolves; every retained `path:line`
  anchor in `REPAIR_FLOW.md` is checked against the named symbol and every
  semantic anchor's targeted search finds the symbol (a scripted `rg` sweep is
  fine; do not commit the script).
- `cargo nextest run -E 'binary(cli_contract)'` and the trycmd help case are
  green, confirming no contract drift.
- Read both documents end to end once after the edits: no fact appears twice
  with different numbers or wording.

## Done when

The README has one authority location per contract fact and a complete test
map; the flow atlas uses stable semantic anchors (any retained line pointer is
re-derivable and no bare inventory counts remain); the reference-citation
convention is stated in the report and used consistently in both documents.
