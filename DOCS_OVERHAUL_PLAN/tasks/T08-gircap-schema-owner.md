# T08 — gircap: schema successor owns its contract (skipped rows, version authority, ids)

- Source: report A4 (lines 360-365), A12 (403-407), B9 (441-446), C2
  (457-460), E2 freeze aspect (506-509), E5 (517-519); negatives P1/P2
  (522-530) bound what must not churn.
- Size (revalidate): M. Checkpoint CP7.
- Depends on: T01 (layout). T09 depends on this task (schema must own the
  error-shape record before the spec/bridge copies can be pointer-ified).

## Goal

The bundle-schema successor is the single authority for: the skipped-row
shape, the `schema_version` ownership direction, the two `capture_id`
namespaces, numeric-default presentation (constants named alongside any
literal), and the frozen letter-suffixed section numbering. Everything the
schema test-pins today stays pinned and true.

## Suggested commits

1. Commit 1 — skipped-row correction (A4): rewrite the schema section to
   match code — skipped ids have no row; `result:"incomplete"` is the
   record; no `skipped` field exists. Verify against `selfcheck`/`closeout`
   code yourself.
2. Commit 2 — preamble authority rewrite (B9): code's `SCHEMA_VERSION` owns
   the value; the schema doc owns history/layout. Remove the doc's
   self-contradictory "one place stating the value" claim. Examples may
   keep literals only with the constant named alongside (C2).
3. Commit 3 — namespaces + example order: name both `capture_id` namespaces
   explicitly (E5: MANIFEST timestamp vs matrix/patchmap class ids), reorder
   the reuse-pool example to struct order (A12), add the E2 freeze note
   (letter-suffixed sections are frozen; add by letter/word, never renumber).

## Implementation plan

- The schema<->emit agreement is the schema's job and is test-pinned
  (GUARDRAILS P1): your rewrites must keep every pinned field/shape
  statement true. If a sentence cannot be made true without changing emit
  code, stop that sentence — docs describe code here.
- B9's resolution direction is fixed by the report and code (`lib.rs`
  states code-is-authority): the doc preamble changes to match, not the
  code comment. Verify the current constant value yourself; do not copy
  the report's snapshot value into living prose as a bare claim — name the
  constant.
- C2 scope is presentation only: literals in examples are acceptable when
  the owning constant is named next to them; bare literals that will rot
  silently are the finding.
- E5: check both emitters the report cites before writing the disambiguation;
  the two namespaces must be distinguishable in §§1-2, not in a footnote.

## Out of scope / do not do

- The error-shape dedup itself (B3 -> T09 pointer-ifies spec/bridge copies
  onto this doc's §5a-class record; you only ensure this doc's record is
  the accurate owner — including the volatile-field sentence, where code
  sides with the bridge doc: empty `HostId`).
- Changing the schema, emit code, or version value.
- Renumbering any section (E2: freeze).

## Validation

- A4/A12/B9/C2/E5 sites read true against code (state the code sites you
  checked); no bare default literals remain in schema examples without
  their constant named.
- Existing schema-related tests still pass untouched (you changed no code;
  if you touched doc comments, run the scoped gate and say so).
- Links/anchors into the schema from spec/code still resolve (renumbering
  ban makes this checkable).

## Stop / skip conditions

- Stop an item if code contradicts the report's claimed shape — record the
  actual shape from code if it is unambiguous, else leave the text and
  report the discrepancy as a follow-up suggestion.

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
item; deviations and why; follow-up suggestions (suggestions only).
