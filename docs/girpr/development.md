# girpr development

Developer/agent companion to the [`girpr` operator manual](../../README.md). This document owns the entry-point map and the testing mechanics that used to sit in the manual's developer section. Machine-contract semantics live in [machine contracts](machine-contracts.md); the fast-resume record format lives in [fast resume](fast-resume.md). The workspace document index is [`docs/README.md`](../README.md).

## Orientation

`src/main.rs` is a thin shim (parse → tracing → runtime → run → `SUMMARY` →
flush → exit). All behavior is in the library; `src/repair/mod.rs::run` is the
pipeline coordinator and holds no logic beyond phase order and the exit-code
contract.

The repair-spec series describes the whole-install patcher and is unaffected by the scope-limitations tier: a flag list and a byte ceiling are not a change to the repair algorithm. [Scope limitations](scope-limitations.md) names every `girpr` site a path scope has to reach.

## Entry points

**Entry points.** This table is an index of module boundaries, not a count or
a contract: find a symbol with a targeted search (name the file or module and
the symbol) and read the owning crate for its current surface. No symbol list
is maintained here, because lookup is the method. Scope: the `girpr` facade
modules and their leaves, the shared leaves they consume directly, the dev
tools' split-out leaves, and the test roots. The dev-tool roots
(`tools/sync/`, `tools/capture/`) are not rows: their own READMEs and crate
docs hold their module maps, and only their split-out leaves appear here.
Phase glue — how the plan and execute halves sequence the phases and hand
work between them — is diagrammed in the repair-flow atlas
([`repair-flow.md`](repair-flow.md), the "`plan_phase` in full" and
"`execute_phase` in full" diagrams); this table names the modules those
diagrams connect.

| File | Owns |
|---|---|
| `src/main.rs` | shim: `Args::try_parse` → `init_tracing` → runtime → `repair::run` → `SUMMARY` → `flush_log` → `exit` |
| `src/lib.rs` | module map + re-exports |
| `src/cli.rs` | clap `Args`, audio-lang normalization, flag validation |
| `src/config.rs` | validated run config (scope, limits, repair mode value from `app/repair-policy/`); failure carrying the exit code |
| `src/logging.rs` | console layer + file layer, over the shared log policy |
| `crates/log/` | the shared log policy: log file path, log levels, env vars |
| `crates/cli/` | the shared CLI mechanics: the clap-error to usage-code decision, the exit-table generation macro, the global flag declarations and the inclusive-range check; each program keeps its own exit codes, help text and process boundary |
| `crates/time/` | the named UTC timestamp formats shared by the byte contracts: the compact sortable stamp, the RFC 3339 spellings and chrono's default, each with its own pinned spelling; no program policy |
| `crates/digest/` | the shared mechanics at the digest/text boundary: hex spelling, the fixed-width `Md5`/`Sha256` newtypes, xxhash64 spelling and parsing, and the restartable streaming sink; what a digest means stays with each program |
| `app/lock/` | the single-writer run lock at the install root and the no-follow body guard; used by the repair and its lock-only test targets, never by the dev tools |
| `crates/fs-identity/` | the shared file-identity and link-count facts: which file a path or handle is, how many names it has, and the exact nanosecond fold of a file time; each caller keeps its own fail-closed policy and path-read rule |
| `app/audio/` | the audio scan-file read/write and effective-selection boundary; an acyclic leaf the repair depends on directly and its own narrow tests link without the facade |
| `crates/audio-language/` | the shared audio-token fold and display-name ordering mechanics: the lower + `_`→`-` spelling and the code/display-name table, with the case-folding flavour and the caller's alias map, `none` sentinel and validation passed in |
| `crates/tempdir/` | the shared scratch-directory policy: a name nothing collides with, a tree removed with the test; program-free test fixtures live in its `test_support` |
| `tools/sync/test-support/` | the girsync-owned test fixtures (option/cache/planner builders) shared by `girsync`; keeps `crates/tempdir/` girsync-free |
| `tools/sync/cache/` | the redb-backed hash cache, its positional `postcard` byte codec and the digest vocabulary the codec pins; consumed directly by `girsync` and `girsync-cache-json`, so an edit elsewhere leaves the cache and its native dependency tree cached |
| `app/fast-resume/` | girpr's acyclic redb/postcard session-record leaf: file names, schema and version gates, the wire codec, the sidecar lock and batched writes; reached directly by the facade and the purge keep set, so a facade edit leaves `redb` and `postcard` cached |
| `app/staging/` | the content-addressed chunk-staging blob store leaf: marker, blob paths/shard grammar, best-effort enumeration, gated-temp publish, corrupt-unlink, temp sweep and the path-overlap predicate; no fetching, decoding or exit-code policy (the facade's `staging_exec` fetches and gates, and maps its errors) |
| `crates/redb-batch/` | the redb storage mechanics below the fast-resume record and the girsync cache: batched commits on count/bytes/time, the marked postcard row framing and the sidecar lock; each record keeps its schema, tables and error wording |
| `tools/sync/cache-names/` (`girsync-cache-names`) | the one `girpr-cache*` file-name reservation girsync owns: one prefix and the predicates that recognise it, used by girsync's production code and its test fixtures, with the Windows-only ASCII case fold kept here so the name has one spelling |
| `tools/sync/cache-json/` | the standalone cache ⇄ NDJSON converter (`cache-json`): one meta line then one line per row, current schema only, with atomic cache replacement on import; reaches the cache crate directly, not through girsync's facade |
| `tools/sync/leaves/` | girsync's acyclic production leaves (rw limiter, include/exclude filter policy, link classifier, hardlink facts, progress heartbeat), consumed directly by `girsync` and its own integration tests so a high-level edit leaves them cached; no program policy is shared through it |
| `app/test-fixtures/` | the facade-free offline HYP/Sophon mock, the distinct artifact-bundle replay server, and fixture builders for this package's integration binaries; reached through thin per-consumer shims so the mechanics compile once |
| `app/test-http/` | the test-only axum mechanics for girpr's route origin in `src/test_origin.rs`: ephemeral loopback bind, a `Drop`-safe stop signal and an in-flight gate, with the caller injecting its own router, statuses and reply policy; the capture mock and the artifact replay fixture use different mechanics and do not consume it |
| `crates/loopback-mock/` | the shared wiremock-backed loopback test server: canned reply order, invocation count and request journal, with the listener, HTTP parsing and shutdown owned by the library; each caller keeps its own status/header scripting and journal assertions |
| `app/test-support/` | the small facade-coupled run glue (RunCtx construction, pipeline driver, counter reader) shared by this package's integration binaries; a test-only inversion reached through the thin `tests/common/` shim so it compiles once |
| `tools/capture/test-support/` | the gircap-only dev library holding the self-contained offline capture mock and fixture builders, reached through the thin `tools/capture/tests/common/mod.rs` shim so they compile once; depends on gircap's public seams and nothing from the repair binary |
| `tools/capture/http/` | the gircap-owned logic-free HTTP mechanics: the reqwest transport, the retrying fetcher, the request log and the error-body budget, consumed directly by gircap so an edit to emit/blobs/manifest leaves the native tree cached; no program policy crosses the boundary |
| `tools/capture/hash/` | the gircap-owned logic-free digest/zstd mechanics: one-pass and one-shot digests, hex spelling, the gzip rule and bounded zstd decode/measure, consumed directly by gircap so an edit to emit/blobs/manifest leaves the native zstd tree cached; no program policy crosses the boundary |
| `app/report/` | run counters, the report-owned runtime ledger (`Meter`/`StoppedBy`) the hard stops read, every stdout line of the contract, the phase timer, and the saturating atomic counter mechanics its tallies charge through (crate-internal `counter` module: plain add, ceiling-bound charge and saturation-aware refund); consumed directly by the binary and the facade |
| `crates/report-core/` | the mechanics below the three report planes: an ordered field-list record container, the ordered-JSON writer and a log-then-write line sink, plus the `--output` value and a test-only key-order scanner; no field, value, flag or program policy crosses the boundary |
| `src/biz.rs` | re-export of `girpr-model`'s region identity as `Biz`; the ids, channel tuples and base URLs live in `crates/model/` |
| `crates/model/` | the shared region values: the three regions, their launcher and game ids, channel tuples and base URLs as a const table; each program keeps its own resolve policy and request construction (this binary's flag type re-exports `Region` as `Biz` in `src/biz.rs`) |
| `app/fetch/` (`hyp`) | HYP + Sophon JSON APIs |
| `app/fetch/` (`sophon`) | chunk-manifest protobuf, fetch+verify+parse, manifest filter, local chunk map and old-file identities; the `ChunkFetch` compressed tap (staging capture) and `decode_staged_chunk` (store decode) live in `sophon/stream.rs` beside the streamed download they mirror |
| `crates/proto/` | the shared Sophon protobuf wire types for chunk and patch manifests plus the pre-decode entry-count walk over their encoded bytes; each program keeps its own decode boundary, validation and dump format |
| `app/dispatch/` | the Collapse dispatcher query in one acyclic leaf: release-metadata unwrap into key and seed, `query_cur_region` building, PKCS#1 decryption and protobuf decode into the typed dispatch value; transport is injected and manifest fetching stays with the caller |
| `crates/hyp-wire/` | the shared HYP/Sophon JSON wire values both programs decode: the request identity, the response envelope, the number-or-string fields and the terminal-retcode rule; no client, retry loop, exit code or artifact format crosses the boundary |
| `crates/request-url/` | the shared request-URL grammar: percent-encoding of query values, literal `key=value` append and rewrite, and CDN path-segment append; it picks no endpoint, base, language or channel tuple — those stay at each call site |
| `crates/chunk-identity/` | the shared chunk-identity value types: a digest-bytes/length key and a borrowed `(digest hex, length)` view, the case-insensitive parse and the lowercase-normalisation rule; no index, collision policy, first-match order or published bytes |
| `crates/chunk-cost/` | the shared saturating download-projection fold: Σ compressed_size over the chunks a caller marks as downloads, clamping negative declarations; the caller supplies the selection, the leaf holds no reuse, identity or published-byte policy |
| `crates/chunk-layout/` | the shared half-open byte ranges and chunk-tiling cursor: range well-formedness, gapless tiling and neighbour gap/overlap, with typed problems for callers to diagnose; no diagnostic wording, file-size policy or write decision crosses the boundary |
| `crates/filter/` | the shared `--include`/`--exclude` glob rules: `/`-separated matching with the case mode and the backslash meaning passed in by each caller, which keeps only its own scope policy on top |
| `crates/retry/` | the shared retry schedule factory, injectable sleep driver and policy-free async attempt loop over them: delay, jitter and cap are each caller's parameter, and which answers are transient and how errors are worded stay with each caller; the loop owns the attempt budget, first/last-attempt wait rule, immediate stop on a fatal answer and retention of the last error |
| `crates/async-join/` | the shared indexed bounded async-join window and panic-payload recovery: results restored to their input slots and a caught panic's own message pulled out, with the task label, fallback wording and failure policy supplied by each caller |
| `app/chunk-verify/` | the chunk-verification leaf: the verdict a scan produces, the range/owner remap the scan and the in-place writer share, the verify pass that re-derives the finished file from a fresh read, and a whole-file presence → length → digest gate over injected probes; no scan-planning policy, write-direction decision or published bytes, and the coarse-MTIME reuse guard stays with the writer |
| `app/repair-policy/` | the write-mode values and the one resolve rule: the requested mode, the decided mode, and the path/injected-target decision shared by the writer, the disk estimate and the download estimate; an acyclic leaf that re-exports nothing from the binary |
| `app/repair-plan/` | the repair-plan values and their pure decisions: work list, cleanup-plan values, path scope and the fast-resume filtered plan view in one acyclic leaf so the scope tier consumes both plans without a back-edge; the facade keeps the fetch, walk, publish and byte-emitting policies |
| `app/hdiffpatch/` | girpr's internal HDIFF13 slice leaf: header, shared-stream section and RLE mechanics with the panic-free hostile-input refusals, behind `apply` (existing internals exposed `pub` workspace-internally, signatures and semantics unchanged, no stability promise); no girpr policy — eligibility, digest gates, write ceilings and publish stay with the repair executor, and it is std-only with no dependencies |
| `app/persistent-plan/` | the persistent-directory plan values and pure decisions: NDJSON row parsing, suffix-to-folder placement, the force-persistent rule, CDN URL assembly, the digest gate choice and the marker bytes; no socket, write or exit-code policy |
| `src/repair/mod.rs` | phase coordinator: plan, then assert, then execute; exit-code contract; session prepare/roll call sites |
| `src/repair/plan.rs` | the plan half: decide everything, touch nothing — metadata, manifests, plan build, purge plan, stale-sweep list, scope/scan/ceiling refusals |
| `src/repair/execute.rs` | the execute half: everything that may touch the disk, entered only with a completed plan; lock, sweep, purge-before, the unit window and post-phase order |
| `src/repair/persistent.rs` | the plan half's persistent decisions: dispatcher query, manifest fetch/verify, plan and guards; inert unless `--with-persistent`, writes nothing |
| `src/repair/persistent_exec.rs` | the execute half of `--with-persistent`: prerequisites and hotfix full-file bytes; publishes no marker or mirror (the post phase does) |
| `src/repair/staging_exec.rs` | fetch-to-store mechanics shared by `--stage-only` and the best-effort pre-stage pass: reserve/settle on the live download meter, compressed-tap fetch into a claimed temp, decoded size+MD5 gates, atomic publish; consumed from `execute_phase` after the game lock (+ store prepare) |
| `src/repair/diagnostics.rs` | structured in-process repair diagnostics recorded as plain values for the test seam; a shipped run writes to it and never reads it |
| `src/repair/phases/mod.rs` | the phase list header: metadata → manifests → plan → check → post; no phase imports another phase |
| `src/repair/phases/metadata.rs` | local state + server metadata |
| `src/repair/phases/manifest.rs` | manifest fetch + local chunk-reuse map; the map's alias lives in `app/repair-plan/` |
| `src/repair/purge.rs` | Collapse files-cleanup: plan + apply; consumes the plan values from `app/repair-plan/` |
| `src/repair/jobs.rs` | production entry for repair and check: one `--jobs`-bounded unit window, one progress ticker; dispatches persistent-asset and base-file units for repair, base-file checks and per-item persistent checks for check |
| `src/repair/phases/check.rs` | `--check-only` verification leaves, driven by `jobs::run_units`; the whole-plan driver is a test helper |
| `src/repair/file/mod.rs` | per-file repair leaf: in-place patch, the temp mode, reuse vs download; consumes the mode from `app/repair-policy/`; the whole-plan driver is a test helper |
| `src/repair/file/mode.rs` | file-open helpers for the in-place path; a target that cannot be opened for writing falls back to the temp way |
| `src/repair/file/inplace.rs` (+ `verify`/`window`) | the in-place path: open, scan, stage, patch; `verify` is the verify/redo tail, `window` the bounded download window |
| `src/repair/file/temp.rs` (+ `sink`/`reuse_slice`) | the temp path: assemble in `{path}.tmp`, rename over the target; `sink` is the shared streamed-chunk download **and the staging consume seam** (`write_downloaded_chunk` tries a gated staged blob before reserving any download), `reuse_slice` same-file slice reuse |
| `src/repair/reuse.rs` | the salvage order: which source survives, in which direction; `salvage_order_refs` is the borrowed production entry point, `salvage_order` is the test-only owned form |
| `src/repair/scan.rs` | the `--scan` pass: the plan's exact numbers; consumes the verdict and remap from `app/chunk-verify/` and the filtered plan from `app/repair-plan/` |
| `src/repair/session.rs` + `src/repair/session/{gate,identity,observations,recorder}.rs` | facade-side fast resume split across the facade and its submodules: record prepare/validation and the store in the facade, live-identity comparison in `identity`, plan-phase observations in `observations`, the stat guard in `gate` and the verified-row recorder in `recorder` |
| `src/repair/phases/post.rs` | deprecated/audio/`config.ini` + cleanup-after |
| `src/repair/phases/post/audio_move.rs` | the audio-cache move: relocate cached audio files into the res tree, best-effort on the blocking pool |
| `src/repair/phases/post/purge_after.rs` | the post-repair purge pass and its blocking-pool spawns; refreshes the purge walk facts on `SUMMARY` |
| `src/repair/phases/post/stale_sweep.rs` | the stale sweep: delete deprecated paths no live manifest carries, charged to `--max-delete-bytes` on its own total |
| `src/repair/scope/mod.rs` | scope-of-work facade: the ceiling tier; the path-scope value lives in `app/repair-plan/` |
| `src/repair/scope/limits.rs` | the pre-flight ceiling predicates over the two plan values (pure) |
| `src/repair/scope/report.rs` | the `PLAN` line + the `--plan-out` JSON document |
| `src/repair/scope/ledger.rs` | thin alias over the report-owned ledger (`app/report/src/ledger.rs`), so repair keeps its existing paths |
| `crates/util-path/` | server-path containment, atomic publish, bounded whole-file local reads and streamed file comparisons, the one-file read-only clearing sequence and the shared junction/symlink fixtures |
| `crates/path-shape/` | the shared lexical relative-path shape validator: component checks and their order only, with each caller's normalization and device rule and its own mapping from reasons to wording and byte-stable identifiers |
| `crates/fs-names/` | the shared Windows path-name mechanics, parameterised by the caller's rule: reserved device names, trailing dot/space, ASCII case fold and separator spelling; the leaf chooses no program's rule |
| `app/util-hash/` | MD5 and the one-read scan |
| `app/util-io/` | the bounded byte-I/O mechanics both repair writers share: piece-wise bounded copy, in-file copy and hole zero-fill, plus a reserved-capacity bounded read; the ceiling checks, byte accounting and each path's short/read-failed/done vocabulary stay at the call sites |
| `crates/util-ini/` | `config.ini`, ignore/blacklist files and the pure `game_version` line scan whose selection and section rule the caller passes in |
| `app/line-reader/` | the line mechanics girpr's audio, config, descriptor and manifest readers use: one optional leading BOM, 1-based physical line numbers and blank-line skipping; BOM-only meaning, key shape, malformed-line handling and error wording stay at each caller |
| `tests/repair.rs` | the repair `[[test]]` root. `Cargo.toml` sets `autotests = false`, so the sibling files are `#[path]` modules of this root, not separate binaries: `repair_machinery` (per-file decisions on crafted fixtures), `repair_offline` (offline e2e on the mock API), `repair_plan`, `repair_scan`, `repair_scope`, `repair_limits`, `repair_purge`, `repair_writer`, `repair_persistent`, `repair_staging` (staging store, `--update` trust operation and predownload stage target against the mock), plus `common` |
| `tests/contracts.rs` | the process-contract `[[test]]` root; modules `cli_contract` (arg handling + exit codes), `process`, `run_lock`, `artifact_server` (the replay server's route families, against a synthetic mini-bundle), plus `common` |
| `tests/fast_resume.rs` | the fast-resume offline `[[test]]` root against the local mock: record write, reuse and skip, unflagged discard, mismatch and roll handling, partial runs and purge keeps |
| `tests/repair_post.rs` | the post-phase `[[test]]` root (module `common`) |
| `tests/artifact_repair_bridge.rs` | `#[ignore]`d e2e `[[test]]` root against a real `gircap` bundle (`docs/girpr/artifact-bridge.md`); modules `bundle` and `common` |
| `tests/artifact_repair_bridge/bundle.rs` | the bundle's records: the matrix and the patchmaps |
| `app/test-fixtures/src/artifact_server.rs` | the loopback replay server, a module distinct from the offline mock and reached through one-line `use` shims |
| `src/repair/test_support.rs` | test-only helpers shared by the repair unit tests (log capture over the shared `girpr_log` test support) |
| `tests/common/mod.rs` | thin shims over the shared test libraries, declared by every root |

## Action graph

One `repair::run(ctx)` is two halves: a read-only plan half, then a
write-capable execute half. The whole-run diagram — both halves and every
stage between them — is owned by the repair-flow atlas
([`repair-flow.md`](repair-flow.md), "The whole run in one picture:
two halves, all stages"); the "`plan_phase` in full" and "`execute_phase`
in full" diagrams there detail the phase glue this document's entry-point
table names, and its per-file diagram details one base-file unit. This
document does not restate the graph.

## Build checks and workspace hygiene

Commands in this document run from the repository root.

Compiler checks cover the whole workspace on stable. The clippy pass is the
all-targets pass: clippy type-checks every target the way `cargo check` does,
with the lint driver in place of rustc, so a separate all-targets `cargo check`
would repeat the same targets and features under a second driver. It runs
without `--all-features`, on the feature set the workspace's own dependency
edges select: the features shipped binaries link, enabled by ordinary
dependencies (the `clap` derives on the flag value types, the log crate's
`json` formatter), and the test-support features enabled by dev-dependencies
(the log capture helpers, the fetch crate's hand-built reuse entries). A test
build enables those test-support features the same way, so this pass checks
the code the test gate links, not a combination nothing links.

One all-features compile remains, scoped to libraries and binaries. It
type-checks shipped targets with every feature enabled at once, so a
combination no dependency edge selects — every feature on at once, or a
future feature nothing enables yet — cannot break shipped code unnoticed.
Test targets are not recompiled under that combination: nothing runs them
with it, and the all-targets clippy pass already checks them under the
features their builds select. The hand-only, `#[ignore]`d `bundle_shapes`
cases live in `tools/capture/manual-tests/`, a standalone package that is not
a workspace member: neither gate compile can reach that target, so the gate
never compiles or links it. The nextest gate runs every workspace test.

```powershell
cargo clippy --workspace --all-targets
cargo check --workspace --lib --bins --all-features
cargo nextest run --workspace
pwsh -File tests/scripts/clean-target-copies.ps1
```

The last line is the cleanup step described under **Cleaning up
`target/`** below: it runs only after the gate commands above have
exited, so sequencing keeps it between sessions rather than concurrent
with a build, test or debugger.

The hand-only `bundle_shapes` cases are run explicitly from the repository
root with:

```powershell
cargo build -p gircap --bin gircap
cargo nextest run --manifest-path tools/capture/manual-tests/Cargo.toml --run-ignored only
```

**Standalone packages build into the shared `target/`.** The bench
package, the hand-run shape checks above and the I/O profiler tools are
separate workspace roots, so no workspace command compiles them; sharing
a target directory does not change that. The repository
[`.cargo/config.toml`](../../.cargo/config.toml) points `build.target-dir`
at the repository `target/`, and Cargo discovers that config from the
repository root and every directory under it, so a standalone run reuses
dependency artifacts already built there instead of maintaining a private
target tree of its own. An explicit `--target-dir` or `CARGO_TARGET_DIR`
still wins — the I/O profiler's named target subdirectories under
`target/io-profile/` rely on that, and a config closer to the launch
directory (the profiler tools' own) overrides the root entry. Run these
commands from the repository root: launching Cargo from outside the tree
bypasses the config and recreates a private target. Two profile
consequences follow. The bench package already carries the bench profile
in its own manifest, and that remains the profile its build uses. The
shape-check package carries the workspace test-profile settings in its
own manifest for the same reason: a standalone root otherwise falls back
to Cargo's defaults, whose fingerprints match nothing the workspace
built. Finally, a plain `cargo clean` launched inside a standalone
package would clear the whole shared `target/`; use
`cargo clean -p <package>` there. The workspace-root cleanup below is
unaffected.

**Cleaning up `target/`.** Every source edit leaves another hash-named
directory under `target/debug/build/<package>/<hash>/out/` with a copy of the
dev-profile binary and its PDB; neither Cargo nor nextest collects the older
ones. On a disk-bound workflow those copies grow without bound, and a single
full-debug PDB is hundreds of megabytes (the dev profile now emits line tables
only, so new copies are much smaller). The cleanup is the final step of
the gate above, so a completed gate bounds the growth at the newest pair
for each binary name within a package; run it only after that gate's
commands have exited, between build sessions rather than while a build,
test or debugger is using the copies. Outside a gate run, the same
command is the standalone between-session cleanup:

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

# the artifact bridge: #[ignore]d, needs a bundle (docs/girpr/artifact-bridge.md); a pre-release run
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
  [`docs/girpr/artifact-bridge.md`](artifact-bridge.md)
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
