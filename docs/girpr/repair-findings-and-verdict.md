# Repair findings & verdict - Low-disk GI repair/patch (Starward vs Collapse)

Scope: GI only (`hk4e_cn` / `hk4e_global` / `hk4e_bilibili`), Rust tool, automation-friendly
(no UI), minimize disk usage before / during / after patching. Repair-capable: local files may be
corrupt or any older version; after the run the game must be at the current live version.

This file owns the launcher evidence and the verdict; the language-agnostic algorithm is
the [repair chunk spec](repair-chunk-spec.md) and the Rust implementation is
[`docs/03-repair-rust-implementation-plan.md`](../03-repair-rust-implementation-plan.md). `--help` owns flag spellings and
defaults and [machine contracts](machine-contracts.md) owns the exit/`SUMMARY`
contract; this series points there rather than repeating them.

## Reference projects (`reference-projects/`)

The checkouts under `reference-projects/` are read-only references for this design; no product code
imports them. Each one covers a different part of the GI update/repair mechanism:

- `reference-projects/Starward` — reference for HYP metadata discovery, Sophon chunk manifests and
  the version-agnostic repair core this tool ports (§1, §4).
- `reference-projects/Collapse` — reference for the extra-file purge and the dispatcher/persistent
  manifest handling that Starward lacks (§1, §3; see also §6).
- `reference-projects/GenshinSlimmer` — reference for the persistent files and revision markers the
  game client writes (§6) ([GenshinSlimmer@f008c64…:1004](https://github.com/dnullptr/GenshinSlimmer/blob/f008c6467b0e6fc09ae62a15d59b7eabc85d77d8/GenshinSlimmer.ps1#L1004)).
- `reference-projects/GI-Live-Hotfix-Downloader` — reference for fetching the persistent hotfix file
  set from a configured CDN by live version/revision; the revisions it uses come from query-region
  information obtained elsewhere, so this checkout does not query the dispatcher itself (§6) ([GI-Live-Hotfix-Downloader@4e09a46…:38](https://github.com/GesthosNetwork/GI-Live-Hotfix-Downloader/blob/4e09a46fafac78da9937cd2631b478a4a5995937/FetchRel/Fetcher.cs#L38)).
- `reference-projects/CollapseLauncher-ReleaseRepo` — reference for the Collapse release metadata
  (`metadata/v3/stable/config_master.json`, `stamp.json` and the per-biz presets) whose master key
  and seed the dispatcher query unwraps (§6) ([CollapseLauncher-ReleaseRepo@862de49…:2](https://github.com/CollapseLauncher/CollapseLauncher-ReleaseRepo/blob/862de49744c5c3c4120fc932cf7260383b8b7c54/metadata/v3/stable/config_master.json#L2), [CollapseLauncher-ReleaseRepo@862de49…:67](https://github.com/CollapseLauncher/CollapseLauncher-ReleaseRepo/blob/862de49744c5c3c4120fc932cf7260383b8b7c54/metadata/v3/stable/stamp.json#L67), [Collapse@b4a3805…:43](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/Helper/Metadata/MetadataHelper.GameConfig.cs#L43), [Collapse@b4a3805…:304](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.cs#L304)).

**Citation rules.** Reference-project evidence claims and this repository's own code follow the
two conventions owned by [`docs/README.md`](../README.md) ("Citing code"): pinned hash, line and
GitHub link for reference projects; symbol plus targeted lookup, never line numbers, for own code.
This series does not restate them. The submodules are not updated here, so a path such as
`src/Starward.RPC/GameInstall/` describes the pinned checkout only, and no claim in this series
should be read as an upstream-head claim.

## 1. How each launcher discovers the file list

### Starward (`reference-projects/Starward`)

- Local version: `src/Starward.RPC/GameInstall/GamePackageService.cs:GetLocalGameVersionAsync`
  reads `config.ini` (`game_version=` regex, last match). Missing file = install ([Starward@df8ae07…:47](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GamePackageService.cs#L47)).
- Metadata API: `src/Starward.Core/HoYoPlay/HoYoPlayClient.cs` — `BuildUrl` builds the HYP
  URLs; the Sophon `getBuild`/`getPatchBuild` URLs are built in the same file by
  `GetGameChunkBuildAsync` / `GetGameSophonChunkBuildAsync` / `GetGameSophonPatchBuildAsync` ([Starward@df8ae07…:88](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L88), [Starward@df8ae07…:565](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L565)).
  - CN host `https://hyp-api.mihoyo.com/hyp/hyp-connect/api/{api}?launcher_id=...&language=...`,
    global `https://sg-hyp-api.hoyoverse.com/...`. Launcher IDs
    (`src/Starward.Core/HoYoPlay/LauncherId.cs`): CN `jGHBHlcOq1`, global `VYTpXlbWo8`,
    bili-GI `umfgRO5gh5`. Game IDs (`GameId.cs`): `hk4e_cn=1Z8W5NHUQb`,
    `hk4e_global=gopR6Cufr3`, `hk4e_bilibili=T2S0Gz4Dr2` ([Starward@df8ae07…:93](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L93), [Starward@df8ae07…:10](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.Core/HoYoPlay/LauncherId.cs#L10), [Starward@df8ae07…:31](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.Core/HoYoPlay/GameId.cs#L31)).
    In `girpr` the host/id table is owned by `crates/model/src/region.rs`
    (`Host::hyp_base` / `Host::sophon_base`, `Region::endpoints`) and endpoint names are
    assembled by `app/fetch/src/hyp.rs` (`HypClient::hyp_url`); these literals mirror those
    constants and change only with the code.
  - Used endpoints: `getGameConfigs` (exe name, audio scan/cache/res dirs, `default_download_mode`,
    `res_category_dir`, `blacklist_dir`, flags), `getGameBranches` (branch/package_id/password/tag/
    diff_tags), `getGameDeprecatedFileConfigs` (delete list), plus `getGamePackages` (legacy zip fallback),
    `getGameChannelSDKs`, `getWPFPackages`, `getGameScanInfo` (detection only) ([Starward HoYoPlayClient@df8ae07…:382](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L382), […:483](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L483), […:306](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L306), […:178](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L178), […:230](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L230), […:627](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L627), […:433](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L433)).
- Sophon chunk API: `GET getBuild?branch=&package_id=&password=[&tag=]` →
  `GameSophonChunkBuild{build_id,tag,manifests[]}` (`GameSophonChunkBuild.cs`).
  Each manifest: `category_id/category_name/matching_field` (`game`, `zh-cn|en-us|ja-jp|ko-kr|mini-*`),
  `manifest{id,checksum,compressed_size,uncompressed_size}`, `chunk_download{url_prefix,...}`,
  `manifest_download{...}`. Patch variant: `POST getPatchBuild` (diff manifests, `DeleteTag`s) ([Starward@df8ae07…:611](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L611), [Starward@df8ae07…:39](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.Core/HoYoPlay/GameSophonChunkBuild.cs#L39)).
- Manifest fetch (`GamePackageService.cs:EnsureSophonManifestFileAsync`): cache under app cache
  `game/{manifest.id}`, zstd-decompress (`ZstdSharp`), verify decompressed **MD5 == checksum**,
  else re-download `GET {UrlPrefix}/{id}` ([Starward@df8ae07…:822](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GamePackageService.cs#L822)). Parse protobuf per `src/Starward.RPC/GameInstall/Sophon.proto`:
  `SophonChunkManifest{chuncks: SophonChunkFile{file,chunks,is_folder,size,md5}}`
  (the repeated field is upstream's `chuncks`, kept verbatim in the local wire type),
  `SophonChunk{id,uncompressed_md5,offset,compressed_size,uncompressed_size,unknown_field6:int64=6,compressed_md5=7}`
  (the pinned upstream proto calls tag 6 `unknown`; the local wire type freezes that name as
  `unknown_field6` — see the pinned `Sophon.proto` and `crates/proto/src/lib.rs`. Keep tag 7 for
  `compressed_md5` or protobuf misparses) ([Starward@df8ae07…:9](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/Sophon.proto#L9), [Starward@df8ae07…:28](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/Sophon.proto#L28)).
  Chunk bytes URL = `ChunkDownload.UrlPrefix/{chunk.id}`.
- Manifest filtering: skip `matching_field` listed in `res_category_dir` file
  (`{"category":"...","is_delete":true}` lines), skip all `*-??` audio fields then re-add only selected
  `AudioLanguage`s. Same for patch manifests (`GetAvailableGameSophonChunkManifests`,
  `GetAvaliableGameSophonPatchManifests`) ([Starward@df8ae07…:742](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GamePackageService.cs#L742), [Starward@df8ae07…:773](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GamePackageService.cs#L773)).
- Legacy fallback (`res_list_url` + `pkg_version` / `Audio_*_pkg_version` NDJSON
  `{remoteName,md5,fileSize}`) only if download mode is `FILE` or `getBuild` returns -202 ([Starward@df8ae07…:197](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GamePackageService.cs#L197), [Starward@df8ae07…:957](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GamePackageService.cs#L957)).
  This is the launcher's behaviour; `girpr` has no legacy path ([repair chunk spec](repair-chunk-spec.md) §5).

### Collapse (`reference-projects/Collapse`)

Core lib `Hi3Helper.Sophon/` + glue `CollapseLauncher/Classes/{RepairManagement/Genshin,InstallManagement/Genshin}`.
- Same Sophon primitives, different shape: `Structs/SophonChunksBranch.cs:CreateSophonChunkManifestInfoPair`
  (`GET {BranchUrl}[&tag=]` → build JSON → pick `matchingField`), `SophonManifest.cs:EnumerateAsync`
  (`GET {ManifestBaseUrl}/{ManifestId}`, zstd + `Google.Protobuf` parse of `Protos/SophonManifestProto.proto`,
  cached in `%LocalLow%/CollapseLauncher/_sophonMetadataCache/manifest_{xxh64}`) ([Collapse@b4a3805…:505](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/Hi3Helper.Sophon/Helper/Extension.cs#L505)),
  `Helper/Extension.cs:GetChunkAndIfAltAsync` (`GET {ChunksBaseUrl}/{ChunkName}` + alt fallback) ([Collapse@b4a3805…:68](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/Hi3Helper.Sophon/Structs/SophonChunksBranch.cs#L68), [Collapse@b4a3805…:104](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/Hi3Helper.Sophon/SophonManifest.cs#L104), [Collapse@b4a3805…:442](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/Hi3Helper.Sophon/Helper/Extension.cs#L442)).
  Repair/download chunk identity is MD5-only (`ChunkDecompressedHashMd5`); `xxh64` parsed from the
  chunk name is only a preload/diff-staging resume probe, not the repair hash ([Collapse@b4a3805…:477](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/Hi3Helper.Sophon/SophonAsset.Download.cs#L477), [Collapse@b4a3805…:224](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/Hi3Helper.Sophon/SophonAsset.Diff.cs#L224)).
- GI glue (`RepairManagement/Genshin/Fetch.cs:BuildPrimaryManifest`) fakes the legacy `pkg_version`
  from the Sophon manifest (HYV removed scattered zips in a recent release): `SophonAssetDictRef` map +
  `PkgVersionProperties{remoteName,fileSize,md5}` per asset + per-VO `Audio_*_pkg_version` from
  `audio_lang_14` ([Collapse@b4a3805…:183](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.cs#L183)). `Fetch.Persistent.cs` additionally queries the **game dispatcher**
  (`ClientGameResURL/.../res_versions_external`, `ClientDesignDataURL/.../data_versions`) and can
  override Sophon entries (`IsRequireForcePersistent`) ([Collapse@b4a3805…:82](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.Persistent.cs#L82), [Collapse@b4a3805…:98](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.Persistent.cs#L98), [Collapse@b4a3805…:167](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.Persistent.cs#L167)); writes `..._persist` revisions and updates
  `data_revision/res_revision/.../audio_revision/ChannelName/ScriptVersion/PatchDone` after repair.
  Branch URLs come from `Helper/Metadata/PresetConfig.cs:SophonChunkUrls` after `EnsureReassociated` ([Collapse@b4a3805…:147](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.cs#L147), [Collapse@b4a3805…:455](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/Helper/Metadata/PresetConfig.cs#L455), [Collapse@b4a3805…:138](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/Helper/Metadata/PresetConfig.cs#L138)).
- So Collapse's API surface is strictly larger: HYP-equivalent launcher resource API **plus**
  dispatcher + persistent manifests + `audio_lang_14` + `ctable.dat` handling + plugin/SDK/WPF zip
  enumeration for cleanup.

## 2. Repair vs update, hashing, full vs diff

| | Starward | Collapse |
|---|---|---|
| Repair entry | `GamePackageService.cs:PrepareForInstallOrRepairAsync` → `GameInstallService.cs:ExecuteRepairTaskAsync` (latest chunk build + optional local-version build for dedup) ([Starward@df8ae07…:194](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GamePackageService.cs#L194), [Starward@df8ae07…:640](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GameInstallService.cs#L640)) | `RepairManagement/Genshin/GenshinRepair.cs:CheckRoutine`: `ResetAndFetchAssets→CountAssetIndex→Check→Summarize`; `Repair.cs:RepairAssetTypeGeneric` ([Collapse@b4a3805…:86](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/RepairManagement/Genshin/GenshinRepair.cs#L86), [Collapse@b4a3805…:131](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/RepairManagement/Genshin/Repair.cs#L131)) |
| Update entry | `ExecuteUpdateTaskAsnyc`: Patch build if `localVersion ∈ DiffTags`, else latest+local chunk builds, else legacy package patch/major ([Starward@df8ae07…:253](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GamePackageService.cs#L253)) | `InstallManagerBase.Sophon*.cs`: (A) `SophonPatch` hdiff path `EnumerateUpdateAsync`+`DownloadPatchAsync`+`ApplyPatchUpdateAsync`, (B) `SophonUpdate` chunk-diff fallback `EnumerateUpdateAsync(oldPair,newPair)` + `WriteUpdateAsync` ([Collapse@b4a3805…:398](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/InstallManagement/Base/InstallManagerBase.SophonPatch.cs#L398), [Collapse@b4a3805…:295](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/Hi3Helper.Sophon/SophonUpdate.cs#L295)) |
| Hash | **MD5 (lowercase hex) + size only**. `GameInstallHelper.cs:CheckFileMD5Async` (streamed blocks). File-level skip, per-reused-chunk slice MD5 (`FileSliceStream`), chunk-cache compressed MD5, final `_tmp` MD5; mismatch → delete tmp + throw ([Starward@df8ae07…:121](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GameInstallHelper.cs#L121)) | Size first, then `XxHash64` if `xxh64hash` present else MD5 (`Check.cs:CheckAssetAllType`). Per-chunk decompressed hash verified on the fly during copy/download (`SophonAsset.Download.cs:InnerWriteStreamToAsync`); mismatch → retry from network. `UseFastMethod` can skip hashing (not for us) ([Collapse@b4a3805…:170](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/RepairManagement/Genshin/Check.cs#L170), [Collapse@b4a3805…:185](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/RepairManagement/Genshin/Check.cs#L185)) |
| Full vs diff | **Repair never uses diffs**: every target file verified; missing/corrupt bytes re-fetched as **full chunks** (zstd blobs). Update prefers `Patch` (ldiff blobs + `HPatch.PatchZstandard`) or legacy `hdiffmap.json/hdifffiles.txt/deletefiles.txt` + 7z, falling back to chunk-dedup (only chunks with empty `OriginalFileFullPath` download; rest copied from `OriginalFileFullPath:Offset` after slice-MD5 check) ([Starward@df8ae07…:316](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GameInstallHelper.cs#L316), [Starward@df8ae07…:855](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GameInstallHelper.cs#L855)) | Repair: full-file `WriteToStreamAsync` per broken asset (chunk-parallel, per-chunk resume/skip via `CheckChunkMd5HashAsync`). Update (A) hdiff: needs intact `OriginalFile` (hash-checked, else `PatchMethod=DownloadOver` fallback; retries → force full). Update (B) chunk-diff: joins old+new **server** manifests by `AssetName` and `ChunkDecompressedHashMd5`; `ChunkOldOffset=-1` = download, else copy from old file / staged `chunk_collapse/` blob / network; old-reference bytes are hash-verified after copy with network fallback ([Collapse@b4a3805…:183](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/RepairManagement/Genshin/Repair.cs#L183), [Collapse@b4a3805…:365](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/Hi3Helper.Sophon/SophonAsset.Update.cs#L365)) |
| Version gate | **Repair = Install path: no `DiffTags` check.** Works from any/unknown local version (missing `config.ini` → `localFile=null` → full fetch, still skips already-correct files by MD5). This is the behavior the user relies on ("patch to new version directly") ([Starward@df8ae07…:205](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GamePackageService.cs#L205)) | Update refuses/redirects when local version has no diff entry (`SophonPatchBranch.IsFound=false` → fallback to B). Repair itself is version-agnostic, but the surrounding launcher gates repair on version checks (the user's complaint). Overall flow also depends on dispatcher persistent revisions ([Collapse@b4a3805…:68](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/Hi3Helper.Sophon/Structs/SophonPatchBranch.cs#L68)) |

Both therefore **can** repair corruption (final/full verification + network fallback), but only
Starward's repair path is *unconditionally* version-agnostic by construction.

## 3. Disk-space behavior (the deciding factor)

Starward (`GameInstallHelper.cs`, `GameInstallService.cs:ClearDeprecatedFiles`):
- No sparse files / preallocation (`FileSliceStream.SetLength` throws) ([Starward@df8ae07…:83](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/FileSliceStream.cs#L83)).
- **Temp-then-atomic-move everywhere**: chunk mode writes `FullPath_tmp` (`OpenOrCreate`, resume by
  `Length < Offset+UncompressedSize`), streaming zstd-decompress via `Pipe+DecompressionStream`;
  single/package mode writes `path_tmp` with `Range:` resume; hdiff outputs `target_tmp`; hardlink via
  `*.link`. Verify MD5 → `Move(tmp,final,true)`, else `Delete(tmp)` + rollback. No separate retained
  chunk cache in the common path (only transient `InstallPath/chunk/{id}` reuse probe); no preload blobs ([Starward@df8ae07…:330](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GameInstallHelper.cs#L330), [Starward@df8ae07…:445](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GameInstallHelper.cs#L445)).
- Peak transient per file ≈ `old file + new _tmp` while that file is processed; files are
  processed in parallel. No whole-game duplicate.
- **Starward-handling cleanup (post-task ONLY, never an orphan sweep)** — `ClearDeprecatedFiles`
  runs after Install/Update/Repair (never Predownload), and only when `PredownloadVersion is null`
  does it also sweep `**/*_tmp`, `**/*.hdiff`, dirs `chunk/`, `ldiff/`, `staging/`.
  Otherwise it deletes exactly: downloaded compressed packages + each
  `DeprecatedFileConfig.deprecated_files[].Name` joined under install path (source:
  `GET getGameDeprecatedFileConfigs`, node `deprecated_file_configs`,
  `GamePackageService.cs` via `HoYoPlayClient.cs`) ([Starward@df8ae07…:306](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L306)). Update-patch additionally
  deletes consumed diffs/sources/`hdiffmap.json|hdifffiles.txt|deletefiles.txt`
  (`GameInstallHelper.cs`) and per-`DeleteTags[localVersion]` files
  (`GameInstallService.cs`, populated `GamePackageService.cs`).
  Pre-task does NO deletes (only `SetAttributes(Normal)`) ([Starward@df8ae07…:722](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GameInstallService.cs#L722), [Starward@df8ae07…:235](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GameInstallService.cs#L235)).
- **Does NOT purge unknown extra files** (only the deprecated list; `GameInstallService.cs`
  `// todo celar useless audio` [sic] — unselected audio is never cleaned). `res_category_dir`
  (`{"category":"...","is_delete":true}`) and `blacklist_dir` (`{"fileName":"..."}`) only
  *exclude* entries from the download work list (`GamePackageService.cs` blacklist apply,
  `GamePackageService.cs` res-category read consumed by the `GamePackageService.cs` filter); they are
  never deleted. Audio `cache→res` move (`GameInstallService.cs`, `File.Move`
  overwrite) and `config.ini` bump (`SetGameConfigIniAsync`) are moves/rewrites, not purges ([Starward@df8ae07…:681](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GameInstallService.cs#L681), [Starward@df8ae07…:703](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GamePackageService.cs#L703), [Starward@df8ae07…:130](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GamePackageService.cs#L130), [Starward@df8ae07…:788](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GameInstallService.cs#L788)). The section-preserving rewrite girpr adopts is Collapse's: its `SaveInner` enumerates sections in stored order ([Collapse@b4a3805…:137](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/Hi3Helper.Core/Data/IniFile.cs#L137)), its default `[General]` section holds an empty `sdk_version` and no `game_biz` ([Collapse@b4a3805…:55](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/GameManagement/Versioning/GameVersionBase.IniConfig.cs#L55)), and the SDK version it writes is `plugin_sdk_version` ([Collapse@b4a3805…:300](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/GameManagement/Versioning/GameVersionBase.IniConfig.cs#L300)).

Collapse (`Hi3Helper.Sophon/*`, `InstallManagerBase.Sophon*.cs`, `GenshinInstall.cs:GetUnusedFileInfoList`):
- Quota gate `EnsureDiskSpaceSufficiencyAsync` (volume free space + dialog) — UI-oriented, skip for CLI ([Collapse@b4a3805…:1033](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/InstallManagement/Base/InstallManagerBase.Sophon.cs#L1033)).
- **Writes in place for its plain-HTTP repair path** (`Hi3Helper.Http/DownloadClient.cs` opens
  the final path directly, and `Hi3Helper.Http/ChunkSession.cs` deletes before writing when
  `overwrite` is on — the default, `CollapseLauncher/Classes/Interfaces/Class/ProgressBase.cs`).
  "Write the broken file where it lies" is therefore a shipped launcher behaviour, not an
  invention: the chunk path below is the one that stages ([Collapse@b4a3805…:236](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/Hi3Helper.Http/DownloadClient.cs#L236), [Collapse@b4a3805…:71](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/Hi3Helper.Http/ChunkSession.cs#L71), [Collapse@b4a3805…:1317](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/Interfaces/Class/ProgressBase.cs#L1317)).
- Temps: `*_tempSophon`, `*_tempUpdate`, `*.temp`, plus retained `GamePath/chunk_collapse/` (preload
  compressed blobs + `.verified` + `preload.verified` flag) and `GamePath/ldiff/` (patch blobs),
  plus `%LocalLow%/_sophonMetadataCache/` manifests. Preload phase downloads compressed blobs **before**
  apply (extra transient ≈ compressed delta retained alongside game), then apply writes `_tempUpdate`
  alongside the original → `Move`. Patch path holds `ldiff/{PatchName}` + `target.temp` + old file ([Collapse@b4a3805…:246](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/Hi3Helper.Sophon/SophonPatchAsset.Update.cs#L246), [Collapse@b4a3805…:47](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/InstallManagement/Base/InstallManagerBase.Sophon.cs#L47), [Collapse@b4a3805…:367](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/InstallManagement/Base/InstallManagerBase.Sophon.cs#L367)).
- Streaming: `PerformWriteStreamThreadAsync` (`ResponseHeadersRead` + zstd stream, `MD5.TransformBlock`
  on the fly, pooled buffers, a bounded per-chunk `Parallel.ForEachAsync`, `FileStream.Lock`
  disabled via `NOSTREAMLOCK`), a timeout/retry, speed limiter ([Collapse@b4a3805…:461](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/Hi3Helper.Sophon/SophonAsset.Download.cs#L461), [Collapse@b4a3805…:555](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/Hi3Helper.Sophon/SophonAsset.Download.cs#L555)).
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
    (`PresetConfig.cs`, normally `[]` for GI — `GenshinInstall.cs` sets none) ([Collapse@b4a3805…:92](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/Helper/Metadata/PresetConfig.cs#L92)) matched
    against `RelativePath` via `WhereMatchPattern` (`PatternMatcher.cs`, case-insensitive,
    non-matching kept) **plus** per-line `^Audio_<entry>_pkg_version$` built from
    `..._Data/Persistent/audio_lang_14` (`GenshinInstall.cs`). Note the base-class
    `config.ini/pkg_version/Persistent/ScreenShot` protections (`InstallManagerBase.PkgVersion.cs`)
    do NOT apply to this override (except insofar as those files are in the union) ([Collapse@b4a3805…:177](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/InstallManagement/Genshin/GenshinInstall.cs#L177), [Collapse@b4a3805…:185](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/InstallManagement/Genshin/GenshinInstall.cs#L185), [Collapse@b4a3805…:967](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/XAMLs/MainApp/Pages/HomePage.xaml.cs#L967)).
  - (b) **Repair-time redundant pass** — `Check.cs` → `CheckRedundantFiles` (before the hash loop)
    marks `*deletefiles*` entries + `*.diff/*_tmp/*.hdiff` (`Check.cs`) as `Unused`, deleted in
    `Repair.cs` during `RepairAssetTypeGeneric` ([Collapse@b4a3805…:233](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/RepairManagement/Genshin/Check.cs#L233), [Collapse@b4a3805…:151](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/RepairManagement/Genshin/Repair.cs#L151)).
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
2. Lowest disk usage during patching: write the broken file **where it lies** — only the bytes
   that are wrong, at the offsets they belong at — plus local-chunk slice reuse (verified) and
   a whole-file MD5 gate; no retained `chunk_collapse/` preload store, no `ldiff/` store, no
   manifest cache inside the game dir, no multi-GB zip staging, and no per-file `_tmp` beside
   the file being repaired. Peak transient is the file's *growth*, not its size, and the
   chunk path's `*_tmp` staging is available as a mode for an install that wants the target
   left untouched. Collapse's preload-then-apply and patch-blob retention use strictly more
   transient space.
3. Smallest implementation: HYP `getGameBranches` → `getBuild(latest)` [+ `getBuild(local)` for
   dedup] → manifest download/verify/parse → per-file repair → **execute-half stale sweep and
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
  §3), including, on a plain purge-enabled run, both placements of every row
  listed in the on-disk mirrors, so mirror-listed hotfix files survive a later
  plain cleanup; a `Persistent/` candidate no readable mirror lists still
  purges, with a warning.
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

Starward: `src/Starward.Core/HoYoPlay/{HoYoPlayClient.cs,GameId.cs,LauncherId.cs,
GameBranch.cs,GameSophonChunkBuild.cs,GameSophonPatchBuild.cs,GamePackage.cs,GameConfig.cs,
GameDeprecatedFile.cs,GameScanInfo.cs}`, `src/Starward.RPC/GameInstall/{GamePackageService.cs
(discovery/manifests),GameInstallService.cs (orchestration/cleanup/config.ini),GameInstallHelper.cs
(MD5/download/chunk/7z/HPatch),GameInstallFile.cs (chunk↔local mapping),Sophon.proto,DiffMap.cs,
PkgVersionItem.cs,GameInstallContext.cs,GameInstallOperation.cs,GameInstallDownloadMode.cs,
FileSliceStream.cs,GameUninstallService.cs}`. Libs: `Starward.NativeLib` (HPatch/7z — **not needed**
for repair-chunk), `ZstdSharp.Port`, `Vanara.PInvoke.Kernel32` (hardlink — optional), `Grpc+Polly`
(retry — keep retry, drop grpc), `Google.Protobuf`.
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
  byte-for-byte from the dispatcher manifests ([Collapse@b4a3805…:83](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.Persistent.cs#L83));
- `base_res_version_hash` — lowercase-hex MD5 of
  `StreamingAssets/res_versions_streaming`, the base-install marker ([Collapse@b4a3805…:266](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.cs#L266));
- `res_revision`, `res_revision_eternal`, `data_revision`, `silence_revision`,
  `audio_revision`, `ChannelName`, `ScriptVersion` and `PatchDone` — plain-text
  revision values (no trailing newline) describing the installed hotfix set ([Collapse@b4a3805…:277](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.cs#L277)).

Slimmer's live-vs-local comparison treats local state as current only when both
halves of the R pair agree with the dispatcher's current number; a missing or
stale marker reads as not current there ([GenshinSlimmer@f008c64…:1036](https://github.com/dnullptr/GenshinSlimmer/blob/f008c6467b0e6fc09ae62a15d59b7eabc85d77d8/GenshinSlimmer.ps1#L1036)). Hotfix bytes are served as full files over HTTP; they are not in any
Sophon chunk manifest, so the chunk repair path cannot repair them. Collapse
writes both halves in its repair routine; Starward writes neither ([Collapse@b4a3805…:277](https://github.com/CollapseLauncher/Collapse/blob/b4a3805a4af0a9f382f907fb518a5ecb11c13f30/CollapseLauncher/Classes/RepairManagement/Genshin/Fetch.cs#L277)).

`girpr` maintains this state under `--with-persistent`. The default repair makes no
dispatcher or persistent request and writes no markers. The reference evidence above —
which launcher writes both halves, the marker names, and the key/seed source — is what the
design is built on; the implementation design, phase order and flag-only report keys are
owned by [`docs/03-repair-rust-implementation-plan.md`](../03-repair-rust-implementation-plan.md) §7; flag spellings and
defaults are owned by `--help`, and exit/`SUMMARY` semantics by
[machine contracts](machine-contracts.md). In short, with the flag the dispatcher is queried with
`meta.latest` for the selected `--biz`, its descriptors' manifests are mirrored after a
size+MD5 gate, and rows are placed by suffix and base-manifest MD5 comparison before a
full-file, gated, atomic publish. The prerequisites, stranded-AV relocation, scope and
ceiling rules, and the marker publication order are specified in [`docs/03-repair-rust-implementation-plan.md` §7.3](../03-repair-rust-implementation-plan.md); the
verification-state files are kept by the purge on every run, flag or no flag. The repair
core, exit codes and record stream stay as described above; the flag adds no new exit code.
