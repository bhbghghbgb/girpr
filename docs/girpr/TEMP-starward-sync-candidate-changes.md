# TEMP — Starward sync candidate changes (df8ae07b → ae5fcf97)

> **Temporary document.** This is a decision working list for syncing the
> `reference-projects/Starward` pin from
> `df8ae07b5ad4c9c6cb70d288488ce8073ce01478` to
> `ae5fcf9759289d86950ec486cf0daeb9a73616cc`. It is not a living contract:
> once the decisions below are implemented, fold the outcomes into the
> owning living documents (`docs/girpr/repair-findings-and-verdict.md`,
> `docs/girpr/repair-chunk-spec.md`, `docs/girpr/rust-implementation.md`,
> `docs/girpr/machine-contracts.md`) and delete this file. Written
> 2026-12-14 at girpr HEAD `85c9afe3` (branch `update-mode`); verified
> against Starward at `ae5fcf97` via `git show`/`ls-tree`/grep in the
> submodule (no sync performed while preparing this list).
>
> Collapse and CollapseLauncher-ReleaseRepo are out of scope (settled).

Format per item below: (a) what/where (girpr files/symbols + new-Starward
counterpart at ae5fcf97), (b) parity/adopt option, (c) deviate/keep option,
(d) concrete effect and risk, (e) recommendation, (f) DECIDED or OPEN.

## Pending decisions (blockers first)

| # | Item | Decision needed | Blocks | Recommendation | Status |
|---|---|---|---|---|---|
| 1 | 16 (sub) | When branch `categories` is absent/empty: fall back to the old heuristic, or select nothing/fail? | Item 16 implementation; items 4, 8, 9, 32 | Fall back to current heuristic as a documented robustness deviation | OPEN |
| 2 | 24 | Keep girpr repair-time same-file slice salvage (old-Starward behavior), or drop it to match new `ChunkRepairStep` (latest-only, prior-`.tmp` salvage only)? | Items 5, 8, 14 wording; whether repair keeps its local-build fetch | Keep salvage (deliberate deviation from new Starward) | OPEN |
| 3 | 21 | Re-vendor `Sophon.proto` with upstream renames, or keep the vendored names (`chuncks`/`is_folder`/`unknown_field6`) wire-compatibly? | Items 12, 32 (capture fixtures / frozen serde keys) | Keep vendored copy; update header comment only | OPEN |
| 4 | 25 | Adopt new update-time cross-file chunk reuse (`ChunkUpdateStep._oldChunkDict`), or keep girpr same-file only (S2)? | Items 5, 8 final wording if adopted; otherwise nothing | Do not adopt (measured gain ≤0.5pp) | OPEN |
| 5 | 22 | Rename girpr temp suffix `_tmp` → `.tmp` to match new Starward, or keep `_tmp`? | Help fixtures, many repair tests, docs temp-mode wording (items 14, 32) | Keep `_tmp` (new Starward's sweep already covers both patterns) | OPEN |
| 6 | 17 | Stop creating empty `sdk_version=` when missing (new Starward omits); also drop an existing empty line? | `crates/util-ini` tests (item 32) | Adopt omit-when-missing; preserve existing line verbatim if present | OPEN |
| 7 | 23 | MD5-validate resumed temp prefix (new Starward), or keep resume-by-length with final whole-file MD5 gate? | `reuse_slice.rs` comment/tests (item 14) | Keep resume-by-length | OPEN |
| 8 | 27 | Adopt HDD-aware default parallelism (`IsDeviceSeekPenalty`: HDD download=2, patch=1), or keep explicit `--jobs`/`--chunk-window`? | CLI help text, help fixtures, default-jobs tests (item 32) | Keep explicit flags; help already advises HDD sizing | OPEN |
| 9 | 18 | Gain a launcher-config input for channel/sub_channel (new Starward shape), or keep biz-keyed hardcoding? | Item 13 comment wording only | Keep hardcoding (values identical: 1/1, 1/0, 14/0) | OPEN |
| 10 | 26 | Align retries to new Polly 2× whole-file, or keep girpr per-chunk 5-attempt retry? | Sink retry tests (item 32) | Keep per-chunk retry | OPEN |
| 11 | 20 | Widen `config.ini` version read to new-Starward dict semantics (leading-whitespace keys, empty last value shadows), or keep girpr strict line-start/last-non-empty? | `crates/util-ini` read tests (item 32) | Keep strict | OPEN |
| 12 | 19 | Confirm: keep section-preserving `config.ini` rewrite (Collapse parity) instead of new Starward's single-`[General]` flatten; `game_biz` stays forced either way | Item 13 comment wording only | Keep (already-deviated, no new break) | OPEN (confirm) |
| 13 | 30 | Confirm: no code change for deprecated-files channel pair (girpr global 1/0 already matches new Starward) | Item 10 comment only | Keep / no-op | OPEN (confirm) |
| 14 | 31 | Confirm: keep girpr explicit `-202` → `SophonNotFound` mapping instead of new Starward's catch-any-api-exception → `[]` | `hyp.rs` -202 tests (unchanged under keep) | Keep explicit `-202` | OPEN (confirm) |
| 15 | 28 | Confirm out of scope for this sync: hardlink dedup (`HardLinkService`/SQLite DB), `PreMergeStep`, `ChunkPredownloadStep` | Items 6, 7 documented Starward surface | Confirm out of scope (separate feature decision) | OPEN (scope) |
| 16 | 29 | Confirm deferred: local-res cache move (`GameResCutDir`) + hk4e `CutsceneBlockList.jsonl` blacklist source | Items 6, 14 documented Starward surface | Defer as separate small feature | OPEN (scope) |
| 17 | 33 | Optional forwarding note in living `docs/archive/README.md` index pointing §3.4 readers to the findings-docs persistent-marker correction | Nothing | Add only if touching the index anyway | OPEN (optional) |

Decided already (not pending):

| Item | Decision | Status |
|---|---|---|
| 15 | Follow new Starward on `cps`: stop forcing it in girpr's `config.ini` write; preserve existing value, never invent one | DECIDED |
| 16 (core) | Adopt the new manifest-selection rule (`GetMatchedCategoryIds`-style Type/scenario/audio matching) replacing the len-5-or-10 audio heuristic; `--audio` CLI/config kept as is, no new scenario option (scenario internal FULL constant — see item 16 consequences; fallback sub-decision is pending row 1 above) | DECIDED |

Mechanical work (items 1–14, 32, 34, 35) is not re-decided; it follows the
decisions above in the same change set as the pin bump.

## Corrections to earlier analysis (verified against code)

- HEAD at writing is `85c9afe3`, two doc commits past `b61f5acc`:
  `b41548ca` (corrected the `reuse_slice.rs` provenance comment to
  old-Starward same-file salvage) and `85c9afe3` (added the frozen
  `docs/archive/chunk-reuse-cross-file/` record).
- channel/sub_channel in new Starward are **not** server-sourced: they are
  built-in `LauncherConfigModel` defaults (miHoYo 1/1, HoYoverse 1/0,
  Bilibili 14/0; `src/Starward/Features/GameSelector/LauncherConfigModel.cs:223-231`)
  passed via request context (`GameInstallRunner.PrepareContextAsync:171-172`).
  The values equal girpr's hardcoding today.
- Manifest-cache delete+throw happens only on post-download verification
  failure; a cache-hit check failure silently falls through and overwrites
  the cache file (`HoYoPlayService.DownloadManifestWithCacheAsync:504,533-537`).
- `-202` is never retcode-checked in either Starward version; both catch any
  `miHoYoApiException` (old → `null`; new → `[]` in `GameResourceService.cs:145,170`).
  Girpr's explicit `-202` mapping is stricter than both.
- Polly: new = 2 retries, whole-per-file-operation scope (`StepBase.cs:40-49`,
  via `Helper.ForEachAsync`); old was 5 (`GameInstallService.cs:53-55` @df8ae07b).
- The `FileAttributes.Normal` sweep is in `PrepareStep.cs:40-44`, not StepBase.
- Chunk-filter symbol spelling (old): `GetAvailableGameSophonChunkManifests`
  (correct) vs `GetAvaliableGameSophonPatchManifests` (typo, patch only).
- Girpr's deprecated-files global channel pair `1/0` diverged from old
  Starward (1/1 for non-bilibili) but matches new Starward (LauncherConfig pair).
- Proto renames beyond the chunk-file fields: `patches→patch_files`,
  `compress_mode→patch_mode`, `SophonPatchInfo→SophonDiffInfo`,
  `SophonPatch→SophonDiffFile`, namespace
  `Starward.RPC.GameInstall→Starward.GameInstall.Sophon`. All field numbers
  and wire types unchanged.
- Old Starward chunk reuse was same-file only **in effect**: the join is
  within the same-path local manifest entry keyed by `UncompressedMd5`
  (size checked separately), setting `OriginalFileFullPath` to that same
  path (`GameInstallFile.cs:122-125` @df8ae07b; callers pair locals by exact
  `File`). New Starward cross-file reuse is update-only
  (`ChunkUpdateStep._oldChunkDict` by chunk id); new repair has no old-file
  salvage at all. Nothing below describes old Starward as cross-file.
- Confirmed intact at ae5fcf97: `DownloadMode` constants
  (`GameConfig.cs:213-220`, values unchanged — so
  `src/repair/phases/metadata.rs` needs no edit for constants); audio cache
  move (`StepBase.MoveCachedResourceAsync:114-127`); deprecated-file deletion
  (`DeprecatedFileStep.cs:22-64`); `ConfigIniStep.CleanTempFiles` sweeping
  `*.tmp` and `*_tmp` tree-wide (`ConfigIniStep.cs:32-56`); ignore
  source/semantics file (`GetIgnoreMatchingFieldsAsync:305-324`,
  `ResCategoryDir` `is_delete` entries — selection *use* changed, item 16);
  blacklist filenames (`GetIgnoreFileNamesAsync:242-295`, `BlacklistDir`);
  `getBuild`/`getPatchBuild` wire params (item 2); chunk/patch gating on
  `DiffTags` (`ChunkUpdateStep.PrepareAsync:48`).

## A. Submodule pin + living-doc claims

**1. The pin bump itself.** (a) Gitlink `reference-projects/Starward`
df8ae07b → ae5fcf97. No build/runtime code reads the submodule (only
comments in crates). (b) Bump together with items 2–8 and 9–14 in one change
set. (c) n/a. (d) Bumping alone instantly falsifies ~39 citation links in
the findings doc and most code comments (per `docs/README.md`: never cite a
line not read at the pin). (e) Land only as a bundle with the rewrites
below. (f) OPEN (sequencing).

**2. Findings §1: local version, metadata, endpoints**
(`docs/girpr/repair-findings-and-verdict.md:42-64`, plus citation-rules
paragraph L34-36). (a) `GetLocalGameVersionAsync` →
`GameConfigService.GetGameConfigIniAsync` (`GameConfigService.cs:29-71`:
generic `key=value` regex → case-insensitive dict, last wins);
`BuildUrl` → `BuildHypUrl:108` + `BuildSophonUrl:131`;
`GetGameSophonChunkBuildAsync:266` (`GET getBuild?branch=&package_id=&password=`,
`&tag=` only when version non-null), `GetGameSophonPatchBuildAsync:284`
(`POST getPatchBuild`, same query, no body); endpoint lines shift
(227/251/212/186/199/298/238); LauncherId/GameId values unchanged
(`GameId.cs` adds consts only). Girpr counterparts:
`crates/util-ini` `read_game_version`, `app/fetch/src/hyp.rs`
`HypClient::hyp_url`/`sophon_build_url`, `crates/model/src/region.rs`
host/id table. (b) Rewrite to new symbols/lines at ae5fcf97. (c) Keeping old
text is false at the new pin, not an option. (d) Mechanical; also fix the
L35 `src/Starward.RPC/GameInstall/` example path to
`src/Starward.GameInstall/`. (e) Rewrite. (f) OPEN (mechanical).

**3. Findings §1: manifest fetch + proto** (L65-73). (a) Old
`EnsureSophonManifestFileAsync:822` (compressed cache, hit = compressed
length, generic exception on mismatch) → `HoYoPlayService.DownloadManifestWithCacheAsync:500-541`
(**decompressed** cache under `CacheFolder/game/{manifestId}`; hit =
uncompressed size + MD5 checksum `:504`; post-download mismatch deletes +
throws `InvalidDataException` `:533-537`; hit-check failure silently
overwrites). Girpr counterpart: `app/fetch/src/sophon/stream.rs`
`fetch_manifest` (no cache, deliberate S1 — item 9 wording). Proto:
`src/Starward.GameInstall/Sophon.proto` (`chunk_files=1`, `int32 type=3`
with `0x40`=folder, `uint64 unknown=6`; tag 7 `compressed_md5` intact).
(b) Rewrite both bullets. (c) n/a for the Starward description. (d) Keep the
tag-7 misparse warning verbatim in substance. (e) Rewrite. (f) OPEN.

**4. Findings §1: filtering + legacy fallback** (L75-81). (a) Old
`GetAvailableGameSophonChunkManifests`/`GetAvaliableGameSophonPatchManifests`
→ `GameConfigService.GetMatchedCategoryIds:336-362` +
`GameResourceService.GetSophonChunkItemsAsync`; ignore source
`GetIgnoreMatchingFieldsAsync:305` (MatchingField-only exclusion, checked
before audio — no re-add bypass). Legacy bullet: FILE/LDIFF package steps
remain on the Starward side (`Package*Step`s, `DownloadMode` gating in
`GameInstallRunner`); `-202` is never retcode-checked (any
`miHoYoApiException` → `[]`, `GameResourceService.cs:145,170`). Girpr has no
legacy path (unchanged). (b) Rewrite to the category rule as implemented
upstream. (c) If girpr deviates (pending row 1 fallback), the doc must say
so for girpr's own rule. (d) Wording depends on pending decision 1. (e)
Rewrite after item 16 settles. (f) OPEN, blocked by pending row 1.

**5. Findings §2 comparison table** (L109-113). (a) Repair entry: old
"latest + optional local-version build for dedup" is false at the new pin —
`ChunkRepairStep.PrepareAsync` fetches latest only (via
`GetSophonChunkItemsAsync(..., null, ...)`), verifies whole-file MD5, then
downloads via `ChunkStepBase.DownloadSophonChunkFileAsync:37-111`. Update
entry → `ChunkUpdateStep.PrepareAsync:48` (`DiffTags.Contains(localVersion)`
→ patch items; else old+new chunk items). Hash row: `.tmp` suffix (was
`_tmp`), `HashService.CheckFileMD5Async:21`, typed `FileMD5FailedException`
(delete tmp + counter rollback + throw). Full-vs-diff row: new repair
salvages only chunks already correct in the prior `.tmp` stream
(`CheckStreamMD5Async:73`); new update copies via global `_oldChunkDict`
(chunk id → any old file, slice MD5-checked `:320`) with fallback
tmp-slice → cross-file slice → `chunk/{id}` compressed cache → network.
Version-gate row intact (update "`localFile=null`" wording → ConfigIni
null). (b) Rewrite all five cells; describe old Starward reuse as same-file
only (correction above). (c) State girpr deviations where kept (items
24/25). (d) Highest-risk doc item for the cross-file misstatement; the
corrected claim must land here. (e) Rewrite. (f) OPEN.

**6. Findings §3 disk behavior** (L121-146). (a) `FileSliceStream` →
`Starward.GameInstall/Service/FileSliceStream.cs` (re-verify SetLength
throws at retarget). Temp bullet → `.tmp` everywhere
(`ChunkStepBase:65,146,196`), per-chunk MD5 resume (not length-trust),
`chunk/{id}` cache consulted in update, plus new whole-file
`HardLinkService`/`GameFileDatabase` absent from the current claim.
Cleanup bullet → `DeprecatedFileStep` (deletes `DeprecatedFiles[].Name`
under install; substance intact) + `ConfigIniStep.CleanTempFiles`
(`*.tmp`+`*_tmp` tree-wide, unconditional in that step); old
predownload-conditional sweep wording is stale; "pre-task does NO deletes"
must be reworded carefully (`PrepareStep` itself only sweeps attributes,
but `PreMergeStep` deletes originals). No-purge-extras intact.
`res_category_dir`/`blacklist_dir` exclude-only intact
(`GetIgnoreFileNamesAsync:242`, incl. hardcoded hk4e
`CutsceneBlockList.jsonl:262-277` — girpr does not read that file, item 29).
Audio move → `StepBase.MoveCachedResourceAsync:114` (plus its local-res
branch, item 29). config.ini provenance → Runner-forced channel/sub/game_biz
(values from `LauncherConfigModel` defaults), `cps` passthrough,
`sdk_version` preserved/omitted-if-empty unless `GameChannelSdkStep:105`
overwrites after SDK extraction; single-`[General]` flatten. Collapse
sentences stay. (b) Rewrite Starward half. (c) Girpr deviations stated as
such. (d) Large but mechanical once C-decisions settle. (e) Rewrite.
(f) OPEN.

**7. Findings §4 verdict attribution, §5 file index, §6 persistent claim;
root README** (L20-21 list bullet, L198-254, L286; `README.md:7-10`).
(a) §6 "Collapse writes both halves…; Starward writes neither" is now
false: `HotUpdate/GenshinHotUpdateStep.WritePersistentFilesAsync:107-175`
writes `base_res_version_hash:154`, `ChannelName:155`, `ScriptVersion:156`,
`DownloadPref:157`, `PatchDone:165`, and `PostAsync:394-405` writes
`res_revision`, `res_revision_eternal`, `audio_revision`, `data_revision`,
`silence_revision` under `<game>_Data/Persistent`; reader side
`GenshinHotUpdateService.Check*Async:102-238`. §5 Starward paragraph lists
deleted files (`GamePackageService.cs`, `GameInstallService.cs`,
`GameInstallHelper.cs`, `GameInstallFile.cs`, `GameInstallDownloadMode.cs`,
`GameUninstallService.cs` → `UninstallGameRequest.cs`, libs list missing
Dapper/SQLite + Polly). §4 Reasons 2–3 attribute in-place writing,
same-file salvage, and `getBuild(local)` dedup in repair to Starward — at
the new pin those are girpr choices (old-Starward-derived) and must be
labelled deviate/keep. Root README L7-10 "Starward's repair-in-chunk-mode
(writes only the bytes that are wrong, verified local-chunk reuse)" needs
the same softening. (b) Reverse the §6 claim; rewrite §5 index; re-attribute
§4/README. (c) Girpr persistent handling derives from Collapse/GenshinSlimmer
— unchanged, doc-only. (d) Leaving L286/L20-21 keeps a known-false claim in
a living doc. (e) Rewrite all four spots. (f) OPEN.

**8. Other living docs.** (a) `repair-chunk-spec.md:375` heading symbol
(`GameInstallService.cs:ClearDeprecatedFiles` deleted → `DeprecatedFileStep`
+ `ConfigIniStep` + `StepBase.MoveCachedResourceAsync` +
`GameConfigService`) and L392-406 config.ini provenance (per-biz hardcode
table was old Starward; girpr's preserve-`sdk_version` rule aligns better
with new). `rust-implementation.md` §3 table labels: L67 manifest fetch
(Starward → decompressed-cache claim must be fixed in findings first), L68
reuse map (must not imply girpr same-file = new-Starward repair parity;
recommend relabel to girpr simplification S2), L73 unit executor (clarify
new Starward repair is `.tmp`-then-move, girpr in-place is its own
deviation), L75 post deletes/config (`game_biz` carryover provenance stale;
"section-preserving" remains Collapse-only and stays).
`machine-contracts.md:559-560` — retarget only via findings §1 fix
(substance still true: new dict parse is last-match-wins); S2 same-file
framing at L551-552 unaffected. `scope-limitations.md:862`
(`select_manifests` returns game + selected audio) — revisit wording if
item 16 changes the signature. `TEMP-update-predownload-findings.md`: zero
Starward mentions — no change (item 34). (b) Fix attributions; contracts
unchanged unless C-items change behavior. (c) n/a. (d) Small edits, blocked
on the C-item outcomes they describe. (e) Fix. (f) OPEN (dependent).

## B. Code-comment path/symbol updates (no behavior change intended)

**9. `app/fetch` sophon comments.** (a) `filter.rs:1-14` header +
`keep_manifest`/`select_by` notes (→ `GetMatchedCategoryIds` /
`GameResourceService`, wording per item 16); `stream.rs:28-40`
(`EnsureSophonManifestFileAsync` →
`HoYoPlayService.DownloadManifestWithCacheAsync`; "Starward caches the
*compressed* manifest" is false at the new pin — decompressed bytes);
`proto.rs:1-18` header (`chuncks` misspelling note — upstream fixed it,
local keep per item 21); `patch.rs:21-25`
(`PrepareGameInstallContextFilesAsync` →
`GameResourceService.GetSophonPatchItemsAsync`,
`DeleteTags.FirstOrDefault` at `:264`). (b) Retarget all. (c) Comments must
be true at the pin — no deviate option. (d) Mechanical. (e) Retarget in the
same change as items 16/21. (f) OPEN (mechanical).

**10. `app/fetch/src/hyp.rs` comments.** (a) L65-70 doc (`BuildUrl` →
`BuildHypUrl`/`BuildSophonUrl`; `GetGameChunkBuildAsync` name gone →
`HoYoPlayService.GetGameSophonChunkBuildAsync:451` wrapper);
L417-419 deprecated pair comment (new: pair from LauncherConfig values;
girpr global 1/0 now matches new Starward, diverged from old 1/1);
L733 `CommonGetAsync` shape note (still true); L845 `DownloadMode` cite —
path `src/Starward.Core/HoYoPlay/GameConfig.cs` unchanged, values
identical, likely no edit needed. (b) Retarget. (c) n/a. (d) None
behavioral (item 30). (e) Retarget. (f) OPEN.

**11. `app/report/src/emit.rs:183-186`.** (a)
`GameInstallService.SetGameConfigIniAsync` cite →
`GameConfigService.SetGameConfigIniAsync` (`GameConfigService.cs:75` in
`src/Starward.GameInstall/`). Provenance-comment only; REPORT fields come
from caller-supplied `ReportProvenance`. (b) Retarget path/symbol. (c) Drop
the cite if the field-set claim is no longer asserted. (d) None. (e)
Retarget. (f) OPEN.

**12. `crates/proto` comments.** (a) `proto/Sophon.proto:1-6` header +
`src/lib.rs:26-40` (and `src/generated.rs:24-25` output-filename note only
if item 21 re-vendors). Paths move `Starward.RPC/GameInstall` →
`Starward.GameInstall`; upstream renames described honestly while local
names stay frozen (if item 21 = keep). (b) Update wording. (c) n/a. (d) Must
not claim local `chuncks`/`is_folder` are current upstream spellings.
(e) Update with item 21. (f) OPEN, tied to pending row 3.

**13. `crates/util-ini/src/ini.rs` comments.** (a) `read_game_version:108-110`
(→ `GameConfigService.GetGameConfigIniAsync`); `write_config_ini:431-433` +
`merge_ini:671-673` (→ `GameConfigService.SetGameConfigIniAsync` +
`GameInstallRunner.PrepareContextAsync:171-173` for channel/game_biz
forcing). (b) Retarget; forced-vs-passthrough wording per items 15/17/18/20
outcomes. (c) n/a. (d) These doc comments are the spec for forced keys —
they must change exactly with behavior. (e) Retarget with C-items.
(f) OPEN (dependent).

**14. `src/repair` comments.** (a) `file/mod.rs:818-827` (tmp contract →
`ChunkStepBase.DownloadSophonChunkFileAsync`; suffix claim per item 22);
`temp/sink.rs:121-125` (→ ChunkStepBase stream-into-file branch);
`temp/reuse_slice.rs:82-98` (`FromSophonChunkFile` /
`DownloadChunksToFileAsync` gone; the b41548ca-corrected "Starward also
matches only within the same path" sentence is false at the new pin —
update is cross-file, repair has no salvage; rewrite per items 23/24;
resume-by-length cite of the old branch must go);
`file/mode.rs:23-25` (`PrepareGameInstallTaskAsync` → `PrepareStep.cs:40-44`);
`phases/metadata.rs:345-346` (path intact, likely no edit);
`phases/post.rs:1-8` header; `phases/post/audio_move.rs:179-183`
(`ExecuteUpdateTaskAsnyc`/`ExecuteRepairTaskAsync` →
`StepBase.MoveCachedResourceAsync`, callers `ChunkRepairStep:43` /
`ChunkUpdateStep:87`). `file/mod.rs:311` enum-naming note is fine. (b)
Retarget/rewrite. (c) n/a. (d) reuse_slice wording is load-bearing for
items 23/24 honesty. (e) Retarget with C-items. (f) OPEN (dependent).

## C. Actual girpr behavior changes

**15. DECIDED #1 — cps passthrough.** (a) Girpr: `merge_ini` forces `cps`
(`ini.rs:682`; documented forced table `ini.rs:409-413`, `671-676`), tuple
from `crates/model/src/region.rs:channel_tuple()` (L134-140; `cps()` L128-131),
call site `src/repair/phases/post.rs:150` (`ctx.biz.channel_tuple()`).
New Starward: `Cps` never assigned (`GameInstallRunner.PrepareContextAsync`
sets only Channel/SubChannel/GameBiz `:171-173`); written only if non-empty
(`SetGameConfigIniAsync:88` via `AppendIfNotEmpty`); parsed from existing ini
(`GetGameConfigIniAsync:56`). (b) Stop forcing: existing `cps=` line passes
through untouched (already true via section collection), never create one.
(c) Keep forcing `hyp_mihoyo`/`hyp_hoyoverse` per biz. (d) Installs without
`cps` stay without (new Starward ships exactly that; launcher tolerates);
installs with a custom cps keep it instead of being overwritten. Tuple
shape (pair vs triple) is an implementation choice; `cps()` is asserted in
`region.rs` tests and used at `post.rs:150`; the deprecated endpoint uses
only channel/sub. (e) Adopt (b). (f) **DECIDED** (user decision 1).

**16. DECIDED #2 — manifest-selection rule (core decided; fallback pending).**
(a) Girpr: `app/fetch/src/sophon/filter.rs` — `keep_manifest` len-5-or-10
heuristic (`!((chars == 5 || chars == 10) && field.contains('-'))`, L28-37),
ignore = field **or** category_id (L29), audio re-add loop bypassing ignores
(`select_by` L62-88); `select_manifests`/`select_patch_manifests` (L91/L122);
callers `src/repair/phases/manifest.rs:155`, `session/observations.rs:169`,
`sophon/patch.rs:170`. Girpr has no categories data: `GameBranchPackage`
(`hyp.rs:150-161`) carries only package_id/branch/password/tag/diff_tags.
New Starward: `GameConfigService.GetMatchedCategoryIds:336-362` over
`GameBranchPackage.Categories` (`GameBranch.cs:72-105`:
`{category_id, matching_field, type, scenarios}`, consts `:107,109,118,123`) —
scenarios null/whitespace → `CATEGORY_SCENARIO_FULL` (`:338-341`); only
`Scenarios.Contains(scenarios)` (`:345`); excluded if
`excludeIds.Contains(MatchingField)` (`:347`, checked **before** type/audio);
`CATEGORY_TYPE_RESOURCE` always added; `CATEGORY_TYPE_AUDIO` iff
`MatcheAudioLanguage` (`:366-376`: false if MatchingField empty or audio
None; else `MatchingField.Contains(canonical code)` for selected flags —
codes `zh-cn/en-us/ja-jp/ko-kr`, `AudioLanguage.cs:11-21`). Ignore source
unchanged: `GetIgnoreMatchingFieldsAsync:305-324` (`ResCategoryDir` jsonl,
`IsDelete==true` categories). (b) Adopt the whole rule: add `categories` to
girpr's `GameBranchPackage` DTO, internal scenario constant
`CATEGORY_SCENARIO_FULL` (no new CLI/config — decided; `--audio` plumbing
`cli.rs:978` → `metadata.rs:566-579` → `Meta.audio` unchanged), ignore-first
semantics. (c) Keep len-5/10 heuristic + field-or-category ignore + bypass
re-add. (d) Consequences: (i) **ignore flip** — an ignored selected-audio
manifest is now dropped (current test `filter.rs:228-236` asserts bypass and
must flip; matches new upstream, diverges from old); (ii) category_id-based
ignores stop matching (correct: res_category entries are MatchingField
spellings); (iii) **empty-categories risk** — a branch payload without
`categories` selects nothing (Starward would fault on null; girpr
serde-defaults to an empty vec and would silently plan zero manifests);
(iv) scenario consequence for GI, explicitly: internal FULL only — GI has
no distinct scenarios today (`EnableScenarioPackage` absent/false →
`GetCategoryScenarioAsync` returns FULL, `GameConfigService.cs:196-215`);
if GI ever enables scenario packages, girpr selects the FULL set and never
BASE-only categories. (e) Adopt (b), including keeping girpr's
`ManifestIdentity` dedup in `select_by` (harmless addition upstream lacks).
(f) **DECIDED** core (user decision 2); OPEN sub-decision = pending row 1
(absent/empty categories fallback; recommend heuristic fallback).

**17. `sdk_version` empty-write.** (a) Girpr `merge_ini:684-688` creates
`sdk_version=` (empty) when missing (Collapse parity per `ini.rs:414-416`);
preserves an existing value verbatim, including an existing empty line.
Old Starward unconditionally overwrote with the channel-SDK version
(`GameInstallService.cs:830` @df8ae07b). New: omitted when empty
(`AppendIfNotEmpty:91`); value preserved from ini (`GetGameConfigIniAsync:59`)
or overwritten by `GameChannelSdkStep:105` after SDK extraction — girpr
never downloads the channel SDK, so preserve-only matches its default path.
Nuance: new Starward also drops an *existing* empty `sdk_version=` line
(parsed `""` → skipped, and it is a PropertyKey excluded from the Settings
dump); girpr passthrough keeps that line. (b) Adopt omit-when-missing (and
optionally drop-existing-empty for exact parity). (c) Keep create-empty.
(d) One-line cosmetic diff in config.ini; both forms launcher-tolerated.
(e) Recommend adopt omit-when-missing only. (f) OPEN (pending row 6).

**18. channel/sub_channel source.** (a) Girpr hardcodes per biz
(`region.rs:136-138`: cn 1/1, global 1/0, bili 14/0). New Starward:
`LauncherConfigModel` built-in defaults (`LauncherConfigModel.cs:223-231`)
→ `ToLauncherConfig()` → request → `GameInstallRunner.cs:171-172` — same
numbers, **not** server-sourced (corrects the brief's "from server
LauncherConfig"). (b) True parity = girpr gains a launcher-config input
(CLI/config surface). (c) Keep biz-keyed hardcode; comment states values
equal new Starward's launcher defaults. (d) Zero value change under (c);
(b) adds surface for a concept girpr's biz-keyed design doesn't have.
(e) Recommend (c). (f) OPEN (pending row 9; low stakes).

**19. config.ini flatten vs preserve; game_biz confirm.** (a) Girpr
preserves sections (Collapse parity via `SaveInner`; deliberate deviation
already). New Starward flattens to one `[General]`: unknown Settings first,
then `AppendIfNotEmpty` for channel/sub_channel/cps/game_biz/game_version/
sdk_version/wpf_version/uapc/downloading_mode (`SetGameConfigIniAsync:78-94`);
whitespace-only property values dropped (girpr passthrough keeps such lines
verbatim). `game_biz` forced in both (new: Runner `:173` from GameId; girpr:
`ini.rs:683`, deliberate Starward carryover — that part stays true).
(b) Flatten = wholesale rewrite losing section structure. (c) Keep preserve
+ forced keys per items 15/17/18. (d) Flatten has no identified benefit;
already-deviated, no new break. (e) Recommend keep (c); comment-only. (f)
OPEN (pending row 12, confirm-only).

**20. Version-read strictness.** (a) Girpr `read_game_version` +
`game_version_line` (`ini.rs:100-147`): key anchored at line start exactly
(no leading whitespace; `key.trim_end()` only), value trimmed, last
**non-empty** wins; unreadable file (non-NotFound) is `Err` by design.
New Starward (`GetGameConfigIniAsync:29-71`): line-start regex
`^(?<key>[^=\r\n]+?)=(?<value>...)`, key trimmed both sides, value trimmed,
dict overwrite — last wins **including empty** (→ Version parse fails →
null). Old was regex-anywhere, last match. (b) Widen to new semantics.
(c) Keep strict. (d) Realistic files identical; widening only matters for
hand-mangled config.ini; girpr strictness prevents an empty trailing value
shadowing a real one before a version bump (documented `ini.rs:104-107`).
(e) Recommend keep (c). (f) OPEN (pending row 11, minor).

**21. Proto re-vendor vs keep.** (a) Girpr vendored
`crates/proto/proto/Sophon.proto` (`chuncks=1` L15, `bool is_folder=3` L22,
`int64 unknown_field6=6` L37 with FROZEN PIN comment L34-36, patch messages
`patches`/`compress_mode`); generated types in `crates/proto/src/generated.rs`
(regeneration recipe L5-28; output filename `starward.rpc.game_install.rs`
changes with namespace). Consumers: `stream.rs:63-74` (`m.chuncks`),
`stream.rs:343-345` (`.patches`), `map.rs:147` (`f.is_folder`),
`patch.rs`/`test-fixtures` (`compress_mode` literals), and `tools/capture`
extensively (`manifest/mod.rs:525-535` `m.chuncks`, `manifest/dump.rs`
paths.tsv `is_folder` header + serde keys, `measured_fixture.rs`
`unknown_field6`/`is_folder`, `blobs/props.rs`). New upstream renames:
`chunk_files=1`, `int32 type=3` (comment `0x40 文件夹`), `uint64 unknown=6`,
`patch_files=1`, `patch_mode=3`, `SophonDiffInfo`/`SophonDiffFile`
(`diff_file_size` etc.), namespace `Starward.GameInstall.Sophon`. **All
field numbers and wire types unchanged** (bool/int32 and int64/uint64 are
both varint). (b) Re-vendor: rename generated fields (`chunk_files`,
`type`, diff fields), update `crates/proto/tests/generated_surface.rs`
expected schema table (three-way drift guard), regenerate `generated.rs`,
update capture fixtures and frozen serde keys (`chuncks`/`unknown_field6`/
`is_folder` are pinned bundle keys) unless serde renames preserve them.
(c) Keep vendored names; header comment states current upstream names and
that local spellings are frozen deliberately. Folder detection still works
under keep: prost decodes varint≠0 as `true`, and the server sends 64 for
folders (new code checks `Type is 0x40`, `ChunkStepBase:39`). (d) Re-vendor
cost is large, wire benefit zero. Keep-risk negligible: combined-flag type
values still decode `true`; `unknown` is opaque passthrough in girpr (a
uint64 > i64::MAX would wrap, never interpreted). (e) Recommend keep (c).
(f) OPEN (pending row 3).

**22. Temp suffix `_tmp` vs `.tmp`.** (a) Girpr temp mode writes
`{path}_tmp` (`file/mod.rs:833` `tmp.push("_tmp")`, contract comment
L818-824 claiming same suffix as Starward); pinned by tests in
`tests/repair/repair_writer.rs`, `repair_machinery.rs`, `repair_limits.rs`,
`repair_offline.rs`, `repair_plan.rs`, `repair_scan.rs`,
`repair_staging.rs`, `run_lock.rs`, and help fixtures
(`tests/fixtures/help_long.txt` `{path}_tmp`). New Starward: `.tmp`
everywhere (`ChunkStepBase:65,146,196`, `ChunkUpdateStep`, patch temp);
`ConfigIniStep.CleanTempFiles` sweeps **both** `*.tmp` and `*_tmp`
tree-wide — so Starward already cleans girpr leftovers, and girpr's generic
purge sweeps `.tmp` orphans (note `purge.rs` treats `.tmp`-suffixed
verification-state files specially — a repair `.tmp` would share that
namespace and needs its protection logic rechecked). (b) Rename to `.tmp`
for cosmetic interop. (c) Keep `_tmp`, comment updated to say the suffix is
girpr's. (d) Rename churns the suffix literal + dozens of tests + help text
+ docs (root README/repair-chunk-spec own-mode mentions are girpr's own temp
mode and stay either way) for interop already handled by both sweeps.
(e) Recommend keep (c). (f) OPEN (pending row 5).

**23. Resume semantics: length vs per-chunk MD5.** (a) Girpr temp mode
resumes by tracked length (`reuse_slice.rs:91-102`: `tmp_len >= end` →
`Resumed`, no re-verification; final whole-file MD5 gates promotion, and a
failed download truncates tmp back to the chunk). New Starward
MD5-validates each resumed `.tmp` slice before reuse
(`ChunkStepBase:73` `CheckStreamMD5Async`); old Starward was length-based
(`fs.Length < chunk.Offset+size`), which girpr mirrors today. (b) Adopt
MD5-validate-the-prefix. (c) Keep length-resume. (d) Adopt costs a
re-read+hash of the completed prefix on every resumed run — the exact fixed
cost this low-disk tool avoids elsewhere; benefit is fail-fast vs
write-then-final-MD5-fail (already fail-closed). (e) Recommend keep (c).
(f) OPEN (pending row 7).

**24. Repair-time same-file salvage: keep or drop.** (a) Girpr salvages
same-file slices in repair (temp and in-place) via
`sophon::build_local_chunk_map` (`app/fetch/src/sophon/map.rs`, keyed by
cleaned rel path → `FileReuse`; `IdentityKey {digest: Md5, size: i64}` in
`crates/chunk-identity`) fed by a local-version build
(`src/repair/phases/manifest.rs:467` `local_reuse_map`);
consumer `try_reuse_slice` (`reuse_slice.rs:87-230`): non-regular/
unreadable/short/read-failed → diagnostic counter + download that chunk;
MD5 mismatch → download; never fails the file for a bad candidate. New
`ChunkRepairStep` fetches latest only (no local build), verify phase =
whole-file MD5 per file, download phase assembles `.tmp` salvaging only
prior-`.tmp` slices. Old Starward repair *did* same-file salvage
(`GameInstallFile.FromSophonChunkFile` join; shared
`DownloadChunksToFileAsync`), which girpr ports. (b) Drop salvage to match
new: simpler repair (no local build fetch), but every wrong chunk downloads
even when its correct slice sits in the same file. (c) Keep salvage as a
deliberate deviation (parity with old Starward). (d) Dropping is a
measurable network regression for corrupt-file repair (same-file coverage
is where essentially all reuse wins live — see frozen archive record);
keeping costs the local-build fetch repair already pays. Largest
parity-vs-deviate fork in this sync. (e) Recommend keep (c). (f) OPEN
(pending row 2).

**25. Update-time cross-file reuse adoption.** (a) Girpr `--update` uses
old-file identities only for its trust skip rule
(`TEMP-update-predownload-findings.md:68-87`; plan filter, never chunk
reuse from old files in any mode — S2 same-file only). New
`ChunkUpdateStep`: `_oldChunkDict` spans all old files keyed by chunk id
(`:58-67`), `_oldFileDict` (path → item) skips unchanged-MD5 files
(`:70-77`); per-chunk fallback `.tmp` slice MD5 (`:304`) → cross-file old
slice, size+slice-MD5 checked (`:314-328`) → `chunk/{id}` compressed cache
(`:333-342`) → network (`:344-345`); files parallel
(`DownloadParallelism:265`), chunks sequential per file (`:301`); final MD5
mismatch deletes tmp, rolls back counters, throws (`:365-368`); open/read
errors roll back and rethrow into the StepBase Polly pipeline (whole-file
retry, 2). (b) Adopt: global chunk-id index in girpr planning. (c) Keep
same-file only (S2). (d) Measured cross-file-only gain ≤0.5pp of bytes,
0.0–0.1pp for ordinary one/two-version updates
(`docs/archive/chunk-reuse-cross-file/README.md`); donor/donee ordering
against in-place repair is the real cost. (e) Recommend not adopt (c).
(f) OPEN (pending row 4).

**26. Retry granularity/counts.** (a) Girpr: per-chunk download retry in
the sink (`MAX_ATTEMPTS=5`, `file/mod.rs:107`; `write_downloaded_chunk`
rollback-to-chunk on failure, `temp/sink.rs`) over the shared fetch retry
driver (`app/fetch/src/retry.rs`). New: Polly `MaxRetryAttempts=2`,
linear backoff (`StepBase.cs:40-49`), retrying the whole per-file operation
via `Helper.ForEachAsync:62-69`, resuming through MD5-validated `.tmp`
slices; final MD5 failure deletes tmp + throws `FileMD5FailedException`.
Old Starward was 5 retries (`GameInstallService.cs:53-55` @df8ae07b).
(b) Align to 2-retry whole-file (restructures sink retry scope). (c) Keep
per-chunk 5. (d) Girpr chunk-level retry resumes mid-file cheaper; no
evidence 2-retry-whole-file is better. (e) Recommend keep (c). (f) OPEN
(pending row 10, minor).

**27. HDD parallelism.** (a) New: `Helper.IsDeviceSeekPenalty:84-121`
(`StorageDeviceSeekPenaltyProperty` via `IOCTL_STORAGE_QUERY_PROPERTY`,
returns `IncursSeekPenalty`, null on any failure) →
`GameInstallRunner.PrepareContextAsync:197-202`: `DownloadParallelism` =
HDD ? 2 : ProcessorCount; `PatchParallelism` = HDD ? 1 : ProcessorCount
(present at 0.19.4 `eb044b1b` identically; absent at df8ae07b which used
unbounded `Parallel.ForEachAsync`). Girpr: explicit `--jobs` (default
const 4, `cli.rs:26`; help generated from the const, `cli.rs:40-60`) +
`--chunk-window`; help text already advises manual HDD sizing
(`cli.rs:45-46,74-77`); no seek-penalty detection code exists in girpr.
`PatchParallelism` is N/A: girpr never applies diffs (`patch.rs` fetches
delete lists only). (b) Adopt: Windows IOCTL probe + storage-aware default
when `--jobs` omitted — breaks the const-shaped default, generated help,
help fixtures, and tests such as
`omitted_audio_is_not_explicit_and_defaults_jobs_to_4`. (c) Keep explicit
flags (girpr philosophy: defaults owned by `--help`). (d) Benefit: sane
HDD default without flags. Cost: platform code + dynamic default.
(e) Recommend deviate/keep (c). (f) OPEN (pending row 8).

**28. Hardlink dedup + predownload-merge surface — scope decision.** (a) New
`HardLinkService`/`GameFileDatabase` (SQLite): `TryHardLinkAsync` in
`ChunkStepBase`/`ChunkUpdateStep`/`PatchUpdateAsync`, `InsertGameFileItem`
on verify, `DeleteGameFileItem` on cleanup; also `PreMergeStep` and
`ChunkPredownloadStep` (predownload merge into live tree). Girpr: none of
these (its predownload staging is its own design). (b) Adopt dedup/merge.
(c) Defer/out of sync scope. (d) New DB surface near the install (girpr
purge would classify its files as orphans unless keep-listed); hardlink
semantics interact dangerously with girpr in-place repair (mutating one
link mutates all). (e) Recommend confirm out of scope for this sync;
separate feature decision. (f) OPEN (pending row 15, scope).

**29. Local-res cache move + cutscene blacklist source.** (a) New
`StepBase.MoveCachedResourceAsync:129-157` second branch: reads
`GameResCutDir` jsonl (`{"fileName": ...}`), moves
`LocalResCacheDir→LocalResDir` per listed file only if target absent.
`GameConfigService.GetIgnoreFileNamesAsync:242-295` also hardcodes hk4e
`CutsceneBlockList.jsonl` (`:262-277`) in addition to `BlacklistDir`
(gated on `EnableResourceBlacklist`). Girpr: `audio_move.rs` moves audio
cache→res only; `GameConfig` DTO (`hyp.rs`) has no
`game_res_cut_dir`/`local_res_*` fields; blacklist read covers
`blacklist_dir` only (`metadata.rs:549-582`), no `CutsceneBlockList.jsonl`.
(b) Adopt move + extra blacklist source (DTO + metadata plumbing).
(c) Keep audio-only. (d) Benefit: launcher-parity cutscene HD-cache restore;
cost: small feature orthogonal to the pin bump. (e) Recommend defer.
(f) OPEN (pending row 16, scope).

**30. Deprecated-files channel pair — confirm no-op.** (a) Girpr
`hyp_url(with_channel=true)` sends the Biz tuple (global 1/0) and is used
only by `deprecated_files` (`hyp.rs:417-435,787-795`;
`CHANNEL_ENDPOINT` const in `crates/model`). New Starward
`BuildHypUrl(channel=true)` sends the LauncherConfig pair (`:108-125`,
global 1/0) — girpr already matches new; old Starward hardcoded 1/1 for
non-bilibili (`HoYoPlayClient.cs:304-314` @df8ae07b), from which girpr
diverged. Deletion itself: `DeprecatedFileStep:43-58` deletes each
`DeprecatedFiles[].Name` under install path, `SkipStep` if config null.
(b) Nothing to adopt. (c) Keep code; update comment (item 10). (d) Zero
behavioral effect. (e) Keep/no-op. (f) OPEN (pending row 13, confirm).

**31. `-202` handling — confirm keep.** (a) Girpr `hyp.rs:677` maps
retcode -202 → terminal `SophonNotFound` (explicit, tested at
`hyp.rs:1428,1672`); callers degrade a failed local build to plain repair
(`TEMP-update-predownload-findings.md:80-83`). New Starward: versioned
manifest overloads catch **any** `miHoYoApiException` → `[]`
(`GameResourceService.cs:145,170`); old caught any → `null` with only a
`// not found (-202)` comment. Neither checks `Retcode == -202`. (b) Align
to catch-all. (c) Keep explicit -202. (d) Catch-all would swallow
auth/server errors into an empty manifest selection; girpr's precision is
strictly better and already matches the effect for the -202 case.
(e) Recommend keep (c). (f) OPEN (pending row 14, confirm).

## D. Tests/fixtures (consequences of C-items; no independent decision)

**32. Test updates forced by the decisions above.** (a) `filter.rs` tests:
`the_audio_shape_counts_characters_not_bytes` becomes obsolete under item
16; the ignore-bypass half of `patch_manifest_filter_matches_the_chunk_filter`
(`:228-236`) flips; dedup tests
(`a_repeated_server_entry_is_selected_once...`,
`patch_selection_deduplicates_repeated_entries`) keep. `crates/util-ini`
tests (`config_bump_forces_target_keys...` L1406,
`config_bump_preserves_sections...` L1464,
`config_bump_creates_missing...` L1535,
`parse_merge_and_render_pin_the_section_rules` L1920): cps-forced assertions
→ passthrough under item 15; `sdk_version=` creation assertion under item
17. `crates/model` `region.rs:203` channel-tuple test if the tuple shape
changes in item 15. `hyp.rs` branch-JSON fixtures gain a `categories` field
under item 16 (url-builder tests unchanged). `tests/repair/*` literal-`_tmp`
tests and `tests/fixtures/help_long.txt` only if items 22/27 change;
`repair_writer`/`repair_limits` resume tests only if item 23 changes.
`crates/proto/tests/generated_surface.rs` + `tools/capture` fixtures only
if item 21 re-vendors (recommended against). Session-identity tests
unaffected. (b) Update exactly per chosen C-items. (c) n/a. (d) Test scope
is a sensitive function of pending rows 1, 3, 5, 8. (e) Follow C-decisions.
(f) OPEN (dependent).

## E. Archive / records

**33. `docs/archive/` policy.** (a) `docs/archive/README.md:1-9,19-28`:
archived material is dated, past-tense evidence; bodies unchanged; no living
document cites it as authority. `chunk-reuse-cross-file/README.md` (added at
85c9afe3) has zero Starward mentions — its cross-file question is a
hypothetical girpr index, verdict "not worth implementing" at `:115-121`;
do not rewrite it in light of new `ChunkUpdateStep`. `sophon-minimal-research/README.md`
§3.4 is now stale vs upstream head (e.g. "zero occurrences of `Persistent`",
per-biz cps/sdk table) but already states at `:153-154` that upstream head
renames the RPC tree and its claims are pinned-checkout claims — leave as
the historical record; living successors are findings §1/§3/§6. (b) Leave
all frozen bodies untouched. (c) Optional forwarding note in the *living*
`docs/archive/README.md` index pointing §3.4 readers at the findings §6
persistent-marker correction (item 7) — the index already carries adjacent
forwarding notes. (d) Editing frozen bodies would destroy their evidence
value; the optional note is the only candidate. (e) Leave bodies; optional
index note only. (f) OPEN (pending row 17, optional).

**34. `docs/girpr/TEMP-update-predownload-findings.md`.** (a) Zero `Starward`
mentions, zero `cross-file` mentions; "reuse" appears only for girpr's own
`local_maps_from_files` helper (`:128-131`). Its trust/delete mechanics
(`:68-87`) describe girpr behavior and stay accurate under every outcome
above except an item-25 adoption (recommended against). (b) No change.
(c) n/a. (d) None. (e) Leave untouched. (f) OPEN (confirm/no-op).

## F. Verification once implemented

**35. Post-implementation checklist.** (a) Grep for
`df8ae07|Starward\.RPC|GetLocalGameVersionAsync|EnsureSophonManifestFileAsync|DownloadChunksToFileAsync|FromSophonChunkFile|PrepareForInstallOrRepairAsync|ExecuteRepairTaskAsync|ClearDeprecatedFiles`
across `docs/app/crates/src/tools/tests` → zero hits outside `docs/archive/`
(frozen) and git history. (b) Every new Starward citation verified
line-by-line at ae5fcf97 per `docs/README.md` "Citing code" (pinned hash,
line, GitHub link). (c) Workspace `cargo nextest` green, including
`crates/proto/tests/generated_surface.rs` and capture tests. (d) Behavior
tests for items 15/17 (util-ini) and 16 (filter incl. the absent-categories
path if the fallback is chosen). (e) `git submodule status` shows ae5fcf97
with a tree clean apart from intended files. (f) Smoke: `--print-plan` /
`--dry-run` against a local install if available. (e) Run all of the above
in the implementing change. (f) OPEN (checklist to execute at implementation
time).
