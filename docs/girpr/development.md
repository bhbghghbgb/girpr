# girpr development

Developer/agent companion to the [`girpr` operator manual](../../README.md). This document owns the entry-point map, the action graph and the testing mechanics that used to sit in the manual's developer section. Machine-contract semantics live in [machine contracts](machine-contracts.md); the fast-resume record format lives in [fast resume](fast-resume.md). The workspace document index is [`docs/README.md`](../README.md).

## Orientation

`src/main.rs` is a thin shim (parse → tracing → runtime → run → `SUMMARY` →
flush → exit). All behavior is in the library; `src/repair/mod.rs::run` is the
pipeline coordinator and holds no logic beyond phase order and the exit-code
contract.

The repair-spec series describes the whole-install patcher and is unaffected by the scope-limitations tier: a flag list and a byte ceiling are not a change to the repair algorithm. `docs/04` names every `girpr` site a path scope has to reach.

## Entry points

**Entry points.** This table is an index of module boundaries and their
defining symbols, not a count or a contract: find a symbol with a targeted
search and read the owning crate for its current surface. The dev-tool roots (`tools/sync/`, `tools/capture/`) are not rows: their own READMEs and crate docs hold their module maps, and only their split-out leaves appear here.

| File | Owns | Key symbols |
|---|---|---|
| `src/main.rs` | shim: `Args::try_parse` → `init_tracing` → runtime → `repair::run` → `SUMMARY` → `flush_log` → `exit` | `main` |
| `src/lib.rs` | module map + re-exports | — |
| `src/cli.rs` | clap `Args`, audio-lang normalization, flag validation | `Args`, `Args::into_ctx`, `parse_audio_selection`, `normalize_audio_lang`, `is_audio_none` |
| `src/config.rs` | validated run config (scope, limits, repair mode value from `app/repair-policy/`); failure carrying the exit code | `RunCtx`, `RunCtx::readonly`, `RunCtx::api_bases`, `RunFailure` |
| `src/logging.rs` | console layer + file layer, over the shared log policy | `init_tracing`, `flush_log`, `PROJECT` |
| `crates/log/` | the shared log policy: log file path, log levels, env vars | `LogPlan`, `LogOptions`, `EnvOptions`, `Level`, `filter`, `default_log_path`, `default_file_is_written`, `env_options` |
| `crates/cli/` | the shared CLI mechanics: the clap-error to usage-code decision, the exit-table generation macro, the global flag declarations and the inclusive-range check; each program keeps its own exit codes, help text and process boundary | `clap_error_code`, `parse_or_report_error`, `log_file_announcement`, `define_exit_table!`, `check_in_range`, `RangeFact` |
| `crates/time/` | the named UTC timestamp formats shared by the byte contracts: the compact sortable stamp, the RFC 3339 spellings and chrono's default, each with its own pinned spelling; no program policy | `compact_stamp`, `compact_stamp_now`, `rfc3339_millis_z`, `rfc3339_millis_z_now`, `write_rfc3339_millis_z`, `write_rfc3339_millis_z_now`, `write_rfc3339_millis_z_now_bytes`, `rfc3339_secs_z`, `rfc3339`, `rfc3339_now` |
| `crates/digest/` | the shared mechanics at the digest/text boundary: hex spelling, the fixed-width `Md5`/`Sha256` newtypes, xxhash64 spelling and parsing, and the restartable streaming sink; what a digest means stays with each program | `Md5`, `Sha256`, `encode_hex`, `decode_hex`, `normalize_hex`, `md5_hex`, `sha256_hex`, `xxhash64_hex`, `RestartableWrite`, `Sink`, `hash_reader` |
| `app/lock/` | the single-writer run lock at the install root and the no-follow body guard; used by the repair and its lock-only test targets, never by the dev tools | `Lock`, `lock_path`, `takes_lock`, `LOCK_FILE` |
| `crates/fs-identity/` | the shared file-identity and link-count facts: which file a path or handle is, how many names it has, and the exact nanosecond fold of a file time; each caller keeps its own fail-closed policy and path-read rule | `Identity`, `IdentityFacts`, `link_count_at`, `link_count_of`, `identity_at`, `identity_of`, `facts_of`, `file_time_ns_total` |
| `app/audio/` | the audio scan-file read/write and effective-selection boundary; an acyclic leaf the repair depends on directly and its own narrow tests link without the facade | `resolve_effective_audio`, `read_scan_file`, `write_scan_file` |
| `crates/audio-language/` | the shared audio-token fold and display-name ordering mechanics: the lower + `_`→`-` spelling and the code/display-name table, with the case-folding flavour and the caller's alias map, `none` sentinel and validation passed in | `normalize_audio_token`, `CaseFold`, `AUDIO_LANGUAGES`, `display_name`, `display_name_position`, `code_from_display_name`, `code_from_display_name_with_aliases`, `render_scan_file` |
| `crates/tempdir/` | the shared scratch-directory policy: a name nothing collides with, a tree removed with the test; program-free test fixtures live in its `test_support` | `TempDir`, `TempDir::new`, `TempDir::absent`, `TempDir::at`, `TempDir::subdir`, `root`, `ROOT` |
| `tools/sync/test-support/` | the girsync-owned test fixtures (option/cache/planner builders) shared by `girsync`; keeps `crates/tempdir/` girsync-free | `opts`, `log`, `pair`, `recs_of`, `parse_ndjson`, `resolve_both` |
| `tools/sync/cache/` | the redb-backed hash cache, its positional `postcard` byte codec and the digest vocabulary the codec pins; consumed directly by `girsync` and `girsync-cache-json`, so an edit elsewhere leaves the cache and its native dependency tree cached | `CacheDb`, `CacheWrite`, `CacheOpen`, `FileRec`, `Meta`, `CACHE_PREFIX`, `open_db`, `CacheDb::visit_entries`, `CacheDb::meta`, `hash::DigestSet`, `hash::HashAlg` |
| `app/fast-resume/` | girpr's acyclic redb/postcard session-record leaf: file names, schema and version gates, the wire codec, the sidecar lock and batched writes; reached directly by the facade and the purge keep set, so a facade edit leaves `redb` and `postcard` cached | `STATE_FILE`, `STATE_LOCK_FILE`, `STATE_VERSION`, `CONFIG_REVISION`, `FMT_V2`, `StateDb`, `MetaRows`, `Fingerprint`, `TargetIdentity`, `VerifiedRec`, `StateWrite`, `CommitLimits`, `state_path`, `lock_sidecar_path`, `encode_row`, `decode_row` |
| `crates/redb-batch/` | the redb storage mechanics below the fast-resume record and the girsync cache: batched commits on count/bytes/time, the marked postcard row framing and the sidecar lock; each record keeps its schema, tables and error wording | `BatchWrite`, `CommitLimits`, `CommitPolicy`, `encode_row`, `decode_row`, `FORMAT_MARKER`, `try_lock_sidecar`, `ReadableDb` |
| `tools/sync/cache-names/` (`girsync-cache-names`) | the one `girpr-cache*` file-name reservation girsync owns: one prefix and the predicates that recognise it, used by girsync's production code and its test fixtures, with the Windows-only ASCII case fold kept here so the name has one spelling | `CACHE_PREFIX`, `has_cache_prefix`, `is_cache_name` |
| `tools/sync/cache-json/` | the standalone cache ⇄ NDJSON converter (`cache-json`): one meta line then one line per row, current schema only, with atomic cache replacement on import; reaches the cache crate directly, not through girsync's facade | `export_cache`, `import_cache`, `ndjson::Line`, `Args` |
| `tools/sync/leaves/` | girsync's acyclic production leaves (rw limiter, include/exclude filter policy, link classifier, hardlink facts, progress heartbeat), consumed directly by `girsync` and its own integration tests so a high-level edit leaves them cached; no program policy is shared through it | `rw`, `filter`, `link`, `hardlink`, `heartbeat` |
| `app/test-fixtures/` | the facade-free offline HYP/Sophon mock, the distinct artifact-bundle replay server, and fixture builders for this package's integration binaries; reached through thin per-consumer shims so the mechanics compile once | `MockServer`, `MockOpts`, `BranchFailure`, `GameFixture`, `FixtureSpec`, `ChunkSpec`, `build_fixture`, `build_fixture_spec`, `lay_out`, `md5hex`, `temp_dir`, `logs_of`, `remove_run_lock`, `artifact_server` |
| `app/test-http/` | the test-only axum mechanics for girpr's route origin in `src/test_origin.rs`: ephemeral loopback bind, a `Drop`-safe stop signal and an in-flight gate, with the caller injecting its own router, statuses and reply policy; the capture mock and the artifact replay fixture use different mechanics and do not consume it | `Server`, `serve`, `InFlight`, `InFlightGuard` |
| `crates/loopback-mock/` | the shared wiremock-backed loopback test server: canned reply order, invocation count and request journal, with the listener, HTTP parsing and shutdown owned by the library; each caller keeps its own status/header scripting and journal assertions | `Reply`, `RecordedRequest`, `ScriptedServer` |
| `app/test-support/` | the small facade-coupled run glue (RunCtx construction, pipeline driver, counter reader) shared by this package's integration binaries; a test-only inversion reached through the thin `tests/common/` shim so it compiles once | `ctx_for`, `ctx_for_biz`, `scope`, `run`, `load_counters` |
| `tools/capture/test-support/` | the gircap-only dev library holding the self-contained offline capture mock and fixture builders, reached through the thin `tools/capture/tests/common/mod.rs` shim so they compile once; depends on gircap's public seams and nothing from the repair binary | `World`, `Mock`, `shared_bundle`, `dispatch`, `minimal_bundle`, `python` |
| `tools/capture/http/` | the gircap-owned logic-free HTTP mechanics: the reqwest transport, the retrying fetcher, the request log and the error-body budget, consumed directly by gircap so an edit to emit/blobs/manifest leaves the native tree cached; no program policy crosses the boundary | `Fetcher`, `Transport`, `RequestLog`, `RetryPolicy`, `Kind`, `ApiError`, `BodyFile` (re-exported from `crates/digest/`), `USER_AGENT` |
| `tools/capture/hash/` | the gircap-owned logic-free digest/zstd mechanics: one-pass and one-shot digests, hex spelling, the gzip rule and bounded zstd decode/measure, consumed directly by gircap so an edit to emit/blobs/manifest leaves the native zstd tree cached; no program policy crosses the boundary | `md5_hex`, `sha256_hex`, `DualDigest`, `HashingFile`, `hex_bytes`, `Encoding`, `should_gzip`, `zstd_decompress`, `zstd_measure` |
| `app/report/` | run counters, the report-owned runtime ledger (`Meter`/`StoppedBy`) the hard stops read, every stdout line of the contract, the phase timer, and the saturating atomic counter mechanics its tallies charge through (crate-internal `counter` module: plain add, ceiling-bound charge and saturation-aware refund); consumed directly by the binary and the facade | `Summary`, `SummaryFlags`, `Summary::snapshot`, `Meter`, `StoppedBy`, `emit`, `report_record`, `progress_record`, `summary_record`, `ProgressGuard`, `PhaseTimer` |
| `crates/report-core/` | the mechanics below the three report planes: an ordered field-list record container, the ordered-JSON writer and a log-then-write line sink, plus the `--output` value and a test-only key-order scanner; no field, value, flag or program policy crosses the boundary | `Record`, `Order`, `OutputFormat`, `write_json_object`, `write_line`, `write_record_line`, `test_support::json_keys_in_order` |
| `src/biz.rs` | re-export of `girpr-model`'s region identity as `Biz`; the ids, channel tuples and base URLs live in `crates/model/` | `Biz`, `Biz::endpoints`, `Biz::channel_tuple` |
| `crates/model/` | the shared region values: the three regions, their launcher and game ids, channel tuples and base URLs as a const table; each program keeps its own resolve policy and request construction (this binary's flag type re-exports `Region` as `Biz` in `src/biz.rs`) | `Region`, `Region::endpoints`, `Region::channel_tuple`, `Host`, `CHANNEL_ENDPOINT`, `DOWNLOAD_MODE_CHUNK` |
| `app/fetch/` (`hyp`) | HYP + Sophon JSON APIs | `HypClient::new`, `HypClient::new_with_bases`, `game_config`, `game_branch`, `chunk_build`, `deprecated_files`, `production_bases` |
| `app/fetch/` (`sophon`) | chunk-manifest protobuf, fetch+verify+parse, manifest filter, local chunk map | `select_manifests`, `fetch_manifest`, `stream_chunk_to`, `HashingWriter`, `ChunkSink`, `build_local_chunk_map`, `join_url` |
| `crates/proto/` | the shared Sophon protobuf wire types for chunk and patch manifests plus the pre-decode entry-count walk over their encoded bytes; each program keeps its own decode boundary, validation and dump format | `SophonChunkManifest`, `ensure_chunk_manifest_entry_counts`, `EntryCountError`, `MAX_MANIFEST_FILES`, `MAX_MANIFEST_CHUNKS` |
| `app/dispatch/` | the Collapse dispatcher query in one acyclic leaf: release-metadata unwrap into key and seed, `query_cur_region` building, PKCS#1 decryption and protobuf decode into the typed dispatch value; transport is injected and manifest fetching stays with the caller | `DispatchInfo`, `query_dispatch`, `load_dispatch_keys_with_pin`, `pinned_seed`, `ManifestDescriptor`, `ManifestKind` |
| `crates/hyp-wire/` | the shared HYP/Sophon JSON wire values both programs decode: the request identity, the response envelope, the number-or-string fields and the terminal-retcode rule; no client, retry loop, exit code or artifact format crosses the boundary | `USER_AGENT`, `user_agent`, `IntOrStr`, `deserialize_number_from_string`, `Envelope`, `EnvelopeHead`, `terminal_retcode` |
| `crates/request-url/` | the shared request-URL grammar: percent-encoding of query values, literal `key=value` append and rewrite, and CDN path-segment append; it picks no endpoint, base, language or channel tuple — those stay at each call site | `encode_value`, `push_pair`, `build_query_url`, `replace_query_value`, `literal_query_value`, `decoded_query_value`, `append_path_segments`, `AppendPathError` |
| `crates/chunk-identity/` | the shared chunk-identity value types: a digest-bytes/length key and a borrowed `(digest hex, length)` view, the case-insensitive parse and the lowercase-normalisation rule; no index, collision policy, first-match order or published bytes | `IdentityKey`, `ChunkIdentity`, `ChunkIdentity::of`, `ChunkIdentity::parse`, `ChunkIdentity::matches`, `normalize_hex` |
| `crates/chunk-cost/` | the shared saturating download-projection fold: Σ compressed_size over the chunks a caller marks as downloads, clamping negative declarations; the caller supplies the selection, the leaf holds no reuse, identity or published-byte policy | `projected_download_bytes` |
| `crates/chunk-layout/` | the shared half-open byte ranges and chunk-tiling cursor: range well-formedness, gapless tiling and neighbour gap/overlap, with typed problems for callers to diagnose; no diagnostic wording, file-size policy or write decision crosses the boundary | `ByteRange`, `RangeProblem`, `check_range`, `Span`, `LayoutProblem`, `TileCursor`, `Tiling`, `tile` |
| `crates/filter/` | the shared `--include`/`--exclude` glob rules: `/`-separated matching with the case mode and the backslash meaning passed in by each caller, which keeps only its own scope policy on top | `Compiled`, `Backslash`, `compile`, `matches_any`, `matches_or_ancestor` |
| `crates/retry/` | the shared retry schedule factory, injectable sleep driver and policy-free async attempt loop over them: delay, jitter and cap are each caller's parameter, and which answers are transient and how errors are worded stay with each caller; the loop owns the attempt budget, first/last-attempt wait rule, immediate stop on a fatal answer and retention of the last error | `Schedule`, `Sleep`, `RealSleep`, `SleepBudget`, `should_retry_status`, `retry_after_delay`, `Step`, `Failure`, `Driver` |
| `crates/async-join/` | the shared indexed bounded async-join window and panic-payload recovery: results restored to their input slots and a caught panic's own message pulled out, with the task label, fallback wording and failure policy supplied by each caller | `Wording`, `JoinOutcome`, `panic_message`, `spawn_blocking_with`, `join_stream`, `join_iter` |
| `app/chunk-verify/` | the chunk-verification leaf: the verdict a scan produces, the range/owner remap the scan and the in-place writer share, the verify pass that re-derives the finished file from a fresh read, and a whole-file presence → length → digest gate over injected probes; no scan-planning policy, write-direction decision or published bytes, and the coarse-MTIME reuse guard stays with the writer | `Verdict`, `scan_ranges`, `source_ok_by_chunk`, `source_ok_by_range`, `verify_in_place`, `Verified`, `verify_whole_file`, `WholeFileVerdict`, `digest_matches` |
| `app/repair-policy/` | the write-mode values and the one resolve rule: the requested mode, the decided mode, and the path/injected-target decision shared by the writer, the disk estimate and the download estimate; an acyclic leaf that re-exports nothing from the binary | `RepairMode`, `Mode`, `resolve_mode`, `resolve_mode_from_target` |
| `app/repair-plan/` | the repair-plan values and their pure decisions: work list, cleanup-plan values, path scope and the fast-resume filtered plan view in one acyclic leaf so the scope tier consumes both plans without a back-edge; the facade keeps the fetch, walk, publish and byte-emitting policies | `RepairPlan`, `RepairPlan::filter`, `PlannedFile`, `Layout`, `FileId`, `build_plan`, `PurgePlan`, `PurgeCandidate`, `PurgeKeys`, `PathScope`, `LocalChunkMap`, `DownloadEstimate`, `PlanSummaryValues`, `check_scope_selection` |
| `app/persistent-plan/` | the persistent-directory plan values and pure decisions: NDJSON row parsing, suffix-to-folder placement, the force-persistent rule, CDN URL assembly, the digest gate choice and the marker bytes; no socket, write or exit-code policy | `PersistentPlan`, `PersistentAsset`, `PersistentRow`, `parse_rows`, `folder_for`, `force_persistent_decision`, `render_markers` |
| `src/repair/mod.rs` | phase coordinator: plan, then assert, then execute; exit-code contract; session prepare/roll call sites | `run` |
| `src/repair/phases/metadata.rs` | local state + server metadata | `fetch`, `Meta` |
| `src/repair/phases/manifest.rs` | manifest fetch + local chunk-reuse map; the map's alias lives in `app/repair-plan/` | `fetch_latest`, `local_reuse_map` |
| `src/repair/purge.rs` | Collapse files-cleanup: plan + apply; consumes the plan values from `app/repair-plan/` | `plan_purge`, `apply_purge`, `keep_set`, `classify_purge_path_visible` (`classify_purge_path` is the test-facing pure form), `PurgeVerdict` |
| `src/repair/jobs.rs` | production entry for repair and check: one `--jobs`-bounded unit window, one progress ticker; dispatches persistent-asset and base-file units for repair, base-file checks and per-item persistent checks for check | `run_units`, `Unit`, `Purpose` |
| `src/repair/phases/check.rs` | `--check-only` verification leaves, driven by `jobs::run_units`; the whole-plan driver is a test helper | `check_one`, per-item persistent leaves, `record_check`, `report_check_failure` (`verify_plan` and `verify_persistent` are test-only) |
| `src/repair/file/mod.rs` | per-file repair leaf: in-place patch, the temp mode, reuse vs download; consumes the mode from `app/repair-policy/`; the whole-plan driver is a test helper | `repair_one_file`, `FileCtx`, `ChunkStats`, `Repaired` (`repair_all` is test-only) |
| `src/repair/reuse.rs` | the salvage order: which source survives, in which direction; `salvage_order_refs` is the borrowed production entry point, `salvage_order` is the test-only owned form | `salvage_order_refs`, `sources_for`, `Order` |
| `src/repair/scan.rs` | the `--scan` pass: the plan's exact numbers; consumes the verdict and remap from `app/chunk-verify/` and the filtered plan from `app/repair-plan/` | `scan_plan`, `ScanReport` |
| `src/repair/session.rs` + `src/repair/session/{gate,identity,observations,recorder}.rs` | facade-side fast resume split across the facade and its submodules: record prepare/validation and the store in the facade, live-identity comparison in `identity`, plan-phase observations in `observations`, the stat guard in `gate` and the verified-row recorder in `recorder` | `Session`, `SessionMode`, `SessionRecorder`, `RecorderOutcome`, `note_outcome`, `prepare`, `store`, `fingerprint_of`, `target_identity_of`, `identity_differences`, `stat_validated_rels`, `row_survives_stat`, `GateSnapshot`, `gate_snapshot_at`, `mtime_predates_session_end`, `discard_best_effort`, `COARSE_MTIME_TICK_NS` |
| `src/repair/phases/post.rs` | deprecated/audio/`config.ini` + cleanup-after | `run` |
| `src/repair/scope/mod.rs` | scope-of-work facade: the ceiling tier; the path-scope value lives in `app/repair-plan/` | `Limits`, `LimitHit` |
| `src/repair/scope/limits.rs` | the pre-flight ceiling predicates over the two plan values (pure) | `Limits::check_preflight`, `Preflight`, `LimitHit::describe` |
| `src/repair/scope/report.rs` | the `PLAN` line + the `--plan-out` JSON document | `PlanTotals`, `plan_record`, `PlanDocument` |
| `src/repair/scope/ledger.rs` | thin alias over the report-owned ledger (`app/report/src/ledger.rs`), so repair keeps its existing paths | `Meter`, `StoppedBy` |
| `crates/util-path/` | server-path containment, atomic publish, bounded whole-file local reads and streamed file comparisons, the one-file read-only clearing sequence and the shared junction/symlink fixtures | `contained_rel`, `contained_join`, `resolve_rel`, `file_len`, `atomic::write_atomic`, `bounded::read_capped`, `bounded::read_capped_to_string`, `bounded::file_equals_bytes`, `bounded::files_equal`, `bounded::copy_stream`, `readonly::clear_readonly`, `ReadOnlyOutcome` |
| `crates/path-shape/` | the shared lexical relative-path shape validator: component checks and their order only, with each caller's normalization and device rule and its own mapping from reasons to wording and byte-stable identifiers | `validate`, `ShapePolicy`, `Normalization`, `ShapeProblem` |
| `crates/fs-names/` | the shared Windows path-name mechanics, parameterised by the caller's rule: reserved device names, trailing dot/space, ASCII case fold and separator spelling; the leaf chooses no program's rule | `is_reserved_device_name`, `DEVICE_NAMES_TRIMMING`, `DEVICE_NAMES_RAW`, `has_trailing_dot_or_space`, `fold_ascii_case`, `forward_slash`, `canonical_no_verbatim` |
| `app/util-hash/` | MD5 and the one-read scan | `md5::md5_file`, `md5::md5_file_slice`, `md5::scan_file`, `md5::scan_reader` |
| `app/util-io/` | the bounded byte-I/O mechanics both repair writers share: piece-wise bounded copy, in-file copy and hole zero-fill, plus a reserved-capacity bounded read; the ceiling checks, byte accounting and each path's short/read-failed/done vocabulary stay at the call sites | `PIECE`, `zeros`, `scratch`, `CopyEnd`, `copy_bounded`, `CopyWithinEnd`, `copy_within_classified`, `copy_within_bounded`, `zero_bounded`, `Capture`, `capture_bounded` |
| `crates/util-ini/` | `config.ini`, ignore/blacklist files and the pure `game_version` line scan whose selection and section rule the caller passes in | `read_game_version`, `write_config_ini`, `read_ignore_categories`, `read_blacklist`, `game_version_from_text`, `Selection`, `SectionRequirement` |
| `app/line-reader/` | the line mechanics girpr's audio, config, descriptor and manifest readers use: one optional leading BOM, 1-based physical line numbers and blank-line skipping; BOM-only meaning, key shape, malformed-line handling and error wording stay at each caller | `BomPolicy`, `NonBlankLines`, `non_blank_lines` |
| `tests/repair.rs` | the repair `[[test]]` root. `Cargo.toml` sets `autotests = false`, so the sibling files are `#[path]` modules of this root, not separate binaries: `repair_machinery` (per-file decisions on crafted fixtures), `repair_offline` (offline e2e on the mock API), `repair_plan`, `repair_scan`, `repair_scope`, `repair_limits`, `repair_purge`, `repair_writer`, `repair_persistent`, plus `common` | the per-file decisions and offline e2e cases |
| `tests/contracts.rs` | the process-contract `[[test]]` root; modules `cli_contract` (arg handling + exit codes), `process`, `run_lock`, `artifact_server` (the replay server's route families, against a synthetic mini-bundle), plus `common` | the usage-error classes, the live lock and the replay cases |
| `tests/fast_resume.rs` | the fast-resume offline `[[test]]` root against the local mock: record write, reuse and skip, unflagged discard, mismatch and roll handling, partial runs and purge keeps | the session-record integration cases |
| `tests/repair_post.rs` | the post-phase `[[test]]` root (module `common`) | the post-phase gates and audio-cache cases |
| `tests/artifact_repair_bridge.rs` | `#[ignore]`d e2e `[[test]]` root against a real `gircap` bundle (docs/05); modules `bundle` and `common` | `drive_capture` and the capture cases |
| `tests/artifact_repair_bridge/bundle.rs` | the bundle's records: the matrix and the patchmaps | `Patchmaps`, `Capture`, `MatrixClass` |
| `app/test-fixtures/src/artifact_server.rs` | the loopback replay server, a module distinct from the offline mock and reached through one-line `use` shims | `Bridge`, `Bundle`, `Hit` |
| `tests/common/mod.rs` | thin shims over the shared test libraries, declared by every root | re-exports of `MockServer`, `FixtureSpec`, `ctx_for`, `run`, … |

## Action graph

**Action graph** — what one `repair::run(ctx)` does:

```mermaid
flowchart TD
    A["parse Args<br/>cli.rs: validate jobs, audio, globs, ceilings → RunCtx"] --> B["metadata::fetch<br/>config.ini game_version (last-match-wins)<br/>ignore + blacklist files<br/>getGameConfigs → getGameBranches<br/>→ getBuild(latest) → getBuild(local, best-effort)"]
    B -->|FILE mode| X1["exit 1 (usage)"]
    B -->|retcode/http fail| X2["exit 2 (metadata)"]
    B --> C["print REPORT to stdout+log<br/>local vs latest + API fields"]
    C --> D["phases::manifest::fetch_latest<br/>drop ignores + unselected audio<br/>fetch + zstd + MD5 + protobuf<br/>+ local_reuse_map"]
    D -->|manifest bad| X2
    D --> E["girpr_repair_plan::build_plan: sort, dedup, blacklist-filter, scope-filter<br/>+ purge plan (+ persistent plan under --with-persistent)"]
    E --> E2{"any ceiling requested?"}
    E2 --> F{"purge-before?"}
    E2 -->|over a ceiling| X4["exit 5 — nothing written<br/>SUMMARY limited=1"]
    E2 -->|"--print-plan"| P["emit PLAN … (+ --plan-out JSON)<br/>exit 0, install untouched"]
    E -->|"--scan"| SCAN["scan::scan_plan: one read per planned file<br/>download estimate for the resolved write path + damaged chunks"]
    SCAN --> E2
    F -->|yes, not check-only| G["purge::plan_purge → apply_purge<br/>count → deleted_extra_bytes"]
    F -->|no| H{"check-only?"}
    G --> H
    H -->|yes| I["unit executor (Purpose::Check): base-file checks plus per-item<br/>persistent checks in one window, warnings in plan order<br/>exit 0 clean / 4 damaged — no writes, no lock"]
    H -->|no| J{"--purge-only?"}
    J -->|yes| MP["post::run, no unit window<br/>cleanup + post-phase<br/>exit 0, config.ini not bumped"]
    J -->|no| J2["unit executor (Purpose::Repair): ONE bounded ≤jobs window<br/>persistent-asset units + base-file units, one progress ticker<br/>run limits installed once before the window"]
    J2 --> JP["persistent-asset unit: hotfix_is_intact → skip,<br/>else download + gate → atomic publish → mandatory re-read"]
    J2 -->|base-file units| J1
    subgraph perfile ["one base-file unit — verify → repair → reverify"]
        J1["scan: ONE read → whole-file MD5,<br/>which chunks are already correct,<br/>which reuse sources are intact"] --> J1b{"size+MD5 match?"}
        J1b -->|yes| J9["skip (counted as verified)"]
        J1b -->|no| J2a["stage the bytes that must MOVE inside the file<br/>(RAM tier) — else pick the salvage order"]
        J2a --> J3["write only the WRONG chunks:<br/>staged copy, or download → zstd (streamed)<br/>→ write at offset, MD5 when the stream ends"]
        J3 --> J5["final whole-file MD5 gates"]
        J5 -->|mismatch| J5b["redo only the chunks the verdicts name"]
        J5b --> J5
        J5 -->|ok| J3b["in place: done, no _tmp<br/>temp: rename _tmp → final"]
        J5 -->|mismatch after the retry budget| J4["count failed, continue"]
        J2a -->|"the target cannot be opened"| J2b["write it the temp way<br/>(the target is never modified)"]
    end
    J2 --> K{"any failed?"}
    K -->|yes| L["SUMMARY with failed>0<br/>exit 3 (skip post-phase)"]
    J2 -->|"a byte ceiling hit mid-flight"| X5["SUMMARY stopped=--max-download-bytes\|--max-write-bytes<br/>exit 5, the next run re-verifies"]
    K -->|no| M["post::run (skipped when readonly)<br/>audio cache→res move → purge-after?<br/>→ persistent mirrors + markers → config.ini bump"]
    M -->|"delete ceiling hit"| X6["SUMMARY stopped=--max-delete-bytes<br/>exit 5, that pass deleted nothing"]
    M -->|write fails| X3["FATAL, exit 3 (no SUMMARY)"]
    M --> N["SUMMARY to stdout+log<br/>exit 0"]
```

## Build checks and workspace hygiene

Commands in this document run from the repository root.

Compiler checks cover the whole workspace on stable with all targets and all
features; the nextest gate runs every workspace test with the features the suite
actually needs. Test-support shims are dev-dependencies, so a test build enables
them without `--all-features`. The hand-only, `#[ignore]`d `bundle_shapes` cases live
in `tools/capture/manual-tests/`, a standalone package that is not a workspace
member: `--all-features` cannot reach that target, so the gate never compiles or
links it.

```powershell
cargo check --workspace --all-targets --all-features
cargo clippy --workspace --all-targets --all-features
cargo nextest run --workspace
```


The hand-only `bundle_shapes` cases are run explicitly from the repository
root with:

```powershell
cargo build -p gircap --bin gircap
cargo nextest run --manifest-path tools/capture/manual-tests/Cargo.toml --run-ignored only
```

**Cleaning up `target/`.** Every source edit leaves another hash-named
directory under `target/debug/build/<package>/<hash>/out/` with a copy of the
dev-profile binary and its PDB; neither Cargo nor nextest collects the older
ones. On a disk-bound workflow those copies grow without bound, and a single
full-debug PDB is hundreds of megabytes (the dev profile now emits line tables
only, so new copies are much smaller). Run the cleanup periodically, between
build sessions rather than while a build, test or debugger is using the
copies:

```powershell
pwsh -File tests/scripts/clean-target-copies.ps1
# Preview without deleting anything:
pwsh -File tests/scripts/clean-target-copies.ps1 -DryRun
```

The script keeps the newest `.exe`/`.pdb` pair for each binary name within a
package — the one a current build or test could still reference — and removes
only older hash-named pairs under `target/debug/build/`. Build-script
executables and proc-macro DLL debug files are live build outputs, not copies,
and are left alone. It never touches the live artifacts in `target/debug/` or
generated files outside those fingerprint directories; the next build or test
recreates any copy it needs. For a full reset use `cargo clean` (the whole
workspace) or `cargo clean -p <package>` (one package) from the workspace root;
both also drop fingerprints, so they cost a rebuild.

**Tools.** `tools/capture/` (`gircap`) records real artifact bundles for the
bridge tests; `tools/sync/` (`girsync`) mirrors an old install into a working
copy; `tools/sync/cache-json/` (`cache-json`) converts a current-schema redb cache to
NDJSON and back. All are development-only and are not part of the shipped
product. They share the workspace lockfile but are built on request:

```powershell
cargo check -p girsync -p gircap -p girsync-cache-json
cargo build --workspace
```

## Testing

**No test scans a directory it does not own.** Every scratch tree lives under
`<temp>/girpr-test/` and goes away with the test that made it; every log file
a test reads is one the test named itself, inside its own scratch. A test that
has to *find* the file it wrote is a test whose cost is the history of the
machine rather than the code.

The runner is **`cargo nextest`** — `cargo install cargo-nextest --locked`, or
the prebuilt release for the platform. Every workspace crate runs its suite
with it, and [`.config/nextest.toml`](../../.config/nextest.toml) holds the shared
defaults.

```powershell
cargo nextest run             # this package's offline suite (ignored tests excluded)
cargo nextest run --workspace # the whole workspace
cargo check -p girsync -p gircap -p girsync-cache-json # the dev tools, which a root command does not build
cargo nextest run --test repair                       # the consolidated repair binary
cargo nextest run -E 'test(repair_offline::)'          # one module's cases within it
cargo clippy -p girpr --all-targets -- -D warnings
cargo clippy -p girsync -p gircap -p girsync-cache-json --all-targets -- -D warnings

# girpr-log's default-file policy is a `cfg!(debug_assertions)` branch. The
# dev-profile runs above exercise "no default file"; this release run exercises
# the other half, asserting the timestamped default is written. Both halves
# need a run to be covered.
cargo nextest run --release -p girpr-log

# the artifact bridge: #[ignore]d, needs a bundle (docs/05); a pre-release run
# builds gircap first so the `gircap verify` precondition executes
# explained under the bridge bullet below
# optional: GIRPR_ARTIFACT_BUNDLE names one bundle explicitly
cargo build -p gircap
cargo nextest run -p girpr --run-ignored only -E 'binary(artifact_repair_bridge)'

# the hash and scan throughput measurements: #[ignore]d, print MiB/s
cargo nextest run --release -p girpr-util-hash --lib --run-ignored only -E 'test(md5_throughput)' --no-capture
cargo nextest run --release -p girpr-util-hash --lib --run-ignored only -E 'test(scan_throughput)' --no-capture
```

- **Hash and scan throughput is measured by hand, not asserted.** The ignored
  `md5_throughput` / `scan_throughput` cases in `app/util-hash/src/md5.rs`
  print MiB/s; run them with `--release`, because the debug profile measures
  the compiler, not the hasher. Their sizing env vars
  (`GIRPR_MD5_BENCH_MIB` / `GIRPR_SCAN_BENCH_MIB` for the files,
  `GIRPR_MD5_BENCH_RUNS` / `GIRPR_SCAN_BENCH_RUNS` for the repetitions) are
  documented (names and defaults) on the tests themselves; the
  plain-`cargo test` equivalents are
  `cargo test --release -p girpr-util-hash --lib -- --ignored --nocapture --test-threads=1 md5_throughput`
  (and `scan_throughput`);
  `--test-threads=1` there keeps concurrent tests from skewing the figure,
  the way nextest's `--no-capture` does.

- **Lints — the values live in the manifests; this bullet is the rationale.**
  The product and its shared crates — the fast-resume leaf excepted, which
  sets the smaller subset below — opt into `[workspace.lints]` in the root
  `Cargo.toml` (`clippy::all` and the `unwrap_used`/`expect_used` pair warn;
  `unsafe_code` is denied with no exceptions; nothing denies warnings at
  crate level — the commands above add `-D warnings`). The dev tools and the
  crates they own — the std-only `cache-names` leaf excepted, which takes
  the workspace table — set the smaller subset in their own manifests
  (`unsafe_code = "deny"`, `clippy::all = "warn"`, no unwrap pair): a panic
  in a repair run is a failed run, while in a dev tool it is a failed
  developer run, and those paths may assert. Test code may
  `unwrap`/`expect` — those are assertions, and the lint is about the paths
  a user runs. `clippy.toml`'s `allow-unwrap-in-tests` /
  `allow-expect-in-tests` cover only `#[cfg(test)]` modules and `#[test]`
  functions on the pinned toolchain; the shared helpers live in library
  crates, where each crate's own `allow` covers them, and only the tiny
  `tests/common/mod.rs` shim is compiled straight into every integration
  target, under its target-root `allow`. Re-test those options before
  moving the allowances to a config file.

- **`cargo nextest run` is not `cargo test`.** Nextest runs each test in its
  own process; plain `cargo test` runs the tests of a binary as concurrent
  threads in one process. **The suite is deliberately safe under both.** Do
  not rely on process isolation: scratch trees get random names
  ([`crates/tempdir/src/lib.rs`](../../crates/tempdir/src/lib.rs) states the
  policy), spawned binaries start from a cleared environment with only
  spawn mechanics and explicit pins forwarded
  (`crates/tempdir/src/test_support.rs`), and in-process runs carry their
  log and test settings as data rather than mutating the process
  environment. Several things follow from the runner difference.
  - A `#[ignore]`d test is skipped unless `--run-ignored only` (or
    `--run-ignored all`) says otherwise — same rule as `cargo test -- --ignored`,
    different spelling. nextest also accepts libtest's `-- --ignored`, but the
    native flag is the one to type.
  - **`--nocapture` is `--no-capture`** — nextest's spelling. Nextest's
    `--no-capture` also runs the suite serially; `cargo test -- --nocapture`
    does **not** serialize, so use `-- --test-threads=1` when a run needs that
    property (for example the throughput measurements above). The
    `success-output` overrides in `.config/nextest.toml` that print a
    host-dependent skip line under nextest have no plain-cargo equivalent: use
    `-- --nocapture` to see those lines.
  - **Doctests are not run by nextest.** It has no doctest support at all; the
    examples in `crates/log/src/lib.rs` and `crates/tempdir/src/lib.rs` are
    mirrored by unit tests beside them (the header of
    `.config/nextest.toml` states this). Plain `cargo test` additionally runs
    the doctests; that is added coverage, not a different assertion.

- **The non-UTF-8 audio-cache cases, the Windows junction case and the
  directory-symlink cases can skip.** A host whose filesystem cannot create a
  name with an unpaired surrogate (or a non-UTF-8 byte), a Windows host that
  refuses `mklink /J`, and a host whose directory-symlink call reports a
  refusal the fixture names skip those cases rather than failing. The named
  refusals are a privilege denial (`EPERM`/`EACCES` on Unix,
  `ERROR_PRIVILEGE_NOT_HELD` on Windows) and the platform's own "no symlinks
  here" codes (`ENOSYS` and `EOPNOTSUPP`/`ENOTSUP` on the Unix targets the
  fixture covers, `ERROR_CALL_NOT_IMPLEMENTED` on Windows); a
  directory-symlink failure outside that set is a broken test environment and
  fails the case. Set `GIRPR_TEST_REQUIRE_NON_UTF8`,
  `GIRPR_TEST_REQUIRE_JUNCTION` or `GIRPR_TEST_REQUIRE_SYMLINK` to turn the
  corresponding skip into a failure, so a run meant to prove the byte-exact
  move, the junction escape or the symlink refusals cannot pass having
  checked nothing. The switches are **presence-based**: any value, including
  `0`, requires the case; unset is the only way to allow a skip.
  Nextest's default profile shows these tests' output even when they pass
  (`.config/nextest.toml`), so a skip is visible under the plain gate.

- **A clock that cannot reach before the Unix epoch skips the crossing
  cases.** The age rule's fixtures place an instant on either side of the
  epoch; a host whose `SystemTime` cannot represent a moment before it cannot
  build those fixtures, so the cases that need one report that and pass
  instead of panicking. Set `GIRPR_TEST_REQUIRE_PRE_EPOCH` to turn that skip
  into a failure, so a run meant to prove the backward crossing cannot pass
  having checked nothing. The switch is presence-based, like the fixture
  switches above: any value, including `0`, requires the cases. Nextest's
  default profile shows these tests' output even when they pass
  (`.config/nextest.toml`), so a skip is visible under the plain gate.

- No test touches the internet: every case builds a `MockServer` on
  `127.0.0.1:<ephemeral>` and injects it via `RunCtx::endpoints.hyp_base_override` /
  `endpoints.sophon_base_override` (`src/config.rs`; resolved in `src/repair/phases/metadata.rs`;
  `HypClient::new_with_bases` in `app/fetch/src/hyp.rs`).
- **One scratch-directory policy.** A test that needs a tree of its own gets
  it from `crates/tempdir/` — a dev-dependency of `girpr`, `gircap` and
  `girsync` alike: a fresh random name (with a readable prefix and tag), so
  two runs never share a tree, and the guard removes it however the test
  ends. Every such tree lives under one directory,
  `<temp>/girpr-test/`, so a leftover is recognisable as this project's.
  The rationale is the header of
  [`crates/tempdir/src/lib.rs`](../../crates/tempdir/src/lib.rs).
- Binary-level e2e without code changes: set `GIRPR_HYP_BASE` / `GIRPR_SOPHON_BASE`
  env vars, or pass `--hyp-base` / `--sophon-base` (explicit > env > production;
  resolved and validated once by `Args::into_ctx` — see the flags in the [operator manual](../../README.md)).
- **What the tests actually drive** is stated per file, in the headers the
  entry-point table rows for `tests/*` point at: most repair cases call
  `repair::run(ctx)` in-process with a hand-built `RunCtx`
  (`tests/repair_offline.rs`); a few spawn the real binary through
  `CARGO_BIN_EXE_girpr` to pin the flag surface, the endpoint precedence and
  the trace log. `tests/repair_machinery.rs` lists the per-file decisions
  it covers on crafted fixtures — described via `FixtureSpec`, not
  hardcoded builders — and `tests/cli_contract.rs` pins argument handling
  and exit codes at process level. The mock shapes mirror live
  `hk4e_global` responses (stated in `app/test-fixtures/src/lib.rs`), and
  chunk fetches are logged (`mock.chunk_hits()`) so reuse/resume tests
  assert exact download sets.
- **The replay server and the real-bytes bridge.** The replay server's own
  tests run always against a synthetic mini-bundle
  (`tests/artifact_server.rs`). The bridge cases in
  `tests/artifact_repair_bridge.rs` run the built binary against a `gircap`
  bundle replayed over loopback; they are **`#[ignore]`d because they cost
  real binary runs over real bundle bytes**, and the suite is a
  **pre-release gate: run it by hand before any release that changes the
  repair spec, and whenever a regression in that spec is suspected** (the
  commands above). What it claims, its gates and its assertions are
  [`docs/05-artifact-bridge-spec.md`](../05-artifact-bridge-spec.md)
  (§1, §3, §7); a missing bundle is an error, not a skip (§3.2 there —
  `GIRPR_ARTIFACT_BUNDLE` names one bundle explicitly, `GIRPR_ARTIFACT_ROOT`
  names the search root).
- Unit tests sit next to the code they cover, in per-module `mod tests`
  blocks: pure phases only (plan, purge classification, audio scan file,
  `config.ini`, URL and query building, REPORT/SUMMARY formatting, flag
  validation, manifest filter, local chunk map).
- To add a case: extend `MockOpts` (deprecated list, audio dirs) or describe a
  new fixture with `FixtureSpec`, then write one `#[tokio::test]` calling
  `repair::run` and asserting `(summary, exit code)` + on-disk state. Use
  `jobs=1` when asserting chunk order.
