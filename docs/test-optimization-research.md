# Test-run optimization research (temporary)

Temporary research input for a later implementation pass. This file is not a
living document: it is not listed in `docs/README.md`, and it is deleted with
the planning package that consumes it. Line numbers below belong to this
report only; retained documentation cites code by symbol (see
`docs/README.md`, "Citing code").

Scope: every project in the Cargo workspace (the `girpr` binary and its
leaves, `gircap`, `girsync`, `cache-json`, and the standalone bench /
manual-test / I/O-profile packages), optimizing for the host disk: the
repository, `target/`, and the temp directory all live on HDD `E:`.
This pass is standalone research; it does not re-litigate earlier
optimization passes except where a previous fix has a remaining gap.

## Method and assumptions

- Inventory by source inspection and search: 412 `.rs` files outside
  `target/` and `reference-projects/`, ~2,834 `#[test]` / `#[tokio::test]`
  attributes, 51 workspace packages (`cargo metadata --no-deps`), 18
  declared `[[test]]` roots plus one lib-test binary per library package.
- Measured on this checkout (read-only directory walks): main `target/`
  holds 126,038 files / 57.6 GB; `target/debug/build/` holds 9,473
  hash-named package directories; the standalone packages carry their own
  targets (see F2).
- Host facts verified in this session: 4 logical cores
  (`NUMBER_OF_PROCESSORS=4`), `TEMP`/`TMP` point at
  `E:\Symlinks\Temp`, so `std::env::temp_dir()` scratch trees are on the
  same HDD as the project. No alternate disk is proposed anywhere below.
- No test suite was run for this report and no wall-clock timings were
  taken. Every benefit stated is therefore a hypothesis to validate by
  timing the affected gate before and after the change (commands in
  `docs/girpr/development.md`, "Build checks and workspace hygiene").
  Counts (call sites, files, bytes) are measured; speedups are not.
- The `girpr` binary was not executed during this research.

## Findings

### F1. The documented gate compiles the workspace three times

Evidence: `docs/girpr/development.md:148-150` prescribes, back to back,

```powershell
cargo check --workspace --all-targets --all-features
cargo clippy --workspace --all-targets --all-features
cargo nextest run --workspace
```

`cargo clippy` performs the same type-checking pass as `cargo check`
(with the Clippy driver in place of rustc), so the first command's
result is subsumed by the second when both use identical flags.
`--all-features` additionally compiles feature combinations the test
build never links (the suite enables its test-support features through
dev-dependencies instead; see the per-manifest dev-dependency comments,
e.g. `Cargo.toml:201-210`).

Benefit: dropping the separate `check` pass removes one full
workspace metadata + type-check sweep over ~69 targets from every gate
run on HDD; aligning the clippy feature set with the test build removes
the all-features-only compilation on top of that.

Risk: if a future clippy invocation is ever run with fewer targets or
features than the check it replaces, a coverage hole opens silently.
The replacement must keep `--workspace --all-targets` identical, and
the one combination the test build cannot reach (features only
reachable via `--all-features` on shipped code) still needs one
all-features compile somewhere — it can be scoped to libraries
(`--lib --bins`) instead of all targets.

### F2. Standalone packages duplicate dependency builds in private `target/` dirs

Evidence: measured on this checkout —
`tools/capture/manual-tests/target/` 14,501 files / 5.6 GB,
`tools/sync/bench/target/` 2,876 files / 0.64 GB, plus the two
I/O-profile tools at ~0.01 GB each. Both packages are deliberately
separate workspace roots so the main gate cannot reach them
(`tools/sync/bench/Cargo.toml:40-42`,
`tools/capture/manual-tests/Cargo.toml:17-19`), and each therefore
recompiles the shared dependency tree (gircap/girsync and deps) into
its own target directory on the same HDD.

Benefit: pointing all standalone roots at the main `target/` (via
`CARGO_TARGET_DIR` in the run commands, or a `target-dir` entry in
`.cargo/config.toml`) removes ~6.2 GB of duplicated artifacts and lets
a bench/manual run reuse the deps the workspace gate already built,
instead of paying a second full dependency compile read+write cycle.

Risk: alternating commands with different feature sets against one
target dir is supported by Cargo fingerprints, but the bench profile
settings carried in `tools/sync/bench/Cargo.toml:47-50` must remain
the ones the bench build actually uses. The standalone-workspace
property that keeps these targets out of the gate is unaffected by
sharing a target directory; that property must be re-verified, not
assumed, after the change.

### F3. `target/debug/build/` copy accumulation outruns the manual cleanup

Evidence: measured 9,473 hash-named directories under
`target/debug/build/` on this checkout. The growth mechanism and the
cleanup script are already documented
(`docs/girpr/development.md:162-185`,
`tests/scripts/clean-target-copies.ps1`), but the prescription is
"run periodically, by hand", and the on-disk count above shows the
manual cadence is not keeping up: every source edit leaves another
binary copy per affected target, on HDD.

Benefit: wiring the existing script into the end of the gate (or a
cargo alias run after test sessions) bounds the growth without any
new mechanism; the script already keeps the newest exe/pdb pair per
binary per package, so a current build/test reference survives.

Risk: low, provided it never runs concurrently with a build/test
(the script's own stated constraint). Deleting copies a running
debugger holds open fails harmlessly on Windows (delete refused),
but the sequencing should still be "between sessions".

### F4. ~69 test binaries are linked per full-workspace run; girsync's four roots are the remaining merge candidate

Evidence: `cargo metadata --no-deps` reports 51 library packages and
18 `[[test]]` roots. The grouped-root pattern (one root per group,
`autotests = false`) is already applied to girpr (`Cargo.toml:5-8`,
roots at `Cargo.toml:24-42`), gircap, and girsync. Girsync still
declares four roots (`tools/sync/Cargo.toml:29-43`: planner, commands,
apply, reporting), each linking the girsync lib tree separately;
gircap declares `capture` + `bundles` plus the two roots that must
stay separate because nextest `success-output` overrides name them
(`.config/nextest.toml:199-212`).

Benefit: merging girsync's four roots into one (the pattern
`tests/repair.rs` already uses for nine modules) removes three link
passes of the girsync tree from every girsync edit-and-test cycle.
Merging gircap's `capture`/`bundles` removes one more. Link output
writes are pure HDD traffic under the test profile (`debug = 0`).

Risk: one large root is one large rustc invocation — peak memory and
per-invocation latency rise, and a compile error's blast radius
grows. Nextest parallelism is unaffected (it forks per test case).
The two pinned gircap roots (`case_coverage`, `differ_smoke`) must
not be merged: their override filters name the binaries
(`.config/nextest.toml:199-212`). Validate by timing a girsync-lib
edit rebuild before/after; do not merge on faith.

### F5. Nextest parallelism is unpinned on a 4-core HDD host

Evidence: `[profile.default]` in `.config/nextest.toml:88-99` sets
only `failure-output` and `slow-timeout`; no `test-threads` /
`threads` setting exists anywhere in the file. Nextest's default is
one concurrent test process per logical core (its `-j` /
`--test-threads` flag, env `NEXTEST_TEST_THREADS`). The host has 4
cores. During the run phase, four IO-heavy test processes therefore
create scratch trees, bind loopback servers, and delete trees against
one HDD spindle simultaneously; the linked binaries themselves are
also read from the same disk at process start.

Benefit (hypothesis): pinning a lower test-thread count for the
workspace gate (profile setting is the durable form) can reduce seek
thrashing enough to offset the lost parallelism for the IO-bound
majority of cases, and makes gate wall-time more reproducible.

Risk: CPU-bound suites (pure unit tests) genuinely benefit from 4
workers and would slow down. This needs a measurement split (IO-heavy
integration binaries vs pure lib tests) before pinning anything;
nextest per-profile overrides can express the split if the numbers
support it. Do not pin blind.

### F6. Test-fixture redb commits pay durable-commit fsyncs for setup data

Evidence: 57 `.commit().unwrap()` fixture call sites outside the
I/O-profile tool (measured), heaviest in `app/fast-resume/src/write.rs`
(12), `src/repair/session.rs` (10), `crates/redb-batch/src/batch.rs`
(8), `app/fast-resume/src/db.rs` (8). These open write transactions
with redb's default durability, which is synchronous (the production
batched writers pin `Durability::Immediate` explicitly at
`crates/redb-batch/src/batch.rs:95-101`; the I/O-profile tool opts
out per transaction at `tests/scripts/io-profile/iot-bench/src/main.rs:205-206`
precisely because the default is durable). Production batching
commits every 50 ops / 256 MiB / 5 s (`crates/redb-batch/src/batch.rs:34,40,45`),
so a small test dips into fsync territory mostly at fixture build and
final flush — small counts, but each is a seek + rotational latency
on HDD, multiplied across hundreds of db-touching tests (201
`Database::create` / open-style call sites measured workspace-wide).

Benefit: a test-only fixture helper that sets
`Durability::None` on its setup transactions removes those fsyncs;
the data is rebuilt per test and crashes are not under test there.

Risk: production-path commits must stay `Immediate` — they are
already pinned by unit tests (`app/fast-resume/src/write.rs:654-656`,
`crates/redb-batch/src/batch.rs:394`). The change must touch only
fixture/setup transactions, never the writers under test.

### F7. Girpr's fast-resume durability has no test seam, unlike girsync's

Evidence: girsync carries its flush policy as injected data —
`TestHooks.no_fsync` (`tools/sync/src/config/common.rs:101-110`),
honored at the copy site (`tools/sync/src/commands/sync/apply/copy.rs:266-267`),
defaulted on by the in-process harness
(`tools/sync/test-support/src/lib.rs:585-587`). Girpr has the
equivalent precedent only for `config.ini` writes, via the
runner-exported `GIRPR_TEST_NO_FSYNC` env hook
(`crates/util-ini/src/ini.rs:315-328`, call site `ini.rs:718`;
`.config/nextest.toml:40-51`). The fast-resume writer's durability
setter is `pub(crate)` (`app/fast-resume/src/write.rs:316-325`), so
integration tests in `tests/fast_resume.rs` (19 `#[tokio::test]`
cases) cannot relax commits at all: every run commits durable.

Benefit: a data-carried test seam mirroring girsync's (a field on
the test-support run context rather than another env var — girsync
deliberately rejected env hooks for its binary,
`.config/nextest.toml:44-51`) would let the fast-resume integration
cases skip commit fsyncs. Each such run also creates a fresh redb
file; that part is irreducible without an in-memory backend, which
girpr's state layer does not have.

Risk: moderate. Durability is a stated contract of the record
(`app/fast-resume/src/lib.rs:16-20`); relaxing it in tests can hide
a regression where a production commit silently becomes undurable.
Mitigation: keep the leaf-level pins (`write.rs:654-656`) and at
least one integration case per commit path running with production
durability. The env-var route already taken for util-ini is the
cheaper existing pattern, but it is exactly what girsync's design
notes argue against for spawned suites; choose deliberately.

### F8. Girsync file-cache cases that never read the cache file still build one

Evidence: the harness already provides the downshift —
`sync_mem` / `update_mem` / `compare_mem`
(`tools/sync/test-support/src/lib.rs:153-158,171-176,213-220`)
exist, in the support crate's own words, for cases that assert
records or trees "rather than the `girpr-cache` file itself",
avoiding "creating, fsyncing and reopening a 1 MB redb file"
(`tools/sync/test-support/src/lib.rs:592-596`). The raw file-backend
runner is kept "for the cases that read the cache file the run left"
(`tools/sync/tests/sync.rs:70-82`), yet `tools/sync/tests/sync.rs`
still calls the file-backend `sync(` 19 times and `update(` 18 times
against `sync_mem` 11 times (measured). `recs_of` works against the
memory backend too (`update_mem` doc, `lib.rs:151-152`), so rows
read-back is not by itself a reason to stay on the file backend.

Benefit: each converted case drops a 1 MB file create + durable
commits + read-only reopen, and also drops the cache backup-publish
(see F9). This is the largest per-case IO saving available in the
girsync suite without touching production code.

Risk: the in-memory registry is process-shared and path-keyed
(`lib.rs:576-580`); cases that run two commands on the same folder
and expect a cold cache must call `forget_memory_cache`. Cases that
assert the cache *file's* bytes or existence must stay on the file
backend. The audit is per-case; budget for reading each call site's
assertions, not a mechanical rename.

### F9. Cache backup-publish flushes unconditionally, including in tests

Evidence: `flush_copy` opens the finished copy and `sync_all`s it
before publishing under its final name
(`tools/sync/cache/src/backup/publish.rs:123-134`). Unlike the copy
path's flush (F7), there is no `no_fsync` gate on this one: every
file-backend cache publish in every cache test pays a full-file
fsync of a ~1 MB redb copy, plus the copy itself.

Benefit: any seam that lets non-publish-focused tests skip it (the
F7/F8 conversions remove most exposure; cache-crate tests that do
not assert publish durability could take the rest) saves a
rotational-latency fsync per publish.

Risk: the flush-before-name ordering is the publish atomicity
argument (comment at `publish.rs:125-126`); production behavior must
not change. Conversion-first (F8), seam only if measurements justify.

### F10. TempDir pays repeated directory syscalls per test

Evidence, all in `crates/tempdir/src/lib.rs`: `TempDir::new`
re-runs `create_dir_all(root())` on every call (`lib.rs:165-166`;
649 `TempDir::new` call sites measured); `TempDir::absent` creates
the root, creates and deletes a probe file, and stats the candidate
(`lib.rs:110-134`; 13 call sites); `TempDir::at` tries `remove_file`
then `remove_dir_all` then a metadata check (`lib.rs:211-217`);
every `Drop` ends with a `symlink_metadata` leak probe
(`lib.rs:283-289`). On HDD each of these is a directory-entry seek;
multiplied by ~2,834 tests they are real, if individually small,
traffic. The root is never deleted by design (`lib.rs:42-45`), so
re-creating it per call buys nothing after the first.

Benefit: memoizing root creation per process (`Once`) removes one
`create_dir_all` (several component stats) per test tree. Narrower
still: the Drop probe could be skipped when the removal just
succeeded by construction (tempfile-owned trees, `lib.rs:271-278`).

Risk: low for the `Once` (documented invariant: nothing removes the
root). The `absent` probe exists to guarantee the handed-out name
was free under the root even against a killed run's leftovers
(`lib.rs:99-108`); replacing it with a pid+counter name weakens
that guarantee — leave `absent` alone unless measured otherwise.

### F11. Fixture file writers re-create parent directories per file

Evidence: `wfile` calls `create_dir_all(parent)` before every write
(`crates/tempdir/src/test_support.rs:74-80`); `write_game_file` does
the same (`test_support.rs:286-293`). 305 `create_dir_all` call
sites exist in test code (measured). A fixture tree of N files in
one directory pays N mkdir-component stats/walks on HDD.

Benefit: a per-process memo of created parent paths in these two
helpers (keyed by canonical parent path) collapses repeated calls
to one walk per directory per test process. Under nextest each test
is its own process, so the memo's lifetime matches the test's.

Risk: low, but the helpers are shared by threaded `cargo test` runs
too; the memo needs synchronization (a `Mutex<HashSet<PathBuf>>` or
`thread_local` with care) and must not cache across roots that a
test deletes mid-flight (`TempDir::at` clears chosen paths —
`lib.rs:207-224`). Invalidate-by-construction is hard; a safer
variant is memoizing only within a single builder call that writes
a whole tree. Measure first; this is a small win.

### F12. Fetch deadline tests still burn real wall-clock time per case

Evidence: the HYP dribble fixture sleeps per byte
(`app/fetch/src/hyp.rs:1032-1039`, sleep at `:1033`), consumed by
`a_sub_deadline_byte_dribble_still_hits_the_fixed_body_deadline`
(`hyp.rs:1229-1262`, deadline 100 ms at `:1230`), and the stalled-body
cases run against real 20 ms deadlines (`hyp.rs:1061-1109`). The
parallel Sophon-stream cases already run on a paused clock
(`app/fetch/src/sophon/stream.rs:1435,1476,1519`,
`#[tokio::test(start_paused = true)]`), and the report ticker tests
do the same (`app/report/src/tests.rs:206-210`). A prior pass already
shrunk these deadlines (see git history), so what remains is the
floor: each case costs its deadline in real time, serially, and is
exposed to timing flake under HDD contention — a flake costs a full
rerun, which dwarfs the saved milliseconds.

Benefit: moving the deadline-logic cases to paused clocks removes
both the wall time and the load sensitivity. The 5 s outer
`tokio::time::timeout` guards would remain the only real-time waits.

Risk: paused-clock auto-advance interacts with real loopback TCP
tasks; a case can stall until the outer timeout if the runtime
never goes idle waiting. Each converted case needs a proof run,
and at least one real-socket dribble case should stay. The dispatch
prefetch tests' real 20 ms `SlowFetcher` sleep
(`app/dispatch/src/tests.rs:1426`) is the same shape at smaller
scale; convert only if touched anyway.

### F13. The girsync criterion bench rebuilds its whole fixture every sample

Evidence: both bench loops use `iter_batched` with
`BatchSize::LargeInput` (`tools/sync/bench/benches/tree_shapes.rs:223,236`),
so every criterion sample writes a fresh tree (2,000 tiny files at
scale 1, or 4 × 8 MiB large files) and deletes it — the dominant
cost of a bench run on HDD is fixture churn, not the measured walk
or hash. The walk and hash are read-only operations over the tree.

Benefit: building each shape once per benchmark function (and
re-walking/trusting input immutability) cuts bench wall time by
roughly the fixture-build share; the bench is hand-run only, so
this buys developer time, not gate time.

Risk: measurement validity. Re-walking one tree measures the
OS-cache-hot path; rebuilding per sample measures closer to cold
reads. If changed, the bench header must say which it now measures.
Low priority: hand-run only, outside every gate.

### F14. Test-only duplicate dependency versions (low priority)

Evidence: `cargo metadata` shows duplicate versions in the resolved
graph — `base64` 0.22.1 (via wiremock 0.6.5) beside 0.23.1,
`hashbrown` 0.14.5 (via ordered-multimap) beside 0.17.2, `shlex`
1.3.0 (via trycmd 1.2.1) beside 2.0.1, `syn` 2.x beside 3.0.10.
Wiremock enters through the loopback-mock leaf
(`crates/loopback-mock/Cargo.toml`, `wiremock = { workspace = true }`);
trycmd serves exactly one snapshot file (`tests/cmd/help.trycmd`,
consumed at `tests/cli_contract.rs:137-142`).

Benefit: replacing the trycmd snapshot with an in-process
`render_help` comparison (clap introspection is already used for
flag presence in the same file, `cli_contract.rs:152-160`) drops
trycmd + shlex 1.x from the test-only build graph. Unifying the two
mock stacks (wiremock-backed loopback leaf vs the axum-based
`app/test-http` / capture test-support servers) would drop the
wiremock tree, but that is a larger migration.

Risk: trycmd exists to pin real rendered layout including program
name normalization; an in-process render must reproduce argv[0]
handling exactly or the snapshot stops pinning what users see.
Duplicate-version compile cost is paid once per dep change, not
per run — hence low priority. Investigate only if a test-build
change forces the area anyway.

## Negative findings (already well-shaped for HDD — do not churn)

- **Cargo profiles.** Test profile is `debug = 0`,
  `codegen-units = 4`, `incremental = false` (`Cargo.toml:243-246`);
  dev keeps `line-tables-only` specifically to shrink the per-edit
  binary copies (`Cargo.toml:220-231`); bench overrides LTO/strip
  (`Cargo.toml:257-266`, mirrored in the standalone bench manifest).
  Incremental-off is a deliberate, documented disk bound (~50 GB
  witnessed historically), not an oversight (`Cargo.toml:238-242`).
  `rust-lld` is the configured MSVC linker (`.cargo/config.toml:6-7`).
  Revisit none of these without new measurements.
- **Grouped test roots.** `autotests = false` with one root per
  group is already applied in girpr, gircap, and girsync (F4 is
  only about the remaining girsync/gircap root count). The two
  gircap roots pinned by nextest name filters must stay separate.
- **Nextest process isolation + scratch policy.** Random-named
  per-test trees under one recognizable root, removed on drop
  (`crates/tempdir/src/lib.rs:12-45`), are what make the suite safe
  under both nextest and threaded `cargo test`. The per-test
  process overhead is the price of that safety; F5/F10 trim around
  it without removing it.
- **Existing fsync skips.** `GIRPR_TEST_NO_FSYNC=1` is exported by
  the runner setup script and forwarded to spawned binaries
  (`.config/nextest.toml:38-67`, `.config/nextest-test-env`,
  `crates/tempdir/src/test_support.rs:358`), covering the
  `config.ini` durable write (`crates/util-ini/src/ini.rs:718`).
  Girsync's copy flush is skipped by default in its harness (F7).
  The remaining unconditional flushes are redb commits (F6/F7) and
  the cache publish (F9).
- **In-memory cache seam exists and is used.** `*_mem` runners and
  `forget_memory_cache` are in place (F8); the finding is only
  about leftover file-backend call sites.
- **Paused clocks where they fit.** Sophon-stream deadline cases
  and the report ticker use `start_paused` (F12); retry tests
  inject a recording sleeper instead of waiting
  (`crates/retry/src/lib.rs:734-768`). These are the model for any
  F12 conversion.
- **Measurements are out of the gate.** Hash/scan throughput cases
  are `#[ignore]`d and env-sized
  (`app/util-hash/src/md5.rs:1001,1056`); the criterion bench is a
  standalone package the gate cannot compile (F2/F13); the
  full-capture `bundle_shapes` cases are `#[ignore]`d in a
  standalone package (`tools/capture/manual-tests/Cargo.toml:7-9`,
  `tests/bundle_shapes.rs` in that package); the artifact bridge is
  `#[ignore]`d and hand-run over a real bundle
  (`tests/artifact_repair_bridge.rs:882`,
  `.config/nextest.toml:219-232`). None of these need scale
  reductions for gate time.
- **Binary spawns are already downshifted where safe.**
  `tests/cli_contract.rs` classifies most argument cases in-process
  (`usage_rejection`, `cli_contract.rs:101-132`) and spawns the real
  binary only for the process-level pins (exit code 1 vs clap's 2,
  `--help` exit 0). Girsync's `output.rs` uses in-process
  `captured`/`logged` runners for all but the true process cases
  (`tools/sync/tests/output.rs:41-75`). Gircap's layout suite drives
  in-process `run::*` APIs except the one retry case needing a
  child env var (`tools/capture/tests/capture_layout.rs:24-33`).
  The remaining spawns (`tests/process.rs`, the bridge) pin
  process-level contracts by design; F7's seam must not be used as
  a pretext to spawn more, nor these removed without replacement
  coverage of exit codes and argv handling.
- **Persistent fixtures are already minimal.** The canonical inputs
  total ~47 KB and reach tests via `include_bytes!`/`include_str!`
  at compile time (e.g. `tests/repair_persistent.rs:24-28`,
  `app/dispatch/src/tests.rs:39-62`) — no per-test fixture copying
  from disk. The dispatch samples are read the same way
  (`app/dispatch/src/tests.rs:1387`). Nothing to win here.
- **Doctests.** Nextest cannot run them; the two lib-doc examples
  are mirrored by unit tests (`.config/nextest.toml:15-19`). The
  mirror is duplicated assertion text but zero extra gate builds;
  not worth restructuring.
- **Python probe.** `python()` spawns up to two probe processes
  (`tools/capture/test-support/src/python.rs:10-17`) but is called
  only by the two python-gated suites
  (`tools/capture/tests/case_coverage.rs:103,183`,
  `tools/capture/tests/differ_smoke.rs:67`); under nextest each
  test is its own process anyway, so caching cannot help the gate.
  Leave it.

## Suggested validation order for the implementation pass

1. F1 (gate command shape) and F2 (shared target dir): pure build
   configuration, measurable immediately by timing the gate and by
   `target/` size after a bench/manual run.
2. F8/F9 (girsync file-backend audit): per-case IO removal with
   existing seams; validate by re-running the girsync suites.
3. F6 (fixture commit durability): mechanical, leaf pins already
   guard the production contract.
4. F3 (cleanup wiring), F10/F11 (TempDir/helper syscalls): small,
   safe, measure by suite wall-time delta.
5. F4/F5/F12/F7: each needs its own before/after timing or proof
   run; treat as experiments, not scheduled wins.
6. F13/F14: only when the area is touched anyway.
