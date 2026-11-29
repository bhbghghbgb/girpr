# T03 — Contract and audit docs (`docs/04`–`06`)

> Temporary plan: these files and `FINDINGS.md` are deleted at completion. Do
> not reference them from code or permanent docs. Validate every claim against
> the current tree before editing; stop if the task is stale or blocked.

## Goal

Make the scope/ceiling spec, the artifact-bridge spec and the panic audit agree
with README and with the code they describe. The headline defect is the B4
delete-ceiling wording in `docs/04`; the rest of the task is a contract-level
sweep of flags, SUMMARY keys, bridge gate commands and panic dispositions.

## Findings references (read only these)

- `FINDINGS.md` §4 — D04/D05/D06 stale-prone ranges and duplication.
- `FINDINGS.md` §2.1 — README's competing `--max-delete-bytes` wording and the
  authority map.
- `FINDINGS.md` §8.3 — production URLs named in these docs (D04/D05 have none).
- `FINDINGS.md` §10 — contract surfaces and cross-cutting risks.

## Boundary / approach

This task owns `docs/04-scope-limitation-spec.md`,
`docs/05-artifact-bridge-spec.md` and `docs/06-panic-audit.md`. It does not edit
README (T01), D01–D03 (T02), the capture docs (T04) or code comments (T05/T09).

- **B4 contradiction.** `D04:351–355` says `--max-delete-bytes` is evaluated
  once over the union of both purge passes; `README.md:456`, `D02:384–389` and
  FLOW `:630` say it is re-checked against the post-repair pass's own
  candidates. Read the actual re-check in `src/repair/` and decide which
  statement is true. Rewrite the wrong one here (if README is wrong, record a
  follow-up for the orchestrator to route back to T01 rather than editing it).
- **Flags, exit codes, SUMMARY.** Re-derive D04's flag sections (A1–E5,
  `:191–571`), pipeline order (`:574–634`), exit codes (`:637–674`) and SUMMARY
  key table (`:677–740`) from README and code. Keep D04's authority for the
  *rationale* of scopes and ceilings; delegate exact defaults and key spellings
  to README with a pointer instead of a second full table where that reads
  better. Check the `--sophon-base` limit at `:477–492` and the retry-status
  claim at `:516–517`.
- **Bridge.** Verify D05's Gate 1 commands (`:149–190`) and assertions
  (`:617–675`) against README:730–735/891–895 and
  `tests/artifact_repair_bridge.rs`. The two versions agree today; preserve
  that while fixing the drifted anchors. Keep the plan-out/stale-sweep caveats
  at `:508–513` and `:533–613` intact.
- **Panic audit.** D06 deliberately names symbols, not lines (`:19`). Verify
  every symbol in the `:23–50` table and every pinning test at `:70–86` still
  exists; if a symbol moved, name its current home rather than introducing line
  numbers. Preserve the gaps section (`:92–98`) as honest open risks.

## Guardrails

- No change to exit codes, flag defaults, SUMMARY keys, bridge assertions,
  trace-line spellings or test names. If code and docs disagree on a contract,
  stop and report a follow-up.
- Do not weaken the bridge spec's preconditions (`exit 0`,
  `local_manifest != unavailable`, `scoped=1`, `config_bumped=0`).
- Do not convert D05's redacted example URLs into invented live URLs.
- Apply `README.md` § "Volatility policy": keep D06's symbol-based policy (it
  is already the right model), and do not refresh bare counts or `path:line`
  pointers in D04/D05 when a section name, flag name or targeted search says the
  same thing. Exit codes and SUMMARY keys are contracts, not inventory counts.
- D04/D05/D06 have no external URLs; do not add checked ones unless a claim
  genuinely needs an outside source.

## Proposed commit breakdown

1. `docs(scope): resolve the delete-ceiling wording and revalidate the contract tables` —
   B4 first, then flags/exit/SUMMARY.
2. `docs(bridge): revalidate gate commands, replay rules and assertions` — D05.
3. `docs(panic): verify the site and test tables` — D06, only if anything moved.

## Validation

- Quote the code path that settles the B4 question in the implementor's report.
- The bridge commands in D05 and README produce the same literal text; the
  named tests exist under the named binaries.
- `cargo nextest run --workspace` and the trycmd help case are green.

## Done when

D04 no longer contradicts README/D02/FLOW, D05's operator commands and
assertions match the code, and D06's symbol table is current without losing its
no-line-number policy.
