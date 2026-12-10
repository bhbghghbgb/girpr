# 02 — Swap the extracted wire walk to prost encoding primitives

- **Report:** F1 optional follow-up, lines 124–136. Depends on task 01.
  Guardrails: assumptions 1, lines 45–52.
- **Classification:** **behavior-adjacent — decision-gated.** This task may
  change which inputs abort the pre-count early (allocation-cap timing).
  It proceeds only through the decision point below; the extraction in
  task 01 stands on its own either way.
- **Goal:** if — and only if — equivalence can be demonstrated, replace the
  hand walk from task 01 with prost's encoding primitives (as
  `app/dispatch/src/proto.rs` already does), preserving the group-skip
  counting semantics explicitly.

## Validate first

Against the extracted walk from task 01, pin its current contract with
tests *before* touching it: (a) a malformed field stops the walk and the
real decoder reports it; (b) entries after a skipped group still count
toward caps; (c) an overlong/overflow varint encoding (tenth byte beyond
shift 63) is masked by the hand walk but rejected by prost's
`decode_varint`; (d) groups are skipped, not rejected (dispatch's walker
rejects groups — that semantic must not leak in). Characterize exactly
which inputs change behavior under prost primitives, separating decoded
output (must not change) from pre-count abort timing (may change).

## Decision point

The implementing session reports the characterization and a recommendation.
Accepting the abort-timing change is a product decision the orchestrator
records as a follow-up/blocked question; this task does not self-approve
it. Outcomes: (1) decision recorded as accept → implement commit 2;
(2) equivalence cannot be shown, or decision is no/deferred → stop after
the contract tests, report, and the task is marked skipped or blocked —
the contract tests from validation stay (they pin the hand walk either
way and belong in the proto leaf).

## Plan (commits, only if the decision is accept)

1. **Contract tests** pinning (a)–(d) above against the hand walk.
2. **Swap** the walk internals to prost encoding primitives, adding
   explicit group-skip handling so post-group entries still count.
   No cap values, error wording, or decoded output changes.

## Validation

- Proto leaf suite with the new contract tests; fetch and capture manifest
  suites; a corpus-style check that malformed inputs produce the same
  final error path (differing only in the documented abort timing).

## Out of scope

- Any change to caps, message types, or decoder behavior.
- Reusing dispatch's walker wholesale (it rejects groups).
