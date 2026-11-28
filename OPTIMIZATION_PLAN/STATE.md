# Optimization checklist state

Single source of truth for orchestration. Updated by the orchestrator in commits
separate from implementation commits. See `ORCHESTRATION.md` for the protocol
and `README.md` for ordering, checkpoints and coverage.

Initial state: no task started, no reviews done, no follow-ups, no maintenance
runs recorded.

## Tasks

Status values: `todo`, `in progress`, `pending review`, `completed`, `reverted`, `skipped`.

| ID | Task file | Status | Commits | Notes |
| --- | --- | --- | --- | --- |
| T01 | `tasks/T01-retry-deadline.md` | completed | perf(retry): bound nested retry sleep with a per-file budget; docs: correct backoff descriptions and the fail-fast help contract | Shared cumulative sleep budget (5 s per file) via `SleepBudget`/`BudgetedSleep` in retry crate; attempt counts, error order and exit codes unchanged; stale backoff docs and fail-fast help golden corrected. Reviewed and kept at CP1. |
| T02 | `tasks/T02-failure-classification.md` | completed | perf(fetch): stop retrying checksum-verified protobuf failures; perf(fetch): retry transient JSON statuses within the existing attempt cap | Verified decode failures map to Fatal after MD5 check (1 request); JSON 408/429/5xx use shared classifier within existing five-attempt cap; error text and hit-count tests updated in same commits. A separate JSON sleep budget was deliberately declined as speculative. Reviewed and kept at CP2. |
| T03 | `tasks/T03-retry-after-deadlines.md` | completed | perf(retry): parse bounded Retry-After in the shared driver; perf(fetch): honor Retry-After on JSON, manifest and blob retries; perf(dispatch): bound the synchronous dispatcher GET with a deadline | Bounded delta-seconds Retry-After (30 s cap) overrides one wait via `Step::RetryAfter`; T01 budget still caps header-derived waits. Dispatcher GETs bounded at the `HttpTransport` seam (30 s) without changing the synchronous `BytesFetcher` shape. Reviewed and kept at CP2. |
| T04 | `tasks/T04-manifest-fanout-budget.md` | completed | perf(repair): split the manifest budget into reserved required and best-effort slots; perf(fetch): overlap persistent descriptor fetches with first-error ordering; perf(fetch): overlap patch-build manifest fetches in selection order; perf(dispatch): prefetch the stamp GET beside the master key GET; docs: describe the split manifest budget and overlapped fetches; style: collapse the stamp prefetch guard | `ManifestBudget` moved into girpr-fetch with reserved required/best-effort pools; persistent descriptors, patch manifests and dispatcher master/stamp fetches overlap under bounded slots; first-error and first-seen ordering preserved via `FuturesOrdered`. Reviewed and kept at CP2. |
| T05 | `tasks/T05-current-install-fast-path.md` | completed | refactor(fetch): share the reuse-map fold for already-decoded manifests; perf(repair): skip the local manifest fan-out on an up-to-date install; style(fetch): remove report reference from reuse-map test comment | Gate placed at the network fan-out seam, not metadata.rs: on `local == latest`, reuse map is rebuilt from already-fetched latest manifests (2→1 manifest requests) because the scan assumption was false; tag check, `local_manifest` flag, misplaced-file repair and --print-plan estimates preserved. Reviewed and fixed at CP3 (comment-only report-reference removal). |
| T06 | `tasks/T06-chunk-fetch-hot-path.md` | completed | perf(fetch): resolve chunk URLs once per file and per id; perf(repair): size the HTTP idle pool from --jobs; perf(fetch): reuse zstd decode contexts across chunk attempts | URL base parsed once per file via explicit `&Url`; blob-id validation once per id, unchanged error text; idle cap derived as max(16, jobs × window) with active window unchanged; pooled zstd DCtx via safe `with_context` reset, no unsafe. Reviewed and kept at CP3. |
| T07 | `tasks/T07-chunk-window-handles.md` | completed | perf(repair): pool chunk-window handles and expose --chunk-window | Per-file handle pool replaces per-chunk opens (128→4 on fixture), independent cursors preserved; `--chunk-window` default 4, bounded 1..=16, help/README/golden updated in same commit; durability and lock scope untouched. Reviewed and kept at CP3. |
| T08 | `tasks/T08-hash-reserve-unknown-ranges.md` | completed | perf(hash): reserve the full spare capacity the bounded read needs; perf(hash): skip unknown-digest ranges and pre-size the scan state | Fixed shared `reserve_exact` arithmetic (want spare, not shortfall); unknown-digest tuples get false verdict slots but no `RangeState`/absorption; containers pre-sized; digest bytes, verdicts and first-match order pinned by tests. Reviewed and kept at CP4. |
| T09 | `tasks/T09-per-file-hash-buffers.md` | completed | perf(copy): verify the destination through the worker's existing buffer; perf(fetch): verify persistent files through the pooled hash buffer | Sync verify reuses the worker's 512 KiB buffer; persistent verify borrows the 512 KiB thread-local scratch pool; zero fresh per-file buffers, ~half the reads on persistent path, digests/verdicts unchanged. Reviewed and kept at CP4. |
| T10 | `tasks/T10-redundant-seeks.md` | completed | perf(io): seek once for a contiguous zero-fill | `zero_bounded` now seeks once before the loop (2048→1 seeks for 1 GiB); copy path unchanged: two-fd sequential variant measured 6–8 ms slower on this host and was deferred with a follow-up; overlap and durability contracts pinned by new tests. Reviewed and kept at CP4. |
| T11 | `tasks/T11-metadata-reuse.md` | completed | perf(lock): share one metadata read and fold the FNV key once; perf(leaves): resolve hard-link info from one open handle | One metadata source in lock/hardlink paths, identity owned instead of duplicated, FNV key folded in one write with no second UTF-8 check; identity facts, pinning, lock scope and key bytes pinned by tests. F26 one-write fold measured ~17% slower with one extra allocation on this host; flagged as reversal candidate. Reviewed and kept at CP5. |
| T12 | `tasks/T12-temp-and-atomic-syscalls.md` | completed | perf(repair): reuse one metadata read in the temp gates and scan; perf(path): skip redundant create_dir_all for a known parent | Temp skip/promote and scan mtime gates take length/mtime and digest from one handle; atomic publish skips `create_dir_all` for a known parent via `is_dir()`; fsync/rename ordering, temp naming and TOCTOU narrowing verified. Reviewed and kept at CP5. |
| T13 | `tasks/T13-placement-folded-index.md` | completed | perf(persistent-plan): fold the base index once instead of per row | `BaseIndex` folds every base rel once with Windows-style `fold_ascii_case(rel, true)` on all hosts; first folded match wins via `or_insert` in the original iteration order; O(N+M) instead of O(N×M). Reviewed and kept at CP6. |
| T14 | `tasks/T14-persistent-plan-plumbing.md` | completed | perf(persistent-plan): consume manifest inputs into the plan; perf(persistent-plan): render the marker block once; perf(persistent-plan): share the expected rel set as an Arc; perf(repair): skip republishing unchanged mirrors and markers | Manifest bodies/rows moved into plan, markers rendered once and carried in `PersistentPlan.markers`, expected rels shared via Arc, unchanged mirrors/markers skipped after byte compare; post-repair render and marker-block-last ordering preserved. Reviewed and kept at CP7. |
| T15 | `tasks/T15-girsync-dry-run-snapshot.md` | completed | perf(cache): serve many reads from one entries snapshot; perf(girsync): read dry-run phase A from one cache snapshot | Deviated from proposed get_many_borrowed map: held `EntriesSnapshot` read transaction serves exact/alternate/key lookups (201→1 or 401→1 transactions); CACHE_READS seam, alt-case behaviour and sidecar lock/backup protocol unchanged. Reviewed and kept at CP7. |
| T16 | `tasks/T16-girsync-memory-hygiene.md` | completed | perf(cache): borrow digest pairs straight into the row on decode; perf(girsync): bound plan debug lists and drop per-file algo Vec; fix(girsync): keep the Result spelling in the hashed trace field | Borrowing serde visitor removes two allocations per known digest with byte-identical postcard output; plan debug lines capped at 32 entries with omitted totals; per-file algo Vec replaced by an allocation-free Debug adapter. Reviewed and fixed at CP7 (trace field spelling restored to `Ok(...)`/`Err(...)`). |
| T17 | `tasks/T17-materialize-rebuild-only.md` | completed | perf(capture): make materialize rebuild-only by default | New `rebuild_from_bundle` seam builds chunks and decodes once; `materialize` uses it by default with `materialize --verify` opting into the untouched verifier path; both share `write_rebuilt`. Reduced summary names skipped checks and reports `agrees_with_recording=not_checked`. Reviewed and kept at CP8. |
| T18 | `tasks/T18-a6-decode-digests.md` | completed | perf(capture): record stored-byte digests in the memoized decode; perf(capture): derive A6 from the rebuild's one blob read; perf(capture): hash stored bytes only when A6 asks for digests | One memoized decode records stored-byte digests for A6 (8→4 reads/decodes on fixture); A6 falls back to the original read for blobs the rebuild never decoded; output strings/order, A16 proof and full-verify path unchanged; peak RSS flat. FU64 resolved. Reviewed and kept at CP9. |
| T19 | `tasks/T19-bundle-parse-render.md` | completed | perf(capture): read and parse each bundle document once; perf(capture): render close-out documents once per capture; test(capture): pin incremental selfcheck rows against a full rebuild | Narrow version probe + one typed parse per document; close-out drafts A16 row before writing so four documents render once (7→4 writes); document bytes, diagnosis order, A16 digest calls (16) and two-pass convergence unchanged. Reviewed and kept at CP9; `documents_written` diagnostic drop of 3 is the deliberate A3-permitted shrink. |
| T20 | `tasks/T20-streaming-sidecars.md` | completed | perf(capture): stream candidates and TSV sidecars straight to disk | Typed borrowed `CandidatesDocument` and `emit::write_streamed` write JSON/TSV sidecars token-by-token; zero full-document copies, byte-identical outputs with key order and row sorts pinned; 11.3×/192×/5.4× peak allocations on fixture; F42 temp-file path untouched. Reviewed and kept at CP10. |
| T21 | `tasks/T21-tree-walk-reuse.md` | completed | perf(capture): carry one tree listing through close-out scans | One `WalkedPaths` listing serves close-out scan, A16 membership and published scan (6→4 traversals); verify-side chunk-index walk no longer exists and verify's fresh A16 walk was correctly left alone; `a16_scoped` late-file re-walk and digest proof intact. Reviewed and kept at CP10. |
| T22 | `tasks/T22-micro-allocations.md` | completed | perf(digest): fold hex normalization in one in-place pass; perf(http): keep request timestamps inline instead of allocating per attempt; perf(capture): render the list selfcheck slug without a serializer | In-place hex fold, inline `RequestStamp` with byte writer pinned to RFC 3339 spelling, and direct slug `as_str`; 381k→100k allocations on 100k-iteration probe. Header clones already Arc-shared; url/final_url/range clone removal dropped as unproductive complexity. Reviewed and kept at CP10. |
| T23 | `tasks/T23-loopback-shared-runtime.md` | completed | perf(loopback-mock): share one runtime across servers in a process; test(loopback-mock): pin one runtime per process and synchronous drop | Process-wide `OnceLock<Handle>` runtime and synchronous `drive` channel replace per-server runtime/thread (8→1 each); Drop contract, routing, hit counts and process teardown unchanged. Reviewed and kept at CP10. |

## Reviews

Status values: `open`, `done`.

| Checkpoint | Reviews | Status | Outcome |
| --- | --- | --- | --- |
| CP1 | T01 | done | T01 kept; no fixes or reverts; contracts and hit counts verified. |
| CP2 | T02–T04 | done | All three kept; no fixes or reverts; hit-count, Retry-After budget, ordering and diagnostic contracts verified. |
| CP3 | T05–T07 | done | T05 fixed (comment-only report reference removed), T06 and T07 kept; no reverts; published contracts and durability/lock scope verified. |
| CP4 | T08–T10 | done | All three kept; no fixes or reverts; digest/verdict, buffer-ownership and overlap/durability contracts verified. |
| CP5 | T11–T12 | done | Both kept; no fixes or reverts; identity pinning, FNV byte identity, TOCTOU narrowing and publish ordering verified. |
| CP6 | T13 | done | T13 kept; no fixes or reverts; fold rule, collision order and published plan output verified. |
| CP7 | T14–T16 | done | T14 and T15 kept; T16 fixed (hashed trace `Result` spelling restored); no reverts; byte contracts and diagnostic spelling verified. |
| CP8 | T17 | done | T17 kept; no fixes or reverts; written bytes, A16 proof, reduced summary and full-verify path verified. |
| CP9 | T18–T19 | done | Both kept; no fixes or reverts; A6 independence, document bytes, diagnosis order, A16 proof and baseline summary verified. |
| CP10 | T20–T23 | done | All four kept; no fixes or reverts; sidecar bytes, late-file detection, timestamp/log schema and synchronous Drop verified. |

## Follow-ups

Status values: `proposed`, `accepted`, `declined`, `done`. Accepted items are
grouped into batches when treatment starts; a removed item is deleted from this
table with a one-line reason in persistent context below.

| ID | Source | Recommendation | Status |
| --- | --- | --- | --- |
| FU1 | T01 | Expose the per-file retry budget as a `RunCtx`/CLI knob if production shows 5 s is too tight or too loose; `--help` and golden updates in the same change. | declined |
| FU2 | T01 | Consider a true wall-clock `Instant` deadline if slow-but-non-sleeping requests dominate a failing file; different policy requiring contract review of attempt counts and first-error ordering. | declined |
| FU3 | T01 | Record budget exhaustion in structured diagnostics if operators need visibility; diagnostic contracts and tests would need updating. | declined |
| FU4 | CP1 review, T03 | `Driver::drive`'s `on_wait` callback reports the scheduled/honored delay, not the granted post-budget sleep; no production caller logs it today. Document or adjust this seam if wait logging is added later. | declined |
| FU6 | T02 | Decide whether `--fail-fast` should also bound JSON metadata retries; today it caps per-file attempts only, so a persistent API 503 still costs four backoffs before the run fails. | declined |
| FU7 | T02 | Add a fixture variant returning `200` with a genuinely non-JSON body so first-attempt parse-fatal behaviour stays directly testable after `BranchFailure::NonJson` was re-documented as a transient 500. | accepted — Batch B |
| FU8 | T03 | Wire `Step::RetryAfter` into gircap's fetcher (it already has a client-level timeout and records response headers) if one 429 policy is wanted across both tools. | declined |
| FU9 | T03 | Support the HTTP-date spelling of `Retry-After` behind an explicit clock injection if field servers send it. | declined |
| FU10 | T03 | Consider a CLI/`RunCtx` knob for `DISPATCH_GET_DEADLINE` (with `--help` and golden updates) if 30 s proves too tight or too loose. | declined |
| FU11 | T03 | Add fixed deadlines to streamed blob/hotfix body reads (`sophon/stream.rs`, `persistent::fetch_to_temp`), which have byte caps but no time bound; large downloads must not be aborted casually. | declined |
| FU12 | T04 | Attach the budget permit to the fetched manifest so bytes retained in the `FuturesOrdered` result buffer stay charged through parse; today retained bytes are bounded by three descriptors × 16 MiB. | accepted — Batch B |
| FU13 | T04 | If latest-only runs regress from the 4→2 per-pool cap, expose the `with_permits` split as a `RunCtx`/CLI knob with `--help` and golden updates, or evaluate a 3+1 split with fresh measurements. | declined |
| FU15 | T04 | Re-measure wall and cumulative CPU/syscall counts on a second host before treating the fan-out ratios as portable. | declined |
| FU16 | T05 | The `getBuild(local)` JSON request still runs on an up-to-date install; removing it would change the published `local_manifest=ok` diagnostic and skip the local tag check, so it needs a contract review. | declined |
| FU17 | T05 | Re-measure on a second host and with a multi-manifest production-sized fixture; decoded-memory savings scale with manifest count. | declined |
| FU18 | T05 | If production servers return a different manifest under the same tag (hotfix rebuilds), key the gate on build id rather than tag, retaining the local lookup. | declined |
| FU19 | T05 | Optionally record whether reuse came from latest or local manifests in structured diagnostics if operators need that visibility. | declined |
| FU20 | T06 | Expose the HTTP idle-pool cap as a CLI/`RunCtx` knob if high `--jobs` keep-alive counts worry operators; `--help` and goldens need updating in the same change. | declined |
| FU21 | T06 | Re-measure on a second host and a production-sized (~10⁵ chunk) fixture before treating the wall figures as portable. | declined |
| FU22 | T06 | Apply the pooled decoder to manifest/patch blob fetches if a run fetches many manifests. | declined |
| FU23 | T06 | Consider structured diagnostics for peak in-flight sockets if operators need visibility; diagnostic contract update required. | declined |
| FU24 | T06 | Record the failed-attempt decoder context on cancellation as well as normal completion if cancellation becomes frequent; today a dropped future lets that context be recreated. | declined |
| FU25 | T07 | Re-measure wall and cumulative time on a second host and a production-sized (~10⁵-chunk) fixture before treating the open-count ratios as portable. | declined |
| FU27 | T07 | Reconsider raising `MAX_CHUNK_WINDOW` above 16 only with SSD-specific measurements; this host showed no meaningful gain at 16. | declined |
| FU28 | T07 | Consider a `RunCtx`-only seam for embedders that want a non-CLI chunk-window knob, if that use case appears. | declined |
| FU29 | CP3 review | When `local_version == latest` but `local_build` is `None`, the T05 gate still builds a full reuse map from latest manifests while reporting `local_manifest=unavailable` and "full-fetch fallback" text; consider gating also on `local_build.is_some()` or reconciling the documented meaning. | accepted — Batch A |
| FU30 | CP3 review | T07's `open_window_handle` error text now names the first chunk id rather than the chunk whose open actually failed; restore the specific id or document the pooled-open wording. | accepted — Batch A |
| FU31 | T08 | Re-measure wall/cumulative time and syscall counts on a second host and a production-sized (~10⁵-range) fixture before treating the ratios as portable. | proposed |
| FU32 | T08 | Later mechanical cleanup: `RangeState.expect` is now always `Some`; it could become a plain `Md5` with a simplified `is_ok()`, kept stable here to limit change scope. | proposed |
| FU33 | T09 | Re-measure wall/cumulative time and OS-level syscall counts on a second host and a production-sized fixture before treating the read ratio or wall figures as portable. | proposed |
| FU34 | T09 | If more callers need multi-algorithm hashing through the pool, re-export `with_hash_scratch` at the `girpr_util_hash` crate root as a documented shared helper. | proposed |
| FU35 | T10 | Revisit the two-fd in-file copy only on a workload where seek syscalls are genuinely expensive relative to I/O (many small overlapping copies, or a host with higher `lseek`/`SetFilePointerEx` cost), re-measuring before paying for the extra open and seam change. | proposed |
| FU36 | T10 | Consider documenting/strengthening the in-file copy overlap guarantee: it is per-piece read-before-write, not full-range forward-overlap safety; any change needs a contract review with salvage order. | proposed |
| FU37 | T11 | Reconsider the F26 one-write FNV fold: it measured slower with one extra allocation here; either retain byte-at-a-time folding with the `Cow` check, or fold UTF-16 units into a stack buffer to remove the allocation. | proposed |
| FU38 | T11 | Re-measure wall, cumulative time and OS-level syscall counts on a second host with a production-sized fixture before treating the ratios as portable. | proposed |
| FU39 | T11 | Audit other sites reading link count and identity separately (e.g. cache record-lock helpers) for `handle_facts` consolidation, with a contract review of pinning requirements. | proposed |
| FU40 | T11 | Clean the pre-existing `unused dependency junction` warning in `app/util-path/Cargo.toml` during a maintenance sweep (file untouched by tasks). | proposed |
| FU41 | T12 | Re-measure OS-level stat/open/mkdir counts and wall/cumulative time with `strace` on Linux and a second host before treating the ratios as portable. | proposed |
| FU42 | T12 | If a shared `scan_file`-with-metadata helper gains more callers, factor the duplicated absence/error spelling in `scan_one` into util-hash. | proposed |
| FU43 | T12 | Consider a caller-owned parent set only if profiling shows `parent.is_dir()` is hot at very large publish fan-out; the local check avoids API churn and T14 coordination. | proposed |
| FU44 | CP5 review | On Windows `handle_facts` now propagates a `GetFileInformationByHandle` failure as an error where the old code silently left the lock body alone; both are fail-closed, so no contract change. Optionally document this or make the result `Option`-based in a maintenance sweep. | proposed |
| FU45 | T13 | Re-measure on a non-Windows host with a production-sized base map before treating the wall ratios as portable; the fold rule is host-independent by construction. | proposed |
| FU46 | T13 | If a future caller needs the same lookup outside `build_plan`, produce the folded index at the `base_md5_map` seam while keeping the Windows-fold policy in the placement leaf. | proposed |
| FU47 | T13 | Add structured diagnostics for lookup/index size only if an operator need appears; would require a diagnostic-contract update. | proposed |
| FU48 | T14 | Re-measure the publish ratio on a second host with production-sized manifest bodies before treating it as portable. | proposed |
| FU49 | T14 | Consider a streaming/chunked compare for very large mirrors to avoid allocating a full-body Vec on the read side; needs measurement. | proposed |
| FU50 | T14 | Review the remaining `create_dir_all` in `publish_bytes` (the atomic helper already ensures the parent); removing it changes a diagnostic spelling and needs a contract update. | proposed |
| FU51 | T14 | The report-total path still clones marker/asset/mirror paths unconditionally; consider building those only when printing, with the report contract pinned in the same change. | proposed |
| FU52 | T15 | Re-measure with a file-backed read-only cache and a production-sized (~200k file) fixture on a second host before treating the wall figures as portable. | proposed |
| FU53 | T15 | Audit other dry-run read sites (e.g. phase C) for remaining per-key transactions, then decide whether `EntriesSnapshot` should become their shared seam; count-contract changes need their tests updated in the same change. | proposed |
| FU54 | T15 | Consider exposing the snapshot seam to record-side tree loads if a second whole-tree caller appears; needs a contract review of `load_all` semantics. | proposed |
| FU55 | T16 | Re-measure on a second host with a production-sized (~200k file) cache before quoting the allocation ratios as portable. | proposed |
| FU56 | T16 | Audit any future debug sites that collect whole plan lists and reuse the 32-entry preview policy; a shared helper needs a contract review of every field name. | proposed |
| FU57 | T16 | If operators need the full plan list, expose the preview limit as a `RunCtx`/CLI knob with `--help` and golden updates rather than restoring the unbounded line. | proposed |
| FU58 | CP7 review | T14 hoisted `mirror_rel` validation changes which error wins when several manifests are malformed at once; restore original precedence only if a production diagnostic needs it. | proposed |
| FU59 | CP7 review | T14 compare-before-write now keeps a symlinked target's symlink when bytes match instead of replacing it with a regular file; add a contract note if that case matters. | proposed |
| FU60 | CP7 review | Phase A's `None => cache.get(...)` / `cache.load_keys()` fallback branches are now unreachable in dry runs; collapse them in a maintenance sweep. | proposed |
| FU61 | CP7 review | T16's serde visitor has a different `expecting` message than the old `Vec` deserializer; nothing pins that inner message and postcard truncation errors are unchanged. | proposed |
| FU62 | T17 | Re-measure wall, cumulative time and peak RSS on a production-sized bundle and a second host before treating the ratios as portable. | proposed |
| FU63 | T17 | Consider streaming each rebuilt side straight to disk to lower peak RSS; both paths currently retain the whole rebuilt fixture. | proposed |
| FU64 | T17 | Resolved by T18: A6 digests are now recorded during the memoized decode rather than re-reading blobs. | done |
| FU65 | T17 | Decide whether operators need a structured diagnostic for skipped checks beyond the summary fields; needs a diagnostic-contract update. | proposed |
| FU66 | CP8 review | `REBUILD_ONLY_SKIPPED` is a hand-maintained mirror of `derived_ids()` minus A11; derive it programmatically or add a contract test so a future verifier check cannot silently fall out of the skipped list. | proposed |
| FU67 | T18 | Re-measure blob read counts and peak RSS on a production-sized bundle and a second host before treating these ratios as portable. | proposed |
| FU68 | T18 | If the A6 fallback on damaged blobs should also stream its measurement, review the buffered-vs-streamed error-text contract first. | proposed |
| FU69 | T18 | Consider exposing the digest recorder to other offline commands if a second consumer of stored-byte observations appears. | proposed |
| FU70 | T19 | Re-measure parse, write-count and RSS ratios on a second host with a production-sized bundle (~10 MB manifest, hundreds of files) before treating wall figures as portable. | proposed |
| FU71 | T19 | Audit other JSON double-parse sites for the narrow-version-probe seam, updating their error-text contracts in the same change. | proposed |
| FU72 | T19 | Consider avoiding the second tree walk in close-out by carrying the three documents' in-memory digests into the first pass; needs a fresh review of the A16 proof contract. | proposed |
| FU73 | T19 | Expose close-out write counts as structured diagnostics only if an operator need appears; requires a diagnostic-contract update. | proposed |
| FU74 | CP9 review | Stale intra-doc link to `schema_version_of` in `tools/capture/src/verify/bundle.rs` (function removed by T19); point it at `probe_manifest`/`Bundle::open`. | proposed |
| FU75 | CP9 review | Stale internal comment in `tools/capture/src/run/mod.rs` saying the two close-out documents are written twice; T19 writes each once. Update in a maintenance sweep. | proposed |
| FU76 | T20 | Re-measure on a second host and a production-sized bundle (~113k rows) before quoting wall/peak ratios as portable. | proposed |
| FU77 | T20 | Stream the per-row `classes` array via `serialize_seq` to remove the remaining per-row `Vec<&str>` allocation. | proposed |
| FU78 | T20 | Avoid the remaining `candidates()` pool clone when only ranks are needed (borrowed pool view) to lower residual peak. | proposed |
| FU79 | T20 | Generalize `write_streamed` to other JSON documents only if profiling shows their buffered copies matter. | proposed |
| FU80 | T21 | Re-measure walk counts, wall and cumulative time on a production-sized bundle with many directories and on a second host before quoting ratios. | proposed |
| FU81 | T21 | Consider carrying the listing into the cold failure/republish pass too, after a fresh review of its late-file contract. | proposed |
| FU82 | T21 | Consider deriving A14's `game/` strays from the same listing; changes assertion ownership and needs an A14 contract review. | proposed |
| FU83 | T22 | Re-measure allocation counts and wall/cumulative time on a second host with a production-sized (~113k request) capture before treating ratios as portable. | proposed |
| FU84 | T22 | If profiling shows them dominant, consider inline/interned storage for `url`, `final_url` and `range`; needs a contract review of public field types and log JSON. | proposed |
| FU85 | T22 | Consider deprecating `now_rfc3339()` in a maintenance sweep; no in-repo caller remains outside its public re-export. | proposed |
| FU86 | T22 | If a second caller needs allocation-free timestamp rendering, promote the byte-writer seam with a README contract-table update. | proposed |
| FU87 | T23 | Re-measure the wall ratio and runtime/thread counts on a second host and a production-sized fixture before treating the ~1.4× figure as portable. | proposed |
| FU88 | T23 | If a future caller needs parallel construction, evaluate a static multi-thread runtime (adds `rt-multi-thread` feature and needs re-validation of the async-context path). | proposed |
| FU89 | T23 | Audit other test fixtures that create a runtime per fixture (axum/`test-http` helpers) for the same pattern before adding another process-wide runtime. | proposed |
| FU90 | CP10 review | A file disappearing between T21's carried listing and the second pass is caught only by `a16_scoped`'s fresh walk, which can select `scoped_detail` rather than `first_detail`; note the contract if exact failure wording under concurrent mutation matters. | proposed |
| FU91 | CP10 review | `RequestStamp`'s `From<&str>`/`From<String>` panic for inputs longer than 32 bytes; add a `debug_assert` or document the cap to harden the public seam. | proposed |
| FU92 | CP10 review | Add a leap-second instant (`nanosecond >= 1e9`) to the timestamp writer's pinned test to protect chrono-equivalence. | proposed |
| FU93 | CP10 review | T23's constructors serialize on one current-thread runtime; note this if parallel construction is ever expected. | proposed |

## Maintenance

Record each clippy/build-warning sweep and each independent flaky-test fix.
Sweeps are periodic and one at the end; add rows as they happen.

| Item | Trigger | Result | Commits |
| --- | --- | --- | --- |
| Clippy/build-warning sweep | periodic, after CP4 | Three `clippy::expect_used` errors in T07's window-handle pool fixed with justified `#[allow]` annotations; `cargo check`, `cargo fmt --check` and re-run clippy clean; no behaviour change. | chore: clear clippy and build warnings |
| Clippy/build-warning sweep | final | not run | — |
| Flaky-test investigation | as observed | none observed | — |
| Build-warning observation | T11 validation | Pre-existing `unused dependency junction` warning in `app/util-path/Cargo.toml`; file untouched by tasks, deferred to the final sweep. | — |
| Test-failure observation | T18 validation | One-off `bundle_consistency` failure traced to a shared `CARGO_TARGET_DIR` with a temporary baseline worktree; cleared with `cargo clean -p gircap-test-support` and a full rerun. No code change. | — |

## Persistent context

Initial standing context, carried forward as decisions are made. Update this
section rather than relying on conversation history.

- PC1 — The findings report is a static reading on one host. Every task is a
  hypothesis to validate against the current tree. A task that is stale,
  already done, or blocked is skipped with a reason, never forced.
- PC2 — Byte contracts are pinned (A3): stdout record stream and key order,
  manifest/protobuf wire bytes, JSON key order, timestamp spellings, warning
  and error text, and gircap's A16 proof. Behaviour changes are allowed, but a
  contract change updates its tests and contract table in the same change.
  Diagnostic output may shrink only where the report explicitly permits it.
- PC3 — Host dependence (A2): wall-clock gains are hypotheses elsewhere. Report
  wall and cumulative time where relevant; syscall and allocation counts are
  more portable. Lower concurrency can trade one for the other.
- PC4 — Already-landed optimizations (A4) and the negative findings (F48–F57)
  are facts, not candidates. F33 lock scope, F42 temp-file trade-off and F46
  log-sink backpressure are excluded; see `README.md`.
- PC5 — Durability syncs, lock scope (A8, F55), the Windows-style case folding
  rule (F27) and `unsafe_code = "deny"` (A9) are contracts. Narrowing them
  requires a revised contract and a measured justification, not a side effect.
- PC6 — Checkpoint sizing follows amount of work, not task count. Each
  contract-heavy or algorithmic task is reviewed alone; small mechanical tasks
  are reviewed as a batch. The orchestrator may insert an early checkpoint
  from state alone and never researches code to make that decision.
- PC7 — Flaky tests are investigated and fixed independently even when they
  predate this orchestration. Clippy and build-warning sweeps run periodically
  and at the end, in their own commits. Both are recorded above.
- PC8 — This package and `docs/07-workspace-optimization-research.md` are
  deleted at finishing. No code or permanent documentation may reference them;
  rationale that must survive is written self-contained at its call site.
- PC9 — Follow-ups are bounded. A batching review decides worth, grouping and
  removal before any follow-up is implemented; the orchestrator records those
  decisions here and does not research code itself.
- PC10 — After CP3 a batching review reduced 30 follow-ups to four accepted
  items: Batch A = FU29 + FU30 (T05 local_build `None` gate vs diagnostic, and
  T07 pooled-open error text naming the right chunk); Batch B = FU7 + FU12
  (200/non-JSON fixture for first-attempt parse-fatal, and charging manifest
  bytes through parse). Accepted batches are implemented only after all tasks
  are terminal. Removed: FU5 (restates the dedicated JSON sleep budget T02
  already declined), FU14 (duplicate of FU8), FU26 (duplicate of FU23).
  Declined: speculative knobs or policy changes with no evidence (FU1, FU2,
  FU6, FU8–FU11, FU13, FU18, FU20, FU22, FU24, FU27, FU28), diagnostics with
  no operator need (FU3, FU19, FU23), a purely documentary seam (FU4), the
  contract-risky removal of `getBuild(local)` (FU16), and re-measurements
  already covered by PC3 (FU15, FU17, FU21, FU25).
