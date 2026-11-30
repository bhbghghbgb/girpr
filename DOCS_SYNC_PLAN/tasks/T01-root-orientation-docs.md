# T01 — Root orientation docs: `README.md` and `REPAIR_FLOW.md`

> Temporary plan: these files and `FINDINGS.md` are deleted at completion. Do
> not reference them from code or permanent docs. Validate every claim against
> the current tree before editing; stop if the task is stale or blocked.

## Goal

Make the two root-facing documents one accurate, self-consistent entry point:
`README.md` as the sole contract authority with no contradictory duplicates,
and `REPAIR_FLOW.md` as a derived visual index whose diagram nodes and targeted
`rg` lookups resolve against the current tree. This task establishes the
authority, anti-volatility and reference-citation conventions that T02–T10
follow.

## Findings references (read only these)

- `FINDINGS.md` §1 — surface map and authority ranking.
- `FINDINGS.md` §2 — contradictions, duplicated contracts, volatile counts,
  atlas boundary, `rg` lookups.
- `FINDINGS.md` §8 — external reference policy for root docs (API literals).

## Boundary / approach

Owns `README.md` and `REPAIR_FLOW.md` only. It does **not** edit `docs/*` or tool
docs, but it records in the report which naming it treats as authoritative so
T03 can converge on it.

- Resolve the salvage-symbol, `RepairMode` ownership, purge-classifier and
  `game_dir`-timing contradictions by checking the current code first. Apply the
  chosen name in both root docs; report the decision for T03.
- Collapse the duplicated contract statements into one location per fact and
  leave pointers elsewhere. The atlas must not restate a flag default, exit
  code or `SUMMARY` key as authority; replace such restatements with pointers
  to README or the owning symbol.
- Make the "not a second contract" / "Contracts pinned here" boundary explicit.
  Do not publish a number the atlas itself says should be re-derived elsewhere.
- Sweep volatile content: diagram counts, the ~70-row entry-point table,
  "three invocation modes", "three tables", "two gates", `clamp(jobs,1,2)`,
  `COARSE_MTIME_TICK_NS = two seconds`, "three `#[ignore]`d cases", caps. Counts
  become rule statements or pointers to the owning symbol/flag.
- Re-run every `rg` lookup in `REPAIR_FLOW.md:73-129`; delete or fix dead ones.
  Verify diagrams and the linear spine against the current phase order; fix the
  index ordering (L3 #22 after L4 #19–#21).
- Keep the existing "no line numbers" policy and the `--scan` caveat at
  `REPAIR_FLOW.md:1111-1113`.
- State the convention for later tasks: one authority per contract fact; a
  reference-project claim names the pinned checkout and uses a symbol search,
  not a line number. Point at `docs/01:22-30` as the canonical citation rule
  rather than restating it here.

## Guardrails

- `--help`, `tests/cmd/help.trycmd`, exit codes, flag defaults, report key order
  and published bytes do not change. A code/doc mismatch is reported, not fixed
  by changing code.
- No invented line numbers or URLs; every anchor must name a symbol that exists.
- Both root docs have no external web links today; do not add one unless it is
  checked under `ORCHESTRATION.md` §6 and actually needed.
- No reference-project submodule changes.

## Proposed commit breakdown

1. `docs: revalidate the root README contract and deduplicate it` — contract
   rewrites and authority pointers in one reviewable unit.
2. `docs: regenerate REPAIR_FLOW lookups and diagrams` — `rg` lookups, atlas
   boundary, index order, volatile sweep.
3. `docs: align root docs on shared terminology` — only if 1–2 leave a mismatch.

## Validation

- Every `rg` lookup in the atlas resolves; every diagram node names a real
  symbol or event.
- `cargo nextest run -E 'binary(cli_contract)'` and the trycmd help case are green.
- Read both docs end to end once: no fact appears twice with different numbers
  or wording.

## Done when

One authority location per contract fact; no volatile counts or line pins in
either doc; every atlas lookup resolves; the citation and naming conventions are
stated in the report for later tasks.
