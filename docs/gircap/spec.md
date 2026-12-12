# `gircap` — live-artifact capture for `girpr` testing

**Scope:** `tools/capture` only. This document and its siblings describe *this*
tool; they say nothing about `girpr`'s behaviour beyond what is needed to know
what a correct artifact looks like.
**Status:** implemented. What follows is specification, not a to-do list — where
this document and the code disagree, the code is right and this document is a
bug.

**Numbering is frozen.** Headings and section numbers here are anchors that
other documents and code cite by section, so they do not renumber: new
material is added under an existing heading or as a new lettered or worded
subsection, never by shifting later numbers. The ids in §6 are likewise a
published vocabulary; renaming or renumbering them is out of scope here.

---

## 1. What this is

`gircap` fetches from the **live** HYP + Sophon APIs and writes a
**self-contained artifact bundle** containing:

1. a real `game_dir` fixture holding **one real file per test-matrix variant**,
   byte-exactly as it exists at the *old* version;
2. **every API response and manifest** the main tool would consult to reason
   about that file;
3. **every chunk blob** needed to materialize the old file, the current file,
   and the patch between them — retained, never deleted;
4. **ground truth** for the patch result, assembled by `gircap` itself.

It exists so that an agent (or a test) can later run the main tool against
`game/` and assert, offline and by hash, that it produced `expected/` and
fetched exactly the chunks `patch_fetch` says it must fetch.

It is a **capture tool**. It never patches, never repairs, never invokes the
main tool, and never imports its code.

---

## 2. Independence (non-negotiable)

| Rule | How it shows up |
|---|---|
| No dependency on the `girpr` crate | `Cargo.toml` declares no `girpr` path or registry dep |
| Never invokes `girpr` or its tests | no `Command` against the `girpr` binary anywhere in the tree |
| No shared contracts, except the log policy | own exit codes, own report format, own flag set apart from the log flags (`--log-level`, `--log-file-level`, `--log-file`, `--no-log-file`) and their environment variables. The README is the only other shared vocabulary (version strings). The scratch-directory policy below is a test concern: it shares no flag, no exit code and no output of any program. The shared exit-table mechanism below generates each tool's table from the tool's own list — no code or meaning crosses between the tools. The shared audio-language mechanics below carry only the code/display-name pairs and the lower + `_`→`-` spelling; each tool keeps its own alias map, `none` sentinel and validation, so no audio policy crosses between the tools. The shared clap-error mapping below turns help/version into `0` and every other error into the usage code the caller supplies — no exit code or exit table crosses between the tools |
| No shared fixtures | `gircap` builds its own mock server for its own tests, in the gircap-only dev library `test-support/` reached through the thin `tests/common/mod.rs` shim; the mock inverts onto gircap's own public seams and borrows nothing from the repair binary |
| The shared *leaf* crates: the log policy, the named UTC timestamp formats, the ordered-JSON/line-writing mechanics, the digest mechanics, the chunk-identity mechanics, the chunk-cost projection mechanics, the half-open byte ranges and chunk-tiling cursor, the Windows path-name and canonical-path mechanics (device names, trailing dot/space, ASCII case fold, forward slash and verbatim-free canonicalization), the relative-path shape validation mechanics, the value-range predicate facts, the retry mechanics, the policy-free async retry driver, the indexed bounded async-join window and panic-payload recovery, the exit-table generation mechanism, the clap-error to usage-code mapping mechanics, the audio-language mechanics, the pure `game_version` line-scan mechanics, the Sophon protobuf wire types and their pre-decode entry-count walk, the shared region values, the request-URL grammar and the HYP/Sophon wire values, the scratch-directory policy and the loopback test server | `girpr-log` (`crates/log/`): where the log file goes, what each sink's level is, which env var answers for which flag. `girpr-time` (`crates/time/`): the named UTC timestamp formats — the compact sortable stamp, the RFC 3339 spellings and chrono's default — each with its own pinned spelling; gircap injects its run-start instant and keeps every stamped artifact byte. `girpr-report-core` (`crates/report-core/`): ordered-JSON and line-writing mechanics — each tool passes its own field order, event placement, value types, escaping and boolean spelling, so no report format crosses between the tools. `girpr-digest` (`crates/digest/`): hex spelling and fixed-width digest mechanics — no flag, no exit code, no published shape. `girpr-chunk-identity` (`crates/chunk-identity/`): the digest-bytes/length key and borrowed `(digest hex, length)` view, the case-insensitive parse and the lowercase-normalisation rule; each tool keeps its own selection, collision policy, first-match order and published bytes, so no identity decision crosses between the tools. `girpr-chunk-cost` (`crates/chunk-cost/`): the saturating Σ compressed_size download-projection fold over `(compressed_size, downloads)` entries — each tool marks its own chunks as downloads and keeps its own selection, reuse decision, ranking and published bytes, so no cost or ranking policy crosses between the tools. `girpr-chunk-layout` (`crates/chunk-layout/`): half-open byte ranges and the one chunk-tiling cursor, with typed problems for callers to diagnose — no diagnostic wording, file-size policy or write decision crosses between the tools. `girpr-fs-names` (`crates/fs-names/`): the Windows path-name and canonical-path mechanics — device names, trailing dot/space, ASCII case fold, forward slash and verbatim-free canonicalization — each tool passes its own reserved set and rule flags, so no program rule is borrowed. `girpr-path-shape` (`crates/path-shape/`): the lexical relative-path shape validator — the component checks and their fixed order are shared, but gircap passes its strict spelling policy and raw-stem device rule and keeps its own stable rule IDs, messages and every published refusal byte, so no program wording crosses between the tools. `girpr-retry` (`crates/retry/`): the retry schedule factory, injectable sleep driver and policy-free async attempt loop over them — each tool passes its own base delay, multiplier, jitter and cap, its own answer classification and side effects, and keeps how errors are worded, so no retry policy of either program is borrowed; the loop owns the attempt budget, the first/last-attempt wait rule, the immediate stop on a fatal answer and retention of the last error. `girpr-async-join` (`crates/async-join/`): the indexed bounded async-join window and panic-payload recovery — results restored to their input slots and a caught panic's own message; the caller supplies the task label, fallback wording and failure policy, so no failure meaning crosses between the tools. `girpr-audio-language` (`crates/audio-language/`): the lower + `_`→`-` token primitive and the code/display-name pairs in the game's canonical order — each tool passes its own case-folding flavour and keeps its own alias map, `none` sentinel and path-component validation, so no audio policy is borrowed. `girpr-util-ini` (`crates/util-ini/`): the pure `game_version` line scan — gircap passes its own first-match/`[General]` selection and keeps every A13 failure byte, so no config policy is borrowed. `girpr-proto` (`crates/proto/`): the Sophon protobuf wire types — the message types, their tags, the misspelled `chuncks` and opaque tag 6 — and the shared pre-decode walk counting file and chunk entries against shared caps before allocating a struct per entry; each tool keeps its own decode boundary, dump format, validation and normalisation, and words the walk's refusal in its own idiom, so no program logic is borrowed. `girpr-model` (`crates/model/`): the region identity, ids, channel tuples and base URLs — each tool keeps its own resolve policy, `Endpoints` override seam and URL builders, so no program logic is borrowed. `girpr-hyp-wire` (`crates/hyp-wire/`): the shared HYP/Sophon JSON wire values — request identity, response envelope, the number-or-string fields and the terminal-retcode rule; no client, retry loop, exit code or artifact format crosses between the tools. `girpr-request-url` (`crates/request-url/`): the shared request-URL grammar — percent-encoding of query values, literal `key=value` append and rewrite, and CDN path-segment append; it picks no endpoint, base, language or channel tuple, so no endpoint policy crosses between the tools. `girpr-cli` (`crates/cli/`): the clap-error to usage-code mapping — help/version map to `0` and every other error to the usage code the caller passes in — the exit-table generation mechanism, the enum/`ALL`/code/pin pattern only, with each tool supplying its own codes and meanings, and pure inclusive-range facts — below-min/above-max/in-range and the offending value only, with gircap passing its own bounds and keeping its own messages, its `UsageError` and its exit-1 class — so no exit code, exit table, wording or range constant crosses between the tools. `girpr-tempdir` (`crates/tempdir/`): how a test's scratch directory is named and when it is removed. `girpr-loopback-mock` (`crates/loopback-mock/`): a wiremock-backed loopback HTTP server for canned test replies — each caller scripts its own statuses, bodies and headers and keeps its own journal assertions, so no fake-server policy crosses between the tools. None holds any logic of any program, and no test of one program depends on another's |
| A gircap-owned mechanics crate, not a shared leaf | `gircap-http` (`tools/capture/http/`): the reqwest transport, the retrying fetcher, the request log and the error-body budget. gircap depends on it directly, so an edit to emit/blobs/manifest leaves this crate and its native tree cached. It holds no program policy — no exit codes, no version pairs, no region resolution, no probe decisions, no artifact writing — and depends on no program crate: its direct dependencies are exactly the ones its manifest declares (`tools/capture/http/Cargo.toml`), and that manifest is the owner of the list. Its module list, including `bounded_store`, is stated in its crate documentation (`tools/capture/http/src/lib.rs`), and this spec does not restate either list. It invokes no binary. It is the only crate that depends on `reqwest` directly; `config::validate_base` parses the API base overrides with the `url` crate, so no transport dependency crosses into gircap. gircap keeps the narrow seams on its side: the digesting-file trait, the fixed `User-Agent` value and the ordered-join loop's consumers |
| A second gircap-owned mechanics crate, still not a shared leaf | `gircap-hash` (`tools/capture/hash/`): the one-pass/one-shot digests, hex spelling, gzip rule and bounded zstd decode/measure helpers. gircap depends on it directly, so an edit to emit/blobs/manifest leaves it and its native zstd tree cached. It holds no program policy — no exit codes, no version pairs, no region resolution, no artifact writing — and depends on no program crate: its direct dependencies are exactly the ones its manifest declares (`tools/capture/hash/Cargo.toml`), and that manifest is the owner of the list. It invokes no binary. gircap keeps the `--gzip-threshold` and `--max-decompressed-bytes` flags, every call site and all artifact bytes on its side — including the `DEFAULT_MAX_DECOMPRESSED_BYTES` default in its config policy, so the leaf only enforces the ceiling it is handed; the `zstd_measure`/`zstd_measure_from` pair stays deliberately duplicated there |

Some deviations from the shared-crate convention are deliberate and must not be
"corrected" by a later session. The gircap-owned crates (`gircap-http`,
`gircap-hash`, `gircap-test-support`) use the `gircap-` prefix, live under
`tools/capture/` rather than `crates/`, and set their own tools-only lint policy
(denied `unsafe_code` plus `clippy::all`, without the workspace's `unwrap_used`
and `expect_used` warns) instead of `[lints] workspace = true`. That convention
is for crates *shared between programs*; these hold gircap's own mechanics and
test fixtures. The prefix keeps ownership explicit, the location keeps them in
gircap's tree, and the local lint policy keeps assertion-heavy mechanics and
tests quiet — a panic here is a failed developer run, not a failed repair of a
user's install. None of this weakens the boundary above: these crates still
depend on no program crate and invoke no binary.

The intent is **do not couple**. Two tools that must stay independent should not
end up depending on each other in order to prove one of them works, and the
artifact is the whole interface between them: a bundle on disk, read by whoever
wants it. None of the above is mechanically enforced — nothing here checks it —
so it is a rule the tree has to keep, not a guarantee a build makes.

**The log policy is the one thing about a *run* that is shared, deliberately.** A
user who has learned `--log-file` for one of the programs should not have
to learn it again for the next, and a log file that lands somewhere different
per tool is a log file nobody finds. The shared crate is a leaf: it depends on
`girpr-time` (for the timestamp in a file name) and on `tracing-subscriber` (for
the filter), on no program at all, and it cannot make one program's test depend
on another's. What stays independent is everything that could couple the
*meaning* of a run: the exit codes, the report format, the fixtures, and every
flag that is not about logging.

**The scratch-directory policy is shared for the same reason, and is a
dev-dependency.** A scratch directory is a thing for a test, not for a program:
the shared crate is how a test's tree is *named* (so two runs never share one)
and *removed* (so a failed case leaves nothing behind). Sharing it means the
suites cannot drift apart on the one thing where a drift is invisible
until it eats another test's tree. Nothing that ships links against it, and it
depends on no program at all.

**The digest crate is mechanics only, on the same grounds.** Hex spelling and
the fixed-width digest type are shared because every program crosses the same
digest/text boundary; gircap still publishes lowercase hex strings of its own,
girsync still keeps raw bytes and verbatim foreign names, and girpr still owns
its strict `Md5` semantics. The crate carries no flag, no exit code, no output
shape and no program logic, so it couples nothing that matters.

This mirrors `tools/sync`: *"Separate from the `girpr` binary; shares no flags,
no exit-code contract, no code."* — with the same exceptions, the log policy,
the digest mechanics and the scratch-directory policy, on the same grounds.

---

## 3. Live API surface used

All of the following were **measured** against `hk4e_global`. Anything in this
section marked *(measured)* is an observation, not an assumption, and `gircap`
records it in the artifact as evidence.

### 3.1 HYP (JSON, cheap — always captured verbatim)

| Endpoint | URL | Node |
|---|---|---|
| `getGameConfigs` | `https://sg-hyp-api.hoyoverse.com/hyp/hyp-connect/api/getGameConfigs?launcher_id=VYTpXlbWo8&language=en-us&game_ids[]=gopR6Cufr3` | `data.launch_configs[]` |
| `getGameBranches` | `…/getGameBranches?launcher_id=…&language=en-us&game_ids[]=…` | `data.game_branches[]` |
| `getGameDeprecatedFileConfigs` | `…/getGameDeprecatedFileConfigs?launcher_id=…&language=en-us&game_ids[]=…&channel=1&sub_channel=0` | `data.deprecated_file_configs[]` |
| `getGamePackages` *(legacy, evidence only)* | `…/getGamePackages?launcher_id=…&language=en-us&game_ids[]=…` | `data.game_packages[]` |

Wrapper is `{"retcode":0,"message":"OK","data":{…}}`. `channel`/`sub_channel`
are sent **only** on `getGameDeprecatedFileConfigs`.

### 3.2 Sophon `getBuild` (JSON, cheap — always captured)

```
GET https://sg-downloader-api.hoyoverse.com/downloader/sophon_chunk/api/getBuild
      ?branch=main&package_id=<package id>&password=<password>[&tag=<version>]
```

`package_id` / `password` / `branch` come from `getGameBranches → main`, never
hardcoded.

### 3.3 Manifest + chunk blobs (octet-stream, zstd)

```
manifest: {manifest_download.url_prefix}/{manifest.id}
chunk:    {chunk_download.url_prefix}/{chunk.id}
```

### 3.3a The route families disagree about failure *(measured)*

This is recorded rather than assumed because both projects' retry policies are
written against it, and because a capture that never sees a failure cannot
record one.

| family | a request it will not serve | the answer |
|---|---|---|
| blob (`autopatchhk.yuanshen.com`, `Server: AliyunOSS`) | bogus / short id, unknown `build_id`, a valid id under the other build's prefix, a completely unknown path | **`404`** + `application/xml` `<Error><Code>NoSuchKey</Code>…`. **Never** a `200` carrying a code |
| JSON (`sg-hyp-api`, `sg-downloader-api`) | `getBuild?tag=<unknown>` | `200` + `{"data":null,"message":"not found","retcode":-202}` |
| | `getBuild` with a bad `package_id` | `200` + `retcode -201` (`invalid params`) |
| | `getGameConfigs` with a bad `game_ids[]` | `200` + `retcode -1001` (`invalid params`) |
| | `getGameBranches` with a bad `game_ids[]` | `200` + **`retcode 0`** and an empty `game_branches` — **not an error** |

That last row is the one that gets mistaken. It is a *success with nothing in
it*: the launcher answered correctly, there are no branches for that game. Any
consumer that treats "empty node" as "retry me" turns a real answer into a retry
loop.

`gircap` records every error shape in **`api/error_shapes.json`** on every capture,
with the volatile fields named (`RequestId`, `HostId`, `Key`, and the body length
that follows from `Key`), an explicit `error` flag, and a `retryable` flag
**derived from the tool's own retry policy** — so the policy is readable from the
artifact and not only from the fetcher. See
[`01-artifact-schema.md` §5a](../../tools/capture/docs/01-artifact-schema.md).

### 3.4 Version pair *(measured)*

```
getGameBranches → main.tag       = "<the current version>"
                  main.diff_tags  = ["<a prior version>", …]
```

**`getBuild?tag=` serves far more than `diff_tags`.** *(measured)*

| tag | result |
|---|---|
| *(none)* | ✅ the current build |
| a tag in `diff_tags` | ✅ a served build |
| a tag **not** in `diff_tags` | ✅ still a served build |

`diff_tags` is a **patch-support** list, not a retention list. A full old-version
file is therefore reconstructible **today** without the legacy zip path, so the
legacy API is irrelevant to the capture. `getGamePackages` is captured anyway,
purely as dated evidence:

```
main.major.version = "<a legacy version>"   main.major.game_pkgs = <count>   patches = [ … ]
```
— frozen long ago, several major versions stale.

**Pair resolution:** `--new-tag` defaults to `main.tag`; `--old-tag` defaults to
`diff_tags[0]` ("current minus one"). Any tag the API serves is accepted; an
unserveable tag is exit `2`, never a silent fallback.

### 3.5 Manifest wire format

```proto
message SophonChunkManifest { repeated SophonChunkFile chuncks = 1; }  // spelling is upstream's
message SophonChunkFile {
  string file = 1;  repeated SophonChunk chunks = 2;
  bool is_folder = 3;  int64 size = 4;  string md5 = 5;
}
message SophonChunk {
  string id = 1;  string uncompressed_md5 = 2;
  int64 offset = 3;  int64 compressed_size = 4;  int64 uncompressed_size = 5;
  int64 unknown_field6 = 6;  string compressed_md5 = 7;
}
```

The four sizes are `i64` **straight off the wire** and are treated as untrusted
everywhere: negative values are clamped to zero and arithmetic on them is
checked, so a manifest declaring an absurd size becomes a recorded finding rather
than an abort.

### 3.6 Manifest structure *(measured)*

These hold for the captured `game` manifests and are recorded as assertions, not
assumptions — if a future version violates one, the capture still works and
`selfcheck.json` says which property broke:

- no `is_folder` entries and no empty, backslash, duplicate or non-ASCII paths
- chunk offsets strictly ascending, gapless from 0, `Σ uncompressed_size == size` for every file
- the largest chunk bounds the main tool's whole-chunk buffering

A violation of any of these is **counted, never fatal**: the capture still
happens, the property lands in `meta.json → decoded.structure`, and A11 goes red
on the specific file that broke.

### 3.7 Hashes and containers *(measured)*

| Fact | Evidence |
|---|---|
| chunk blobs are zstd | `compression: 1`; magic `28 b5 2f fd` |
| `md5(raw chunk blob)` == `compressed_md5` == OSS `ETag` == OSS `Content-MD5` | verified |
| `md5(decompressed chunk)` == `uncompressed_md5` | verified |
| `md5(decompressed manifest)` == `manifest.checksum` | verified |
| `manifest.checksum` == the **32-hex suffix** of `manifest.id` | verified |
| the **16-hex prefix** of `manifest.id` is **opaque** | *not* xxh64 of the blob — see below |
| chunk URLs are namespaced per `build_id` | the same chunk id under the other build's prefix is a **`404`** — see §3.3a, and `api/error_shapes.json → blob_wrong_build` |
| `Range:` is honoured | `Range: bytes=10-99` → `206` + `Content-Range: 10-99/<file size>` |
| CDN | `Server: AliyunOSS`, `Via: …cloudfront.net`, `x-cache: Hit from cloudfront`, `accept-ranges: bytes`, `etag`, `last-modified`, `content-md5` |

**The 16-hex prefix is not a hash of anything we can see.** *(measured)* it is
not xxh64 of the compressed blob, the decompressed blob, the checksum, the id,
the URL, or `build_id + id`. Collapse's cache validator
(`Hi3Helper.Sophon/Helper/Extension.cs:TryReadFromCached`) assumes it is an
xxh64, so for GI that validation can never pass and the cache is re-fetched
every time. `gircap` records the prefix verbatim, asserts **only** the 32-hex
suffix, and labels the prefix `opaque` in the artifact so a later reader does not
repeat the mistake.

---

## 4. What gets captured

### 4.1 Matrix, not a single file

`gircap` captures files covering the test-matrix variants by default. Each
variant targets a *distinct* decision the main tool makes. `--per-class N` raises
the count; there are no per-variant flags.

#### The case space: what the patch is, and what a class can force

A class is a statement about the **patch**: what a consumer has to download to
produce the new file, and what the file becomes. It is not a statement about
how a repair tool gets there.

The repair spec makes the repair **in place** by
default, in two tiers, with a trim that is sometimes eager and sometimes
deferred. Per file, it decides the following set of things.

| # | decision | what it depends on | tested where |
|---|---|---|---|
| D1 | **skip** — the file is already correct | the whole-file MD5 | `girpr`'s `tests/repair_machinery.rs` |
| D2 | **what happens to each chunk**: *kept* (already correct where it belongs), *copied* (its bytes live elsewhere in the file), *fetched* (no usable local source) | the old/new chunk layouts | `girpr`'s `tests/repair_machinery.rs` |
| D3 | **the tier** — RAM-staged (the moving bytes fit the budget) or ordered (they do not) | the payload size vs `--max-ram-bytes` | `girpr`'s `tests/repair_machinery.rs` |
| D4 | **the direction** — ascending or descending, whichever keeps more reuse | the *sign* of the moves | `girpr`'s `tests/repair_machinery.rs` |
| D5 | **the trim** — eager (the dead tail is released before the first write) or deferred (the tail waits for the end) | the old size vs the new size, and **where the sources are** | `girpr`'s `tests/repair_machinery.rs` |
| D6 | **the growth** — the file on disk is shorter than the target, so the in-place path has to extend it | the two sizes | `girpr`'s `tests/repair_machinery.rs` |
| D7 | **the mode** — in place / temp / discard, and the fallback when the target cannot be opened for writing | a flag, and the filesystem | `girpr`'s `tests/repair_machinery.rs` |
| D8 | **the resume** — in place re-verifies and continues; temp resumes by length | an interrupted run | `girpr`'s `tests/repair_machinery.rs` |
| D9 | **the zero-fill** of a hole in the chunk coverage | a manifest that does not tile its file | `girpr`'s `tests/repair_machinery.rs` |

**None of those decisions is shared with any other repair tool.** They are the
repair tool's own, and they are tested where they belong — on crafted
fixtures, where a small input states each of them exactly and a broken
branch fails the case that names it.

**So the class set is over the patch space, and only the patch space.** A class
is a statement about what the patch is, and the classes are the patch
space's boundary conditions: **nothing** fetched, **everything** fetched, a
**subset** fetched with the reused part already in place, a **subset** fetched
with the reused part moved, a **new** file and a **deleted** file.

#### The classes

| class | predicate over the old/new manifest entries | the patch it covers |
|---|---|---|
| `identical` | `old.md5 == new.md5` | nothing to fetch: the file is already right |
| `no_reuse` | `same_md5 == false`, `reused == 0`, `nchunks > 1` | everything fetched: the whole file is overwritten |
| `reuse_in_place` | `same_md5 == false`, `0 < reused < nchunks`, `moved == 0` | a subset fetched: the reused chunks are already correct where they belong |
| `reuse_moved` | `same_md5 == false`, `moved > 0` | a subset fetched: the reused chunks live elsewhere in the file and have to be copied |
| `added` | path only in the new manifest | the file is created whole |
| `removed` | path only in the old manifest | the file is purged |

For each class the capture picks the cheapest qualifying candidate; which file
that is, and what it costs, are measurements for that particular pair rather
than fixed values.

**The two reuse classes are exclusive, and the class set is a partition.** A
file that reuses *and* moves is the `reuse_moved` one, and a file that reuses
without moving is the `reuse_in_place` one — so each capture answers one shape,
and the bundle holds a file for each shape.

**The `same_md5 == false` carve-out is what makes the partition true.** Every
content class requires it: a file whose whole-file MD5s agree is the **skip**
branch — the repair makes no content decision about it at all, so it cannot be
a statement about how the content changed. The live pool holds such a path
(`StreamingAssets/AudioAssets/Music4.pck`): the chunking was re-tiled, so chunks
"move", yet the file's content is byte-identical. Without the carve-out
it would satisfy a content class as well as `identical`, and the class set would
not be a partition. **A reader implementing the table above must include it**,
or `Music4.pck` lands in `reuse_moved`.

**A one-chunk file with nothing reusable is not a class.** It is a degenerate
patch, and `added` already covers "the file is created whole".

*(measured)* the class population over the pool the capture selects is recorded
in `candidates.json`; its distribution shifts with each version pair.

**The admission order is a decision.** The cheap shapes come first, so a small
budget buys the boundaries before the expensive ones:

```
identical, no_reuse, reuse_in_place, reuse_moved, added, removed
```

#### What the reference bundle exercises

The patchmap records the patch's own arithmetic: how many chunks the new side
has, how many of them the old file already holds (**reused**), how many of the
reused ones live elsewhere in the file (**moved**), and how many have to come off
the network (**fetched**). Each capture exercises a shape, and its patchmap
records that shape's own counts, download cost and both sizes — these are
measurements of the pair, not constants to copy into a reader; the bundle's own
documents are authoritative.

**Every patch shape is represented.** `no_reuse` fetches the whole file;
`reuse_in_place` fetches a part of it and leaves the rest where it belongs;
`reuse_moved` fetches a part of it and copies the rest from elsewhere in the
file; `identical` fetches nothing; `added` creates a file; `removed` deletes
one.

**Selection pool = `game` ∪ the selected audio fields.** Each Sophon manifest is
a `matching_field` pool, and every pool is scored and diffed, not just `game`:
audio manifests carry further file entries, at a cost that depends on the pair
and is recorded in the bundle. Widening `--audio` therefore widens the candidate corpus, which is
the backstop when a class has no `game`-field candidate in a given version pair.
Ranking prefers `game` on a cost tie (`field` asc after `total_cost`, so the
choice stays deterministic), and every capture records which `matching_field` it
came from. Audio files are real game files and are materialised exactly like
`game` ones when selected — the only difference is that they are comparatively
large, so cost ranking matters there.

#### The candidates, and what each class costs

Over the pool the capture selects, the ranking key is `gircap`'s
own: `total_cost` = the compressed bytes of the old
and the new file, because the old file has to be materialized in full for the
fixture to be real. Every common path is scored in `candidates.json`; the number
of candidates per class and the cost of the cheapest one are measurements for
that pair, not fixed values.

**`reuse_moved` tends to be the expensive class**, so it is typically the last
two-sided capture admitted before the one-sided shapes. `gircap` has the
mechanism for a capture that cannot afford one: `--max-download-bytes` refuses a
class it cannot pay for and the matrix records it as `over_budget` with its
reason. The reference bundle is captured **without** a ceiling, so every class
is funded; a capture with a ceiling records the truth instead of pretending.

#### What the bundle cannot cover

Two things are out of the bundle's reach, and both are said here rather than
left to be discovered.

**The corruption-repair input state.** The new repair spec opens with two
regimes, and the first one is the common case: the file is the right size and
most chunks are intact, so a chunk's reuse source is at *its own offset* and the
bad chunk is simply overwritten where it lies. In a real corruption repair the
install is at the **current** version and the *bytes* are damaged; the bundle
cannot produce that state, because `game/` is always materialized from the
**old** manifest, so a chunk that is reused at its own offset is already
correct by construction.

What the bundle *does* cover is the **behaviour** that regime produces: the
payload is 0, the wrong chunks are written in place and the good ones are kept
(`reuse_in_place`). What it does not cover is the **input** — the case where the
local map has an entry for the damaged chunk and the source check is what
rejects it. A second fixture flavour, a "damaged current install" capture, is a
real feature and not a flag: the class model would need a second dimension and
the manifest diff would have to be scored against the damage rather than
against the old version. It is its own change, with its own cost.

**The malformed-manifest cases.** A hole in the chunk coverage, or an overlap,
cannot come from a real capture: the server's manifests tile their files. They
are only reachable with a synthetic manifest, which is a **bridge** fixture
rather than a bundle case.

Predicates overlap in general (a file can satisfy several). The admission step
is **greedy by cost with an exclusion set**:

```
for class in REQUIRED_ORDER:
    if any file an earlier class already wants satisfies class:
        record capture_id=<that capture's id>               # the capture that answers it
        record covered_by=<that capture's path>; continue    # and no second file
    pick the cheapest candidate satisfying class that is not already captured
    if none:                                      record status="unavailable" + reason
```

The second rule is what stops the bundle paying twice for one shape: a class
whose cheapest candidate an earlier class already took is **covered by** that
capture. The one edge case: a `covered_by` row whose covering capture was
refused by the budget becomes `over_budget`, because a class that cannot have
the covering capture cannot have a dearer one either.

Every captured file is tagged with **all** classes it satisfies, so
`candidates.json` + `MANIFEST.json` always answer "which variant does this file
cover, and why".

`--require-class` is validated and parsed **before any socket opens**: a typo is
a usage error at `exit 1` rather than a failure discovered after two manifests,
a diff and a full selection have been paid for. `--per-class` is floored to `1`
in the resolved plan rather than at each consumer, and `--jobs`, `--retries` and
`--timeout` are range-checked in the same place.

### 4.1a What `api/` carries, including the failures

`api/` holds the response bodies **byte-exact**, the request log, and two
generated documents that are this tool's own measurements rather than the API's
words:

| document | what it is |
|---|---|
| `tag_probe.json` | which tags the API will actually serve |
| `error_shapes.json` | what the API does with a request it will not serve |

The second exists because **a bundle otherwise contains no not-found evidence at
all** — every request a capture makes succeeds, so a recorded bundle says nothing
about what a missing object looks like. A tool that replays a bundle would have
to invent that, and its "the API 404s things" would be unfounded.

The route families disagree about failure, and the document records both
(measured against `hk4e_global`):

| family | missing object | measured answer |
|---|---|---|
| blob (`autopatchhk.yuanshen.com`, `Server: AliyunOSS`) | manifest, chunk, unknown `build_id`, **a valid id under the other build's prefix** | `404` + `application/xml` `NoSuchKey` — never a `200` with a code |
| JSON (`sg-hyp-api`, `sg-downloader-api`) | bad `package_id` / `game_ids[]`, unknown tag | `200`, failure in `retcode`: `-201`, `-1001`, `-202` |

And one answer in that table is **not a failure**: `getGameBranches` with an
unknown `game_ids[]` returns `{"retcode":0,…,"data":{"game_branches":[]}}`. It is
recorded with `error: false` so a later reader cannot infer a failure from the
shape of the rows around it.

**A consumer must not synthesize its own failure shapes.** Replay `status`,
`content-type` and `body` from `api/error_shapes.json`, substituting only the
fields that entry marks volatile (`RequestId`, `HostId`, `Key` and the body
length that follows from `Key`; the JSON envelopes have none).

### 4.2 Chunk retention — named sets

For a captured path `P` and version pair `(O, N)`:

| set | definition | retained on disk |
|---|---|---|
| `materialize_old` | every chunk of `O`'s entry for `P` | ✅ |
| `materialize_new` | every chunk of `N`'s entry for `P` | ✅ |
| `patch_fetch` | `materialize_new` minus chunks with a `(uncompressed_md5, uncompressed_size)` match in `materialize_old` | ✅ (subset of the above) |

**`materialize_old ∪ materialize_new` is closed.** Nothing in the artifact may
depend on a file or blob that was not retained. This is asserted during capture
and re-provable offline by `gircap materialize`, which rebuilds both files from
`chunks/` with no network and checks both manifest MD5s. There is no `--offline`
flag: `materialize` never opens a socket, so the flag would have asserted
something it cannot affect. (`gircap verify --artifact` is the read-only half and
is likewise offline by construction.)

Blobs are stored **content-addressed by chunk id**, once, at
`chunks/blobs/<chunk-id>.zst`, with `chunks/index.json` mapping every
`(tag, file, chunk)` triple to its blob, its URL, and its membership in each
retention set. A chunk reused by several captured files — or identical across
builds — is stored once and referenced by each. Each blob also records every
`(tag, build_id)` that declares it, newest first, so the old CDN is only asked if
the new one has gone; different builds declaring one id with *different* content
is recorded as a conflict rather than silently resolved.

**A blob that was fetched is kept even when it will not decode.** The store
streams every fetched body to disk, digests it on the way past and records the
row. If the bytes are not a zstd frame the row carries `decode_error` with the
real reason and the two decode-dependent `verified` keys false, instead of being
discarded. A truncated or mis-served response is the evidence this tool exists
to keep. A successful response with an empty body is kept the same way: the
zero-byte file is published and measured, so the row has `stored_path`,
`bytes: 0` and a `decode_error`, and is not counted among the failed fetches.
Only a *failed* fetch's zero-byte temp file is removed.

**A truncated body is retried, because a prefix is not the whole answer.** The
store keeps the prefix as a candidate and asks the remaining sources; a complete
body replaces it outright, and if none completes the longest prefix is published
with that attempt's `fetch_error`. Losing prefixes are removed, so only the winner
sits at `chunks/blobs/<id>.zst`.

**An undecodable complete body is the outcome of a successful fetch, so it is not
retried from another source.** The first body's bytes are already the evidence;
asking the next source and renaming a good body over them would silently destroy
what actually arrived. The store therefore stops at that source and records the
undecodable row, rather than treating it as a failed fetch and falling through.
Only a real fetch error — a refused connection, a truncated read or a failed
write — moves on to the next source; a prefix that loses to a complete body or to
a longer prefix is removed, so disk and index agree. A failed or panicked
**measurement** is not a fetch error: the blob stays published and the row carries
`measurement_error`, so the source loop does not retry it.

**A chunk that never arrived is a row too, and it says why.** A refused source, a
failed write or a panicked task leaves `stored_path` null and carries the fetch
failure in `fetch_error`; `decode_error` stays null because no bytes arrived to
decode. The run counts that chunk **once** among the failed fetches, so the
summary and the index cannot disagree about how many chunks are missing.

Corollaries that must hold and are asserted:

- `patch_fetch ⊆ materialize_new` — every byte the patch needs is already retained
- `reused` chunks of `N` are byte-identical to their `O` counterpart (same md5+size ⇒ same content)
- for `identical`, `materialize_old == materialize_new` in content; the blob is stored once
- for `removed`, only `materialize_old` exists and there is **no** `expected/`
- for `added`, only `materialize_new` exists and `game/` has no such file

### 4.3 `game/` — the fixture

Only these kinds of entry, nothing else, so the directory can be handed to
the main tool untouched:

```
game/
  config.ini                                              # game_version = OLD tag
  GenshinImpact_Data/Persistent/audio_lang_14             # tool-read config
  GenshinImpact_Data/<… the captured variant files …>     # OLD-version bytes
```

`config.ini` mirrors the main tool's own writer, so its surgical rewrite is a
no-op except for `game_version`:

```ini
[General]
channel=1
cps=hyp_hoyoverse
game_biz=hk4e_global
game_version=<OLD tag>
sdk_version=
sub_channel=0
```

The audio scan file holds display names, one per line, in the order the game
writes them: `Chinese` / `English(US)` / `Japanese` / `Korean`. `gircap` writes
`English(US)` by default; `--audio <code>…` changes it, and `--audio none`
writes an empty file. Its path comes from `getGameConfigs.audio_pkg_scan_dir` —
never hardcoded.

`--audio` has a **second** effect beyond the fixture file: each selected
language adds a manifest to the capture and to the selection pool (§4.1). The
default of `en-us` is therefore both a launchable-install default *and* a
deliberate widening of the candidate corpus — a second audio language adds a
manifest and further file entries to score. It exists as a
backstop for the case where the `game`-field pool yields no candidate for a
required class in a given version pair.

The prelude is written unconditionally, including under `--no-chunk-blobs`:
`config.ini` and the audio scan file come from `getGameConfigs` and `--audio`,
not from a chunk, so a metadata-only bundle still has a `game/` for A13 to read.

### 4.4 `expected/` — ground truth

`expected/<same rel path>` holding the **new**-version bytes, assembled by
`gircap` from retained chunks and verified against the new manifest's whole-file
MD5. Absent for `removed`.

---

## 5. Scoring

For every path present in both manifests:

```
old_index     : (uncompressed_md5, uncompressed_size) -> [old_offset, …]   # old manifest only
reused        : |{ c in N.chunks : c.key in old_index }|
moved         : |{ c in N.chunks : c.key in old_index and c.offset ∉ old_index[c.key] }|
patch_bytes   : Σ c.compressed_size for c in N.chunks if c.key ∉ old_index
old_bytes     : Σ c.compressed_size for c in O.chunks        # to materialize the input
new_bytes     : Σ c.compressed_size for c in N.chunks        # to materialize the output
total_cost    : old_bytes + new_bytes                       # ← the ranking key
```

`total_cost` — **not** `patch_bytes` — is the ranking key, because the old file
must be materialized in full for the fixture to be real. On a captured pair this
can put a file's total cost far above its patch size when a large region is
reused.

Tie-break order: `total_cost`, then `matching_field` asc (`game` before the
audio fields), then `moved` desc, then `reused` desc, then `path` asc. Fully
deterministic; re-running on the same version pair and `--audio` picks the same
files. One comparator owns that chain, because a tie-break that drifts between
two spellings is a silent change of which file is admitted.

### Budget

`--max-download-bytes N` is a hard ceiling on the sum of the **budget charge**
over admitted files. The charge depends on the path's state:

- a **common** path (identical / changed) charges `total_cost` — the compressed
  bytes of both sides, because the old file has to be materialized in full for
  the fixture to be real;
- an **`added`** path charges the compressed bytes its chunks will download —
  the whole new file has to be fetched, so the declared uncompressed size is not
  the number that matters;
- a **`removed`** path charges its old size — the bytes it occupies in `game/`.

Admission is **smallest-first** by that charge: files are sorted by it ascending
and taken until the budget is exhausted; the rest are recorded as
`status="over_budget"`. A single file that cannot fit is reported, not silently
swallowed — and because the run's own assertions decide the exit code, a
deliberate exclusion is a recorded status, not a failure.

The same flag also caps the chunk store's **projected wire cost** before a blob
is fetched (`Σ compressed_size` over the distinct chunks the plan would request).
That second ceiling is about bytes crossing the network, so it does not apply to
`--no-chunk-blobs`: the run fetches nothing, and refusing it would price a store
that is never written. The projection is still recorded.

---

## 6. Invariants asserted in `verify/selfcheck.json`

Each row is `{id, assertion, subject, expected, actual, ok}`.

This table is the single authority for the A-ID vocabulary: the ids and their
meanings are a published contract. The schema documents how a row is stored and
the plan names the ids without redefining them; neither restates this table.

| # | assertion |
|---|---|
| A1 | every API response captured has `retcode == 0` |
| A2 | `getBuild(new).data.tag == --new-tag`; `getBuild(old).data.tag == --old-tag` |
| A3 | manifest blob `md5(decompressed) == manifest.checksum` |
| A4 | `manifest.checksum == id 32-hex suffix`; `id 16-hex prefix` recorded as `opaque` |
| A5 | decoded manifest `file_count`/`chunk_count`/`uncompressed_size` reconcile with `getBuild.stats` |
| A6 | per chunk: `len(raw blob) == compressed_size`; `md5(raw) == compressed_md5`; `md5(zstd(raw)) == uncompressed_md5`; `len(decoded) == uncompressed_size` |
| A7 | `assemble(materialize_old)` has `md5 == old entry.md5` |
| A8 | `assemble(materialize_new)` has `md5 == new entry.md5` |
| A9 | `assemble(REUSE-from-old ∪ patch_fetch)` byte-equals `assemble(materialize_new)` |
| A10 | every reused chunk's old-file slice MD5 == `uncompressed_md5` |
| A11 | chunk offsets gapless from 0, ascending, `Σ uncompressed_size == size` |
| A12 | `patch_fetch` disjoint from the reuse set, and `⊆ materialize_new` |
| A13 | `game/config.ini` re-parses with `game_version == --old-tag` |
| A14 | `game/` contains no path outside `expected/`'s manifest set + the tool-read config files |
| A15 | `diff/` counts equal the recomputed set differences |
| A16 | `checksums.json` covers every file written under the artifact root, and re-hashing matches |
| A17 | each required matrix class is `captured` \| `covered_by` \| `over_budget` \| `unavailable` - never absent |
| A18 | the bytes rebuilt from `chunks/` are byte-for-byte the bytes `game/` and `expected/` hold |
| A19 | each two-sided captured file differs between `game/` and `expected/` exactly when its class says it should |
| A20 | a patchmap's `totals` and `expectations` are the arithmetic of its own `plan` |
| A21 | the bundle covers both sides of the reuse boundary: at least one capture with nothing reusable and at least one with something |
| A22 | the bundle covers both sides of the moved boundary: at least one capture whose reused chunks are in place and at least one whose reused chunks moved |
| A23 | the bundle covers both sides of the size boundary: at least one capture whose file grows and at least one whose file shrinks |

The ids split by recorder: A1–A17 and A19 are the run assertions, A21–A23 are
the capture-coverage assertions, and A18 and A20 come from `verify` only — so
a capture records the first two groups and never the last.

### A21, A22 and A23 — the coverage the class set exists to buy

The boundaries of the patch space, and each one has two sides. A bundle
that happened to contain a file with nothing reusable would say nothing about
the other side of that boundary, and a reader would have to take the class names
on trust — which is exactly the trust this tool exists to replace with a
measurement. The assertions read the patchmaps' own arithmetic — the
plan's counts and the two sides' sizes — and say whether the bundle covers
both sides of each boundary.

**An absent side is no file, not a file of zero bytes.** The old side of an
`added` capture is *no file* and the new side of a `removed` capture is *no
file*; neither is a file of zero bytes, and the difference matters: a file that
is **created** has grown and a file that is **deleted** has shrunk, whether it
is a hundred bytes or none at all. What changed is the file, not the byte
count. A file present on both sides grows or shrinks when its two sizes say
so.

**A capture with no plan is on neither side of the reuse boundary.** It has no
target, so it has nothing to reuse and nothing to fetch, and counting it as
"nothing reusable" would be a false claim about a capture that says nothing at
all.

**They are fatal in a capture and a finding in a `verify`,** and the difference
is the point. A capture's contract is "a bundle that covers the patch space", so
a capture that does not cover it fails its own run and names the assertion. A
bundle's *coverage* is a design property, not an integrity one: a narrow bundle
(a tight `--max-download-bytes`) or a hand-built one is still internally
consistent, so `verify` reports the shortfall as a **finding** and the bundle
still verifies. `verify`'s job is to prove the bundle still says what it said —
and "this bundle does not cover both sides of the reuse boundary" is a thing it
said.

**Which ids a `capture` records, and which fail the run.** `capture` records
**A1–A17, A19 and A21–A23** — A18 and A20 are statements about the bundle rather than
about the run, so no capture records them and a reader who sees either id in a
capture's `selfcheck.json` has been handed a `verify` report. **Every** recorded
id is fatal: a failure in any of them ends the run with exit `3`, because a
failure in A15–A17 (the documents this tool just wrote) means the bundle is
internally inconsistent, which is as untrustworthy as a wrong digest. A row that
was **skipped** rather than failed is a different verdict and exits `0` with
`result: "incomplete"`: a `--no-chunk-blobs` run cannot prove A6–A12, A19 or
A21–A23,
records those ids as skipped, and says so rather than claiming a pass. A caller
that cares must read `result`, not just the exit code.

**A17 is about the matrix being *complete*.** Every class has a row, and every
row says what happened to it — `captured`, `covered_by` (another capture answers
it), `over_budget` (a candidate existed and this run's budget would not pay for
it) or `unavailable` (no path in the pool satisfies it). None of those four is a
failure of the bundle: a matrix that records `over_budget` is *more* honest than
one that fails. The refusal is `--require-class`'s job, and a class the caller
named and did not get is exit `4`.

### A18 — and what `verify` does *not* re-derive

None of the captured-run assertions asks whether `game/` is what the retained
blobs say it is. That is the bundle's central claim and the reason `materialize`
exists, so it gets an id of its own. It cannot be recorded by a capture, because
it is a statement about the bundle rather than about the run.

### A19 — the converse of A14

A14 asks one direction: is `game/` free of paths the tool under test would build
a plan against? It cannot see the other failure — a capture admitted for
`reuse_in_place` whose two variant files came out byte-identical. That
bundle would satisfy A14, satisfy A7/A8 (each side matches its own declared MD5),
and be useless, because the fixture would hold no evidence of the patch it was
captured for.

A19 is found by comparing the two trees. It skips one-sided captures (`added`,
`removed`) — their file is absent from one tree *by construction*, which is the
point of the class — and it is skipped under `--no-chunk-blobs` for the same
reason A6 is: with no assembled sides the check would pass vacuously, and a green
row about nothing is the exact failure mode this crate keeps having to fix.

### A20 — a patchmap must add up to itself

It re-sums `compressed_size` over the plan's `FETCH` entries, recounts
`reuse`/`fetch`/`moved`, and checks that `expectations.download_bytes` is that
same figure. `verify`-only, like A18. It exists because a patchmap can carry
`"plan": null`, `"totals": null` and `"expectations": { … "download_bytes": 0 }`
for an `added` capture and still be green — nothing else looks. §13 of the schema
records the rule that prevents it; A20 is what stops the rule being quietly
dropped.

### What `verify` re-derives, and what it does not

`gircap verify` re-derives A6, A7, A8, A11, A13,
A16, A17, A18 and A20. It does not re-derive A1–A5, A9, A10, A12, A14, A15, A19
or A21–A23: the former are statements about the API bodies, the
manifests and the diff, and re-running them inside the bundle would be re-running
the capture's own algorithm against the capture's own output, which can only ever
agree; the coverage assertions are the bundle's **coverage**, which `verify`
reports as a finding rather than as a failed check (see A21 above).

The re-derived set is split in two, and `SUMMARY` names both as `checks_derived=`:

| set | ids | what it means |
|---|---|---|
| `REDERIVED` | A6, A7, A8, A11, A13, A16, A17 | re-derived **and** written down by the capture, so `verify` can cross-check them against the recording (`agrees_with_recording=`) |
| `DERIVED_UNRECORDED` | A18, A20 | re-derived from the bundle's own documents, but no capture records them — there is nothing to agree with |

Keeping them apart is what stops the summary claiming a cross-check that cannot
happen. `checks_covered_by_recording=` names the complement.

One asymmetry worth stating: **A6 is re-derived against `chunks/index.json`, not
against the manifests.** The four manifest-declared checks are already recorded in
the index; re-deriving them would need the manifest, and a verifier that reaches
for the manifest to check the manifest's own blob is checking the wrong thing.
What `verify` re-derives is the part the index is responsible for — that the file
at `stored_path` is the bytes the index describes. A blob the index lists with no
path (which is what `--no-chunk-blobs` produces) is **red, not skipped**: that is
the finding that the bundle cannot be materialized.

### `--require-class` defaults to **nothing**

An empty `--require-class` is **not** "every required class". The implementation
requires nothing unless a class is named, so a capture whose matrix leaves a
class `unavailable` still exits `0`; the unavailable row is the finding, not the
exit code. That is a deliberate reversal of "all required classes", and the live
pair is why: requiring every class by default would make *every* run of a pair
that lacks one of them exit `4`. `unavailable` is a fact about the manifests;
`over_budget` is a fact about this run's flags; only a class the caller named
is fatal. A caller that needs the stronger rule asks for it:

```
gircap capture … --require-class identical --require-class added
```

and gets exit `4` when one of them is unmet.

---

## 7. CLI

```
gircap capture
  --biz hk4e_cn|hk4e_global|hk4e_bilibili     (default hk4e_global)
  --out <DIR>                                 (default ./artifacts)
  [--new-tag latest|<tag>]                    (default: getGameBranches main.tag)
  [--old-tag <tag>]                           (default: main.diff_tags[0])
  [--per-class N]                             (default 1 — files per matrix class)
  [--max-download-bytes N]                    (default: unlimited)
  [--require-class <id>…]                     (fail if unmet; default: NONE)
  [--files <rel-path>…]                       (bypass selection; still scored + recorded)
  [--audio <code>…|none]                      (default en-us; sets the scan file AND
                                               the selection pool — see §4.1/§4.3)
  [--manifest-detail full|paths-only]         (default full)
  [--gzip-threshold <bytes>]                  (default 1048576)
  [--probe-tags <tag>…]                       (default: diff_tags ∪ {old,new}; JSON only)
  [--no-chunk-blobs]                          (metadata only; declares A6–A12,
                                             A19 and A21–A23 skipped)
  [--hyp-base <URL>]                          (testing seam; default: the
                                             production base for --biz)
  [--sophon-base <URL>]                       (testing seam; see --hyp-base)
  [--max-response-bytes <bytes>]              (default 67108864; one response
                                             body's ceiling)
  [--max-decompressed-bytes <bytes>]          (default: one decompressed body's
                                             ceiling; recorded in MANIFEST.json)
  [--jobs N]                                  (default 4)
  [--retries N]                               (default 3, including the first)
  [--timeout S]                               (default 60 seconds)
  [--log-level LV] [--log-file-level LV] [--log-file P] [--no-log-file]
  [--output text|json]                        (default text; the log defaults are below)

gircap verify      --artifact <DIR>            # re-derive A6,A7,A8,A11,A13,A16,A17,A18,A20, no network
gircap materialize --artifact <DIR> [--out DIR] [--verify] # rebuild old/new files from chunks/, no network; --verify adds the full verifier
gircap list        --root <DIR>               # index every capture under a root
```

`materialize` writes files, so its default path only rebuilds from `chunks/`:
the summary carries `verification=rebuild_only`, `checks_derived=A11` (the
tiling the rebuild enforces) and `checks_skipped=` naming every id the full
verifier would have reported, with `agrees_with_recording=not_checked`. The
verdict (`result`, `checks_*`, `exit_code`) is still explicit. `--verify` runs
the full verifier as well and reports `verification=full` with the complete
`checks_*` counts and the boolean `agrees_with_recording`; `gircap verify` is
the command for checking a bundle without writing anything.

### Exit codes

| code | meaning |
|---|---|
| `0` | the run completed. **Read `result`**: `pass` means every asserted invariant is green, `incomplete` means rows were *skipped* (a `--no-chunk-blobs` bundle) rather than proven |
| `1` | usage / configuration error |
| `2` | network or API failure (incl. an unservable `--old-tag`, and a writer `io::Error`) |
| `3` | an assertion failed — the artifact is **not** trustworthy |
| `4` | a `--require-class` could not be satisfied |

Codes `3` and `4` are the two that leave a tree behind, and they are the two the
failure summary marks `artifact_trustworthy=false`. Exit `0` with `result:
incomplete` is not a pass: a `--no-chunk-blobs` capture provably cannot establish
A6–A12, A19 or A21–A23, so it exits `0` and records them as skipped; a harness
that treats "exited 0" as "every claim in this bundle is proven" will be wrong
about exactly the bundles that prove least.

**A class the budget refused is not a failure, and that is a change worth
stating.** `--max-download-bytes` can refuse a class the capture cannot afford;
the matrix records it as `over_budget` with its reason, and the run exits `0`.
A17 accepts that row, because a matrix that says "a candidate existed and this
run's budget would not pay for it" is *more* honest than one that fails — and
the information is not lost: the row's reason, the `SUMMARY` line's
`captures_over_budget=` and the `budget` block in `diff/matrix.json` all carry
it. The guard rail is `--require-class`: naming a class makes it fatal, and an
unmet one is exit `4`. Before this, A17 failed on `over_budget` and the run
exited `3`, which made a capture that had dropped most of its classes look
untrustworthy rather than incomplete. The row is a fact about the run; the
exit code is a verdict on the bundle.

### Environment, parse exits and `SUMMARY` fields

Three environment variables reach this tool. Precedence for the log variables
is flag, then environment, then default (`LogPlan::resolve` in
`crates/log/src/plan.rs`, reached through `girpr_log::env_options`):

| variable | answers for | when it applies |
|---|---|---|
| `GIRCAP_LOG_FILE_LEVEL` | `--log-file-level` | only when the flag is absent. An empty value is unset; an unparseable one is dropped with a warning and the default file level takes its place — a stale export must not stop a run |
| `GIRCAP_LOG_FILE` | `--log-file` | only when the flag is absent (and `--no-log-file` is not given, which turns the file off regardless). An empty value is unset |
| `GIRCAP_TEST_ZERO_BACKOFF` | the capture retry sleeper | test-only hook: the exact value `1` selects the zero-delay sleeper (`zero_backoff`/`zero_backoff_from` in `src/run/mod.rs`) instead of the production backoff, and the run logs a `hook=GIRCAP_TEST_ZERO_BACKOFF` marker at that point. Unset, empty or any other value is off. It is deliberately not `cfg(test)`, because the integration tests spawn the real binary and set it on the child |

`RUST_LOG` is covered under Output below: it adds console directives and
cannot change this program's own level.

Parse exits are remapped before they reach the table above, in
`clap_error_code` (`src/cli/mod.rs`, delegating to
`girpr_cli::clap_error_code` with this tool's usage code): `--help` and
`--version` map to `0`, and every other clap error maps to `1` — including a
missing subcommand, which clap renders as a help screen but which is a usage
error, not a help request. A flag typo therefore never exits with clap's
default `2`, which this tool reserves for network or API failure.

**`SUMMARY` key lists are owned by their builders, not enumerated here.**
This section states what the records mean; the exact keys each command's
terminal record carries are the generating code's contract, so a reader who
needs the field list reads the builder named for the command:

| command | summary builder |
|---|---|
| `capture` | `capture_summary` over `CaptureSummary` (`src/report/mod.rs`) |
| `verify` | `run::verify` (`src/run/mod.rs`) |
| `materialize` | `run::materialize`, through `rebuild_only_summary` and `materialize_verified` (`src/run/mod.rs`) |
| `list` | `run::list` (`src/run/mod.rs`) |

The meanings that are contracts are stated where they belong: the
derived/skipped id sets in §6, and below, the rule that a failing `capture`
emits its measured summary before its failure summary, so the last record is
the verdict.

### Output

stdout is a pure data plane: **records, one per line, the terminal one last.**
With `--output text` a record is `LABEL k=v k=v …`; with `--output json` it is one
object per line, NDJSON, no enclosing array. All narration goes to stderr via
`tracing` and to a JSON-lines log file. The only `println!` in the crate is the
record emitter.

**A release build always writes a log file; a debug build writes one only when
it is asked to.** A release build's default is
`<exe-dir>/logs/gircap_<timestamp>.log`; `--log-file` and `GIRCAP_LOG_FILE`
name one otherwise, in that order, and `--no-log-file` turns the file off in
any build. Its verbosity is `--log-file-level` (`debug` by default in a debug
build, `info` in a release build), the console's is `--log-level` (`info` by
default). `RUST_LOG` *adds*
to the console — it can turn up other crates, but it cannot change this
program's own level, because a flag is what the person running the tool typed.
The policy is the workspace's and lives in `crates/log/`, shared with the
repair binary and `girsync` — see §2. The terminal `SUMMARY` record also
mirrors to the console at `info` in both output modes, and `--log-level warn`
suppresses that console mirror while the file record is retained.

**The console filter is scoped to `gircap`.** It was the bare level before the
policy was shared, so `reqwest`'s and `hyper`'s own `info` lines reached
stderr; they do not any more, and the log file is where a reader now looks for
them. The scope is what makes `--log-level` mean *this program's* verbosity
rather than the verbosity of everything it links.

**The last record is always the terminal one.** `list` writes one `bundle` record
per bundle it found and then its terminal record, so a machine can read every
per-bundle fact (path, tags, capture id, patchmap count, blob count,
`selfcheck`, `complete`) from stdout instead of parsing stderr narration, and can
read the stream until the end rather than expecting one line and parsing it.

A **failing** `capture` emits **two** records: first the run's own summary —
carrying the numbers it had already measured, `stage=artifact`, and
`exit_code=0` — and then the failure summary, carrying `result: "error"`,
`exit_code=3` and `artifact_trustworthy=false`. `stage` is what tells the two
apart: the failure record does not carry it. A harness that reads the *first*
terminal-looking line of a failing run will read `exit_code=0` off a run that
exited `3`, so it must read the **last** record; a harness that wants the run's
numbers rather than the verdict matches on `stage=`.

```
$ gircap list --root artifacts --output json
{"event":"bundle","tool":"gircap","version":"<version>","path":"…/<capture id>","id":"<capture id>","tags":"<old> -> <new>","patchmaps":<count>,"blobs":<count>,"selfcheck":"pass","complete":true}
{"event":"bundle", … ,"id":"<another capture id>", …}
{"event":"list","tool":"gircap","version":"<version>","result":"ok","root":"artifacts","bundles":<count>, …,"exit_code":0}
```

`event` is the discriminator and **always leads**, so a consumer can dispatch
mid-stream. Its value is the record's command for the terminal record
(`capture` / `verify` / `list` / `materialize`) and the label lowercased
otherwise (`BUNDLE` → `bundle`) — a `BUNDLE` record saying `event: "list"` would
tell a reader nothing the label does not. Within one object the keys are **names**:
read them by name, never by position. Values are percent-escaped and the field
separator is a space, so a harness can `split(' ')` without quoting rules.

A directory under the root that does not open as a bundle is **not** a record.
It stays stderr-only: there is no bundle to describe, so a record would have to
carry the failure instead of the facts.

**The summary still counts the ones that are bundles.** A directory that is not
a bundle at all — a half-written capture — is stepped over, and a directory
that *is* a bundle this build refuses (an older schema, which is a permanent
condition with a known fix) is named on stderr with the reason and counted in
the summary's `bundles_unreadable`. An operator whose inventory quietly omits a
bundle has an inventory that is wrong.

A walk that cannot **see** a directory or a bundle manifest — `read_dir` fails,
one of its entries fails, an entry cannot be stat'ed, or a `MANIFEST.json` that
is there cannot be read — is not a shorter listing: `list` stops with a usage
error naming the directory, entry or manifest it could not read. A subtree it
never saw may hold a bundle, so `bundles_unreadable` alone cannot make the
inventory honest.

---

## 8. Consuming the bundle with `girpr`

The bundle is built to be handed to the main tool.

**The example paths and figures in this section are illustrative**, drawn from
an earlier live capture. The bundle under test names its own captured paths in
`MANIFEST.json` and `patchmaps/` and carries its own figures there; those are
authoritative. Read the steps below as a recipe, not as a table of constants.

| what you want to do | needs | status |
|---|---|---|
| inspect / assert from the metadata alone | nothing — `MANIFEST.json`, `patchmaps/`, `verify/` | ✅ works |
| rebuild old/new files offline | `gircap materialize` | ✅ works |
| **run `girpr --game-path <copy-of-game>` and check it patches to the new version** | **`girpr` path inclusion/exclusion** | ✅ **shipped** — `girpr --include <GLOB>` |

`girpr`'s README is the authority on what its flags guarantee — in particular
that a filtered-out path is treated as nonexistent and so is invisible to the
files-cleanup as well as to the repair, and that a scoped run does not bump
`config.ini`.

### 8.1 Why the scope is needed, and what it changed

`game/` holds a handful of files. Run the main tool against it unscoped and the
main tool does what it is specified to do: build the plan from the **whole live
manifest** and fetch every file in it. A run meant to repair one small file would
pull the entire live game, and a `--purge-after` run would also delete every file in the
bundle that the live manifest happens not to contain.

That is correct behaviour for the main tool and not something `gircap` should
work around — which is why the fix belongs in `girpr` rather than shimmed here.
The invocation is:

```
girpr --game-path <copy-of-game> --biz hk4e_global
      --include "GenshinImpact_Data/Plugins/HoYoChannel.dll"
      …
```

and `SUMMARY download_bytes` can be compared against each capture's
`patchmaps/<id>.json → totals.download_bytes`.

**`gircap` does not depend on `girpr`.** It does not invoke it, does not read
its flags, and does not shim them; §2's independence rule holds and the grep over
`tools/capture/src/` returns doc comments only. The end-to-end check therefore
lives on the `girpr` side (`girpr`'s `tests/artifact_repair_bridge.rs`), is `#[ignore]`d
because it needs a bundle and takes minutes, and is run by hand.

### 8.1.1 The procedure, and the numbers it must produce

Recorded so that whoever runs it does not have to reconstruct it, and so that a
result can be checked rather than believed. Every figure below is checked against
the bundle's **own** patchmap — nothing here is a constant to hard-code.

1. **Copy `game/` to scratch.** `girpr` writes into the game directory, so point
   `--game-path` at the copy and never at the bundle: that is what keeps a
   cleanup flag from turning into a way to destroy the evidence. Give each capture
   its own minimal scratch copy of the one path it is about (plus `config.ini` and
   the audio scan file), so the reuse map stays anchored to the old version and one
   capture cannot see another's writes. Afterwards
   `gircap verify --artifact <bundle>` must still exit `0`.

2. **Pre-flight for free, before spending anything.** `--print-plan` does not
   repair, purge or bump, and it is not an offline mode — it still fetches the
   API — but it costs no payload:

   ```
   PLAN files=1 est_download_bytes=<download bytes> purge_files=0 purge_bytes=0 scoped=1
   ```

   `est_download_bytes` is **`totals.download_bytes`**. `files=1` proves the glob
   selected the intended path and nothing else, and `purge_files=0` is the scope
   holding over the cleanup.

   `--check-only` is the other free check, and it **is expected to report
   damage**: under `--include <a capture path>` the run verifies only that one
   path against the *new* manifest while the copy still holds the *old* bytes,
   so the repairable captures come back damaged and exit **`4`**. Only
   `identical` is clean and exits `0`, because its bytes already match. A `0`
   here would mean the check looked at nothing.

   What it names is what makes it useful:

   ```
   CHECK fail: md5 file=GenshinImpact_Data/… expect_md5=<new md5> actual_md5=<old md5>
   ```

   this capture's `new.md5` and `old.md5`. Those two come from `tracing::warn!`
   in `src/repair/phases/check.rs`, so they reach **stderr and the log file
   only, never stdout** — on the data plane the only signal is `exit 4`. A
   mismatch means the fixture and the tool disagree about the file before a
   single byte moves.

3. **Repair, once per capture**, with `--include` naming exactly that capture's
   path, plus `--jobs 1` and `--fail-fast`. That single-path scope is the bound:
   a file ceiling would be vacuous here. Captured paths can contain a space, so
   quote the glob. One run per capture is what
   makes `download_bytes` attributable; a single run over all captures sums to the
   same total but cannot be compared per capture. `removed` is the exception and
   takes `--purge-only` instead of `--repair-mode inplace` (§8.1.2).

4. **Assert the cross-tool claim**, per capture — the assertions, and the
   run's preconditions:

   | # | assertion | read from |
   |---|---|---|
   | 1 | the patched file's bytes are `expectations.result_md5`, and its length is `new.size` | the file on disk |
   | 2 | the chunks asked for are exactly the `plan[]` entries whose decision is `FETCH`, and **none** of the `REUSE` ones was asked for | **the replay server's own request log** — see below |
   | 3 | `SUMMARY download_bytes` equals `patchmaps/<id>.json → totals.download_bytes` | `SUMMARY` |
   | — | *precondition:* exit `0`, `local_manifest=ok`, `scoped=1`, `config_bumped=0` | `SUMMARY` |
   | — | for `removed`: the path is gone, and `deleted_extra_bytes` equals `old.size` | `SUMMARY` + the tree diff |

   **The normative source for assertion 2 is the server's.** The bridge runs a
   shim that records what it was asked for, and that record is the primary
   answer: it is the only one that sees every request, including any that no
   client-side log line describes.

   The procedure reads assertion 2 out of a log file at `--log-file-level trace`
   as the fallback for a reader with no shim — name one with `--log-file <path>`,
   which is written in any build. Its own caveat
   is the reason the server log is better: **a reused chunk is logged too**, as
   `reuse slice md5 ok -> copy chunk=<id>`, so a naive substring search for the id
   reports a violation on a perfectly correct reuse. Match on the *download*
   record, never on the bare id: `chunk downloaded chunk=<id>` and
   `no local reuse candidate -> download chunk=<id>`.

   `local_manifest=ok` is the precondition's teeth. Without it a run whose local
   manifest failed to load still exits `0` with a plausible byte count, having
   reused nothing; the key is emitted only when a local version was known and the
   lookup was attempted, so it separates a real reuse from a full re-fetch.

   **"Nothing outside the scope moved" is `girpr`'s own claim, not this
   bundle's**, and it is asserted where the tool is: on a crafted multi-file
   manifest, in `girpr`'s `tests/repair_machinery.rs`.

5. **Do not pass `--purge-after` / `--purge-before` for a repair run anyway.**
   There is nothing to delete under a one-path scope, and a run that deletes
   something is a run whose evidence you then have to reason about. Passing them
   is not *unsafe* — `repair::purge::classify_purge_path_visible` tests the scope
   first and returns `Keep` for anything not visible, so a scoped cleanup cannot
   reach the rest of the fixture — but `purge_files=0` in the `PLAN` line above
   is the direct evidence that the cleanup had nothing to do.

### 8.1.2 `removed` needs a different run, and a different assertion

A `removed` path is absent from the new manifest by construction, therefore
absent from every repair plan. The only work that can touch it is the
files-cleanup, so it gets a **cleanup-only run** scoped to that one path — add
`--purge-only` — and its assertion is that the path is **gone afterwards** and
that nothing was downloaded. Not a byte total, because there is no patch to cost.

```
girpr --game-path <copy-of-game> --biz hk4e_global --purge-only
      --include "GenshinImpact_Data/StreamingAssets/AssetBundles/blocks/00/00664172.blk"
→ SUMMARY total=0 … download_bytes=0 deleted_extra_bytes=<old size> exit=0
      scoped=1 config_bumped=0 plan_files=0 local_manifest=ok
```

`plan_files=0` is correct and is not a failure: there is nothing to repair. The
two figures worth checking are `deleted_extra_bytes=<old size>`, which is the
patchmap's `old.size`, and `download_bytes=0`. `expectations.absent_after: true`
says exactly this, so the artifact's contract and the run's output agree.

Only the `--include` glob is shared with the other captures; `--purge-only` is the
one flag that makes this capture different, and leaving it off would make the run
exit non-zero for the same reason a repair run would.

### 8.1.3 Do not pass `--audio` under a scope

A consumer reaching for `--audio en-us` — the natural reflex, and the flag this
capture was itself made with — is **refused**, not silently honoured. Verified by
hand against this bundle:

```
girpr --game-path <copy-of-game> --biz hk4e_global
      --include "GenshinImpact_Data/Plugins/HoYoChannel.dll" --audio en-us
→ exit 1: --audio writes the scan file at 'GenshinImpact_Data/Persistent/audio_lang_14',
  which is outside the active path scope; include it or drop one of the two flags
```

That path is this bundle's own audio scan file, which holds `English(US)`. The
refusal is right: an explicit `--audio` mutates a path the scope has declared
nonexistent, and the scan file is the one file a consumer is most likely to
invalidate by accident. Omitting the flag is also what makes the run a no-op here —
the run autodetects from the scan file and resolves to `en-us`, which is exactly
the state the bundle was captured in.

Three details worth knowing rather than rediscovering:

- **The escape hatch is to include the scan file.** Adding
  `--include "GenshinImpact_Data/Persistent/audio_lang_14"` makes the same run
  exit `0`. It is never hardcoded in `girpr`; the path comes from
  `getGameConfigs`. Including it does not add it to the repair plan — `files=1`
  either way — so this is a legitimate alternative if a run really does need to
  set audio.
- **The refusal is skipped on a read-only run.** `ctx.readonly()` is
  `dry_run || check_only`, and the guard is behind it, so `--check-only` or
  `--dry-run` can carry `--audio` under a scope without complaint. That is not
  inconsistency: neither writes the scan file, so there is no conflict to refuse.
- **The path is `/`-separated and case-insensitive**, like every other glob, and
  `*` also crosses `/` — which is why step 3 names the path with `--include`.

The expected per-capture figures come from each artifact's own patchmap, never
from a fixed table: `expectations.download_bytes` (which must equal the run's
total), the plan's reuse / fetch / moved counts, and `expectations.must_not_fetch`
(the chunk ids a working reuse path skips). `removed` is the exception — it is a
cleanup run with no plan, and downloads nothing.

Every capture exits `0`. The sum of the patchmaps' `download_bytes` figures is
the cross-tool total, and the chunks named in each capture's `must_not_fetch`
are never downloaded. Only the captures' own paths changed on the
scratch copy — the `added` file appeared, the `removed` file disappeared, the
`identical` one was left alone, and the remaining two-sided ones were modified in place — so
the scope held across every run (a `--print-plan` pre-pass plus a real run
per capture). The bundle itself was never a working tree and still verifies.

**One capture, one class.** The class set is a partition on the content, so a
file answers exactly one class and the bundle holds a capture for each class.

`added` and `removed` are the two one-sided captures and they are not shaped like
the rest, so read them with §13.1 of the schema:

- **`added` has a `plan` and `totals` after all.** Every entry is `FETCH`, and
  `download_bytes` is the whole file's compressed download cost. The figure
  is real, not a defaulted zero; see §13.2 of the schema.
- **`removed` has no `plan` and no `totals`** — there is no new side to patch to,
  so the reuse / fetch / moved cells above are empty rather than `0 / 0 / 0`.
  Its `download_bytes` is `0`, and that is a true value: a removal downloads
  nothing. The run that produces it is a cleanup run, and the size it reports is
  `deleted_extra_bytes` = `old.size`; see §8.1.2.

The captures that carry a total of their own are summed by the bridge from the
patchmaps; `added` contributes its whole-file download cost.

### 8.2 What the artifact provides so that the check is cheap to run

- `expected/` gives the exact bytes a correct run must produce, so the
  comparison is `md5`, not eyeballing.
- `patchmaps/<id>.json → expectations` gives `download_bytes` (must equal),
  `result_md5` (must equal) and **`must_not_fetch`** (must not be requested) —
  the last one names the chunk ids a working reuse path skips, so a broken reuse
  path is a specific, nameable failure rather than a byte-count mismatch.
- `patchmaps/<id>.json → plan[]` says, per chunk, whether the bytes are already
  in the old file (`REUSE`) or have to come off the network (`FETCH`). The set
  of chunks a run asked for is exactly the `FETCH` set, so a run that fetched
  more than the patch says, or less, is nameable.
- `game/config.ini` already reads the old version, so the run takes the
  `getBuild(old)` reuse path without extra flags.
- `verify/` makes the fixture's own integrity a precondition, so a bundle that
  fails the check can be ruled out as the cause.

---

## 9. Decisions taken

| decision | value | where |
|---|---|---|
| workspace membership | **workspace member** — the root `Cargo.toml` lists the product, the shared `crates/*` leaves, the dev tools and gircap's own mechanics/test-support crates; `default-members` keeps a plain root build to the product | [`02-plan.md`](../../tools/capture/docs/02-plan.md) §0 |
| artifact root | **`artifacts/` in the repo, gitignored** — bundles are large and regenerable | [`02-plan.md`](../../tools/capture/docs/02-plan.md) §0 |
| `--audio` default | **`en-us`** — launchable default, and it widens the selection pool | §4.3 |
| `--per-class` default | **1** | §4.1 |
| per-class variants | **no individual flags** — the matrix is the interface | §4.1 |
| `schema_version` | the artifact schema owns the current value and the fields it makes required, and points at the crate's `SCHEMA_VERSION`; a bump is a deliberate decision, not a default | [`01-artifact-schema.md`](../../tools/capture/docs/01-artifact-schema.md) |
| commit discipline | **one commit per change, each with its own gate result in the message** | [`02-plan.md`](../../tools/capture/docs/02-plan.md) §0 |

---

## 10. Out of scope

- No patching, no hdiff, no 7z, no predownload, no purge simulation
- No `getGameScanInfo`, SDK, WPF, or plugin enumeration
- No cross-build *cross-file* chunk reuse modelling beyond **measuring and
  recording** it — new chunks often have an MD5 present somewhere in the old
  manifest, though a chunk reusable *only* from a different old file is rare;
  the volume forgone by same-file-only reuse is recorded in
  `diff/reuse_pool.json` because it quantifies a deliberate simplification, not
  because `gircap` acts on it.
- Audio manifests are captured for the selection pool and can supply a capture
  when the `game` pool has no candidate for a class, but no audio *bulk* beyond
  the selected files is ever downloaded
