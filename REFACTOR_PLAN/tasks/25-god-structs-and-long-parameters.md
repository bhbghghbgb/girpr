# 25 — God-struct conversions and long parameter lists

- **Report:** F5 god-structs and long-parameter bullets, lines 336–359;
  deliberate re-validations to preserve, lines 360–366. Guardrails:
  negative findings, lines 735–773.
- **Classification:** API/type refactor, **gated**: several sub-items are
  explicitly "only as a deliberate API pass, or not at all". This task
  scopes what is safe now and stops on the rest — a partial outcome with
  reasons reported is a successful outcome.
- **Goal:** remove the `PlanPhase`→`PlanWork` hand-conversion hazard and
  the named long-parameter lists; substruct `RunCtx`/`Args` only if the
  test-seam migration proves mechanical. `Summary` flag setters are not
  churned blindly.

## Validate first

For each sub-item, re-derive current sites (locations may have moved in
task 15's split):

- `PlanPhase`↔`PlanWork` hand conversion: count fields both sides; a
  `From` impl or merged bag is safe only if every field maps 1:1 today.
- Long parameter lists (report lines 353–359): confirm each site and that
  a `Preflight`-style struct (`scope/limits.rs` is the in-tree model)
  fits without changing call semantics.
- `RunCtx` (30 `pub` fields, mutated directly by tests): enumerate every
  direct test mutation. If substructing touches more than a trivial,
  mechanical set of test sites, that sub-item stops here.
- `Summary`/`SummaryFlags` in `app/report`: ~20 direct-mutation sites in
  `src/repair/**`. Typed setters cross the crate boundary — out unless
  validation shows a same-shape mechanical pass; default is leave.

## Decision points (per sub-item, recorded for review)

- **In scope by default:** `From`/merged-bag for `PlanPhase`/`PlanWork`
  (if 1:1), parameter-structs at the named long-list sites, naming the
  lower-priority tuples from report lines 331–335 where these commits
  touch them.
- **Gated:** `RunCtx`/`Args` substructs (`EndpointOverrides`, `ModeFlags`)
  — proceed only on a mechanical test-seam migration; the final
  `into_ctx` assembly must still populate everything it does today.
- **Default out:** `Summary` typed setters and the
  `RunCtx → UnitInputs → UnitCtx → Arc<FileCtx>` dedup. Implement only on
  evidence they are mechanical; otherwise report as follow-up material.

Deliberate re-validations (endpoints, fingerprint round-trip, chunk
ranges, scope re-decision — report lines 360–366) are preserved by
typing, never deleted, in every sub-item.

## Plan (commits)

One commit per sub-item actually taken, in the order above. Each commit
must be independently green; a gated sub-item that validation rejects
produces no commit and a reported reason.

## Validation

- Root-package and report-crate suites (`cargo nextest`), clippy on
  touched crates. SUMMARY and exit-code contract tests unchanged.
- For any taken `RunCtx` substruct: the direct-mutation test sites all
  compile and pass with no test weakened (no deleted assertions).

## Out of scope

- Tasks 21–23's types (already landed; reuse them, do not redo).
- Splitting files further (tasks 15–20 done).
