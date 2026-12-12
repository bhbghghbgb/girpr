# T16 — Conditional: unify the two loopback mock stacks

- Source: report F14 (lines 363-387), wiremock half. Read it first,
  then revalidate both stacks against current code.
- Size (revalidate): L if it proceeds at all, conditional / checkpoint
  CP15 (with the final review).
- Depends on: T15 disposition (sequence only). Proceeds ONLY if (a) a
  test-build change in this orchestration already forced the area, or
  (b) session measurement shows the wiremock subtree's build cost is
  material on this host. Absent both, the correct return is `skipped`
  with the measurement or the absence of a forcing change as evidence.

## Goal

If — and only if — the condition above is met: the wiremock-backed
loopback-mock leaf and the axum-based test servers
(`app/test-http`, capture test-support servers) become one stack, so
the wiremock dependency subtree leaves the test-only build graph,
without losing any mock capability current suites rely on (notably
cases a well-behaved mock cannot express, such as malformed
`Content-Length` raw-socket scenarios, which already keep their own
helper by design).

## Suggested commits

Only sketched if the condition is met; the implementing session
re-plans commit boundaries after its own inventory:

1. Commit 1 — capability inventory and gap list (returned to the
   orchestrator, not committed as a doc unless a live doc needs it):
   every consumer of the wiremock leaf, every capability it uses.
2. Per-consumer migration commits (one consumer cluster per commit,
   green on its own), then a final removal commit for the wiremock
   dependency and leaf rewiring.
3. Separate commit for any duplicate-version fallout in the lockfile
   that verification forces.

## Implementation plan

- Inventory both stacks by capability, not by crate name: canned
  replies, request recording/assertion, delay/dribble behaviors,
  malformed-response needs, spawn-vs-in-process shapes. The raw-socket
  escape hatch is a capability, not an oversight — a unified stack that
  cannot lie about `Content-Length` breaks cases by design; keep the
  hatch explicitly.
- Measure before touching: sized build-graph and timed test-build
  evidence for the wiremock subtree's actual cost on this host. If the
  condition in the header is not met by that evidence (and no earlier
  task forced the area), return `skipped` — duplicate-version compile
  cost is paid once per dep change, and an unforced L-sized migration
  to save it is the run-away this orchestration's follow-up discipline
  exists to prevent.
- If proceeding: migrate consumers onto the surviving stack in the
  order that retires wiremock last; each consumer's suite passes before
  the next begins. Prefer extending the axum-based side (already in
  the tree for other suites) over writing a third stack, but defend
  the choice from the capability inventory, not from this paragraph.
- Watch feature unification: removing wiremock changes feature sets of
  shared deps (the remaining duplicate versions in the report are the
  map); a graph change that silently alters a shipped feature is a
  stop condition, verified via the ratified gate.

## Out of scope / do not do

- Any migration begun without meeting the header condition.
- Changing mock *behavior* for consumers, production HTTP code, or the
  malformed-response raw-socket helper's existence.
- Chasing remaining duplicate versions (base64/hashbrown/shlex/syn)
  beyond what wiremock removal naturally resolves; leftovers are
  follow-up suggestions for triage, not this task's tail.

## Validation

- If landed: every former wiremock consumer's suite green; full
  documented gate green; dependency-graph account before/after showing
  the wiremock subtree gone (figures returned, not committed).
- If skipped: the measurement (or the no-forcing-change observation)
  returned in a form the final review can re-check.
- Capabilities accused of loss (delay, recording, malformed) each have
  a named surviving home or an explicitly-kept raw helper.

## Stop / skip conditions

- Return `skipped` when the header condition is unmet — this is the
  expected outcome absent a forcing change, not a failure.
- Return `blocked` if unification turns out to require production-code
  or contract decisions outside test support.

## Standing rules (every task)

- Goal over plan: reduce build time on change, test run time, and
  resource use — especially HDD traffic. Improvise where current code
  proves a better shape; state the deviation for the reviewer.
- Validate against current code first; measure the affected graph/build
  before and after. If a premise is stale or unsupported, stop, make no
  commits for that task/part, and return the evidence.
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
  `--game-path` — fresh temp directory only, `git status` before/after.
- Run the gate appropriate to the touch and state exactly what was run.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); if done,
commits made per consumer and validation with graph measurements; if
skipped, the condition assessment (measurement or forcing-change
account); deviations; follow-up suggestions only (the final reviewer
and triage dispose — do not implement them here).
