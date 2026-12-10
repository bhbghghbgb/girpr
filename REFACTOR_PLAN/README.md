# Refactor plan — index and how to use this package

This directory is the implementation plan derived from the refactor research
report (`docs/07-refactor-research.md`). The report contains findings only;
this package turns them into one task file per chunk of work, plus the
orchestration guide that sequences the work.

**Nothing in this package has been started yet.** Orchestration begins only
when the operator running the sessions says so.

## Layout

| File | Purpose |
|---|---|
| `README.md` | This index: structure, principles, task list, finding coverage. |
| `ORCHESTRATION.md` | How the orchestrator drives the work: state file discipline, session briefs, review checkpoints, follow-ups, sweeps, cleanup. |
| `STATE.md` | The committed checklist the orchestrator maintains. Single source of truth for what is done, pending review, skipped, reverted, or blocked. |
| `tasks/NN-*.md` | One implementation plan per task. A task may take several commits. |

## How the pieces fit

- The **report** is the evidence base. Every task file points at the exact
  report lines for its finding. Report line numbers refer to the checkout the
  report was written against; code drifts, so line numbers in the report are
  *pointers to re-validate*, not ground truth.
- A **task file** contains only the implementation plan for that task: goal,
  validate-first step, planned changes and commit split, validation, and
  explicit decision points / out-of-scope items. It does not restate the
  whole finding.
- The **orchestrator** never recites the plan or report. When it spawns an
  implementing session it passes only that task's file reference and the
  relevant report excerpt, so the implementing session's context stays small
  and it validates everything against the current code itself.
- **Review checkpoints** are batches of related tasks sized to the amount of
  work (see `ORCHESTRATION.md` §5). After each batch a separate review
  session examines the batch's commits, fixes what is wrong, reverts what
  cannot be fixed safely, and records non-blocking follow-ups.

## Principles (apply to every task)

1. **Validate before changing.** Each task's first step is to re-check the
   finding against current code. If a finding is already fixed, stale, or no
   longer applies, the implementing session stops, says so, and the task is
   marked skipped — it does not improvise a substitute change. The same stop
   applies when trouble arises that the task did not anticipate.
2. **The goal outranks the plan.** The aim is to refactor/restructure the
   code while **preserving observable behavior**, unless a task explicitly
   flags a behavior-adjacent change. An implementing session may deviate
   from the sketched steps — "improvise" — when validation shows a better
   route, and must explain the deviation in its summary. Byte contracts are
   normative (report assumption 1, report lines 45–52): stdout records and
   key order, exit codes, published artifact bytes, wire spellings, and
   stored row bytes are reproduced byte-for-byte unless the task says
   otherwise. Internal APIs and types may change freely.
3. **Do not churn the deliberate constraints.** HDD-tuned build profiles stay
   as they are (report assumption 2, lines 53–59); crate-splitting for cache
   locality is a design goal to weigh per crate (assumption 3, lines 60–66);
   no new libraries beyond what the report evaluates (assumption 5,
   lines 74–78, and F8).
4. **Moving tests moves their pins.** `.config/nextest.toml` filters pin
   fully-qualified test paths, and `docs/06-panic-audit.md` names sites by
   file+symbol (report assumption 4, lines 67–73). Any module move that
   touches a pinned test updates the filters and the audit doc in the same
   commit.
5. **Do not re-break the negatives.** The report's negative findings
   (lines 735–773) and the "keep" verdicts inside F6/F8/F12/F13 are
   guardrails. Task files point at the relevant ranges; areas the report
   calls already well-structured are not churned.
6. **No references to this package or the report in retained artifacts.**
   This whole directory and the report file are deleted when the work is
   done, so implementation commits, code comments, tests and surviving docs
   must not mention this plan, the report, task numbers, or finding IDs.
   Describe the change itself, not its origin in the research.
7. **Validate with the affected suites.** Tasks name the affected
   crates/suites; the implementing session runs them (test runner:
   `cargo nextest`) and reports results. A suite already failing before the
   change is reported as such, not silently absorbed.
8. **Standing game-path rule.** Never run the built girpr binary with the
   repo root (or `.`) as `--game-path`. Any probe or run must use a fresh
   temp directory as the game path, with git status checked before and
   after; if game artifacts unexpectedly appear at the repo root, stop the
   process writing them and record it in `STATE.md` instead of proceeding
   against the repo root. (Also recorded in `ORCHESTRATION.md` and
   `STATE.md`, without session, date, or machine specifics.)

## Task list

Execution order follows the report's suggested order (report lines 775–795),
adjusted so overlapping extractions land before the splits that would
otherwise redo them. Checkpoint column groups tasks into review batches
(see `ORCHESTRATION.md` §5 for the sizing rule and split/combine latitude).

| Task | Title | Findings | Ckpt |
|---|---|---|---|
| [01](tasks/01-protobuf-wire-walk-extraction.md) | Extract the protobuf wire walk into the proto leaf | F1 | 1 |
| [02](tasks/02-protobuf-prost-encoding-swap.md) | Swap the extracted wire walk to prost encoding primitives | F1 (optional) | 2 |
| [03](tasks/03-settle-download-reservation.md) | One settle-download-reservation helper | F4A | 3 |
| [04](tasks/04-session-prepare-discard-helpers.md) | Session-prepare discard/read helpers | F4F | 3 |
| [05](tasks/05-resolve-relative-join-helper.md) | Root-or-contained-join helper | F4E | 3 |
| [06](tasks/06-recorder-gate-and-fail-fast-helpers.md) | Recorder-gate and fail-fast-fold helpers | F4C, F4D | 4 |
| [07](tasks/07-endpoint-and-range-helpers.md) | Endpoint-pair and bounded-range helpers | F4G | 4 |
| [08](tasks/08-write-charge-guard.md) | Unify the write-charge pair behind one guard | F4B | 5 |
| [09](tasks/09-publish-skeleton-unification.md) | Unify the three-site publish skeleton | F4H | 6 |
| [10](tasks/10-sink-util-counter.md) | Sink util-counter into the report crate | F6 | 7 |
| [11](tasks/11-merge-exit-and-value-ranges.md) | Merge exit and value-ranges into the cli leaf | F6 | 7 |
| [12](tasks/12-merge-retry-driver.md) | Merge retry-driver into the retry leaf | F6 | 7 |
| [13](tasks/13-app-crates-directory-honesty.md) | Make the app/ vs crates/ directory convention honest | F6 | 8 |
| [14](tasks/14-test-duplication-deletions.md) | Delete duplicated test copies (hyp-wire, async-join smoke) | F12 | 8 |
| [15](tasks/15-repair-mod-split.md) | Split repair/mod.rs into plan and execute modules | F3 | 9 |
| [16](tasks/16-session-split.md) | Split repair/session.rs along its concern seams | F3 | 10 |
| [17](tasks/17-temp-file-split.md) | Split repair/file/temp.rs | F3 | 11 |
| [18](tasks/18-inplace-file-split.md) | Split repair/file/inplace.rs | F3 | 12 |
| [19](tasks/19-post-phase-split.md) | Split repair/phases/post.rs | F3 | 13 |
| [20](tasks/20-large-function-extractions.md) | Extract the large-function sections in jobs, cli, metadata | F3 | 14 |
| [21](tasks/21-named-manifest-and-endpoint-types.md) | Named types for fetched manifests and endpoint pairs | F5 | 15 |
| [22](tasks/22-audio-code-newtype.md) | Canonical audio-code newtype | F5 | 16 |
| [23](tasks/23-status-vocabulary-enums.md) | Enums for the stringly status vocabularies | F5 | 17 |
| [24](tasks/24-mtime-nanosecond-fold.md) | Extract the shared mtime-nanosecond fold | F9, F12 | 17 |
| [25](tasks/25-god-structs-and-long-parameters.md) | God-struct conversions and long parameter lists | F5 | 18 |
| [26](tasks/26-shared-redb-batch-leaf.md) | Shared redb batched-write leaf for fast-resume and girsync-cache | F2 | 19 |
| [27](tasks/27-capture-test-support-split.md) | Split capture test-support by concern | F7 | 20 |
| [28](tasks/28-sync-cache-open-split.md) | Split sync-cache open.rs registries from init | F7 | 21 |
| [29](tasks/29-capture-emit-index-restructure.md) | Restructure capture emit/index.rs | F7 | 22 |
| [30](tasks/30-capture-logging-and-hash-small-print.md) | Delete the redundant AppendFile wrapper; hash Sink consistency | F7 | 23 |
| [31](tasks/31-log-initialization-skeleton.md) | Shared log-initialization skeleton in the log leaf | F7 | 24 |
| [32](tasks/32-capture-layout-range-reuse.md) | Reuse the chunk-layout cursor in capture Layout::of | F8, F12 | 25 |
| [33](tasks/33-capture-typed-errors-assemble.md) | Typed errors for capture assemble | F10 | 26 |
| [34](tasks/34-capture-typed-errors-manifest.md) | Typed errors for capture manifest | F10 | 27 |
| [35](tasks/35-capture-typed-errors-verify.md) | Typed errors for capture verify/blobs | F10 | 28 |
| [36](tasks/36-typed-error-strings-http-and-app.md) | Typed errors for the http/async-join string returns and the app sibling | F10 | 29 |
| [37](tasks/37-docs-trim-manifests-libs-nextest.md) | Trim repeated rationale in manifests, lib.rs docs, nextest config | F11 | 30 |
| [38](tasks/38-docs-trim-hot-files.md) | Trim repeated paragraphs and stale archaeology in hot files | F11 | 31 |
| [39](tasks/39-docs-trim-derived-markdown.md) | Trim derived markdown to links plus diagram-only content | F11 | 32 |

## Finding coverage

Every report finding is assigned exactly once; sub-items split across tasks
are noted. Items the report verdicts as *keep / no action* have no task —
they are guardrails, listed so a later pass does not "fix" them.

- **F1** → tasks 01 (extraction), 02 (optional prost swap, decision-gated).
  The duplicated wire-walk tests collapse inside task 01 (also F12 bullet).
- **F2** → task 26.
- **F3** → tasks 15–20 (one task per file, plus large-function extraction).
  Task 20 takes only the `into_ctx` sections task 07 did not already extract.
- **F4** → A: 03 · B: 08 · C+D: 06 · E: 05 · F: 04 · G: 07 · H: 09.
- **F5** → tasks 21–23, 25. Lower-priority tuple naming rides along in
  tasks 21/25 where those sites are touched. Deliberate re-validations
  (report lines 360–366) are preserved by typing, never deleted.
- **F6** → sink/merges: tasks 10–12 · directory honesty: task 13 ·
  *keep list* (proto, chunk-cost, audio-language, chunk-identity, fs-names,
  time, fs-identity, request-url, path-shape, hyp-wire, filter, line-reader):
  no task, guardrail · standalone lockfiles: no action (report lines
  431–438) · `hyp-wire` `terminal_retcode` move: opportunistic only, no
  standalone task.
- **F7** → tasks 27–31. The "next tier" file list (report lines 458–463) is
  validated inside tasks 27–29; a split happens only where a seam is obvious,
  otherwise it becomes a follow-up.
- **F8** → mostly negative findings: no new dependency, keep verdicts are
  guardrails (report lines 491–520). The one partial item (`Layout::of`
  re-implementing the chunk-layout cursor) → task 32.
- **F9** → task 24 (the fold moves; per-caller edge policy and the
  opposite-expectation tests stay, also discharging F12's `mtime_ns_of`
  bullet).
- **F10** → tasks 33–36, subsystem by subsystem.
- **F11** → tasks 37–39, last, so comment edits do not conflict with code
  moves. The "keep, do not trim" list (report lines 629–632) is a guardrail
  inside each of those tasks.
- **F12** → hyp-wire `IntOrStr` copies and async-join smoke reduction:
  task 14 · varint tests: task 01 · chunk-range tests: task 32 ·
  `mtime_ns_of` tests: task 24 · per-plane report tests, per-binary log
  contract tests, digest vectors, fixture layering, folded subcases,
  trycmd help snapshot: keep verdicts, no task (report lines 676–707).
- **F13** → no action (report lines 709–731). Recorded so a later pass does
  not re-propose merging the loopback mocks.
- **Negative findings** (report lines 735–773) → no task; guardrails cited
  by the task files that touch those areas.

Tasks containing an explicit behavior-adjacent change or a decision point
are marked in their file under "Decision points". The orchestrator does not
decide those itself; it records the implementing/reviewer recommendation in
`STATE.md` follow-ups.

## Lifecycle

This package and `docs/07-refactor-research.md` are temporary. When all
tasks are done, all follow-ups are treated or dropped, and the final review
passes, the orchestrator deletes both in a dedicated cleanup commit
(`ORCHESTRATION.md` §9). Until then, `STATE.md` is the only file in this
directory meant to change during orchestration.
