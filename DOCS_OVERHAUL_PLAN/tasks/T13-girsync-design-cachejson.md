# T13 — girsync: design-notes trim, cache-json corrections, code-comment pointers

- Source: report S2 (lines 570-578), S3 (580-588), S4 (590-596), S7
  design/code sides (623-632); negatives (643-661): cache-json otherwise
  accurate, design-notes scope discipline honored except S4.
- Size (revalidate): M. Checkpoint CP11. After this task the orchestrator
  runs a warnings sweep (STATE.md).
- Depends on: T01 (layout), T12 (README share settled first — this task
  trims the other copies to complement it, never to compete with it).

## Goal

Three girsync texts reach their final single-owner shapes: DESIGN-NOTES
keeps only non-derivable invariants (stale prohibitions removed), the
cache-json README loses its two false claims, and code comments
(`lib.rs`, `cli.rs`, `BackupPolicy` docs) point at the contracts instead of
restating publish/retention semantics a fifth time.

## Suggested commits

1. Commit 1 — cache-json README (S2/S3): one-sentence current-schema-only
   rule (root README's accurate wording, at its new address); `--force`
   paragraph rewritten to "upfront check only" truth per `convert.rs`.
   The matching docstring claim in `convert.rs` is a code comment — fix it
   in the same commit series if present (docs-side comment, no behavior
   change; see Out of scope for the behavior alternative).
2. Commit 2 — DESIGN-NOTES (S4+S7): delete/rewrite the stale `bitflags`
   prohibition (crate now uses it — verify), fix the `util::` namespace to
   the defining crate, trim duplicated publish/retention/verify/pre-drop/
   coverage material to the non-derivable invariants + pointers to the
   README contract (T12). Keep the file separate from the README.
3. Commit 3 — code-comment pointers (S7 code side): `src/lib.rs`,
   `src/cli.rs`, `config/common.rs` `BackupPolicy` docs reduced to pointers
   at the owning contract, preserving any comment-only rationale that exists
   nowhere else. If a comment carries a unique invariant, it moves to
   DESIGN-NOTES first, then becomes a pointer.

## Implementation plan

- S3 is docs-vs-code where docs lose (report is explicit; code change to
  thread `force` through publish is out of scope): rewrite both the README
  sentence and any identical docstring claim to the upfront-check truth you
  verify in `convert.rs` (upfront gate vs publish-time branch). Do not
  change publish behavior in this task.
- S4 verification: confirm the `bitflags` dependency/use and the true
  defining path of the misnamespaced helper before rewriting; the bullets
  die only on code evidence.
- S7 inventory is yours to rebuild: publish/retention statements across
  DESIGN-NOTES/README/`lib.rs`/`cli.rs`/`BackupPolicy` docs, plus the
  smaller two-read-verify/pre-drop/coverage/fold repeats. End state: README
  = operator contract (T12), DESIGN-NOTES = non-derivable invariants,
  comments = pointers. The test-pinned DigestSet size statement stays
  (enforced constant — GUARDRAILS exception).
- cache-json README otherwise accurate: line shapes, refusal list,
  publish/residue behavior stay byte-for-byte in substance.

## Out of scope / do not do

- Behavior changes anywhere (incl. S3 force threading, cache schema).
- Merging DESIGN-NOTES into README, or moving invariants into code comments.
- Churning verified-accurate cache-json/DESIGN-NOTES material beyond the
  listed corrections.

## Validation

- S2/S3/S4 claims grep-clean against code/manifests (state sites); no
  remaining "previous readable versions included" or mid-import-survival
  claim anywhere.
- Grep: publish/retention full statements live only in the README contract;
  DESIGN-NOTES contains invariants + pointers; touched comments are pointers.
- Comment/code touches: run the scoped gates for touched girsync crates
  (check/clippy) per repo testing docs and state results; docs-only parts
  say so.

## Stop / skip conditions

- Stop S3's docstring fix if the claim lives in a generated/raw string you
  cannot safely edit — fix the README, report the docstring site precisely.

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
in files); validation actually run with results; sites verified per claim;
invariants moved (if any) with destinations; deviations and why; follow-up
suggestions (suggestions only — notably, do not implement S3 behavior change).
