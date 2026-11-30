# T02 — Repair design docs: `docs/01`–`docs/03`

> Temporary plan: these files and `FINDINGS.md` are deleted at completion. Do
> not reference them from code or permanent docs. Validate every claim against
> the current tree before editing; stop if the task is stale or blocked.

## Goal

Make the findings, chunk spec and Rust implementation plan one consistent
design narrative that agrees with the shipped code and with T01's authority
decisions, without duplicating the README contract.

## Findings references (read only these)

- `FINDINGS.md` §1 — authority ranking.
- `FINDINGS.md` §3 — provenance claims, API literals, stale symbol names.
- `FINDINGS.md` §2 — the contradictions T01 resolved (consume its decisions).
- `FINDINGS.md` §7 — research handoffs into `docs/03` §7 (report/decide).
- `FINDINGS.md` §9 — pinned checkout vs upstream head.

## Boundary / approach

Owns `docs/01-repair-findings-and-verdict.md`, `docs/02-repair-chunk-spec.md`,
`docs/03-repair-rust-implementation-plan.md`. Does not edit README,
`REPAIR_FLOW.md` or `docs/04`–`06`.

- `docs/01:22-30` already owns the reference-project citation convention. Keep
  it there and make the other docs point to it; do not restate the pinned-vs-head
  caveat in every doc.
- Revalidate every Starward/Collapse behavior claim against the pinned clone
  with a symbol search (`rg -n 'Symbol' reference-projects/...`). Rewrite the
  findings narrative if it contradicts the shipped implementation.
- Revalidate the API endpoint literals (`docs/01:41-45`, `docs/02:11-16`,
  `docs/03:431`) against `crates/model/`, `app/fetch/` and `app/dispatch/`;
  a doc mirrors a code constant and changes only with the code.
- Apply T01's decisions for `salvage_order_refs`, `RepairMode` ownership and
  `classify_purge_path_visible` (`docs/03:22,49,53,221`); fix the `game_dir`
  step-0 wording in `docs/02:53-56`.
- `docs/03` is an implementation plan: check it names modules/leaves that exist.
  Where it duplicates README's module table, leave a pointer and keep only
  plan-specific rationale. Keep the byte-critical facts (proto tags, misspelled
  `chuncks`, opaque tag 6, `unknown_field6`) intact.
- Decide, with T08's findings, the five research handoffs: conditional
  `ctable.dat` copy (`docs/03:367-368,457`), `base_res_version_hash` omission
  (`:318`), `DownloadPref` premise (`:328`), Bilibili codename check, and the
  `game_dir` timing. Record the decision and rationale in the report.
- Drop stale counts and line pins; keep illustrative examples marked as such.

## Guardrails

- No code, published bytes, schemas, key order, exit codes or golden output
  changes; no reference-project submodule updates.
- No invented revision, URL, line number or version; an unverifiable claim is
  reported as a follow-up.
- Do not retarget Starward links to upstream head without fixing the renamed
  `src/Starward.RPC` paths and re-deriving every cited line range.

## Proposed commit breakdown

1. `docs: revalidate launcher findings and provenance citations` — `docs/01`.
2. `docs: align chunk spec with the shipped write modes` — `docs/02`.
3. `docs: update the Rust implementation plan and persistent section` — `docs/03`.
4. `docs: converge docs/01-03 on shared terminology` — cross-doc pointers.

## Validation

- Every reference-project claim has a working symbol lookup in the pinned clone.
- All `§n` references and relative links resolve; no doc restates a flag default
  or exit code as authority.

## Done when

The three docs agree with the code and with each other; the citation convention
has one home; research handoffs are decided or explicitly deferred.
