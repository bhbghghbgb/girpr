# Refactor plan — state

Checklist maintained by the orchestrator (see `ORCHESTRATION.md`).
Statuses: `pending` · `pending review` · `done` · `reverted` · `skipped` ·
`blocked`. One-line outcome reasons only; no dates, session identifiers,
commit references, spawning-mechanism notes, or machine-local data
(ORCHESTRATION.md §8).

## Standing notes

- Never run the built girpr binary with the repo root (or `.`) as
  `--game-path` — any probe or run must use a fresh temp directory as the
  game path, with git status checked before and after; if game artifacts
  unexpectedly appear at the repo root, stop the process writing them and
  record it here instead of proceeding against the repo root.
- Observable behavior is preserved unless a task explicitly flags a
  behavior-adjacent change; byte contracts (stdout records and key order,
  exit codes, published artifact bytes, wire spellings, stored row bytes,
  commit timing) are normative. Decision points are recorded as follow-ups
  for the operator; the orchestrator does not decide them.
- No references to this plan package or the research report in retained
  code, comments, tests, docs, or commit messages (both are deleted at
  cleanup).
- Persistent context found during orchestration is recorded here (this
  section), never in conversation only.
- Unix-cfg pinned tests (FIFO cases, symlink-resolves pin) cannot execute
  on the Windows orchestration host; sessions must report them as
  verified-by-inspection only, never as passed. They remain covered by
  the routine unix/CI run.
- Later-task candidate noted at checkpoint 12 review: verify_and_retry
  (now in inplace/verify.rs) has a long parameter list suitable for the
  long-parameters task; no separate follow-up (avoid duplicate tracking).

## Tasks

| # | Task | Findings | Status | Note |
|---|---|---|---|---|
| 01 | Extract the protobuf wire walk into the proto leaf | F1 | done | Reviewed; two small doc defects fixed in review |
| 02 | Swap the extracted wire walk to prost encoding primitives | F1 (optional) | blocked | Contract tests reviewed and accepted; swap blocked on operator decision (FU-05) |
| 03 | One settle-download-reservation helper | F4A | done | Reviewed; settle doc bound restored in review; reserve-pair non-fold confirmed |
| 04 | Session-prepare discard/read helpers | F4F | done | Reviewed and accepted as-is; deviations confirmed |
| 05 | Root-or-contained-join helper | F4E | done | Reviewed and accepted as-is; placement confirmed |
| 06 | Recorder-gate and fail-fast-fold helpers | F4C, F4D | done | Reviewed and accepted as-is; interleave change and test-seam non-migration confirmed sound |
| 07 | Endpoint-pair and bounded-range helpers | F4G | done | Reviewed and accepted as-is; re-validation preserved |
| 08 | Unify the write-charge pair behind one guard | F4B | done | Reviewed; per-arm refund/refusal verified identical, one doc fix in review |
| 09 | Unify the three-site publish skeleton | F4H | done | Reviewed; parent-creation label defect fixed in review via caller closure |
| 10 | Sink util-counter into the report crate | F6 | done | Reviewed and accepted as-is; verbatim move verified |
| 11 | Merge exit and value-ranges into the cli leaf | F6 | done | Reviewed and accepted as-is; minimal lockfile correction ratified |
| 12 | Merge retry-driver into the retry leaf | F6 | done | Reviewed; consumer-superset deviation ratified, one docs fix in review |
| 13 | Make the app/ vs crates/ directory convention honest | F6 | done | Reviewed and accepted as-is; moves verified path-only |
| 14 | Delete duplicated test copies (hyp-wire, async-join smoke) | F12 | done | Reviewed; micro-gap assertions restored in hyp-wire leaf, deletions then strict-superset |
| 15 | Split repair/mod.rs into plan and execute modules | F3 | done | Reviewed; move-only verified, two broken doc links fixed in review |
| 16 | Split repair/session.rs along its concern seams | F3 | done | Reviewed; fixture placement defect fixed in review; move-only verified |
| 17 | Split repair/file/temp.rs | F3 | done | Reviewed and accepted as-is; fixtures genuinely shared, seam untouched |
| 18 | Split repair/file/inplace.rs | F3 | done | Reviewed and accepted as-is; pin no-edit claims verified by exact filters |
| 19 | Split repair/phases/post.rs | F3 | done | Reviewed and accepted as-is; third stale_sweep module justified |
| 20 | Extract the large-function sections in jobs, cli, metadata | F3 | done | Reviewed and accepted as-is; all adaptations confirmed behavior-preserving |
| 21 | Named types for fetched manifests and endpoint pairs | F5 | pending review | FetchedManifest + ApiBases done; audio bool dropped; persistent pair skipped as different shape |
| 22 | Canonical audio-code newtype | F5 | pending | |
| 23 | Enums for the stringly status vocabularies | F5 | pending | Keep the `stopped=` SUMMARY string at the emit boundary |
| 24 | Extract the shared mtime-nanosecond fold | F9, F12 | pending | Per-caller edge policy stays |
| 25 | God-struct conversions and long parameter lists | F5 | pending | Gated sub-decisions in task file |
| 26 | Shared redb batched-write leaf for fast-resume and girsync-cache | F2 | pending | Commit timing and row bytes are contracts |
| 27 | Split capture test-support by concern | F7 | pending | Test-only crate |
| 28 | Split sync-cache open.rs registries from init | F7 | pending | Move-only |
| 29 | Restructure capture emit/index.rs | F7 | pending | Move-only |
| 30 | Delete the redundant AppendFile wrapper; hash Sink consistency | F7 | pending | |
| 31 | Shared log-initialization skeleton in the log leaf | F7 | pending | Log bytes are contract |
| 32 | Reuse the chunk-layout cursor in capture Layout::of | F8, F12 | pending | Careful: A11 refusal bytes are published |
| 33 | Typed errors for capture assemble | F10 | pending | Display bytes pinned |
| 34 | Typed errors for capture manifest | F10 | pending | Display bytes pinned |
| 35 | Typed errors for capture verify/blobs | F10 | pending | Display bytes pinned |
| 36 | Typed errors for the http/async-join string returns and the app sibling | F10 | pending | |
| 37 | Trim repeated rationale in manifests, lib.rs docs, nextest config | F11 | pending | Docs only |
| 38 | Trim repeated paragraphs and stale archaeology in hot files | F11 | pending | Docs only |
| 39 | Trim derived markdown to links plus diagram-only content | F11 | pending | Docs only |

## Checkpoints

| # | Tasks | Status | Note |
|---|---|---|---|
| 1 | 01 | done | Extraction verified; reviewer doc fixes on top, no coverage lost |
| 2 | 02 | done | Contract tests accepted as-is; blocked swap outcome confirmed, no logic changed |
| 3 | 03–05 | done | All verified; one reviewer doc fix in 03, nothing reverted |
| 4 | 06–07 | done | Accepted as-is; no fix or revert commits |
| 5 | 08 | done | Behavior accepted; doc-only reviewer fix on top |
| 6 | 09 | done | Partial unify verified; one reviewer fix, excluded sites untouched |
| 7 | 10–12 | done | All verified verbatim; one reviewer docs fix; workspace 54→50 members |
| 8 | 13–14 | done | Moves accepted; one reviewer test-only fix in 14 |
| 9 | 15 | done | Move-only verified by line inventory; pins correct |
| 10 | 16 | done | Facade split verified; one reviewer test-fixture fix |
| 11 | 17 | done | Accepted with no fix commits; panic-audit site correct |
| 12 | 18 | done | Accepted with no fix commits; fixture counts reconcile |
| 13 | 19 | done | Accepted with no fix commits; fixtures recount correct |
| 14 | 20 | done | Accepted with no fix commits |
| 15 | 21 | pending | Cross-file named types |
| 16 | 22 | pending | API newtype |
| 17 | 23–24 | pending | Small API refactors |
| 18 | 25 | pending | Gated API pass |
| 19 | 26 | pending | Single large shared-leaf extraction |
| 20 | 27 | pending | Test-only split |
| 21 | 28 | pending | Move-only split |
| 22 | 29 | pending | Move-only restructure |
| 23 | 30 | pending | Small print |
| 24 | 31 | pending | API refactor across three programs |
| 25 | 32 | pending | Careful A11-contract reuse |
| 26 | 33 | pending | One typed-error subsystem |
| 27 | 34 | pending | One typed-error subsystem |
| 28 | 35 | pending | One typed-error subsystem |
| 29 | 36 | pending | String-error leftovers |
| 30 | 37 | pending | Docs trim |
| 31 | 38 | pending | Docs trim |
| 32 | 39 + final sweep | pending | Docs trim; final review after follow-ups phase |

## Warning sweeps

| # | Planned point | Status | Note |
|---|---|---|---|
| SW-1 | After checkpoint 4 | done | Zero build/clippy/doc warnings over the workspace (54 packages, fresh recompile); full nextest 2730 passed, 8 skipped; no commits |
| SW-2 | After checkpoint 8 | done | Zero build/clippy/doc warnings over the workspace (50 packages, fresh clean build); full nextest 2734 passed, 8 skipped; no commits |
| SW-3 | After checkpoint 14 | done | Zero build/clippy/doc warnings (50 packages); 6 private-items doc links fixed doc-only; full nextest 2734 passed, 8 skipped |
| SW-4 | After checkpoint 19 | pending | |
| SW-5 | After checkpoint 25 | pending | |
| SW-F | Final (checkpoint 32 / follow-ups phase) | pending | |

## Follow-ups

| ID | Source | Summary | State |
|---|---|---|---|
| FU-01 | 01 | Consolidate the duplicated wire-encoder test helpers (leaf/fetch/capture tests), not done inline because remaining caller tests still need them | dropped | Reviewer: copies are small and stable with no natural shared home; revisit only if a shared test-support leaf appears |
| FU-02 | 01 review | Move proto leaf walk tests to a tests/ integration target for consistency with the leaf's other test placement; low priority, optional | open |
| FU-03 | 01 review | Doc wording sweep: a few surfaces still describe the proto leaf as types-only (shared-leaf map, capture manifest entry, capture spec leaf row) | open |
| FU-04 | 01 review | Narrow the caps-validation helper's public surface if it remains used only by leaf tests | open |
| FU-05 | 02 | OPERATOR DECISION: accept narrowed prost swap (overflow-varint/out-of-range-key abort earlier, depth-counter groups preserved; implementer recommendation), accept broader swap via skip_field (mismatched/deep groups also stop earlier), or defer/reject and keep pinned hand walk? Decoded output unchanged either way; any swap requires updating overflow-continuation pins (broader option also mismatched/deep-group pins; narrowed keeps group pins); out-of-range-key behavior is unpinned and part of the decision; if accepted, add differential corpus check | open |
| FU-06 | 03 | Unify the reserve+stop pair only under an explicit decision on divergent log level/fields/message and bail-vs-return control flow; behavior-adjacent, not a pure refactor; reviewer recommends leaving deferred (~5 lines); download-refusal pair (FU-12) is this same decision | open |
| FU-07 | 04 | Unify the repeated discard warn prefix/field in session prepare only if a log-format unification is ever decided independently (structured fields differ per branch); fold into any future log-format pass, low priority | open |
| FU-08 | 05 | Name resolve_rel in the README crate-member list and REPAIR_FLOW writer node, which still spell out the old idiom; merge into the later docs-trim sweep rather than standalone | open |
| FU-09 | 06 | OPERATOR/BEHAVIOR DECISION: should the persistent_exec path-refused arm arm fail-fast like the download-error arm, despite a comment claiming it already does? Not a pure refactor; reviewer recommends making it fail-fast (alternative: correct the comments), operator decides | open |
| FU-10 | 07 | Make validate_endpoint_base and endpoint_from_env_value private (fn): only remaining callers are endpoint_pair and in-module tests in config.rs; endpoint_pair stays pub(crate) for cli.rs | open |
| FU-11 | 06 review | The file/mod.rs test driver still duplicates recorder/fail-fast folds; revisit migrating it to production helpers only if that seam is reworked for another reason, not as standalone churn | open |
| FU-12 | 08 | Consider a download-side guard unifying the download-reservation refusal pair (persistent vs chunk path), mirroring the write-charge guard | dropped | Merged into FU-06: same reserve+stop pair and same gated decision; WriteCharge shape is a template if ever taken |
| FU-13 | 09 | DECISION: move check_atomic_target into the publish helper? Narrowed delta: would newly refuse equal targets at exec sites only where the game_dir base prefix carries an alias component (differing targets already refused in write_atomic_with); separate behavior-change commit with tests if taken; reviewer leans implement, operator decides | open |
| FU-14 | 12 | Audit and possibly remove apparently unused girpr-retry dependencies in root and capture manifests (no code use found); verify with unused-dependency check first; own change with minimal lockfile updates, not folded into merges | open |
| FU-15 | 13 | DECISION: should app/line-reader follow crates/util-ini to crates/ (now the only crates-to-app directory edge, graph unchanged) or stay girpr-only in app/? Reviewer recommends moving it (removes the only shared-to-product directory edge) | open |
| FU-16 | 13 | Docs smallprint: capture spec shared-leaf enumeration omits util-ini/util-path entries; stale 'counter crates' comment in the moved ini manifest | open |
| FU-17 | 14 | Add the fits-in-i64 From<u64> conversion test (only coverage of that branch, no leaf counterpart) to the hyp-wire leaf; then drop the three retained capture-side IntOrStr copies (micro-assertions already discharged in review) | open |
| FU-18 | 14 | Trim remaining gircap-http shim scenario tests: reviewer recommends dropping the trivial returning-value passthrough and window test (leaf stronger), retaining the two panicking wording tests; operator decision | open |
| FU-19 | 15 | Repoint the three REPAIR_FLOW rg commands to search mod.rs+plan.rs+execute.rs, fix prose/diagram file tags naming moved items as mod.rs, and correct the README module-table row crediting mod.rs with execute items | open |
| FU-20 | 15 review | Doc hygiene: private-items rustdoc warnings discharged by SW-3; remaining item is the stale mod.rs opening comment now describing plan.rs's role | open |
| FU-21 | 16 | Repoint README module table and REPAIR_FLOW references from session.rs to the new session submodule files; fix stale VerifiedFile doc prose | open |
| FU-22 | 16 | Decide whether record_failure/is_unusable_record belong with the prepare core rather than identity.rs (report block placement vs concern) | open |
| FU-23 | 16 | If core session tests are ever split, give the nine genuinely shared fixtures (write_stamped, meta, dispatch, owners, recorder, dummy_snapshot, observations, identity, verified) a dedicated cfg(test) module instead of pub(crate) helpers in the core tests | open |
| FU-24 | 17 | Repoint the three write_downloaded_chunk references in REPAIR_FLOW (rg recipe, prose, diagram) from temp.rs to temp/sink.rs; optionally bundle docs/04 streaming-writer parenthetical and write_downloaded_chunk '(see the module doc)' nit | open |
| FU-25 | 18 | Add one header-doc sentence to inplace.rs noting the bounded download window lives in window and step 5's verify/redo tail in verify (matching temp.rs header style) | open |
| FU-26 | 20 | Optional, low priority: further section extractions in run_units arms and fetch first wave, only if touching those functions for other reasons; into_ctx needs none | open |
| FU-27 | 21 | Name the base_md5_entries rel->md5 entry list type for its BaseIndex consumer if a later task touches that seam | open |
