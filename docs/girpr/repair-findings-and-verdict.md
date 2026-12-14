# Repair findings & verdict - Low-disk GI repair/patch (Starward vs Collapse)

Scope: GI only (`hk4e_cn` / `hk4e_global` / `hk4e_bilibili`), Rust tool, automation-friendly
(no UI), minimize disk usage before / during / after patching. Repair-capable: local files may be
corrupt or any older version; after the run the game must be at the current live version.

This file owns the launcher evidence and the verdict; the language-agnostic algorithm is
the [repair chunk spec](repair-chunk-spec.md) and the Rust implementation is
[`docs/girpr/rust-implementation.md`](rust-implementation.md). `--help` owns flag spellings and
defaults and [machine contracts](machine-contracts.md) owns the exit/`SUMMARY`
contract; this series points there rather than repeating them.

## Reference projects (`reference-projects/`)

The checkouts under `reference-projects/` are read-only references for this design; no product code
imports them. Each one covers a different part of the GI update/repair mechanism:

- `reference-projects/Starward` — reference for HYP metadata discovery, Sophon chunk manifests and
  the version-agnostic repair core this tool ports (§1, §4).
- `reference-projects/Collapse` — reference for the extra-file purge and the dispatcher/persistent
  manifest handling (§1, §3; §6 compares both launchers' persistent writers).
- `reference-projects/GenshinSlimmer` — reference for the persistent files and revision markers the
  game client writes (§6) ([GenshinSlimmer@f008c64…:1004](https://github.com/dnullptr/GenshinSlimmer/blob/f008c6467b0e6fc09ae62a15d59b7eabc85d77d8/GenshinSlimmer.ps1#L1004)).
- `reference-projects/GI-Live-Hotfix-Downloader` — reference for fetching the persistent hotfix file
  set from a configured CDN by live version/revision; the revisions it uses come from query-region
  information obtained elsewhere, so this checkout does not query the dispatcher itself (§6) ([GI-Live-Hotfix-Downloader@4e09a46…:38](https://github.com/GesthosNetwork/GI-Live-Hotfix-Downloader/blob/4e09a46fafac78da9937cd2631b478a4a5995937/FetchRel/Fetcher.cs#L38)).
- `reference-projects/CollapseLauncher-ReleaseRepo` — reference for the Collapse release metadata
  (`metadata/v3/stable/config_master.json`, `stamp.json` and the per-biz presets) whose master key
  and seed the dispatcher query unwraps (§6) ([CollapseLauncher-ReleaseRepo@bf2523b…:2](https://github.com/CollapseLauncher/CollapseLauncher-ReleaseRepo/blob/bf2523b87945b0f6fcbefd20b3f3faaabef2dbca/metadata/v3/stable/config_master.json#L2), [CollapseLauncher-ReleaseRepo@bf2523b…:67](https://github.com/CollapseLauncher/CollapseLauncher-ReleaseRepo/blob/bf2523b87945b0f6fcbefd20b3f3faaabef2dbca/metadata/v3/stable/stamp.json#L67), [Collapse@15fdeb1…:43](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/Helper/Metadata/MetadataHelper.GameConfig.cs#L43), [Collapse@15fdeb1…:304](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.cs#L304)).

**Citation rules.** Reference-project evidence claims and this repository's own code follow the
two conventions owned by [`docs/README.md`](../README.md) ("Citing code"): pinned hash, line and
GitHub link for reference projects; symbol plus targeted lookup, never line numbers, for own code.
This series does not restate them. The submodules are not updated here, so a path such as
`src/Starward.GameInstall/` describes the pinned checkout only, and no claim in this series
should be read as an upstream-head claim.

## 1. How each launcher discovers the file list

### Starward (`reference-projects/Starward`)

- Local version: `src/Starward.GameInstall/GameConfigService.cs:GetGameConfigIniAsync`
  reads `config.ini` through a line-start-anchored `key=value` regex (line 70) into a
  case-insensitive dictionary (line 37); key and value are trimmed and each duplicate
  overwrites (lines 41-45), so the last match wins — including an empty value.
  `game_version` is then `Version.TryParse`d (line 49; a missing/unparseable key reads
  as a null version). Missing file returns a null config (lines 32-35), which the
  runner replaces with a new config (§3). Girpr's own read is deliberately stricter
  (exact line-start key, last *non-empty* wins; [machine contracts](machine-contracts.md),
  deliberate simplifications) ([Starward@ae5fcf9…:29](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/GameConfigService.cs#L29), [Starward@ae5fcf9…:70](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/GameConfigService.cs#L70)).
- Metadata API: `src/Starward.Core/HoYoPlay/HoYoPlayClient.cs` — `BuildHypUrl` (line 108)
  builds the HYP URLs (CN/global hosts, `launcher_id`/`language`, `game_ids[]`, and
  `channel`/`sub_channel` only when the channel flag is set, lines 123-126);
  `BuildSophonUrl` (line 131) builds the Sophon downloader URLs. The chunk/patch build
  calls are `GetGameSophonChunkBuildAsync` (line 266) and
  `GetGameSophonPatchBuildAsync` (line 284) in the same file; the cached
  `HoYoPlayService` wrappers (lines 451-481 of
  `src/Starward.GameInstall/HoYoPlayService.cs`) are the step-facing layer
  ([Starward@ae5fcf9…:108](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L108), [Starward@ae5fcf9…:131](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L131), [Starward@ae5fcf9…:266](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L266), [Starward@ae5fcf9…:284](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L284)).
  - CN host `https://hyp-api.mihoyo.com/hyp/hyp-connect/api/{api}?launcher_id=...&language=...`,
    global `https://sg-hyp-api.hoyoverse.com/...`. Launcher IDs
    (`src/Starward.Core/HoYoPlay/LauncherId.cs`): CN `jGHBHlcOq1`, global `VYTpXlbWo8`,
    bili-GI `umfgRO5gh5`. Game IDs (`GameId.cs`): `hk4e_cn=1Z8W5NHUQb`,
    `hk4e_global=gopR6Cufr3`, `hk4e_bilibili=T2S0Gz4Dr2` ([Starward@ae5fcf9…:10](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.Core/HoYoPlay/LauncherId.cs#L10), [Starward@ae5fcf9…:43](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.Core/HoYoPlay/GameId.cs#L43)).
    In `girpr` the host/id table is owned by `crates/model/src/region.rs`
    (`Host::hyp_base` / `Host::sophon_base`, `Region::endpoints`) and endpoint names are
    assembled by `app/fetch/src/hyp.rs` (`HypClient::hyp_url`); these literals mirror those
    constants and change only with the code.
  - Used endpoints (URL lines in `HoYoPlayClient.cs`): `getGameConfigs` (exe name, audio
    scan/cache/res dirs, `default_download_mode`, `res_category_dir`, `blacklist_dir`, flags)
    (:227), `getGameBranches` (branch/package_id/password/tag/diff_tags/categories) (:253),
    `getGameDeprecatedFileConfigs` (delete list; the channel-carrying HYP call) (:214), plus
    `getGamePackages` (legacy zip fallback) (:188), `getGameChannelSDKs` (:201),
    `getWPFPackages` (:300), `getGameScanInfo` (detection only) (:240)
    ([Starward@ae5fcf9…:227](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L227), […:253](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L253), […:214](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L214), […:188](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L188), […:201](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L201), […:300](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L300), […:240](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L240)).
- Sophon chunk API: `GET getBuild?branch=&package_id=&password=[&tag=]` →
  `GameSophonChunkBuild{build_id,tag,manifests[]}` (`GameSophonChunkBuild.cs`); `&tag=` is
  appended only when the requested version is non-null (lines 269-272). Each manifest:
  `category_id/category_name/matching_field` (`game`, `zh-cn|en-us|ja-jp|ko-kr|mini-*`),
  `manifest{id,checksum,compressed_size,uncompressed_size}`, `chunk_download{url_prefix,...}`,
  `manifest_download{...}`. Patch variant: `POST getPatchBuild` with the same query and no
  body (diff manifests, `DeleteTag`s; lines 286-288)
  ([Starward@ae5fcf9…:266](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L266), [Starward@ae5fcf9…:284](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L284), [Starward@ae5fcf9…:6](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.Core/HoYoPlay/GameSophonChunkBuild.cs#L6)).
- Manifest fetch (`src/Starward.GameInstall/HoYoPlayService.cs:DownloadManifestWithCacheAsync`,
  lines 500-541): the cache at `CacheFolder/game/{manifestId}` (`GetManifestCachePath`,
  lines 545-548) holds **decompressed** bytes — a raw copy only when
  `Compression is 0` (lines 522-525), otherwise `ZstandardStream` decompression
  (`System.IO.Compression`; there is no ZstdSharp dependency). A hit requires
  uncompressed size + MD5 (line 504); a hit-check failure falls through silently and
  `File.Create` truncates/overwrites the cache file (line 521). On a miss the manifest
  is fetched from `{UrlPrefix}/{id}` (line 509; an HTTP error throws at line 513 before
  any cache file is created), decompressed into the cache, and the post-download
  decompressed MD5 is compared case-insensitively (lines 531-533): a mismatch disposes
  and deletes the cache file and throws `InvalidDataException` (lines 535-537). Success
  reopens the cache read-only (line 540). Girpr fetches uncached (S1) and verifies the
  same decompressed checksum before parsing
  ([Starward@ae5fcf9…:500](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/HoYoPlayService.cs#L500), [Starward@ae5fcf9…:545](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/HoYoPlayService.cs#L545)).
  Parse protobuf per `src/Starward.GameInstall/Sophon.proto` (92 lines, vendored
  verbatim in `crates/proto/`):
  `SophonChunkManifest{chunk_files=1: SophonChunkFile{file=1,chunks=2,type:int32=3,size=4,md5=5}}`
  (`type` is `0` for a file and `0x40` for a folder),
  `SophonChunk{id=1,uncompressed_md5=2,offset=3,compressed_size=4,uncompressed_size=5,unknown:uint64=6,compressed_md5=7}`,
  `SophonPatchManifest{patch_files=1,delete_tags=2,patch_mode:int32=3}`,
  `SophonPatchFile{file=1,size=2,md5=3,diffs: SophonDiffInfo=4}`,
  `SophonDiffInfo{tag=1,diff_file:SophonDiffFile=2}`, and the delete-tag collection
  messages (`delete_collection=2 → delete_files=1`). Tag 6 is upstream's opaque
  `unknown`; keep tag 7 (`compressed_md5`) or protobuf misparses past it — see the
  vendored `Sophon.proto` and `crates/proto/src/lib.rs`
  ([Starward@ae5fcf9…:9](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Sophon.proto#L9), [Starward@ae5fcf9…:18](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Sophon.proto#L18), [Starward@ae5fcf9…:30](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Sophon.proto#L30), [Starward@ae5fcf9…:37](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Sophon.proto#L37)).
  Chunk bytes URL = `ChunkDownload.UrlPrefix/{chunk.id}`.
- Manifest filtering is the branch-package **category rule**, not a field-shape
  heuristic: `GameConfigService.GetMatchedCategoryIds` (lines 336-362 of
  `src/Starward.GameInstall/GameConfigService.cs`) first requires the scenario
  (a null/whitespace *scenario parameter* reads as FULL, lines 338-341; an entry
  matches only if its `Scenarios` contains it, line 345), then drops categories
  whose `MatchingField` is in the ignore set (lines 347-350) — **before** any
  type/audio test, with no re-add bypass — then matches RESOURCE categories
  always (lines 351-354) and AUDIO categories only when `MatcheAudioLanguage`
  passes (lines 355-358; lines 366-376: the field contains a selected canonical
  audio code `zh-cn`/`en-us`/`ja-jp`/`ko-kr`). Selected manifests are the build
  entries whose `CategoryId` is matched (`GameResourceService.cs` lines 132, 157,
  182). The ignore set comes from `GetIgnoreMatchingFieldsAsync` (lines 305-324:
  the `res_category_dir` jsonl, `is_delete` entries only, spellings are
  `MatchingField` values) and is passed by the install-path overloads the steps
  use; the no-install-path overloads pass no excludes. Same rule for patch
  manifests (`GetSophonPatchItemsAsync`, lines 245-272). Girpr deviations,
  deliberate: no categories (null/absent/`[]` all collapse to empty in the DTO)
  falls back to its former heuristic with one warning per selection call;
  categories present but selecting nothing, or no RESOURCE manifest,
  is a hard error rather than a silent zero plan; and a null/empty *entry*
  scenario list reads as FULL (upstream's null handling is on the scenario
  parameter, not the entry list). The top-level `categories: null` collapse to
  empty (hence the fallback) is a deviation from upstream, which parses `null`
  fine — `Categories` is a non-nullable `List<GameBranchPackageCategory>`
  ([Starward@ae5fcf9…:70](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.Core/HoYoPlay/GameBranch.cs#L70)) —
  then throws a `NullReferenceException` in `GetMatchedCategoryIds`, whose
  `foreach package.Categories` ([Starward@ae5fcf9…:343](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/GameConfigService.cs#L343))
  and `item.Scenarios.Contains(…)` ([Starward@ae5fcf9…:345](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/GameConfigService.cs#L345))
  have no null guards; that crash is unlikely to be intended behaviour. This
  supersedes the earlier decision (2026-12-15) that an explicit top-level
  `null` stays a loud parse error; the inner `scenarios` null→FULL tolerance
  is unchanged
  ([Starward@ae5fcf9…:336](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/GameConfigService.cs#L336), [Starward@ae5fcf9…:305](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/GameConfigService.cs#L305), [Starward@ae5fcf9…:366](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/GameConfigService.cs#L366)).
- Legacy fallback: the FILE/LDIFF package steps remain on the Starward side — the
  runner picks the `Package*Step`s when the download mode is not chunk mode
  (`GameInstallRunner.cs` lines 269, 301-345) and each chunk step throws unless
  the mode is `DOWNLOAD_MODE_CHUNK` (e.g. `ChunkRepairStep.cs` lines 31-35).
  **-202 is never retcode-checked upstream**: there is no `-202` literal in
  `Starward.GameInstall`/`Starward.Core/HoYoPlay`; the two versioned chunk-build
  overloads catch **any** `miHoYoApiException` and return `[]`
  (`GameResourceService.cs` lines 145-148, 170-173). Girpr's explicit
  `-202` → not-found mapping is deliberately stricter than that catch-all.
  This is the launcher's behaviour; `girpr` has no legacy path ([repair chunk spec](repair-chunk-spec.md) §5)
  ([Starward@ae5fcf9…:145](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/GameResourceService.cs#L145), [Starward@ae5fcf9…:269](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/GameInstallRunner.cs#L269)).

### Collapse (`reference-projects/Collapse`)

Core lib `Hi3Helper.Sophon/` + glue `CollapseLauncher/Classes/{RepairManagement/Genshin,InstallManagement/Genshin}`.
- Same Sophon primitives, different shape: `Structs/SophonChunksBranch.cs:CreateSophonChunkManifestInfoPair`
  (`GET {BranchUrl}[&tag=]` → build JSON → pick `matchingField`), `SophonManifest.cs:EnumerateAsync`
  (`GET {ManifestBaseUrl}/{ManifestId}`, zstd + `Google.Protobuf` parse of `Protos/SophonManifestProto.proto`,
  cached in `%LocalLow%/CollapseLauncher/_sophonMetadataCache/manifest_{xxh64}`) ([Collapse@15fdeb1…:505](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/Hi3Helper.Sophon/Helper/Extension.cs#L505)),
  `Helper/Extension.cs:GetChunkAndIfAltAsync` (`GET {ChunksBaseUrl}/{ChunkName}` + alt fallback) ([Collapse@15fdeb1…:68](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/Hi3Helper.Sophon/Structs/SophonChunksBranch.cs#L68), [Collapse@15fdeb1…:104](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/Hi3Helper.Sophon/SophonManifest.cs#L104), [Collapse@15fdeb1…:442](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/Hi3Helper.Sophon/Helper/Extension.cs#L442)).
  Repair/download chunk identity is MD5-only (`ChunkDecompressedHashMd5`); `xxh64` parsed from the
  chunk name is only a preload/diff-staging resume probe, not the repair hash ([Collapse@15fdeb1…:477](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/Hi3Helper.Sophon/SophonAsset.Download.cs#L477), [Collapse@15fdeb1…:224](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/Hi3Helper.Sophon/SophonAsset.Diff.cs#L224)).
- GI glue (`RepairManagement/Genshin/Fetch.cs:BuildPrimaryManifest`) fakes the legacy `pkg_version`
  from the Sophon manifest (HYV removed scattered zips in a recent release): `SophonAssetDictRef` map +
  `PkgVersionProperties{remoteName,fileSize,md5}` per asset + per-VO `Audio_*_pkg_version` from
  `audio_lang_14` ([Collapse@15fdeb1…:183](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.cs#L183)). `Fetch.Persistent.cs` additionally queries the **game dispatcher**
  (`ClientGameResURL/.../res_versions_external`, `ClientDesignDataURL/.../data_versions`) and can
  override Sophon entries (`IsRequireForcePersistent`) ([Collapse@15fdeb1…:82](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.Persistent.cs#L82), [Collapse@15fdeb1…:98](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.Persistent.cs#L98), [Collapse@15fdeb1…:167](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.Persistent.cs#L167)); writes `..._persist` revisions and updates
  `data_revision/res_revision/.../audio_revision/ChannelName/ScriptVersion/PatchDone` after repair.
  Branch URLs come from `Helper/Metadata/PresetConfig.cs:SophonChunkUrls` after `EnsureReassociated` ([Collapse@15fdeb1…:147](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.cs#L147), [Collapse@15fdeb1…:460](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/Helper/Metadata/PresetConfig.cs#L460), [Collapse@15fdeb1…:143](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/Helper/Metadata/PresetConfig.cs#L143)).
- So Collapse's API surface is strictly larger: HYP-equivalent launcher resource API **plus**
  dispatcher + persistent manifests + `audio_lang_14` + `ctable.dat` handling + plugin/SDK/WPF zip
  enumeration for cleanup.

## 2. Repair vs update, hashing, full vs diff

| | Starward | Collapse |
|---|---|---|
| Repair entry | `ChunkRepairStep.cs:PrepareAsync` (lines 29-38 of `src/Starward.GameInstall/Step/ChunkRepairStep.cs`) fetches the **latest chunk build only** (`version: null`, line 37 — no local-version build, no old-file salvage); its verify loop whole-file-MD5s every target (lines 56-88) and its download loop calls `ChunkStepBase.DownloadSophonChunkFileAsync` (line 103) ([Starward@ae5fcf9…:29](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Step/ChunkRepairStep.cs#L29), [Starward@ae5fcf9…:103](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Step/ChunkRepairStep.cs#L103)) | `RepairManagement/Genshin/GenshinRepair.cs:CheckRoutine`: `ResetAndFetchAssets→CountAssetIndex→Check→Summarize`; `Repair.cs:RepairAssetTypeGeneric` ([Collapse@15fdeb1…:86](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/RepairManagement/Genshin/GenshinRepair.cs#L86), [Collapse@15fdeb1…:131](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/RepairManagement/Genshin/Repair.cs#L131)) |
| Update entry | `ChunkUpdateStep.cs:PrepareAsync` (lines 37-81): `localVersion` is the config-ini version or `""` (line 45); if it is in `DiffTags`, patch items + delete files (lines 48-51), else old chunk items at `localVersion` build the `_oldFileDict`/`_oldChunkDict` indexes (lines 55-67), files whose whole-file MD5 is unchanged are skipped (lines 70-76), and deletes are old∖new files (line 78). The runner also appends `ChunkRepairStep` after it for Update operations (`GameInstallRunner.cs` lines 327-328) ([Starward@ae5fcf9…:37](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Step/ChunkUpdateStep.cs#L37), [Starward@ae5fcf9…:327](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/GameInstallRunner.cs#L327)) | `InstallManagerBase.Sophon*.cs`: (A) `SophonPatch` hdiff path `EnumerateUpdateAsync`+`DownloadPatchAsync`+`ApplyPatchUpdateAsync`, (B) `SophonUpdate` chunk-diff fallback `EnumerateUpdateAsync(oldPair,newPair)` + `WriteUpdateAsync` ([Collapse@15fdeb1…:516](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/InstallManagement/Base/InstallManagerBase.SophonPatch.cs#L516), [Collapse@15fdeb1…:295](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/Hi3Helper.Sophon/SophonUpdate.cs#L295)) |
| Hash | **MD5 (lowercase hex) + size only**. `HashService.CheckFileMD5Async:21` / `CheckStreamMD5Async:59` (`src/Starward.GameInstall/Service/HashService.cs`). File-level skip, per-reused-chunk slice MD5, `chunk/{id}` cache compressed MD5, final whole-file MD5 over the `.tmp`. On the chunk paths a final mismatch deletes the `.tmp`, rolls the byte counters back and throws `FileMD5FailedException` (`ChunkStepBase.cs` lines 105-109; `ChunkUpdateStep.cs` lines 363-368). The patch path differs: mismatch deletes the `.tmp`, warns, marks the item finished and throws nothing (`ChunkUpdateStep.cs` lines 221-231) ([Starward@ae5fcf9…:21](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Service/HashService.cs#L21), [Starward@ae5fcf9…:105](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Step/ChunkStepBase.cs#L105), [Starward@ae5fcf9…:221](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Step/ChunkUpdateStep.cs#L221)) | Size first, then `XxHash64` if `xxh64hash` present else MD5 (`Check.cs:CheckAssetAllType`). Per-chunk decompressed hash verified on the fly during copy/download (`SophonAsset.Download.cs:InnerWriteStreamToAsync`); mismatch → retry from network. `UseFastMethod` can skip hashing (not for us) ([Collapse@15fdeb1…:170](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/RepairManagement/Genshin/Check.cs#L170), [Collapse@15fdeb1…:185](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/RepairManagement/Genshin/Check.cs#L185)) |
| Full vs diff | **Repair never uses diffs**: every target file verified; missing/corrupt bytes re-fetched as **full chunks** (zstd blobs), salvaging only slices already correct in the prior `.tmp` (per-chunk MD5, `ChunkStepBase.cs` line 73) — nothing is copied from the installed old file. Update prefers the patch path when the local tag is in `DiffTags` (ldiff blob via `FileSliceStream` into `path_target + ".tmp"`; `patch_mode` 0/1 copy, else `HPatch.TryPatchAsync`, `ChunkUpdateStep.cs` lines 180-199), else chunk update with fallback order **prior-`.tmp` slice MD5 (line 304) → cross-file `_oldChunkDict` slice, size+slice-MD5 checked via `FileSliceStream` (lines 314-331) → `chunk/{id}` compressed cache MD5 (lines 332-343) → network (lines 344-345)** ([Starward@ae5fcf9…:73](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Step/ChunkStepBase.cs#L73), [Starward@ae5fcf9…:314](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Step/ChunkUpdateStep.cs#L314)) | Repair: full-file `WriteToStreamAsync` per broken asset (chunk-parallel, per-chunk resume/skip via `CheckChunkMd5HashAsync`). Update (A) hdiff: needs intact `OriginalFile` (hash-checked, else `PatchMethod=DownloadOver` fallback; retries → force full). Update (B) chunk-diff: joins old+new **server** manifests by `AssetName` and `ChunkDecompressedHashMd5`; `ChunkOldOffset=-1` = download, else copy from old file / staged `chunk_collapse/` blob / network; old-reference bytes are hash-verified after copy with network fallback ([Collapse@15fdeb1…:183](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/RepairManagement/Genshin/Repair.cs#L183), [Collapse@15fdeb1…:365](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/Hi3Helper.Sophon/SophonAsset.Update.cs#L365)) |
| Version gate | **Repair = Install path: no `DiffTags` check, and no local version at all** — it fetches latest and still skips already-correct files by MD5 (`ChunkRepairStep.cs` lines 31-37). Update gates on `DiffTags` (line 48): a missing `config.ini` reads as a null config, the runner substitutes a new one (`GameInstallRunner.cs` line 170), `GameVersion` is null so `localVersion` is `""` (`ChunkUpdateStep.cs` line 45), the gate is false, and the "old items" fetch with version `""` is treated as latest (`GameResourceService.cs` line 225, `IsNullOrWhiteSpace(version)`). Version-agnostic repair to latest ("patch to new version directly") is the behavior the user relies on ([Starward@ae5fcf9…:170](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/GameInstallRunner.cs#L170), [Starward@ae5fcf9…:225](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/GameResourceService.cs#L225)) | Update refuses/redirects when local version has no diff entry (`SophonPatchBranch.IsFound=false` → fallback to B). Repair itself is version-agnostic, but the surrounding launcher gates repair on version checks (the user's complaint). Overall flow also depends on dispatcher persistent revisions ([Collapse@15fdeb1…:68](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/Hi3Helper.Sophon/Structs/SophonPatchBranch.cs#L68)) |

Girpr's same-file salvage, in-place writing and `getBuild(local)` dedup in repair are girpr
choices — parity with the previous pin, **not** new-Starward parity. Provenance: at the
previous pin reuse was same-file only; the Step-tree rewrite `747ed10b` ("0.19.0",
2026-11-24) introduced update-only cross-file reuse and dropped repair salvage. At this
pin new repair salvages only prior `.tmp` slices and new update reuses cross-file via
`_oldChunkDict`; girpr keeps same-file-only salvage in every mode as simplification S2
and does not adopt update cross-file reuse.

Both therefore **can** repair corruption (final/full verification + network fallback), but only
Starward's repair path is *unconditionally* version-agnostic by construction.

## 3. Disk-space behavior (the deciding factor)

Starward (`ChunkStepBase.cs`, `ChunkUpdateStep.cs`, `DeprecatedFileStep.cs`, `ConfigIniStep.cs`,
`PrepareStep.cs`, `StepBase.cs`, `HardLinkService.cs`):
- No sparse files / preallocation: the GameInstall `FileSliceStream`
  (`src/Starward.GameInstall/Service/FileSliceStream.cs`) is a read-only slice stream
  (`CanWrite` false, line 38); `SetLength` and the `Write*` overrides throw
  `NotSupportedException` (lines 146-165), and the constructor throws if the slice
  extends past end-of-file (lines 50-53) ([Starward@ae5fcf9…:146](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Service/FileSliceStream.cs#L146)).
- **Temp-then-move everywhere**: chunk mode writes `fullPath + ".tmp"` (`OpenOrCreate`,
  `ChunkStepBase.cs` line 65; the other downloaders at lines 146, 196), streaming
  zstd-decompressed chunks straight into the `.tmp` stream at each chunk offset
  (lines 70-88); the patch path writes `path_target + ".tmp"` (`ChunkUpdateStep.cs`
  line 180). Resume is **per-chunk MD5 validation** of the prior `.tmp` slice
  (`ChunkStepBase.cs` line 73; `ChunkUpdateStep.cs` line 304), not length trust —
  length only short-circuits inside `HashService.CheckStreamMD5Async` when fewer
  than `size` bytes remain (lines 61-64). Verify whole-file MD5 →
  `Move(tmp, final, true)` (line 99), else `Delete(tmp)` + counter rollback + throw
  on the chunk paths (lines 105-109); the patch path's mismatch deletes and warns
  without throwing (§2). The `chunk/{id}` compressed cache is consulted in the
  update fallback (§2) and written by predownload (`DownloadSophonChunkAsync`,
  `ChunkStepBase.cs` lines 115-163, to `InstallPath/chunk/{id}` at line 127). Whole-file
  hardlink dedup is also present: `HardLinkService.TryHardLinkAsync` (line 13;
  ≥1 KiB, NTFS/ReFS, database lookup by size+MD5 excluding self, same-root,
  candidate re-hashed, `path + ".link"` then move, lines 17-71) backed by
  `GameFileDatabase` (SQLite `GameFile.db` in the configured folder, line 39); no
  chunk-level hardlinking ([Starward@ae5fcf9…:65](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Step/ChunkStepBase.cs#L65), [Starward@ae5fcf9…:73](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Step/ChunkStepBase.cs#L73), [Starward@ae5fcf9…:13](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Service/HardLinkService.cs#L13)).
- Peak transient per file ≈ `old file + new .tmp` while that file is processed; files are
  processed in parallel. No whole-game duplicate.
- **Starward-handling cleanup (named steps, never a general orphan sweep)** —
  `DeprecatedFileStep` (lines 22-64) fetches the deprecated config and, unless it is
  null (`SkipStep`, lines 25-29), deletes each `DeprecatedFiles[].Name` joined under
  the install path, warning and continuing per file (lines 43-58). Source:
  `GET getGameDeprecatedFileConfigs`, node `deprecated_file_configs`, via
  `HoYoPlayClient.cs` line 214 (the channel-carrying call, §1). `ConfigIniStep`
  then **unconditionally sweeps `*.tmp` and `*_tmp` tree-wide** in its
  `CleanTempFiles` (lines 32-56, patterns at line 35) before writing `config.ini`
  (lines 25-27). The runner adds `ConfigIniStep` for every non-PreMerge operation
  **including Predownload** (line 358), while `DeprecatedFileStep` is added only
  when the operation is not Predownload (lines 351-356) — the predownload gating
  is the reverse of the previous pin's. Update-patch additionally deletes consumed
  diffs/sources and per-`DeleteTags[localVersion]` files (§1, §2). `PrepareStep`
  itself deletes nothing (attributes sweep only, lines 40-44), but `PreMergeStep`
  replaces it for PreMerge operations (runner lines 271-278) and does delete — in
  its **staging clone**, not the installed source tree: outdated staging files
  (`DeleteOutdatedFiles`, lines 598-652) and patch originals
  (`DeleteOriginalFile`, lines 656-668, called at line 363)
  ([Starward@ae5fcf9…:22](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Step/DeprecatedFileStep.cs#L22), [Starward@ae5fcf9…:32](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Step/ConfigIniStep.cs#L32), [Starward@ae5fcf9…:40](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Step/PrepareStep.cs#L40), [Starward@ae5fcf9…:598](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Step/PreMergeStep.cs#L598)).
- **Does NOT purge unknown extra files** (only the deprecated list above; unselected
  audio is never cleaned by a sweep). `res_category_dir`
  (`{"category":"...","is_delete":true}`) and `blacklist_dir` (`{"fileName":"..."}`) only
  *exclude* entries from the download work list: the blacklist is applied in
  `GetSophonChunkItemsAsync`/`GetSophonPatchItemsAsync` (`GameResourceService.cs`
  lines 233, 256) and the res-category ignore set is consumed by the category
  filter (§1); they are never deleted. The blacklist source is `blacklist_dir`
  gated on `EnableResourceBlacklist` plus a hardcoded hk4e `CutsceneBlockList.jsonl`
  (`GameConfigService.GetIgnoreFileNamesAsync` lines 242-295; the `GameResCutDir`
  block at lines 278-293 is commented out) — girpr reads only `blacklist_dir`, so
  the cutscene list and the local-res move below are not adopted. Audio
  `cache→res` move (`StepBase.MoveCachedResourceAsync` lines 110-127: both dirs
  configured → recursive `File.Move(..., overwrite: true)` cache→res, lines
  161-174; the local-res branch at lines 129-157 is present upstream and not
  adopted by girpr) and the `config.ini` bump
  (`GameConfigService.SetGameConfigIniAsync` lines 75-98) are moves/rewrites, not purges ([Starward@ae5fcf9…:242](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/GameConfigService.cs#L242), [Starward@ae5fcf9…:110](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Step/StepBase.cs#L110), [Starward@ae5fcf9…:75](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/GameConfigService.cs#L75)).
  `config.ini` provenance upstream: `GameInstallRunner.PrepareContextAsync` forces
  `channel`/`sub_channel` from the launcher config and `game_biz` from the game id
  on the read-back config (lines 170-173 of `GameInstallRunner.cs`; the values are
  the `LauncherConfigModel` defaults — miHoYo `1/1`, HoYoverse `1/0`, BiliGI `14/0` —
  lines 223-227 of `src/Starward/Features/GameSelector/LauncherConfigModel.cs` in
  the same checkout); `cps` is passthrough-only (parsed at `GameConfigService.cs`
  line 56, written only when non-empty at line 88, never assigned by the runner);
  `sdk_version` is omitted when empty (line 91) unless `GameChannelSdkStep`
  overwrites it after SDK extraction (`GameChannelSdkStep.cs` line 105); and the
  writer flattens to a single `[General]` (line 78), dumping non-property settings
  first (lines 79-85). Girpr deliberately differs on the last point: the
  section-preserving rewrite girpr adopts is Collapse's: its `SaveInner` enumerates sections in stored order ([Collapse@15fdeb1…:137](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/Hi3Helper.Core/Data/IniFile.cs#L137)), its default `[General]` section holds an empty `sdk_version` and no `game_biz` ([Collapse@15fdeb1…:55](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/GameManagement/Versioning/GameVersionBase.IniConfig.cs#L55)), and the SDK version it writes is `plugin_sdk_version` ([Collapse@15fdeb1…:360](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/GameManagement/Versioning/GameVersionBase.IniConfig.cs#L360)).

Collapse (`Hi3Helper.Sophon/*`, `InstallManagerBase.Sophon*.cs`, `GenshinInstall.cs:GetUnusedFileInfoList`):
- Quota gate `EnsureDiskSpaceSufficiencyAsync` (volume free space + dialog) — UI-oriented, skip for CLI ([Collapse@15fdeb1…:1042](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/InstallManagement/Base/InstallManagerBase.Sophon.cs#L1042)).
- **Writes in place for its plain-HTTP repair path** (`Hi3Helper.Http/DownloadClient.cs` opens
  the final path directly, and `Hi3Helper.Http/ChunkSession.cs` deletes before writing when
  `overwrite` is on — the default, `CollapseLauncher/Classes/Interfaces/Class/ProgressBase.cs`).
  "Write the broken file where it lies" is therefore a shipped launcher behaviour, not an
  invention: the chunk path below is the one that stages ([Collapse@15fdeb1…:236](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/Hi3Helper.Http/DownloadClient.cs#L236), [Collapse@15fdeb1…:71](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/Hi3Helper.Http/ChunkSession.cs#L71), [Collapse@15fdeb1…:1317](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/Interfaces/Class/ProgressBase.cs#L1317)).
- Temps: `*_tempSophon`, `*_tempUpdate`, `*.temp`, plus retained `GamePath/chunk_collapse/` (preload
  compressed blobs + `.verified` + `preload.verified` flag) and `GamePath/ldiff/` (patch blobs),
  plus `%LocalLow%/_sophonMetadataCache/` manifests. Preload phase downloads compressed blobs **before**
  apply (extra transient ≈ compressed delta retained alongside game), then apply writes `_tempUpdate`
  alongside the original → `Move`. Patch path holds `ldiff/{PatchName}` + `target.temp` + old file ([Collapse@15fdeb1…:246](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/Hi3Helper.Sophon/SophonPatchAsset.Update.cs#L246), [Collapse@15fdeb1…:48](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/InstallManagement/Base/InstallManagerBase.Sophon.cs#L48), [Collapse@15fdeb1…:367](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/InstallManagement/Base/InstallManagerBase.Sophon.cs#L367)).
- Streaming: `PerformWriteStreamThreadAsync` (`ResponseHeadersRead` + zstd stream, `MD5.TransformBlock`
  on the fly, pooled buffers, a bounded per-chunk `Parallel.ForEachAsync`, `FileStream.Lock`
  disabled via `NOSTREAMLOCK`), a timeout/retry, speed limiter ([Collapse@15fdeb1…:461](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/Hi3Helper.Sophon/SophonAsset.Download.cs#L461), [Collapse@15fdeb1…:555](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/Hi3Helper.Sophon/SophonAsset.Download.cs#L555)).
- Deletion comes in **distinct Collapse-handling mechanisms** (do not conflate with Starward's
  post-task sweep above):
  - (a) **Manual orphan purge** — `GenshinInstall.GetUnusedFileInfoList` override
    (`CollapseLauncher/Classes/InstallManagement/Genshin/GenshinInstall.cs`), triggered only by
    user cleanup UI (`XAMLs/MainApp/Pages/HomePage.xaml.cs:CleanupFilesButton_Click` →
    `XAMLs/MainApp/MainPage.Navigation.cs:RunInteractiveFileCleanupAsync` → `CleanUpGameFiles()`
    → `InstallManagerBase.PkgVersion.cs`), never auto before/after repair. Expected set =
    `Repair.ResetAndFetchAssets()` union (Sophon fake-`pkg_version` via
    `GenshinInstall.PkgVersion.cs` + dispatcher persistent via `Fetch.Persistent.cs` +
    plugin/SDK/WPF zip entries via `SimpleZipArchiveReader`), diffed against full
    `EnumerateFiles("*", AllDirectories)`. Protected: server `FilesCleanupIgnoreList` regexes
    (`PresetConfig.cs`, normally `[]` for GI — `GenshinInstall.cs` sets none) ([Collapse@15fdeb1…:97](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/Helper/Metadata/PresetConfig.cs#L97)) matched
    against `RelativePath` via `WhereMatchPattern` (`PatternMatcher.cs`, case-insensitive,
    non-matching kept) **plus** per-line `^Audio_<entry>_pkg_version$` built from
    `..._Data/Persistent/audio_lang_14` (`GenshinInstall.cs`). Note the base-class
    `config.ini/pkg_version/Persistent/ScreenShot` protections (`InstallManagerBase.PkgVersion.cs`)
    do NOT apply to this override (except insofar as those files are in the union) ([Collapse@15fdeb1…:177](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/InstallManagement/Genshin/GenshinInstall.cs#L177), [Collapse@15fdeb1…:185](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/InstallManagement/Genshin/GenshinInstall.cs#L185), [Collapse@15fdeb1…:964](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/XAMLs/MainApp/Pages/HomePage.xaml.cs#L964)).
  - (b) **Repair-time redundant pass** — `Check.cs` → `CheckRedundantFiles` (before the hash loop)
    marks `*deletefiles*` entries plus any file whose name ends in `.diff`, `_tmp` or
    `.hdiff` (`EndsWith` tests at `Check.cs` lines 288-290 — note `_tmp`, not `.tmp`)
    as `Unused`, deleted in `Repair.cs` during `RepairAssetTypeGeneric`
    ([Collapse@15fdeb1…:233](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/RepairManagement/Genshin/Check.cs#L233), [Collapse@15fdeb1…:288](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/RepairManagement/Genshin/Check.cs#L288), [Collapse@15fdeb1…:151](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/RepairManagement/Genshin/Repair.cs#L151)).
- **Files-cleanup scope for this tool (Collapse-handling, no SDK/WPF/dispatcher)**:
  expected set + keeps, else purge: a path in the live chunk-manifest expected
  set or kept by the purge keep rules survives, and everything not kept purges
  into the single `deleted_extra_bytes` counter. The keep rules are stated
  once, in order, by `classify_purge_path_visible` in `src/repair/purge.rs`
  (rule-2 root keeps: `purge::keep_set` there), with the timing and `--plan-out`
  consequences in [machine contracts](machine-contracts.md#purge). On a
  plain purge-enabled run (no `--with-persistent`), both placements of every
  row listed in the on-disk mirrors survive too, so mirror-listed hotfix files
  survive a later plain cleanup; a `Persistent/` candidate no readable mirror
  lists still purges, with a warning (§4). `--purge-before` and `--purge-after`
  run this same cleanup; only the timing differs.

## 4. Verdict

**Adopt Starward's `Repair-in-Chunk-mode` as the patching core, plus Collapse's extra-file purge as a
pre/post phase. Specific to GI, minimal API surface = Starward HYP + Sophon chunk only.**

Reasons:
1. Meets the hard constraint: Starward Repair is version-agnostic (latest chunk build + full-file MD5
   verification; corrupt/unknown-version files converge by re-fetching full chunks). It never requires an
   intact source file, unlike hdiff/patch paths which both launchers only use for *update* with fallback.
   Collapse's repair is equally capable but wrapped in version gating + dispatcher/persistent overhead.
2. Lowest disk usage during patching (**girpr's design, not new-Starward parity** — at
   this pin new-Starward repair is `.tmp`-then-move with no same-file salvage, §2):
   write the broken file **where it lies** — only the bytes that are wrong, at the
   offsets they belong at — plus same-file local-chunk slice reuse (verified) and a
   whole-file MD5 gate; no retained `chunk_collapse/` preload store, no `ldiff/` store,
   no manifest cache inside the game dir, no multi-GB zip staging, and no per-file
   `.tmp` beside the file being repaired in the default mode. Peak transient is the
   file's *growth*, not its size, and the chunk path's `*.tmp` staging is available
   as a mode for an install that wants the target left untouched. The in-place write
   is the shape Collapse's plain-HTTP repair path ships (§3); the same-file salvage
   and local-build dedup are girpr choices carried from the previous pin (§2 S2
   note). Collapse's preload-then-apply and patch-blob retention use strictly more
   transient space.
3. Smallest implementation: HYP `getGameBranches` → `getBuild(latest)` [+ `getBuild(local)`
   for girpr's same-file dedup — a girpr choice, §2 S2 note] → manifest
   download/verify/parse → per-file repair → **execute-half stale sweep and
   post-phase** (the `getGameDeprecatedFileConfigs`/patch-build stale-file deletion before
   `--purge-before`, then the audio cache→res move and `config.ini` bump).
   No hdiff/7z pipeline, no SDK/WPF/plugin zips, no speed limiter, and no quota dialog. The
   dispatcher (`res_versions`/`data_versions`) and persistent revisions are a separate opt-in
   tier (`--with-persistent`, §6); the default path stays the small one described here.
4. Collapse contributes the one thing Starward lacks: full extra-file purge by set-difference
   (**Collapse-handling**, `GetUnusedFileInfoList` parity scoped to v1 — no SDK/WPF/dispatcher union).
   Cheap to implement, big low-disk win before/after patching, and directly replicates the user's
   current two-launcher workflow in one tool.

The resulting tool:
- Runs the same files-cleanup before or after (`--purge-before` / `--purge-after`);
  dry-run lists bytes. Expected set + keeps, else purge — keep membership is
  stated once by `classify_purge_path_visible` in `src/repair/purge.rs` (see
  §3 and [machine contracts](machine-contracts.md#purge)).
- Bounds file parallelism (`--jobs`); inside a file the ordered and overlapping tiers stay
  sequential while the disjoint staged tier overlaps up to `--chunk-window` chunk fetches
  ([repair chunk spec](repair-chunk-spec.md) §Step 6; the flag default is owned by `--help`).
- Does not download SDK/WPF/plugin content. Dispatcher persistent files are an opt-in
  tier (`--with-persistent`, §6). Audio cache→res moves run whenever the game config
  names distinct dirs (Starward parity).
- Emits structured logs and exit codes for automation, provides `--check-only`, and is
  resume-safe (intact files are skipped by size+MD5).

## 5. File / API reference (for implementers)

This is a file index, not a second set of behavioural claims: every claim above is tied to its
source under the citation rules named above, and every path below exists in the pinned checkout
those rules name.

Starward: `src/Starward.Core/HoYoPlay/{HoYoPlayClient.cs,GameId.cs,LauncherId.cs,LauncherConfig.cs,
GameBranch.cs,GameSophonChunkBuild.cs,GameSophonPatchBuild.cs,GamePackage.cs,GameConfig.cs,
GameDeprecatedFile.cs,GameScanInfo.cs}`,
`src/Starward.GameInstall/{GameConfigService.cs (config.ini, matched categories, ignore/blacklist),
GameResourceService.cs (manifest selection, chunk/patch items),HoYoPlayService.cs (cached wrappers,
decompressed manifest cache),GameInstallRunner.cs (step list, context forcing, uninstall),
GameFileDatabase.cs,Sophon.proto,GameInstallContext.cs,GameInstallOperation.cs,GameInstallRequest.cs,
UninstallGameRequest.cs,Helper.cs,FileMD5FailedException.cs,
Model/{GameConfigIni.cs,DiffMap.cs,PkgVersionItem.cs,…}.cs,
Service/{HashService.cs,FileSliceStream.cs,HardLinkService.cs,DownloadService.cs}.cs,
Step/{ChunkRepairStep.cs,ChunkUpdateStep.cs,ChunkStepBase.cs,DeprecatedFileStep.cs,ConfigIniStep.cs,
PrepareStep.cs,PreMergeStep.cs,StepBase.cs,…}.cs,
HotUpdate/{GenshinHotUpdateStep.cs,GenshinHotUpdateService.cs,…}.cs}`.
Deleted from the GameInstall project at this pin (successors above): `GamePackageService.cs`,
`GameInstallHelper.cs`, `GameInstallFile.cs`, `GameInstallDownloadMode.cs`, `GameUninstallService.cs`
(uninstall logic now lives in `GameInstallRunner.UninstallGameAsync` taking an
`UninstallGameRequest`), and the former RPC `GameInstallService.cs` — that filename
survives only in the UI project (`src/Starward/Features/GameInstall/GameInstallService.cs`).
Libs (`Starward.GameInstall.csproj` lines 13-26): `Dapper` + `Microsoft.Data.Sqlite` (the
hardlink database), `Polly` (retry — keep retry, drop grpc), `Google.Protobuf` +
`Grpc.Core.Api`/`Grpc.Tools`, `Starward.HPatch`, `Starward.SharpSevenZip`,
`Vanara.PInvoke.Kernel32` (hardlink), `ZiggyCreatures.FusionCache`. There is no
`ZstdSharp.Port`: zstd decompression is `System.IO.Compression.ZstandardStream` (§1).
Collapse: `Hi3Helper.Sophon/{SophonManifest.cs,SophonUpdate.cs,SophonPatch*.cs,SophonAsset.{Download,
Update,Diff}.cs,Structs/Sophon*.cs,Helper/{Extension,ChunkStream}.cs,Protos/*.proto}`,
`CollapseLauncher/Classes/{RepairManagement/{Genshin/{Fetch.cs,Fetch.Persistent.cs,Check.cs,Repair.cs,
GenshinRepair.cs},BSDiff.cs},InstallManagement/{Genshin/{GenshinInstall.cs,GenshinInstall.PkgVersion.cs},
Base/InstallManagerBase*.cs},Helper/Metadata/PresetConfig.cs}`. Libs: `Google.Protobuf`,
`Hi3Helper.ZstdNet`, `SharpHPatchZ`, `System.IO.Hashing` (xxh64 — not needed; MD5 suffices),
`Hi3Helper.{Http,EncTool,Win32,SimpleZipArchiveReader}`.

---

## 6. Persistent-directory update

GI has a launcher content path and an in-game hot-patch path. The launcher path (§1–§5) installs chunked files
under `*_Data/StreamingAssets/` and tracks them with `config.ini` and
`pkg_version`. The in-game hot-patch path reads the dispatcher
(`query_cur_region`) and keeps full replacement files plus verification state
under `*_Data/Persistent/`:

- `res_versions_persist`, `data_versions_persist` and
  `silence_data_versions_persist` — the game's hotfix asset databases, mirrored
  byte-for-byte from the dispatcher manifests ([Collapse@15fdeb1…:83](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.Persistent.cs#L83));
- `base_res_version_hash` — lowercase-hex MD5 of
  `StreamingAssets/res_versions_streaming`, the base-install marker ([Collapse@15fdeb1…:266](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.cs#L266));
- `res_revision`, `res_revision_eternal`, `data_revision`, `silence_revision`,
  `audio_revision`, `ChannelName`, `ScriptVersion` and `PatchDone` — plain-text
  revision values (no trailing newline) describing the installed hotfix set ([Collapse@15fdeb1…:277](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.cs#L277)).

Slimmer's live-vs-local comparison treats local state as current only when both
halves of the R pair agree with the dispatcher's current number; a missing or
stale marker reads as not current there ([GenshinSlimmer@f008c64…:1036](https://github.com/dnullptr/GenshinSlimmer/blob/f008c6467b0e6fc09ae62a15d59b7eabc85d77d8/GenshinSlimmer.ps1#L1036)). Hotfix bytes are served as full files over HTTP; they are not in any
Sophon chunk manifest, so the chunk repair path cannot repair them. Collapse
writes both halves in its repair routine ([Collapse@15fdeb1…:277](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.cs#L277)),
and Starward **also writes them** — in its hk4e HotUpdate operation only (runner
lines 291-293 of `GameInstallRunner.cs`), not in chunk repair/update:
`GenshinHotUpdateStep.WritePersistentFilesAsync`
(`src/Starward.GameInstall/HotUpdate/GenshinHotUpdateStep.cs`, from line 107) writes
`base_res_version_hash` (line 154), `ChannelName` (`CNRELWin`/`OSRELWin`, line 155),
`ScriptVersion` (line 156), `DownloadPref` (line 157) and `PatchDone` when a patch
node matches (lines 163-165) under `<game>_Data/Persistent`; its `PostAsync`
(lines 394-411) writes `res_revision`, `res_revision_eternal`, `audio_revision`,
`data_revision` and `silence_revision` (lines 401-405) and sweeps `*.tmp` under
`Persistent` (lines 407-410). The reader side mirrors this in
`GenshinHotUpdateService.Check*Async` (`CheckUpdateAsync` line 33;
`CheckChannelNameAndScriptVersionAsync` :102, `CheckBaseResVersionHashAsync` :123,
`CheckDownloadPrefAsync` :143, `CheckPatchDoneAsync` :187,
`CheckRevisionAsync` :212; `res_revision_eternal` is written but never checked
there) ([Starward@ae5fcf9…:154](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/HotUpdate/GenshinHotUpdateStep.cs#L154), [Starward@ae5fcf9…:401](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/HotUpdate/GenshinHotUpdateStep.cs#L401), [Starward@ae5fcf9…:33](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/HotUpdate/GenshinHotUpdateService.cs#L33)).
This reverses the previous pin's position recorded in §2/§3 of the frozen archive
(see [`docs/archive/README.md`](../archive/README.md), forwarding notes); girpr's
own persistent handling below is unchanged by the correction (doc-only).

`girpr` maintains this state under `--with-persistent`. The default repair makes no
dispatcher or persistent request and writes no markers. The reference evidence above —
that both launchers write the marker halves, the marker names, and the key/seed source — is what the
design is built on; the implementation design, phase order and flag-only report keys are
owned by [`docs/girpr/rust-implementation.md`](rust-implementation.md#7-persistent-directory-update---with-persistent) §7; flag spellings and
defaults are owned by `--help`, and exit/`SUMMARY` semantics by
[machine contracts](machine-contracts.md). In short, with the flag the dispatcher is queried with
`meta.latest` for the selected `--biz`, its descriptors' manifests are mirrored after a
size+MD5 gate, and rows are placed by suffix and base-manifest MD5 comparison before a
full-file, gated, atomic publish. The prerequisites, stranded-AV relocation, scope and
ceiling rules, and the marker publication order are specified in [`docs/girpr/rust-implementation.md` §7.3](rust-implementation.md#73-phase-integration); the
verification-state files are kept by the purge on every run, flag or no flag. The repair
core, exit codes and record stream stay as described above; the flag adds no new exit code.
