# T04 — Align permanent docs with the final ownership layout

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

After the three relocations, remove the documentation and naming drift around
the shared-crate root: make the permanent inventories describe the final tree,
and add the genuinely shared leaves that were missing from the inventory. This
is a documentation-only task; do not move or rename any crate here.

## Report references (read only these)

- `docs/10-shared-crate-ownership-findings.md:249-274` — F7, README inventory
  drift, overstated crate prose, the naming conflict and the missing shared rows.
- `docs/10-shared-crate-ownership-findings.md:276-287` — F8, which renames were
  indicated and which were not.
- `docs/10-shared-crate-ownership-findings.md:289-313` — F9, precedent for the
  convention (context, not work).
- `docs/10-shared-crate-ownership-findings.md:84-123` — F1, the authoritative
  shared/single-project classification.
- `docs/10-shared-crate-ownership-findings.md:212-231` — F5, shared leaves.
- `docs/10-shared-crate-ownership-findings.md:233-247` — F6, inverse direction;
  do not "fix" it here.
- `docs/10-shared-crate-ownership-findings.md:19-24` — A2, project boundary.

## Boundary / approach

Update `README.md`'s crate inventory to the tree produced by T01–T03:

- replace the `crates/line-reader/` and `crates/test-http/` rows with their
  `app/` paths under the product section, keeping their `girpr-` names;
- replace the `crates/cache-names/` row with `tools/sync/cache-names/` and
  `girsync-cache-names`, keeping the note that it owns the `girpr-cache`
  file-name reservation;
- add inventory rows for the genuinely shared leaves F7 says were omitted:
  `async-join`, `chunk-layout`, `retry-driver` and `loopback-mock`, using F1/F5
  to describe them rather than inventing new claims.

Update `tools/capture/docs/00-spec.md`'s older shared-leaf set with the direct
leaves F7 names that capture depends on (`request-url`, `hyp-wire`, `async-join`,
`retry-driver`, `chunk-layout`). Check `docs/03-repair-rust-implementation-plan.md`
for the girsync-free tempdir invariant and keep it accurate; do not add a claim
that a crate is shared unless F1 shows two project consumers.

Finish with a reference sweep: no permanent doc points at the old `crates/`
locations or the old crate name, and no code or doc references this plan package
or the report.

## Guardrails

- Documentation only: no manifest, source or dependency changes in this task.
- Do not "correct" F6 by moving `app/util-path` or `app/util-ini`; the report
  says they are not candidates for this class.
- Do not change the `girpr-cache` reservation spelling while renaming the crate
  in prose.
- Reuse F1/F5 wording; do not assert cross-project sharing from comments (A8).

## Proposed commit breakdown

1. Update the README inventory: relocated rows plus the missing shared rows.
2. Update `tools/capture/docs/00-spec.md` and, if needed, the `docs/03` invariant
   note.
3. Final reference sweep removing stale old paths/names from permanent docs.

The breakdown is a hypothesis; a different split is fine if the done condition
is met.

## Validation

- `rg` for `crates/line-reader`, `crates/test-http`, `crates/cache-names`,
  `girpr-cache-names` and `girpr_cache_names` in permanent docs returns only
  intentional historical mentions, if any.
- `rg` for `REFACTOR_PLAN` and `10-shared-crate-ownership-findings` outside this
  package returns nothing.
- Every inventory row's path exists and its name matches its manifest.

## Done when

Permanent docs describe the moved crates at their final paths and names, the
four shared leaves have rows, the capture spec lists the direct leaves it uses,
and no permanent doc references the temporary package or the report.
