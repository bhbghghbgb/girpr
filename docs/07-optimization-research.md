# 07 — Optimization research

Standalone research pass over this checkout (HEAD `569c1e4862a402598e8a82a230d7b413b82ac29d`,
branch `main`). Every finding carries file:line evidence from this checkout, the benefit it
enables, and its behavior-change risk. Negative findings (§5) record areas already optimized
or already compact so a later pass does not re-land or churn them.

## 0. Assumptions and method

- Host assumptions (from the task, not measured here): Windows/MSVC x86_64
  (`.cargo/config.toml:6-7`), 4-core host, project and `target/` on an HDD under `E:\`.
  HDD seek/transfer costs therefore dominate CPU costs for file-touching findings;
  recommendations that trade syscall/CPU for fewer or larger disk operations are rated
  accordingly. Pin: `rustc`/`cargo` 1.100.1 (`rust-toolchain.toml:5`).
- No timing was measured in this pass. Evidence is static: source arithmetic on call
  counts, `cargo metadata --locked` / `cargo tree --locked` graph counts, and line counts
  from a scripted pass over tracked files (405 `.rs` files / 220,941 lines incl. blanks;
  59,706 lines starting with `//`; 54 `Cargo.toml` including non-workspace standalone
  packages; 43 `.md` files / 14,462 lines). Magnitudes are labeled as estimates.
- The built `girpr` binary was **not** run in this pass. Graph queries used
  `cargo metadata`/`cargo tree` with `--locked` only; `git status` was clean before and
  after. Any future probe must use a fresh temp directory as `--game-path`, never the
  repo root.
- Behavior changes are in-scope for the implementing pass (per tasking): findings flag
  where output text, exit codes, durability, or test-only semantics would change.
  Pinned tests are not treated as a blocker.
- "Saving" estimates for docs findings are maintainability/review-diff, not speed:
  manifest and Markdown comments cost no compile time, and `///`/`//!` text is stripped
  before codegen, so trimming code docs does not measurably speed normal builds.

Top opportunities by expected value: R1 (persistent hotfix re-reads), T1 (30 s girsync
gate test), T2 (girsync/gircap test-binary grouping), B1 (reqwest default features /
aws-lc), B2 (prost-build codegen at build time), R4 (default concurrency product on HDD).

---

## 1. Runtime findings

### R1. Persistent hotfix path reads/hashes a file up to 4× and writes it 2×

- **Evidence:** `src/repair/persistent_exec.rs:80` asks `hotfix_is_intact` before
  reserving; `app/fetch/src/persistent.rs:903` asks again inside `download_hotfix`;
  both go through `observe_file` (`app/fetch/src/persistent.rs:743-750`), which always computes
  MD5 **and** XXH64 (`DIGEST_ALGOS` at `app/fetch/src/persistent.rs:73-75`, comment there admits
  "the other one available for the re-read report"), although only the preferred
  digest gates (`app/persistent-plan/src/digest.rs:99-114`: XXH64 if `row.hash`
  present, else MD5). After download, publish copies the fetched temp into the atomic
  publisher's second temp (`app/fetch/src/persistent.rs:842-846`, `io::copy`), then
  `verify_path` re-reads and re-hashes the published file (`app/fetch/src/persistent.rs:857`).
  For a present-but-corrupt asset that is ≈2 wasted full reads (both intact checks,
  each dual-hash) + download write + copy read/write + verification re-read:
  ~4 reads / 2 writes of file size *S*. The fetched temp already sits in the target's
  parent (`app/fetch/src/persistent.rs:909-917`), and the codebase's own audio-move precedents
  publish a kept temp by rename (`src/repair/phases/post/audio_move.rs:127` area).
- **Benefit:** disk IO −1 read and −1 write per repaired asset; CPU −MD5 pass on
  XXH64 rows and −one full dual-hash set on corrupt-present assets. Largest absolute
  runtime saving found.
- **Risk:** Medium. Publishing the fetched temp directly must preserve the
  charge/refund hook ordering (`app/fetch/src/persistent.rs:786-852`) and Windows
  replace-existing semantics; dropping one intact check must not let an intact file
  trip `--max-download-bytes` (the reservation ordering at
  `src/repair/persistent_exec.rs:91-97` is why the first check exists).
  Confidence: High.

### R2. Downloaded chunks write to a raw `File` in ≤32 KiB pieces, charging an atomic per piece

- **Evidence:** `src/repair/file/temp/sink.rs:54-65` — `ChunkFileSink::write` does a
  `reserve_write` atomic plus `write_all` straight to the `File` for every piece.
  Pieces arrive from the zstd stream decoder whose write-side buffer is 32 KiB
  (`app/fetch/src/sophon/stream.rs:1614-1617`, test comment; producer loop at
  `app/fetch/src/sophon/stream.rs:1092`). The hotfix stream does the same per network piece
  (`app/fetch/src/persistent.rs:724`). No `BufWriter` exists on any download path
  (the only product `BufWriter` is the 8 KiB default in
  `crates/util-path/src/atomic.rs:191`, for small artifacts). By contrast the reuse
  copy path already moves 512 KiB pieces (`app/util-io/src/lib.rs:20`).
- **Benefit:** up to ~16× fewer write syscalls (and ceiling charges can stay) over
  tens of GiB downloaded; mostly CPU/syscall on this host since the page cache
  coalesces the disk side — noticeable, not HDD-transfer-bound.
- **Risk:** Low–medium: flush-before-seek on `restart()` (`src/repair/file/temp/sink.rs:73-80`) and on
  `flush()` (`src/repair/file/temp/sink.rs:67-69`) must be exact; write errors then surface at flush
  points rather than at the piece that failed.
  Confidence: High (behavior), Medium (size).

### R3. Compare/copy helpers stream in 8 KiB pieces, including GiB-scale AV moves

- **Evidence:** `crates/util-path/src/bounded.rs:25` sets `PIECE = 8 * 1024`, used by
  `read_capped_from` (`crates/util-path/src/bounded.rs:74-96`), `file_equals_bytes` (`:114-131`) and
  `readers_equal` with two stack arrays (`:146-162`). The atomic publisher wraps
  every publish in a default 8 KiB `BufWriter` (`crates/util-path/src/atomic.rs:191`).
  The stranded-AV/prerequisite move compares then copies through both 8 KiB layers
  (`src/repair/persistent_exec.rs:480-491`: `files_equal` + `io::copy` inside
  `write_atomic_with`) — `io::copy` itself reads in 8 KiB chunks. (The audio-move
  fallback is exempt: `std::fs::copy` at `src/repair/phases/post/audio_move.rs:220` uses OS copy facilities.)
  Note there are two unrelated `PIECE` constants: this 8 KiB one and the 512 KiB
  copy piece in `app/util-io/src/lib.rs:20`.
- **Benefit:** 128–512 KiB heap buffers (stack arrays are the constraint) cut
  read/write operations up to ~64× on GiB-scale compare/copy paths; negligible
  elsewhere. The compare already early-exits on first difference.
- **Risk:** Low. Confidence: High.

### R4. Default concurrency product is 16 in-flight writes — hostile on the stated HDD host

- **Evidence:** `src/cli.rs:26` `DEFAULT_JOBS = 4`; `src/repair/file/mod.rs:119`
  `CHUNK_FETCH_WINDOW = 4`. The window applies only to disjoint staged in-place
  layouts (`file/mod.rs:110-118`), but the product reaches 16 concurrent writers at
  scattered offsets. The help text itself warns to size the product on HDD
  (`src/cli.rs:42-50`, `:73-79`: "Keep 4 on HDD … writes across files multiply").
- **Benefit:** potentially large wall-clock effect on HDD download-heavy repairs
  (16 interleaved write streams are seek-heavy); negative on SSD. Estimated, not
  measured; NCQ/page-cache dirty flushing absorbs part.
- **Risk:** Medium (default change is a product decision; could instead detect a
  rotational/seek-penalty drive or lower only the product default). Confidence: Medium.

### R5. `PathRoot::join` re-checks every ancestor and canonicalizes the leaf on every call

- **Evidence:** `crates/util-path/src/path.rs:516-556` — `cached_parent_is_stale`
  builds a `Vec<PathBuf>` of cloned prefixes (`:517-543`) and `symlink_metadata`s
  each component per cache hit; `:583` canonicalizes the leaf per join, plus an
  extra `symlink_metadata` on the `NotFound` arm (`:586-590`). `resolve_rel` is
  called per file in scan/check/repair/disk-plan phases
  (`src/repair/scan.rs:406` area, `src/repair/jobs.rs` check path).
- **Benefit:** a few hundred ms per run at ~3k files; the allocation-free form of
  the stale check (incremental prefix walk instead of collecting clones) is a safe
  micro-win with identical semantics. Caching leaf resolutions per phase is the
  larger but riskier variant.
- **Risk:** High if the stale re-check is weakened — it is a deliberate
  symlink-swap defense (`crates/util-path/src/path.rs:384-393`). Do not remove the check; only its
  allocation shape is fair game. Confidence: High (behavior), Low (benefit).

### R6. Uncached `contained_join` rebuilds a `PathRoot` per call in sequential loops

- **Evidence:** `crates/util-path/src/path.rs:621-626` — `PathRoot::new(base)` (base
  resolution + link stat) on every call; its own doc says callers joining many rels
  should build a root once (`:619-620`). Sequential per-item callers include the
  check-only persistent loop (`src/repair/phases/check.rs:371`, `:387`) and the
  persistent-exec prerequisite joins (`src/repair/persistent_exec.rs:515-517`).
- **Benefit:** Low–medium (long stale lists; sequential loops can't hide the cost).
- **Risk:** Low — threading the run's existing root preserves the same semantics,
  provided the execute-phase canonical root is the one passed (`src/repair/mod.rs:130-133`
  documents the two forms). Confidence: High.

### R7. Check-only persistent assets hash sequentially, synchronously, on an async worker

- **Evidence:** base files run through the bounded `spawn_blocking` window
  (`src/repair/jobs.rs:330` area), but the persistent block is dispatched
  synchronously after that window (`src/repair/jobs.rs:399-410`); inside it,
  `verify_persistent` loops assets one by one calling `hotfix_is_intact`
  (`src/repair/phases/check.rs:364-385`) — a full dual-hash read per asset
  (see R1), on the calling (runtime-worker) thread, each preceded by an uncached
  `contained_join` (R6).
- **Benefit:** Medium for `--check-only --with-persistent` with many/large assets:
  wall-clock ÷ `--jobs`, and the worker stops blocking timers/progress while hashing.
- **Risk:** Medium — warning/counter ordering is deliberate (documented at
  `src/repair/jobs.rs:526-530` area); results must be re-folded in plan order.
  Confidence: High.

### R8. Purge planning sorts candidates twice

- **Evidence:** `src/repair/purge.rs:183` sorts `pending` by path before the
  parallel stat (needed for deterministic warnings), then `:229` sorts the same
  order again in `finish_plan`.
- **Benefit:** one redundant O(n log n) `PathBuf` sort per purge pass; small
  candidate counts make this minor. The depth sort at `:238` already uses
  `sort_by_cached_key` (do not churn that).
- **Risk:** Low (drop/assert the second sort). Confidence: High.

### R9. Fast-resume validation decodes every row, then callers decode them all again

- **Evidence:** `app/fast-resume/src/db.rs:291-292` — `validate()` snapshots files
  and manifests and discards them; `src/repair/session.rs:443,457` (`prepare`)
  snapshots again, and the store path snapshots again under the lock
  (`src/repair/session.rs:588` area). `open_create` also commits an empty durable transaction
  on every store open (`app/fast-resume/src/db.rs:348-365` area).
- **Benefit:** Low (postcard decode of ~3k small rows, ms–tens of ms). Returning the
  validated snapshots removes the duplication.
- **Risk:** Low. Confidence: High (behavior), Low (benefit).

### R10. `RepairPlan::filter` deep-clones the plan; manifest range checks run three times

- **Evidence (filter clone):** `app/repair-plan/src/plan.rs:295-303` clones every
  `PlannedFile` and chunk on the fast-resume path; `fingerprint_files`
  (`app/repair-plan/src/plan.rs:173-191`) rehashes every string per `RepairPlan::new` (`:213`). The
  fingerprint itself is cached per plan (`:202-277`, rationale at `:269-271`) — that
  part is already right; only the filtered-view clone re-pays it.
  **Evidence (triple validation):** wire-count walk + prost decode + decoded-count
  check back-to-back (`app/fetch/src/sophon/stream.rs:57-59`), a per-file
  `HashMap<(i64,i64),Md5>` in the manifest phase (`src/repair/phases/manifest.rs:320`),
  then `validate_chunk_ranges` in `build_plan` (`app/repair-plan/src/plan.rs:497`)
  and again per attempt (`src/repair/file/mod.rs:803`); `layout()` also re-sorts a
  ranges copy (`app/repair-plan/src/plan.rs:80`) though `build_plan` already sorted chunks (`:484`).
- **Benefit:** Low — plan-time only, ~100k chunks, tens of ms against seconds of
  network/IO. An index-view for `filter` is the invasive variant; dropping the
  per-attempt re-validation is the cheap one.
- **Risk:** Medium (error wording/exit class differ per layer; the wire walk is a
  deliberate security bound — see N4). Confidence: High (behavior), Low (benefit).

### R11. Audio-move compares an existing same-size destination by hashing both files fully

- **Evidence:** `src/repair/phases/post/audio_move.rs:156-179` — size settles most
  cases with one stat (good, `:152-155`), but a same-size existing destination pays
  two full MD5 reads (`:172-175`).
- **Benefit:** Low–medium, post-phase only, only when destinations pre-exist.
  Byte-compare (`files_equal`, R3) early-exits on first difference and skips MD5 CPU;
  fix R3's piece size first/concurrently.
- **Risk:** Low (same equality verdict). Confidence: High.

### R12. Minor per-chunk/per-file CPU repetitions (grouped, each negligible)

- `sources_for` (hex-parse + map lookup per chunk) runs in scan, estimate, and the
  in-place writer (`src/repair/scan.rs:183,466` area; `src/repair/file/inplace.rs:93`).
- Salvage order builds its `BTreeMap` interval set twice (both directions) per call
  (`src/repair/reuse.rs:134-167` area), called from both estimate and writer.
- `FileReuse::by_key` allocates a `Vec<usize>` per distinct chunk identity
  (`app/fetch/src/sophon/map.rs:82,107` area): ~100k small allocations at plan time.
- HYP/Sophon JSON is parsed twice (DOM `Value`, then `from_value::<T>`)
  (`app/fetch/src/hyp.rs:512,543,659,699` area) — a handful of small bodies per run;
  negligible, listed for completeness only.
- **Benefit:** collectively maybe 1–3% of plan-phase CPU; none moves HDD wall-clock.
- **Risk:** Low–medium each. Confidence: High (behavior), Low (benefit).

---

## 2. Build-time findings

Graph baseline (locked, offline `cargo metadata`/`cargo tree`): 440 packages in
`Cargo.lock`; 373 unique reachable workspace-wide (all edges); **283 unique in the
shipped girpr build** (normal+build edges), 333 including dev-deps. Targets: 51 lib,
4 bin, 39 test, 1 bench, 1 custom-build. Duplicated versions in the lock (10 names):
`base64, core-foundation, getrandom, hashbrown ×3, itertools, rand/rand_core, shlex,
syn ×2, windows-sys` — every duplicate traces to an upstream pin, none to two
workspace manifests requesting different versions (external ranges are centralized
at `Cargo.toml:54-116`; the 3 standalone manifests pin separately in their own
lockfiles). Dev-deps leak nothing into `cargo build -p girpr` (verified: axum,
wiremock, criterion, trycmd stack, tokio `process`/`test-util` are all absent from
the 283); the only leaks are feature unification in multi-member/test invocations
(B10).

### B1. reqwest's default features drag aws-lc-sys (cmake C build), encoding_rs, and h2 into the shipped binary

- **Evidence:** workspace `reqwest = "0.13.5"` with no `default-features = false`
  (`Cargo.toml:94`); all three consumers inherit defaults — root (`Cargo.toml:178`,
  adds only `json,stream`), `app/fetch/Cargo.toml:28`,
  `tools/capture/http/Cargo.toml:46`. Resolved features for `-p girpr` (normal
  edges): `__rustls, __rustls-aws-lc-rs, __tls, charset, default, default-tls, http2,
  json, rustls, stream, system-proxy`. Inversion: `aws-lc-sys ← aws-lc-rs ← rustls ←
  hyper-rustls ← reqwest`; `encoding_rs ← reqwest` (charset); `h2 ← hyper ←
  hyper-rustls ← reqwest` (http2). aws-lc-sys is the only cmake-driven C build in the
  shipped graph (cc/cmake crates exist in the lock for it + zstd-sys/ring). Unused
  evidence: no `Response::text()` call anywhere in `app/fetch/src` or
  `tools/capture/http/src` (charset only affects `text()`); bodies are consumed raw
  (`resp.bytes_stream()`, `serde_json::from_slice`) — the `.json()` hits are the
  report crate's own method, not reqwest's. The client builder sets no TLS/proxy
  options (`app/fetch/src/hyp.rs:377-382`).
- **Benefit:** High (directional), concentrated in cold builds on HDD: dropping
  `charset` removes encoding_rs + its two proc-macros; dropping `http2` removes h2;
  swapping the TLS provider from `default-tls` (rustls+aws-lc) to native-tls
  (schannel on Windows) removes the aws-lc-sys C/asm build — plausibly the single
  largest cold-build cost in the graph. `stream` is genuinely needed; `json` is not
  (minor).
- **Risk:** Medium. `system-proxy` is the one default with real behavior (env/registry
  proxy detection) — keep it explicitly if trimming. Native-tls needs system OpenSSL
  on Linux (project is Windows-first, `.cargo/config.toml:6`, but Linux is mentioned
  at `crates/proto/build.rs:4`); dropping http2 forces HTTP/1.1 (CDNs fine; mocks
  are already HTTP/1-only). Magnitude needs a `cargo tree` diff + timed cold check.
  Confidence: High (feature resolution), Medium-High (benefit direction).

### B2. prost-build + vendored protoc: the workspace's only build-dependencies, for one 87-line schema

- **Evidence:** sole `[build-dependencies]` block at `crates/proto/Cargo.toml:22-27`;
  `crates/proto/build.rs:18-21` generates from `proto/Sophon.proto` (87 lines,
  2,991 bytes, 10 messages — counted) with vendored protoc
  (`protoc-bin-vendored`, `crates/proto/build.rs:16`). Rerun is already limited to the proto file
  (`crates/proto/build.rs:13-15`) — that part is optimized, keep it in any replacement.
  `prost-build`'s default `format` feature pulls prettyplease+syn3, petgraph, regex,
  itertools 0.15; `cargo tree -p girpr-proto` (normal+build) lists **nine**
  `protoc-bin-vendored-*` platform crates (win32, 5×linux, 3×macos) in the lock —
  only the host one is compiled, but all are downloaded/extracted into the HDD
  registry cache. Metadata arithmetic: girpr-proto normal-only closure = 15
  packages vs 72 normal+build.
- **Benefit:** Medium on cold builds only: committing the generated code and
  deleting `build.rs` + both build-deps removes compiling prost-build's tree and
  unpacking vendored protoc on every clean checkout/HDD. Warm builds already cache it.
- **Risk:** Medium — the manifest explicitly chose generation over hand-maintained
  tags (`crates/proto/Cargo.toml:23-25`); generated drift needs a guard test (e.g.
  the existing dump-key regression at `crates/proto/Cargo.toml:29-31` covers part).
  Confidence: High (direction), Medium (net of maintenance).

### B3. Both syn 2 and syn 3 are compiled — upstream-bound, do not chase as a headline

- **Evidence:** lock duplicates: `syn 2.0.119 ← prost-derive, strum_macros,
  tracing-attributes, zerocopy-derive, windows-implement…`; `syn 3.0.10 ←
  async-trait, clap_derive, serde_derive, thiserror-impl, tokio-macros, prost-build,
  futures-macro…`. 23 proc-macro packages in the lock, 15 in the shipped girpr build.
- **Benefit:** Eliminating one syn requires removing *all* of prost-derive (B2),
  strum_macros (B4), and tracing-attributes (B4) simultaneously; removing any single
  syn3 consumer (async-trait, thiserror) does not remove syn3 (serde/clap/tokio-macros
  remain) — it saves only that macro crate's own compile.
- **Risk:** n/a (observation). Confidence: High; achievable benefit Low–Medium.

### B4. Single-user proc-macros and one shipped-but-unused tracing feature

- **Evidence:** `async-trait` — one user, `crates/retry/Cargo.toml:18`, for the
  `Sleep` trait only (`crates/retry/src/lib.rs:29,239-249`); a
  `Pin<Box<dyn Future + Send>>` alias removes it from the shipped graph.
  `thiserror` — 4 users (`crates/async-join/Cargo.toml:26` is the only one in the
  girpr path; tools capture/http/hash the rest); hand `Display`/`Error` for
  async-join is trivial. `strum` derive — 3 users (`crates/model/Cargo.toml:25`,
  `crates/log/Cargo.toml:50`, `tools/sync/cache/Cargo.toml:39`) on 3–5-variant enums
  with byte-pinned spellings (`crates/log/src/level.rs:26-43`); hand tables possible,
  but strum_macros is syn2 — removing it does not remove syn2 while prost-derive
  lives (B3). `tracing` attributes feature — workspace `tracing = "0.1.44"`
  (`Cargo.toml:107`) defaults pull `tracing-attributes` into girpr builds, but
  `#[tracing::instrument]` occurs only in girsync (`tools/sync/src/scan.rs:102`,
  `tools/sync/src/commands/sync/apply/copy.rs:355`,
  `tools/sync/cache/src/open.rs:217,380,392`); product code uses only the
  `.instrument(span)` method (`src/repair/jobs.rs:22,599`). Optional clap derives in
  leaves (`crates/model/Cargo.toml:22`, `crates/report-core/Cargo.toml:33`,
  `app/repair-policy/Cargo.toml:20`) are redundant at graph level (binaries enable
  `clap_derive` anyway, `Cargo.toml:138`) and help bytes are trycmd-pinned.
- **Benefit:** Low each; async-trait and tracing-attributes are independently
  landable. The tracing trim (workspace `default-features=false, features=["std"]`,
  `attributes` re-enabled in girsync) drops one proc-macro crate from girpr-only builds.
- **Risk:** Low–medium (dyn-compat at fetch/capture call sites for async-trait;
  log-facade interop for tracing defaults). Confidence: High (usage), Medium (benefit).

### B5. Actionable duplicate-version edges (the rest is upstream-forced)

- **Evidence:** `hashbrown` ×3: 0.14 via `rust-ini → ordered-multimap`
  (`crates/util-ini/Cargo.toml:23`), 0.15 via `prost-build → petgraph` (B2), 0.17 via
  `indexmap ← h2` (B1) — B1+B2 collapse two of three. `rand` 0.8 via `backoff`
  (`crates/retry/Cargo.toml:22`) vs workspace rand 0.10 (`Cargo.toml:91`): hand-rolling
  the exponential delay sequence (seam exists in `crates/retry/src/lib.rs`) drops
  backoff + rand 0.8 + rand_core 0.6 + getrandom 0.2 from shipped builds. `base64`
  0.22 exists only in the wiremock test graph (T8). Remainder (`core-foundation`,
  `windows-sys 0.52` via ring, `getrandom 0.4`, `itertools 0.13` via criterion,
  `shlex` via trycmd/cc) are transitive and not directly actionable.
- **Benefit:** Low–medium, mostly via B1/B2. **Risk:** Medium (delay-distribution
  tests pin backoff behavior, `crates/retry/src/lib.rs:524` area). Confidence: Medium.

### B6. Sole-source heavy parsers (investigate-only; high semantic risk)

- **Evidence:** `globset` (`crates/filter/Cargo.toml:18`) is the sole parent of
  `regex-syntax`, `bstr`, `aho-corasick` in the shipped tree; `rust-ini`
  (`crates/util-ini/Cargo.toml:23`) is the sole parent of `ordered-multimap →
  hashbrown 0.14, dlv-list, const-random-macro, unicase`. Conversely `url`/icu is
  **not** actionable (negative): reqwest depends on `url` anyway, so
  `idna_adapter → icu_*` stays until reqwest itself is replaced.
- **Benefit:** Medium (globset stack) / Low–medium (rust-ini stack) *if* replaced.
- **Risk:** High (glob semantics and error wording are user-facing,
  `crates/filter/src/lib.rs:122-123` compile path) / Medium-high (config.ini
  compatibility). Confidence: Low — needs dedicated semantic test suites first.

### B7. Criterion bench sits inside the `--all-targets` gate; no `[profile.bench]` exists

- **Evidence:** `[[bench]] harness = false` (`tools/sync/Cargo.toml:33-36`), dev-dep
  `criterion` at `tools/sync/Cargo.toml:137` (workspace pin `Cargo.toml:70`); the
  gate runs `cargo check/clippy --workspace --all-targets` (`README.md:772-773`), so
  criterion's plotters/ciborium/itertools-0.13 stack compiles for a measurement aid
  nothing asserts on (`tools/sync/Cargo.toml:27-29`). No `[profile.bench]` anywhere
  (verified: no matches), so `cargo bench -p girsync` inherits release's thin-LTO +
  1 codegen-unit + strip (`Cargo.toml:396-399`). Standalone-bench precedent exists:
  `tools/capture/manual-tests/Cargo.toml:17-19`, `tests/scripts/io-profile/iot-bench/`.
- **Benefit:** Low–medium (check/clippy gate, and bench-build latency). Options:
  feature-gate or standalone-package the bench; add
  `[profile.bench] lto=false, codegen-units=4, strip=false` (opt-level stays 3).
- **Risk:** Low (bench comparability note only). Confidence: Medium.

### B8. Test-binary grouping for the tools (cross-reference T2)

- **Evidence:** root precedent (`Cargo.toml:5-8,24-42`), tools autodiscovery
  (girsync 16, gircap 13), test-profile rationale acknowledging "links dozens of
  binaries" (`Cargo.toml:377-379`). Full finding at T2; recorded here because it is
  the largest *build-time* item after B1/B2.
- **Benefit:** High for workspace test builds (~27 links removed); zero effect on
  the shipped binary. **Risk:** Medium (pinned nextest filters, `.config/nextest.toml:203-215`).
  Confidence: High (direction; root is in-tree proof).

### B9. Small-fry manifest trims (each tiny; land opportunistically)

- **Evidence:** apparently unused `futures` dev-dep at
  `tools/capture/http/Cargo.toml:60-62` (comment claims a channel need grep does not
  corroborate under `tools/capture/http/src`); `crates/async-join/Cargo.toml:31`
  `futures` used only for `futures::channel::mpsc` in tests
  (`crates/async-join/src/lib.rs:692`) — narrow
  to `futures-channel`. Redundant direct `tracing-subscriber` declarations (root
  `Cargo.toml:221`, `tools/capture/Cargo.toml:236`) duplicate features already
  arriving via `girpr-log` (`crates/log/Cargo.toml:28,55`) — deleting the declaration
  alone changes nothing (same crate via the leaf); value only combined with B10.
  `chrono` consumers add only `clock` (`crates/time/Cargo.toml:18`,
  `tools/capture/Cargo.toml:240`) yet retain workspace defaults (`Cargo.toml:68`) —
  wasm-bindgen crates are target-gated and not compiled natively (verified), so the
  trim is std/oldtime only. `zstd` defaults (`Cargo.toml:116`: legacy+arrays+
  zdict_builder): no dict-builder usage found, but legacy-frame decompression of old
  game artifacts is a real risk. `rsa` (`app/dispatch/Cargo.toml:20`): defaults pull
  pkcs8, needed only in tests (`app/dispatch/src/tests.rs:27` area) — one experiment.
- **Benefit:** Tiny each (isolated builds; workspace graphs pull most of these
  anyway). **Risk:** Low (chrono/futures), Medium (zstd legacy, rsa). Confidence: Medium.

### B10. Feature unification is confined to multi-member invocations (mostly by design)

- **Evidence:** girpr alone (normal edges, measured): `tracing-subscriber` has **no
  `json`**; tokio has **no `process`/`test-util`**; `futures-util` is `[alloc, slab,
  std]` (no futures-macro). In `--workspace` builds, tools' `girpr-log/json`
  (`tools/sync/Cargo.toml:44`, `tools/capture/Cargo.toml:134`) and test-support
  features (`Cargo.toml:321,325,336-337`) unify into shared rlibs — cost confined to
  that invocation; the `--all-features` gate (`README.md:772`) enabling log's
  optional tokio/serde_json and clap derives is intended coverage. One trial-sized
  trim: declare exact `tracing-subscriber` features in `crates/log/Cargo.toml:55`
  (workspace pin currently plain at `Cargo.toml:109`) to drop
  `tracing-log`/`smallvec` from girpr builds.
- **Benefit:** Low. **Risk:** Low–medium (log-facade interop — needs a trial
  `cargo check`). Confidence: Medium.

### B11. mock stacks and test-only-lib structure (negative — deliberate)

- **Evidence:** wiremock via `crates/loopback-mock/Cargo.toml:23` vs axum via
  `app/test-http/Cargo.toml:23` + `tools/capture/test-support/Cargo.toml:57`; both
  in the root test graph (`Cargo.toml:351,356-357`). Duplication documented as
  deliberate — distinct scripting contracts (`app/fetch/Cargo.toml:88-94`,
  `app/test-http/Cargo.toml:15-21`, `crates/loopback-mock/src/lib.rs:10-14`).
  Test-only libraries (`app/test-support`, `app/test-fixtures`, `girsync-test-support`,
  `gircap-test-support`, tempdir, loopback-mock, test-http) must be regular
  dependencies because a lib's dev-deps are invisible to consumers' test targets —
  explained at each site, and `default-members = ["."]` (`Cargo.toml:48`) keeps them
  out of default builds. Leaf-crate splitting itself (51 members) is a deliberate
  warm-build optimization (edits leave sibling trees cached; `src/lib.rs:36-38`,
  `Cargo.toml:137-290` comments) — four zero-dep leaves cost one rustc spawn each on
  cold builds but pay off incrementally. Do not consolidate either.
- **Benefit:** none claimed. **Risk:** High if "fixed" (contract drift / visibility
  breakage). Confidence: High — reject restructuring; see T8 for the safe subset.

---



## 3. Test-runtime findings

### T1. One girsync test waits out a full 30 s gate timeout on its success path

- **Evidence:** `tools/sync/tests/output.rs:637-643` — the test's own doc says the
  aggressor "stays in flight until the gate times out" because `on.bin` succeeds and
  the gate releases only on failure; `:716-718` joins the thread ("The gate's
  timeout ends the aggressor"). The gate is `GATE_WAIT = 30s`
  (`tools/sync/src/commands/sync/apply/phases.rs:468`), waited at `:512-524`,
  released only by a recorded failure (`:529-537`). So
  `concurrent_logged_runs_do_not_share_the_file_level` burns 30 s every run, under
  nextest's 60 s slow mark (`.config/nextest.toml:99-102`), invisible except in
  wall-clock.
- **Benefit:** ~30 s per girsync/workspace run; likely the girsync suite's
  critical-path floor. Fix shape: an explicit release hook on `TestHooks`
  (`tools/sync/test-support/src/lib.rs` gate plumbing) fired after the victim run,
  or make `on.bin` fail after the victim completes. Shortening `GATE_WAIT` alone is
  the wrong fix (victim runtime under load is the real bound).
- **Risk:** Medium (test-only machinery, but touches hook plumbing). Confidence: High.

### T2. girsync (16) and gircap (13) still auto-discover one test binary per file

- **Evidence:** the root package already solved this: `autotests = false` with 5
  declared roots (`Cargo.toml:5-8,24-42`), rationale at `tests/repair.rs:3-8`
  ("linker work happens once for the group"), going 14 files → 5 binaries.
  `tools/sync/Cargo.toml` declares only the bench (`:33-36`) and
  `tools/capture/Cargo.toml` only the bin (`:111-113` area), so autodiscovery keeps
  16 + 13 separate binaries (39 test targets workspace-wide, `cargo metadata`),
  each linking the whole lib + reqwest/tokio tree. One of the 16 is even named
  `helpers` (`tools/sync/tests/helpers.rs:1`) while being a 15-test suite.
- **Benefit:** grouping to ~4 roots per tool (mirroring root's
  repair/contracts/fast_resume pattern) removes ~21 large links — on this HDD/lld
  setup the same class of saving root already banked (profile rationale,
  `Cargo.toml:377-390`).
- **Risk:** Medium. Nextest `binary(=…)` filters move
  (`.config/nextest.toml:200-215` pins `case_coverage`/`differ_smoke`); keep pinned
  binaries separate exactly as root kept bridge/post (`Cargo.toml:20-23`).
  Confidence: High (direction), Medium (magnitude).

### T3. "Buffered sibling" tests spend 1.5 s of scripted delay plus 250 ms of quiescence polling

- **Evidence:** `app/fetch/src/sophon/patch.rs:705` scripts a 1500 ms delayed reply;
  the observer polls at 1 ms (`:738-739`) then sleeps 50×5 ms asserting nothing
  changes (`:745-758`). Twin in `src/repair/phases/manifest.rs:1070-1082`
  (50×5 ms quiescence, release via gate at `:1104`). The delay is wiremock's
  `set_delay` (`crates/loopback-mock/src/lib.rs:40-43,117-119`).
- **Benefit:** ~1.75 s (patch) + 0.25 s (manifest) per run. A gated reply released
  on observation (the manifest test's `slow_gate` shape) removes both.
- **Risk:** Medium — the quiescence window *is* the proof no early release happened;
  shortening it trades flake risk. Confidence: High (cost), Medium (fix).

### T4. Overlap is proven with 250 ms wall-clock delays instead of arrival gates

- **Evidence:** `app/fetch/src/sophon/patch.rs:641-674` (2×250 ms delayed replies,
  asserts wall < 450 ms); `app/fetch/src/persistent.rs:1252-1277` (3×250 ms, wall <
  700 ms); `app/dispatch/src/tests.rs:1426` (200 ms thread sleep in `SlowFetcher`).
  Arrival-gate precedent exists in-tree: `src/repair/phases/manifest.rs:1163-1168`
  and `app/test-http/src/lib.rs:78-90` (`InFlight::wait_for`).
- **Benefit:** 0.25–0.5 s each, and removes the suite's most flake-prone assertion
  style. Keep a loose wall bound as backstop (arrival alone misses "both arrive but
  serially slow").
- **Risk:** Medium-low. Confidence: Medium.

### T5. Real 1 s `Retry-After` sleep and ~1.3 s dribbled-stream sleeps in fetch tests

- **Evidence:** `app/fetch/src/hyp.rs:1571-1591` uses `RealSleep` with
  `Retry-After: 1` and asserts elapsed ≥ 1 s with std `Instant`; the dribble helper
  (`app/fetch/src/sophon/stream.rs:1323-1348`) sleeps per piece, and one case feeds
  an 8 KiB payload in 64-byte pieces at 10 ms gaps (`app/fetch/src/sophon/stream.rs:1548-1551`, ≈128
  pieces ≈ 1.28 s).
- **Benefit:** ~2.3 s combined. `#[tokio::test(start_paused = true)]` auto-advances
  tokio sleeps (precedent `app/report/src/tests.rs:199,237,248`); the std-`Instant`
  assertions must switch to tokio time.
- **Risk:** Medium (paused clock vs loopback server tasks; keep the existing 5–10 s
  timeout guards). Confidence: High (cost arithmetic), Medium (fix).

### T6. girpr CLI-contract tests still spawn the binary per table row (half converted)

- **Evidence:** the in-process pattern exists: `tests/cli_contract.rs:111`
  `usage_rejection()` (try_parse + `into_ctx`) with a spawn kept for the
  exit-remapping proof. Remaining spawn sites: `assert_cmd::Command::cargo_bin`
  at `tests/cli_contract.rs:67,519,617,656,1274`, each a full process start +
  tracing init.
- **Benefit:** ~15 spawns saved per run (<0.5 s); free once the pattern is extended.
  **Do not copy blindly to gircap:** `tools/capture/tests/cli_contract.rs:4-9`
  documents that its spawns are deliberate because exit remapping lives in its
  `main` — converting needs the mapping extracted to the lib first.
- **Risk:** Low-medium (girpr half: keep one spawn per test for the remapping proof).
  Confidence: High (pattern), Low-medium (magnitude).

### T7. `MockServer::start` rebuilds and re-decodes the fixture manifest on every start

- **Evidence:** `app/test-fixtures/src/lib.rs:978-994` (start → `build_responses`),
  `:1140-1142` and `:1278-1280` (`decode_all(manifest_zstd.clone())` just to learn
  the length), `:1341-1346` (serializes 5 JSON bodies per start). Fixture chunks are
  tiny (16–64 B, `:686-688`), so per-start cost is small across ~202 `start` calls.
  Storing `uncompressed_len` at encode time (`:763-770`) removes a decode+clone per
  start. Cross-test caching would not help under nextest's process-per-test model
  (noted at `tools/capture/test-support/src/world.rs:240-242`).
- **Benefit:** <0.2 s total. **Risk:** Low. Confidence: High (waste), Low (total).

### T8. Three loopback HTTP stacks coexist (wiremock, hand-rolled TCP, axum) plus duplicated raw-socket origins

- **Evidence:** wiremock `ScriptedServer` (`crates/loopback-mock/src/lib.rs:222,297`),
  hand-rolled TCP `MockServer` (`app/test-fixtures/src/lib.rs:979,1375`), axum
  origin (`app/test-http/src/lib.rs:161-166`, `src/test_origin.rs:125`),
  gircap's TCP+memory server (`tools/capture/test-support/src/server.rs:74,237`).
  Root dev-deps pull both wiremock- and axum-family trees (`Cargo.toml:351-357`).
  Inside girpr-fetch tests alone, `stalled_headers_origin` is implemented three
  times (`app/fetch/src/sophon/stream.rs:1284`, `app/fetch/src/persistent.rs:1127`,
  `app/fetch/src/hyp.rs:1001`) beside sibling dribble/stalled origins.
- **Benefit:** collapsing wiremock+axum would drop one dev tree
  (`crates/loopback-mock/Cargo.toml:23` wiremock vs `app/test-http` axum); runtime
  per server is negligible either way — this is build-graph and maintenance cost.
- **Risk:** High for broad unification — the contracts are deliberately distinct
  (`crates/loopback-mock/src/lib.rs:10-14`, `app/test-http/src/lib.rs:10-15`) and
  raw sockets are required for malformed `Content-Length` cases
  (`tools/capture/Cargo.toml:271-273`). Only the intra-`girpr-fetch` origin dedup
  is safe, and its benefit is maintenance, not speed. Confidence: High (duplication),
  Low (runtime benefit).

### T9. Python-gate capture tests re-capture fresh bundles; the python probe is duplicated

- **Evidence:** identical `python()` probes at `tools/capture/tests/case_coverage.rs:53-68`
  and `tools/capture/tests/differ_smoke.rs:32-47`; `tools/capture/tests/case_coverage.rs:174-188,264-281`
  each run a full in-memory capture before spawning python per section
  (`instrument_json` `:117-133`), while a disk-cached lock-guarded `shared_bundle()`
  already exists (`tools/capture/test-support/src/bundle.rs:530-614`, used by
  `tools/capture/tests/schema.rs:48`, `tools/capture/tests/matrix.rs:171`).
- **Benefit:** 2 captures saved (~25 blobs each) + one probe copy. Small.
- **Risk:** Low-medium (confirm the python instrument treats the bundle read-only
  before pointing it at the shared tree). Confidence: Medium.

### T10. nextest never terminates a hung test; poll loops use 1–10 ms sleeps

- **Evidence:** `.config/nextest.toml:94-102` sets only `failure-output` and a 60 s
  `slow-timeout` with an explicit "Nothing is killed" comment — no
  `terminate-after` anywhere. Polling sites: `tools/capture/src/blobs/tests.rs:141-153`
  (10 ms accept loop), `tools/sync/tests/output.rs:681-690` (`park_timeout(10ms)`),
  `tests/repair_machinery.rs:2005-2015` (`wait_timeout(1ms)` on a hits counter with
  no signal, explained at `:1995-2000`), `app/fetch/src/sophon/patch.rs:738-739` /
  `src/repair/phases/manifest.rs:1070-1074` (1 ms settled-state polls, counted in T3).
- **Benefit:** a generous `terminate-after` (several slow periods; must sit well
  above the ~63 s hand-run bridge suite, `tests/artifact_repair_bridge.rs:32-36`)
  bounds hung tests without affecting normal runs. Poll waste averages half an
  interval per wait — negligible; a `Notify` in the wiremock journal push
  (`crates/loopback-mock/src/lib.rs:103-108`) would remove the hits-counter polls.
- **Risk:** Low if generous. Adding `test-threads` limits is **not** recommended
  without measurement (ephemeral ports avoid collisions; fewer threads = slower
  wall). Confidence: High (absence), Low (poll cost).

### T11. Ignored suites are already correctly segregated (one exception is T1)

- **Evidence:** bridge macro `#[ignore]` (`tests/artifact_repair_bridge.rs:877-887`,
  ~63 s / 19 MiB manifests per `:31-36`), manual bundle shapes
  (`tools/capture/manual-tests/tests/bundle_shapes.rs:247,405,499`, standalone
  workspace at `tools/capture/manual-tests/Cargo.toml:17-19`), throughput probes
  (`app/util-hash/src/md5.rs:1001,1056`). The bridge suite re-verifies bundles per
  case (`app/test-fixtures/src/artifact_server.rs:967-995` hash-under-lock cache) — hand-run only, so
  default-gate gain is zero; listed so nobody scales it into the gate.
- **Benefit:** none for the default gate. **Risk:** n/a. Confidence: High.

---

## 4. Docs / comments findings

Baseline (scripted counts): all manifests 2,546 lines / 1,150 comment lines (45%);
root `Cargo.toml` 399/216 (54%); `tools/capture/Cargo.toml` 211/278 (76%);
`README.md` 1,421 lines; `REPAIR_FLOW.md` 1,239; `docs/01…06` = 304/527/517/882/835/101.
Product `///`+`//!` ≈ 17,064 lines in ~3,563 blocks (median block is compact; the tail
is concentrated — see D8). Gross addressable duplicate-copy removal ≈ 800–1,200 lines
(pools overlap). All savings are drift/review-diff, not speed (see §0).

### D1. Root `Cargo.toml` dependency essays duplicate each crate's own boundary docs

- **Evidence:** 113 comment lines in `[dependencies]` (`Cargo.toml:137-290`), 54 in
  `[dev-dependencies]` (`:292-362`), 23 in profiles (`:364-399`). E.g. `girpr-cli`
  (`:158-166`) ≈ `crates/cli/src/lib.rs:1-24` + `crates/cli/Cargo.toml:16-28`;
  `girpr-report` (`:151-156`) ≈ `app/report/src/lib.rs:16-20`; `girpr-proto`
  (`:181-185`) ≈ `crates/proto/src/lib.rs:3-22`. The tokio
  "default-features=false withholds nothing" rationale appears twice in this file
  (`:168-176`, `:338-346`) plus `tools/capture/Cargo.toml:143-157`.
- **Benefit:** ~80–110 of 216 comment lines (target ≤1 line/dep); boundary changes
  currently need 3–4 coordinated edits (consumer root, crate Cargo, crate `lib.rs`,
  README row).
- **Risk:** Medium if done blindly — keep feature-choice rationale (tokio list
  shortened, `futures-util` std-only `:281-284`, atomic-publish `:286-289`,
  test-support gating `:314-320`); cut boundary prose. Confidence: High (duplicate).

### D2. Verbatim manifest boilerplate (exact duplicates, cheapest wins in this section)

- **Evidence:** `# Built with the stable Rust toolchain selected at the workspace
  root.` at line 5 of **46** non-root manifests (verified count), while the fact is
  stated once at `Cargo.toml:9-13` and enforced by `rust-toolchain.toml:4-5`.
  The tools lint-subset paragraph is identical at `tools/capture/Cargo.toml:96-100`
  ≡ `tools/sync/Cargo.toml:8-12` (canonical home: `README.md:1167-1201` + pointer
  `Cargo.toml:118-122`), with shorter variants in 7 sibling manifests. The tempdir
  sentence repeats at `Cargo.toml:326-328` ≡ `tools/sync/Cargo.toml:123-126` ≡
  `tools/capture/Cargo.toml:264-267`; the log-policy dep comment at
  `Cargo.toml:139-141` ≈ `tools/capture/Cargo.toml:129-133` ≈
  `tools/sync/Cargo.toml:40-43`.
- **Benefit:** ~90 lines for near-zero risk. **Risk:** Very low. Confidence: High.

### D3. Per-crate `Cargo.toml` dep-boundary essays; the gircap header is the worst case

- **Evidence:** `app/fetch/Cargo.toml:26-86` (52 comments/99 lines),
  `app/test-fixtures/Cargo.toml:15-59`, `crates/log/Cargo.toml:16-34,44-65`,
  `crates/util-path/Cargo.toml:16-57` — template: "leaf owns X mechanics; this
  crate keeps its own Y policy" restated per dep (e.g. `app/fetch/Cargo.toml:42-64`).
  Extreme: `tools/capture/Cargo.toml:8-94` is one 87-line comment block enumerating
  every shared leaf, then the same boundaries repeat per-dep at `:115-234` in the
  same file, again in `tools/capture/src/lib.rs:1-47`, again in
  `tools/capture/docs/00-spec.md` §2.
- **Benefit:** ~60–70 lines in that file alone; ~100–150 product + ~60 tools beyond D2.
- **Risk:** Medium — keep comments explaining *feature/optional/default-features
  choices* (e.g. `crates/log/Cargo.toml:28-34`, `crates/util-path/Cargo.toml:44-51`);
  cut boundary restatement (canonical home is the crate's `lib.rs` — see D7).
  Confidence: High (pattern), Medium (exact saving).

### D4. Three module maps exist, and two are stale/incomplete

- **Evidence:** copies at `README.md:42-111` (entry-point table), `docs/03` §1
  (`docs/03-repair-rust-implementation-plan.md:18-65`), and `REPAIR_FLOW.md:1024-1095`
  (diagram 21). Drift already present: the docs03 layout omits 19 current workspace
  crates (`crates/time, filter, chunk-cost, chunk-layout, chunk-identity, hyp-wire,
  request-url, retry, async-join, report-core, path-shape, fs-names, fs-identity,
  redb-batch, digest`, `app/line-reader, util-io, test-http, fast-resume` — compare
  `Cargo.toml:45` members vs `docs/03:18-65`), and its heading (`docs/03:12`,
  "single binary, std + tokio") predates the leaf extraction. Diagram 21 claims
  "Production edges only" (`REPAIR_FLOW.md:1026`) but its `FILE` node is never
  defined (used at `:1042,1053,1059,1066,1086`) and production crates
  `app/fast-resume` / `crates/redb-batch` have no node. The README table omits
  `crates/fs-identity` and `crates/redb-batch` rows (verified: no matches in
  `README.md`), mitigated by its own disclaimer at `README.md:38-40`.
- **Benefit:** ~45 lines (docs03 layout → pointer to the README table) + up to ~70
  (diagram 21 dropped or regenerated).
- **Risk:** Low for docs03 (README is the declared index); Medium for the diagram
  (visual value — regenerate rather than delete if kept). Confidence: High (stale).

### D5. README's Logging and Testing sections restate leaf maps and other docs

- **Evidence:** Logging (`README.md:912-1118`, 207 lines) is a leaf-by-leaf boundary
  essay restating `crates/log/src/plan.rs:1-100`, `src/logging.rs:1-47`, the README
  entry table (`:49-111`), and `docs/03:181-207` (a third copy). Testing
  (`README.md:1119-1387`, 269 lines): lint policy (`:1167-1201`) duplicates
  `Cargo.toml:118-132` + every tool manifest (D2); nextest rationale (`:1203-1228`)
  duplicates six `//!` blocks (D9); tempdir policy (`:1264-1275`) restates
  `crates/tempdir/src/lib.rs:1-70`; bridge (`:1318-1368`) restates `docs/05` §1/§7.
  Also the fast-resume contract bullet (`README.md:326-352`) is fully expanded at
  `:452-745` and again as `REPAIR_FLOW.md:1138-1224`.
- **Benefit:** ~200–280 lines if the user contract (flags/defaults/commands at
  `:860-863`, `:1126-1151`, unique skip/env facts `:1230-1258`) is kept and the rest
  becomes pointers.
- **Risk:** Medium — keep a pointer to `plan.rs` as canonical log rationale; verify
  each deleted rule exists in its canonical home first. Confidence: High (duplicate).

### D6. `docs/03` is the stalest document; `docs/02` restates what it defers to

- **Evidence (docs03):** 517 lines presenting plan-era text as current. §2 CLI
  (`:71-107`) restates README's flag/exit tables despite deferring to README
  (`:88-89`); §3 (`:109-141`) duplicates REPAIR_FLOW diagrams + README action
  graph; §7 Persistent (`:244-517`, 53% of the file) overlaps `docs/01:270-304`,
  README persistent contract, and `docs/04:848-882`. Unique keepers: §6
  not-implemented table (`:230-240`), §7.1 crate table (`:258-269`).
  **Evidence (docs02):** §1 says README is "the single authority" for exit
  codes/defaults (`docs/02-repair-chunk-spec.md:31-33`) then restates them
  (`:45-56`; same table at `README.md:310-325`, `docs/03:94-107`,
  `REPAIR_FLOW.md:222-246`). §0 constants (`:13-27`) duplicate `crates/model`
  values. Stale non-goal: `:10-11` lists "dispatcher persistent revisions" as not
  implemented (v1), contradicted by `:525` and the shipped `--with-persistent`
  tier. The core procedure (`:58-463`) is the algorithm spec — keep. §3 disk
  argument (`:464-501`) duplicates `README.md:1388-1421`.
- **Benefit:** ~150–200 lines (docs03) + ~40–60 (docs02) by pointer-ification,
  section by section.
- **Risk:** Medium-High if wholesale (docs03 is the only home of some rationale).
  Confidence: High (stale), Medium (savings).

### D7. Crate-level `//!` headers repeat one template in four homes per crate

- **Evidence:** 41 product-crate `lib.rs` headers total 978 lines (avg 24/crate).
  Outliers: `crates/tempdir/src/lib.rs:1-70`, `crates/log/src/lib.rs:1-51` +
  `crates/log/src/plan.rs:1-100`, `src/lib.rs:1-42`, `crates/proto/src/lib.rs:1-38`.
  The template paragraph ("shared logic-free leaf; caller keeps its own X; edit
  leaves it cached; thin shim compiles once") appears in `//!`, Cargo description,
  consumer Cargo comment, and README row — phrases: "keeps its own" ×64,
  "logic-free" ×20, "acyclic leaf" ×10, "thin shim" ×13 (product+tools).
  Log policy is stated four ways: `crates/log/src/lib.rs:3-24` ≈
  `crates/log/src/plan.rs:5-42` ≈ `src/logging.rs:3-29` ≈ `README.md:914-921`.
- **Benefit:** ~250–350 lines workspace-wide if headers target canonical 10–20
  lines (boundary + safety + example), `plan.rs` kept as the one long log home.
- **Risk:** Medium — safety content is unique and must stay:
  `crates/proto/src/lib.rs:24-38` (`chuncks`/tag-6 byte layout),
  `app/lock/src/lib.rs:13-40` (lock deletion/DoS), `crates/tempdir/src/lib.rs:14-30`
  (random names). Confidence: High (pattern), Medium (saving).

### D8. A few very long function docs carry the compaction cost; one is also stale

- **Evidence:** only 95 product doc blocks are ≥20 lines (2,972 lines) of 3,563 —
  target the tail, not mass trimming. `src/repair/file/mod.rs:221-299`
  (`reusable_verdict`, 79 lines) restates `verdict_is_reusable` (`:175-194`) and
  `mtime_predates_scan` (`:155-173`) in the same file (~50 lines pointer-able; keep
  the residual-risk bullets `:254-297`). `src/repair/purge.rs` states the
  expected-set/keep/marker rules three times (`plan_purge` doc `:29-70`,
  `keep_set` doc `:408-453`, `classify_purge_path_visible` doc `:503-540`, plus
  inline `:459-472`), then again in README/docs02/REPAIR_FLOW (~50–60 lines).
  **Stale inside that doc:** `src/repair/purge.rs:39-41` says v1 "only uses {latest Sophon
  manifest paths} — no dispatcher", contradicted by `:47-53` in the same doc (live
  query rels / on-disk mirrors) and by `docs/02:412-413`; its cross-reference
  "see README v1 limits" (`:40`) points at a heading that does not exist in README
  (actual: `docs/03:208`). Fix regardless of compaction.
- **Benefit:** ~100 lines + one correctness-of-docs fix. **Risk:** Medium (the
  coarse-mtime/clock residual in `src/repair/file/mod.rs:254-297` is real safety content).
  Confidence: High.

### D9. Repeated exact-template rationales (doctest mirrors, "leaves cached", historical notes)

- **Evidence:** "nextest has no doctest support, so the example is also run as a
  test" at `crates/log/src/lib.rs:48-51` + `:93-100`, `crates/tempdir/src/lib.rs:67-70`
  + `:308-314`, `app/test-fixtures/src/lib.rs:23-26`,
  `tools/capture/test-support/src/lib.rs:36-38`, `crates/log/src/test_support.rs:11`,
  `src/repair/test_support.rs:15-17`; canonical statement `README.md:1225-1228`
  (mechanism itself at `.config/nextest.toml:21-25`). The mirrored example/test
  *code pairs* are intentional coverage under the actual runner — keep both, cut
  only the prose. "Leaves … cached / compiles once" appears 16× in README alone
  (`:56-67,958-1073`) plus `Cargo.toml:307,317`, `src/lib.rs:36-38`,
  `app/test-fixtures/src/lib.rs:29`, `tools/capture/Cargo.toml:69,80-81`,
  `docs/03:30`. Historical "used to be inlined" notes repeat at split site +
  consumer + README (`Cargo.toml:304-313`, `app/test-support/Cargo.toml:18`,
  `crates/tempdir/Cargo.toml:27-31`, `README.md:1178-1184`).
- **Benefit:** ~75–110 lines. **Risk:** Low. Confidence: High (pattern).

### D10. Spec-vs-code duplication for the artifact bridge server; two stale spec spots

- **Evidence:** `docs/05` §4 (`docs/05-artifact-bridge-spec.md:262-524`, 263 lines)
  describes replay-server mechanics documented again in
  `app/test-fixtures/src/artifact_server.rs:1-72` + `:826-870,1006-1040`; §2.1
  (`:115-140`) repeats thin-shim rationale from `app/test-fixtures/src/lib.rs:21-30`;
  README `:1318-1368` restates §1/§7. Keep §1.1 (`:27-48`, the unique cross-tool
  claim). Stale spots: `docs/04:840-842` says filter/budget sharing with gircap
  "will be written more than once", contradicted by shared `crates/filter`
  (`Cargo.toml:236-238`); `docs/02:10-11` persistent non-goal (see D6).
  `REPAIR_FLOW.md` diagrams 1–3 (`:161-300`) duplicate README's action graph
  (`README.md:115-158`), and per-diagram footer boilerplate repeats ~16×
  (`:207-208,214-215,297,…`) where one global note exists (`:12-16`).
- **Benefit:** ~100–150 lines (docs05) + ~50 (REPAIR_FLOW prose). **Risk:** Medium
  (pick one canonical home per fact). Confidence: Medium-High.

### D11. Over-long crate `description` fields (readability only — deprioritize)

- **Evidence:** `crates/cli/Cargo.toml:6` (~190 chars) and siblings in
  `crates/fs-names`, `crates/audio-language`, `crates/retry`, `crates/tempdir`
  (`:6` each) paraphrase the crate `lib.rs:1` summary plus a "parameterised by
  each caller's…" clause.
- **Benefit:** 0 lines (single physical line each); crates.io/docs display only.
- **Risk:** Low. Confidence: High (duplicate), Low (value) — do last, if at all.

---

## 5. Negative findings — already optimized / already compact (do not re-land)

- **N1. Hash/scan engine is already single-pass and pooled.** Thread-local 512 KiB
  scratch (`app/util-hash/src/md5.rs:16-37`), per-file scratch/slice buffers reused
  across chunks (`src/repair/file/temp.rs:261-269`), one read answering whole-file
  MD5 + dest/source verdicts with unknown digests skipped, sorted-range detection,
  digests finalized once (`app/util-hash/src/md5.rs:232-324`). `--scan` verdicts are reused by writers
  under an mtime/length guard instead of re-reading (`src/repair/file/inplace.rs:236-258`,
  `src/repair/file/temp.rs:113-130`). Considered-and-rejected: hashing the temp file
  *during* writes to skip the promote re-read (`src/repair/file/temp.rs:500-506`) — the re-read is
  the correctness gate for length-based resume of an untrusted `_tmp` prefix
  (`src/repair/file/temp.rs:382-396`), and gaps are zero-filled after chunks (`src/repair/file/temp.rs:332-334`),
  so a write-time digest cannot be maintained without hashing the resumed prefix
  and interleaving gap fills. In-place verify is likewise already single-pass on
  success, with the redo tail reading once (`src/repair/file/inplace/verify.rs:27-47,91-115`).
- **N2. No fsync tax, no unbounded reads, no product polling sleeps.** `sync_all`
  exists only for small durable artifacts (`crates/util-path/src/atomic.rs:197-210`,
  config.ini writer); hot paths `flush()` only. Reads are capped
  (`read_capped*`, bounded `Take` at `app/util-hash/src/md5.rs:69-73`, lock body capped at
  `app/lock/src/lib.rs:441`). Retry waits are a shared per-file 5 s sleep budget
  (`src/repair/file/mod.rs:135-142`) with bounded `Retry-After`; every
  `sleep`/`recv_timeout` hit outside tests is a test harness. Download bodies are
  charged against a manifest byte budget with permits held through parse
  (`app/fetch/src/budget.rs:28-34` area).
- **N3. Concurrency discipline is sound.** File tasks run on the blocking pool
  (`src/repair/jobs.rs:265-266` area); scan/check/stat windows bounded by `--jobs`
  via `girpr-async-join`; zstd contexts pooled (`app/fetch/src/sophon/stream.rs:656-704`
  area); chunk base URL resolved once per file (`src/repair/file/mod.rs:780` area);
  HTTP idle pool sized `jobs × window` (`file/mod.rs:129-133`); manifest/patch/
  persistent fetches overlapped with `try_join!` (`src/repair/plan.rs:370-437`);
  disk-plan overlapped with scan (`src/repair/plan.rs:711-732`); dispatcher stamp GET
  prefetched beside master GET (`src/repair/persistent.rs:266-272`). Purge keys are
  folded once and shared via `Arc` (`src/repair/plan.rs:929-934`); the purge walk itself runs
  only when purge is wanted (`src/repair/plan.rs:909-967`), stats candidates in parallel over
  cached `DirEntry` metadata (`src/repair/purge.rs:94-98,184-187`), and
  already-published identical mirrors/markers skip rewrites
  (`src/repair/phases/post.rs:260-271` area). Staged-tier source re-validation is
  deliberate TOCTOU defense (`src/repair/file/inplace.rs:429-436`), not waste.
- **N4. Deliberate redundant checks that only look redundant.** The pre-decode wire
  count walk (`crates/proto/src/lib.rs` area, `app/fetch/src/sophon/stream.rs:57-59`) bounds allocation
  before prost decode — a security cap, not duplication to remove (R10 is about the
  *later* layers). The reuse slice is already read once (capture buffer feeds both
  digest and copy, `src/repair/file/temp/reuse_slice.rs:161-212`). Plan fingerprint
  is cached at construction precisely to avoid the quadratic; the doc says so
  (`app/repair-plan/src/plan.rs:269-277`) — do not "optimize" it further.
- **N5. Test infrastructure is mostly already shaped.** Root binaries grouped
  14→5 (`Cargo.toml:5-8,24-42`); thin shims compile helpers once
  (`tests/common/mod.rs:1-10` and tool equivalents); support libs are shared
  (`app/test-support`, `app/test-fixtures`, `crates/tempdir`,
  `crates/loopback-mock`); no fsync tax (`GIRPR_TEST_NO_FSYNC` via
  `.config/nextest.toml:44-64`); discarded-port (`127.0.0.1:0`) connects used where
  refusal timing matters (`tools/capture/tests/cli_contract.rs:19-27`); cross-process
  caches exist where nextest's process-per-test needs them (artifact manifest cache
  `app/test-fixtures/src/artifact_server.rs:925-995`, gircap shared bundle `tools/capture/test-support/src/bundle.rs:530-614`); the only
  run-locks are for plain `cargo test` (nextest isolation makes them no-ops);
  doctests mirrored as unit tests because nextest skips doctests
  (`.config/nextest.toml:21-25`); manual/bench suites excluded from the gate by
  design (`tools/capture/manual-tests/Cargo.toml:17-19`,
  `tools/sync/Cargo.toml:33-36`). Retry sleeps in tests use recording/zero sleepers
  (`crates/retry/src/lib.rs:262-292`).
- **N6. Docs that are already compact or deliberately unique — keep.** `docs/06`
  (101 lines, dense unique audit); `docs/01` evidence sections + citation convention
  (`docs/01-repair-findings-and-verdict.md:27-35`); `docs/04` §5–§6 pointer
  discipline (`docs/04-scope-limitation-spec.md:657-703` — the model pattern D6
  proposes propagating); REPAIR_FLOW "Locating a node" (`REPAIR_FLOW.md:77-157`,
  symbol search instead of line numbers); zero/low-comment manifests
  (`app/chunk-verify/Cargo.toml` 0 comments; `app/repair-plan`, `app/repair-policy`,
  `crates/path-shape`, `crates/time` ≤3); short `//!` headers (`crates/util-ini`
  9 lines, `app/line-reader` 10, `app/repair-plan` 11, `app/util-io`/`crates/hyp-wire`
  12, `crates/time` 13); unique safety docs listed in D7/D8. Brotli in dispatch is
  load-bearing (payload format, `app/dispatch/src/metadata.rs:16,146`), not a
  removable dep.
- **N7. Build profiles and feature hygiene are already tuned.** Dev
  `codegen-units=4` + `debug="line-tables-only"` (`Cargo.toml:373-375`, rationale
  `:364-372` — full PDBs were hundreds of MB per copied test binary); test
  `debug=0, codegen-units=4, incremental=false` (`:387-390`, rationale `:377-386` —
  a prior incremental cache reached ~141k files / 50 GB; do not re-enable);
  release thin-LTO + 1 unit + strip with unwinding kept for Drop cleanup
  (`:396-399`, rationale `:392-395`); bundled `rust-lld` linker measured on this
  host class (`.cargo/config.toml:1-7`). `futures-util` is `default-features=false`
  workspace-wide (`Cargo.toml:78`) with `std` only at shipped consumers (`:285`) —
  no futures-macro in the shipped build. `axum`/`tokio`/`postcard`/`junction`
  workspace deps are likewise `default-features=false` (`Cargo.toml:62,81,85,106`).
  No `[patch]`, no git deps, no duplicate direct version requests. Compression/TLS
  stacks are isolated in single leaves (brotli dispatch-only
  `app/dispatch/Cargo.toml:21`, zstd fetch-owned `app/fetch/Cargo.toml:38`).
  `codegen-units=4` is tuned to this 4-core host (`Cargo.toml:364-366`) — raising
  it needs per-host measurement, not a static change. No sccache/target-dir config
  exists; on-HDD hit rates for these small crates are doubtful and unmeasured.

## 6. Validation notes

- Static only: `git status` clean at `569c1e48` before/after; `cargo metadata` /
  `cargo tree` run with `--locked` (no lockfile mutation, no build, no binary run).
- Line counts: scripted count over `git ls-files` (`.rs` 405 files / 220,941 lines;
  comment-starting lines 59,706; `Cargo.toml` 54 files / 2,583 lines, 1,155 comment
  lines; `.md` 43 / 14,462). Test-target counts from `cargo metadata` (39 `test`
  targets + 1 `bench`, 51 workspace members — see §2 header for graph sizes).
- Every file:line above was read in this checkout during this pass. Where a finding
  rests on arithmetic (T1's 30 s, T5's dribble duration, R1's read counts) the
  arithmetic is stated in the finding so the implementing pass can re-check it.
- Build-graph counts (§2 header) are from `cargo metadata --locked --offline` and
  `cargo tree --locked --offline` (283 = girpr normal+build unique reachable; 440 =
  all lock packages incl. other-target/platform-gated ones). No builds were run, so
  B1/B2/B5 magnitudes are directional until a timed cold build on the HDD host.
