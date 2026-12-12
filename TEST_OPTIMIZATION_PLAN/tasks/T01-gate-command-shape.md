# T01 — Reshape the documented gate so it compiles the workspace fewer times

- Source: report F1 (lines 39-68); method (16-35). The orchestrator
  points the implementing session at this file plus those sections; read
  them first, then revalidate every claim against current code — the
  report is static evidence, not ground truth.
- Size (revalidate): S/M / own checkpoint (CP1). The gate shape ratified
  here is what every later sweep and timing uses; a coverage hole here
  silently invalidates later work.
- Depends on: none. Blocks T02's verification runs and the warnings
  sweeps' command choice (their logic does not depend on T01, only their
  invocation does).

## Goal

The documented gate (the "Build checks and workspace hygiene" section of
`docs/girpr/development.md`) no longer pays for a separate `cargo check`
pass that `cargo clippy` with identical flags subsumes, and no longer
compiles `--all-features` combinations the test build never links — while
keeping `--workspace --all-targets` coverage identical where it matters
and keeping exactly one all-features compile, scoped to shipped code
(libraries/bins), for feature combinations only reachable that way.

## Suggested commits

1. Commit 1 — gate commands and their prose in `docs/girpr/development.md`
   (one coherent commit; if a cargo alias or script actually carries the
   gate, it changes in this same commit — check first, do not assume the
   doc block is the only carrier).
2. Further commits only if verification forces a command correction;
   keep each correction separate so the reviewer can see what the first
   shape got wrong.

## Implementation plan

- Revalidate: confirm clippy performs the same type-checking pass as
  check under identical flags, and inventory which features
  `--all-features` reaches that the nextest build does not (per-manifest
  dev-dependency comments are the map; verify against the manifests
  themselves, by symbol/lookup).
- Decide the replacement command set deliberately and state the coverage
  argument in the living doc in durable form (why each remaining pass
  exists; no volatile counts or timings): the clippy pass keeps
  `--workspace --all-targets` identical to what it replaces; feature
  alignment with the test build is the default; the one all-features
  compile is scoped narrowly enough to cover shipped-code features
  without compiling test-only combinations. Verify the exact flags you
  land are accepted by the toolchain and mean what the prose claims.
- Time the gate (or its compile phases) before and after on this host in
  this session, same commands otherwise identical. Report the method and
  figures to the orchestrator — figures never enter committed files or
  retained docs.
- If any other doc, script, or comment restates the old three-command
  gate, update it in this task or record it as a follow-up suggestion;
  do not leave two gate shapes documented.

## Out of scope / do not do

- Changing profiles, linker, or feature definitions (see GUARDRAILS:
  cargo profiles are deliberate).
- Changing what nextest runs, test selection, or the standalone-package
  exclusion (T02 owns the target-dir half).
- Dropping coverage to win the timing: if no replacement keeps coverage
  identical, stop and return blocked with the coverage argument.

## Validation

- The landed commands run clean end-to-end (compile phases at minimum;
  the full gate if the change touches what it runs).
- Coverage argument checkable: every target/feature combination the old
  gate reached is either reached by a landed command or explicitly
  argued unreachable/duplicate in the doc.
- Before/after timing evidence returned (method + figures to the
  orchestrator, not committed).

## Stop / skip conditions

- Stop and return `blocked` (question for the user, via STATE persistent
  notes) if keeping coverage identical turns out to require a product
  decision the tree cannot answer. Flag-level details are yours to make
  and defend.
- Return `skipped` if revalidation shows the check pass is not in fact
  subsumed (e.g. flags differ somewhere you initially missed).

## Standing rules (every task)

- Goal over plan: reduce build time on change, test run time, and
  resource use — especially HDD traffic. Improvise where current code
  proves a better shape; state the deviation for the reviewer.
- Validate against current code first; time the affected gate before and
  after. If a premise is stale or unsupported, stop, make no commits for
  that task/part, and return the evidence.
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

State: done / skipped (+evidence) / blocked (+question); commits made
(identifiers are passed to the reviewer by the orchestrator — do not
record them in files); validation actually run with results, including
before/after timing method and figures; the landed gate shape and its
coverage argument; deviations and why; follow-up suggestions (suggestions
only — the reviewer disposes).
