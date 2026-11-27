# Test-run optimization research: assumptions and findings

Static reading of the current tree plus measurements taken on this host
(Windows x86_64-msvc, rustc 1.100.0, 4 logical CPUs, project and temp on E: HDD,
`cargo-nextest 0.9.152`, `rust-lld`). Nothing below was implemented. Every claim
is a hypothesis to be validated when implementing; file/line references are
from this checkout and may drift.

The workspace already carries a first round of test optimization (root test
binary consolidation, in-memory girsync cache seam, structured repair
diagnostics, pure log helper, leaf-crate extraction, no-fsync hooks, pinned
toolchain, `rust-lld`, `profile.test debug = 0 / codegen-units = 1 /
incremental = false`, gated `bundle_shapes`, merged pure gircap clusters). Those
are treated as existing facts, not candidates. Two earlier documents in git
history — `docs/10-test-optimization-research.md` and `REFACTOR_PLAN/` (tasks
T01–T21, removed in `78741183`) — are prior art. This report does not repeat
their findings; it records what the current tree still shows.

## Measured baseline (this host, this tree)

| Measurement | Result |
| --- | --- |
| `cargo nextest run --workspace` | 2,370 passed, 8 skipped; summary **212.015 s** |
| Same command with build included | **297.8 s** wall (~85 s in build/link) |
| Sum of reported per-test seconds | **837.9 s** (~4× the wall, so near CPU/process saturated) |
| `target/` | **108.82 GB / 141,901 files**; `target/debug/build/` 80.47 GB / 105,243 files |
| PDB files under `target/` | **3,431 / 35.38 GB** |
| `target/debug/build/gircap/` | 2,300 fingerprint dirs; 74 contain an `out/gircap.exe` copy |

Highest cumulative test-seconds by suite: `gircap` 579 tests / 152.0 s,
`girpr::repair` 167 / 89.1 s, `girsync-cache` 130 / 67.1 s, `girsync::sync`
46 / 59.2 s, `girsync::compare` 14 / 54.3 s, `girpr` (lib) 237 / 44.7 s,
`gircap::capture_layout` 32 / 42.6 s, `girsync` (lib) 197 / 30.8 s. For
comparison, the earlier research recorded 2,183 tests / 171.2 s wall / 679 s
cumulative on the same class of host; the suite has grown by ~187 tests and
~41 s wall since then.

## Assumptions

**A1 — nextest process model.** `cargo nextest run` runs one OS process per
`#[test]`. A process-wide `OnceLock`, static fixture or shared server helps only
*within* one test, never across tests. Merging test functions removes process
spawns; parameterized macros add them. The 837.9 s cumulative versus 212 s wall
shows that process creation and binary loading are a first-order cost, not an
implementation detail. Sources: `.config/nextest.toml`, the measured baseline,
`app/test-fixtures/src/artifact_server.rs:830-838`.

**A2 — cold binary load is charged to the first tests of a suite.** In the
baseline, the first eight `girsync-cache` processes report 2.54–4.62 s each,
while the remaining 122 tests average roughly 0.03 s. The expensive cases are
pure `parse_cache_size_mib` assertions
(`tools/sync/cache/src/db/backend.rs:146-228`) that do no I/O themselves. The
measurement therefore reflects concurrent cold loads of a large test binary
from the HDD, not slow test logic. A similar shape is visible in other suites.

**A3 — rebuild unit.** Cargo fingerprints a package per (package, feature set,
profile, target). Editing any file in a package invalidates that target and all
downstream dependents. With `profile.test incremental = false` an invalidated
target is rebuilt from scratch. Build scripts default to "rerun when any file
in the package changes" unless they emit `cargo:rerun-if-changed`. Sources:
`Cargo.toml:366-380`, `crates/proto/build.rs:12-19`.

**A4 — the gate builds more than the product.** `README.md:382` names
`cargo nextest run --workspace --all-features` as the canonical gate;
`default-members = ["."]` (`Cargo.toml:44`) only helps plain `cargo build/test`.
The workspace has 53 members, including dev-tool crates with `rsa`/`brotli`,
`redb`, `criterion`, `prost-build` + vendored `protoc` and `axum` trees.
Feature unification means `--all-features` enables every test-support shim at
once. Sources: `Cargo.toml:41-44`, `tools/sync/Cargo.toml:140`,
`tools/capture/Cargo.toml:117-131`.

**A5 — prior no-fsync / scratch policy is in force.** `.config/nextest-test-env`
exports `GIRSYNC_TEST_DURABILITY=none`, `GIRSYNC_TEST_NO_FSYNC=1` and
`GIRPR_TEST_NO_FSYNC=1`; the two platform setup scripts copy them into every
test process. `crates/tempdir` supplies one scratch-tree policy. None of this
is a new candidate.

**A6 — sleeps are small and mostly hidden.** Real elapsed waits found in the
current suites: `tools/sync/leaves/src/heartbeat.rs:112,130` (40 ms and 20 ms),
`tools/sync/cache/src/open.rs:1562-1577` (up to 100 × 10 ms poll, exits early),
several 10 ms accept-loop polls in `tools/capture/src/blobs/tests.rs:103-149`,
and 1–10 ms sleeps in the ordered-window tests
(`tools/capture/http/src/tasks.rs:106,133`, `crates/async-join/src/lib.rs:311`,
`tools/sync/tests/rw_threads/limiter.rs:283`). Deadline guards (5–60 s) wake on
notify/channel and do not fire on a passing run. Re-adding longer waits, or the
"without fail-fast" control runs documented as absent at
`tests/repair_limits.rs:543-555`, is a regression.

**A7 — prior toolchain/linker choices are settled.** `rust-toolchain.toml:4`
pins `1.100.0` and `.cargo/config.toml:6-7` selects `rust-lld` for
`x86_64-pc-windows-msvc`. Both were measured wins on this host; they are facts,
not candidates. Linker and process-creation performance remain host-dependent.

**A8 — host dependence.** All figures are from a 4-core HDD host. The
RAM-disk differential scripts in `tests/scripts/io-profile/README.md:26-84`
exist precisely to separate sleeping from disk waiting. Any finding here is a
hypothesis for CI and must be re-measured there.

**A9 — a prior dependency optimization was deliberately reverted.** Commit
`b5eba55d` introduced a dependency-free std-only loopback mock; commit
`07812e2e` ("Replace hand-rolled scripted loopback server with wiremock")
replaced it with the current wiremock-backed leaf
(`crates/loopback-mock/Cargo.toml:23`, `crates/loopback-mock/src/lib.rs:1-8`).
The commit message records no reason. Any future attempt to remove wiremock
must first establish what the hand-rolled version failed to guarantee (HTTP
parsing, keep-alive, shutdown); the dependency cost alone is not sufficient
evidence.

## Findings

### Build and rebuild locality

**F1 — `girpr-proto`'s build script reruns on edits to the crate's Rust source.**
`crates/proto/build.rs:12-19` invokes `protoc_bin_vendored::protoc_bin_path()`
and `prost_build::Config::compile_protos()` but emits no `cargo:rerun-if-changed`
directive. Cargo therefore watches the whole package: an mtime-only touch of
`crates/proto/src/lib.rs` was observed to recompile `build_script_build`, run
the vendored protoc + prost generation again, and recompile the lib before any
dependent could be reused. The input is one 2,862-byte file
(`crates/proto/proto/Sophon.proto`); the generated types are consumed by the
root, fetch and capture trees. Fix: emit `cargo:rerun-if-changed=proto/Sophon.proto`
(and, if relevant, an explicit env directive) so that only a proto change
regenerates code. Validate by touching `src/lib.rs` and confirming the build
script is `Fresh`, then touching the `.proto` and confirming it reruns.

**F2 — `target/` keeps an unbounded per-build archive of test binaries and PDBs.**
Measured 108.82 GB / 141,901 files, 80.47 GB of it under `target/debug/build/`.
`target/debug/build/gircap/` alone has 2,300 fingerprint directories; 74 of
them contain an `out/gircap.exe`, and two sampled copies have *different file
IDs*, so these are real copies, not hardlinks. Older copies carry 155–166 MB
PDBs (dev-profile binaries built for `CARGO_BIN_EXE_gircap`), newest ones 19.6 MB
(test profile). Across `target/` there are 3,431 PDBs totalling 35.38 GB; only
15 are over 50 MB but they account for most of that. Every source edit creates
another hash-named directory; Cargo/nextest do not garbage-collect them. Fixes:
a one-time cleanup of stale `target/debug/build/*/<hash>/out/*.pdb` and the
associated binaries; a documented periodic `cargo clean` / `cargo clean -p`
step for this HDD workflow; and `debug = "line-tables-only"` for `[profile.dev]`
(`Cargo.toml:358-364`) so future `CARGO_BIN_EXE_*` copies carry line mappings
without multi-hundred-megabyte type information. Validate by measuring
`target/` size and PDB distribution before/after, and by confirming a debugger
still resolves source lines with line tables only. The earlier research (F5)
reported the disk bloat but not the per-nextest-build copy mechanism or the
dev-profile PDB lever.

**F3 — the canonical all-features gate builds a test binary whose tests never run.**
`tools/capture/Cargo.toml:117-131` gates `bundle_shapes` behind an empty
`manual-tests` feature because all three tests are `#[ignore]`d
(`tools/capture/tests/bundle_shapes.rs:213,371,466`). But `--all-features`
turns that feature on, so `README.md:382`'s
`cargo nextest run --workspace --all-features` compiles and links the binary for
zero executable cases. Verified: `cargo nextest list --workspace -E
'binary(bundle_shapes)'` lists nothing; with `--all-features --run-ignored all`
it lists exactly those three ignored cases. Fix: narrow the documented gate to `cargo nextest run --workspace` (the
test-support features it needs are already enabled through dev-dependencies),
or move the manually-gated binary into a package that is not a workspace member
so `--all-features` cannot reach it. A crate-level `cfg` is not sufficient by
itself: Cargo would still build and link an empty test binary. Validate with an
A/B clean build that the link step for `bundle_shapes` disappears and that no
required feature is lost.

### Nextest process model

**F4 — cold-start cost is paid once per large test binary per run, but by eight
processes at once.** Under the baseline, `girsync-cache` spends 67.1 s across
130 tests: eight processes at 2.5–4.6 s, the remaining 122 near 0.03 s
(A2). That is ~25 s of cumulative time attributable to loading the same test
image concurrently from the HDD. Fix candidates: fold the pure parsing cases
in `tools/sync/cache/src/db/backend.rs:146-228` into one labelled test so one
process pays the load; and trial a lower nextest concurrency for that binary
(e.g. a `threads-required` override or `--test-threads 2`) so fewer cold loads
overlap and share the page cache. Validate with serialized and parallel
timings, not wall time alone — lowering concurrency can trade wall for
cumulative time on a 4-core host.

**F5 — pure-test clusters still unmerged after the first round.** The first
round merged gircap's `config`, `select` and `measured_fixture` clusters, but
the current run still shows: `gircap` `verify::tests` 49 tests / 19.3 s,
`emit::index::tests` 38 / 18.4 s, `verify::materialize::tests` 23 / 9.1 s
(`tools/capture/src/verify/tests.rs`, `tools/capture/src/verify/mod.rs:79`,
`tools/capture/src/emit/index.rs:737-738`); `gircap-http` `http::tests` 49 /
13.1 s (`tools/capture/http/src/tests.rs`); the root lib binary has 212
`repair::*` unit tests / 40.1 s (`src/repair/`); `girpr-fetch` has 63 tests /
10.0 s and `girsync` (lib) 197 / 30.8 s. Each is a separate process whose body
is a short pure assertion. Fix: fold the tightest pure clusters into labelled
single tests with the assertion messages preserved, as was done for
`tools/capture/src/config/tests.rs:780`. Do not merge tests named in
`.config/nextest.toml` overrides, host-dependent skips, or log-capture users.
Validate that cumulative seconds drop and that every assertion still exists;
with ~0.1–0.15 s of process overhead per test, a cluster of 10 saves roughly
1 s cumulative, so prioritize the largest clusters.

**F6 — the same bounded-window/cancellation mechanics are proved four times in
four processes.** `crates/async-join/src/lib.rs:300-326` (ordered window),
`:359-394` (cancellation), `tools/capture/http/src/tasks.rs:100-115,117-154,156-189`,
`src/repair/file/mod.rs:1210-1240` (20-task window) and
`tools/sync/tests/rw_threads/limiter.rs:261-299` all assert the same indexed
bound / deterministic order / cancellation behavior with the same small sleep
or `yield_now` seams. Fix: keep the authoritative cases in `girpr-async-join`
and one consumer-level smoke per tool, dropping the exact duplicates. Validate
that each removed case's distinct premise (thread-pool vs indexed window,
panic payload, scoped-thread admission) is still asserted somewhere; the
rw-threads limiter is a different primitive and should be kept.

### I/O and fixtures

**F7 — three `girsync::compare` tests build their fixture through repeated
file-backed redb opens.** The suite's 14 tests cost 54.3 s; the three slowest
are `a_backup_record_is_offered_no_repopulation` 13.51 s,
`an_uncovered_record_fails_before_the_folder_side_is_resolved` 9.44 s and
`distrusting_a_record_does_not_make_it_uncovered` 7.53 s
(`tools/sync/tests/compare.rs:539,584,639`). Each calls `cmd_update` twice and
`cmd_compare` once or twice; every command opens a 1 MB redb cache file
(`tools/sync/cache/src/backend.rs:130-144`), and an earlier measurement on this
host records ~0.5 s for a file-backed open. The fixture is two directories with
one five-byte file. Fix: seed the two cache files directly through a small
test-only `CacheDb` helper (one open per file) and keep one end-to-end
`cmd_compare` assertion per case; or change the folder-side commands to the
existing in-memory seam (`tools/sync/test-support/src/lib.rs:93-102`) while
keeping the record file real, where the folder cache is not the subject.
Validate that the ordering assertion in
`an_uncovered_record_fails_before_the_folder_side_is_resolved` still observes
a real read-write folder cache.

**F8 — the artifact-server manifest cache is per-process under nextest.**
`app/test-fixtures/src/artifact_server.rs:821-867` documents four ~19 MiB
archives per `girpr` run and ~228 MiB re-read across twelve runs; its
`OnceLock` is explicitly process-global, which under nextest means per case
(`:830-838`). Fix: mirror capture's `shared_bundle` pattern — publish decoded
archives once under a content-keyed path in the ignored `target/` area and let
each case read that file — or serve the same bytes from one pre-warmed page
cache by shrinking the manifest set used by the replay fixture. Note that the
six bridge cases are `#[ignore]`d, so this cost is paid in the manual bridge
run, not the default gate. Validate with the io-profiler's read-byte counters
and confirm bundle isolation (`docs/05` §6.2) is unaffected.

**F9 — several large test payloads are pure property fixtures.** Examples:
`crates/digest/src/lib.rs:362` hashes `"a".repeat(1_000_000)`;
`crates/digest/src/stream.rs:442-455` hashes 100,000 bytes four times;
`tools/capture/hash/src/tests.rs:306,480` allocate 1 MiB and `:524` allocates
3.7 MB. These are assertion payloads, not protocol contracts. Fix: shrink to
the smallest size that still crosses the digest block boundaries the comments
depend on, and keep one large case per algorithm family if raw throughput is
itself under test. Validate that each comment's stated boundary condition still
holds. Do **not** apply this to `tools/capture/src/manifest/dump.rs:510-524`:
its `10_000_000` argument is a *gzip threshold*, not a body size — `captured()`
at `:336-378` builds only three entries.

**F10 — the standalone I/O profiler keeps a checked-in-adjacent target tree.**
`tests/scripts/io-profile/iot-bench/target/` holds ~0.03 GB / 265 files,
including a rustdoc tree, and is gitignored; `iotime/` has no target yet. It
does not enter any workspace build, but it slows tools that walk `tests/`.
Fix: delete the ignored `target/` directories when the sweeps are done, or
point the profiler at `E:\Symlinks\Temp\opencode` via `CARGO_TARGET_DIR`.

### Explicitly not recommended on current evidence

- Do not re-add sleeps or the "without fail-fast"/"without terminal 404"
  control runs; `tests/repair_limits.rs:543-555,618-740` explains why they are
  absent.
- Do not scale repair/capture fixtures down further; the standard fixture is
  64-byte chunks and capture's largest blob is pinned by assertions.
- Do not try to share `OnceLock` fixtures across nextest tests (A1), and do not
  add `rstest` or other parameterized macros to existing loop tables.
- Do not lower `GIRSYNC_CACHE_SIZE_MIB`; redb 5.0.0 treats it as a budget, not
  an up-front allocation.
- Do not re-recommend the already-landed no-fsync hooks, shared
  tempdir/test-support crates, leaf extraction, `profile.test` tuning, gated
  `bundle_shapes`, or merged gircap `config`/`select`/`measured_fixture`
  clusters.
- Do not remove wiremock from `crates/loopback-mock` as a build-hygiene change
  alone (A9); re-establish why commit `07812e2e` reintroduced it first.
- Do not rename or merge any test named in `.config/nextest.toml` overrides
  without updating those filters in the same change.
