# T12 — girsync: README operator contract rewritten against current code

- Source: report S1 (lines 560-568), S5 (598-613), S6 (615-621), S7 README
  side (623-632), S8 README side (634-641); negatives (643-661) bound what
  must not churn.
- Size (revalidate): L / own checkpoint (CP10). Multiple commits per section.
- Depends on: T01 (layout). T13 depends on this task (README's share of
  copy-publish/retention must be settled before design-notes is trimmed).

## Goal

The girsync README becomes the accurate operator contract at its ratified
home: truthful source-layout/test-structure description, correct command
synopses with the shared-flags reality, copy-publish/retention stated once
at operator-contract length, a bench section describing the harness that
exists, and no volatile numbers in living text.

## Suggested commits

1. Commit 1 — layout/test/dep corrections (S5): add `cache-names` and
   `heartbeat` (root index already has them — the tool's own map is behind),
   remove the phantom cache `lock` module, fix recursive-copy-helper home,
   glob-vs-globset claim, cache direct-deps claim, and describe the four
   `[[test]]` roots instead of per-directory targets. Verify each against
   `git ls-files`/manifests yourself.
2. Commit 2 — synopses (S6): one shared-flags line + accepted-but-ignored-
   per-command table (`CommonArgs` flattening; update accepts `--why`/
   `--show-identical` and warns), including the `--hash-any-of`-stores-all
   consequence on update. Verify against `src/cli.rs`/update command code.
3. Commit 3 — copy-publish/retention at ~1/3 length (S7 README side):
   operator contract only; internal contradictions (oversimplified summary
   vs its own detail) resolved to code truth. Design-notes trim is T13 —
   leave pointers where the deep rationale now lives there.
4. Commit 4 — bench section (S1) rewritten against the criterion harness
   that exists (correct path `bench/benches/...`), volatile numbers removed
   (S8 README side: heartbeat count named via its constant, no suite counts).
   If an empty untracked bench dir exists in-tree, note it; deleting
   untracked dirs is not a tracked-docs commit — report, don't chase.

## Implementation plan

- Every corrected claim verifies against manifests/`git ls-files`/CLI code
  you read yourself; the report names both sides per item.
- Preserve the verified-accurate core untouched (GUARDRAILS): exit codes
  exact (add only "`--help` -> 0" if the synopsis rewrite touches that
  area), output event/field table, CLI defaults. A rewrite around them
  must not drift them — re-verify after your edits.
- Keep the README's existing refusal of test/case counts (model policy);
  S8 fixes are removals of numbers, never additions.
- Bench correction is docs-vs-harness truth: describe criterion as-is; do
  not resurrect the dead per-shape harness description or invent outputs.

## Out of scope / do not do

- DESIGN-NOTES/cache-json/code-comment dedup (T13).
- Changing sync behavior, flags, defaults, or bench harness code.
- Merging design notes into the README (explicitly rejected by report S4
  direction and GUARDRAILS).

## Validation

- S1/S5/S6 claims grep-clean against manifests/CLI; synopsis accepts match
  `CommonArgs` flattening (state sites checked).
- Verified-accurate tables (exits, events/fields, defaults) unchanged or
  re-verified identical after edits.
- No volatile numbers remain in rewritten sections (heartbeat/suite counts
  gone; constants named instead).
- Docs-only: state gates run explicitly (expect none beyond greps).

## Stop / skip conditions

- Stop a section if code contradicts both doc and report ambiguously —
  keep the safest accurate form, finish the rest, report the discrepancy.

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
deviations and why; follow-up suggestions (suggestions only).
