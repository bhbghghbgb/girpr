# Workspace optimization research: assumptions and findings

Static reading of the current tree. Nothing below was implemented. Every item is
a hypothesis to be validated when implementing; file/line references are from
this checkout and may drift. This pass covers the product, the dev tools, the
build/test harness and the artifact/diagnostic pipeline — not just test-run
time.

The report contains only assumptions and findings. "Benefit" columns describe
the expected direction of a change, not an implementation order. Items marked
*already correct* are negative findings recorded so a later pass does not
re-land them.

## Assumptions

**A1 — workload shape.** The expensive runs are: repairing a large install
(10⁴–10⁵ planned files, files hundreds of MiB, chunked at ~690 KiB), syncing a
large tree with per-file digests, and capturing/verifying a ~120 MB gircap
bundle (83 files, two ~26 MB assembled files, two ~10 MB gzipped manifests).
Files are mostly large and sequential. Small-fixture tests do not exercise the
costs below.

**A2 — host dependence.** Project, `target/` and temp are on E: HDD; the host
has 4 logical CPUs. Any timing claim is a hypothesis for another host and must
be re-measured. CPU/allocator savings and syscall counts are more portable than
wall-clock figures.

**A3 — byte contracts are pinned.** Stdout record stream and its key order,
manifest/protobuf wire bytes, JSON key order, timestamp spellings, warning and
error text, and gircap's A16 proof are asserted by tests. Behaviour changes are
permitted for this pass, but a change that alters a machine contract needs its
tests and the contract table updated in the same change. Diagnostic output is
the one area explicitly allowed to shrink when that skips work.

**A4 — already-landed optimizations are facts, not candidates.** Present in
the tree: `cargo:rerun-if-changed` in `crates/proto/build.rs:12`;
`profile.dev/test/release` tuning and `rust-lld` (`Cargo.toml:358-396`,
`.cargo/config.toml`); no-fsync test hooks (`.config/nextest.toml`); root test
binary consolidation; leaf-crate extraction; in-memory cache seam; merged pure
test clusters; `pool_max_idle_per_host` exists but is low (see F22).

**A5 — retry shape.** `BackoffPolicy::real()` is base 1 s, multiplier 2, jitter
±50 %, cap 30 s (`app/fetch/src/retry.rs:37-49`). Five attempts therefore sleep
~15 s mean (7.5–22.5 s range). Attempt counts are hard-coded at five in JSON
APIs (`app/fetch/src/hyp.rs:354,454`), blobs (`app/fetch/src/sophon/stream.rs:646-647`),
persistent blobs (`app/fetch/src/persistent.rs:44`) and per-file repair
(`src/repair/file/mod.rs:107-108`). The loops are nested; tests pin attempt
counts and hit counts.

**A6 — concurrency limits today.** `--jobs` default 4 / max 1024
(`src/cli.rs:24-33`) bounds file, scan, check and persistent-asset windows; the
in-place chunk window is a hard-coded 4 (`src/repair/file/inplace.rs:34-42`);
manifest fan-out is 4 (`src/repair/phases/manifest.rs:41-76`); HTTP idle
connections per host are 16 (`app/fetch/src/hyp.rs:295`); tokio worker count is
host-derived and independent of `--jobs` (`src/main.rs:52-65,98-100`).

**A7 — determinism premises.** A digest-verified protobuf decode is
deterministic, so repeating it cannot change the answer. First-sighting and
first-match ordering in reuse maps and patch dedup is part of the published
byte behaviour and must survive any indexing change.

**A8 — durability and lock scope are correctness contracts.** Per-file
`sync_all` (`tools/sync/src/commands/sync/apply/copy.rs:86-93`), atomic-publish
fsyncs (`app/util-path/src/atomic.rs:173-192`), the single-writer lock held for
the whole execute phase (`src/repair/mod.rs:1092,1094-1215`) and the girsync
cache sidecar lock (`tools/sync/cache/src/open.rs:298-393`) are deliberate.
They are reported only where a narrower, provably equivalent form may exist.

**A9 — `unsafe_code = "deny"`** is workspace-wide (`Cargo.toml:117`). SIMD or
positional-I/O intrinsics need a separate leaf with an explicit lint exception;
the dependency cost must be justified by measurement.

**A10 — nextest process model.** One OS process per `#[test]`; a process-wide
`OnceLock` or shared server helps only inside one test, never across tests.
Process creation and cold image load from HDD are first-order costs.

**A11 — no cross-run manifest cache by design** (`README.md:347-352`,
`src/repair/phases/manifest.rs:9-11`). Any cache proposal changes disk usage of
a tool whose purpose is minimal extra disk, and would need an explicit control.

## Findings

### 1. Retry, timeout and network policy

**F1 — nested retry amplification.** Five file attempts each containing a
five-attempt blob retry give ~135 s mean pure sleep (up to ~200 s) for a
permanently failing file; the source itself documents "~125 s of pure retry
sleeping" (`src/cli.rs:226-231`, `src/repair/file/mod.rs:107-108`,
`app/fetch/src/sophon/stream.rs:646-652`). No CLI flag or wall-clock budget
exists for attempts/base delay. Benefit: a shared deadline or a collapsed inner
budget turns minutes of sleep into seconds and makes failure fail-fast.
`--fail-fast` already caps a file to one attempt but is opt-in.

**F2 — deterministic protobuf parse failure is retried five times.**
`app/fetch/src/sophon/stream.rs:205-222` verifies decompressed MD5 first, then
maps *any* parse error to `Retry::Retry`. The JSON and persistent paths already
treat deterministic verify/parse failures as `Fatal`
(`app/fetch/src/hyp.rs:390-400,485-495`, `app/fetch/src/persistent.rs:161-165`).
Benefit: ~15 s and four identical CDN requests saved per malformed manifest.
Directly analogous to the existing checksum policy two lines above.

**F3 — JSON APIs refuse all non-2xx as fatal.** `app/fetch/src/hyp.rs:357-369`
and `:460-469` bypass the shared classifier that marks 408/429/5xx retryable
(`crates/retry/src/lib.rs:26-41`); blob and persistent paths use the classifier
(`app/fetch/src/sophon/stream.rs:173-179,506-509`,
`app/fetch/src/persistent.rs:135-145`). A transient 503 on `getGameConfigs`,
`getBuild` or `getPatchBuild` fails the run. Benefit: availability; a small
dedicated budget would be a tradeoff against current fail-fast, not a pure win.

**F4 — no `Retry-After`, and dispatcher metadata has no deadline at all.**
Nothing in production reads the header. `HttpTransport::bytes`
(`src/repair/persistent.rs:84-111`, sync by design at `:80-83`) does a
`Handle::block_on` GET with no timeout and no retry; a stalled host hangs the
run. `app/dispatch/src/metadata.rs:354-409` has three sequential GETs. Benefit:
removes an unbounded stall and avoids both premature 429 retries and overlong
sleeps.

**F5 — three persistent manifest GETs are sequential.**
`app/fetch/src/persistent.rs:174-186` awaits each descriptor in a `for` loop;
the doc at `:121-123` explicitly leaves concurrency to the caller, and the
product caller (`src/repair/persistent.rs:173-193`) does not add it. Each GET is
fully retried with a 30 s body deadline and up to 16 MiB body. This branch is
one of five `tokio::try_join!` branches (`src/repair/mod.rs:369-447`), so its
latency is on the plan-phase critical path. Benefit: up to ~3× lower latency
for that branch. Assumption: first-descriptor error still wins in input order.

**F6 — patch-build manifests are fetched sequentially.**
`app/fetch/src/sophon/patch.rs:52-71` awaits each `fetch_verified_blob` in turn,
while latest/local chunk manifests use a 4-wide bounded window
(`src/repair/phases/manifest.rs:107-160`). Benefit: overlap with each other and
with the other `try_join!` branches. The audio patch manifests are selected even
though live audio manifests currently carry no delete tags (`patch.rs:31-37`);
skipping them would save whole manifest bodies but assumes an API shape the
code deliberately does not assume today.

**F7 — dispatcher master/stamp GETs are independent but sequential.**
`app/dispatch/src/metadata.rs:372-377` fetches `config_master.json` then
`stamp.json`; only the per-biz config at `:381-383` depends on the stamp. The
`BytesFetcher` seam is synchronous (`app/dispatch/src/dispatch.rs:18-31`), so
parallelising needs a prefetch wrapper above it. Benefit: one RTT saved on a
fully serial prefix.

**F8 — already-current installs re-fetch and re-decode every local manifest.**
`src/repair/phases/metadata.rs:419-439` issues `chunk_build(local)` whenever a
local version is known, with no check that it equals `latest`; the tag match is
verified at `:421-432`. The plan then unconditionally builds the reuse map
(`src/repair/mod.rs:400-412`, `src/repair/phases/manifest.rs:245-279`).
Benefit: on an up-to-date install this can halve manifest traffic and decoded
peak memory and remove one JSON request. Assumption: the scan's `dest_ok` /
`source_ok` already finds misplaced-but-correct chunks for a same-version
build; `--print-plan` estimates consume the map (`src/repair/mod.rs:924-931`),
so keep it where exact estimates are required.

**F9 — chunk URL resolution and validation repeat per chunk and per retry.**
`app/fetch/src/sophon/stream.rs:441-449` calls `url_base(url_prefix)` for every
chunk; each attempt calls `join_blob` (`:497-501`), which re-runs six `contains`
checks in `validate_blob_id` (`:685-700`), `Url::join` and two assertions
(`:707-720`). `crates/request-url/src/lib.rs:118-137` re-parses the base on
every call. Benefit: one parse/validation per file instead of ~10⁵ × 5;
security checks must still run at least once per id. Assumption: all chunks of
one file share the prefix in `PlannedFile::url_prefix`
(`src/repair/file/mod.rs:679`, `temp.rs:753`).

**F10 — HTTP idle pool cap is lower than peak concurrency.**
`app/fetch/src/hyp.rs:293-298` sets `pool_max_idle_per_host(16)` (reqwest's
default is effectively unbounded). Peak concurrency to the chunk host is
roughly `--jobs × CHUNK_FETCH_WINDOW` — 16 by default, but up to 4096 by flags —
plus manifest/persistent/patch fetches on the same client. Surplus connections
are closed rather than returned to the pool. Benefit: raise or derive from
`--jobs` to avoid fresh TCP/TLS handshakes at high `--jobs`. Assumption: the CDN
tolerates more concurrent keep-alive connections; an oversized idle pool is
harmless if it does not raise the active window.

**F11 — the manifest budget does not cover all manifest-sized bodies.**
`ManifestBudget` has four permits (`src/repair/phases/manifest.rs:41-76`) but
covers only latest + local fan-outs. Patch manifests
(`app/fetch/src/sophon/patch.rs:56-97`) and persistent manifests
(`app/fetch/src/persistent.rs:176-186`) overlap under the same `try_join!`
without it. Worst case ~300 MiB resident. Benefit: predictable peak memory and
one tuning knob. Risk: best-effort patch fetches must not starve required
persistent ones (weighted or separate permits).

**F12 — chunk window hard-coded at 4 and one open per chunk.**
`src/repair/file/inplace.rs:34-42,508-556,638-712`: each window future opens
the target again (`:647-657`) to get an independent cursor. On a 100k-chunk
plan that is 100k open/close pairs. Benefit: a pool of `window` handles reused
by slots keeps the cursor invariant and removes the opens; making the window
configurable lets SSD hosts overlap more decode/network. HDD hosts should keep 4.

**F13 — fresh zstd decoder per chunk.** `app/fetch/src/sophon/stream.rs:593-598`
constructs a decoder for every chunk, reallocating its internal buffers ~10⁵
times. Benefit: lower allocator pressure if zstd 0.14.5 exposes a reset that
preserves the configured dictionary/window; verify the API before relying on it.

**F14 — stale backoff documentation.** `app/fetch/src/sophon/stream.rs:646`
says "1+2+3+4 s" and `docs/04-scope-limitation-spec.md:503` says "linear
backoff"; the actual policy is jittered exponential. No runtime benefit; the
misdescription biases performance reasoning.

### 2. Product CPU, memory and syscall hotspots

**F15 — `reserve_exact` under-reserves spare capacity.**
`app/util-hash/src/md5.rs:43-50` computes `have = capacity - len` and calls
`try_reserve_exact(want - have)`. That guarantees `capacity >= len + (want-have)`,
which is less than `len + want` whenever `have > 0`, contradicting the doc at
`:37-42`. A reused buffer with partial spare capacity therefore still grows
mid-read (`read_to_end` at `:62-66`), reallocating and copying bytes already
read. Affects `read_up_to`, `read_range` (`:328-346`),
`md5_reader_slice_digest` (`:419-442`) and `capture_bounded`
(`app/util-io/src/lib.rs:212-248`). Benefit: no mid-piece realloc/memcpy on
reused staging buffers. This is a logic fix, not just a micro-optimisation.

**F16 — second 512 KiB buffer allocated and zeroed per copied file.**
`tools/sync/cache/src/hash/stream.rs:90-99` (`hash_file`) allocates `vec![0u8;
CHUNK]` per call. Its hot caller `copy.rs:357-411` already owns a worker-reused
buffer (`:363`) handed to `copy_and_stamp` (`:377`) and idle at `:401`;
`hash_file_with_buf` already exists (`:109-117`). Benefit: removes one 512 KiB
alloc + memset + free per file; thousands of files make this host-visible.

**F17 — fresh 256 KiB buffer per persistent-file verification.**
`app/fetch/src/persistent.rs:53-54,413-427` allocates and zeroes a new buffer
for every `verify_path`, while other hash paths use the 512 KiB thread-local
pool (`app/util-hash/src/md5.rs:9-35`). Benefit: one fewer allocation per file
and half the read syscalls if aligned to 512 KiB. Likely higher value for small
hotfix files where allocation dominates the read.

**F18 — ranges with no expected digest are still hashed.**
`app/util-hash/src/md5.rs:209-231,255-271,297-320` creates a `RangeState` with a
fresh MD5 context for every `(offset, len, md5)` tuple, including `expect: None`
whose verdict can never be true (`is_ok()` at `:148-153`). Benefit: skip state
creation and byte absorption for unknown-MD5 ranges; also pre-size the state
`Vec` and candidate `HashMap` (`:210-211`) to avoid growth reallocations.
Manifests can carry empty MD5 strings (`md5.rs:631-640` tests the shape).

**F19 — `zero_bounded` seeks before every 512 KiB piece.**
`app/util-io/src/lib.rs:164-190` seeks to `pos` inside the loop although writes
are contiguous. A 1 GiB hole costs ~2047 redundant seeks. Benefit: seek once
before the loop; the shared zero block at `:20-26` is already correct.

**F20 — lock acquisition re-stats the same handle and path.**
`app/lock/src/lib.rs:246-294,325-350`: `file.metadata()` (`:251`),
`link_count_of(file)` (`:269` → another `fstat`/`GetFileInformationByHandle`,
`crates/fs-identity/src/lib.rs:96-108`), `symlink_metadata(path)` (`:276`),
`facts_of(file)` (`:326` → third metadata call), and another `symlink_metadata`
or reparse-preserving open (`:334-350`). Benefit: derive facts from one already
read metadata/single `file::information` call and reuse one path stat. Roughly
two to three syscalls saved per acquire; small per run, but the helper is shared.

**F21 — `hardlink::info()` resolves a path three times.**
`tools/sync/leaves/src/hardlink.rs:64-70`: `link_count_at` (stat/open),
`std::fs::metadata` (second stat), `identity_at` (third open). One `metadata`
plus raw facts can supply link count, regular-file type, volume and index;
`crates/fs-identity/src/lib.rs:132-134` also duplicates a handle where raw
facts suffice. Benefit: two fewer syscalls/opens per copied file in the sync
plan guard (`copy.rs:196-207`).

**F22 — temp-path skip and promote gates re-stat/re-open.**
`src/repair/file/temp.rs:50-77` stats the final path, then stats it again via
`util::file_len` (`:60`) before hashing by path (`:76`). `src/repair/file/mod.rs`
temp path and `temp.rs:872-879` repeat the pattern for the `_tmp` at promote.
`src/repair/scan.rs:428-433` stats for mtime then opens by path again. Benefit:
feed the first metadata into the presence/length gate and hash through the open
handle; also closes a small TOCTOU window. Per file, so it scales with the plan.

**F23 — in-file copy seeks twice per 512 KiB piece.**
`app/util-io/src/lib.rs:94-157`: each piece seeks to `read_at`, `read_exact`,
seeks to `write_at`, then `write_all` (which can seek again on a short write).
Benefit: two fds with sequential cursors trade one `open` for ~2N seeks; only
worth it for large overlapping copies. Requires care with the read-before-write
overlap contract at `:51-58`.

**F24 — `normalize_hex` scans the string twice on the common path.**
`crates/digest/src/lib.rs:120-124` calls `bytes().any(ascii_uppercase)` and only
then allocates a lowercase `String`. `String::make_ascii_lowercase` folds in
place with no allocation in one pass and is byte-identical. Called three times
per chunk by `tools/capture/src/manifest/proto.rs:118,160,161`, so it scales
with manifest size. Very small per call; include only in a wider allocation pass.

**F25 — `create_dir_all` on every atomic publish.**
`app/util-path/src/atomic.rs:163-167` calls it for each `write_atomic_with`;
repeated publishes into an existing directory pay a syscall each. Benefit: a
caller-owned set of known parents, or skip when the parent is already known.
Small absolute cost.

**F26 — FNV key folds one byte at a time.**
`app/lock/src/lib.rs:140-180` calls `hasher.write(&[byte])` per byte (virtual
call plus slice construction) and revalidates UTF-8 with `to_str()` after
`to_string_lossy()`. Benefit: one `write` over the folded bytes yields the same
key; remove the duplicate UTF-8 check. Path-length CPU only.

### 3. Persistent plan and girsync

**F27 — `placement_for` is an O(rows × base_files) case-folding scan.**
`app/persistent-plan/src/placement.rs:53-57` allocates a lowercased `String` per
call; `:76-90` calls it on every key of `base_md5_by_rel` and on the query for
each dispatcher row (`plan.rs:58`). The map is built from every base file at
`src/repair/persistent.rs:230-245` (`f.md5.clone()` per entry). Benefit: one
folded `HashMap<String, &str>` built once gives O(N+M) with one allocation per
key instead of N×M. Assumption: preserve "first folded match wins" and the
`fold_ascii_case(rel, true)` rule (Windows folding on every host); do not
substitute `util_path::path_key`, which folds only on Windows.

**F28 — `build_plan` copies raw manifest bodies the caller already owns.**
`app/persistent-plan/src/plan.rs:31-36,97-108` takes `&[ManifestInput]` and
clones `input.raw` into `mirrors`. The caller owns `Vec<ManifestInput>` at
`src/repair/persistent.rs:340` and discards it at `:354-361`. Benefit: consume
the vector and move `raw`/`rows`/`descriptor` instead of copying three verified
bodies. Public API change.

**F29 — markers are rendered twice with identical inputs.**
`app/persistent-plan/src/plan.rs:111` renders markers and computes the
`base_res_version_hash` MD5 (`marker.rs:29`); the caller renders again with the
same arguments at `src/repair/persistent.rs:362` because `build_plan` returns
only `marker_paths` (`plan.rs:112`, `value.rs:98-99`). Benefit: one MD5 and one
render removed, plus no possibility of the two drifting. The deliberately
different post-repair render (`persistent.rs:281-310`) must stay.

**F30 — expected paths cloned twice.**
`app/persistent-plan/src/plan.rs:114-122` clones every asset/mirror/marker path
into `expected` before sort/dedup, and `src/repair/mod.rs:537-540` clones the
whole `expected_rels` again into `persistent_expected`. Benefit: borrow or share
an `Arc<[String]>` at the boundary; callers only need `&[String]`.

**F31 — mirrors and markers are rewritten on every run.**
`src/repair/phases/post.rs:208-237` publishes every mirror (the raw verified
manifest bodies) and marker through `write_atomic`
(`app/util-path/src/atomic.rs:106-109`), creating a temp file and renaming even
when bytes are unchanged. `tools/sync/src/effective/entry.rs:327-339` already
uses a compare-before-write pattern. Benefit: on clean/repeated runs, skip the
write; reduces write amplification on the game disk. Assumption: an extra read
per body is cheaper, and the "marker block last" and crash-safety ordering are
preserved.

**F32 — girsync dry-run phase A opens one redb read transaction per file.**
`tools/sync/src/effective/phase_a.rs:417-457` calls `cache.get` (`:421`) and a
second `cache.get` on alternate-case miss (`:444`); `cachedb.rs:596-604` starts
a fresh read transaction per call. The non-dry path uses `CacheWrite::get`
inside one open write transaction (`write.rs:223-230`). Benefit: for a 200k-file
dry run that is up to 200k transactions; preload once with `get_many_borrowed`
(`cachedb.rs:650-780`) into a map. A single snapshot is also more consistent.
Risk: preserve the `CACHE_READS` test seam (`rename.rs:286-298`,
`cachedb.rs:560-593`).

**F33 — girsync cache sidecar lock spans the whole run — no change recommended.**
`cachedb.rs:182-193` holds `_lock` for the handle's lifetime; `open.rs:298-393`
acquires before open and releases on drop. The scope covers scan → phase C →
apply so a killed run cannot leave a half-updated cache, and it bounds the
backup protocol (`open.rs:53-77`). Benefit of shortening is nil without a
protocol redesign; recorded as a negative finding.

**F34 — DigestSet serde codec allocates per known digest.**
`tools/sync/cache/src/hash/digestset.rs:440-459` deserializes into a full
`Vec<(String, Vec<u8>)>` then feeds each pair through `insert_named` (`:297`)
and shrinks once; `:421-437` collects and sorts a `Vec<(&str,&[u8])>` for
serialization. Benefit: a visitor that feeds pairs directly and fixed slots for
known algorithms removes two allocations per known digest per row. The format is
pinned, so bytes must stay identical; worth it only for large caches.

**F35 — unbounded debug payloads are built when debug is enabled.**
`tools/sync/src/commands/sync/mod.rs:488-489` formats the entire copy/mkdir plan
into one `debug!` line; debug builds default the file level to `debug`
(`crates/log/src/plan.rs:10-13`), so a 200k-file plan allocates a huge string.
`tools/sync/src/effective/phase_c.rs:156-160` builds an algorithm-name `Vec` per
hashed file under `trace!`. `crates/report` demonstrates the right model with
explicit `STATIC_MAX_LEVEL` / `enabled!` guards
(`tools/sync/src/report/mod.rs:117-153`). Benefit: guard or cap to first N plus
a count; no benefit when levels are off because tracing macros are already lazy.

### 4. gircap artifact bundle and diagnostic output

**F36 — `materialize` runs the entire verifier before writing any file.**
`tools/capture/src/run/mod.rs:792` calls `verify::reverify(bundle)` and then
uses only `report.rebuilt` (`:795-822`). `verify/report.rs:144-285` performs A16
(rehash every file), A6 (re-read/re-measure every blob), rebuild-all, per-pair
A7/A8/A11/A18, config/A17/coverage and agreement checks, and deliberately keeps
the whole rebuilt fixture in memory (`:47-52`, ~135 MB on the reference).
`materialize.rs:101-178,306-330` already provides `ChunksByFile::build` +
`rebuild_all_with` alone. Benefit: skip a full 120 MB rehash, a full blob
re-read and all `game/`/`expected/` reads for a command that only writes files —
the largest gircap opportunity. Assumption: the current `checks_total` /
`agrees_with_recording` verdict (`run/mod.rs:831-849`) is a contract; a
rebuild-only path needs a reduced-but-explicit summary or an opt-out flag, not
a silent drop. This is the area the brief explicitly permits shrinking.

**F37 — A6 re-reads and re-decompresses blobs that the rebuild decodes again.**
`tools/capture/src/verify/checks.rs:32-50,98,136-154` uses `std::fs::read` to
hold an entire blob in memory and calls `zstd_measure`; `verify/materialize.rs:251,313`
decodes the same blobs again for the rebuild. Benefit: record compressed and
decompressed digests during the memoized decode so one read/decode serves both;
use a streaming `zstd_measure_from` path (`tools/capture/hash/src/lib.rs:594-617`)
to cut peak RSS. Assumption: A6 must stay an independent check of the stored
bytes, with identical strings and ordering (`checks.rs:43-50`).

**F38 — bundle documents are parsed twice.**
`tools/capture/src/verify/bundle.rs:99` reads/parses `MANIFEST.json` for
`schema_version` via `probe_manifest` (`:463-505`), then `:112` reads and parses
it again via `read_json` (`:349-352`). `read_versioned_json` (`:381-404`) repeats
this for every other required document: `from_slice::<Value>` for the version,
then `from_slice::<T>` on the same bytes. Benefit: roughly half the parse CPU
and peak allocation, especially for the ~10 MB manifest. Assumption: keep the
"version before missing field" diagnosis (`verify/tests.rs:646-735`); measure
`from_value` versus `from_slice`, since it is not universally faster.

**F39 — close-out writes the same documents two or three times.**
`tools/capture/src/emit/closeout.rs:216-221` writes `selfcheck.json`,
`MANIFEST.json`, `README.md` and a first `checksums.json`; `:227` runs full A16;
`:248-260` appends the A16 row, rebuilds `Selfcheck`, rewrites `selfcheck.json`
and `README.md` and re-scans `checksums.json`; `:278-293` may do a third pass.
`emit/index.rs:478-510` already reuses digests for unchanged files (`scan_reusing`).
Benefit: mutate only the A16 row instead of re-rendering every assertion and
re-serializing both documents; the A16 rehash itself is the proof and must stay
(`closeout.rs:126-141`, `two_passes_converge`).

**F40 — `diff/candidates.json` is materialised as a `Value` tree and then a
pretty `String`.** `tools/capture/src/select/mod.rs:1049-1107` builds a
`Vec<Value>` plus a nested `json!` document and a `BTreeMap<String, usize>` for
admission ranks; `emit/mod.rs:356-360` then `to_string_pretty` into a second
full copy. The reference file is ~1.6 MB and scales with row count. Benefit:
stream typed rows to `to_writer_pretty` and use a borrowed-key map; the codebase
already has the streaming writer (`emit/mod.rs:440-552`) and tests pin
`to_writer_pretty` byte equality with `to_string_pretty`.

**F41 — TSV sidecars are built fully in memory.**
`tools/capture/src/manifest/dump.rs:150-156` returns one `String` per manifest
(up to ~113k rows); `manifest/diff.rs:687-740` builds a `Vec<u8>` in a
`csv::Writer` then converts to `String`. Benefit: stream rows to a `BufWriter`
file; removes two full document copies. Bytes are pinned by tests.

**F42 — manifest full decode writes a temp plain file then reads it back.**
`tools/capture/src/emit/mod.rs:582-617` serializes once to `<name>.tmp`, stats
it, then either gzips or copies it to the final path (the old path serialized
twice at `:563-571`). Benefit: a tee/counting sink could avoid the extra disk
pass, but it changes flate2 chunking assumptions pinned by tests. Recorded as a
trade-off, not a clear win.

**F43 — tree walks are repeated in close-out and verify.**
`tools/capture/src/emit/index.rs:286-375` walks once for `write_manifest_files`
(`closeout.rs:172`); `membership_findings` (`index.rs:638-698`) walks again and
builds two `BTreeSet<String>` of cloned paths; `a16_scoped` (`:562`) walks a
third time; `verify/report.rs:150` walks for findings and `:184` builds the
chunk index separately. Benefit: carry the path set forward to remove two
traversals. Assumption: `a16_scoped` must keep re-walking to catch files that
appeared after the first pass; the digest re-read is the proof and stays.

**F44 — per-request timestamp strings and header clones.**
`tools/capture/http/src/fetcher.rs:1142-1154` allocates an RFC 3339 `String`
per HTTP attempt via `http/log.rs:248-250` → `crates/time/src/lib.rs:35-42`,
and clones `url`, `final_url`, `range` and headers into each `RequestRecord`.
At 113k requests this is measurable; a stack buffer written into the record's
own storage would remove one allocation per request.

**F45 — `serde_json::to_string` used to render a three-value slug.**
`tools/capture/src/verify/list.rs:258-261`: a plain `match`/`as_str` avoids a
serializer and allocation per bundle. Micro-opt.

**F46 — lossless non-blocking log sink backpressures callers.**
`crates/log/src/install.rs:49-70` sets `.lossy(false)`; a verbose run can block
the logging caller until the worker drains (documented there). With thousands
of findings in `emit/selfcheck.rs:313-323` or `run/mod.rs:697-714`, logging can
become the bottleneck. Benefit: a "first N + total" finding policy. High
assumption cost: it changes the diagnostic contract, so only consider when
measured.

**F47 — test-only loopback mock starts a new runtime per server.**
`crates/loopback-mock/src/lib.rs:145-177` spins a current-thread tokio runtime
on a fresh helper thread for every `ScriptedServer` because wiremock's
constructors are async. With hundreds of nextest cases this adds thread/runtime
setup per process. Benefit: one process-wide shared runtime; `Drop` must stay
synchronous for callers (`lib.rs:107-120`).

### 5. Negative findings — already correct or intentionally costly

**F48 — shared HTTP client and pooled connections.** One `reqwest::Client` is
built at `app/fetch/src/hyp.rs:293-298` and cloned cheaply (`:588-590`) across
metadata, manifests, persistent fetches and the repair loop
(`src/repair/mod.rs:235,1174-1187`). There is no per-chunk client.

**F49 — bounded fan-out everywhere.** `join_iter`/`join_indices` in
`crates/async-join/src/lib.rs:141-256`, lazy file-task spawning
(`src/repair/file/mod.rs:495-576`), scan/check windows
(`src/repair/scan.rs:285-330`, `phases/check.rs:111-148`), Rayon purge
(`src/repair/purge.rs:177,312`) and the retry driver's no-sleep-after-last /
immediate-fatal rule (`crates/retry-driver/src/lib.rs:88-126`,
`crates/retry/src/lib.rs:130-147`). No unbounded production channels.

**F50 — clone avoidance in hot loops is already deliberate.**
`Arc<FileCtx>` plus indices instead of per-task plan/local-map clones
(`src/repair/file/mod.rs:344-358`, `src/repair/scan.rs:294-301`); comment records
the ~6 GB past cost. Restartable sinks clear but keep capacity
(`crates/digest/src/lib.rs:40-46`). Chunks are streamed, never buffered whole
(`app/fetch/src/sophon/stream.rs:582-644`).

**F51 — one-pass dual digests.** `crates/digest/src/stream.rs:145-179` absorbs
MD5 + SHA-256 + XXH64 from one buffer; `copy_with_sink` (`:259-283`) forwards
bytes before absorbing. `tools/capture/hash/src/lib.rs:84-152` explicitly
removed the old two-pass read. File-level parallelism already exists; adding
intra-file hash parallelism would duplicate every 512 KiB chunk and is unlikely
to pay without measurement.

**F52 — local reuse map is already indexed.** `app/fetch/src/sophon/map.rs:76-151`
uses a `(fold(md5), size)` candidate map with exact byte confirmation, parsing
hex once at the boundary; build dedups at insert (`:87-109,154-210`). Do not
replace with a linear scan.

**F53 — streaming serialization is in place.** NDJSON import/export
(`tools/sync/cache-json/src/convert.rs:133-218`), HTTP request log
(`tools/capture/http/src/log.rs:139-245`), manifest full decode
(`emit/mod.rs:440-552`), and the two-`write_all` body emission at
`emit/mod.rs:392-415`.

**F54 — expensive logging is already guarded.** `tools/sync/src/report/mod.rs:117-153`
checks `STATIC_MAX_LEVEL` and `enabled!(DEBUG)` before rendering JSON payloads;
tracing macros guard field expressions elsewhere. F35 identifies the remaining
unguarded unbounded payloads.

**F55 — durability syncs and lock scope are not free wins.**
`copy.rs:86-93,267-269`, `atomic.rs:173-192`, `src/repair/mod.rs:1092,1094-1215`,
`tools/sync/cache/src/open.rs:298-393`. Batching or shortening these changes the
guarantees; leave them unless the contract is revised.

**F56 — deliberate double canonicalization of `game_dir`.**
`src/repair/mod.rs:206-209` and `:1242-1245` exist because the directory may be
created between plan and execute. Do not collapse without preserving that
lifecycle.

**F57 — no duplicate chunk downloads within a file attempt.**
Download indices are collected once (`src/repair/file/inplace.rs:547-556`), the
write loop skips already-downloaded chunks (`:577-580`), the redo pass only
re-downloads chunks the final MD5 named (`:752-771`), and temp-mode reservation
accounting charges bytes actually spent (`temp.rs:716-771,818-844`).
Final-digest mismatch is fatal (`src/repair/file/mod.rs:783-792`), avoiding a
pointless full retry budget.
