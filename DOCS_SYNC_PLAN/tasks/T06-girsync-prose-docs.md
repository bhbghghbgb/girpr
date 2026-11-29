# T06 — `girsync` prose documentation

> Temporary plan: these files and `FINDINGS.md` are deleted at completion. Do
> not reference them from code or permanent docs. Validate every claim against
> the current tree before editing; stop if the task is stale or blocked.

## Goal

Make the girsync manual, design notes and cache-json README one consistent
surface: README for current user-facing behaviour, DESIGN-NOTES for invariants
and why, cache-json README for the converter. Remove the duplicated passages,
verify the anchors and re-derive the flag/exit/cache claims from the code.

## Findings references (read only these)

- `FINDINGS.md` §6 — the three files, their fragile ranges and duplication map.
- `FINDINGS.md` §11 — the shared-leaf ownership prose that overlaps root docs.
- `FINDINGS.md` §10 — contract surfaces.

## Boundary / approach

This task owns `tools/sync/README.md`, `tools/sync/DESIGN-NOTES.md` and
`tools/sync/cache-json/README.md`. It does not edit gircap docs (T04/T05),
girsync code comments (T07) or the research docs (T08).

- **README (1750 lines).** All Markdown anchors resolve today (`:120`, `:170`,
  `:449`, `:732`, `:830`, `:1122`, `:1493`); keep that true after any rewrite.
  Revalidate the behaviour contract: source layout `:28–63`, flags/defaults
  `:90–104`, NDJSON commands `:108–117`, log policy `:128–149`, stat-trust
  `:178–204`, hash-mode/exit-3 `:237–281`, rw defaults `:290–306`, canonical
  digest order `:380–393`, `COMMIT_INTERVAL` `:414–418`, cache rules
  `:434–467`, comparison `:498–528`, output events `:629–770`, exit codes
  `:1443–1448`, env switches `:1526–1594` and benchmark `:1602–1619`.
- **DESIGN-NOTES (919 lines).** It disclaims historical claims at `:10–12`;
  that is the authority line for why. Revalidate the invariant sites
  (`:52–59`, `:101–171`, `:178–207`, `:211–245`, `:262–351`, `:365–399`,
  `:425–705`, `:714–778`, `:792–848`, `:908–919`) and fix any name that moved.
- **Duplication.** Six README passages (`:354–359`, `:871–880`,
  `:1383–1389`, `:1659–1661`, `:1675–1683`, `:1684–1693`) overlap
  DESIGN-NOTES; `:106–117` duplicates the converter README; the shared-leaves
  paragraph at `:10` overlaps root-doc crate prose. Make one owner per fact and
  leave a pointer elsewhere.
- **cache-json README.** Verify commands `:13–22`, exit-3 cases `:27–29`,
  stream shape `:41–48`, `CACHE_VERSION = 4` (check `cache/src/schema.rs:27`),
  canonical digests `:52–57`, temp names `:66–74` and read seams `:91–96`.
- Rewriting a whole document is allowed when the duplication is tangled; keep
  the anchor names that other docs point at, or update those pointers in the
  same task.

## Guardrails

- No change to girsync flags, exit codes (0/2/3/4), cache schema/version,
  postcard bytes, lock/backup protocol, output event key order, test names or
  env-switch parsing. A mismatch is a follow-up, not a behaviour change.
- Do not edit the generated `*-short/` research extracts or the fixtures.
- Apply `README.md` § "Volatility policy": keep `CACHE_VERSION` and exit codes
  as single-authority contracts, but do not refresh bare counts, line pointers
  or repeated cache-name inventories in the two long documents. Prefer section
  names and a targeted search that still works after a refactor.
- No external URLs exist in this set; do not add unchecked ones.

## Proposed commit breakdown

1. `docs(sync): revalidate the girsync manual and complete the anchor sweep` —
   README, including duplication removal.
2. `docs(sync): align design notes with the current invariants` — DESIGN-NOTES.
3. `docs(sync): verify the cache-json converter contract` — cache-json README.

## Validation

- Every Markdown anchor in `tools/sync/README.md` resolves after the edits.
- `cargo check -p girsync -p girsync-cache-json --all-targets` and the girsync
  nextest suite are green.
- Read both README and DESIGN-NOTES once end to end: no fact has two different
  numbers, names or authority levels.

## Done when

README owns current behaviour, DESIGN-NOTES owns rationale without stale
historical claims, the converter README matches the code, and every anchor
resolves.
