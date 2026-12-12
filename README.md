# girpr — GI low-disk repair patcher

Brings a possibly-corrupt, possibly-any-older-version GI install to the
current live version with minimal extra disk. **Unattended by design:**
args in, exit code + `REPORT`/`SUMMARY` stdout lines out, no UI.

Core = **Starward's repair-in-chunk-mode** (version-agnostic, per-file repair that
writes only the bytes that are wrong, verified local-chunk reuse, a whole-file MD5
gate) **+ Collapse's extra-file purge** as a pre/post phase.
**Docs are organized into series.** The `repair-` prefix is load-bearing:

| series | docs | describes |
|---|---|---|
| **repair spec** (shipped, describes the whole-install patcher) | [`docs/01-repair-findings-and-verdict.md`](docs/01-repair-findings-and-verdict.md) · [`docs/02-repair-chunk-spec.md`](docs/02-repair-chunk-spec.md) · [`docs/03-repair-rust-implementation-plan.md`](docs/03-repair-rust-implementation-plan.md) | findings → spec → Rust module plan for `docs/02` |
| **scope limitations** (shipped) | [`docs/04-scope-limitation-spec.md`](docs/04-scope-limitation-spec.md) | `--include`/`--exclude`, byte/file ceilings, `--print-plan`, endpoint override |
| **artifact bridge** (shipped) | [`docs/05-artifact-bridge-spec.md`](docs/05-artifact-bridge-spec.md) | the `#[ignore]`d end-to-end test against a real bundle, and what it claims |
| **repair flow atlas** (standalone) | [`REPAIR_FLOW.md`](REPAIR_FLOW.md) | visual flow from process launch to exit, one diagram per stage; a derived index, with README the contract authority |
| **panic audit** (standalone) | [`docs/06-panic-audit.md`](docs/06-panic-audit.md) | server-derived panic-capable sites and their dispositions |

The repair-spec series describes the whole-install patcher and is unaffected by
the scope-limitations tier: a flag list and a byte ceiling are not a change to
the repair algorithm. `docs/04` names every `girpr` site a path scope has to
reach.

## For developers / AI agents — read this first

`src/main.rs` is a thin shim (parse → tracing → runtime → run → `SUMMARY` →
flush → exit). All behavior is in the library; `src/repair/mod.rs::run` is the
pipeline coordinator and holds no logic beyond phase order and the exit-code
contract.

**No test scans a directory it does not own.** Every scratch tree lives under
`<temp>/girpr-test/` and goes away with the test that made it; every log file
a test reads is one the test named itself, inside its own scratch. A test that
has to *find* the file it wrote is a test whose cost is the history of the
machine rather than the code.

**Entry points.** This table is an index of module boundaries and their
defining symbols, not a count or a contract: find a symbol with a targeted
search and read the owning crate for its current surface.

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

**One window for both kinds of work.** The executor dispatches persistent-asset and
base-file units inside a single `--jobs`-bounded window with one progress ticker and
one run-limit install, so the two kinds overlap rather than running as separate
passes. `persistent_repaired` and `persistent_failed` are folded from the persistent
unit outcomes per kind, not read from a mid-run snapshot of the global counters.
Check-only is the same executor in verify-only mode: base files plus per-item
persistent checks in one window, warnings folded in plan order after the base
pass, with no writes and no lock. The unit window derives one public
`total` from the units it actually dispatches — the base plan's work plus persistent
work — and feeds it to **both** `PROGRESS total` and `SUMMARY total`; `plan_files=`
alone stays base-plan-only and no emitted key changes. The one ticker reads that same
`total`, so the shared counters never push `done` past it.

**Machine contracts (do not break without updating tests + this table).** This section
is the authority for CLI flags, defaults, exit codes, `SUMMARY` keys and operator gates;
other documents point here rather than restate the values.

- stdout is a **record stream: one record per event**, and the order is fixed —
  `REPORT …` once after metadata, then `PLAN …` when `--print-plan` asked for it,
  then zero or more `PROGRESS …` ticks (a single periodic ticker), then
  `SUMMARY total=… skipped=… repaired=… failed=… download_bytes=… deleted_extra_bytes=… exit=…`
  last. No phase emits `SUMMARY`; only the caller does, once, and a run that
  fails fatally prints `FATAL` instead and has no `SUMMARY` (see the flow above).
  `--output json` emits the same records in the same order as NDJSON objects,
  each carrying an `event` name.
  `PROGRESS total=` and `SUMMARY total=` are the **same public `total`**: every unit the
  run may complete — the base plan's dispatched work plus the persistent work when
  `--with-persistent` is active (assets for repair; assets, mirrors and markers for
  check-only, plus one tick if prerequisites fail). The unit window derives it from its
  dispatch list; the plan phase seeds it with the base plan so `--print-plan` and ceiling
  exits still report a number. Persistent units move the same `skipped` / `repaired` /
  `failed` counters as base files, so `done <= total` always holds — an unflagged run's
  `total` is exactly the base plan and both lines are byte-identical. `plan_files=` alone
  stays **base-plan-only**, and no emitted key is added, removed or reordered.
  A **scoped or limited** run appends conditional keys to that line
  (`scoped=1`, `config_bumped=0`, `plan_files=…`, `limited=1`, …). Every one is
  emitted **only** when its flag is active, so an unflagged run's `SUMMARY` is
  byte-identical to one that never passes them. That promise is about **flags**,
  not about installs whose contents changed: verification-state files
  (`Persistent/*_versions_persist`, names ending `_revision` plus
  `res_revision_eternal`, `ChannelName`, `ScriptVersion`, `PatchDone`,
  `base_res_version_hash`, `cache_versions*`, `ctable.dat`,
  `ctable_streaming.dat` and the root `pkg_version`) are kept for every
  run, so they never appear in `deleted_extra_bytes`. No flag is involved.
  An **always-on stale-file sweep** runs in the prerequisite phase: it
  deletes the union of the `getGameDeprecatedFileConfigs` names and every
  delete tag in the selected `getPatchBuild` patch manifests, minus any path
  still present in the live chunk manifests. The patch-build fetch is
  best-effort — a failed fetch only warns — and the sweep is skipped by
  `--check-only` and `--print-plan`, listed under `--dry-run`, and also run
  under `--purge-only`. A name the files-cleanup's keep rules protect
  (`config.ini`, `pkg_version`, verification-state files, blacklisted paths)
  survives the sweep too. Its bytes count into `deleted_extra_bytes` and are
  charged to `--max-delete-bytes` on the sweep's own total: over the ceiling
  the sweep deletes nothing and the run refuses (exit `5`,
  `stopped=--max-delete-bytes`) before any repair. No new flag or version key is
  involved: the artifact bridge captures deliberately serve an empty patch
  build, so their `SUMMARY`, `PLAN` and `PLAN` JSON contracts are unchanged.
  The byte counts come in **pairs** when their ceiling is active:
  `download_bytes` (the bytes of the files that were actually repaired) beside
  `download_bytes_spent` (the bytes that crossed the wire), and `write_bytes`
  (the bytes written from sources that passed their gate) beside
  `write_bytes_spent` (the bytes that landed in the install). The first of each
  pair is a function of the *install*, the second of the *transport*; in a
  clean run the two are the same number, and a difference is the waste.
  The two **verified** ceilings (`--max-verified-download-bytes`,
  `--max-verified-write-bytes`) bound the settled figures — the bytes the
  repair was *allowed* to spend — where the other two bound the live ones,
  the traffic and the disk the run actually took.
  `local_manifest=ok|unavailable` is the one exception to "flag-driven": it is
  emitted when a local `config.ini` version was known and `getBuild(local)` was
  attempted, because that lookup is the one thing that moves the download byte
  count while still exiting `0` — see below. Absent on a fresh install.
  The repair-mode group (`repair_mode=`, `inplace=`, `temp=`, `kept_bytes=`) is
  emitted only when `--repair-mode` was passed; `ram_bytes=` (the peak staged
  payload) only when `--max-ram-bytes` was; `damaged_chunks=` only when
  `--scan` was. `purge_errors=` (walk/stat failures that make the delete total
  a lower bound) and `purge_hidden=` (paths the scope hid from the purge) are
  purge-walk facts that appear only when non-zero, independent of any ceiling.
  `kept_bytes` is the disk claim in one number: the bytes that
  were already correct and did not have to be written — the complement of the
  **settled** writes, which are the file's, accumulated across its attempts
  (a chunk an abandoned attempt wrote is in the install, so it was not kept).
  The conditional tail is appended in this fixed order by `conditional_extras`
  (`app/report/src/summary.rs`), which is the owner of the order:
  `limited`, `scoped`, `config_bumped`, `plan_files`, `plan_download_bytes`,
  `download_bytes_spent`, `write_bytes`, `write_bytes_spent`, `repair_mode`,
  `inplace`, `temp`, `kept_bytes`, `ram_bytes`, `damaged_chunks`,
  `purge_errors`, `purge_hidden`, `stopped`, `local_manifest`, `persistent`,
  `persistent_files`, `persistent_repaired`, `persistent_failed`,
  `persistent_base_hash`, `resume_state`, `resume_skipped`.
- **Unit execution is one bounded window.** Repair dispatches persistent-asset and
  base-file units under one `--jobs` window, with one progress ticker and one
  run-limit install; check-only drives the same executor in verify-only mode with
  no lock and no writes. Plan and ceiling refusals write nothing, and the
  single-writer lock precedes every unit write. A failed file outranks a ceiling
  (exit `3`) and skips post, so the `config.ini` bump is last and is withheld on
  failure, ceiling, path scope, dry run and `--purge-only`. Conditional `SUMMARY`
  keys appear only under their flags, in the fixed order above.
- **The binary cannot report which chunks were requested.** `SUMMARY` is
  byte-level by design. Per-chunk request detail exists only as `trace` lines in
  the log file (`--log-file <path> --log-file-level trace`), so asserting "this
  chunk id was never fetched" needs a request log, not the data plane.
- stderr: structured `tracing` logs (`--log-level`, with `RUST_LOG` adding to
  it), at `info` by default; the same events go to
  `<exe-dir>/logs/girpr_<timestamp>.log`, whose own level defaults to `debug`
  in a debug build and `info` in a release build — in a release build, or
  wherever `--log-file` points in any build (see **Logging**).
- path scope: a path outside `--include`/`--exclude` **does not exist** — it is
  dropped from the plan *and* kept by the files-cleanup, so `--purge-*` cannot
  eat it. A scoped run does not bump `config.ini` (the bytes are deliberately
  not in place); `SUMMARY config_bumped=0` says so. An explicit `--audio` under a
  scope is exit `1` only when the scan file it would write
  (`getGameConfigs.audio_pkg_scan_dir`) is outside the scope — include that path
  (a `./`-spelled include matches the same file) and the run proceeds;
  `--dry-run`, `--check-only` and `--print-plan` write nothing and are exempt.
  An `--include` that selected **nothing at all** is also exit `1` — but an empty
  *repair* plan on its own is not a typo: a path on disk that the new manifest
  dropped is in no repair plan by construction, so `--purge-only --include
  <that path>` deletes it rather than erroring, which is what `--purge-only`
  exists for.
- resource ceilings are **enforcement bounds, not selectors**: a run that would
  exceed one refuses (exit `5`) *before doing any work* — nothing is written,
  no directory created, no `_tmp` opened, no file deleted. They never trim the
  work list; under `--include` they are a *check on* the selection, which is why
  the two flags are not redundant. `--max-files N` with exactly N planned files
  passes (`> N`, not `>= N`). One exception to "nothing is written": a
  **runtime** hard stop, which fires mid-flight by definition. It leaves the work
  it had already done in place — under `--repair-mode temp` that is a `*_tmp`
  file, and resume-by-length makes the next run resume rather than restart; in
  place, the chunks that were already correct stay correct and the next run
  re-verifies and continues — and `SUMMARY stopped=` says which ceiling bound and
  that it happened at all: the value is the **flag** that bound
  (`stopped=--max-download-bytes`, `stopped=--max-write-bytes`,
  `stopped=--max-delete-bytes`, `stopped=--max-verified-download-bytes`,
   `stopped=--max-verified-write-bytes` — a cleanup pass refused). That key is
  what distinguishes "nothing was written because the plan was too big" from
  "something was written and then we ran out".
- `SUMMARY download_bytes` means **the bytes of files that were actually
  repaired**. An attempt that fails and is retried settles nothing, so a run
  that had to retry does not report what the network cost the retries. The
  counter is nevertheless live during the repair, which is what
  `--max-download-bytes` needs to stop mid-flight — and the live figure is the
  traffic the run caused, the abandoned attempts' bytes included.
- chunk reuse is **best-effort and the degradation is reported**:
  `SUMMARY local_manifest=unavailable` means `getBuild(local)` could not be
  served, so the reuse map was empty and *every* chunk downloaded. The run is
  still correct (more bytes, never a wrong result) and still exits `0` — but
  `download_bytes` will be far above what a run with reuse available costs, and
  a `--max-download-bytes` ceiling is measured against the same empty map, so it
  moves. Check this key before comparing byte totals.
- exit codes: `0` ok (check-only: intact) · `1` usage/config · `2` metadata/network
  (including a malformed manifest path or chunk range, refused at plan time
  before any mode runs) ·
  `3` write/verify (per-file `Ok(summary,3)` with `SUMMARY`, or fatal `Err` with `FATAL` only —
  including a live lock held by another run and a failed game-dir creation; a failure to
  start the async runtime is also `3`, as an environment failure rather than a usage error) ·
  `4` check-only found damage · `5` a manually requested enforcement limit was
  exceeded. A **refusal** writes nothing at all; a **runtime hard stop** writes
  part of the work, and the next run re-verifies and continues (`SUMMARY
  stopped=…`). Either way
  `SUMMARY` is still emitted, with `limited=1`.  `5` is deliberately not `1`: the API has to be fetched first, so whether a
  limit trips depends on the server's answer — `--max-files 0` is not an error
  against an empty plan and is on a large one. Every argument-level failure
  (unknown flag, bad enum value, `--jobs 0`, bad `--audio`, bad
  `--include` glob, non-numeric `--max-files`) is `1` — clap's default `2` is
  remapped so it cannot collide with "metadata/network". `--help` is `0`.
- fast resume is an opt-in layer (see **Fast resume — session record** below).
  `resume_state=written|reused|updated|discarded` and `resume_skipped=<N>` are
  appended to `SUMMARY` only for a run that passed `--fast-resume` or `--resume`
  **and** either committed its record, rolled the whole-record target
  (`discarded`, with `resume_skipped=0`), or rolled only a manifest identity
  (`updated`, which may still skip the untouched subsystems). A plain run has
  neither key. A whole-record roll discards the record: a rolled
  `--fast-resume` run reports `discarded` even though it then writes a fresh
  record for the new target, while a rolled `--resume` run writes none. A scoped
  manifest roll keeps the record and its config and needs no new `SUMMARY` key.
  A plain run that finds a record
  warns on stderr ("discarded the fast-resume record") at prepare time and
  deletes it best-effort only once the invocation succeeds — a fatal `Err`
  leaves it untouched, and a sidecar held by another run is skipped with a
  warning. No `SUMMARY` key and a byte-identical `SUMMARY` line. Usage class
  `1` covers a config mismatch under `--fast-resume`, a missing/corrupt/
  incompatible record under `--resume`, and combining `--resume` with any
  output-affecting flag or with `--fast-resume`; a record I/O failure —
  opening, reading or writing the record (permission, disk, a sidecar held
  by another run) — is write class `3` at prepare and store alike, and the
  record is kept. A failed record delete is a warning only on a plain run,
  and on a whole-record roll it leaves the run discarded (nothing is
  written, so nothing stale can merge); but a discard at prepare that a
  `--fast-resume` fresh start depends on — a version/config-revision
  mismatch, a corrupt or non-database record — must succeed, and its
  failure is write class `3` naming the discard. **No exit code was added**
  — the existing table above is exhaustive.
- `getGameConfigs.default_download_mode` must be `DOWNLOAD_MODE_CHUNK`; anything
  else (including `DOWNLOAD_MODE_FILE` / `DOWNLOAD_MODE_LDIFF`, which need the
  7z/hdiff paths v1 lacks) exits `1` instead of failing later at `getBuild`.
- `getGameDeprecatedFileConfigs` is the one API that needs `channel`/`sub_channel`,
  and it uses the per-launcher pair (cn `1/1`, global `1/0`, bili `14/0`) — the
  deprecated list is filtered by them, so cn/bilibili would get the wrong set.
- read-only modes: `--dry-run` and `--check-only` write nothing (no purge, no scan-file,
  no `config.ini`, byte counters stay 0). `--dry-run` also runs the stale sweep in
  list-only mode and exercises the post-phase's read-only paths: it lists the stale
  deletes, the audio cache move and the cleanup, and stops before the `config.ini` bump.
  With both purge flags it lists
  each candidate once — the after pass names only candidates the before pass did
  not. The `purge dry-run: N bytes would be freed` line is per pass: it is
  emitted once for each pass that reaches the delete step, including a pass with
  no candidates (a `0`-byte line), but when the before pass already named every
  candidate the after pass returns before it and adds no second byte line. The
  zero line is meaningful: it says the pass reached the delete step and found
  nothing, which a missing line does not (the pass may have been skipped or
  deduplicated instead). A tripped
  ceiling still stops a dry run, including the post-repair delete
  re-check (exit `5`, `SUMMARY stopped=--max-delete-bytes`), and a post-repair
  purge that cannot be planned is the same write-class failure (exit `3`) as in a
  real run. `--check-only` and `--print-plan` do not reach the execute-half stale
  sweep, so they also skip the deprecated-file request; `--print-plan --dry-run` is just
  `--print-plan`.
  A malformed manifest chunk range is a **plan** error (exit `2`) in every
  mode, including these read-only ones, so `--check-only` cannot report such a
  file intact and `--print-plan` cannot print a plan that cannot run.
  `--purge-only` is read-only *in the repair sense* — it does the cleanup half
  and skips the unit window. It does **not** bump `config.ini`: a cleanup puts no
  bytes in place, so claiming the newer version would desync the launcher
  (same rule as a scoped run), and on an already-current install it is a no-op
  anyway. `SUMMARY config_bumped=0` says so.
  `--print-plan` is read-only with respect to the install (it returns before
  `create_dir_all`; `--plan-out` writes only the plan document) but is **not**
  the same thing as `--check-only`: it answers
  "what would you do", not "what is wrong". It also short-circuits `--dry-run` —
  the run returns at the plan either way, so the combination is just
  `--print-plan`. A ceiling still trips a `--print-plan` run.
- purge: `--purge-before` and `--purge-after` run the **same** cleanup, in two
  calls — `purge::plan_purge` decides, `purge::apply_purge` acts —
  (expected set = live-manifest paths + `config.ini` + the in-install
  `girpr.lock` + the root `pkg_version` + the cleaned blacklist +
  the numbered `audio_lang_<n>` scan list and the closed locale set of
  `Audio_<lang>_pkg_version` names + the verification-state markers
  `*_versions_persist`, names ending `_revision` plus `res_revision_eternal`,
  `ChannelName`, `ScriptVersion`, `PatchDone`, `base_res_version_hash`,
  `cache_versions*`, `ctable.dat`, `ctable_streaming.dat`, all kept for every
  run. A plain purge-enabled run (no `--with-persistent`) also keeps both
  placements of every row listed in the on-disk mirrors
  (`<exe>_Data/Persistent/res_versions_persist`, `data_versions_persist`,
  `silence_data_versions_persist`, published by an earlier run or by the
  game), so hotfix files survive a later plain cleanup; a `Persistent/`
  candidate no readable mirror lists still purges, with a warning naming
  `--with-persistent --purge-only`;
  **everything not kept by the rules purges**, incl. temps, exe, logs,
  `ScreenShot/`, `*versions_remote*` and `VideoAssets/*.tmp`). The whole plan is
  built before the first delete.
  The `--plan-out` document is an ordinary unexpected file if it is written
  inside the install: the `--purge-after`/`--purge-only` re-plan runs after the
  document is written and deletes it. (`--purge-before` acts on the plan built
  before the document exists, so it leaves it in place.) Point `--plan-out`
  outside `--game-path` to keep it.
- single-writer lock: every run that mutates the install takes an OS advisory
  lock on `{game_dir}/girpr.lock` at the root of the canonical game dir. The
  location is derived from the install itself, so processes that inherited
  different temp directories (shells, services, sandboxes) still contend for
  the same file, and there is no path hash for two installs to collide on. If
  the game dir cannot be canonicalized the run fails closed instead of
  keying a lock file by the spelling it was given. The open handle is the
  exclusion, so a **scoped** run takes the same lock as an unscoped one and
  the OS releases a killed run's lock immediately — there is no wall-clock
  staleness rule. A live holder refuses the second run with **exit `3`** (a
  write-path failure, not a bad invocation), naming the lock file and the
  holder from the body when it can be read (an exclusive lock can hide the
  body on Windows, and the refusal says so). The file is left in place on
  exit, so a run that opens it while the lock is being released cannot end up
  holding a file that is no longer at the path; the files-cleanup keeps the
  name, so a run never deletes the file it holds. An unlocked leftover does
  not block the next run. A read-only run (`--check-only`, `--dry-run`,
  `--print-plan`) never takes it. Builds that locked a hashed temp file do
  not contend with this one, so exclusion holds between builds sharing this
  location rule.
- audio: omitted flag = keep scan file (default `en-us` only when the file is **absent**; an unreadable scan file fails the run rather than silently replacing the selection). An empty scan file is the game-only choice, not absence. A non-empty scan file that names no known language is a config error (exit `1`, naming the file and the offending line) rather than an empty selection `--purge-after` would act on. Explicit list/`none` overwrites the scan file atomically, in the execution phase after every plan-half refusal. `none` never mixes with langs.
- per-file spans: `file{seq,total,task,path}` — `grep 'path=<file>'` groups a file's lifecycle.

**Deliberate simplifications (do NOT "fix" without reading the linked code).**
S1 no manifest cache in `game_dir` (`sophon/`, `src/repair/phases/manifest.rs`) · S2 same-file-only chunk reuse
(`src/repair/file/mod.rs`, `sophon::build_local_chunk_map`). Purge keep-set is `config.ini` + the
in-install `girpr.lock` (`purge::keep_set`); the cleaned blacklist is a separate keep input
(`purge::plan_purge`). Version parse is last-match-wins
(`util::read_game_version`, Starward parity).

**Resume.** Each write mode resumes in the way that suits its write direction — see
**The write modes — and how each spends disk** below for the one statement of it.
The separate, opt-in session-record layer is described in **Fast resume — session
record** below: it skips whole files already verified in an earlier session and
does not replace either byte-level resume path.

## Fast resume — session record

Fast resume records a *patching session* so a later run can avoid re-reading and
re-hashing whole files that the recorded session already verified against a
specific target. It is an explicitly opt-in layer above the byte-level resume
in **The write modes — and how each spends disk** below; the file is the atom
here, and there is no chunk- or byte-range resume in this layer.

**The two opt-ins and the invocation modes.**

| Invocation | Reads record? | Writes/updates record? | Config source | API source |
|---|---|---|---|---|
| plain run | no — discards it with a warning | no | CLI flags | live |
| `--fast-resume` | yes, if compatible | yes | CLI flags; must match the record | live, compared to the recorded identity |
| `--resume` | yes, required | yes | the record | live, compared to the recorded identity |

`--fast-resume` composes with every existing flag — it is a recorder mode.
`--resume` is **exclusive among output-affecting flags**: combining it with any
flag that can change the plan, the bytes, the version claim or the exit code is
a usage error (exit `1`). The environmental flags — `--game-path`, `--jobs` /
`--io-threads`, `--chunk-window`, `--hyp-base` / `--sophon-base`, `--output`
and the four log flags — remain settable with `--resume` and are never a
rejection reason; they are operational inputs, not fingerprint inputs. The two
opt-ins conflict with each other. Both still query the live APIs exactly as an
unflagged run does: the record holds configuration and verified paths, never
API responses or file bytes. `--resume` reuses the *configuration* and the
*verified set*, not bytes fetched earlier.

`--biz` is output-affecting, so under `--resume` it comes from the recorded
fingerprint: `Args::biz` is `Option<Biz>` with
`#[arg(required_unless_present = "resume")]`. `--game-path` stays required
because it locates the install and therefore the record. Recorded values are
still re-parsed through the normal `parse_audio_selection`, `PathScope::new`,
`Limits` and repair-mode validation, so a corrupt record cannot bypass input
validation.

**State file, name and keep rule.** The record is
`<game-dir>/girpr_fast_resume.redb` (`STATE_FILE` in `app/fast-resume/`), an
ordinary root artifact inside the install. It also has an empty sidecar,
`<game-dir>/girpr_fast_resume.redb-lock` (`STATE_LOCK_FILE`), which is tried
non-blockingly before redb is opened so a second writer is refused immediately
instead of waiting on redb's byte-range lock. Both exact root-relative names
are in `purge::keep_set()` alongside `config.ini`, `girpr.lock` and
`pkg_version`, so girpr's own `--purge-*` passes never delete them. The install
path is implicit in the location and is never recorded. No `*_persist` rule
applies to either file; `is_verification_state_file` is unchanged.

**Schema, storage and version gates.** The record is a `redb` database with
`postcard` values, following `tools/sync/cache/`: the tables created at open
are `meta` (one row per independently updatable field), `files` (one row per
verified path) and `manifests` (one row per subsystem identity). Every value is
`[u8 fmt][postcard row]`, where `fmt` is `FMT_V2`.

```text
meta table:  key &str -> postcard value
  "schema"          u32             # STATE_VERSION, rejects an unknown layout
  "config_revision" u32             # CONFIG_REVISION, rejects stale config semantics
  "fingerprint"     Fingerprint     # the output-affecting configuration
  "target"          TargetIdentity  # the compact whole-record API identity
  "session_end"     i64             # exact-nanosecond end of the recorded session

files table: key &str (/ separated relative path) -> postcard VerifiedRow
  [u8 fmt][VerifiedRow { rec: { size: u64, mtime_ns: i64 }, subsystem: String }]
  # rec is the whole stat guard; subsystem is the manifests key that proved it

manifests table: key "<family>:<subsystem>" -> postcard ManifestIdentity
  [u8 fmt][ManifestIdentity { family, subsystem, digest: String }]
  # a compact digest, never a full API response or a manifest file list
```

`STATE_VERSION` guards the database layout and `CONFIG_REVISION` guards the
meaning of the fingerprint fields; both are checked from one meta snapshot
before any row is trusted, and every `files`/`manifests` row is decoded at
open, so an undecodable row fails there rather than mid-run. An unknown
value of either, a corrupt database, or a file that is not a database at
all, is discarded with a warning and replaced by a fresh run under
`--fast-resume` (a discard that cannot remove the record fails the run in
the write class instead of starting fresh over it); under `--resume` an
unusable record is a usage error and is kept for inspection. An ordinary
program update alone does not invalidate a record.
Writes go through one `StateWrite` handle: mutations are batched on a count,
a byte total or a time interval (`COMMIT_BATCH`, `COMMIT_BYTES`,
`COMMIT_INTERVAL`) and committed durably, and read-your-own-writes applies
inside the batch. The session store pins its handle, so its meta rows,
manifest identities, row removals and newly verified rows commit in one
transaction or not at all — a crash cannot leave a new manifest digest
recorded beside the stale rows it invalidated. Reads use one
`ReadTransaction` for a whole stat-validation
pass. `discard_state_record` holds the sidecar lock exclusively across the
delete — database first, sidecar second — so no other run can open the
record in between and have it unlinked under it; probes and read-only
opens never create the sidecar (an absent sidecar is simply free), so a
`--check-only --fast-resume` run writes nothing.

**Fingerprint — recorded versus environmental.** `Fingerprint::differences`
names every field that changed, so a mismatch says which flag to fix rather
than reporting a hash. Recorded and compared: `biz`; `audio` (sorted canonical
codes); `audio_explicit`; `include` / `exclude` (compiled canonical globs);
`max_files`, `max_delete_bytes`, `max_download_bytes`, `max_write_bytes`,
`max_verified_download_bytes`, `max_verified_write_bytes`, `max_ram_bytes`;
`repair_mode` and `repair_mode_explicit`; `with_persistent`; `check_only`,
`purge_only`, `dry_run`, `print_plan`; `scan`; `purge_before`, `purge_after`;
`fail_fast`; `plan_out_requested` (the artifact's presence, not its path); and
`persistent_dispatch_override`, a hidden test seam that production never sets
so a test cannot silently reuse a production record. Not recorded and not
compared: `game_dir`, `jobs`, `chunk_window`, `backoff`, the four
`endpoints` override spellings,
`output`, `plan_out`'s path and all four log settings
(the last four are read in `src/main.rs` before `into_ctx`). Changing any of
those between sessions never rejects a resume or invalidates a record. A
state file is a record of a session, not a second hand-maintained config
surface. On `--resume` the record is also checked for cross-field
consistency before any of it takes effect: a selection recorded with
`audio_explicit=false`, a non-default `repair_mode` recorded with
`repair_mode_explicit=false`, non-canonical recorded audio, an unknown
recorded repair mode and contradictory recorded run modes are usage errors
(exit `1`) naming the fields, and the record is kept. Those pairings are
ones a checked command line never writes — omitting `--audio` records an
empty list with the bit clear, `--audio none` records an empty list with
it set, and only the default `auto` is recorded with its bit clear.
`plan_out_requested` needs no such rule: the bit records only that
`--plan-out` was present, which composes with every other recorded field.

**Target identity and a live roll.** Only the first gate discards the whole
record; the second is scoped to one manifest.

*The whole-record gate.* The recorded `Fingerprint` (see above) is compared
field by field, and the `TargetIdentity` in `meta` is compared by
`identity_differences`: `biz`, `branch`, `package_id`, `latest_tag`
(`GameBranchPackage.tag`), `latest_build_tag` (`ChunkBuild.tag`), `diff_tags`,
`exe_file_name` and `default_download_mode`, the cleaned audio directories
(`audio_scan_dir`, `audio_res_dir`, `audio_cache_dir`) and the effective `audio`
set, `ignore` / `blacklist`, and the deprecated-name list content hash
(`deprecated_list_hash`; that response has no version field). Under
`--with-persistent`, `DispatchIdentity` contributes `dispatch.game_version` —
compared as an exact string, so any change rolls the target, even `7.2.0` →
`7.2_live` — and `dispatch.codename`. Every version string here is compared
literally: a change means the verified set describes different bytes. A
configuration difference is a usage error under `--resume` and a rejected reuse
under `--fast-resume`; either way the record is kept. `identity_differences`
counts only positive evidence: a skipped or failed best-effort deprecated-list
fetch is absence of evidence and never a roll. A positive difference makes
`Session::note_target_roll` warn ("live target rolled"), discard the record
under its sidecar lock and run normally against the new target: `--resume`
loses its configuration along with the record and must be re-issued as a
normal flagged run; `--fast-resume` writes a fresh record under the lock
and reports `resume_state=discarded`. If that discard cannot remove the
record (sidecar held, undeletable file), the run still proceeds against
the new target but stays discarded — no fresh record is written over the
surviving one. A metadata/network failure, a ceiling refusal or a
record I/O error never deletes evidence.

*The per-manifest gate.* The latest build id, the patch-build fields and the
dispatcher revisions, hashes and manifest digests are **not** whole-record
identities. They are compact digests in the `manifests` table, keyed
`<family>:<subsystem>`; no full API response and no manifest file list is
folded into them:

| key | folded from | verified rows |
| --- | --- | --- |
| `chunk:<matching_field>` | one per selected chunk manifest (`game` and each selected language, e.g. `en-us`): its checksum, id and declared uncompressed size | the files that manifest proved |
| `persistent:<ManifestKind::as_str()>` | `res`, `data`, `silence_data`: descriptor MD5 and size plus the same response's revision and hash | the assets that descriptor proved |
| `persistent:audio` | the audio revision and hash (no descriptor) | none recorded today |
| `patch:patch` | the `getPatchBuild` build id, patch id and tag | none — a no-row identity |
| `chunk:build` | the latest chunk build id | none — a no-row identity |

The last two are no-row identities: a patch-build or build-id-only roll changes
an identity row but cannot invalidate a verified file. A failed best-effort
`getPatchBuild` fetch is absence of evidence: `store` carries the recorded
digest forward, so its absence is neither a disappearance nor a roll.

Both opt-ins query the live APIs and run `manifest_roll_of` after the
plan-phase fetch and before any mutation. A changed digest, or a required-family
key that genuinely disappeared, drops **only that subsystem's** verified rows:
`Session::note_manifest_roll` warns with the subsystem key, and the record, its
`Fingerprint` and its `TargetIdentity` stay intact. A brand-new manifest adds an
identity row and drops nothing. The other subsystems' rows still count as
skips, and under `--resume` the run continues with the same config, so a later
bare `--resume` still works. No new `SUMMARY` key is introduced:
`resume_state=updated` covers an identity-only change, including a no-row roll
with no row changes. Read-only modes (`--check-only`, `--dry-run`,
`--print-plan`) do not queue the row deletions they cannot commit. At store
time the same commit also removes any recorded row whose subsystem is no
longer recorded, or rolled to a new digest, and that the run did not
re-prove, so a row cannot outlive the identity that proved it.

Not stored: full API responses, `GameConfig`, `ChunkBuild` manifest lists,
manifest file lists, URL prefixes, deprecated-file contents, dispatcher
payloads, channel/server names, or the on-disk `config.ini` version (which
changes *because* patching progresses).

**Which repair outcomes earn a row.** `SessionRecorder::note` accepts only
`RecorderOutcome::Skipped` (a planned file already correct) and
`RecorderOutcome::Repaired` (a final whole-file MD5 gate passed), and only
together with a gate snapshot of the file taken when that gate passed (see
**The stat guard**). `DryRun`, `Stopped`, failed attempts, check-only
verdicts (read-only runs never write a record), hotfix files whose
persistent verification did not pass, and gates whose file could not be
snapshotted are not recorded. Persistent assets whose own
`hotfix_is_intact` / `verify_manifest_bytes` check passed are recorded like
base files, since `with_persistent` is part of the fingerprint. The set
deduplicates: one path earns one row no matter how many attempts proved it.

**The stat guard.** A row is trusted on a later run only while the followed
file is a regular file whose size **and** exact-nanosecond mtime still
match, and the recorded mtime is a known, nonzero stamp. On resume,
`stat_validated_rels` stats every verified path on the blocking pool,
`jobs` wide, following symlinks — so the target a link names is the file
judged, exactly as the writers' own stats judge it; a missing file, a
failed stat, a non-regular target, an unknown mtime (unreadable,
pre-epoch or past the `i64` nanosecond range: never folded to a number,
never recorded, never matched), a recorded `0`, a size or mtime
difference, or a recorded mtime too close to `session_end` to rule out a
same-tick rewrite (`mtime_predates_session_end`, whose tolerance is
`COARSE_MTIME_TICK_NS` in `src/repair/session/gate.rs`) makes the file
unverified — it goes back into the plan and, in writable modes, its row
is queued for removal in one transaction. No hash is taken just to re-check
a verified row. At the other end, each gate's snapshot (size, mtime and,
where the platform reports one, the followed file's identity) is taken
when the gate passes and re-checked under the install lock at store time:
a file that vanished, was replaced or changed since its gate is not
recorded with its then-current stat, so a row can never describe bytes
this run did not gate. The residual is the one `reusable_verdict` already
documents, narrowed to what neither half can see: a same-size replacement
that also presents the recorded mtime — a store that never advances
mtime, a tick coarser than `COARSE_MTIME_TICK_NS`, a writer that backdates
mtime, a timestamp-preserving copy or restore, or a symlink retargeted at
a file with the same size and stamp (file identity is not recorded across
sessions) — can still hide a content change. Within one run the store-time
snapshot check additionally catches a replacement file, preserved stamp
or not, whenever the platform reports an identity for both reads.

**Filtered plan versus full plan.** The surviving verified rels are applied as
a filter *before* the scan and the unit window: `RepairPlan::filter` produces
the view fed to `scan::scan_plan` and the base-file units of `jobs::run_units`, while the full plan
is kept for `plan_file_count` / `plan_files=`, purge keep-sets and plan publishing.
`SUMMARY total` is the all-in figure assembled in `run_units` from the dispatched
unit list, so it includes persistent work and is no longer read from the full plan.
Verified files are counted in `files_skipped` without being read, so `download_bytes`,
`write_bytes` and `scan_bytes` fall and the separate `resume_skipped` figure
rises. That figure is reported only after a successful record commit.

**Lifecycle on later runs.**

| Event | Action |
|---|---|
| Neither flag, record exists | Delete it, warn on stderr that a resume record was discarded; otherwise unchanged. The warning is a `tracing::warn!`, not a `SUMMARY` key, so the unflagged line stays byte-identical |
| Neither flag, no record | Nothing |
| `--fast-resume`, no record | Fresh run; write a record before `execute_phase` returns (under the lock) |
| `--fast-resume`, record compatible | Load verified rows, apply the stat guard and the per-manifest gate, skip survivors, update rows |
| `--fast-resume`, config mismatch | Exit `1`, name the differing fields, **keep** the record |
| `--fast-resume`, `STATE_VERSION` / `CONFIG_REVISION` mismatch, corrupt database (incl. a non-database file or an undecodable row) | Warn, discard, fresh run; a discard that cannot remove the record is exit `3`, never a fresh start over it |
| `--fast-resume`, whole-record target identity rolled | Warn, discard, then write a fresh record for the new target under the install lock; `SUMMARY` reports `resume_state=discarded`. A failed discard stays discarded and writes nothing |
| `--fast-resume` / `--resume`, manifest identity changed or required manifest disappeared | Warn with the subsystem key, drop only its rows, keep the record and config; `SUMMARY` reports `resume_state=updated` (also when no row changed) |
| `--fast-resume` / `--resume`, new manifest | Add an identity row; invalidate nothing |
| `--resume`, valid record | Use recorded config; still query live APIs; apply both identity gates and the stat guard; skip survivors |
| `--resume`, whole-record target identity rolled | Warn, discard, no record written, `SUMMARY` reports `resume_state=discarded`; CLI flags are required again |
| `--resume`, partial manifest roll | Record and config survive; a later bare `--resume` still works |
| `--resume`, missing / corrupt / incompatible record | Exit `1` with the reason; keep a corrupt file for inspection |
| Verified row's size or mtime changed | Remove that row in a transaction; the file is no longer skipped |
| Record write / commit fails | Exit `3`, report the path; the install is already patched, so this is a write-class failure |
| Fatal `Err(RunFailure)` | Leave the record untouched |
| Exit `3` from per-file failures, or exit `5` from a limit | Keep the partial verified rows, so a later resume can finish the remaining files |
| `--check-only` / `--dry-run` / `--print-plan` | Never write a record; a read-only run still applies the "neither flag" discard rule |

Validation happens in `session::prepare`, called from `run()` after argument
validation and before `plan_phase`, so a bad CLI invocation cannot destroy
evidence. The plain-run delete is deferred to an `Ok` return of `run()` (both
the plan-half exit and the successful execute-half return): a fatal `Err`
leaves the record untouched, and a record whose sidecar is held by another run
is skipped with a warning. A failed delete is a warning, never a run failure.

**Where the store happens.** `session::store` is called by `finish_with_store`
on every normal `execute_phase` return, while the single-writer install lock is
still held; success, the per-file exit `3` and a runtime exit `5` all persist,
while a fatal `Err(RunFailure)` and the early `--check-only` / `--purge-only` /
`--print-plan` returns never write a record. The store re-snapshots each
gated file under that lock and writes its row only when the snapshot still
matches the one taken at the gate. A crash between a file's gate and
the commit loses a row — one extra verification next time — and can never
record a file whose gate did not pass, nor one that changed since it did.
Storing from `run()` afterwards would be unprotected against a concurrent
run, so the lock placement is part of the contract.

**Non-goals and residual.** The record is binary and internal: no human-readable
form, no JSON export, no diagnostic or log fields. There is no byte-range
resume in this layer and no cross-machine state. `--resume` still calls the
live APIs, and a roll invalidates the record — no full API snapshot is stored.
A same-size, same-mtime content change is not detected (the stat-guard
residual above). The `.redb` file and its `-lock` sidecar are extra,
manifest-unknown files inside the install, protected only by their exact
`keep_set()` entries; there are no backups or snapshots of the record — an
unusable database is discarded, not archived. `--scope-profile` stays deferred.

## Requirements / build / usage

- A **stable Rust toolchain**, pinned to an exact release by `rust-toolchain.toml`
  at the repository root. There is no MSRV floor: edition 2024 is the only
  language requirement. The pinned version can be bumped deliberately whenever a
  newer release is needed, never a cap on newer language features or library
  versions. Network to HYP + Sophon CDNs (production runs only).
- Game dir (read/write); free bytes ≈ `jobs × largest file` **growth**
  beyond the game (0 for a same-size repair — the in-place path writes only
  the wrong bytes). `--repair-mode temp` needs the whole file instead.

`cargo build` and `cargo test` at the workspace root build the product
(`girpr`). The dev tools (`gircap`, `girsync`, `girsync-cache-json`)
are workspace members but not default members, so a root command does not
compile them; check them explicitly when working on them. `--workspace` is the
everything command.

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

```powershell
cargo build --release
# Preview (writes nothing)
.\target\release\girpr --game-path "D:\Genshin Impact game" --biz hk4e_global --purge-after --dry-run
# Verify only; exit 4 if damaged
.\target\release\girpr --game-path "D:\Genshin Impact game" --biz hk4e_global --check-only
# Repair + purge extras
.\target\release\girpr --game-path "D:\Genshin Impact game" --biz hk4e_global --purge-after --jobs 4
```

| Flag | Default | Meaning |
|---|---|---|
| `--game-path <DIR>` | (required) | Install dir (`config.ini`, `*_Data`, …). An empty or whitespace-only value is a usage error (exit `1`); spell `.` explicitly to mean the current directory |
| `--biz <BIZ>` | required unless `--resume` | `hk4e_cn` \| `hk4e_global` \| `hk4e_bilibili`. Under `--resume` the value comes from the recorded fingerprint instead |
| `--fast-resume` | off | Record this run's output-affecting configuration and verified files in `<game-dir>/girpr_fast_resume.redb`, reusing compatible rows from an earlier session. Composes with every other flag; a later unflagged run discards the record with a warning. Conflicts with `--resume` |
| `--resume` | off | Resume from the session recorded in `<game-dir>/girpr_fast_resume.redb`: `--biz` and every other output-affecting value come from the record, which is required. Exclusive with all output-affecting flags and with `--fast-resume`; environmental flags (`--game-path`, `--jobs`/`--io-threads`, `--chunk-window`, `--hyp-base`/`--sophon-base`, `--output` and the log flags) remain settable. A missing or incompatible record is a usage error (exit `1`). Live APIs are still queried |
| `--audio <LANG>`… | keep current, else `en-us` | Repeatable: `zh-cn`, `en-us`, `ja-jp`, `ko-kr` (case-insensitive, `_` accepted for `-`; display names `chinese`/`english`/`english(us)`/`japanese`/`korean` also work; surrounding whitespace is ignored); `none` = game-only (overwrites scan file) |
| `--jobs <N>` | `4` | Concurrent **files**, each with its own bounded staged-disjoint chunk window (`--chunk-window`), so HDD writes stay non-contending; ordering-sensitive layouts stay sequential. SSD 4–8, HDD 1–2. Bounds in-flight file tasks, not tokio worker threads; a value above the host's parallelism warns and still runs. Values above `MAX_JOBS` (`src/cli.rs`) are a usage error (exit `1`). `--io-threads` is a deprecated alias |
| `--chunk-window <N>` | `4` | Concurrent **chunk writes inside one file** for a disjoint staged layout. The default `4` keeps HDD writes from contending; raise it on SSD to overlap more decode and network work. Independent of `--jobs`, bounded to `1..=MAX_CHUNK_WINDOW` (`src/cli.rs`); an out-of-range value is a usage error (exit `1`) |
| `--purge-after` / `--purge-before` | off | Same files-cleanup, different timing (before frees repair space) |
| `--include <GLOB>` | (every path) | Repeatable. Only act on paths matching this glob (`/`-separated, relative to `--game-path`, case-insensitive). `*` also crosses `/`. Non-matching paths do not exist to the run: not repaired, **not deleted**, and `config.ini` is not bumped. A leading `./` or `/` and doubled separators are read as the canonical relative path; an empty glob or one ending in `/` is a usage error (exit `1`) — write `dir` or `dir/**`; a `..` component (including inside a `{...}` alternate) is a usage error too, as is a `{...}` alternate with an empty or `.` component |
| `--exclude <GLOB>` | (nothing) | Repeatable. Treat matching paths as nonexistent; beats `--include`. A content glob such as `mods/*` hides the files under `mods` but not `mods` itself, so an empty `mods` directory is still visible and may be swept; a directory is hidden only when the glob matches the directory path itself. The spelling rules are the same as `--include`'s, on both sides: redundant separators are normalized, an empty glob or one ending in `/` is a usage error rather than an exclude that silently hides nothing, and a `..` component (including inside a brace alternate) is refused rather than silently matching nothing |
| `--max-files <N>` | (no limit) | Refuse (exit `5`) if the plan touches more than N files. `0` is a valid ceiling. Checked **after** `--include`, so it means "the files the scope selected" |
| `--max-delete-bytes <N>` | (no limit) | Refuse (exit `5`) if the files-cleanup would delete more than N bytes. Checked against the cleanup candidates computed before any work starts, and again against the post-repair pass's own candidates before it deletes anything (`stopped=--max-delete-bytes`); out-of-scope paths are never candidates. The always-on stale sweep is charged the same way on its own candidate total: over the ceiling it deletes nothing and the run refuses (exit `5`, `stopped=--max-delete-bytes`) before any repair. If a ceiling is set and the purge plan is incomplete (`purge_errors>0`, a walk/stat failure), the run refuses (exit `5`) instead of deleting against a lower bound |
| `--max-download-bytes <N>` | (no limit) | Refuse (exit `5`) if the plan's **estimated** chunk downloads exceed N, and hard-stop mid-flight (exit `5`, `SUMMARY stopped=--max-download-bytes`) if reuse falls back to more than the estimate predicted. Without `--scan` the estimate is an **upper bound**: it counts every chunk the local reuse map cannot supply, while the in-place path keeps the chunks that are already correct. With `--scan` it resolves the write path the run will take (temp, discard or in place) and the ordered salvage tier, so it no longer counts sources that direction overwrites; it is still an over-approximation under the staged tier and cannot predict an in-place open that falls back to temp, which the runtime stop bounds. Does **not** bound metadata or manifest traffic |
| `--max-write-bytes <N>` | (no limit) | Hard-stop mid-flight (exit `5`, `SUMMARY stopped=--max-write-bytes`) once N bytes have been written into the install. This is the **disk** cost: reuse-copies and chunk writes are counted, neither of which `download_bytes` sees. With the in-place path it counts only the bytes that are wrong. The two halves are reported: `SUMMARY write_bytes_spent` is the live figure the ceiling bounds (the bytes that landed, gate or no gate), and `SUMMARY write_bytes` is the settled one — the bytes written from sources that passed their gate, so it is a function of the install and not of the transport (a corrupt chunk contributes nothing) |
| `--max-verified-download-bytes <N>` | (no limit) | Hard-stop mid-flight (exit `5`, `SUMMARY stopped=--max-verified-download-bytes`) once N bytes of **verified** downloads have been made — the bytes of the files that were actually repaired, not the traffic the run caused. A budget on the *repair* rather than on the network: a retry that fetched the same chunk twice, and a chunk that failed its digest, cost nothing here. Cannot be a pre-flight refusal — the split between the two figures is only known at runtime, so the line is checked when a file is repaired and can be crossed by that one file |
| `--max-verified-write-bytes <N>` | (no limit) | Hard-stop mid-flight (exit `5`, `SUMMARY stopped=--max-verified-write-bytes`) once N bytes have been written into the install **from sources that passed their gate**. The same split as `--max-write-bytes`, on the other half: the bytes that landed without passing a gate are spent and are what `--max-write-bytes` bounds; this bounds the bytes the repair was allowed to spend. Cannot be a pre-flight refusal — the split between the two figures is only known at runtime, so the line is checked when a write is settled and can be crossed by that one write |
| `--repair-mode <auto\|inplace\|temp\|discard>` | `auto` | How each file is written. `auto`/`inplace`: write only the wrong bytes, in place (no `_tmp`, and the peak extra disk is the file's growth). `temp`: assemble the repair in `{path}_tmp` and rename it over the target — **the target file is never modified** and the swap is atomic, at the cost of the whole file existing twice. `discard`: delete the target and write it from scratch (no second copy: 0 extra disk when the target is already full size, its growth when it is truncated, and a full download). A target that cannot be opened for writing is written the `temp` way, loudly |
| `--max-ram-bytes <N>` | (no limit) | Cap the RAM the in-place repair may stage the bytes it has to move *inside* a file. A file that cannot get its reservation is written in the other direction instead — the same file, with less reuse. `0` means "stage nothing at all" |
| `--scan` | off | Read the whole install once, in the plan phase, so the plan's numbers are exact: the bytes the repair will really download, the chunks that are damaged, and the bytes the scan read. Costs a full read of every planned file. Under `--check-only`, a scan verdict is reused only while a fresh stat proves the file unchanged since the scan; see `--check-only` |
| `--with-persistent` | off | Opt in to the dispatcher + `Persistent/` tier: query the dispatcher, mirror the persistent manifests, download hotfix full files over HTTP and publish the marker block, then bump `config.ini` last. Without it no dispatcher/persistent request is made and `PLAN`, `SUMMARY` and exit codes stay byte-identical. Read-only modes list the work without writing markers; `--purge-only` queries the dispatcher only to widen the purge keep set and publishes no markers. Stranded non-patch `.pck`/`.usm`/`.cuepoint` files under `Persistent/` are moved back to `StreamingAssets/` before `--purge-before`, so a file whose destination is in a manifest survives the purge and is repaired normally. See the contract below; the two delivery paths are in [`docs/01`](docs/01-repair-findings-and-verdict.md) §6 and the design in [`docs/03`](docs/03-repair-rust-implementation-plan.md) §7 |
| `--check-only` | off | Verify size+MD5; writes nothing. Under `--with-persistent` it also checks persistent files and the marker block. A malformed manifest chunk range is refused at plan time (exit `2`) before the check, so it cannot be reported intact. With `--scan`, a file is answered from its scan verdict only while a fresh stat still matches that verdict — the followed file is regular and still shows the scan's length and exact mtime, with the mtime more than the 2 s coarse tick older than the scan start; any other file (a non-regular target, changed length or mtime, a missing scan or recorded time, or a file modified too close to the scan) is hashed as it stands (a non-regular target is never hashed and fails as unreadable), so a same-length change after the scan and a since-fixed file are judged on current bytes. Residual: a store that does not advance the mtime, a tick coarser than 2 s, a writer that backdates the mtime, or a backwards clock jump can still hide a same-length change behind a matching stat — omit `--scan` to hash every file with no such residual. One run mode only: combining it with `--purge-only` or `--print-plan` is a usage error (exit `1`); `--dry-run` still composes with it |
| `--purge-only` | off | Make the install match the manifest: files-cleanup + post-phase, **no unit window** (it *implies* the cleanup, so no purge flag is needed). The inverse of `--check-only`. Does not bump `config.ini`. One run mode only: combining it with `--check-only` or `--print-plan` is a usage error (exit `1`); `--dry-run` still composes with it |
| `--fail-fast` | off | Cap each file at a single attempt and abort the run on the first failed file; no further files are started and in-flight files are dropped. Only worth setting when retries are likely: `girpr` retries `408`, `429` and `5xx` only, so an ordinary 4xx such as a chunk 404 is asked once with no backoff; the two retried 4xx codes are the exception |
| `--dry-run` | off | Log actions, including the stale sweep, audio-cache move, cleanup and persistent work; writes nothing |
| `--print-plan` | off | Print the whole plan (`PLAN files=… est_download_bytes=… est_write_bytes=… est_extra_bytes=… purge_files=… purge_bytes=… max_chunk_bytes=… scoped=…`) and exit 0 without repairing, purging or bumping anything. Under `--scan` the line also carries `scan_bytes=`. **Not** an offline mode — the plan *is* the manifest, so it still fetches. One run mode only: combining it with `--check-only` or `--purge-only` is a usage error (exit `1`); `--dry-run` still composes with it |
| `--plan-out <FILE>` | (none) | Write the per-file plan as JSON `{repair:[…],purge:[…]}`. Works with or without `--print-plan`; on its own it writes the plan of the run that then does the work (before the first mutation, so a write failure is exit `3` with nothing changed). The document is not a keep category: if it is written inside `--game-path`, the `--purge-after`/`--purge-only` re-plan in the same run deletes it as an unexpected file (`--purge-before` acts on the plan built before the document exists). Write it outside the install when combining it with a purge |
| `--output <text\|json>` | `text` | One human `key=value` line per record, or the same records as NDJSON (`report` / `progress` / `plan` / `summary` events). Stdout only; diagnostics stay on stderr |
| `--log-level <LVL>` | `info` | The **console's** verbosity: `error`/`warn`/`info`/`debug`/`trace`. `RUST_LOG` *adds* to it — it can turn up other crates, but it cannot change this program's own level |
| `--log-file-level <LVL>` | `debug` in a debug build, `info` in a release build | The **log file's** verbosity: `error`/`warn`/`info`/`debug`/`trace`. `GIRPR_LOG_FILE_LEVEL` says otherwise when the flag is absent. Separate from `--log-level` because the console is read while the run happens and the file is read afterwards |
| `--log-file <FILE>` | `logs/girpr_<timestamp>.log` beside the executable (release builds only) | Where the log file goes. `GIRPR_LOG_FILE` names one when this flag does not; the flag wins. Missing parents are created. An unopenable file is a stderr warning, never a failure |
| `--no-log-file` | off | Write no log file at all. Turns the default off in a release build, and says so explicitly in a debug build. Cannot be combined with `--log-file`: the two say opposite things about the same file. The console is unaffected |
| `--hyp-base <URL>` | production | Point the HYP API at another base (overrides `GIRPR_HYP_BASE`). Must be an absolute `http://`/`https://` URL with a host; an empty or invalid value is a usage error (exit `1`) |
| `--sophon-base <URL>` | production | Point the Sophon `getBuild` and the best-effort `getPatchBuild` stale-sweep call at another base (overrides `GIRPR_SOPHON_BASE`). Same validation as `--hyp-base` |

`--hyp-base` / `--sophon-base` redirect the **metadata calls only**. Manifest
and chunk URLs come from the `url_prefix` inside the response *bodies*, not from
the configured base, so a local mock must return bodies pointing at itself.
The same validation applies to `GIRPR_HYP_BASE` / `GIRPR_SOPHON_BASE`: a
present-but-empty, whitespace-only, non-http(s), or non-UTF-8 env value is a
usage error naming the variable, never a silent fall-back to production; an
explicit flag wins and the env var is then not consulted at all.

**`--with-persistent` — opt-in contract.** One **master flag** enables the whole
dispatcher → manifest → marker chain: the marker block (`base_res_version_hash`,
the `*_revision` files, `ChannelName`, `ScriptVersion`, `PatchDone`), the
mirrors (`res_versions_persist`, `data_versions_persist`,
`silence_data_versions_persist`) and hotfix **full-file** downloads over HTTP
(primary URL with alternate fallback, gated by size + hash). An unflagged run
stays byte-identical — same plan, same `SUMMARY`, same exit codes — and makes no
dispatcher or persistent request. A failed persistent file suppresses the marker
block and the `config.ini` bump (the version bump is always last), as does
`--purge-only`, which puts no bytes in place. With `--purge-only` the dispatcher
is still queried and the manifests are still fetched and verified, but
only as a keep input: a hotfix row under `Persistent/` is not deleted by the
cleanup, while no marker, mirror or version claim is published. Under the flag, `--check-only` has a
**narrower meaning**: "intact" includes the persistent files *and* the marker
block, so a byte-intact install with stale or missing markers is not clean.
The existing byte/file ceilings also bound persistent bytes — they cannot be
bypassed by that download path. The markers and root `pkg_version` are kept by
the purge on every run, flag or no flag. A plain purge-enabled run (no flag, hence
no dispatcher request) also reads the mirrors above from disk and keeps both
placements of every row they list, so hotfix files from an earlier run survive a
later plain cleanup; the flag remains the way to protect the *live* hotfix set.
The two delivery paths and their design are
linked from the `--with-persistent` row of the flag table above; they are stated once there.

**Manual verification (operator step, not a repository test).** With a real
install, run `--with-persistent`, copy the game directory to a second machine and
launch it **once** there, then confirm that the game neither re-verifies nor
re-downloads hotfixes (`res_revision == res_revision_eternal`, no
`*versions_remote*` or `VideoAssets/*.tmp` leftovers).

### Text values in `--output`

With `--output text`, a value is written bare — never quoted or escaped — so a
value that itself contains one of its record's own `key=` tokens is ambiguous
to a parser. Use `--output json` when a value may contain one, because the JSON
plane always carries each string value as a quoted string.

## Logging

One policy, declared directly by this binary and two dev tools (`gircap`,
`girsync`). It lives in `crates/log/` and is the only *policy* they share that
ships; `girsync-cache-json` has no direct `girpr-log` dependency and reaches the
leaf only through `girpr-cli`'s usage-error shim. It is a logic-free leaf, as is
`crates/report-core/`, which owns the ordered record container, the JSON writer
and the log-then-write emit sink used by all of them: each tool keeps its own key
order, event placement, value types, escaping and boolean spelling, so no report
format is shared.
`crates/time/` supplies the named UTC timestamp
formats used to stamp file names, ids, request logs and lock bodies: the compact
sortable stamp, two RFC 3339 spellings and chrono's default, each kept distinct
and byte-pinned; callers pass the instant, so no stamping policy crosses between
the programs. `crates/digest/` supplies hex spelling and
fixed-width digest mechanics to this binary, `gircap`
and `cache-json`, and `crates/fs-names/`, which supplies the Windows path-name and
canonical-path mechanics — device names, trailing dot/space, ASCII case fold,
forward slash and verbatim-free canonicalization — to this binary, `gircap` and
`girsync`; each caller passes its own reserved set and rule flags, so no program
rule is shared. `crates/path-shape/` supplies the lexical relative-path shape
validator to this binary and `gircap`: the component checks and their order are
shared, while each caller passes its own normalization policy and device rule
and maps a reason to its own error wording and, where it publishes one, its own
byte-stable refusal identifier. The repair's `./` cleanup spelling and the
capture's published rule IDs stay with their callers. `crates/retry/` supplies the
retry schedule factory, injectable sleep driver and policy-free attempt loop
to this binary and `gircap`; each passes its own delay, jitter and cap and
keeps its own answer classification and error wording, so neither retry
policy is shared. `crates/cli/` supplies the clap-error to usage-code mapping
to this binary, `gircap`, `girsync` and `cache-json` — help/version map to `0`
and every other error to the usage code each caller passes in — and the exit-table
generation mechanism to this binary and `gircap`: the enum/`ALL`/code/pin pattern
is shared, but each supplies its own codes, meanings and helper methods, so no
exit code or exit table is shared. It also supplies pure inclusive-range facts
for numeric CLI values to this binary, `gircap` and `girsync`: below-min/above-max/
in-range plus the offending value only, with each caller passing its own bounds
and mapping a fact to its own error wording and exit class — `bail!` here, a
`UsageError` exiting 1 in capture, and girsync's deliberate zero-refusal exiting 3
rather than clap's parse-error 2 — so no message, exit code or range constant is
shared. `crates/audio-language/` supplies the lower + `_`→`-` token
primitive and the code/display-name pairs to this binary and `gircap`;
each passes its own case-folding flavour and keeps its own alias map, `none`
sentinel and validation, so no audio policy is shared. `app/audio/` holds
this binary's audio scan-file read/write and effective-selection policy; the
repair code depends on it directly under a module alias, so an edit to repair,
report or CLI leaves it cached for the narrow test targets that link it
without this facade. `crates/proto/` supplies
the Sophon protobuf wire types to this binary and `gircap` — the messages,
their tags, the misspelled `chuncks` and opaque tag 6, and the shared
pre-decode walk counting file and chunk entries against shared caps before
either allocates a struct per entry, so both decode one byte layout; each
keeps its own decode boundary, dump format, validation and normalisation,
and words the walk's refusal in its own idiom, so no program logic is shared. `crates/chunk-identity/` supplies
the chunk-identity value types to this binary and `gircap` — an owned
digest/length key, a borrowed view that allocates nothing per comparison and a
case-insensitive parse, plus the digest-lowercasing rule a caller applies at
its own decode boundary; each keeps its own index, collision policy, first-match
order and published bytes, so no selection rule is shared. `crates/chunk-cost/`
supplies the saturating download-projection fold to this binary and `gircap` —
both callers pass one `(compressed_size, downloads)` entry per candidate chunk
and the leaf only sums the marked sizes, so the `PLAN` total, the
`SUMMARY plan_download_bytes` key and the capture's projected bytes stay one
figure; each keeps its own selection, reuse decision and published bytes.
`app/chunk-verify/` owns the chunk-verification mechanics shared by the
`--scan` pass and the in-place writer: the verdict a scan produces (including
the `modified` timestamp the reuse guard checks), the range/owner remap that
turns per-range answers into per-chunk verdicts and back, and the verify pass
that re-derives the finished file from a fresh read. Both consumers depend on
the leaf directly, so neither `file` nor `scan` owns those types and the two
remap directions cannot drift; the coarse-MTIME guard stays with the writer
because it reads the plan and the scan report together. The leaf depends only
on the wire chunk and hash/scan leaves and re-exports nothing from the binary.
`app/repair-policy/` owns the write-mode values and the one rule that
resolves them. The in-place writer, the disk estimate's injected-target seam
and the download estimate all consume that rule directly, so neither `file`
nor `scan` owns the mode decision and the two estimates cannot disagree with
the writer about which path a file takes. It re-exports nothing from the
binary and depends only on the optional clap `ValueEnum` derive.
`app/repair-plan/` owns the values the plan half decides over: the work list
(`RepairPlan`/`PlannedFile`/`Layout`), the cleanup-plan values (`PurgePlan`/
`PurgeKeys`), the path scope, and the download estimate and `SUMMARY` figures
derived from them. Putting both plans and the selector in one leaf breaks the
old `scope ↔ plan/limits` back-edge: the ceiling predicates and the `PLAN`
renderer consume the leaf directly, and the plan modules no longer import the
scope tier. The "an `--include` selected nothing" rule and its typed diagnosis
live here too; this binary keeps the usage-error mapping, the fetch, the purge
walk, the publish and every emitted byte, so no report key, wording or flag
condition moves. `RepairPlan::filter` gives a later fast-resume run a view of
the verified subset without changing the full plan, which still answers
`plan_file_count` / `plan_files=`, purge keeps and publishing; the all-in
`SUMMARY` / `PROGRESS total` is assembled in `run_units` from the dispatched unit
list. It re-exports nothing from the binary.
`crates/model/` supplies the region
identity, ids, channel tuples and base URLs to this binary and `gircap`; each
keeps its own resolve policy, override seam and URL builders, so no region
policy is shared. `crates/filter/` supplies the shared `--include`/`--exclude`
glob-filter rules to this binary and `girsync`, pinning one glob version and one
set of matching rules for both. `crates/util-path/`, `app/util-hash/` and
`crates/util-ini/` hold the low-level
containment, atomic-publish, scan/digest and config.ini mechanics. They
are separate leaves: the repair, report, fetch, audio and CLI code depend only
on the ones they use, so an edit to one leaf leaves the others cached.
`app/report/` holds this binary's run counters, record data plane, every
stdout line and the phase timer. It also owns the mutually recursive
`Summary`/`Meter`/`StoppedBy` group, so the old `report::summary` ↔
`repair::scope::ledger` cycle is inside one crate; the repair code and the
binary depend on it directly, so an edit to repair leaves it cached. It reuses
`crates/report-core/` for the ordered record container, the JSON writer and the
emit sink, and keeps this binary's event-first order, unsigned counts and 1/0
flags distinct from the other report planes.

`app/fetch/` holds this binary's HYP client, Sophon manifest fetch,
chunk streaming, manifest filter, local chunk map and attempt loop; the repair
code depends on it directly, so an edit to the repair, report or CLI leaves the
whole reqwest/zstd/prost tree cached. It reuses `crates/proto/` for the wire
types and keeps the original `chuncks` / opaque-tag-6 spellings. An interface
seam in the report plane takes scalar provenance values, so the report does not
depend on the fetch crate. `tools/capture/http/` holds gircap's own logic-free
HTTP mechanics — the reqwest transport, the retrying fetcher, the request log and
the error-body budget; gircap depends on it directly, so an edit to its
emit/blobs/manifest subsystems leaves the whole reqwest tree cached. It
owns no program policy: exit codes, tag probing, negative-probe inputs, region
resolution and artifact writing stay in gircap, behind a narrow digesting-file
trait and a fixed `User-Agent` value, so no capture logic crosses the boundary.
`tools/capture/hash/` holds gircap's own logic-free digest/zstd mechanics — the
one-pass and one-shot digests, hex spelling, the gzip rule and the bounded zstd
decode/measure helpers; gircap depends on it directly, so an edit to its
emit/blobs/manifest subsystems leaves the native zstd tree cached. It owns no
program policy: the gzip threshold, the decompressed-byte ceiling, every call
site and all artifact bytes stay in gircap, behind the shared `girpr-digest`
leaf, so no capture logic crosses the boundary. `tools/sync/cache/` holds
girsync's redb hash cache: the schema, the
positional `postcard` codec, the open/backup/publish protocol and the digest
vocabulary that codec stores. `girsync` consumes it directly under a module
alias, and the NDJSON converter names it directly too, so an
edit to a planner, command or other girsync subsystem leaves the cache and its
`redb`/`postcard`/`tempfile` tree cached; the cache wire format is pinned by
literal-byte tests. `app/fast-resume/` holds girpr's own session record in the
same mechanics — a redb `meta`/`files` schema, a `FMT_V2` postcard codec with a
literal-byte pin, two version gates, a fail-fast sidecar lock and durable
batched writes through `StateWrite`. The facade reaches it directly, so an edit
to repair, CLI or report leaves the native `redb`/`postcard` tree cached; no
CLI flag, API client or repair path crosses into the leaf.
`app/lock/` holds this binary's single-writer
run lock — the OS advisory lock at the install root and the no-follow body guard; the
repair and the lock-only integration tests depend on it directly, while the dev
tools never take it, so a repair edit leaves the lock cached. All share the
test-only scratch-directory policy in `crates/tempdir/`, whose `test_support`
holds only program-free
fixtures. The girsync-specific fixtures (option/cache/planner builders) live in
`tools/sync/test-support/` and are taken only by `girsync` itself — so a scratch directory never drags girsync
into the repair binary's or `gircap`'s test builds. girsync's own acyclic
production leaves — the rw limiter, the include/exclude filter policy, the link
classifier and the hardlink facts — live in `tools/sync/leaves/` and are taken
directly by `girsync` and its own integration tests, so an edit to a planner or
command leaves them cached; it is girsync-only and shares no program policy.
This package's integration
fixtures — the offline HYP/Sophon mock, the manifest/chunk builders and
the run-lock cleanup — live in `app/test-fixtures/`, reached through thin
shims under `tests/common/`; the crate borrows only narrow leaves, never the
repair facade, so a repair edit leaves the mock cached. The facade-coupled run
glue that builds a `RunCtx` and drives the pipeline lives in
`app/test-support/`, and gircap's independent mock lives in the gircap-only
`tools/capture/test-support/`; both are reached through thin per-binary shims so
each compiles once instead of being inlined into every test binary. None of the
shared crates carries a program's flags, exit-code values or published shapes.

- **A release build always writes a log file; a debug build writes one only when
  it is asked to.** A release build's default is
  `<exe-dir>/logs/<project>_<timestamp>.log` — `logs/girpr_….log` here. A
  debug build writes no file by default: it is the build a developer and a
  test suite run, and a file per run in a directory nobody reads is a
  directory that grows by one file per run, forever. `--no-log-file` turns the
  file off in any build.
- **Where it goes.** When a file is wanted, its path comes from `--log-file`,
  else `GIRPR_LOG_FILE`, else the default: the flag beats the environment
  because the flag was typed by the person running the tool and an environment
  variable is whatever the shell happened to export. `--no-log-file` and
  `--log-file` are mutually exclusive at the CLI: they say opposite things
  about the same file, so naming both is a usage error (exit `1`) rather than
  one of them silently winning. `--no-log-file` means no file at all in any
  build; the underlying shared log plan in `crates/log/` owns this precedence
  for callers that are not the CLI.
- **Separate levels for the console and the file.** `--log-level` is the **console's** (`info` by
  default); `--log-file-level` is the **file's** (`debug` in a debug build, `info` in
  a release build, or `GIRPR_LOG_FILE_LEVEL`). They are separate because they answer separate
  questions: the console is for the person watching the run, the file is for
  the person reading it afterwards.
- **`RUST_LOG` adds to the console; it does not replace it.** The console's
  spec is this program's own directive (`girpr=info`) with `RUST_LOG`'s
  directives in front of it, so `RUST_LOG=reqwest=debug` turns up `reqwest`
  beside the program's own events, and cannot silence the program — and cannot
  change *its* level either, because `--log-level` is what the person running
  the tool typed.
- **A log file that cannot be opened is a warning, never a failure.** A run
  must not end differently because of where it was asked to log.
- **The file is written by a background worker, not streamed in real time.**
  Its writer queues records for a worker thread, and `flush_log` drains that
  queue on every exit path the binary controls (the normal exit and the handled
  fatal/usage paths). An external `tail -f` can therefore lag by the queued
  records; the file is the durable record of the run, not a live feed, and an
  exit that skips the flush (such as `kill -9`) can lose the tail.
- The **format** is not shared: this binary writes a human-readable text log,
  meant to be read with `grep 'path=<file>'`; the dev tools write JSON
  lines, meant to be parsed.

## Testing (offline by construction)

The runner is **`cargo nextest`** — `cargo install cargo-nextest --locked`, or
the prebuilt release for the platform. Every workspace crate runs its suite
with it, and [`.config/nextest.toml`](.config/nextest.toml) holds the shared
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
# the same commands, explained in "Real bytes, real flags — and expensive" below
# optional: GIRPR_ARTIFACT_BUNDLE names one bundle explicitly
cargo build -p gircap
cargo nextest run -p girpr --run-ignored only -E 'binary(artifact_repair_bridge)'

# the hash and scan throughput measurements: #[ignore]d, print MiB/s
cargo nextest run --release -p girpr-util-hash --lib --run-ignored only -E 'test(md5_throughput)' --no-capture
cargo nextest run --release -p girpr-util-hash --lib --run-ignored only -E 'test(scan_throughput)' --no-capture
```

- **Hash and scan throughput is measured by hand, not asserted.** The ignored
  `md5::tests::md5_throughput` in `girpr-util-hash` (`app/util-hash/`) hashes a
  generated file through the same whole-file path the repair gate uses (`md5_file`
  → `md5_reader_digest`). The ignored `md5::tests::scan_throughput` in the same
  crate reads destination ranges and a source range for every chunk through
  `scan_file` and `scan_reader`, the path a repair scan takes. Both print MiB/s; run them with
  `--release`, because the debug profile measures the compiler, not the
  hasher. `GIRPR_MD5_BENCH_MIB`/`GIRPR_SCAN_BENCH_MIB` size the
  files and `GIRPR_MD5_BENCH_RUNS`/`GIRPR_SCAN_BENCH_RUNS` the
  repetitions. Under plain `cargo test` the equivalents are
  `cargo test --release -p girpr-util-hash --lib -- --ignored --nocapture --test-threads=1 md5_throughput`
  (and `scan_throughput`); `--test-threads=1` keeps concurrent tests from
  skewing the printed figure, the way nextest's `--no-capture` does.

- **One lint policy for the product and its shared policy crates.** The root
  `Cargo.toml` holds `[workspace.lints]`; `girpr`, `girpr-log` and
  `girpr-tempdir` opt in with `[lints] workspace = true`. `clippy::all` and the
  `unwrap_used`/`expect_used` pair warn; `unsafe_code` is denied with no
  exceptions. Test code may `unwrap`/`expect` — those are assertions, and the
  lint is about the paths a user runs. Nothing denies warnings at the crate
  level: CI, or the command above, is free to add `-D warnings`.

  Test allowances stay in the code. On the pinned toolchain `clippy.toml`'s
  `allow-unwrap-in-tests` and `allow-expect-in-tests` exempt only code inside a
  `#[cfg(test)]` module or a `#[test]` function. The
  shared helpers now live in library crates (`app/test-fixtures`,
  `app/test-support`, `tools/capture/test-support`), where each crate's own
  `allow` covers them; only the tiny binary-runner shim in `tests/common/mod.rs`
  is still compiled straight into every integration target, and its target-root
  `allow` covers that module tree. The library's `#[cfg_attr(test, allow(...))]`
  covers its unit tests without a second lint policy file. Re-test the options
  before moving these allowances to a config file.

- **The dev tools and their project-owned crates opt into a smaller lint subset.**
  `girsync`, `gircap` and `girsync-cache-json`, plus the crates they own (`girsync-cache`,
  `girsync-leaves`, `girsync-test-support`, `gircap-http`, `gircap-hash`,
  `gircap-test-support`), set `[lints.rust] unsafe_code = "deny"` and
  `[lints.clippy] all = "warn"` themselves instead of inheriting the workspace
  table, and the command above checks them with `-D warnings`. The `unwrap_used`/`expect_used` pair is
  deliberately absent: for a repair run a panic is a failed run, while for a
  dev tool it is a failed developer run, and those paths may assert. There is no
  `unsafe` in `tools/sync/leaves/src/hardlink.rs`: its link-count and file-identity
  facts come from the shared `girpr-fs-identity` leaf, which uses the
  `same-file`/`winapi-util` seams. No test in these crates mutates the process
  environment: spawned children get a cleared environment plus explicit pins,
  and in-process runs carry their test settings as data. The workspace's one
  deliberate `unsafe` environment setter is the fast-resume unit-test guard in
  `app/fast-resume/src/write.rs`, annotated at its item, which restores every
  variable it sets on drop.

- **`cargo nextest run` is not `cargo test`.** Nextest runs each test in its
  own process; plain `cargo test` runs the tests of a binary as concurrent
  threads in one process. **The suite is deliberately safe under both.** Do not
  rely on process isolation: scratch trees get random names, shared fixtures
  are published under a file lock, process-global test seams are thread-local
  or carried as data, spawned binaries start from a cleared environment with
  only spawn mechanics and explicit pins forwarded, and in-process runs carry
  their log and test settings on hooks and options values rather than mutating
  the process environment (the one remaining process-environment setter, a
  fast-resume unit-test guard, restores its variables on drop). Several things
  follow from the runner difference.
  - A `#[ignore]`d test is skipped unless `--run-ignored only` (or
    `--run-ignored all`) says otherwise — same rule as `cargo test -- --ignored`,
    different spelling. nextest also accepts libtest's `-- --ignored`, but the
    native flag is the one to type.
  - **`--nocapture` is `--no-capture`** — nextest's spelling. Nextest's
    `--no-capture` also runs the suite serially; `cargo test -- --nocapture`
    does **not** serialize, so use `-- --test-threads=1` when a run needs that
    property (for example the throughput measurements below). The
    `success-output` overrides in `.config/nextest.toml` that print a
    host-dependent skip line under nextest have no plain-cargo equivalent: use
    `-- --nocapture` to see those lines.
  - **Doctests are not run by nextest.** It has no doctest support at all, so
    the examples in `crates/log/src/lib.rs` and `crates/tempdir/src/lib.rs` are
    mirrored by unit tests beside them. Plain `cargo test` additionally runs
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
- **One scratch-directory policy.** A test that needs a tree of
  its own gets it from `crates/tempdir/` — a dev-dependency of `girpr`,
  `gircap` and `girsync` alike. Each tree gets a fresh random name (with a
  readable prefix and tag), so two runs — or two `cargo nextest run`
  invocations — never share a tree, and the guard removes the tree when the
  test ends however it ends. One policy, one implementation, shared by all
  projects that use it.
  Every one of those trees lives under **one** directory in the system temp
  directory: `<temp>/girpr-test/`. So a directory left behind by a killed run
  is recognisable as this project's — "whose leftover is this?" has an answer —
  and the whole of what this workspace wrote to the temp directory is one
  directory to look at.
- Binary-level e2e without code changes: set `GIRPR_HYP_BASE` / `GIRPR_SOPHON_BASE`
  env vars, or pass `--hyp-base` / `--sophon-base` (explicit > env > production;
  the binary hands `Args::into_ctx` the process environment, which resolves
  and validates the values once and stores them for `RunCtx::api_bases` — an empty, whitespace-only,
  non-http(s), or non-UTF-8 value from either source is a usage error naming
  its source, and a present flag means the env var is not consulted).
- **What the tests actually drive.** `tests/repair_offline.rs` holds the offline
  integration cases, and most of them call `repair::run(ctx)` **in-process**
  with a hand-built `RunCtx` — that exercises the library, not the flag surface.
  A few of them — the plan-print and manifest-selection cases — spawn the real
  binary through `CARGO_BIN_EXE_girpr`; the endpoint-override, `--output`
  format, scan-estimate and scoped-cleanup cases do the same from their own
  integration files. Those spawns are how the `--hyp-base` / `--sophon-base`
  precedence is pinned; they still run against the mock, not against real bytes.
  `tests/cli_contract.rs` also spawns the binary, and it never reaches the API
  at all — it is argument handling and exit codes only.
- **The repair's own decisions are on crafted fixtures.**
  `tests/repair_machinery.rs` covers each decision the repair makes
  per file — the tier, the write direction, the trim, the growth, the mode, the
  resume, and what a malformed manifest does — plus the facts the run
  reports on its data plane (the live and the settled byte figures agree,
  `local_manifest` says `ok` or `unavailable`, the scope contains the run, and
  the trace log's download records agree with the server's request log). Most
  cases drive the library in-process against the mock — `run_lib` maps each
  flag spelling onto a hand-built `RunCtx` by hand, so those spellings bypass
  clap validation — and assert on the public `Summary` record and the
  structured repair diagnostics. `--output json` rendering and flag wiring are
  pinned in `tests/cli_contract.rs`. One case still runs the **real binary**
  against the mock, because the trace log's per-chunk download records are a
  process-level artifact only a spawned binary produces.
  The fixtures are **described**, not hardcoded: `app/test-fixtures` takes a
  `FixtureSpec` — the new side, the old side and the bytes on disk — so a
  uniform shift, a mixed shift, a shrinking file, a file with a hole in its
  coverage and a path with a space in it are all a description rather than a
  builder of their own. A case costs kilobytes.
- **The replay server has its own tests, against a synthetic mini-bundle.**
  `tests/artifact_server.rs` builds a synthetic mini-bundle — recorded `getBuild`
  bodies, a carried manifest per build, a chunk blob and the recorded failure
  shapes — and drives the server over it: the surgical `url_prefix` rewrite,
  the `build_id` invariant, the request log, and the recorded not-found shapes.
  It is always on and it is quick, because the server's behaviour does not
  depend on the bundle holding real game bytes.
- **Real bytes, real flags — and expensive.** `tests/artifact_repair_bridge.rs` runs
  the built binary against a `gircap` artifact bundle replayed over loopback,
  which is what proves `--include` and `--hyp-base` / `--sophon-base` reach
  `HypClient` through the real flag-parsing path. The repair-only cross-tool
  cases drive it, each asserting the patched bytes, the exact fetch set and the
  patch's byte total. They are **`#[ignore]`d because
  they cost real binary runs over real bundle bytes**, and the suite is a
  **pre-release gate: run it by hand before any release that changes the repair
  spec, and whenever a regression in that spec is suspected**:
  ```powershell
  # optional: GIRPR_ARTIFACT_BUNDLE names one bundle explicitly
  cargo build -p gircap   # so `gircap verify` runs instead of printing a skip
  cargo nextest run -p girpr --run-ignored only -E 'binary(artifact_repair_bridge)'
  ```
  The cases share a process-wide fixture — a verified bundle and a listener
  set — and serialize against it with a run lock; under nextest each case has a
  process of its own. Each case still gets its own scratch tree and log file,
  and checkpoints the shared request log so its fetch set holds only its own
  requests. Neither `--no-capture` nor `--test-threads=1` is needed: the per-case
  `success-output` override in `.config/nextest.toml` prints each case's
  precondition and summary lines even though it passes. To reproduce one
  failure, put that case's test name in the filter of the same command.

  The `-E` expression narrows the set nextest has already selected; it does not
  add `#[ignore]`d cases to it. A command without `--run-ignored only` (or
  `all`) runs none of them, and `cargo nextest list` needs `--run-ignored only`
  (or `all`) to list them at all.
  It still *compiles* under `cargo nextest run`, so a broken bridge fails to
  build rather than failing silently. And because it only ever runs
  deliberately, a **missing prerequisite is an error**: no bundle under the
  search root (`artifacts/`, or `GIRPR_ARTIFACT_ROOT` when set; an explicit
  `GIRPR_ARTIFACT_BUNDLE` outranks both) fails the run with the command that
  would produce one, rather than passing quietly having checked nothing.
  - The spec is [`docs/05-artifact-bridge-spec.md`](docs/05-artifact-bridge-spec.md).
  - The server rewrites only the **scheme and authority** of the `url_prefix`
    inside each `getBuild` body, because manifest and chunk URLs are built from
    that body rather than from the flags. It never writes to the bundle; the
    working tree is a scratch copy, and `gircap verify` must still pass
    afterwards.
  - **What it claims, and only that:** `girpr`'s output is identical to what
    another repair tool computes. The assertions per capture — the patched
    file's bytes are the reference bytes, the chunks asked for are exactly the
    chunks the patch says must be fetched (and none of the ones it says can be
    reused), and the byte total is the patch's byte total — plus the run's
    preconditions: exit `0`, `local_manifest` did not come back `unavailable` (a
    run with no local manifest still exits `0`, downloads everything, and is the
    failure mode byte counts alone will not catch), `scoped=1` and
    `config_bumped=0`.
  - **Everything else about `girpr` is tested elsewhere**, on fixtures where the
    answer is exact and the cost is nothing: the tier, the direction, the trim
    and the rest are in `tests/repair_machinery.rs`.
- Mock shapes mirror live `hk4e_global` responses: same wrappers,
  node names, int-or-string sizes, `url_prefix + "/" + id` joining. `getBuild?tag=<unknown>`
  returns `retcode -202` to exercise the local-build fallback.
- Fixture: fixed bytes (`build_fixture`), plus a
  **moved** fixture (`build_moved_fixture`) whose old file has a different
  chunk layout from the new one — the case where the bytes have to move
  *inside* the file. Chunk fetches are logged (`mock.chunk_hits()`) so
  reuse/resume tests assert exact download sets.
- Unit tests sit next to the code they cover, in per-module `mod tests` blocks: pure
  phases only (plan, purge classification, audio scan file, `config.ini`, URL and
  query building, REPORT/SUMMARY formatting, flag validation, manifest filter,
  local chunk map).
- `tests/cli_contract.rs` runs the built binary to pin the process-level contract
  (every arg error → `1`, `--help` → `0`); it never touches a game directory.
- To add a case: extend `MockOpts` (deprecated list, audio dirs) or describe a
  new fixture, then write one `#[tokio::test]` calling `repair::run` and
  asserting `(summary, exit code)` + on-disk state. Use `jobs=1` when asserting
  chunk order.

## How it keeps disk usage low

1. **In-place repair (the default).** A repair writes only the bytes that are wrong, at the
   offsets they belong at, into the file itself. The peak extra disk is the file's
   **growth**, not its size — so a same-size repair needs **0** extra bytes.
2. Files-cleanup (`--purge-before`/`--purge-after`): delete everything not in the live manifest.
3. Skip intact files (size + full MD5): 0 bytes for healthy files.
4. Chunk-level repair: only missing/corrupt chunks fetched; unchanged chunks kept in place, or
   copied from a verified local slice (hash-gated, network fallback).
5. **Resume by verification**: an interrupted run leaves a file that fails the same check, and
   the next run finds the chunks that are already right and rewrites only the rest. No
   `_tmp` artefact, no blob store, no zip staging.
6. Post-phase: deprecated files, audio cache→res move, optional purge, `config.ini` bump.

**The write modes — and how each spends disk:**

| mode | how the file is written | peak extra disk | the property it gives you |
|---|---|---|---|
| `inplace` (default) | the wrong bytes are written into the file, at the offsets they belong at | the file's **growth** (0 for a same-size repair) | the least disk and the least writing, and a rerun that re-verifies and continues |
| `temp` (`--repair-mode temp`) | the repair is assembled in `{path}_tmp` and swapped over the target with an atomic rename | the whole file | **the target file is never modified** — a repair that fails leaves it exactly as it was, and the swap is atomic |
| `discard` (`--repair-mode discard`) | the target is deleted and written from scratch | the file's **growth** (0 when the target is already full size), never a second copy | a file with nothing reusable in it, written without asking the network twice |

The whole-file MD5 is the gate in every mode, `config.ini` advances only when every planned
file verified, and `--scan` reports the exact figures before any of it starts. The two modes
also resume differently, and each in the way that suits it: the in-place path finds the
chunks that are already right and rewrites only the rest, so it has no artefact to resume
from and cannot inherit a corrupt prefix; the temp mode keeps the completed `*_tmp` prefix
and continues it.

v1 gap: expected set = latest Sophon manifest paths plus the dispatcher
persistent paths (live under `--with-persistent`, mirrored rows on a plain
purge run — see `--with-persistent` above), with no SDK/WPF/plugin zips
(the game launches without them), plus the verification-state markers and
root `pkg_version` kept for every run. Chunk-repair only: no hdiff,
no 7z legacy path, no predownload, no speed limiter. Reruns are idempotent
(intact skipped, partial files finished by verification, final MD5 re-verified).
