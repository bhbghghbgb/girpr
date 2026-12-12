# T17 — Crate `lib.rs` headers and Cargo.toml descriptions/comments sweep

- Source: report G10 (lines 247-254), C-C3 hash-doc aspects (461-463),
  C-E4 (513-516), C6 (471-472); convention negatives (65-71, 329-331).
- Size (revalidate): M/L — audit is wide (every crate header + manifest
  description), fixes should be narrow. Commits grouped by crate family so
  any group reverts alone. After this task the orchestrator runs a warnings
  sweep (STATE.md).
- Depends on: T02 (testing/lint docs' new home — E4 targets must point
  there, not at the old README sections), T07 (capture `lib.rs` map done —
  do not redo), T13 (girsync comment pointers done — coordinate, do not redo).

## Goal

Every crate's `//!` header and `Cargo.toml` description is accurate against
its code at the new layout: the known inverted header fixed, measured-size
lore in crate docs removed or labeled, and ambiguous cross-references
spelled out to their real targets. The convention itself (header +
description, no README for library crates) does not change.

## Suggested commits

1. Commit 1 — proven-false headers/descriptions (starting checklist: the
   core crate header describing the streaming mode as the product default;
   verify each site yourself before editing). One commit per crate family
   (`crates/`, `app/`, `tools/`) as needed.
2. Commit 2 — measured/volatile lore in crate docs (hash crate sizes and
   kin): delete, or convert to a clearly dated record only where the
   measurement is load-bearing rationale — prefer deletion + pointer to
   the owning record if one exists.
3. Commit 3 — manifest comment/description fixes: lint-pointer targets
   spelled to the actual testing/lint home after T02 (E4: unambiguous
   relative paths from each manifest), version-pin comments removed (C6
   class). Descriptions edited only where false or where they restate
   another crate's contract instead of their own scope.

## Implementation plan

- Audit method: read every `lib.rs` header you intend to touch against the
  crate's `Cargo.toml` description and a symbol-level skim of the crate.
  Sampled-and-true headers stay untouched (report negatives: headers are
  uniform and descriptions match scope in samples) — churn is not the goal.
  Your return lists headers edited vs verified-untouched by family.
- Fixes align wording with the canonical docs where a header currently
  paraphrases a contract inaccurately (G10 class: headline property
  inverted). Headers describe scope/invariants; contracts live in docs.
- E4: the four ambiguous "README lint section" pointers must resolve from
  each manifest's location to wherever testing/lint policy lives post-T02
  — compute the relative path per manifest, do not copy one path four times.
- After this task a warnings sweep runs; leave headers rustdoc-clean
  (intra-doc links valid) so the sweep is a verification, not a rescue.

## Out of scope / do not do

- Adding READMEs to library crates, or renaming/restructuring crates.
- Rewriting accurate headers/descriptions for style uniformity.
- Module-map completion already owned by T07/T13 (capture map, girsync
  pointers) — coordinate boundaries, never redo a sibling task's edits.
- Description-field expansion campaigns (scope statements only where false).

## Validation

- Edited headers/descriptions verified against code (state sites checked per
  family); grep shows no remaining inverted-default or bare measured-lore
  claims in headers you audited.
- Scoped gates for every touched crate (check/clippy/doc per repo testing
  docs) green, stated exactly; trycmd/help unaffected unless a description
  feeds help text (if so, run the cli-contract gate too).
- E4 pointers resolve from each manifest location (state the target doc).

## Stop / skip conditions

- Stop a crate's edits if its header's correctness turns on behavior you
  cannot verify cheaply — leave it, list it in your return as a follow-up
  suggestion with the specific doubt. Never guess a header true.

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
in files); validation actually run with results incl. per-crate gate
outcomes; edited-vs-verified-untouched header list by family; deviations
and why; follow-up suggestions (suggestions only).
