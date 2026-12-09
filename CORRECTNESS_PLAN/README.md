# Correctness plan — index and how to use this package

This directory is the implementation plan derived from the correctness
research report (`docs/07-correctness-research.md`). The report contains only
assumptions and findings; this package turns them into one task file per
chunk of work, plus the orchestration guide that sequences the work.

**Nothing in this package has been started yet.** Orchestration begins only
when the operator running the sessions says so.

## Layout

| File | Purpose |
|---|---|
| `README.md` | This index: structure, principles, task list, finding coverage. |
| `ORCHESTRATION.md` | How the orchestrator drives the work: state file discipline, session briefs, review checkpoints, follow-ups, sweeps, cleanup. |
| `STATE.md` | The committed checklist the orchestrator maintains. Single source of truth for what is done, pending review, skipped, or reverted. |
| `tasks/NN-*.md` | One implementation plan per task. A task may take several commits. |

## How the pieces fit

- The **report** (`docs/07-correctness-research.md`, lines 14–37 assumptions,
  41–46 severity scale) is the evidence base. Every task file points at the
  exact report lines for its findings. Report line numbers refer to the
  checkout the report was written against; code drifts, so line numbers in
  the report are *pointers to re-validate*, not ground truth.
- A **task file** contains only the implementation plan for that task: goal,
  validate-first step, planned changes and commit split, tests, and explicit
  decision points / out-of-scope items. It does not restate the whole finding.
- The **orchestrator** never recites the plan or report. When it spawns an
  implementing session it passes only that task's file reference and the
  relevant report excerpt, so the implementing session's context stays small
  and it validates everything against the current code itself.
- **Review checkpoints** are batches of related tasks. After each batch a
  separate review session examines the batch's commits, fixes what is wrong,
  reverts what cannot be fixed safely, and records non-blocking follow-ups.

## Principles (apply to every task)

1. **Validate before changing.** Each task's first step is to re-check the
   finding against current code and reproduce or probe it where practical.
   If a finding is already fixed or no longer applies, the implementing
   session stops, says so, and the task is marked skipped — it does not
   improvise a substitute fix.
2. **The goal outranks the plan.** The aim is improved correctness: fix the
   defect, patch the edge case, pin the behaviour with a test, sync the
   documentation — in general reduce unexpected behaviour. An implementing
   session may deviate from the sketched steps when validation shows a
   better route, and must explain the deviation in its summary.
3. **README "Machine contracts" is the contract authority** for flags, exit
   codes and `SUMMARY` keys (report assumption A5). Where code and README
   disagree, the task says which side to prefer or flags a decision point.
4. **Do not re-break the negatives.** Each report section ends with
   "Negative findings (checked correct — do not re-break)". Task files point
   at the relevant negative ranges; they are regression guardrails.
5. **Tests may pin buggy behaviour** (assumption A6). A test cited by a
   finding is evidence the behaviour is pinned, not that it is right.
   Changing pinned behaviour means updating or replacing that test, with the
   reason recorded in the commit message.
6. **No references to this package or the report in retained artifacts.**
   This whole directory and the report file are deleted when the work is
   done, so implementation commits, code comments, tests and surviving docs
   must not mention task numbers, finding IDs, or these file paths. Describe
   the defect itself, not its origin in the research.
7. **Test runner is `cargo nextest`** (assumption A4). Tasks name the
   affected crates/suites; the implementing session runs them and reports
   results. `cargo test` threaded behaviour is a secondary contract where a
   finding says so.

## Task list

Execution order. Checkpoint column groups tasks into review batches
(see `ORCHESTRATION.md` §5 for the sizing rule and split/combine latitude).

| Task | Title | Findings | Ckpt |
|---|---|---|---|
| [01](tasks/01-brotli-size-bound.md) | Bound the unauthenticated Brotli size header | N-01 | 1 |
| [02](tasks/02-buffered-response-byte-caps.md) | Byte caps on buffered JSON/manifest reads | N-02 | 1 |
| [03](tasks/03-sophon-manifest-validation.md) | Entry-count bound and content validation for sophon manifests | N-03, N-13 | 2 |
| [04](tasks/04-streamed-body-ceilings-timeouts.md) | Absolute chunk-size ceiling and streamed-body timeouts | N-11, N-04 | 2 |
| [05](tasks/05-retry-classification.md) | Hotfix mid-body retry and retry/retcode classification | N-05, N-12, N-14 | 3 |
| [06](tasks/06-manifest-fanout-retention.md) | Stop `FuturesOrdered` retention defeating the manifest budget | N-06 | 3 |
| [07](tasks/07-dispatcher-url.md) | Dispatcher URL construction and strict validation | N-07 | 4 |
| [08](tasks/08-seed-and-stamp-resolution.md) | `pinned_seed` and stamp resolution strictness | N-08, N-09 | 4 |
| [09](tasks/09-cdn-derivation-and-prefetch.md) | CDN URL derivation, descriptor hygiene, prefetch edges | N-10, N-15, N-16 | 5 |
| [10](tasks/10-sophon-fetch-small-print.md) | Sophon fetch small print (a)–(f) | N-20 | 5 |
| [11](tasks/11-fetch-leaf-hardening.md) | Fetch/retry/request-url leaf hardening | N-17, N-18, N-19, N-21 | 5 |
| [12](tasks/12-upward-copy-corruption.md) | Multi-piece upward in-file copies must not corrupt their source | R-01 | 6 |
| [13](tasks/13-temp-gap-fill.md) | Temp mode fills layout gaps and always reaches full length | R-02 | 6 |
| [14](tasks/14-salvage-overlap-rule.md) | Sound salvage rule for overlapping chunk layouts | R-03 | 7 |
| [15](tasks/15-declared-size-validation.md) | Declared-size and range validation leftovers | R-04, R-06, R-07 | 7 |
| [16](tasks/16-check-scan-digest-trust.md) | `--check-only --scan` must not trust stale digests blindly | R-05, T-11 | 7 |
| [17](tasks/17-writer-fallbacks-durability.md) | Writer fallbacks, special files, durability decision | R-08, R-09, R-10, R-11 | 8 |
| [18](tasks/18-contained-join-dangling-link.md) | Dangling-link escape in `contained_join` | P-01 | 8 |
| [19](tasks/19-stale-sweep-safety.md) | Stale sweep: case-folded exemption, keep-set, delete ceiling | P-02, P-09, P-10 | 9 |
| [20](tasks/20-persistent-case-determinism.md) | Persistent placement/relocation case determinism | P-03, P-14 | 9 |
| [21](tasks/21-post-scope-overwrite.md) | Post-phase scope checks and overwrite safety | P-04, P-05, P-07 | 10 |
| [22](tasks/22-purge-keep-set-balance.md) | Purge keep-set balance: hotfix assets vs over-kept orphans | P-06, P-11 | 10 |
| [23](tasks/23-path-ini-bom-leaves.md) | Path-shape, `config.ini` and BOM leaf leftovers | P-08, P-12, P-13, P-15, P-16, P-17 | 10 |
| [24](tasks/24-mode-flag-conflicts.md) | Contradictory mode flags are a usage error | C-01 | 11 |
| [25](tasks/25-path-endpoint-validation.md) | Empty `--game-path` and endpoint-override validation | C-02, C-03 | 11 |
| [26](tasks/26-cli-input-validation.md) | Glob, audio-token and resume-record validation | C-04, C-05, C-06 | 11 |
| [27](tasks/27-help-log-text-accuracy.md) | Help and log text agree with the code | C-09 | 12 |
| [28](tasks/28-exit-classification.md) | Exit-code classification edges | C-10, S-14 | 12 |
| [29](tasks/29-fast-resume-atomic-commit.md) | Fast-resume commit atomicity; remove test-only env seams | S-01, S-11 | 13 |
| [30](tasks/30-fast-resume-discard-lifecycle.md) | Fast-resume corrupt-row discard and sidecar lifecycle | S-02, S-03, S-08 | 13 |
| [31](tasks/31-stat-guard-hardening.md) | Stat-guard hardening within its documented residual | S-04 | 14 |
| [32](tasks/32-instance-lock-hardening.md) | Instance-lock split-brain and TOCTOU surfaces | S-05, S-06 | 14 |
| [33](tasks/33-async-join-payloads.md) | Async-join panic payloads and leaf hazards | S-07 | 14 |
| [34](tasks/34-counters-summary-truthfulness.md) | Counter, `SUMMARY` flag and store-outcome truthfulness | S-09, S-10, S-13 | 15 |
| [35](tasks/35-latent-leaf-apis.md) | Latent leaf APIs: panics, fallbacks, test-infra leaves | C-07, C-08, S-12, S-15, S-16 | 15 |
| [36](tasks/36-wall-clock-free-tests.md) | Remove wall-clock verdicts from girpr tests | T-01, T-02 (tests), T-05 | 16 |
| [37](tasks/37-runner-proof-env-isolation.md) | Env isolation that holds under both test runners | T-03, T-04 | 16 |
| [38](tasks/38-test-cache-growth-keys.md) | Shared test caches: reclamation and key completeness | T-06, T-12 | 16 |
| [39](tasks/39-sync-cache-wire-semantics.md) | Sync cache wire pin, migration, pinned-surprise semantics | T-07, T-08, T-09, T-15 | 16 |
| [40](tasks/40-capture-tools-leftovers.md) | Capture gzip bound, fetcher edges, uncovered tool surfaces | T-10, T-13, T-02 (tools), T-14 | 16 |
| [41](tasks/41-documentation-drift-sweep.md) | Documentation drift sweep and cross-cutting pattern re-grep | D-01…D-11 | 17 |

## Finding coverage

Every report finding is assigned exactly once (T-02 is split between tasks
36 and 40 by tree; T-11 rides with R-05 in task 16):

- **N-01…N-21** → tasks 01–11
- **R-01…R-11** → tasks 12–17
- **P-01…P-17** → tasks 18–23
- **C-01…C-10** → tasks 24–28, 35 (C-07, C-08)
- **S-01…S-16** → tasks 28–35 (S-14 in 28; the rest in 29–35)
- **T-01…T-15** → tasks 16 (T-11), 36–40
- **D-01…D-11** → task 41

Tasks flagged as containing a product decision are marked in their file
under "Decision points". The orchestrator does not decide those itself; it
records the implementing/reviewer recommendation in `STATE.md` follow-ups
for the operator pattern already used in the repo (fix, document, or drop).

## Lifecycle

This package and `docs/07-correctness-research.md` are temporary. When all
tasks are done, all follow-ups are treated or dropped, and the final review
passes, the orchestrator deletes both in a dedicated cleanup commit
(`ORCHESTRATION.md` §9). Until then, `STATE.md` is the only file in this
directory meant to change during orchestration.
