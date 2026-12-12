# T09 — Experiment: merge girsync's four test roots into one

- Source: report F4 (lines 117-141); grouped-root negative finding
  (400-403). Read those first, then revalidate against the current
  manifest.
- Size (revalidate): M, experiment / own checkpoint (CP8).
- Depends on: T01. Sequenced after T03 preferred (fewer file-backend
  cases to re-link per cycle), but T03 skipped/reverted does not block
  revalidation — note the dependency state in your return.

## Goal

Determine by measurement whether merging girsync's four declared test
roots (planner, commands, apply, reporting) into one grouped root —
the pattern `tests/repair.rs` already uses for nine modules — actually
shortens a girsync-lib edit-and-test cycle on this host, and land it
only if the timing supports it; otherwise skip with the evidence.

## Suggested commits

1. Commit 1 (only if justified) — the manifest merge plus the root-file
   rewiring (one root pulling the former roots' case files as modules
   under the existing `common` shim pattern), with manifest comments
   updated to state the grouping rationale in durable terms.
2. Separate commit (only if needed) — any nextest override or doc that
   names the old binary names, retargeted in its own commit.

## Implementation plan

- Revalidate: inventory the current roots, what each pulls in, and every
  place that names those binaries (nextest overrides, docs, scripts).
  The merged root must not disturb pinned names elsewhere — girsync has
  no pinned roots of the gircap kind, but prove that yourself rather
  than trusting this sentence.
- Baseline first, in this session: time a girsync-lib edit rebuild
  (touch a lib file, rebuild the girsync test targets / run a scoped
  girsync suite) and record method + figures for your return. Then merge
  and re-time the identical cycle. One large root is one large rustc
  invocation: watch peak memory and per-invocation latency, not just
  total time — a merge that wins wall-clock but risks the host's memory
  ceiling on HDD-era hardware is not a win you may silently land.
- Compile-error blast radius is the accepted cost of grouping (the
  existing grouped roots already pay it); confirm the merged root
  follows the same `common`-shim pattern as `tests/repair.rs` rather
  than inventing a new one.
- Nextest parallelism is unaffected (it forks per test case) — if your
  timing mixes link savings with run-phase noise, separate the phases
  in the measurement and say how.

## Out of scope / do not do

- Merging gircap roots (T10) or touching the pinned gircap binaries.
- Splitting or regrouping girpr's already-grouped roots.
- Any case-content changes beyond the rewiring the merge strictly
  requires.

## Validation

- Girsync suites green as one binary; binary/test counts before/after
  accounted (returned, not committed as volatile doc content).
- Before/after edit-cycle timing with method stated; memory behavior
  observed and reported.
- Every nextest override still matches its intended cases (grep the
  override filters against the new binary name).

## Stop / skip conditions

- Return `skipped` if the timing does not support the merge, or the
  memory/latency cost outweighs it — with figures. A well-measured skip
  is a complete outcome.
- Return `blocked` if a pinned-name consumer cannot be retargeted
  without a decision outside this task.

## Standing rules (every task)

- Goal over plan: reduce build time on change, test run time, and
  resource use — especially HDD traffic. Improvise where current code
  proves a better shape; state the deviation for the reviewer.
- Validate against current code first; time the affected cycle before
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
  `--game-path` — fresh temp directory only, `git status` before/after.
- Run the gate appropriate to the touch and state exactly what was run.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made;
validation run with results; before/after timing method, figures, and
memory observations; old root names retargeted; deviations; follow-up
suggestions only.
