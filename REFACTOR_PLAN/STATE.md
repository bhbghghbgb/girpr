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
- Triage after checkpoint 15: cap open follow-ups at 12 total (6
  non-operator); trigger triage when open follow-ups exceed half the
  remaining numbered tasks. New follow-up suggestions must name a
  merge/drop candidate or absorbing task; only-if-touching conditionals
  are dropped at triage unless they carry behavioural-mimicry risk.
- Docs items absorbed into planned tasks (execute when dispatching
  those tasks; the FU rows are closed as merged): task 37 gets the
  capture-manifest proto wording (add walk/entry-count caps) and the
  util-ini manifest 'counter' archaeology deletion; task 38 gets the
  inplace.rs header sentence, the stale VerifiedFile prose, the
  sink.rs '(see the module doc)' nit, and the mod.rs opening-comment
  validate-first item (expected no-op); task 39 gets the REPAIR_FLOW
  sites (writer-node resolve_rel, mod.rs rg recipes/tags to
  plan.rs/execute.rs, session.rs refs to session submodules,
  write_downloaded_chunk refs to temp/sink.rs, and the research-doc
  mtime-fold duplication text) — sites in deleted
  sections die with the section, retained labels are repointed.
- Dropped absorption (phase evaluation): PersistentPlanTotals.status
  deletion expired without a host touch; record in cleanup message.
- Checkpoint 18 absorptions dropped at phase evaluation (expired
  conditionals, no host task remains): bag session::store,
  local_reuse_map signature grouping, owners/tree_rels/stale naming.
  Also dropped there, gate evidence stands: Args endpoint flatten,
  ModeFlags substruct, Summary typed setters.
- Task 38 also absorbs trimming open.rs's module docs (still describes
  records/bound/adoption as if in-file after the split into
  open/{registries,retain,meta}.rs), and normalizing the capture
  manifest's docs/00-spec.md pointer naming (checkpoint 30 review).
- Task 39 also absorbs shrinking capture lib.rs's SCHEMA_VERSION
  release-history essay to a pointer at the artifact-schema spec
  (retain finer granularity or move it; keep reject-unknown/
  bump-only-for-breaking contract lines).
- Follow-ups-phase docs session also absorbs sweeping the remaining
  manifests (app/test-support, app/dispatch, app/audio,
  crates/redb-batch, sync cache/cache-json, capture http/hash) for
  caching-clause restatements, keeping any clause that proves to be a
  sole statement; and present-tense fixes for the two session.rs
  future-tense clauses (SessionMode::Fresh doc, Session dropped_rows
  doc — stat guard already landed).
- Task 31 also absorbs correcting the stale file_sink doc clause in
  crates/log install.rs ("project-specific MakeWriter" live case; all
  three programs now pass plain File).
- Dropped absorption (phase evaluation): girsync plan() is NOT
  callerless (live integration-test callers); keep the function.
- Typed-error absorptions from checkpoint 26 (standing notes, no FU
  rows): task 34 also types manifest validate_arithmetic (seam:
  AssemblyError::InvalidManifestArithmetic.detail); task 35 also types
  verify/materialize::rebuild's own String errors and drops the
  to_string() boundary at its tile call; task 36 also types
  gircap-hash zstd_decompress_from String errors (seam:
  ChunkDecodeError::Decode detail). PatchOutcome reuse strings stay
  artifact data by design (dropped candidate).
- Typed-error absorptions from checkpoint 27 (standing notes, no FU
  rows): task 36 also absorbs carrying typed ApiError through
  manifest fetch_all/map_concurrently (needs the http signature
  generalization) and typing ApiError::Shape details at
  capture/verify/validate_entry_paths/pair_sides. dump.rs InvalidInput
  io errors dropped as candidate (io boundary is the contract).
  FU-18 operator decision must be taken at/before task 36 kickoff.
- Typed-error absorptions from checkpoint 28 (standing notes, no FU
  rows): task 36 also absorbs the http/hash-adjacent String sites in
  blobs (Sources::url, BlobProps::measure*, hash Measure into
  decode_error). Report.findings and Unreadable.reason stay String
  by design (dropped candidate); closure typing optional ride-along
  inside task 36 only if trivially in scope.
- Follow-ups-phase absorption (checkpoint 29 review, standing note):
  remaining ApiError::shape detail producers (hyp endpoint/types, biz
  branches, emit closeout/fixture, fetcher-internal sites) scoped
  narrowly to producers carrying structured values, fetcher-internal
  first; literal-only/serde-wrap sites gain little. No FU row.
- Opportunistic doc absorption: fast-resume lib doc still says an edit
  "leaves redb and postcard cached" (now via the redb-batch leaf);
  one-line touch-up at any future fast-resume doc pass, else drop.
- Follow-ups phase batches (after task 39, per guide §7; evaluated at
  phase step 1): Batch D is one docs session (FU-03 residual +
  remaining-manifests sweep + session.rs future-tense clauses +
  fast-resume lib-doc nit); Batch V is three sessions (V1 FU-10
  visibility incl. former FU-04, V2 FU-14 unused deps, V3 FU-17
  fits-i64 test) under one checkpoint review; Batch S is one session
  for fetcher-internal structured ApiError::Shape producers only
  (too_big + non-zero retcode), own checkpoint review. Then SW-F
  final sweep (FU-29 evidence gate), final review, cleanup.
  Operator-decision FUs (05/06/09/13/15/18) stay open across the
  phase for the final report; FU-18's timing is now post-task-36
  (task 36 kept all shim tests, deciding nothing). Batches D (FU-CP1),
  V (FU-CP2) and S (FU-CP3) implemented and review-accepted; next is
  SW-F, then final review, then cleanup.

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
| 21 | Named types for fetched manifests and endpoint pairs | F5 | done | Reviewed and accepted as-is; rename, ApiBases, bool-drop all verified |
| 22 | Canonical audio-code newtype | F5 | done | Reviewed and accepted as-is; boundaries preserved, dropped sub-case justified |
| 23 | Enums for the stringly status vocabularies | F5 | done | Reviewed and accepted as-is; StopFlag deviation confirmed sound |
| 24 | Extract the shared mtime-nanosecond fold | F9, F12 | done | Reviewed and accepted as-is; leaf choice and test superset confirmed |
| 25 | God-struct conversions and long parameter lists | F5 | done | Reviewed; all gate verdicts confirmed, one doc fix in review |
| 26 | Shared redb batched-write leaf for fast-resume and girsync-cache | F2 | done | Reviewed; equivalence verified row-by-row, three small fixes in review |
| 27 | Split capture test-support by concern | F7 | done | Reviewed and accepted as-is; public surface identical, bundle-key change safe |
| 28 | Split sync-cache open.rs registries from init | F7 | done | Reviewed and accepted as-is; visibility surface unchanged |
| 29 | Restructure capture emit/index.rs | F7 | done | Reviewed and accepted as-is; pure permutation verified, reorder-over-module justified |
| 30 | Delete the redundant AppendFile wrapper; hash Sink consistency | F7 | done | Reviewed and accepted as-is; equivalence verified against pre-change code |
| 31 | Shared log-initialization skeleton in the log leaf | F7 | done | Reviewed; specs verified per program, two small fixes in review |
| 32 | Reuse the chunk-layout cursor in capture Layout::of | F8, F12 | done | Reviewed and accepted as-is; partial-by-proof stands (materialize sorts by offset, assemble_side does not — verdict unchanged) |
| 33 | Typed errors for capture assemble | F10 | done | Reviewed and accepted as-is; every Display template audited byte-identical |
| 34 | Typed errors for capture manifest | F10 | done | Reviewed and accepted as-is; all 7 Display templates audited byte-identical |
| 35 | Typed errors for capture verify/blobs | F10 | done | Reviewed and accepted as-is; all 40 templates audited byte-identical |
| 36 | Typed errors for the http/async-join string returns and the app sibling | F10 | done | Reviewed and accepted as-is; placement deviations confirmed, FU-18 guard intact |
| 37 | Trim repeated rationale in manifests, lib.rs docs, nextest config | F11 | done | Reviewed; docs-only audit passes, two wording defects fixed in review |
| 38 | Trim repeated paragraphs and stale archaeology in hot files | F11 | done | Reviewed; functional identity verified, one pointer fix in review |
| 39 | Trim derived markdown to links plus diagram-only content | F11 | done | Reviewed and accepted as-is; all 45 rg recipes verified, DESIGN-NOTES non-trim confirmed |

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
| 15 | 21 | done | Accepted with no fix commits |
| 16 | 22 | done | Accepted with no fix commits; leaf commit additive-only |
| 17 | 23–24 | done | Accepted with no fix commits; no new follow-ups recorded (cap-aware) |
| 18 | 25 | done | Partial-by-gate outcome accepted; stopped sub-items recorded in standing notes |
| 19 | 26 | done | Extraction accepted after reviewer fixes; timing/bytes preserved |
| 20 | 27 | done | Accepted with no fix commits; SW-4 guard fix also verified in this review |
| 21 | 28 | done | Accepted with no fix commits; test counts reconcile 39 |
| 22 | 29 | done | Accepted with no fix commits; types-module extraction dropped at review (cap) |
| 23 | 30 | done | Accepted with no fix commits |
| 24 | 31 | done | Accepted after reviewer fixes; absorbed doc fix landed |
| 25 | 32 | done | Accepted with no fix commits; remainder dropped as proven non-equivalent |
| 26 | 33 | done | Accepted with no fix commits; follow-ups absorbed into 34–36 |
| 27 | 34 | done | Accepted with no fix commits; task-36 absorptions recorded in standing notes |
| 28 | 35 | done | Accepted with no fix commits; task-36 absorptions recorded in standing notes |
| 29 | 36 | done | Accepted with no fix commits; remaining shape producers absorbed to follow-ups phase |
| 30 | 37 | done | Accepted after reviewer wording fix; keep-list intact |
| 31 | 38 | done | Accepted after reviewer docs fix; absorbed items discharged |
| 32 | 39 + final sweep | done | Task 39 accepted; final sweep + final review occur in follow-ups phase |

## Warning sweeps

| # | Planned point | Status | Note |
|---|---|---|---|
| SW-1 | After checkpoint 4 | done | Zero build/clippy/doc warnings over the workspace (54 packages, fresh recompile); full nextest 2730 passed, 8 skipped; no commits |
| SW-2 | After checkpoint 8 | done | Zero build/clippy/doc warnings over the workspace (50 packages, fresh clean build); full nextest 2734 passed, 8 skipped; no commits |
| SW-3 | After checkpoint 14 | done | Zero build/clippy/doc warnings (50 packages); 6 private-items doc links fixed doc-only; full nextest 2734 passed, 8 skipped |
| SW-4 | After checkpoint 19 | done | Zero warnings all gates incl. private-items doc and per-crate all-features (51 packages); one test-only temp-guard leak fix committed and verified; full nextest 2748 passed |
| SW-5 | After checkpoint 25 | done | Zero warnings all gates incl. private-items doc (fresh recompile, 51 packages); full nextest 2743 passed, FU-29 no recurrence; no commits |
| SW-F | Final (checkpoint 32 / follow-ups phase) | done | Zero warnings all gates incl. private-items doc (51 packages, fresh recompile); manual-tests --locked passes; full nextest 2751 passed; FU-29 passed its evidence gate (no recurrence); no commits |

## Follow-ups

| ID | Source | Summary | State |
|---|---|---|---|
| FU-01 | 01 | Consolidate the duplicated wire-encoder test helpers (leaf/fetch/capture tests), not done inline because remaining caller tests still need them | dropped | Reviewer: copies are small and stable with no natural shared home; revisit only if a shared test-support leaf appears |
| FU-02 | 01 review | Move proto leaf walk tests to a tests/ integration target for consistency with the leaf's other test placement; low priority, optional | dropped | Triage: inline walk tests are the right home (private caps variant); moving forces widening the public surface, contradicting the visibility batch; blocked task 02 could relocate if ever accepted |
| FU-03 | 01 review | Authority-doc corrections (README/capture spec/docs-04, out of docs-trim scope): (1) README shared-leaf map crates/proto paragraph add pre-decode walk/entry-count caps; (2) capture spec girpr-proto entry add the walk and add a girpr-util-ini entry (leave util-path out, no direct capture dep); (3) README util-path row add resolve_rel; (4) README repair/mod.rs row drop finish_with_store/apply_run_flags credit (now execute.rs); (5) README session.rs row repoint to session/{gate,identity,observations,recorder}.rs + facade; (6) docs/04 streaming-writer parenthetical file/temp.rs to temp/sink.rs. Residual carrier after triage split (manifest parts absorbed by task 37, REPAIR_FLOW parts by task 39) | done | Implemented in Batch D (FU-CP1), reviewed and accepted as-is |
| FU-04 | 01 review | Narrow the caps-validation helper's public surface if it remains used only by leaf tests | dropped | Triage: merged into the FU-10 visibility batch (Batch V) |
| FU-05 | 02 | OPERATOR DECISION: accept narrowed prost swap (overflow-varint/out-of-range-key abort earlier, depth-counter groups preserved; implementer recommendation), accept broader swap via skip_field (mismatched/deep groups also stop earlier), or defer/reject and keep pinned hand walk? Decoded output unchanged either way; any swap requires updating overflow-continuation pins (broader option also mismatched/deep-group pins; narrowed keeps group pins); out-of-range-key behavior is unpinned and part of the decision; if accepted, add differential corpus check; typed-error tasks touching the capture caller must not pre-decide this | open |
| FU-06 | 03 | Unify the reserve+stop pair only under an explicit decision on divergent log level/fields/message and bail-vs-return control flow; behavior-adjacent, not a pure refactor; reviewer recommends leaving deferred (~5 lines); download-refusal pair (FU-12) is this same decision | open |
| FU-07 | 04 | Unify the repeated discard warn prefix/field in session prepare only if a log-format unification is ever decided independently (structured fields differ per branch); fold into any future log-format pass, low priority | dropped | Triage: conditional on a log-format pass no remaining task plans (task 31 is init-only); identical warns sit 30 lines apart in one file, visible to any future editor without a tracking row |
| FU-08 | 05 | Name resolve_rel in the README crate-member list and REPAIR_FLOW writer node, which still spell out the old idiom; merge into the later docs-trim sweep rather than standalone | dropped | Triage split: README part to FU-03 residual item (3); REPAIR_FLOW writer node to task 39 |
| FU-09 | 06 | OPERATOR/BEHAVIOR DECISION: should the persistent_exec path-refused arm arm fail-fast like the download-error arm, despite a comment claiming it already does? Not a pure refactor; reviewer recommends making it fail-fast (alternative: correct the comments), operator decides | open |
| FU-10 | 07 | Visibility batch: make validate_endpoint_base and endpoint_from_env_value private (fn) in config.rs (only endpoint_pair + in-module tests call them; endpoint_pair stays pub(crate)); also narrow ensure_chunk_manifest_entry_counts_with_caps to non-public (only leaf tests call it; inline walk tests stay) | done | Batch V (FU-CP2) reviewed and accepted as-is |
| FU-11 | 06 review | Revisit migrating the file/mod.rs test driver to the production recorder/fail-fast helpers only if those helpers, the FU-09 decision, or the file/mod.rs seam change for another reason; drop at the follow-ups-phase review if none of those has occurred | dropped | Phase evaluation: trigger not fired (helpers unchanged in shape, FU-09 still open, seam untouched by later splits except relocations); revisit only if FU-09 ever accepted |
| FU-12 | 08 | Consider a download-side guard unifying the download-reservation refusal pair (persistent vs chunk path), mirroring the write-charge guard | dropped | Merged into FU-06: same reserve+stop pair and same gated decision; WriteCharge shape is a template if ever taken |
| FU-13 | 09 | DECISION: move check_atomic_target into the publish helper? Narrowed delta: would newly refuse equal targets at exec sites only where the game_dir base prefix carries an alias component (differing targets already refused in write_atomic_with); separate behavior-change commit with tests if taken; reviewer leans implement, operator decides | open |
| FU-14 | 12 | Audit and possibly remove apparently unused girpr-retry dependencies in root and capture manifests (no code use found); verify with unused-dependency check first; own change with minimal lockfile updates, not folded into merges | done | Batch V (FU-CP2) reviewed; manual-tests lockfile refresh fixed in review |
| FU-15 | 13 | DECISION: should app/line-reader follow crates/util-ini to crates/ (now the only crates-to-app directory edge, graph unchanged) or stay girpr-only in app/? Reviewer recommends moving it (removes the only shared-to-product directory edge) | open |
| FU-16 | 13 | Docs smallprint: capture spec shared-leaf enumeration omits util-ini/util-path entries; stale 'counter crates' comment in the moved ini manifest | dropped | Triage split: ini-manifest comment to task 37; capture-spec part to FU-03 residual item (2) (util-ini only, no direct util-path dep) |
| FU-17 | 14 | Add the fits-in-i64 From<u64> conversion test (only coverage of that branch, no leaf counterpart) to the hyp-wire leaf; then drop the three retained capture-side IntOrStr copies (micro-assertions already discharged in review) | done | Batch V (FU-CP2) reviewed and accepted as-is; leaf-first order kept |
| FU-18 | 14 | Trim remaining gircap-http shim scenario tests: reviewer recommends dropping the trivial returning-value passthrough and window test (leaf stronger), retaining the two panicking wording tests; operator decision; task 36 completed keeping all scenario tests without pre-deciding, so the decision is now a standalone post-36 trim (delete window + returning-value tests, retain panicking wording tests) if accepted | open |
| FU-28 | 22 | AudioCode adoption at remaining string boundaries: capture --audio tokens (own alias/none/fold policy) and a checked fast-resume record accessor returning Vec<AudioCode>; merge into next capture CLI / fast-resume hygiene touch, else drop at next triage | dropped | Checkpoint 16 review: capture deliberately accepts any path-safe token (AudioCode would narrow vocabulary = behavior change); record accessor would duplicate validate_recorded_consistency policy; no planned host task |
| FU-29 | 31 | Flake tracking: gircap the_log_file_ends_with_the_summary_record failed once at baseline under parallel load (SUMMARY count 0); mechanism identified at checkpoint 24 review (WorkerGuard drop gives up after 1s if worker starved, process::exit kills it mid-drain; not reproduced in 20+72+60 probe runs). Recurrence trigger for dedicated investigation: a second failure, or one failure whose captured log shows truncated tail (summary count 0). Capture full log text + child stdout on recurrence; fix likely needs timeout configurability or joinable sink | dropped | Conditional drop at cleanup triggered: SW-F full-workspace gate passed with no recurrence (also clean in SW-5 and final review sentinel); mechanism + trigger recorded in cleanup commit message |
| FU-19 | 15 | Repoint the three REPAIR_FLOW rg commands to search mod.rs+plan.rs+execute.rs, fix prose/diagram file tags naming moved items as mod.rs, and correct the README module-table row crediting mod.rs with execute items | dropped | Triage split: REPAIR_FLOW parts to task 39; README row to FU-03 residual item (4) |
| FU-20 | 15 review | Doc hygiene: private-items rustdoc warnings discharged by SW-3; remaining item is the stale mod.rs opening comment now describing plan.rs's role | dropped | Triage: merged into task 38 validate-first (expected no-op close; current mod.rs header already tables the submodules correctly) |
| FU-21 | 16 | Repoint README module table and REPAIR_FLOW references from session.rs to the new session submodule files; fix stale VerifiedFile doc prose | dropped | Triage split: README to FU-03 residual item (5); REPAIR_FLOW to task 39; VerifiedFile prose to task 38 |
| FU-22 | 16 | Decide whether record_failure/is_unusable_record belong with the prepare core rather than identity.rs (report block placement vs concern) | dropped | Triage: placement is defensible (record-usability classification in identity.rs, reached via session re-export); moving churns for no reader harm |
| FU-23 | 16 | If core session tests are ever split, give the nine genuinely shared fixtures (write_stamped, meta, dispatch, owners, recorder, dummy_snapshot, observations, identity, verified) a dedicated cfg(test) module instead of pub(crate) helpers in the core tests | dropped | Triage: conditional-never (no remaining task splits core session tests); a future split would create the module locally |
| FU-24 | 17 | Repoint the three write_downloaded_chunk references in REPAIR_FLOW (rg recipe, prose, diagram) from temp.rs to temp/sink.rs; optionally bundle docs/04 streaming-writer parenthetical and write_downloaded_chunk '(see the module doc)' nit | dropped | Triage split: REPAIR_FLOW sites to task 39; docs/04 site to FU-03 residual item (6); sink.rs nit to task 38 |
| FU-25 | 18 | Add one header-doc sentence to inplace.rs noting the bounded download window lives in window and step 5's verify/redo tail in verify (matching temp.rs header style) | dropped | Triage: merged into task 38 hot-file header pass |
| FU-26 | 20 | Optional, low priority: further section extractions in run_units arms and fetch first wave, only if touching those functions for other reasons; into_ctx needs none | dropped | Triage: conditional-never (no remaining task touches those functions for other reasons; seams judged not clean) |
| FU-27 | 21 | Name the rel->md5 entry list in the persistent-plan crate beside BaseIndex, only when a later task next touches that seam (not standalone) | dropped | Triage: cosmetic, trigger likely never fires in remaining tasks; naming is local and self-evident if a session lands on the seam |
