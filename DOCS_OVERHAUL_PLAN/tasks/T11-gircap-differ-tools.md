# T11 — gircap: bundle-differ docs made true; differ-tools manual completed

- Source: report A5 (lines 366-372), A6 (373-380), D1 (475-482), D2
  (483-486), C4 differ aspects (464-467); negatives P6 (540-542).
- Size (revalidate): M. Batch CP9 with T10.
- Depends on: T01 (layout). Independent of T07-T09 content; coordinate
  cross-references so the differ successor and tools README land coherently.

## Goal

The differ documentation describes exactly one true behavior set, and the
differ tools have a complete manual: armed-probe coverage honestly marked
broken/removed (not listed as coverage), the three-way cascade disagreement
between doc/Python/Rust reconciled to one stated behavior, and every tool's
flags/env/exits/preconditions documented.

## Suggested commits

1. Commit 1 — differ successor §§2-3 rewritten to one behavior (A6): what
   is compared byte-for-byte, what is derived, what the Rust gate excludes —
   matching code you verify in `bundle_differ.py` and `tests/bundle_diff.rs`.
   Real-bundle outcome claims in present tense: date them as records or
   delete (C4 differ aspects; full volatile sweep is T18).
2. Commit 2 — armed-probe honesty (A5): differ doc no longer presents
   `mockpatch.py` armed profiles as working coverage; states the armed path
   is broken/removed against the current mock until repointed. Docs-only —
   no probe redesign in this task.
3. Commit 3 — tools manual completion (D1/D2): document
   `case_coverage.py` invocation/`--section`/`--json`, `probe.ps1`
   `-Arm`/`-NoCache` and its exit codes, `search.py`
   `--repo/--since/--profile` plus its uncopied-precondition (document the
   copy step; a script fix to a script-relative path only as a contained
   companion commit if you judge it clearly correct — reviewer adjudicates),
   `bundle_differ.py` `--strict/--limit/--out-root`, and the
   `GIRCAP_PROBE_*` env vars — each verified against the tool source.
   Differ §10 links to this manual instead of restating.

## Implementation plan

- Verify A5/A6 against current tool/test code yourself: the mock's current
  home, the shim, the DERIVED set, the dead blank, the gate exclusion. The
  doc must end up describing the code that exists; where doc/Python/Rust
  disagree three ways, pick the behavior the *gate* enforces and state the
  others' status explicitly (incl. any dead code path you leave in place —
  deleting the dead blank line in the Python is allowed as a contained
  companion commit only if grep proves no emitter still produces that
  marker; otherwise document it as dead).
- Mutation/smoke claims are verified accurate (P6) — preserve them; do not
  churn accurate differ prose while rewriting §§2-3/§6.
- Exit codes for the tools come from the tool sources (probe.ps1 sites the
  report names); document them in the manual and link from the differ doc.

## Out of scope / do not do

- Redesigning or repointing the armed-probe mechanism (follow-up territory;
  docs mark it broken/removed).
- Changing differ semantics, cascades, or gate behavior to match old docs.
- Spec/plan/schema edits (T07-T09).

## Validation

- Every documented flag/env/exit/precondition greps to its tool source;
  every A5/A6 claim in the new text traces to a code site you checked
  (list them in return).
- If you made any companion code/script change, run the differ smoke scope
  the repo testing docs prescribe and state it; docs-only parts say so.
- Links between differ successor, tools manual, and gate tests resolve.

## Stop / skip conditions

- Stop the companion-code option on any item where containment is doubtful:
  document the true state instead and record the code-side cleanup as a
  follow-up suggestion (suggestions only — reviewer disposes).

## Standing rules (every task)

- Goal over plan: a complete docs overhaul of the workspace including all
  projects. Improvise where current code proves a better shape — state the
  deviation for the reviewer. Complete rewrite is allowed; no obligation to
  keep current structure or backwards compatibility.
- Separate user docs from dev/agent docs; user docs need not be dumbed down
  (tools projects are dev tools for the main projects).
- No volatile content in living docs where unnecessary (test counts, line
  numbers, before/after results, counts, dates) except where necessary such
  as a dated example (live API result). Name constants/symbols/selectors
  instead of restating values.
- Reference projects: always specific commit hash (line numbers where a
  focused scope is wanted) + GitHub link. Own code: symbol + targeted lookup.
- One owner per contract; restatements become pointers.
- Implementation must not reference this plan directory or the research
  report (no paths, task/finding ids in code, comments, docs, tests, or
  manifest comments) — both are deleted when orchestration ends. Keep commit
  messages free of plan references too.
- Validate against current code before changing anything; if a premise is
  stale, stop, make no commits for that task/part, and return the evidence.
- Never run the built girpr binary with the repo root (or `.`) as
  `--game-path` — fresh temp directory only, `git status` before/after; if
  game artifacts appear at the repo root, stop the writer and record it.
- Run the repo gate appropriate to the touch and state exactly what was run;
  a docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made
(identifiers passed to the reviewer by the orchestrator — never record them
in files); validation actually run with results; code sites verified per
claim; any companion code change with its containment argument; deviations
and why; follow-up suggestions (suggestions only).
