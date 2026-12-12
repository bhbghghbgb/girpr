# T18 — Workspace volatile-content sweep: counts, dates, and stale measurements out of living docs

- Source: report G13 (lines 271-283), C1 (452-456), C4 (464-467), C5
  (468-470), S8 (634-641), W2/W3 synthesis (765-778). Items already owned by
  earlier tasks are verification-only here (named below).
- Size (revalidate): M, mostly mechanical. Checkpoint CP16.
- Depends on: T02, T07-T13 content tasks, T17 (headers/manifests clean) —
  sweep last among content tasks so it verifies the settled text.

## Goal

No living doc states a volatile fact where a durable reference exists:
no test/case/suite counts as contract facts, no undated "measured"/"clean
today" verdicts, no restated enumerations of workspace membership, no
current-version claims. Dated records remain only where they belong
(frozen archive, clearly marked examples).

## Suggested commits

1. Commit 1 — gircap leftovers: C1 measured live-API tables date-stamped
   with bundle/date provenance or deleted in favor of the schema record
   pointer (the mechanism already records per-bundle evidence); C4 undated
   verdicts (historical perf notes, "clippy is clean today", live-exercised
   claims, real-bundle outcomes) dated or deleted; C5 count sentences
   reworded to name the set/selector.
2. Commit 2 — girpr/workspace leftovers: nextest-config header enumeration
   replaced by the workspace-membership rule (name the selector, not the
   count); any remaining G13-class counts in living girpr docs.
3. Commit 3 — verification fixes only: girsync S8 leftovers and any other
   stragglers your sweep proves (each with its code/config site). Items T10
   (capture-case count), T12 (girsync numbers), T17 (crate-doc lore) already
   landed are grep-verified here, not re-edited without evidence.

## Implementation plan

- Method: targeted greps over living docs (count-shaped claims, "today",
  "currently" + version, measured-size numerals, test-count phrasing) plus
  reading hits in context. Classify each hit: living contract (fix),
  dated/frozen record (leave, confirm marking), enforced constant (leave —
  girsync DigestSet size class), necessary example (leave, confirm it is
  framed as an example). Your return lists hits by class with actions.
- Fix shape: name the constant/selector/file that enumerates the thing
  ("the capture cases", "every workspace crate", the manifest/constant
  name) instead of restating its current value. Where a number is a pinned
  invariant with a test behind it, naming the test/constant beside the
  value is acceptable.
- Historical measurements that carry rationale (e.g. config-comment
  justifications for build settings): dated-record framing in place is
  acceptable in *comments*; the same numbers must not migrate into Markdown
  contracts — guard that boundary while sweeping.
- Do not copy report snapshots (values/counts at report time) into living
  docs as replacements; every replacement reference resolves today.

## Out of scope / do not do

- Rewriting sections for style; this sweep fixes volatile statements only.
- Touching frozen archive records (T14) beyond confirming their marking.
- Removing citations' sanctioned line numbers (reference-project pins —
  T16's addresses are not volatile prose).
- Deleting a number whose removal loses a contract (convert to named
  constant/selector instead; if neither exists, report as follow-up).

## Validation

- Grep evidence in return: per-class hit counts (for the return only) and
  confirmation that living-doc hits are resolved; spot-lines quoted for
  each fixed site with its durable reference.
- Links unaffected; if any config/code comment changed, run its scoped
  gate (config-only changes state so explicitly).
- Docs-only otherwise: state gates run exactly.

## Stop / skip conditions

- Stop per hit where the durable owner cannot be identified — leave the
  text, list the hit with your evidence, and let the reviewer dispose.
  Never replace a number with an unverified reference.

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
in files); validation actually run with results; hit classification list
(fixed / left-as-record / left-as-enforced / left-as-example) with sites;
deviations and why; follow-up suggestions (suggestions only).
