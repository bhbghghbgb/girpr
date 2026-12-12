# T15 — Replace the trycmd help snapshot with an in-process render comparison

- Source: report F14 (lines 363-387), trycmd half. Read it first, then
  revalidate against current code.
- Size (revalidate): M, low priority / checkpoint CP14.
- Depends on: T01 (gate invocation only). Independent of T16; sequence
  here is deliberate (small, self-contained removal first).

## Goal

The single trycmd snapshot pinning the rendered `--help` is replaced by
an in-process `render_help` comparison that reproduces trycmd's
normalizations exactly (program-name / argv[0] handling, exe-suffix and
newline normalization), dropping trycmd and its duplicate-version
dependency subtree from the test-only build graph — without weakening
what the snapshot pins for users.

## Suggested commits

1. Commit 1 — the in-process comparison in `tests/cli_contract.rs`
   (reusing the clap introspection already in that file where it fits)
   proving equivalence against the existing snapshot, trycmd still
   present at this point.
2. Commit 2 — removal: delete the `.trycmd` case file(s), the trycmd
   dev-dependency (and its workspace pin if now unused), and update the
   comments that describe the snapshot mechanism. Lockfile fallout rides
   this commit.
3. Further commits only if equivalence verification forces a correction;
   keep them separate and explainable.

## Implementation plan

- Revalidate what trycmd actually pins today: read the snapshot file
  and the consuming case, and inventory trycmd's normalizations by
  running/inspecting its output rather than assuming. The pin's value
  is reproducing the layout users see, including program-name
  normalization — an in-process render that skips argv[0] handling pins
  something subtly different and is a failed conversion, however green.
- Prove equivalence before removing anything: run the new comparison
  against the same expected text while trycmd still exists (commit 1's
  whole point), including at least one negative check (a deliberately
  perturbed expectation fails) so the comparison is known to bite.
- Check for other trycmd consumers before deleting the workspace pin:
  the report says exactly one snapshot file; verify by search, and if a
  second consumer exists, this task's scope changes — stop and return
  that evidence rather than breaking it.
- Measure the test-build graph before/after (dependency count via cargo
  metadata/tree, and a timed scoped test build) and return figures to
  the orchestrator; duplicate-version compile cost is paid on dep
  changes, not per run — the benefit claim is graph size and future
  dep-change cost, stated honestly, not a per-run speedup.

## Out of scope / do not do

- Unifying the two mock stacks (T16 owns that conditional question).
- Changing help text, flag surface, or exit-code contracts — this task
  changes the pinning mechanism only.
- Removing any other duplicate-version dep (wiremock/base64 etc. are
  T16's territory or follow-ups).

## Validation

- `cli_contract` (help case) green in-process; negative-check evidence
  returned; workspace gate (at least the girpr root package tests plus
  clippy per the ratified gate) green with trycmd gone.
- Dependency-graph account before/after returned (trycmd + its unique
  subtree absent from the resolved test graph).
- No retained doc/comment still describes a trycmd snapshot that no
  longer exists.

## Stop / skip conditions

- Return `skipped` if exact normalization equivalence cannot be
  reproduced in-process, or if a second trycmd consumer makes removal a
  larger migration than this task — with evidence.
- Low priority is a legitimate skip reason only with that evidence
  attached; "not worth it" asserted without measurement is not.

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
  `--game-path` — fresh temp directory only, `git status` before/after
  (the in-process comparison needs no binary probe; keep it that way).
- Run the gate appropriate to the touch and state exactly what was run.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made;
validation run with results and graph/build measurements; equivalence
and negative-check evidence; deviations; follow-up suggestions only.
