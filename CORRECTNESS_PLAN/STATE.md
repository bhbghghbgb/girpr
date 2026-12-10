# Correctness plan — state

Checklist maintained by the orchestrator (see `ORCHESTRATION.md`).
Statuses: `pending` · `pending review` · `done` · `reverted` · `skipped` ·
`blocked`. One-line outcome reasons only; no dates, session identifiers,
commit references, or machine-local data (ORCHESTRATION.md §8).

## Tasks

| # | Task | Findings | Status | Note |
|---|---|---|---|---|
| 01 | Bound the unauthenticated Brotli size header | N-01 | done | Reviewed and accepted as-is |
| 02 | Byte caps on buffered JSON/manifest reads | N-02 | done | Reviewed and accepted as-is |
| 03 | Entry-count bound and content validation for sophon manifests | N-03, N-13 | done | Fixed in review (wire-group count bypass repaired) |
| 04 | Absolute chunk-size ceiling and streamed-body timeouts | N-11, N-04 | done | Reviewed and accepted as-is |
| 05 | Hotfix mid-body retry and retry/retcode classification | N-05, N-12, N-14 | done | Reviewed and accepted as-is |
| 06 | Stop `FuturesOrdered` retention defeating the manifest budget | N-06 | done | Reviewed and accepted as-is |
| 07 | Dispatcher URL construction and strict validation | N-07 | done | Fixed in review (explicit default port / empty userinfo rejected) |
| 08 | `pinned_seed` and stamp resolution strictness | N-08, N-09 | done | Reviewed and accepted as-is |
| 09 | CDN URL derivation, descriptor hygiene, prefetch edges | N-10, N-15, N-16 | done | Reviewed and accepted as-is |
| 10 | Sophon fetch small print (a)–(f) | N-20 | done | Fixed in review (patch identity excluded unfetched diff prefix) |
| 11 | Fetch/retry/request-url leaf hardening | N-17, N-18, N-19, N-21 | done | Reviewed and accepted as-is |
| 12 | Multi-piece upward in-file copies must not corrupt their source | R-01 | done | Reviewed and accepted as-is |
| 13 | Temp mode fills layout gaps and always reaches full length | R-02 | done | Reviewed and accepted as-is |
| 14 | Sound salvage rule for overlapping chunk layouts | R-03 | done | Reviewed and accepted as-is |
| 15 | Declared-size and range validation leftovers | R-04, R-06, R-07 | done | Fixed in review (negative declared ranges get no scan verdict) |
| 16 | `--check-only --scan` must not trust stale digests blindly | R-05, T-11 | done | Decision point confirmed at review: reuse scan verdict only behind stat guard, else fresh hash |
| 17 | Writer fallbacks, special files, durability decision | R-08…R-11 | done | Fixed in review (non-regular skip/open holes); durability sub-item remains blocked-on-decision (FU-64) |
| 18 | Dangling-link escape in `contained_join` | P-01 | done | Accepted as-is (review added deeper-parent pin) |
| 19 | Stale sweep: case-folded exemption, keep-set, delete ceiling | P-02, P-09, P-10 | done | Reviewed and accepted as-is |
| 20 | Persistent placement/relocation case determinism | P-03, P-14 | done | Accepted as-is (code); stale symbol in flow chart fixed in review |
| 21 | Post-phase scope checks and overwrite safety | P-04, P-05, P-07 | done | Accepted as-is (code); flow chart scope node fixed in review |
| 22 | Purge keep-set balance: hotfix assets vs over-kept orphans | P-06, P-11 | done | Fixed in review (per-candidate warning); decision confirmed: plain purge keeps both placements of on-disk mirror rows |
| 23 | Path-shape, `config.ini` and BOM leaf leftovers | P-08, P-12, P-13, P-15, P-16, P-17 | done | Reviewed and accepted as-is (P-17 closed as documented) |
| 24 | Contradictory mode flags are a usage error | C-01 | done | Reviewed and accepted as-is |
| 25 | Empty `--game-path` and endpoint-override validation | C-02, C-03 | done | Fixed in review (query/fragment/port-0 endpoint bases refused) |
| 26 | Glob, audio-token and resume-record validation | C-04, C-05, C-06 | done | Reviewed and accepted as-is |
| 27 | Help and log text agree with the code | C-09 | done | Reviewed and accepted as-is |
| 28 | Exit-code classification edges | C-10, S-14 | done | Fixed in review (rustdoc private-link warning) |
| 29 | Fast-resume commit atomicity; remove test-only env seams | S-01, S-11 | done | Fixed in review (rolled row escaping sweep on failed re-stat removed) |
| 30 | Fast-resume corrupt-row discard and sidecar lifecycle | S-02, S-03, S-08 | done | Reviewed and accepted as-is |
| 31 | Stat-guard hardening within its documented residual | S-04 | done | Fixed in review (host-independent residual pin); CONFIG_REVISION no-bump decision confirmed |
| 32 | Instance-lock split-brain and TOCTOU surfaces | S-05, S-06 | done | Fixed in review (fresh lock file re-verified before body write) |
| 33 | Async-join panic payloads and leaf hazards | S-07 | done | Fixed in review (doc claim corrected) |
| 34 | Counter, `SUMMARY` flag and store-outcome truthfulness | S-09, S-10, S-13 | done | Fixed in review (stale comments corrected) |
| 35 | Latent leaf APIs: panics, fallbacks, test-infra leaves | C-07, C-08, S-12, S-15, S-16 | done | Fixed in review (TempDir probe errors, description corrections) |
| 36 | Remove wall-clock verdicts from girpr tests | T-01, T-02 (tests), T-05 | done | Reviewed and accepted as-is |
| 37 | Env isolation that holds under both test runners | T-03, T-04 | done | Fixed in review (stale resolution-site docs corrected) |
| 38 | Shared test caches: reclamation and key completeness | T-06, T-12 | done | Fixed in review (registry-side bundle key, mid-sweep vanish skip, lockless manifest reclaim) |
| 39 | Sync cache wire pin, migration, pinned-surprise semantics | T-07…T-09, T-15 | done | Fixed in review (zero depth-cap warning); decision points confirmed (meta dual-read no bump; previous-version migration) |
| 40 | Capture gzip bound, fetcher edges, uncovered tool surfaces | T-10, T-13, T-02 (tools), T-14 | done | Fixed in review (bounded publish-gate wait); stale sub-items confirmed |
| 41 | Documentation drift sweep and cross-cutting pattern re-grep | D-01…D-11 | done | Fixed in review (pkg_version keep qualification; SUMMARY key-order wording) |
| 42 | Bound unbounded local whole-file reads | — | done | Fixed in review (interrupted reads retried in capped reader) |
| 43 | Bound the wait for response headers | — | done | Accepted as-is; already-bounded sub-items confirmed |
| 44 | Linux build break fix and Unix-only test leg | — | done | Accepted as-is; Unix execution blocked-on-environment confirmed (compile-only where possible) |
| 45 | Ordered-tier copy read-failure fallback symmetry | — | done | Reviewed and accepted as-is |
| 46 | Refuse never-matching glob components | — | done | Fixed in review (dot-only classes judged as dot component; POSIX classes scanned whole) |
| 47 | Remove test env seams from the shipped sync binary | — | done | Reviewed and accepted as-is |
| 48 | Refund write-meter charges after a failed publish | — | done | Reviewed and accepted as-is (temp-keep arm pinned by construction confirmed) |
| 49 | Env-injection seam for checked-form construction | — | done | Reviewed and accepted as-is |
| 50 | Test-cache lock-file lifecycle design | — | done | Reviewed and accepted as-is |

## Checkpoints

| # | Tasks | Status | Note |
|---|---|---|---|
| 1 | 01–02 | done | Both tasks accepted as-is |
| 2 | 03–04 | done | Task 03 fixed in review; task 04 accepted as-is |
| 3 | 05–06 | done | Both tasks accepted as-is; warning sweep done after this checkpoint |
| 4 | 07–08 | done | Task 07 fixed in review; task 08 and sweep doc-link fixes accepted |
| 5 | 09–11 | done | Split into two reviews by area: task 10 fixed in part A review; tasks 09 and 11 accepted as-is |
| 6 | 12–13 | done | Both tasks accepted as-is |
| 7 | 14–16 | done | Task 15 fixed in review; tasks 14 and 16 accepted, task 16 decision confirmed; warning sweep done after this checkpoint (zero warnings) |
| 8 | 17–19 | done | Split into two reviews by area: task 17 fixed and task 18 accepted in part A; task 19 accepted in part B; durability remains FU-64 |
| 9 | 20–22 | done | Split into two reviews by area: tasks 20–21 accepted in part A; task 22 fixed in part B, decision confirmed |
| 10 | 23–25 | done | Split into two reviews by area: tasks 23–24 accepted in part A; task 25 fixed in part B; warning sweep done after this checkpoint (one doc-link fix) |
| 11 | 26–28 | done | Tasks 26–27 accepted as-is; task 28 fixed in review; sweep doc-link fix accepted |
| 12 | 29–30 | done | Fast-resume core; split into two reviews by area: task 29 fixed in part A, task 30 accepted in part B |
| 13 | 31–33 | done | Split into two reviews by area: task 31 fixed in part A (no-bump confirmed); tasks 32–33 fixed in part B |
| 14 | 34–35 | done | Split into two reviews by area: task 34 fixed in part A, task 35 fixed in part B; warning sweep done after this checkpoint (zero warnings) |
| 15 | 36–37 | done | Task 36 accepted as-is; task 37 fixed in review |
| 16 | 38–40 | done | Split into two reviews by area: task 38 fixed in part A, tasks 39–40 fixed in part B |
| 17 | 41 + final sweep | done | Task 41 fixed in review; follow-ups phase complete (implement-now batch, promoted tasks 42–50, final sweep, final review fixed tenth-byte divergence); cleanup next |
| 18 | 42–43 promoted follow-ups | done | Task 42 fixed in review; task 43 accepted, skips confirmed |
| 19 | 44–50 promoted follow-ups | done | Split into two reviews by area: tasks 44–47 in part A (46 fixed), tasks 48–50 accepted in part B |
| 20 | Implement-now follow-ups batch | done | Split into two reviews by area: FU-7 fixed in part A, rest accepted; FU-153 fixed in part B, rest accepted |

## Follow-ups

| ID | Source | Summary | State |
|---|---|---|---|
| FU-1 | 01 | Authenticate the magic header itself (extend pin coverage); larger design change, not done inline — ceiling bounds tampering meanwhile | dropped |
| FU-2 | 01 | Consider a bound on the raw compressed metadata blob at the fetch layer if metadata responses outgrow current shapes; not done inline | dropped |
| FU-3 | 02 | Repo-wide audit for remaining whole-body buffering outside the capped sites, incl. unbounded on-disk mirror read (src/repair/persistent.rs std::fs::read, also base-hash source and mirror read in check); cap or stream each site found. Promoted to task 42 per follow-up triage | done |
| FU-4 | 02 | Optional Content-Length early reject for capped bodies (bandwidth only, not memory); not done inline | dropped |
| FU-5 | 01–02 review | Complete the dispatcher transport cap sizing comment enumeration (dispatcher query envelope also traverses it); doc-only, not done inline | dropped |
| FU-6 | 01–02 review | Watch JSON wrapper cap headroom if the deprecated-files list grows toward it; clean fatal on breach, revisit per-route sizing only then | dropped |
| FU-7 | 03 | Apply entry-count bound to capture tool's chunk/patch protobuf decode; not done inline | done |
| FU-172 | FU-7 | Wire-walk now exists in both programs with different error types; extract to mechanics leaf only if a third consumer needs it | open |
| FU-173 | FU-7 | Fetch-level integration test (loopback zstd bomb through capture()) would pin network wiring end to end; ordering currently pinned at decode seam | open |
| FU-8 | 03 | Consider charging manifest entry counts (not only hint bytes) in fan-out budget; not done inline | dropped |
| FU-9 | 03 | Plan-layer defence in depth for hand-built plans (non-manifest entry points); belongs with declared-size validation work | dropped |
| FU-10 | 03 | Revisit exact-range-conflict refusal if overlapping-layout salvage changes the writer rule; not done inline | dropped |
| FU-11 | 04 | Bound the wait for response headers (and stamp collection, which shares the surface) with the same idle bound as streamed bodies; the product client sets only connect_timeout today, so send() can wait unbounded. Promoted to task 43 per follow-up triage | done |
| FU-12 | 04 | Revisit hotfix non-timeout stream failures staying fatal (mid-body drops); classification refinement left untouched | dropped |
| FU-13 | 04 | Consider plan-time over-ceiling chunk refusal as defence in depth; stream boundary now enforces | dropped |
| FU-14 | 04 | Consider scaling manifest total deadline from compressed-size hint if ever plumbed through; not done inline | dropped |
| FU-15 | 03–04 review | Validate file-level md5 hex shape at manifest phase; not done inline | dropped |
| FU-16 | 03–04 review | Consider refusing compressed_size 0 with positive uncompressed_size at manifest phase; not done inline | dropped |
| FU-17 | 03–04 review | Watch chunk-identity rule including compressed_size if shared chunks are ever recompressed differently per manifest | dropped |
| FU-18 | 05 | Preserve reqwest chains in dispatch fetcher send errors (needs error-type change in dispatch leaf); not done inline | dropped |
| FU-19 | 05 | Apply same send-error chain preservation to capture tool transport; not done inline | dropped |
| FU-20 | 05 | Deterministic unbuildable primary hotfix URL fails without alternate; alternate-on-builder-error is a product choice; not done inline | dropped |
| FU-21 | 05 | Historical research doc still describes old classifications; pointer/note for its owner; not done inline | dropped |
| FU-22 | 06 | Persistent path releases budget slot early (charge-only retention); revisit only if uniform resident bound wanted; not done inline | dropped |
| FU-23 | 06 | Errored siblings free slot immediately and can churn while head blocked; carry permit on error arm only if churn becomes concern | dropped |
| FU-24 | 06 | fetch_latest retains consumed manifests until plan built; bounding total needs streaming plan construction; out of scope | dropped |
| FU-25 | 06 | Historical research doc still describes old fan-out behaviour; recording resolution there is orchestrator-owned, not done inline | dropped |
| FU-26 | 05–06 review | Patch blocked-first test relies on wall-clock margins; could use gated reply if loopback mock gains one; not done inline | dropped |
| FU-27 | 05–06 review | Align budget module/permit docs with the two permit retention patterns; doc-only, not done inline | dropped |
| FU-28 | sweep after ckpt 3 | Consider warnings-denied rustdoc gate in CI; suggested by sweep, not done inline | dropped |
| FU-29 | sweep after ckpt 3 | Decide pedantic clippy policy; suggested by sweep, not done inline | dropped |
| FU-30 | 07 | Strict version-shape parsing at seed resolution so malformed server latest fails there; not done inline | dropped |
| FU-31 | 07 | If textual exactness wanted: reject explicit :443 in URL validator and/or enforce recorded parameter order; not done inline | dropped |
| FU-32 | 07 | Consider rejecting non-https/wrong-path templates inside URL builder itself for standalone users skipping validator; not done inline | dropped |
| FU-33 | 08 | Defence in depth: assert joined config URL still starts with metadata prefix at concatenation site; not done inline | dropped |
| FU-34 | 08 | Consider fixture from metadata summary to catch stale pinned-seed table earlier; not done inline | dropped |
| FU-35 | 07–08 review | Optional: tighten URL validator to byte-exact canonical comparison (inert spellings/reordering currently pass); only if byte-exact detection wanted | dropped |
| FU-36 | 07–08 review | Optional: tighten builder host label check (leading -/_) only if host input becomes operator-supplied | dropped |
| FU-37 | 09 | Verify envelope sign if a server verification key and signed-bytes definition become available in-tree; not done inline | dropped |
| FU-38 | 09 | Mirror placement's stricter exe-stem rules at metadata load for earlier failure; not done inline | dropped |
| FU-39 | 09 | Pin hash length if upstream ever fixes one; currently length-flexible by design | dropped |
| FU-40 | 09 | Bound stamp-collection wait too if fetcher ever gains deadline/cancellation surface; not done inline (merged into FU-11) | dropped |
| FU-41 | 10 | Decide re-add policy if a build advertises two blobs for one audio field (upstream takes first match only); not done inline | dropped |
| FU-42 | 10 | production_bases could take Host type directly instead of host-key string; API churn, not done inline | dropped |
| FU-43 | 10 | validate_blob_id still admits control/space chars that URL layer encodes; stricter shape could be considered | dropped |
| FU-44 | 10 | Historical research doc still describes pre-fix behaviour in this area; left for checkpoint process | dropped |
| FU-45 | 11 | Schedule::exponential base_delay above cap can exceed cap on first jittered delay; normalising base to cap possible | dropped |
| FU-46 | 11 | Fetch adapter Exhausted wording overstates attempts with ended schedule (unreachable today); not done inline | dropped |
| FU-47 | 11 | push_pair on URL ending in bare ? or & still yields ?&k=v; left outside sketched scope | dropped |
| FU-48 | 09–10 review | Consider extending byte-exact URL validation to protobuf CDN bases (empty path segments, exotic spellings); impact bounded to failed fetch | dropped |
| FU-49 | 09–10 review | Manifest identity uses raw prefix strings; trailing-slash variants fetch twice (wasted work only); could normalize via resolved base URL | dropped |
| FU-50 | 11 review | Pin/document clean-base precondition for build_query_url (no query/fragment in base) or handle such bases deliberately; unreachable in-tree | dropped |
| FU-51 | 12 | Pin charge-failure landing shape for backward copy walk if that behaviour should be contractual; not done inline | dropped |
| FU-52 | 12 | Explicit guard + test for empty-piece-buffer edge in copy_within_bounded instead of emergent short-copy bail; not done inline | dropped |
| FU-53 | 12 | Table test for backward copy path with short-write handle to pin write_all draining specifically; not done inline | done |
| FU-174 | FU-53 | Charge-refusal pin on backward branch (refused charge stops before that piece lands, mirroring forward-path test) | open |
| FU-175 | FU-53 | Short-writing-handle pin for zero_bounded contiguous write_all run | open |
| FU-54 | 13 | Promotion DigestUnavailable keeps temp (no verdict reached), unlike sketch any-final-gate-failure wording; confirm retention intended at review | dropped |
| FU-55 | 12–13 review | Strengthen machinery temp-hole test with uncovered tail or pre-seeded stale temp hole so it fails without the fill (currently passes on sparse zeros) | dropped |
| FU-56 | 14 | Consider pure earlier-write-union salvage rule (dropping directional shorthand); deliberate behaviour change, not done inline | dropped |
| FU-57 | 14 | Historical research doc still describes old salvage rule; left for checkpoint process | dropped |
| FU-58 | 15 | Decide whether scan_ranges should turn negative dest offset/len into unsatisfiable range instead of clamping to 0; not done inline | dropped |
| FU-59 | 15 | Consider dry-run running validate_chunk_ranges read-only so hand-built negative shapes fail identically; not done inline | dropped |
| FU-60 | 15 | Historical research doc still describes pre-fix state; annotate or leave as snapshot per convention | dropped |
| FU-61 | 16 | Stat-guard hardening (task 31) should cross-reference the shared verdict_is_reusable predicate now also used by check-only | dropped |
| FU-62 | 16 | Historical research doc finding text for this area; resolved marker convention is checkpoint-owned | dropped |
| FU-63 | sweep after ckpt 7 | Host-dependent test skips (symlink privilege) mean some tests do not run on every host; noted by sweep, no action taken | dropped |
| FU-64 | 17 | Durability decision: (a) sync_all before promotion (+ parent-dir sync where supported, needs failure policy, fsync cost per file), (b) keep flush+rename and document process-atomic-only in README/REPAIR_FLOW, (c) hybrid temp-only sync + documented in-place residual. Implementing recommendation: (b) — matches resume-by-verification contract and atomic helper precedent; if a promise is wanted prefer (a) for both paths over (c) | open |
| FU-65 | 17 | Run the three Unix FIFO tests on a Unix host/CI leg (not compiled or run on this host) (merged into FU-68) | dropped |
| FU-66 | 17 | Decide whether stat-to-open swap race warrants O_NONBLOCK open on Unix (needs libc/custom-flags dependency decision) | dropped |
| FU-67 | 17 | Optionally surface unhandled_fold_outcomes operator-visibly if it ever fires; currently test-seam diagnostics only | dropped |
| FU-68 | 18 | Run Unix-only/privileged-host tests on a suitable host (FIFO, dangling-symlink, lock symlink-refusal cases) after fixing the Linux build break in app/util-path/src/atomic.rs (tracing unresolved on Unix). Promoted to task 44 per follow-ups triage | done |
| FU-69 | 18 | Consider dangling-link check in atomic-write guard as defence in depth for direct callers bypassing contained join; not done inline | dropped |
| FU-70 | 18 | Ancestor-above-base swaps for canonical roots remain documented residual; handle-based open redesign would close join-to-write gap | dropped |
| FU-71 | 18 | Cache re-check adds per-component stats on hits; timing sanity check only if join throughput becomes measurable | dropped |
| FU-76 | 17–18 review | Ordered-tier copy_within read failures still abort attempt (retry) unlike staged fallback; consider symmetry later | done |
| FU-77 | 17–18 review | promote_tmp opens temp path without stat-first check; uniformity only if temp path ever externally replaced | dropped |
| FU-78 | 20 | Apply first-wins folded dedup to plan mirrors if case-colliding mirror descriptors are a concern; not done inline | dropped |
| FU-79 | 20 | Byte-exact relocation of non-UTF-8 AV files not implemented (now safely left in place); revisit only if stranded cleanup wanted (merged into FU-92) | dropped |
| FU-80 | 20 | Other lossy-rel walk sites (purge/audio keys) left untouched per scope; separate acknowledged concern (merged into FU-92) | dropped |
| FU-81 | 21 | Check-only verify_persistent shares refresh helper without scope re-check; aligning check with publish is a contract call | dropped |
| FU-82 | 21 | Audio compare-then-publish has inherent TOCTOU window between comparison and rename/persist | dropped |
| FU-83 | 21 | Dry run lists would-move for differing existing destination though real run would refuse; alignment optional | dropped |
| FU-84 | 21 | Audio move now hashes both files when destination exists; cost only in existing-destination case | dropped |
| FU-85 | 22 | Bound on-disk mirror read with size cap if mirror growth ever makes unbounded local read a concern (merged into FU-3) | dropped |
| FU-86 | 22 | Extend mirror coverage to stale sweep on non-purge runs if server stale list naming mirror-listed hotfix path becomes real | dropped |
| FU-87 | 22 | Scope marker basename keeps to Persistent dir if classifier ever gains exe-stem knowledge | dropped |
| FU-88 | 22 | Run ignored artifact-bridge captures once on mirror-bearing bundle to confirm capture contracts unchanged | dropped |
| FU-89 | 20–21 review | Non-UTF-8 AV warning fires before scope/protection checks, can warn about file left anyway; move warning after checks | dropped |
| FU-90 | 22 review | docs/02 still describes old broad audio/pkg patterns; fold into documentation sweep task | dropped |
| FU-91 | 23 | Audit other clear_readonly callers for UX on new IsLink outcome (publisher/persistent-delete ignore silently) | dropped |
| FU-92 | 23 | Lossy path-key residual umbrella: byte-exact path-key type only if non-UTF-8 install trees become a real concern (pinning test already designed to fail loudly); includes byte-exact AV relocation for non-UTF-8 names (currently safely left in place) and the other lossy-rel walk sites in purge/audio keys | dropped |
| FU-93 | 24 | Broader resume-record cross-field validation (recorded explicitness bits vs values); remaining territory beyond mode conflicts | dropped |
| FU-94 | 24 | Consider pipeline-level mode guard for direct RunCtx library callers if library contract wants invariant there | dropped |
| FU-99 | 23-24 review | Pin combined BOM-plus-comment-suffixed [General] header case in config.ini tests permanently (probed passing in review) | done |
| FU-176 | FU-99 | Extend writer pin to #-suffixed BOM'd [General] header for symmetry with reader test (writer covers ";" only) | open |
| FU-95 | 24 | Historical research doc still describes old no-conflict behaviour; annotate as superseded rather than rewrite | dropped |
| FU-96 | 25 | Reject query/fragment in endpoint base; absolute+host rule currently admits them producing nonsense joins | dropped |
| FU-100 | 25 review | Decide deliberately on userinfo-bearing endpoint bases (credentials in flag/env risk exposure via process lists/logs): reject or document as supported. Triage recommendation: reject | open |
| FU-101 | 26 | Consider refusing .. components and brace-alternate spellings that can never match in shared glob compiler; incl. fixing glob normalization doc overclaim about character classes | done |
| FU-112 | 29 | Generation/epoch marker in future schema revision only if repairing already-split records becomes a requirement; migration design out of scope | dropped |
| FU-113 | 29 | tools/sync cache still carries analogous test env seams in shipped binary; same treatment under its own task | done |
| FU-114 | 29 | Chunk-manifest misalignment leaves fresh identities empty and sweep conservatively drops chunk rows; skipping identity rewrite on misalignment could be considered | dropped |
| FU-115 | 30 | StateWrite write paths still collapse storage errors to Corrupt; harmless today (store maps to write class), align if future caller classifies write errors | dropped |
| FU-116 | 30 | Reused-session DB swapped between prepare and store relies on sweep + locks; store-time meta identity recheck could harden residual race | dropped |
| FU-117 | 30 | sidecar_is_free now unused by facade (kept as tested leaf probe); remove or keep deliberately as leaf surface | dropped |
| FU-118 | 30 | Held discards degrade to unlocked deletes on filesystems without file locking; documented accepted limitation | dropped |
| FU-120 | 30 review | Absent-sidecar shared open proceeds unlocked; consider re-probing/upgrading lock after open if concurrent readers on hand-placed records become a concern | dropped |
| FU-121 | 30 review | validate() plus prepare decode all rows twice per run; thread validated snapshots through only if record sizes make this measurable | dropped |
| FU-122 | 31 | Decision: bump CONFIG_REVISION to purge legacy rows recorded for changed-between-gate-and-store bytes? Options: (A) bump (discard all records under fast-resume, error under resume; one full re-verification per user), (B) no bump (implemented; legacy 0/MAX/non-regular rows never trusted, remaining exposure is between-gate-and-store class + preserved-stamp residual), (C) bump STATE_VERSION (misuses layout gate, not recommended). Implementing recommendation: (B) now, (A) explicit reviewer/product decision | dropped |
| FU-123 | 31 | Record followed-file identity across sessions (STATE_VERSION layout change, discard-on-open migration) to close preserved-stamp replacement residual cross-session; revisit true change-time signal if sound portable source appears; prefer handle-coherent stat+identity reads on Windows if pursued | dropped |
| FU-124 | 31 | Junction-directory fixture variant of followed-target test so symlink path executes on Windows hosts without file-symlink privilege | dropped |
| FU-130 | 31 review | Store outcome wording: recorder-loop stale removals not counted in updated determination, resume_state can report reused for a changed record; cosmetic | dropped |
| FU-125 | 32 | Decide whether old/new build lock contention window (temp-keyed vs install-root) needs transitional dual-lock during upgrade or is acceptable as documented. Triage recommendation: accept/document | open |
| FU-126 | 32 | Run lock symlink-refusal cases on host with symlink privileges (developer mode / Unix CI) to exercise end-to-end (merged into FU-68) | dropped |
| FU-127 | 33 | Injectable scan-per-file seam would let girpr-level test pin scan arm payload directly; not done inline | dropped |
| FU-128 | 33 | Panicking future constructor may leave caller FnMut state poisoned for later items; doc note if future caller relies on constructor state | dropped |
| FU-129 | 33 | Cross-version-stable panic payload naming would need explicit downcast registry; disproportionate, noted only | dropped |
| FU-131 | 32-33 review | Route remaining direct JoinError formatting sites outside async-join window through join_failure for consistent label/non-string marker; low severity | done |
| FU-177 | FU-131 | Decide whether discard-only JoinError sites (fast-resume stat guard, metadata drain) should log lost task via join_failure instead of silent safe-direction treatment | open |
| FU-178 | FU-131 | Consider grep/test guard against formatting JoinError with Display outside leaf so new sites don't reintroduce generic-label text | open |
| FU-132 | 32–33 review | Optionally require path facts in post-write lock-body re-verification on unix/windows; closes deleted-path-plus-relink contrivance needing install write access | dropped |
| FU-133 | 34 | Refund write-meter charges when publish fails after successful pre-publish charge (IO failure in publish_verified); needs charged-bytes plumbing | done |
| FU-134 | 34 | Audit persistent_repaired field doc ("assets whose digest gate passed") vs repair tally counting only downloaded-and-published assets | done |
| FU-135 | 34 | Split verify_persistent return into asset-bad vs mirror/marker-bad only if machine consumers need asset-only counts; currently counts all three, documented | dropped |
| FU-136 | 35 | If lock-identity work revisits same-file handles, give held-handle Identity a way to express zero-index unknown case; incl. girsync held-handle identity (same zero-index equality) | dropped |
| FU-137 | 35 | Manual/out-of-band sweeper for leftover test temp dirs from killed runs, and async TempDir cleanup for large trees, only if test latency justifies | dropped |
| FU-138 | 35 | Key diagnostics records by run rather than thread only if same-thread second run without take ever needs distinguishing | dropped |
| FU-141 | 35 review | Optionally warn/debug-assert when disk table shorter than plan it documents; today falls back silently per file (in-module/cloned-plan only) | dropped |
| FU-142 | 36 | Remove wall-clock spin waits from tests (cli_contract elapsed asserts; sync output.rs yield_now poll replaced with park/sleep poll) | done |
| FU-179 | FU-142 | Copy-gate 30s timeout makes concurrent case take ~31s; injectable test timeout only if suite time matters | open |
| FU-180 | FU-142 | Repo-wide sweep for other wall-clock verdicts in tests to confirm nothing similar remains; only scoped sites validated | open |
| FU-143 | 36 | ScriptedServer doc says dropping stops wiremock server before returning, but listener still accepts connections immediately after drop; reconcile wording with async shutdown | done |
| FU-181 | FU-143 | Committed test pinning dropped ScriptedServer may still answer / port reused, so wiremock pooling changes surface visibly | open |
| FU-182 | FU-143 | Audit ScriptedServer callers for implicit reliance on port being closed after drop | open |
| FU-144 | 37 | In-process girpr tests via Args::into_ctx read ambient GIRPR_*_BASE in test process and fail under polluted shell; needs production env-injection seam | done |
| FU-145 | 37 | app/fast-resume unit-test EnvGuard still sets env without lock under threaded cargo test (vars now inert, low risk) | done |
| FU-146 | 37 | stat_trust run_logged_with still resolves plan through ambient log vars (read, no longer mutated) | done |
| FU-183 | FU-146 | Move two other test sites still resolving plans through production girsync::plan path (sync.rs, cli_dispatch.rs) onto explicit seam for consistency | open |
| FU-184 | FU-146 | No committed regression test for polluted-env plan resolution (in-process env setting unsafe under threaded tests); proof was external polluted run | open |
| FU-147 | 37 | Sync README "locked or restored on return" phrasing understates new mechanism (pins removed); doc task alignment | dropped |
| FU-158 | 36–37 review | Concurrent-logged-runs case still waits via yield_now spin under 10s deadline; replace with finished-check/park (can fold into FU-142 session) (merged into FU-142) | dropped |
| FU-148 | 38 | Artifact-bridge purge case fails pre-existing (verified on pre-change tree): bridge driver combines --print-plan with --purge-only, now a usage conflict; driver and CLI disagree, needs own fix | done |
| FU-185 | FU-148 | Strengthen bridge removed pre-pass assertion to also check purge_files=1 (spec example) so purge walk asserted directly | open |
| FU-186 | FU-148 | Cheap non-ignored test that bridge pre-pass argv never contains run-mode flag, catching regression class without expensive bundle run | open |
| FU-149 | 38 | In-process manifest cache still keyed by path alone relying on per-bundle immutability contract; mid-process same-path replacement would need digest/stat-checked key | dropped |
| FU-150 | 38 | Bundle key hashes path-dependency closure only, not Cargo.lock/toolchain/registry versions; pure registry-dep bump changing capture bytes could reuse bundle | dropped |
| FU-159 | 38 review | Lock-file lifecycle design decision for both test caches (sweeps unlink lock files; lockless bundle reclaim unsafe by pathname; needs own task) | dropped |
| FU-160 | 38 review | Cross-process manifest hit now reads+hashes source and published copies; revisit only if bridge latency matters | dropped |
| FU-161 | 38 review | Line-based manifest parser would miss multi-line/table-form path deps; consider pinning full dependency closure list if manifests restyle | dropped |
| FU-151 | 38 | Staging trees from killed publishers (no lock file) deliberately never swept; manual cleanup remains | dropped |
| FU-152 | 39 | POSIX cache with literal-backslash filename exports but cannot re-import (backslash keys refused by design); platform-scoped path grammar only if roundtrip ever matters | dropped |
| FU-153 | 39 | Stronger claim disposal on removal failure (rename stuck claim aside under working prefix so bound never counts it) | done |
| FU-187 | FU-153 | Safe reclaim sweep for empty working-prefix leftovers (moved-aside claims are by-hand-removal category) | dropped |
| FU-188 | FU-153 | Run girsync integration suite end-to-end (compile-checked only in FU-153 session) | done |
| FU-154 | 39 | Eagerly rewrite legacy bare meta rows during read/write open fast path so dual-read branch could eventually retire; currently lives until incidental rewrite | dropped |
| FU-162 | 39–40 review | Depth-cap warning fires for empty directory at cap even when nothing missed; refine only if warning precision matters | dropped |
| FU-163 | 39–40 review | Claim-drop warning itself not asserted by new test; pinning would need event-capture harness in cache crate tests | dropped |
| FU-164 | 39-40 review | Shared raw-socket helper has accept deadline but no read timeout; stalled client hangs server thread; one-place fix if desired | done |
| FU-189 | FU-164 | Audit other raw-socket TcpListener test helpers in capture crate for same unbounded blocking read after accept | open |
| FU-190 | FU-164 | Absolute (not per-read) deadline if trickle-stall should also be bounded; current fix is per-read inactivity | dropped |
| FU-194 | FU-146 review | Align logged_plan empty/whitespace handling and warning wording with env_options if that seam is next touched; pre-existing divergence from extraction | open |
| FU-195 | 44 | Run Unix-only tests on a real Linux host (util-path/lock nextest; girpr fifo cases in scan/check/temp) — not executed here, no Unix host/WSL/Docker available; root-crate Linux check also needs x86_64-linux-gnu-gcc for aws-lc-sys | open |
| FU-196 | 44 | Consider CI leg (none exists in-tree) running Linux all-targets check plus Unix test commands so Unix-gated tests execute reproducibly | open |
| FU-197 | 45 | Full Rig-level ordered-tier truncation test would need new fixture hook; helper-level test covers decision boundary meanwhile | open |
| FU-198 | 45 | Temp path copy_reuse_pieces short/read fallbacks do not increment reuse_io_fallbacks (debug log only), unlike capture-stage failures; symmetry look | dropped |
| FU-199 | 45 | Retire copy_within_bounded compat wrapper in favour of classified form alone only if leaf treated as purely internal | open |
| FU-200 | 46 | Refuse components that can only match "/" through character classes alone ([/] whole component; dot-only family handled in checkpoint 19A review); needs class-member analysis | open |
| FU-215 | 44-47 review | Strengthen env-inert pinning test to assert case-only rename landed with corrected casing, not exit 0 alone for rename pins | open |
| FU-216 | final sweep | Consider CI step running cargo doc with warnings denied (6 private-link warnings were invisible to build/clippy); no CI exists in-tree today | open |
| FU-217 | final sweep | All-features combinations not swept in final sweep (default + release covered); separate sweep only if feature-combination coverage wanted | open |
| FU-201 | 46 | Align scanner escaped-] handling inside character class with globset parser if exotic escaped-bracket classes ever matter | open |
| FU-202 | 46 | Full-expansion validator for partially dead brace alternates whose boundary merge depends on neighbouring group choice; current check uses raw neighbouring character | open |
| FU-203 | 47 | Explicit (non-env) durability choice in cache write policy only if suite wall-time becomes a problem | open |
| FU-204 | 47 | Decide whether GIRSYNC_CACHE_SIZE_MIB should become injected option like other seams, for uniformity (currently documented production tuning var, deliberately left) | open |
| FU-205 | 47 | Remove vestigial _envs parameters from tests/sync.rs binary-runner helpers (already inert) | open |
| FU-206 | 48 | Fault-injection seam for temp keep() failure only if that arm ever needs direct pin; currently by construction | open |
| FU-207 | 48 | Fold charge+refund into single request field so callers cannot set charge hook without refund pair; today pairing by contract | open |
| FU-208 | 48 | Landed-but-unverified publishes keep both figures by contract judgment; settled-only refund would be deliberate contract change | open |
| FU-209 | 49 | Export named empty env-source helper (e.g. no_env) so external in-process callers don't spell &\|_\| None | open |
| FU-210 | 49 | Tracing log plan still reads own env vars in log crate from main; supplied-source treatment there would be separate larger seam | open |
| FU-211 | 49 | Wording refresh: docs/04 and REPAIR_FLOW fetch-time label for api_bases resolution (env now means stored supplied value) | open |
| FU-212 | 50 | Genuine spawned-process race test (holder vs sweeper processes) if in-process FD simulation ever deemed insufficient | open |
| FU-213 | 50 | One-time manual cleanup of legacy lockless bundle trees under temp root from before never-unlink change | dropped |
| FU-214 | 50 | Manifest sweep key-shape filter (16-hex) could harden unrelated-files-never-touched claim from ranking luck to guarantee | open |
| FU-191 | FU-164 | Symmetric write timeout on mock response write for client that sends request but never reads | open |
| FU-165 | 41 | Validate whether plan filter exact-string blacklist lookup (mirrored in manifest validator) should be path_key-keyed like purge keep set | done |
| FU-192 | FU-165 | Check whether RepairPlan::filter exact-string keep lookup should also meet callers under path_key; keep set built from plan rels may already be consistent | dropped |
| FU-193 | FU-7 review | Apply tenth-varint-byte <<63 shift fix to pre-existing product fetch wire walk (app/fetch sophon stream read_wire_varint) with pinning test; capture copy already fixed | done |
| FU-166 | 41 | Validate whether fast-resume recorder exact-string row sets behave correctly if manifest changes a path's case between sessions | dropped |
| FU-167 | 41 review | Validate whether LocalChunkMap should be path_key-keyed (exact cleaned rel today; consequence is missed reuse only, MD5 gates protect correctness) | dropped |
| FU-168 | 42 | Audit capture/sync tools' own local whole-file reads under same defect class; not reachable from product runs, left alone | open |
| FU-169 | 42 | If res_versions_streaming ever approaches manifest ceiling, switch base-hash source to streamed MD5 and drop cap | dropped |
| FU-170 | 43 | Decide whether generic PrefetchingFetcher stamp-collection recv() should gain recv_timeout for fetchers with no own deadline; changes documented serial-GET contract, needs explicit decision | dropped |
| FU-171 | 43 | JSON_BODY_IDLE and STREAM_IDLE_TIMEOUT are parallel 30s constants; unifying removes drift risk at cost of coupling separately-documented bounds | dropped |
| FU-155 | 40 | Wire io-profile cargo check commands (and manual-tests build) into whatever external gate runs this repo; currently hand-run only. Triage recommendation: keep hand-run until/unless a CI gate is adopted; no in-tree action now | open |
| FU-156 | 40 | Gate for mutation_control.py would need committed minimal fingerprint fixture; differ smoke test covers core contract meanwhile | dropped |
| FU-157 | 40 | Observation::retcode() shares integer-only reading; if future probe endpoint emits string retcodes, revisit both sites together | dropped |
| FU-139 | 35 | Consider whether sync copy guard should treat unmeasured link count on no-primitive platforms as fail-closed; leaf reports inert count today. Triage recommendation: fail-closed | open |
| FU-140 | 34 review | Hard-stop stderr log line prints settled figure at stop time; after verified-write refund wording can read as crossing amount; consider figure-neutral log wording | dropped |
| FU-119 | 29 review | Consider restricting StateWrite pinning to construction-time; mid-handle pin and explicit flush can split a pinned batch (production uses safe constructor) | dropped |
| FU-102 | 26 | Decide whether space-padded globs should be trimmed (currently literal) | dropped |
| FU-103 | 26 | Mirror resume-record validation for persistent_dispatch_override/backslash globs to fail early by name; not done inline | dropped |
| FU-104 | 26 | girsync flag docs may want same glob spelling-rules sentence README now carries | dropped |
| FU-105 | 27 | README/REPAIR_FLOW repeat corrected help claims (log level, print-plan caveat, plan-out, audio gating, jobs product); fold into documentation sweep | dropped |
| FU-106 | 27 | Dev tools repeat same log-level overclaim and failed-open log announcement; fix there separately | dropped |
| FU-107 | 27 | app/report emit module doc wording on JSON-mode log file parseability vs tracing prefix; align | dropped |
| FU-108 | 28 | Whole-file garbage record under --fast-resume still exits usage instead of documented warn+discard+fresh; belongs to discard-lifecycle work | dropped |
| FU-109 | 28 | into_ctx remains anyhow-typed with typed exception recovered by downcast; returning RunFailure directly is wider API change | dropped |
| FU-110 | 28 | Spawned-binary probe for runtime-start exit 3 impractical without resource-exhaustion injection; mapping-point unit test pins it | dropped |
| FU-111 | 26–28 review | Preserve storage I/O as StateError::Io in fast-resume read paths so prepare read/snapshot disk failures reach write class; coordinate with discard-lifecycle work | dropped |
| FU-97 | 25 | Scrub GIRPR_HYP_BASE/GIRPR_SOPHON_BASE from test runner env; eager reading can fail in-process CLI tests opaquely | dropped |
| FU-98 | 25 | HypClient re-parse of bases at construction now unreachable for validated input; harmless defence in depth, noted only | dropped |
| FU-72 | 19 | Refresh stale-sweep ceiling node in REPAIR_FLOW (derived atlas; may be covered by documentation sweep) | dropped |
| FU-73 | 19 | Consider charging stale total in plan-phase preflight instead of execute-phase sink; not done inline | dropped |
| FU-74 | 19 | Cumulative run-wide delete bound vs per-pass is a contract decision beyond this task; not done inline | dropped |
| FU-75 | 19 | clear_readonly leaf still follows symlinks for other callers; only the two delete sites guard locally | dropped |

## Standing notes

- Report assumptions A1–A7 and the severity scale are in
  `docs/07-correctness-research.md` lines 14–46; task files cite the exact
  ranges. README "Machine contracts" outranks code where they disagree.
- Tasks 16, 17, 22, 31 and 39 contain product decision points. Record the
  implementing/reviewer recommendation here as a follow-up when they are
  reached; do not let the orchestrator decide them.
- Nothing in this package may be referenced from retained code, tests,
  commit messages or docs. The whole directory and the report are deleted
  once all tasks and follow-ups are terminal (ORCHESTRATION.md §9).
- Follow-up triage (after checkpoint 11) pruned most open follow-ups;
  survivors are the rows still marked open. Two were promoted to tasks
  42–43. Briefing note for task 30 from triage: whole-file garbage records
  currently surface as `StateError::Io(InvalidData)` at open and never
  reach the discard arm — route InvalidData/UnexpectedEof garbage to
  warn+discard under `--fast-resume` while `--resume` stays usage; db
  read paths also collapse storage I/O to `Corrupt`, which task 30
  should preserve as `Io` where it touches those paths.
- Safety: never run girpr with the repo root (or `.`) as `--game-path`. A
  probe during research did so and started a real repair install into the
  repo root; the partial untracked game files created were removed and the
  tracked tree was unaffected. Any probe or run a task requires must use a
  fresh temp directory as the game path, with git status checked before
  and after. If game artifacts unexpectedly appear at the repo root, stop
  the process writing them and record it here instead of proceeding
  against the repo root.
