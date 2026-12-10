# Artifact bridge — serving a capture bundle to `girpr`

**Status: shipped.** `tests/artifact_repair_bridge.rs` + `tests/artifact_repair_bridge/`
in the `girpr` package.

**Scope:** the `girpr` crate and its test tree. `tools/capture` (`gircap`) is
named because that is where the input comes from; nothing here changes it.

This document states what the harness does and what it does not do. The
implementation is written against it, so the contract stands as written.

---

## 1. Why it exists

`gircap` writes a self-contained bundle per version pair: a real `game/` fixture
with real files for the patch shapes, the API bodies and manifests behind them,
every chunk blob, `expected/` ground truth, and a `patchmaps/<id>.json` per
capture. The bundle can be inspected from its metadata, rebuilt old/new
offline, and checked for its own integrity. What it cannot do yet is **run `girpr
--game-path <artifact>/game` and assert it patches to the new version.** That
path is what this designs.

A **loopback server that replays one artifact bundle**, plus a **driver that runs
the real `girpr` binary against it and checks the result**.

### 1.1 The claim, and only the claim

> **`girpr`'s output is identical to what another repair tool computes, whatever
> `girpr`'s internal implementation happens to be.**

`gircap` computes the patch independently — its own manifest diff, its own
reuse scoring, its own arithmetic — and records the ground truth in the
bundle. `girpr` is then run against the same inputs and its result is compared.
That is a **cross-tool** claim, and it is made by the assertions per capture (§7).

Everything else about `girpr` — which tier it picked, which direction it wrote
in, whether it trimmed eagerly, what its `SUMMARY` line said — is **`girpr`'s own
business**. It is not shared with any other repair tool, it is not what the
bundle is for, and it is tested where it belongs: on crafted fixtures, in
`girpr`'s `tests/repair_machinery.rs`. A small crafted input states a decision
exactly, and a bundle of real game bytes states it at the price of a download.

**The claim is not specific to one version pair.** The suite resolves whatever
bundle it is pointed at and runs the same capture classes against that pair's
own files and byte totals; the capture classes are defined by the bundle's
matrix, not by a particular pair. No claim about one pair is promoted into this
spec.

**No bundle is kept in the tree**: `artifacts/` is gitignored, and a bundle is a
large collection of real game bytes rather than a document. The check is one a
reader can reproduce rather than one they have to take on faith. Reproduce it
by capturing a different version pair:

```
cargo run -p gircap -- capture --old-tag <old> --new-tag <new> --out artifacts
```

and point the bridge at the result with `GIRPR_ARTIFACT_BUNDLE=<dir>`. The
captures are then the same classes over a captured pair's files, and the byte
totals are the pair's own — each capture's fetched total depends on the pair
and is not a fixed figure.

| | the bridge does | the bridge does not |
|---|---|---|
| network | loopback only | touch the internet, ever |
| disk | reads the bundle, writes a scratch copy of one file | write inside the bundle |
| the bundle | consumes it | regenerate, repair, or re-capture it |
| `girpr` | runs the real binary, reads `REPORT`/`PLAN`/`SUMMARY` | import `girpr` as a library, link it, or reimplement its logic |

Preparing a bundle is a **separate, human-run, network-using step** that already
exists — `gircap capture`. The bridge begins after it. That split is what makes
"offline" a property of the design rather than a promise: the bridge never
captures, so it never needs the internet.

**Independence is one-directional, and the point is to not couple.** `gircap`
must not depend on `girpr` and must not invoke it, so the bridge lives on the
`girpr` side. Nothing in the capture's tree reaches for the `girpr` binary.

### 1.2 What is not here

| | where it is |
|---|---|
| the repair's own decisions — the tier, the write direction, the trim, the growth, the mode, the resume, and what a malformed manifest does | `girpr`'s `tests/repair_machinery.rs` — crafted fixtures, always on |
| the replay server's own behaviour — the rewrite, the `build_id` invariant, the request log, the recorded failure shapes | `tests/artifact_server.rs` (a module of `tests/contracts.rs`) — a synthetic mini-bundle, always on; the empty `getPatchBuild` answer also has an always-on case in the bridge binary |
| the bundle's own consistency — the matrix against the patchmaps, and the discovery that finds them | `gircap`'s `tests/bundle_consistency.rs` — the bundle is built by the tool's own writers |

---

## 2. Placement

**A `#[ignore]`d integration test in the `girpr` package** —
`tests/artifact_repair_bridge.rs`, with the replay server in a shared library module
(`app/test-fixtures/src/artifact_server.rs`, §2.1) rather than beside it — not a
new workspace member and not a `src/bin/`.

The deciding constraint is Cargo's `CARGO_BIN_EXE_<name>`, which is set only
when building a test, bench or example target. An integration test in the
package that owns the binary gets the absolute path to the binary Cargo just
built, for free. A separate crate does not, and neither does a plain `src/bin/`
helper: both start by hand-rolling discovery or demanding a prior
`cargo build -p girpr` plus a guess at `target/{debug,release}/girpr[.exe]`.

That matters because the whole point of the bridge is to prove that **`--include`
and `--hyp-base` reach `HypClient`** through the real flag-parsing path. Calling
`repair::run` with a hand-built `RunCtx` would exercise the library and prove
nothing about the surface.

| alternative | why not |
|---|---|
| `tools/e2e` crate | earns its keep only if it also captures bundles, which `gircap capture` already does. Costs binary discovery, a workspace member, and README/doc rows |
| `src/bin/*.rs` | same discovery problem, inside the shipping package |
| feature-gated test (`#![cfg(feature)]`) | a broken bridge would stop compiling with no default build noticing; compile-time coverage of the harness is worth more than the extra test compilation it costs |

### 2.1 The server is its own library module

```rust
// tests/artifact_repair_bridge.rs
#[path = "artifact_repair_bridge/bundle.rs"]
mod bundle;
#[path = "common/mod.rs"]
mod common;

use girpr_test_fixtures::artifact_server as server;
use server::{Bridge, Bundle, HitKind, Origins};
```

The replay server lives in
`app/test-fixtures/src/artifact_server.rs` as a public library module, reached
through a `use` shim in each consuming binary so the replay mechanics compile
once.
The `#[path]` on `bundle.rs` remains: that module has no other consumer, so
there is nothing to share it with.

The server remains a **distinct** fake HTTP server from the offline HYP/
Sophon mock in the same crate — different route family, different request log,
different contract — and shares no code with it. Keeping it a library module is
what lets the bridge and the contracts binary's `artifact_server` module compile
the same replay mechanics once; neither the repair-only suite nor the CLI cases
want a replayed bundle in their own test bodies.

**The split is a split of concerns, not of convenience.** `artifact_server` knows
the **routes**: it serves bytes and answers requests. `bundle.rs` knows the
**records**: it reads the matrix and the patchmaps. The server's own tests
(`tests/artifact_server.rs`) run against a synthetic mini-bundle and must not
depend on the reader — so the reader is not what they use.

---

## 3. Gates, both required

### 3.1 Gate 1 — the capture cases are `#[ignore]`d, because the suite is expensive

A capture is a `--print-plan` pre-pass plus a real run, and each run fetches
its selected manifests — a fraction of the bundle's real bytes — before it can
plan a single file. The cases are slow enough in a debug build (the run is
dominated by fetching and planning, and the cases run in parallel, so the
wall-clock is not the sum of their durations). The figure depends on the profile
and host. That is a price worth paying **before a release that changes the repair
spec** and *after something has gone wrong*, and not worth paying on every
`cargo nextest run`.

So it runs **by hand, deliberately: before any release that changes the repair
spec, and whenever that spec is suspected to have regressed**. A pre-release run
builds the verifier first, so the `gircap verify` precondition below actually
executes instead of skipping:

```
# optional: GIRPR_ARTIFACT_BUNDLE names a bundle explicitly
cargo build -p gircap
cargo nextest run -p girpr --run-ignored only -E 'binary(artifact_repair_bridge)'
```

A verified bundle and a listener set are shared per process, and a run lock
serializes the cases against them; each case still makes its own scratch tree
(§6.3) and checkpoints the shared request log (§6.2), so no `--test-threads`
limit is needed. The `success-output` override for this binary's cases in
`.config/nextest.toml` prints each case's precondition and summary lines even
though it passes, so `--no-capture` is not needed either. To reproduce one
failure, name it in the filter of the same command:

```
cargo nextest run -p girpr --run-ignored only -E 'binary(artifact_repair_bridge) and test(=<one-capture-case>)'
```

Pinning the binary as well as the name matters: a bare `test(...)` predicate
would match the same name in any test binary. The binary is an explicit
`[[test]]` target, so `binary(artifact_repair_bridge)` selects it correctly —
unlike a filter on a module nested inside `tests/contracts.rs`.

The `-E` expression narrows the set nextest has already selected; it does not
add `#[ignore]`d cases to it. A command without `--run-ignored only` (or `all`)
runs none of the six capture cases, and `cargo nextest list` needs
`--run-ignored only` (or `all`) to list them at all. The bridge binary also has
one **always-on** case (`the_sophon_listener_serves_an_empty_patch_build_and_logs_it`)
that pins the synthesized empty patch build; `--run-ignored all` would select it
alongside the captures, while `only` selects the captures alone.

Nothing else runs the captures. `cargo nextest run` still *compiles* the file,
which is what keeps it from rotting against `RunCtx`, `PathScope`, and the
`SUMMARY` contract: a broken bridge fails to build rather than failing
silently. The always-on listener case is the exception and runs in the ordinary
gate.

### 3.2 Gate 2 — a missing prerequisite is an error, not a skip

This follows directly from Gate 1. Because the suite only ever runs
intentionally, nobody types `--run-ignored only` here by accident, so the hazard
a skip would guard against does not exist — while its opposite does. "I ran the
check and it found nothing to check" must never render as a green line. A run
without a bundle **fails**, and the failure names the exact command that
produces one. An absent bundle is *missing input for a check someone asked
for*, and it says so loudly.

Resolution order:

1. `GIRPR_ARTIFACT_BUNDLE` — an explicit path wins, always;
2. otherwise the root to search: `GIRPR_ARTIFACT_ROOT` when it is set, else
   `artifacts/` beside the package manifest. The variable names the root, not a
   bundle, and it outranks the default root only — (1) still wins over it;
3. then, under that root, `gircap list --root <root>`, which reports one
   bundle record per bundle on stdout — a `BUNDLE` line in the text form and a
   `{"event":"bundle"}` object in the JSON form;
4. otherwise — and **only** when (3) is unavailable or fails, that is when
   `gircap` is not built next to `CARGO_BIN_EXE_girpr`, cannot be started, or
   exits non-zero — a **directory scan** under `<root>` for
   `<root>/<biz>/<old>__<new>/<capture-id>/MANIFEST.json`. The scan must agree
   with (3): `gircap`'s own `tests/bundle_consistency.rs` asserts that
   `gircap list` and a plain directory scan of the same root name the same
   bundles in the same order, so the fallback is a faithful stand-in for (3)
   rather than a second, looser notion of what a bundle is;
5. otherwise **fail**, naming the reason, the root it searched, and which of
   (3) or (4) ran. **No bundle under the root** is the failure the capture
   command answers: the message names `cargo run -p gircap -- capture --out
   <root>` (by default `cargo run -p gircap -- capture --out artifacts`) and
   points at an existing bundle with `set GIRPR_ARTIFACT_BUNDLE=<dir>`. **More
   than one bundle under the root** is a different failure with a different
   answer: the message lists the candidates, says the suite needs exactly one,
   and points at `set GIRPR_ARTIFACT_BUNDLE=<dir>` to name one.

The same rule applies one level down: a capture the suite names must be in the
bundle. **The capture is resolved through the matrix**, not by looking for a
patchmap named after it: `MANIFEST.json → matrix[]` is the only place that
knows which capture answers which class, and the two are not the same thing.

A capture the matrix records as *not answered*, with a reason, is a **fact**
rather than a missing prerequisite — the case stands down out loud — but a
capture the matrix does not mention at all is a missing prerequisite and fails.

**Precondition.** Before any run, the bundle's own integrity is established —
`gircap verify --artifact <dir>`, exit `0`. It makes a failing check rule the
bundle out as the cause instead of leaving it as the first suspect. The binary is
found next to `CARGO_BIN_EXE_girpr`, so there is no guessing at a path. When
`gircap` is not built the precondition is **skipped with its reason printed**;
the bridge does not re-implement `verify`. That skip is for ordinary runs only:
a **pre-release run builds `gircap` first** (`cargo build -p gircap`), so the
precondition runs. A bundle that *fails* verification is a hard failure, not a
skip — a corrupt bundle is a real problem and must not hide behind a green run.

---

## 4. The server

An ephemeral `127.0.0.1:<port>` listener per route family — hyp metadata,
`getBuild`, manifests and chunks. **A listener per route family** — the only
load-bearing requirement is that *manifests and chunks are on different ports*
(§4.1's `build_id` invariant), and extra listeners buy nothing that one port
plus a `build_id` check inside it does not. One listener set is bound per process
and shared by the cases (§6.2).

| request | served from | rewritten? |
|---|---|---|
| `GET <hyp>/getGameConfigs` | `api/getGameConfigs.json` | no |
| `GET <hyp>/getGameBranches` | `api/getGameBranches.json` | no |
| `GET <hyp>/getGameDeprecatedFileConfigs` | `api/getGameDeprecatedFileConfigs.json` | no |
| `GET <sophon>/getBuild[?tag=]` | `api/getBuild.<tag>.json`, or `api/error_shapes.json` | **yes** |
| `POST <sophon>/getPatchBuild` | synthesized empty patch build — captures carry no patch-build body | no |
| `GET <manifest-prefix>/<manifest-id>` | `manifests/<tag>/<field>.manifest.zst` | origin only |
| `GET <chunk-prefix>/<chunk-id>` | `chunks/blobs/<chunk-id>.zst` | origin only |

The empty patch build is the one deliberate synthesis in the route table: it
keeps the always-on stale sweep free of delete tags, so the artifact contracts
stay byte-stable, and the always-on bridge case pins both its shape and that the
hit is recorded like any other API call.

### 4.1 Change the scheme and authority; keep the path

`--hyp-base` / `--sophon-base` redirect the **metadata calls only**. Manifest and
chunk URLs are built by `sophon::join_url` from a `url_prefix` read out of the
**response body**, so a body served verbatim sends `girpr` to the production CDN
regardless of the flags. Rewriting the bundle on disk is not an option twice
over: the port is not known until the listener binds, and the bundle has to stay
byte-identical so `gircap verify` still passes afterwards.

So: parse `api/getBuild.<tag>.json`, replace the **scheme and authority** of every
`manifests[].chunk_download.url_prefix` and
`manifests[].manifest_download.url_prefix` with the listener's own, re-serialize,
serve that. **In memory only — the bundle is opened read-only and never written.**

**Keep the path.** Replacing the whole prefix with one origin would collapse the
manifest and chunk namespaces into a single root and stop the two namespaces
being *distinguishable*. They stay distinguishable **by port**: one listener on
the manifest prefix's port, one on the chunk prefix's port. The shapes `girpr`
builds are then

```
manifest : <origin>/client_app/sophon/manifests/<game-id>/<build_id>/manifest_<16hex>_<32hex>
chunk    : <origin>/client_app/sophon/chunks/<game-id>/<build_id>/<16hex>_<32hex>
```

Each blob listener **takes the last two path segments and ignores the rest**. The
route is then indistinguishable from production's, and the bridge still proves
`girpr` builds URLs from `url_prefix` + `id` alone.

The invariant this buys is the one worth stating out loud:

> **a blob request's `<build_id>` must name the build that declared the id.**

For manifests that is enforced strictly: the index is keyed by `(build_id, id)`,
so an id one build declared is not served under the other build's prefix. For
chunks the bundle records no per-build declaration — chunk URLs come from the
*latest* build's `chunk_download.url_prefix` — so the check is that the request
carries the latest build's id. A request under a build that did not declare it is
a `404` (`blob_wrong_build`), so a shim that got the prefixes crossed would
produce a `404` it had manufactured itself — which is precisely the failure the
separate ports exist to make impossible.

The rewrite is otherwise deliberately narrow. Everything else in the body passes
through untouched, and these fields are **load-bearing and must not change**:

- `manifest.checksum` — `sophon::fetch_manifest` MD5-verifies the *decompressed*
  manifest against it. Alter it and the run dies at metadata with exit `2`,
  looking like a product bug.
- `manifest.id` — it is the URL path segment and the `url_suffix` pairing.

`url_suffix` is irrelevant: `sophon::join_url` builds `{prefix}/{id}` and never
reads it.

### 4.2 How a manifest id resolves to a file

The live ids are `manifest_<16hex>_<32hex>`; the bundle stores archives under
*matching field* names (`manifests/<tag>/game.manifest.zst`). So there is a
translation, and the `(build_id, id) → (tag, field, archive)` map is built
**while rewriting the body** — the loop over `manifests[]` is where every id
passes through, and it already reads each entry's `matching_field`. Both builds
may declare the same id, so the key includes the build; keying by id alone would
let one build's declaration overwrite the other's. **404 anything absent from
that map**, with a distinct recorded shape for an id declared under the other
build.

Doing it with a filesystem scan over `manifests/*/*.meta.json` instead would be
slower and would answer a different question: it would find any archive in the
bundle rather than the one *this* build declared, which is the distinction the
`build_id` invariant above is about. The `.meta.json` sidecars carry the same
facts but are deliberately not wired in: `getBuild.<tag>.json` is the
authoritative body the client actually parses, and a second source of truth for
the same fact is the kind of thing that drifts.

### 4.3 `getBuild`, and what happens when it is wrong

**A tagless request serves `api/getBuild.<versions.new.tag>.json`.**

**An unserved tag returns the recorded `retcode -202` body from
`api/error_shapes.json`** (`getbuild_unknown_tag`) — **not one the shim made
up.** The second `getBuild` is `?tag=<game_version from config.ini>`, and it is
the one that populates the chunk-reuse map.

The consequence of getting it wrong is the worst failure in this document,
because it is **green**:

> A tag the shim does not serve degrades to the local-build fallback: the run
> proceeds with an **empty reuse map**, downloads every chunk, and **still exits
> `0`** — reporting `local_manifest=unavailable`, a `download_bytes` total far
> larger than the patch's own, and requesting the `must_not_fetch` chunk.

The assertions below catch it, and all are required: the byte comparison of §7.1, and
the assertion that `local_manifest` did not come back `unavailable`.

### 4.4 Not-found is replayed, not chosen

The bundle records the two route families' different failure answers in
`api/error_shapes.json`, and the server replays that record rather than choosing
one. The shapes below are the recorded ones, pinned by `tests/artifact_server.rs`;
they are fixture facts, not a live measurement or a durable claim about today's
endpoints:

| family | request | answer |
|---|---|---|
| blob (`autopatchhk.yuanshen.com`, `Server: AliyunOSS`) | bogus / short id, unknown `build_id`, **a valid id under the other build's prefix** | **`404`** + `application/xml` `<Error><Code>NoSuchKey</Code>…` |
| JSON (`sg-hyp-api`, `sg-downloader-api`) | `getBuild?tag=<unknown>` | `200` + `retcode -202` |
| | `getBuild` bad `package_id` | `200` + `retcode -201` |
| | `getGameConfigs` bad `game_ids[]` | `200` + `retcode -1001` |
| | `getGameBranches` bad `game_ids[]` | `200` + `retcode 0`, **empty node — not an error** |

Consequences for the shim:

1. **Replay status, content-type and body from `api/error_shapes.json`**, and
   synthesize only the fields that document marks volatile — `RequestId` and
   `Key`, and the body length that follows from `Key`. `HostId` is recorded
   empty and is left as recorded. `girpr` calls `.error_for_status_ref()` and
   never reads the body, so **status and content-type are the contract and the
   body is fidelity**, for a human reading the shim's log.
2. **A bundle with no `error_shapes.json` is not a real capture.** Current
   `gircap verify` requires the document, so Gate 2 rules such a bundle out
   before the bridge runs. The server's synthesis branch — an `application/xml`
   404 with a `NoSuchKey` body and an explicit "shapes are synthesized" report
   — is exercised by the synthetic mini-bundle in `tests/artifact_server.rs`,
   not by real captures. It never passes invented statuses off as replayed
   evidence.
3. **A 404 costs almost nothing.** `girpr` retries only `408 | 429 | 5xx`
   (`sophon::retryable` via `girpr_retry::should_retry_status`), so a 404 is
   asked **once, with no backoff**. A run whose chunk 404s therefore fails at
   the first request, remains a write failure (`3`), and under `--fail-fast`
   stops starting further files.

Shapes with no route are still checked for presence, status, content-type and
retcode, so the bundle's record is read rather than assumed — but they are not
asserted as replayed, because the bridge never issues such a request (a bad
`package_id` or `game_ids[]` is something only `gircap capture` sends).

### 4.5 Which manifests to serve

**Index the entries the `getBuild` body declares**, and let `manifests/<tag>/`
supply the archive bytes for those entries. Do not hardcode a language or treat
an undeclared archive as indexable — that would answer a different question from
the one the build declared (§4.2).

The `getBuild` body carries a `game` manifest plus language manifests for the
biz. `sophon::select_manifests` drops every field in the scan's res-category
ignore set or whose name is a 5- or 10-character token containing a hyphen, then
re-adds only the selected languages; the bundle's scan file selects a language,
and only the blobs the capture stored are present. So a run fetches **`game`
plus the selected language**, and it does so for each build: the latest and the
local one (the one the installed game names, for the chunk-reuse map — the
bridge's scratch tree always installs one), with the `--print-plan` pre-pass
(§6.1) repeating the fetches — while the other language fields are never
requested.

The rule generalises to whatever the bundle holds, so the run's selection and the
bundle's contents decide the set between them. **Keep the `--audio` warning:**
adding a language widens the selection, and a bundle that does not carry that
field's manifest will 404 on it — which, after §4.4, fails immediately and
visibly rather than after a long silence.

### 4.6 Cache served manifest bytes

Each run fetches its selected manifests (§4.5) — the archives for the latest
build and for the local build — and those archives are only a fraction of the
bundle's bytes. The `manifests/` **directory** is larger still, but the cache
holds the archives and nothing else: the rest of that directory is the
`.manifest.json.gz` copies and the `.meta.json` / `.paths.tsv` sidecars, which
the server never serves. Each case makes a pre-pass run and a real run, so the
suite re-reads the same served archives repeatedly for nothing. They are
immutable per bundle, so cache them.

The cache is **outside the listeners** and has two layers. A process-global
`OnceLock` — a static per binary, not per bridge and not per capture — shares
one `Arc` of each archive between every listener in that process, keyed by the
archive's own path — `<bundle>/manifests/<tag>/<field>.manifest.zst`, the
`(bundle, tag, field)` triple spelled as a path, so only the `.manifest.zst`
archives are ever in it. A second, on-disk layer reaches across processes,
which a static cannot: on a miss it publishes the archive's bytes once under
an exclusive file lock, keyed by a stable fingerprint of the archive's path
and a digest of its bytes rather than by a test or capture name, under the
ignored `<target>/tmp/` tree. Path, size and modification time would not
tell a same-size replacement inside the mtime granularity from the archive
it replaced, so the digest is taken over the bytes the process read and a
published copy is served only when its length and digest both match the
source. Later processes read that published copy instead of the bundle's.
Both layers hold bytes that are a function of the bundle alone, so nothing
about per-capture isolation is lost by sharing them: the publish is a
write-to-temp-then-rename, so a killed process cannot leave a truncated
entry, and a digest check rejects a damaged one. Publishing a new entry
reclaims entries past the newest few — an entry is removed only while its
own lock is held exclusively, which proves no other process is publishing
or checking it — so the cache stays bounded at a bundle's worth of
archives rather than growing one entry per revision ever published. The server module
is compiled into the bridge binary and into the `contracts` binary (whose
`artifact_server` module is `tests/artifact_server.rs`), so each binary has its
own static, but the published files are shared across those binaries and across
`cargo test` and `cargo nextest` processes.

### 4.7 The request log is not optional, and it is the primary source

`SUMMARY` is byte-level. For the **fetch set** — "these chunks were requested
and none of the others was" — **the server's own record of what it was asked for
is the clean source**: a `Mutex<Vec<Hit>>` on the server, each hit carrying the
route kind, the id and the `<build_id>` path segment, appended before each
response is written. A byte count cannot see a chunk that was fetched when it
should have been reused *locally*, and that is exactly the failure the fetch-set
assertion exists to catch.

A forbidden-set — answering such a request with an error instead of bytes —
would answer with a 404 the shim manufactured and blur the two failure modes, so
the log alone is the mechanism.

`--log-file` is the **documented last resort**, not the first choice: a human
can parse `chunk downloaded chunk=<id>` and `no local reuse candidate -> download
chunk=<id>` out of the trace lines. The bridge itself does **not** parse the
file — it reads the server's `Hit` log through `chunk_ids_since` — so the log
file is a fallback for an operator, not an input to this harness. Those records
are `trace` level, and the log file's own level defaults to `debug` in a debug
build and `info` in a release build, so collecting them needs
`--log-file-level trace` (`--log-level trace` would only make them visible on
the console).

**What the two records mean.** `chunk downloaded chunk=<id>` is emitted as soon as the
origin has answered with the chunk — it says **the origin was asked for this chunk
and served it**, not that its body decoded. A body that turned out to be corrupt
was still fetched, and the record has to say so: the assertion it serves is
"this id was not requested", and a request that is invisible to the log is a
request the log cannot rule out. The compressed byte count is on the
`chunk decoded compressed_bytes=… decompressed_bytes=…` line, which is emitted
when the stream ends. `no local reuse candidate -> download chunk=<id>` is the
*decision*, before the fetch.

**Match on the download record, never on the bare id.** A reused chunk is logged
too (`reuse slice md5 ok -> copy chunk=<id>`), so a substring search for an id
finds it in the "reused it" line and false-positives. The pre-pass gets its **own**
log file, because `logging::open_log_file` opens with `append` and one shared file
could not say which run downloaded what.

---

## 5. The driver

**A run per capture.** That is what makes a byte total attributable: a single
run over all of them sums to the same number but cannot be compared per capture.

Per capture, against a **fresh scratch copy of that capture's file** (§6.3) and
the **shared listener set** (§6.2 for why):

| flag | why | which runs |
|---|---|---|
| `--game-path <scratch>/game` | never the bundle; the bundle must stay byte-identical | all |
| `--biz hk4e_global` | matches `MANIFEST.json → biz` | all |
| `--hyp-base`, `--sophon-base` | the listener's own origins | all |
| `--include "<the `path` field of `patchmaps/<id>.json>`" | exactly one path | all |
| `--purge-only` | the files-cleanup, without the unit window | the real run of the purge-only capture (today `removed`); never the `--print-plan` pre-pass — the two are mutually exclusive run modes, and `--print-plan` plans the purge candidates on its own |
| `--jobs 1` | one planned file; determinism over throughput | all |
| `--fail-fast` | a shim fault should stop the run, not spend the budget discovering the same 404 on every remaining file | all |
| `--output json` | NDJSON, so the driver reads the `plan` and `summary` records by name rather than scraping `key=value` | all |
| `--log-file <scratch>/girpr.log` | keeps the trace log out of the build directory; the pre-pass gets its own file (§4.7) | all |
| `--repair-mode inplace` | the mode is **asked for**, so the run's path is the one the claim is about rather than the one the mode resolver happens to pick | the real run, all but `removed` |

**Every capture gets `--include`, `removed` included.** `--purge-only --include
<that path>` is precisely the request that deletes a path the new manifest
dropped, and `scoped=1` is only reachable with a scope flag. The driver keys
`--purge-only` off the capture's `totals: null` rather than its id; today
`removed` is the only such capture. No run sets `--max-files`: the scope
selects exactly one path, so such a ceiling would be vacuous — and for the
deletion capture the repair plan is empty by construction.

**`--audio` is omitted, deliberately.** An explicit audio selection under an
active path scope is refused when the scan file falls outside that scope, and
`GenshinImpact_Data/Persistent/audio_lang_14` does. Omitting the flag lets the
run autodetect from the scan file and resolve to `en-us` — the state the bundle
was captured in.

**No cleanup flag** for the repair runs: a scoped cleanup sees only the one
selected path, which the manifest contains, so it has nothing to delete. The one
capture that *wants* a cleanup is `removed`, and it is the row that says so.

**The staged tier is the default, and that is what the claim needs.** The staged
tier holds the moving bytes in RAM, so every source survives and the chunks the
repair asks for are exactly the chunks the patch says have no local source. The
ordered tier is `girpr`'s business — it is a choice of how to get there — and it
is tested on a crafted fixture.

---

## 6. Isolation, and the free pre-pass

### 6.1 `--print-plan` pre-pass

`--print-plan` returns before `create_dir_all` and emits a `plan` record at zero
disk cost:

```
PLAN files=1 est_download_bytes=… est_write_bytes=… est_extra_bytes=… purge_files=0 purge_bytes=0 max_chunk_bytes=… scoped=1
```

Run it for each capture first. It separates the failure modes that otherwise
arrive tangled in one red run:

- `files=1` → **the scope selected the right thing**;
- the real run's `SUMMARY download_bytes` equal to the patchmap's total → **the
  repair did the right thing**.

When the first fails, the glob is wrong. When the second fails, reuse is wrong.
`--plan-out` gives the per-file JSON for the same run.

**`removed` is the exception, and the rule above does not apply to it.** A
`removed` patchmap carries `totals: null`, because there is nothing to patch, and
its pre-pass prints

```
PLAN files=0 est_download_bytes=0 est_write_bytes=… est_extra_bytes=… purge_files=1 purge_bytes=… scoped=1
```

So for that capture the **pre-pass asserts `files=0`** (the path is correctly
absent from the repair plan; `scoped=1` still holds). The purge byte figures are
asserted on the real run: `deleted_extra_bytes` equals the patchmap's
`old.size`, and the download total is zero — the cleanup found the path, priced
it, and fetched nothing. Asserting `files=1` in the pre-pass here would fail
forever for a reason that has nothing to do with the bridge.

### 6.2 Isolation is per capture, against a shared bridge

**A verified bundle and a listener set are bound per process**, on a runtime
that outlives the test runtimes; every case in that process uses them. A shared
scratch tree or an uncheckpointed request log would still let one run patch
another's file or see another's requests — an intermittent failure that looks
like a product bug — so the cases take a run lock for the whole test, and each
checkpoints the shared log. Under `cargo nextest` each case gets its own process,
the lock is uncontended, and the fixture is per case.

So, **per capture:**

- **its own scratch tree** and **its own log files**, including a separate one
  for the pre-pass;
- **its own checkpoint into the shared request log** — the case records where
  its requests begin and reads the log from there (§4.7), so the fetch-set
  assertion sees only this run's ids. The `build_id` invariant itself is the
  server's own contract, tested against the mini-bundle in
  `tests/artifact_server.rs` (§1.2), not re-asserted by the bridge.

**The served-bytes cache stays shared** (§4.6): its process-global layer is per
binary and its published on-disk layer is shared across processes. It holds
nothing capture-specific, so neither layer adds capture state.

### 6.3 The bundle is the fixture; a copy is the working tree

The bundle's `game/` is the **input**. The working tree is a scratch copy of it.
Each run touches exactly one path and leaves the rest alone, and the reuse map
stays anchored to the old version because a scoped run does not bump
`config.ini`. The bundle itself is never a working tree — pointing `--game-path`
at it in place is what turns a cleanup flag into a way to destroy the evidence.

**The copy is of the one file the capture is about**, not of the whole fixture:

```
<scratch>/game/config.ini                        # the bundle's, verbatim
<scratch>/game/<audio_pkg_scan_dir>              # the bundle's, verbatim
<scratch>/game/<the capture's path>              # the OLD bytes, when they exist
```

The last copy is conditional: an `added` capture has no old file, so the driver
copies nothing at that path and the repair creates it.

The other captures' files are not what this capture is about. "Every path
outside the scope is untouched" is `girpr`'s own claim, and it is tested where
it belongs: on a crafted multi-file manifest, in `girpr`'s
`tests/repair_machinery.rs`, where a few small files cost only those small files
rather than the whole fixture.

---

## 7. The assertions

**The assertions per capture**, plus the run's preconditions — with an extra one
for the capture that is a deletion rather than a patch. None is optional; the
fetch-set assertion is the one that earns the whole exercise.

| # | assertion | source |
|---|---|---|
| 1 | the patched file's bytes are `expectations.result_md5`, and its length is `new.size` | `patchmaps/<id>.json` |
| 2 | **the chunks asked for are the chunks the patch says must be fetched, and none of the ones it says can be reused was asked for** | the patchmap's `plan[]` + the server's request log |
| 3 | `SUMMARY download_bytes` equals the patchmap's total | `patchmaps/<id>.json` |
| 3b | for the capture that is **deleted**: the path is gone, `deleted_extra_bytes` equals the patchmap's `old.size`, and `download_bytes` is `0` | the run + `patchmaps/<id>.json` |
| — | *precondition:* exit `0`, `local_manifest == "ok"`, `scoped == 1`, `config_bumped == 0` | the run |

Row 2 uses the patchmap's per-chunk `plan[]` verdicts (`FETCH` / `REUSE`) against
the server's request log; the patchmap's `must_not_fetch` field is carried in the
record but is not itself the assertion's source. The `local_manifest == "ok"`
precondition is the check that the local build was served; the driver does not
separately inspect recorded `getBuild` hits for the old tag.

**3b is a cross-tool fact and not `girpr`'s own business.** The bytes the run
deleted are the old file's bytes, and the patchmap states the old file's size;
a run that removed the path and reported a different number would have passed a
weaker check. The patchmap has no `totals` for that capture — there is no
target to patch — so the bundle states the byte total as zero, and that is
where the zero is checked.

### 7.1 The byte total is exact, not approximate

`girpr`'s `download_bytes` counts the actual bytes of files that were promoted,
giving back the bytes of any attempt that failed and was retried. The patchmap's
total is `Σ compressed_size` over the chunks with no `(uncompressed_md5,
uncompressed_size)` match on the old side. A6 asserts `len(blob) ==
compressed_size`, and the runtime ledger folds the real measurement back into the
manifest's reservation, so the two figures are equal by construction — not
approximately equal, and not equal only when nothing retries.

The same reasoning carries the in-place path: a chunk the old file cannot supply
is fetched by either mode, and a chunk it can supply is copied by either mode —
the in-place path copies it from inside the file instead of from a temp file. So
the equality holds for the in-place mode too, and it is worth pinning rather
than relaxing: it is what proves the writer fetches the same set the patchmap
says a consumer must fetch, and not one chunk more.

### 7.2 The fetch set, and why it is the load-bearing one

The patchmap's `plan[]` says, per chunk, whether the bytes are already in the
old file (`REUSE`) or have to come off the network (`FETCH`). The repair asked
for **exactly** the `FETCH` ones, and for **none** of the `REUSE` ones.

The negative half is the one that catches a broken reuse path: with an empty
reuse map every chunk is fetched, `local_manifest` says `unavailable`, and the
byte total is the whole file instead of the patch. The positive half says the
repair did not fetch *more* than the patch says — a chunk it could have copied
and fetched anyway would cost the consumer bandwidth and would not show up in
the byte total as an error.

### 7.3 What is not here

The repair's own decisions are not here, and that is deliberate: the tier, the
write direction, the trim, the growth, the mode, the resume and what a
malformed manifest does are `girpr`'s, and they are asserted against crafted
fixtures in `girpr`'s `tests/repair_machinery.rs`. A bundle of real game bytes
can state them, but it states them at the price of a download, and it states
them as a *fact about a bundle* rather than as a fact about the repair.

---

## 8. Failure modes this design must not have

- **Degraded-but-green.** A run that reused nothing because the local manifest did
  not load reports the same exit code and a plausible byte count (§4.3). The
  byte comparison against the patchmap and the `local_manifest == "ok"`
  precondition catch it. The driver does not inspect the recorded `getBuild`
  hits separately, so the precondition is the check that the local build was
  served (§7).
- **A glob that matches more than intended.** `*` crosses `/`, and the fixture
  contains paths with spaces in them. `--fail-fast` bounds the damage, and the
  pre-pass's `files=1` says so before anything is written.
- **A shim that quietly serves less than the bundle.** Every served byte must come
  from a file the bundle vouches for; anything else is a different test. The same
  goes for a shim that *invents* a failure shape it has no evidence for.
- **Parallel runs sharing a tree.** §6.2.
- **A fixture mutated in place.** The bundle must still pass `verify` afterwards.
  That is the precondition of §3.2 and the point of §6.3.
- **A bridge that reports success when it checked nothing.** Gate 2 exists for
  this: the suite runs only when a human asks for it, so a missing bundle — or a
  missing capture — is missing input, and it fails with the command that produces
  it.

---

## 9. Module tree

```
tests/
  artifact_repair_bridge.rs            the driver + Gate 2 + the ignored cases
                                       and one always-on listener case
  artifact_repair_bridge/
    bundle.rs                   the matrix and the patchmaps — the records
  contracts.rs                  the process-contract binary
    artifact_server.rs          the server's own tests, against a mini-bundle
  repair_machinery.rs           the repair's own decisions, on crafted fixtures
  common/
    mod.rs                      binary runner shared by the integrations
    run_lock.rs                 run-lock cleanup re-exported through common/mod.rs
app/test-fixtures/src/
  artifact_server.rs            Bundle, Bridge, routes, request log, error shapes
```

Everything here is **test-only** or lives in the test-fixtures library crate;
nothing under `src/` changes. `app/fetch/src/sophon/stream.rs` carries a note
that names `chunk downloaded chunk=<id>` as the operator's `--log-file` fallback
and states that the bridge does **not** parse that trace line — it reads the
server's `Hit` log through `chunk_ids_since` instead (§4.7). The log file is a
documented last resort for a human, not an input to this harness.

---

## 10. Non-goals

- **Capturing.** `gircap capture` does that, with the network, deliberately.
- **Re-verifying the bundle.** `gircap verify` and `gircap materialize` own that
  half; the bridge consumes their verdict (§3.2), it does not recompute it.
- **A second mock server.** The offline HYP/Sophon mock in `app/test-fixtures`
  and the synthetic cases in `tests/repair_offline.rs` and the `contracts`
  binary's `artifact_server` module already cover that path with a small
  fixture. `tests/common/mod.rs` is the shared binary runner, not the mock. The
  bridge is the opposite: real bytes, from disk, at production scale.
- **Automating the bundle preparation.** A bundle is captured when someone wants
  one, by hand.
- **Sharing code with `gircap`.** A server that replays a bundle's bytes shares no
  knowledge of how the bundle was made. Sharing a crate that held either tool's
  program logic would make two tools that must stay independent depend on each
  other to prove one of them works. Logic-free leaves such as
  `girpr-report-core` (ordered-JSON and line-writing mechanics, parameterised by
  each caller's own field order, event placement, value types, escaping and
  boolean spelling), `girpr-time` (the named UTC timestamp formats — the compact
  sortable stamp, the RFC 3339 spellings and chrono's default, each with its own
  pinned spelling and its instant injected by the caller), `girpr-digest`
  (hex spelling and fixed-width digest mechanics), `girpr-fs-names` (Windows
  path-name and canonical-path mechanics — device names, trailing dot/space,
  ASCII case fold, forward slash and verbatim-free canonicalization —
  parameterised by each caller's rule), `girpr-path-shape` (the lexical
   relative-path shape validator — component checks and their order only, with
   each caller's normalization and device rule and its own reason-to-wording
   and stable-identifier mapping), and `girpr-value-ranges` (pure inclusive-range
   facts — below-min/above-max/in-range and the offending value only, with each
   caller's own bounds, error wording and exit class kept locally), and
   `girpr-retry` (the retry schedule
  factory and sleep driver, parameterised by each caller's delay, jitter and
  cap), and `girpr-exit` (the exit-table generation mechanism, parameterised by
  each caller's own codes and meanings), and `girpr-cli` (the clap-error to
  usage-code mapping, parameterised by each caller's own usage code),
  and `girpr-audio-language` (the token spelling and canonical code/display-name
  table, parameterised by each caller's case folding and kept beside each tool's
  own alias map and validation), and `girpr-proto` (the Sophon protobuf wire
  types — tags, the misspelled `chuncks` and opaque tag 6 — with each caller's
  own decode boundary, dump format and validation kept locally), and
  `girpr-chunk-identity` (the digest/length identity key and borrowed view, the
  case-insensitive parse and the lowercase-normalisation rule, with each
  caller's own selection, collision policy, first-match order and published
  bytes kept locally), and
  `girpr-chunk-cost` (the saturating Σ compressed_size download-projection
  fold over caller-supplied `(compressed_size, downloads)` entries, with each
  caller's own selection, reuse decision, ranking and published bytes kept
  locally), and
  `girpr-model` (the region identity, ids, channel tuples and API bases, with
  each caller's own resolve policy, override seam and URL builders kept
  locally), are not that kind of sharing: they carry no
  program behavior, and the bridge
  does not depend on `gircap`. `girpr-loopback-mock` (a wiremock-backed
  loopback HTTP server for canned replies, used only as a dev-dependency by
  the repair, fetch and capture test suites, with each caller keeping its own
  scripting contract) is likewise a shared mechanics leaf, never a shared fake
  server with a single policy.
