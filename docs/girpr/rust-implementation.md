# Rust implementation for `girpr`

This document describes how the shipped `girpr` binary maps the repair chunk
spec to Rust modules and code. It implements
[`docs/girpr/repair-chunk-spec.md`](repair-chunk-spec.md); the launcher evidence behind the spec is
[`docs/girpr/repair-findings-and-verdict.md`](repair-findings-and-verdict.md), which owns the reference-project
verdict claims for this series.

This document is third in the repair-spec series — findings, then the chunk
spec, then this Rust implementation — describing the whole-install repair
patcher as one argument.
[`docs/girpr/scope-limitations.md`](scope-limitations.md) is a separate
tier and does not amend that series.

## 1. Crate layout

The binary is a thin shim; everything else is in the library. `src/repair/` is
one command split into phases — the coordinator (`mod.rs`) owns phase order and
the exit-code contract, the submodules own the work.

The crate and module map — every workspace crate, what it owns and its defining
symbols — is the entry-point table in
[development](development.md) ("Entry points"); workspace
membership itself is `Cargo.toml`'s `members` list. This document does not
restate that map: the sections below name the owning crate or module for each
decision they specify (for example §7.1), and the table is where a new or moved
crate is registered.

The Sophon types in `crates/proto/src/generated.rs` are committed
prost-build output for `proto/Sophon.proto` in the same crate, guarded by a
drift test in `crates/proto/tests/generated_surface.rs`; there is no build
script and no system protobuf is needed. No SQLite, no GUI.

## 2. CLI

Flag spellings, defaults and value rules are owned by `--help` (`src/cli.rs`,
pinned by `help_output_matches_the_expected_render` in `tests/cli_contract.rs`);
the operator manual
([`README.md`](../../README.md)) indexes the flags by purpose, and
[machine contracts](machine-contracts.md) owns the exit-code and
`SUMMARY` semantics. This document does not restate them. The path scope, the
byte ceilings, `--fail-fast`, `--purge-only`, `--print-plan`/`--plan-out` and
the endpoint overrides are
[`docs/girpr/scope-limitations.md`](scope-limitations.md)'s tier.

Inside one file the ordered/overlapping tiers and the temp path
write sequentially; the disjoint staged tier overlaps up to `--chunk-window`
chunk fetches. The algorithm is [`docs/girpr/repair-chunk-spec.md`](repair-chunk-spec.md#step-6--repair-files-bounded-parallelism-resume-safe-idempotent) §Step 6;
`--help` owns the flag and its default.

[machine contracts](machine-contracts.md) owns the numeric exit-code
assignment and the record stream; this document needs only the control-flow
split, drawn in [`repair-flow.md`](repair-flow.md#2-l0--exit-code-decision-map) §2 ("L0 — Exit-code
decision map"): fatal errors carry their class via `config::RunFailure` at the
raise site (`Err` → `FATAL` only, no `SUMMARY`); per-file verify failures are
counted instead (`Ok(summary, 3)` with `SUMMARY`, post-phase skipped so
`config.ini` is not bumped while damaged).

## 3. Key flows → code mapping

| Spec step | Code | Provenance |
|---|---|---|
| Local version | `util::read_game_version` (1) | Starward |
| Server metadata (`game_config`/`game_branch`/`chunk_build` latest + optional local) | `repair::phases::metadata::fetch` + `hyp::HypClient` (2) | Starward |
| Effective audio + scan-file write | `girpr_audio::{resolve_effective_audio,write_scan_file}` (1), aliased as `audio` in `src/repair/mod.rs` | Starward |
| Begin `REPORT` | `report::report_record` + `report::emit` (2.5) | Starward |
| Manifest fetch/verify/parse | `repair::phases::manifest::fetch_latest` → `sophon::fetch_manifest` → zstd decode (streamed into a buffer the API's `uncompressed_size` sizes) → md5 check → `prost::Message::decode` (3) | Starward (its fetch caches *decompressed* manifests; girpr fetches uncached, S1 — findings §1) |
| Work list + reuse map | `girpr_repair_plan::build_plan` (4) + `repair::phases::manifest::local_reuse_map` → `sophon::build_local_chunk_map` keyed by path, chunk md5+size (3) | Starward for the work list; the same-file reuse map is girpr simplification **S2**, not new-Starward parity (findings §2/§4) |
| Exact plan figures (`--scan`) | `repair::scan::scan_plan` — reads each planned file, parallel over `jobs`, giving the download estimate and the damaged-chunk count (4) | — |
| Deprecated-file list (fetched in the plan phase, per-launcher `channel`/`sub_channel`) | `hyp::HypClient::deprecated_files` → `hyp_url(api, with_channel)` (2.6) | Starward |
| Files-cleanup before | `repair::purge::plan_purge` → `apply_purge` when `--purge-before` (5) → `deleted_extra_bytes` | Collapse-handling (`GetUnusedFileInfoList` parity) |
| Single-writer lock | `girpr_lock::Lock::acquire` — an OS advisory lock on `{game_dir}/girpr.lock` at the root of the canonical game dir, so every process computes the same path; a live lock refuses the run before any unit write (5, taken in the execute phase) | — |
| One heterogeneous unit executor | `repair::jobs::run_units` — persistent-asset units (`persistent_exec::download_one`) and base-file units (`file::repair_one_file`) in one bounded `--jobs` window with one ticker; a base unit does one scan (whole-file MD5 + per-chunk verdicts) → stage the bytes that must move → write only the wrong chunks: staged copy, else `GET chunk_prefix/id` → zstd decode **streamed straight into the file**, digested on the way past → trim → final md5 (6) | Girpr's own deviation: new-Starward repair is `.tmp`-then-move with no same-file salvage (findings §2); the in-place write is what Collapse's plain-HTTP repair path does too |
| Check-only | `repair::jobs::run_units` with `Purpose::Check`: base `GameFile` checks via `check::check_one` plus one work item per persistent asset/mirror/refreshed marker via the `check` leaves, warnings folded in plan order (6.5) | Starward |
| Post deletes/config | `repair::phases::post::run` — deprecated delete + audio cache→res + `util::write_config_ini` (7) | Collapse-handling (section-preserving `config.ini` bump; `game_biz` force is a Starward carryover — upstream forces it in its runner context, findings §3) |
| Files-cleanup after | `repair::purge::plan_purge` → `apply_purge` when `--purge-after` (7) → `deleted_extra_bytes` | Collapse-handling (`GetUnusedFileInfoList` parity; the keep rules are owned by `classify_purge_path_visible` in `src/repair/purge.rs`, pointed at from [machine contracts](machine-contracts.md#purge)) |
| Summary | `report::summary_record` + `report::emit`, emitted by `main` (8) | — |

Provenance column values are labels naming the reference project whose evidence
[`docs/girpr/repair-findings-and-verdict.md`](repair-findings-and-verdict.md) carries; they are not citations
themselves. The cited reference-project claims live in that document, and the
citation form for them is owned by [`docs/README.md`](../README.md) ("Citing
code").

When `--staging-dir` is configured the source precedence gains one gated
tier — staged blob between local reuse and network, consulted only where a
download would be — and `--update` removes trusted files at plan time; the
per-file chunk algorithm itself is unchanged. Both are caller-level choices
around the spec's writers, owned by [machine contracts](machine-contracts.md)
("Staging store", "Update operation") and drawn in
[`repair-flow.md`](repair-flow.md).

Concurrency: the bounded unit window, the in-file tiers, the streamed decode and
the retry backoff are specified in [`docs/girpr/repair-chunk-spec.md`](repair-chunk-spec.md#step-6--repair-files-bounded-parallelism-resume-safe-idempotent) §Step 6
(with Steps 3–4 for the manifest and plan-time gates) and drawn in
[`repair-flow.md`](repair-flow.md#15-l3--per-file-repair-complete-decision-flow) §15–§18. The one sizing fact kept here is
the single `reqwest::Client` per-host idle cap, sized for
`jobs × chunk_window` (`chunk_host_idle_cap`, `DEFAULT_MAX_IDLE_PER_HOST` in
`app/fetch/src/hyp.rs` and `src/repair/file/mod.rs`).

## 4. Testing

How to run the layers, their offline-by-construction shape (the loopback
`MockServer`, the endpoint-override seams, no live-game dependency), what the
tests actually drive and how to add a case: the Testing section of
[development](development.md). The test-root and module map — unit tests
beside the code, the `repair_offline` integration cases in the `tests/repair.rs`
root, the binary-level `cli_contract` cases in `tests/contracts.rs`, and the
`#[ignore]`d bundle bridge suite in `tests/artifact_repair_bridge.rs`
(development's bridge bullet and [`docs/girpr/artifact-bridge.md`](artifact-bridge.md) own
its gates and assertions) — is the "Entry points" table's `tests/*` rows
there.
- **The streaming invariant** (`app/fetch/src/sophon/stream.rs`): an always-on unit test
  (`the_streamed_decode_writes_in_pieces_not_one_buffer`) asserts that a decoded
  chunk reaches the sink in more than one write, every byte arrives, and no single
  write holds the whole body. It fails if streaming is replaced by a buffered
  decode.

## 5. Logging & correlation

`tracing` to stderr plus a file log, the two levels, the environment seams
and the unopenable-file degradation are owned by the manual's Logging section
([`README.md`](../../README.md)), which points at the shared policy in
`crates/log/` and this binary's layers in `src/logging.rs`. What each target
emits — this document's correlation guide — is below.
- `hyp` (debug): every HYP/Sophon JSON call with full request URL, retcode,
  node/attempt; (trace) full JSON response bodies (small metadata only, never chunk binaries).
- `sophon` (debug): manifest GET, compressed/decompressed byte counts, expected vs actual
  decompressed MD5, parsed file/chunk counts; (trace) per-chunk download byte counts.
- `repair`: every file task runs inside a `file{seq,total,task,path}` span (`task` = tokio
  async-task id, stable across worker-thread hops; first event notes the picking worker thread),
  so `grep 'path=<file>'` groups its whole lifecycle: `check start` (expect size/md5/chunks) →
  `check: missing|size mismatch|md5 mismatch (actual)|md5 match -> skip` → the scan's verdicts
  (`scanned`) → per-chunk trace (`chunk already complete|no local reuse candidate|reuse slice md5
  ok|slice mismatch -> download|chunk decoded`) → `repaired` (chunks total/reused/downloaded/kept,
  bytes, final md5). The temp mode adds `after: tmp ready for promote` before the rename.
  Check-only failures log `expect_*` vs `actual_*` at warn level.

## 6. Write modes, RAM, and deliberate limits

**The write modes** (`inplace`/`auto`, `temp`, `discard`), their resume artefacts and their
per-mode disk model are specified in [`docs/girpr/repair-chunk-spec.md`](repair-chunk-spec.md#step-6--repair-files-bounded-parallelism-resume-safe-idempotent) §Step 6 and §3,
which own that algorithm; this document consumes them and adds no flag values (`--help`
owns the spellings and defaults). Every mode gates
the file on the same whole-file MD5, and `config.ini` advances only when every planned
file verified.

**The RAM a repair holds.** A downloaded chunk is **streamed**: the compressed body is
decoded as it arrives and the decoded bytes are written into the target as they are
produced, so the peak per active chunk is one read window plus the decoder's buffer,
not the chunk — a scale-free invariant in `app/fetch/src/sophon/stream.rs` fails if a buffered
decode ever writes the whole body in one piece. The
only RAM that scales with the file is the in-place tier's staging: the per-job
budget (`--max-job-mem-budget-bytes`, defaulting to
`--max-global-mem-budget-bytes`) decides whether a file stages it, and the
global `--max-global-mem-budget-bytes` pool admits the hold
(a job that cannot charge waits, and the wait never demotes it). The staged
payload is released chunk-by-chunk as writes land (banded charges likewise,
to planner-emitted floors), and the permit is dropped before verify. A manifest is
streamed too, into a buffer the API's
`uncompressed_size` sizes; its *decoded* bytes have to be resident for `prost` to parse
them, which is the one term the decode cannot remove.

Dispatcher/persistent updates are the separate `--with-persistent` tier described in
[`docs/girpr/repair-findings-and-verdict.md`](repair-findings-and-verdict.md#6-persistent-directory-update) §6 and implemented in §7 below; that tier is
shipped. The following are deliberately not shipped, each with its reason:

### Deliberately not shipped

- **hdiff fast-update, the 7z legacy path, and a speed limiter.** The binary
  is chunk-repair only: a server whose `default_download_mode` is not
  `DOWNLOAD_MODE_CHUNK` is refused before `getBuild` (the server-mode gate in
  [machine contracts](machine-contracts.md)), and the CLI surface carries no
  rate-limiting flag. `--predownload` exists but only as a stage-target
  selector — with `--stage-only` it stages the `pre_download` package's
  *chunk* build; no patch build is fetched for it, the launcher's
  `predownload=` key is never written or cleared, and outside `--stage-only`
  the spelling is refused rather than read.
- **SDK/WPF/plugin zip entries in the purge expected set.** The expected set is the latest
  Sophon manifest paths plus the dispatcher persistent paths (live under
  `--with-persistent`, mirrored rows on a plain purge run); it takes no plugin/SDK/WPF
  zip entries, because the game launches without them. The keep rules themselves are
  owned by `classify_purge_path_visible` in `src/repair/purge.rs`.
- **A manifest cache inside `game_dir`, and a retained `chunk/` reuse directory.** No
  manifest cache is written into the install, and `chunk/` is a purge candidate like any
  orphan temp, not retained reuse storage. Reuse comes from the installed files
  themselves, through the same-file reuse map.
- **The interval-graph optimum for the chunk order.** The RAM tier removes the ordering
  constraint entirely wherever the payload fits, and the ordered-direction rule already
  captures a uniform shift — the dominant real shape — for the rest. It is a pure
  function (`repair::reuse::salvage_order_refs`, with test-only `salvage_order`) to swap,
  and the writer does not know which tier produced the order.
- **A speculative single-pass capture** — capturing every candidate source range during
  the scan, instead of a second pass over the bad ones only. It saves a read pass when
  the plan-time estimate fits the budget; it costs RAM for sources that turn out not to
  be needed. The exact two-pass scheme is simpler to reason about, and the read is
  mostly served by the page cache.
- **Cross-file salvage** — a chunk from any local file, not just the same path. It is
  mutually exclusive with an in-place repair absent a file-level order: repairing a
  donor destroys a donee's source. The reuse map (`sophon::build_local_chunk_map`) is
  same-file-only, so the conflict is latent — but it must be settled before anyone adds
  it.
- **Reclaim-on-demand** — deleting files mid-run to make room. The in-place repair
  removes most of the pressure; it collides with `--max-delete-bytes`' "before anything
  is deleted" promise and deserves its own flag and its own document.
- **An incremental protobuf parse of the manifest.** The manifest's *decoded* bytes (the
  measured game manifest for a release build) must be resident for `prost` to parse
  them — the remaining term is protobuf, not zstd. The wire form is a sequence of
  `0x0A <varint len> <bytes>`, so each entry could be parsed on its own as the bytes
  arrive, but that needs the *read* side of the decoder (an async→sync bridge) and a
  small wire reader that must agree with `prost` on field order, unknown fields and
  framing. A separate piece of work with its own risk profile.
- **Hard-link dedup of byte-identical manifest paths.** Permanent space rather than
  transient, NTFS-only (exFAT, where GI installs often live, has no hard links), and it
  interacts with the in-place write: rewriting one link rewrites both.
- **A compressed chunk cache retained inside the install.** Strictly more disk, retained on
  purpose — the opposite of what this tool is for. The one exception is the
  opt-in `--staging-dir` store *outside* the install, user-placed and
  user-evicted; its contract is [Staging store](machine-contracts.md#staging-store).

---

## 7. Persistent-directory update (`--with-persistent`)

The flag adds one opt-in phase group to the repair pipeline described in §§1–6.
Without it `girpr` makes no dispatcher or persistent request and publishes no
markers; `PLAN`, `SUMMARY` and the exit codes are unchanged. All supported `--biz`
values are handled. Hotfix bytes are served as full files over HTTP, not as
Sophon chunks, so the chunk writer is not reused for them. The verification-state
names and the root `pkg_version` are kept by the purge on every run, flag or no
flag; this is the tier's only run-wide effect.

The two delivery paths are described in [`docs/girpr/repair-findings-and-verdict.md`](repair-findings-and-verdict.md#6-persistent-directory-update)
§6, the scope and ceiling rules in [`docs/girpr/scope-limitations.md`](scope-limitations.md#9-persistent-tier) §9,
and the exit/`SUMMARY` contract in
[machine contracts](machine-contracts.md) (`--help` owns the flag
spelling).

### 7.1 Crates

| crate / module | owns |
|---|---|
| `app/dispatch/` (`girpr_dispatch`) | unwrap Collapse release metadata into key/seed, dispatcher URL building, RSA PKCS#1 v1.5 decrypt, protobuf decode, typed `DispatchInfo` |
| `app/persistent-plan/` (`girpr_persistent_plan`) | value types and pure decisions: row normalisation, suffix→folder placement, force-persistent rule, CDN URL selection, digest preference, marker rendering, scope suppression |
| `app/fetch/src/persistent.rs` | fetch + MD5-verify + NDJSON-parse the persistent manifests; full-file HTTP download (primary → alternate on 404), temp sibling, digest gate, atomic publish |
| `app/repair-plan/` | persistent bytes in the download estimate and plan summary; dispatcher paths in `PurgeKeys` |
| `app/dispatch/src/url.rs` | the per-biz dispatcher host and channel prefix values |
| `app/report/` | conditional `SummaryFlags` fields and `PLAN` totals for persistent work |
| `src/cli.rs`, `src/config.rs` | `--with-persistent` → `RunCtx.with_persistent` |
| `src/repair/persistent.rs` | plan-half decisions, marker rendering and scope guards |
| `src/repair/persistent_exec.rs` | prerequisites, stranded-AV relocation and the execute-half repair |
| `src/repair/mod.rs`, `src/repair/phases/{metadata,post,check}.rs`, `src/repair/purge.rs` | phase wiring, marker publication, check-only and keep rules |
| `app/test-fixtures/`, `tests/repair_persistent.rs` | mock routes and integration cases; inputs live under `tests/fixtures/persistent_inputs/` |

`app/repair-plan` already depends on `girpr-fetch`; persistent value types are a
separate leaf so neither crate has to depend on the other for them.
`girpr_dispatch` depends on `girpr-model` for the `--biz` values and on
`girpr-digest` for hex/digest spelling, but not on `girpr-fetch`: its metadata
calls are plain GETs and its dispatcher response is an encrypted binary body.

### 7.2 Data model and pure rules

`DispatchInfo` carries the game version, channel name, server and codename, the
revision numbers (`res`, `data`, `silence`, `audio`) and their hashes, the
CDN prefixes and a `ManifestDescriptor` per mirrored manifest. A
descriptor holds the manifest's `kind`, URL, expected MD5 and size from the
dispatcher's own NDJSON descriptor, and the mirror destination rel. A
`PersistentRow` is one NDJSON line: `remoteName`, `md5`, optional XXH64 `hash`
and `file_size`; `isPatch`, `category` and `localName` are parsed but ignored.
A `PersistentAsset` carries the cleaned rel, base-tree placement, digest, and
primary/alternate URLs. `PersistentPlan` holds the deduped assets, the raw
manifest bytes with their mirror destinations, the marker paths and the
expected rels that join the purge keep set. Dedup is by case-folded rel with
the first row in manifest order winning (case-only variants included), and
the base-map comparison likewise takes the first base entry in manifest
order for a folded rel, so colliding spellings decide identically on every
run.

**Placement.** Map `remoteName` to a folder by suffix:

| `remoteName` suffix | folder |
|---|---|
| `*.pck` | `AudioAssets/` |
| contains `blocks` and ends in `.blk`, or ends in `svc_catalog` | `AssetBundles/` |
| `*.usm`, `*.cuepoint` | `VideoAssets/` |
| anything else | `""` (base-tree root) |

The rel is `<exe>_Data/<base>/<folder>/<remoteName>`, where `<base>` is
`StreamingAssets` by default and `Persistent` for a hotfix. The force-persistent
rule compares the row's rel and MD5 against the *unfiltered* base Sophon map: a
different MD5 makes the row a hotfix (forced into `Persistent/`); an equal MD5
means the base plan already covers the bytes, so the row is dropped; an absent
rel is kept with its suffix-derived placement. Server-sent `isPatch` never
decides placement.

**URL assembly** uses the original `remoteName` before rel rewriting:

| source | base primary / alternate | hotfix primary / alternate |
|---|---|---|
| `res_versions_external` | audio-assets/…, game-res/… | game-res/…, audio-assets/… |
| `data_versions` | design-data/…, design-data/… | design-data/…, design-data/… |
| silence `data_versions` | silence-data/…, silence-data/… | silence-data/…, silence-data/… |

The prefixes come from `DispatchInfo`; the final URL is
`{prefix}/{folder}/{remoteName}`. The alternate is tried on a 404, or after the
first URL's transport failures spend its attempt budget, never on a digest
failure; `408`/`429`/`5xx` are retried on the same URL.

**Digest gate.** Size is checked first, then XXH64 when the row carries `hash`,
otherwise MD5. The result is verified again after the atomic publish.

**Marker bytes** are plain text with no trailing newline, published under
`<exe>_Data/Persistent/`:

| File | Value |
|---|---|
| `base_res_version_hash` | lowercase-hex MD5 of `<exe>_Data/StreamingAssets/res_versions_streaming`; omitted with a report if the source is absent |
| `res_revision` | `res_revision` |
| `res_revision_eternal` | `res_revision` (HYV's "external" typo, checked by the game alongside `res_revision`) |
| `data_revision` | `data_revision` |
| `silence_revision` | `silence_revision` |
| `audio_revision` | `audio_revision` |
| `PatchDone` | `audio_revision` |
| `ChannelName` | `channel_name` |
| `ScriptVersion` | `game_version` (= `meta.latest`) |

The omit branch is a last resort, not an ordinary outcome: on a Sophon-repaired install the
source is present, and a missing `base_res_version_hash` makes the game discard its whole
Persistent state and re-download the hotfix set. The marker is therefore kept by the purge on
every run (§7), and `persistent_base_hash=omitted` is the report signal that the branch fired.
`render_markers` in `app/persistent-plan/` owns the branch.

`DownloadPref` is game-written download/progress state (the game logs its `Load`/`Save`), not
launcher metadata; `girpr` does not write it because the game owns it. The mirrors are
the raw, MD5-verified manifest bytes. Without the flag none of these files is
written; with it the full block is written even when no file was broken. The
marker bytes are rendered by `render_markers`, and placement and the
force-persistent decision by `folder_for` and `force_persistent_decision`, all in
`app/persistent-plan/`.

### 7.3 Phase integration

**Plan half.** `fetch_and_report` queries the dispatcher whenever
`ctx.with_persistent`, including under `--purge-only`, `--check-only`,
`--dry-run` and `--print-plan`. Key and seed are unwrapped from Collapse's
release metadata (`metadata/v3/stable/config_master.json`, `stamp.json` and the
per-biz preset named by the stamp); `app/dispatch/src/metadata.rs` owns the fetch
and pins the master key blob by SHA256 (`MASTER_KEY_BLOB_SHA256`, checked by
`load_dispatch_keys_with_pin`). Seed and key are piggybacked from ordered,
deduplicated candidate lists (`SeedCandidate`/`KeyCandidate` in
`app/dispatch/src/metadata.rs`): seeds run pinned table
(`app/dispatch/pinned_seeds.txt`, compiled in via `include_str!`) → live
Collapse preset → Starward's static dispatch map (`STARWARD_URL`,
best-effort, fetched only when the earlier tiers disagree or cannot serve
the version; its entry key is the full `query_version` string and its
`dispatcherKey` is a seed-password-encrypted PKCS#8 PEM), and keys run
Collapse → Starward. The query tries the combinations in that order,
logging each fallback, so a game-version roll degrades through publishers
instead of blocking the repair until one of them updates. The query uses `meta.latest`, never the local version; a version
or codename disagreement is a metadata failure ([machine contracts](machine-contracts.md) owns the exit-code assignment). The
codename check is biz-aware: `check_response_codename` in `app/dispatch/src/dispatch.rs`
accepts `hk4e_cn` for `--biz hk4e_bilibili` because the Bilibili dispatcher answers with that
codename. It is the only channel assertion: protobuf field 2 is `ServerProtoPort` in
Collapse's `GenshinGateway.proto` (paired with `ServerProtoIP`), not a channel discriminator ([Collapse@15fdeb1…:20](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/Hi3Helper.EncTool/Parser/Proto/GenshinGateway.proto#L20), [Collapse@15fdeb1…:21](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/Hi3Helper.EncTool/Parser/Proto/GenshinGateway.proto#L21));
identical global queries have returned both `22101` and `22102` live. The request host and
query tuple are pinned per biz by `dispatch_host` and `validate_dispatcher_url` in
`app/dispatch/src/url.rs` (`crates/model` holds the HYP/Sophon host keys, not the dispatcher
host); they are inputs, not values asserted back from the response. No subdomain sweep and
no local `info.txt` read is performed.

`fetch_plan_network` fetches the manifests (res, data, silence) from the
dispatcher descriptors, checks each body against its declared size and MD5, and
parses the NDJSON while skipping blank lines and tolerating extra keys. A
failure is fatal (exit `2`). The plan half keeps the raw bytes in memory only.
`build_and_assert_plan` places and dedupes the rows, assembles URLs, renders the
marker paths and adds every persistent expected rel to `PurgeKeys`. Without
the flag, a purge-enabled plain run instead adds both placements of every row
in the on-disk mirrors (`Persistent/{res,data,silence_data}_versions_persist`,
published by an earlier run or by the game) to `PurgeKeys`, so mirror-listed
hotfix files survive a later plain cleanup; a `Persistent/` candidate no
readable mirror lists still purges, with a warning. The mirror read is gated
on a purge flag being present, so a run that never folds purge keys never
pays for it.

Scope guards: a marker or mirror outside an active scope is a usage error
(exit `1`); a forced-persistent hotfix outside the scope leaves the in-scope
files repairable but withholds the whole marker block and the mirrors,
reported as `persistent=suppressed`. Neither guard applies without the flag.
Persistent files and bytes join the pre-flight totals and the live/verified
counters, so all file and byte ceilings apply; `--scan` reads only base files
because each persistent file is already read in full by its digest gate, and
this exclusion is visible in `PLAN` and `--plan-out`.

**Execute half.** Under the flag, before repair: create `<exe>_Data/Persistent`
and `<exe>_Data/StreamingAssets`, remove stale `Persistent/ctable.dat` and
`DXSETUP/`, and copy `StreamingAssets/ctable.dat` → `ctable_streaming.dat` only
when the source exists and the target is missing or differs; a missing source
is a no-op. `prerequisites` in `src/repair/persistent_exec.rs` owns these guards: the
source is a launcher artifact absent on Sophon/torrent-only installs, and an intact
`ctable_streaming.dat` is a verified base file that is never rewritten from a stale source.
Then move stranded non-patch `.pck`/`.usm`/`.cuepoint` files from
`Persistent/` back to `StreamingAssets/` *before* `--purge-before`, so a file
whose destination is in a manifest survives the purge and is repaired normally.
Protection compares folded rels, so a case-variant spelling of a planned
hotfix stays put; a file whose name is not valid UTF-8 is left in place with
a warning rather than copied onto a lossy name.
Stranded-AV relocation is skipped in read-only modes and `--purge-only`.

Persistent assets and base files share **one bounded `--jobs` window** driven by
`jobs::run_units`, with one progress ticker and one ceiling install; the flat order is
persistent assets then base files, which overlap when `jobs > 1`.
`persistent_repaired` and `persistent_failed` are folded **per asset outcome**, not read
from a mid-run snapshot of the global counters. Check-only uses the same executor in
verify-only mode — base files plus per-item persistent checks in one window, warnings
folded in plan order after the base pass — with no writes and no lock.

Each persistent asset is verified by size and digest first and skipped when
intact. Otherwise the body is streamed to a temp sibling, gated, published
atomically, and re-read for a final verification. The read-only attribute is
cleared on that target immediately before the write; a file that still cannot
be opened keeps its verified bytes at the temp sibling and only warns. A failed
asset counts as a failed file: the run exits `3`, skips the post phase and
publishes no revision claim. Ceiling stops also skip publication.

**Post phase.** The order is audio cache→res move → cleanup-after → mirrors →
full marker block → `config.ini` bump, with the bump always last. A delete
ceiling returns before publication; `--purge-only` queries the dispatcher for
the keep set but publishes no mirror, marker or version claim; read-only and
scope-suppressed runs publish nothing. A publish failure is fatal (exit `3`).

**Check-only** additionally verifies every persistent file against its row, all
mirror bodies against the dispatcher digest, and every marker's presence
and exact value; any mismatch is damage (exit `4`).

### 7.4 User-facing contracts

`--with-persistent` is the only new flag; it adds no exit-code class.
[machine contracts](machine-contracts.md) owns the exact assignments,
`--help` owns the flag spelling, and
[`docs/girpr/scope-limitations.md`](scope-limitations.md#9-persistent-tier) §9 owns the scope, ceiling and
read-only rules for the tier (including the flag-only `PLAN`/`SUMMARY` keys),
and `RunFailure` in `src/config.rs` owns the raise sites. Which existing
class each persistent failure joins: usage (a marker or mirror outside
the scope), metadata/network (metadata unwrap, dispatcher
query/decrypt/decode, version disagreement, manifest fetch/MD5), write
(failed persistent file, publish failure, prerequisites), check-only
damage, and a ceiling bound including persistent bytes. The `--plan-out`
persistent object is assembled with the rest of the document in
`src/repair/scope/report.rs` (`PersistentPlanTotals`). Existing keys keep
their meaning, and unflagged lines are byte-identical.

### 7.5 Testing

All tier tests are offline; no test scans a directory it does not own.
Locations: decoder unit tests in `app/dispatch/`, pure-plan unit tests in
`app/persistent-plan/`, purge keep-rule unit tests in `src/repair/purge.rs`,
integration cases in the `repair_persistent` module of the `tests/repair.rs`
root (a deterministic encrypted dispatcher body, a fixed test key/seed and the
manifest routes live in the mock under `app/test-fixtures`, with inputs under
`tests/fixtures/persistent_inputs/`), binary-contract cases in the
`cli_contract` module of the `tests/contracts.rs` root, the `#[ignore]`d bridge
suite in `tests/artifact_repair_bridge.rs`, and the manual operator check in
the manual's persistent contract ([`README.md`](../../README.md)). How to run
them: the Testing section of [development](development.md).

### 7.6 Constants

The tier's constants live with the code that pins them, not in a second table
here:

- Dispatcher template (the global shape, filled per biz at runtime — CN and
  Bilibili pin their host outright rather than using the `{host}` placeholder),
  per-biz hosts, channel tuple and query version:
  `DEFAULT_URL_TEMPLATES`, `dispatch_host`, `query_channel_tuple` and
  `query_version` in `app/dispatch/src/url.rs`.
- Key/response cryptography (RSA block sizes, PKCS#1 v1.5, the master-key
  blob pin), the piggyback candidate ordering (pinned → Collapse →
  Starward seeds; Collapse → Starward keys) and the pinned-seed shortcut
  table: `app/dispatch/src/metadata.rs` (`MASTER_KEY_BLOB_SHA256`,
  `STARWARD_URL`, `SeedCandidate`/`KeyCandidate`, `load_dispatch_keys_with_pin`,
  `pinned_seed`, `PINNED_SEEDS_TEXT` from `app/dispatch/pinned_seeds.txt`) and
  the decrypt path (candidate-pair attempts) in
  `app/dispatch/src/dispatch.rs`.
- Wire paths: the `DispatchInfo` decode in `app/dispatch/src/dispatch.rs` over
  the typed fields in `app/dispatch/src/proto.rs` (`GatewayProperties`,
  `RepoResVersionProperties`; tags 3→22→1/5 res revision/hash;
  3→14/26 data; 3→18/27 silence; 3→8/9 repo URLs; 3→22→3 / 3→19 / 3→20
  descriptor NDJSON; 3→12 version; 3→7 server; 3→36 codename).
- CDN `output_<revision>_<hash>` shapes and manifest URLs:
  `query_dispatch_with_master_pin` in `app/dispatch/src/dispatch.rs`.
  Mirrors (`Persistent/{res,data,silence_data}_versions_persist`), placement,
  the force-persistent rule, the digest gate and the marker block:
  §7.2 above and `app/persistent-plan/` (`folder_for`,
  `force_persistent_decision`, `render_markers`).
- Prerequisites (create dirs, stale `ctable.dat`/`DXSETUP/` removal,
  conditional `ctable_streaming.dat` copy): §7.3 above.
