# T13 — Experiment/design: give girpr's fast-resume durability a test seam

- Source: report F7 (lines 192-222); F6 (166-190) for the sibling
  fixture pattern; existing fsync-skip negative finding (410-417).
  Read those first, then revalidate against current code.
- Size (revalidate): M/L, experiment / own checkpoint (CP12) — the seam
  design is the deliverable and is reviewed alone.
- Depends on: T05's pattern if T05 landed (non-blocking: if T05 was
  skipped/reverted, derive from the revalidated code and say so).

## Goal

Girpr's fast-resume integration cases can skip commit fsyncs through a
deliberate test seam — mirroring girsync's injected-data precedent or
the existing util-ini env hook, chosen with the trade-off argued from
the code — while production durability stays the default everywhere,
the leaf-level durability pins keep passing unmodified, and at least
one integration case per commit path still runs at production durability.

## Suggested commits

1. Commit 1 — the seam (carrier + wiring through the test-support run
   context or the chosen hook), production defaults untouched, with the
   design rationale stated in durable terms where the seam lives.
2. Commit 2 — integration cases opting in, per commit path, keeping the
   required production-durability witness cases explicit.
3. Commit 3 (only if needed) — nextest env/setup wiring if the env-hook
   route is chosen; keep it separate so the carrier choice is
   revertible independently.

## Implementation plan

- Revalidate the three precedents yourself before choosing: girsync's
  `TestHooks.no_fsync` injected as data (and its design notes rejecting
  env hooks for spawned suites), util-ini's runner-exported
  `GIRPR_TEST_NO_FSYNC` env hook covering `config.ini` writes, and
  fast-resume's currently `pub(crate)` durability setter reachable only
  from leaf unit tests. The fast-resume integration root cannot reach
  that setter today — that reach problem is what the seam solves;
  choose the carrier deliberately and argue it in the return (the
  report's framing is a starting point, not a verdict).
- Honor the contract risk head-on: durability is a stated contract of
  the fast-resume record. Mitigations are not optional: leaf pins
  (`Durability::Immediate` assertions) pass unmodified, and each commit
  path keeps at least one integration-strength case at production
  durability. If your design cannot provide both, stop and return
  `blocked` with the design question — this is exactly the decision
  class the orchestrator surfaces rather than guesses around.
- Scope discipline: the seam relaxes commits made through the
  test-support run context only. Spawned-binary paths inherit nothing
  unless the env-hook route is chosen, in which case the
  spawned-binary inheritance is part of the design argument and the
  nextest setup wiring must match `.config/nextest-test-env` ownership
  conventions (the env file is the single home for globally inherited
  hooks — see the nextest config's own comments).
- The fresh-redb-file-per-run cost is irreducible without an in-memory
  backend girpr's state layer does not have; do not promise it away.
  What this task buys is the commit fsyncs only.
- Time the fast-resume integration root before/after in this session;
  report method + figures to the orchestrator (never committed).

## Out of scope / do not do

- Any production-path durability change, new in-memory backend, or
  record-format change.
- Adding spawns or using the seam as a pretext to restructure cases
  (GUARDRAILS: remaining binary spawns pin process-level contracts).
- Touching girsync's seam or the util-ini hook beyond reading them as
  precedent.

## Validation

- Fast-resume leaf + integration suites green; durability pin tests
  pass unmodified (diff-visible).
- Production-durability witness cases identified by name in the return
  and passing at production durability.
- Grep account: every relaxed commit flows through the seam; no
  production caller can reach the relaxed setting by default (unset =
  durable, demonstrated by the witness cases or a unit pin).
- Before/after timings returned.

## Stop / skip conditions

- Return `blocked` (plain-text question via STATE persistent notes) if
  the seam design needs a product/contract decision the tree cannot
  answer — notably if no carrier preserves both mitigations.
- Return `skipped` if measurement shows commit fsyncs are negligible in
  the integration root — with figures. A well-measured skip is complete.

## Standing rules (every task)

- Goal over plan: reduce build time on change, test run time, and
  resource use — especially HDD traffic. Improvise where current code
  proves a better shape; state the deviation for the reviewer.
- Validate against current code first; time the affected suites before
  and after. If a premise is stale or unsupported, stop, make no commits
  for that task/part, and return the evidence.
- Implementation must not reference this plan directory or the report
  (no paths, task/finding ids in code, comments, docs, or manifests) —
  both are deleted when orchestration ends. Keep commit messages free of
  plan references too.
- File/line citations belong only in temporary report/plan files, never
  in retained documentation; retained docs cite own code by symbol plus
  targeted lookup, avoid volatile content where unnecessary, and cite
  referenced projects only by pinned commit hash (line numbers where a
  focused scope is wanted) with a GitHub link.
- Never run the built girpr binary with the repo root (or `.`) as
  `--game-path` — fresh temp directory only, `git status` before/after;
  most runs of this task need no binary probe at all.
- Run the gate appropriate to the touch and state exactly what was run.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question, in plain text);
commits made; validation run with results and timings; the chosen
carrier and its argument against the rejected precedent; witness cases
at production durability; deviations; follow-up suggestions only.
