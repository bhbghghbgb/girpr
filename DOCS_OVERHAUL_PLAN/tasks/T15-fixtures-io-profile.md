# T15 — One canonical fixtures copy with consumer index; io-profile pin de-numbered

- Source: report R4 (lines 726-735), R5 (737-742); R6 fixings (744-749)
  bound the freeze side.
- Size (revalidate): S/M. Checkpoint CP13.
- Depends on: T01 (layout), T14 (research archive location fixed — the
  pointer originates there).

## Goal

The duplicated persistent-inputs fixtures get one canonical copy where their
consumers read them, the research archive copy becomes a pointer, and a
verified consumer index exists. The io-profile test-script docs stay live
in place with their volatile pin claim de-numbered.

## Suggested commits

1. Commit 1 — canonicalization: verify the two copies byte-identical
   yourself; make the tests-side copy canonical (consumers read it),
   replace the archive-side copy with a pointer doc (or remove the copy
   per the archive layout T14 ratified — your call, recorded). Update the
   tests fixtures README authority statement to match reality.
2. Commit 2 — consumer index: list every verified consumer of the canonical
   copy (test/app sites you grep yourself) in the fixtures README; no
   consumer may be left pointing at the archive copy.
3. Commit 3 — io-profile README (R5): keep in place and accurate; remove
   the manually duplicated version-pin claim (name the manifest as owner);
   preserve the "neither tool is part of the gate" true negative verbatim
   in substance. Touch the `target/` authority wording only if it is
   actually ambiguous after your check — otherwise leave it.

## Implementation plan

- Proof before dedup: byte-identity check of the two trees (state method
  and result in return). If they have drifted since the report, stop the
  dedup half: document the drift precisely, keep both, report as follow-up.
- Consumer verification is by grep for the fixtures path/package in code
  and tests — the index lists what you find, with one line per consumer.
  The report's four named consumers are a starting checklist, not the index.
- Canonical-copy choice rationale: consumers are the authority (tests
  copy); the archive keeps provenance by pointing, and its frozen record
  notes the fixtures moved/were canonicalized (one line in the archive
  index suffices — no history essay).

## Out of scope / do not do

- Editing fixture *contents* (bytes are test evidence; identity is the
  point) or the tests that consume them (paths must not change).
- Moving io-profile (live tooling, keep in place) or adding it to any gate.
- Re-freezing research prose (T14 done; pointer text only here).

## Validation

- Byte-identity proof (or drift report) for the pre-dedup state; post-change,
  consumers resolve to the canonical copy (grep: no live code/test path
  references the archive copy).
- Fixtures-touching tests: run the scoped test targets that consume the
  fixtures per repo testing docs and state results — a path mistake here
  breaks suites, so this task runs its gate even though it is "docs-adjacent".
- io-profile README claims still match tracked files; pin claim gone.

## Stop / skip conditions

- Drift between copies, or a consumer found that reads the archive copy in
  a way you cannot retarget without code changes: stop the dedup, keep both
  copies, publish the consumer/drift evidence in your return.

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
- Run the repo gate appropriate to the touch and state exactly what was run.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made
(identifiers passed to the reviewer by the orchestrator — never record them
in files); validation actually run with results; identity proof, consumer
index contents, canonical-copy rationale; deviations and why; follow-up
suggestions (suggestions only).
