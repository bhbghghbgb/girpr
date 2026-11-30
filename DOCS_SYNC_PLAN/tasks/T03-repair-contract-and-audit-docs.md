# T03 — Repair contract and audit docs: `docs/04`–`docs/06`

> Temporary plan: these files and `FINDINGS.md` are deleted at completion. Do
> not reference them from code or permanent docs. Validate every claim against
> the current tree before editing; stop if the task is stale or blocked.

## Goal

Bring the scope/ceiling spec, artifact bridge spec and panic audit into line
with the code and with README's authority, removing duplicated contract tables
and stale counts without losing the byte-level precision of the bridge.

## Findings references (read only these)

- `FINDINGS.md` §4 — scope/bridge/audit specifics.
- `FINDINGS.md` §2 — the contradictions T01 resolved (consume its decisions).
- `FINDINGS.md` §1 — authority ranking.

## Boundary / approach

Owns `docs/04-scope-limitation-spec.md`, `docs/05-artifact-bridge-spec.md`,
`docs/06-panic-audit.md`. Does not edit README, `REPAIR_FLOW.md`, `docs/01`–`03`.

- `docs/04` defers to README's "Machine contracts" in many places while
  restating exit codes, `SUMMARY` keys and byte pairs. Replace the duplicated
  tables with pointers and keep only scope/ceiling rationale and typed rules.
  Apply T01's naming decisions (`classify_purge_path_visible`,
  `salvage_order_refs`).
- Revalidate flag rules A1–E5 (`docs/04:199-245`) and the ordered `PLAN` line
  format against `app/repair-plan/` and `src/repair/scope/`. Keep byte-contract
  examples, marked illustrative; drop "a measured capture shows" claims that
  are not revalidated.
- `docs/05`: revalidate gates, replay server routes, recorded error shapes and
  assertion tables against `tests/artifact_repair_bridge.rs` and
  `app/test-fixtures/src/artifact_server.rs`; rewrite stale tables rather than
  patching rows.
- `docs/06`: keep its existing symbol-not-line policy; revalidate the site and
  disposition table against current sources and pinning tests. Do not replace
  symbols with line numbers.
- Check the cross-references to `README.md`, `docs/03` and
  `app/fetch/src/sophon/stream.rs`.

## Guardrails

- No changes to behaviour, published `PLAN`/`SUMMARY` bytes, key order, exit
  codes, schemas, `--help`, golden output or tests.
- No invented counts, line numbers or URLs; no reference-project submodule edits.

## Proposed commit breakdown

1. `docs: fold README contract duplicates out of the scope spec` — `docs/04`.
2. `docs: revalidate the artifact bridge spec against the harness` — `docs/05`.
3. `docs: refresh the panic audit dispositions` — `docs/06`.

## Validation

- Every relative link and `§n` reference resolves; exit codes and `SUMMARY`
  keys stated here match README exactly where referenced.
- Bridge byte examples still match the harness's literal-byte tests.

## Done when

Each doc has one authority level, no duplicated contract table, no volatile
count or line pin, and all claims are revalidated against code.
