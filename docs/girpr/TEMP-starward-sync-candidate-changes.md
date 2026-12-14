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
>
> Decisions were taken on 2026-12-14 (see "Decisions taken" below). This
> document is a decision record, **not a detailed implementation plan**: a
> separate plan document will be created after the follow-up research in
> the research note below confirms the remaining points.
>
> **Second round (same day):** the follow-up research (N1–N6/R1, R2,
> R5–R8) is done and N1–N6 are now DECIDED (see "Second-round decisions"
> below and the live-API probe record). Only R3/R4 (post-implementation
> future-adoption questions) remain open, deliberately out of this sync.

Format per item below: (a) what/where (girpr files/symbols + new-Starward
counterpart at ae5fcf97), (b) parity/adopt option, (c) deviate/keep option,
(d) concrete effect and risk, (e) recommendation, (f) DECIDED or OPEN.

## Decisions taken (2026-12-14, originally ordered blockers first)

These override the "(e) recommendation" lines in §C below where they differ
(items 21, 22, 23). Two earlier decisions stand unchanged: item 15
(`cps` passthrough — stop forcing it, preserve existing value, never invent
one) and item 16 core (adopt the new manifest-selection rule; `--audio`
CLI/config kept as is, no new scenario option, internal scenario = FULL).

| # | Item | Decision taken | Status / notes |
|---|---|---|---|
| 1 | 16 (sub) | **Fallback only when not provided**: `categories` absent/empty → current heuristic (`warn!`); present but selects nothing/no resource manifest → **hard fail** (no fallback, no zero plan) | DECIDED (N3; live probe: `categories` present and well-formed in all 11 biz combos probed 2026-12-14) |
| 2 | 24 | **Keep salvage**: girpr repair keeps same-file slice reuse (deliberate deviation from new Starward; parity with old Starward) | DECIDED |
| 3 | 21 | **Re-vendor** `Sophon.proto` with **upstream Starward names**; `type` handled via a girpr-side enum, folder iff `== 0x40` | DECIDED (N1; live tally: only absent-0 and explicit 64 in 77,596 entries) |
| 4 | 25 | **Do not adopt** update-time cross-file reuse; document the same-file-only simplification (S2) + historical provenance (`747ed10b`) | DECIDED (N6: exact insert sentences + archive placement settled) |
| 5 | 22 | **Rename** girpr temp suffix (`_tmp` → `.tmp`), migrate immediately | DECIDED (N4: purge-safe as-is; no dual-suffix resume/keep) |
| 6 | 17 | **Omit-when-missing + passthrough-existing** for `sdk_version` (incl. existing empty line) | DECIDED (N2 fate-table research favors passthrough) |
| 7 | 23 | **MD5-validate** the resumed temp prefix (adopt new-Starward semantics over resume-by-length) | DECIDED (N5: temp-mode only, at-open prefix, per-chunk fallthrough, new counter) |
| 8 | 27 | **Keep explicit flags**: no HDD-aware default parallelism; `--jobs`/`--chunk-window` stay user-sized | DECIDED |
| 9 | 18 | **Keep hardcoding** channel/sub_channel per biz | DECIDED |
| 10 | 26 | **Keep per-chunk retry** (girpr 5-attempt sink retry, not Polly 2× whole-file) | DECIDED |
| 11 | 20 | **Keep strict** version read (line-start exact key, last non-empty wins) | DECIDED |
| 12 | 19 | **Keep** section-preserving `config.ini` rewrite (confirm; `game_biz` stays forced) | DECIDED (confirm) |
| 13 | 30 | **Keep** deprecated-files channel pair as-is (confirm no-op; girpr already matches new Starward) | DECIDED (confirm) |
| 14 | 31 | **Keep explicit `-202`** → `SophonNotFound` mapping | DECIDED (confirm) |
| 15 | 28 | **Confirm out of scope**: hardlink dedup, `PreMergeStep`, `ChunkPredownloadStep` — needs further research on what these functions do before any future adoption decision | DECIDED (scope); research R3 |
| 16 | 29 | **Out of scope**: local-res cache move + `CutsceneBlockList.jsonl` source — needs further research on what this is before any future adoption decision | DECIDED (scope); research R4 |
| 17 | 33 | **Add** the optional forwarding note in living `docs/archive/README.md` pointing §3.4 readers to the persistent-marker correction | DECIDED (add during implementation) |

Mechanical work (items 1–14, 32, 34, 35) is not re-decided; it follows the
decisions above in the same change set as the pin bump.

## Second-round decisions N1–N6 (taken 2026-12-14, after follow-up research)

| # | Item | Decision taken | Evidence |
|---|---|---|---|
| N1 | 21 | **Upstream Starward names**, proto vendored verbatim (`int32 type` stays `int32` in the .proto). Folder handling via a **girpr-side enum** wrapping the raw field — `File = 0`, `Folder = 0x40`, `Unknown(i32)` preserving any future value — folder iff `== Folder` (pin `==0x40`, not `!=0`). Exact enum placement/API is plan detail. Frozen capture keys preserved byte-stable at the capture boundary (`paths.tsv` via `SidecarRow` conversion; `BlobProps.unknown_field6: i64` via cast; serde renames only where type-identical) — no `SCHEMA_VERSION` bump | R1 three-way table (Collapse drops tags 6/7 + patch-mode and renames everything); live tally 2026-12-14: 77,596 file entries, only absent-0 and explicit 64 (77 entries, GI 5.0.0 only), no other values |
| N2 | 17 | **Passthrough existing, never create**: missing `sdk_version` → no line (already decided); existing line (incl. empty/whitespace-normalized empty) → preserved as parsed (not byte-verbatim: rust-ini trims/unquotes, same caveat as both references). All other keys untouched | R2 fate tables: Starward drops canonical empty (`AppendIfNotEmpty` + PropertyKeys exclusion) but *keeps* wrong-case empty (comparer bug) and writes non-property empties; Collapse never reads/writes the key and round-trips empty forever. No in-repo reader distinguishes missing vs empty; girpr doesn't read the key |
| N3 | 16 (sub) | **Option B + fail**: fallback to the current heuristic **only** when `categories` is absent/empty (serde-collapsed; explicit `null` stays a loud parse error), uniformly chunk+patch via the shared `select_*` layer, with `tracing::warn!` (no SUMMARY flag/counter this change). **Faulty = fail**: categories present and non-empty while the build has manifests, but the category rule (FULL, ignore-first) selects **zero manifests or zero RESOURCE manifests** → hard error before any fetch/plan (no fallback, no silent zero plan, no `config.ini` bump on an empty plan). Anything else follows Starward semantics (BASE-only entries ignored, unmatched manifest ids ignored). Empty *build* (`manifests == []`) is a separate residual hazard for the plan, not this predicate | R5 + live probe: `categories` present in all 11 probed main packages (GI/HSR 5, NAP 350, BH3 2), exact category↔manifest bijection, no empty ids/fields, types only RESOURCE/AUDIO, every entry FULL (NAP: 76 also BASE). Category rule ≡ heuristic for GI/HSR/BH3; NAP diverges under audio=none (114 vs 346) |
| N4 | 22 | **Migrate immediately, no dual suffix**: rename the single construction site to `.tmp` in the same change set; old `_tmp` leftovers are *not* salvaged/renamed and get no purge keep — they are ordinary orphans (purged if purge enabled; swept by Starward). No purge-rule change | R6 (verified): `.tmp` in `purge.rs:594,624` only strips rules 4–5 keep-protection; verdict `Purge` under both suffixes; purge is phase-boundary-only under lock; staging store (`.zst` blobs / `.part` temps) disjoint |
| N5 | 23 | **Per-chunk fallthrough + counter** (as recommended): temp mode only; validate exactly the slices the `Resumed` branch would trust (`end <=` at-open clamped `tmp_len` snapshot); on MD5 mismatch/read-failure do not truncate/discard the temp — fall through to salvage→download for that chunk only (Starward `ChunkStepBase.cs:73-87` semantics); new diagnostics counter `resume_md5_fallbacks` (not `reuse_io_fallbacks`, whose contract excludes MD5 mismatches); in-place mode unchanged | R8: cost ≤ one prefix re-read (≤ file size), zero extra disk; salvage candidates already per-slice MD5-checked, so a resumed mismatch can be supplied by a verified same-file slice before network |
| N6 | 25, 33 | Insert the drafted S2 sentences in findings §2 (after the comparison table) and §4 (Reasons 2–3), relabel `rust-implementation.md:68` provenance to S2; `machine-contracts.md:551-552` needs nothing. **Historical provenance note included**: at `df8ae07b` reuse was same-file only; the Step-tree rewrite `747ed10b` ("0.19.0", 2026-11-24) introduced update-only cross-file reuse and dropped repair salvage. Archive forwarding bullet goes in `docs/archive/README.md` "Forwarding notes for historical mentions" immediately after the `docs/01 §6` bullet (`:116-119`) | R7 current-state quotes; N6 history research: 9 commits in range, `747ed10b` sole rewrite (418 files), full-history pickaxe confirms cross-file born there |

## Live API probe — 2026-12-14 (N1 `type` values + N3 `categories`)

Read-only probes against the production Hyp/Sophon APIs (scripts run
outside the repo; nothing vendored). `launcher_id`/`game_id` per biz from
Starward `LauncherId.cs`/`GameId.cs` @ae5fcf97.

**Categories (all 11 combos: hk4e/hkrpg/nap/bh3 × cn/global, + bilibili
where applicable; main package):** `categories` present in every one;
counts == manifest counts (5/5 GI+HSR, 350/350 NAP, 2/2 BH3) with an
exact category_id bijection (no manifest id outside `categories`, no
category id outside the build); `type` ∈ {`CATEGORY_TYPE_RESOURCE`,
`CATEGORY_TYPE_AUDIO`} only; every entry's `scenarios` contains
`CATEGORY_SCENARIO_FULL` (NAP: 76 entries also `CATEGORY_SCENARIO_BASE`,
none BASE-only); no empty `category_id`/`matching_field`, no duplicates;
categories↔manifest `matching_field` agree 100%. Wire strings are the
full const names (`GameBranch.cs` @ae5fcf97: `CATEGORY_TYPE_RESOURCE`,
`CATEGORY_SCENARIO_FULL`, …) — girpr's DTO consts must spell these
exactly. `pre_download` packages (GI) also carry `categories`. Simulated
FULL selection (ignore-free): GI/HSR/BH3 category rule ≡ current
heuristic for audio=none and audio=all; NAP under audio=none selects
114 (category) vs 346 (heuristic — numeric story fields pass the
len-5/10 heuristic), identical 350 under audio=all. Girpr is GI-only,
where the rules coincide today; the category rule is still adopted
(items 16) with the N3 fallback/fail boundary above.

**Proto `type` (field 3) tally:** downloaded sample manifests (deduped
by manifest id; MD5-verified decompressed bytes) and wire-tallied field
3: latest builds — GI cn/global main+audio, HSR cn/global main+audio,
NAP cn/global main (+audio/small picks), BH3 cn/global both manifests;
historical tags via `getBuild?tag=` — GI 7.1.0/6.0.0/5.0.0, HSR 4.0.0,
NAP 2.0.0 (GI 4.0.0, HSR 3.0.0/2.0.0, NAP 1.0.0 → retcode -202, not
served). **77,596 file entries total: every entry is either field-3
absent (proto3 default 0) or explicit `64` — the only `64`s are 77
entries in the GI 5.0.0 main manifest. No other value, and no explicit
`0`, was observed in any game.** Latest builds carry no folder entries
at all in the sampled manifests; `0x40` is a historical-build shape the
enum must keep handling (`== Folder`), which the `Unknown(i32)` variant
covers without a predicate rewrite if the server ever adds a value.

## Research note — revisit after implementation (reminder)

> **Reminder note.** R1, R2, R5, R6, R7, R8 were researched before the
> detailed plan (outcomes appended to each point, decisions in the
> N1–N6 table above, live-probe record above). R3 and R4 remain
> post-implementation questions so they are not lost; this TEMP document
> itself is not the plan.

- **R1 (item 21, N1) — proto naming scheme.** Compare upstream Starward
  renames at ae5fcf97 (`src/Starward.GameInstall/Sophon.proto`: `chunk_files=1`,
  `type int32=3` with 0x40=folder, `uint64 unknown=6`, `patch_files=1`,
  `patch_mode=3`, `SophonDiffInfo`/`SophonDiffFile`, namespace
  `Starward.GameInstall.Sophon`) against Collapse's naming
  (`reference-projects/Collapse/Hi3Helper.Sophon/Protos/SophonManifestProto.proto`:
  `Assets=1`, `AssetName=1`, `AssetChunks=2`, `AssetType=3`, `AssetSize=4`,
  `AssetHashMd5=5`; chunks `ChunkName=1`, `ChunkDecompressedHashMd5=2`,
  `ChunkOnFileOffset=3`, `ChunkSize=4`, `ChunkSizeDecompressed=5` — same tag
  numbers for the chunk fields, but Collapse drops tags 6 (`unknown`) and 7
  (`compressed_md5`)). Check `SophonPatchProto.proto` delete structure too:
  Collapse nests `UnusedAssets=2 → AssetInfos=2 → Assets=1`, which does not
  match Starward's `delete_tags=2 → delete_collection=2 → delete_files=1`
  nesting. Whichever scheme wins, settle the capture impact:
  `crates/proto/tests/generated_surface.rs` frozen serde keys, `tools/capture`
  dump/paths.tsv/`unknown_field6` fixtures, and `generated.rs` output
  filename (namespace-dependent).
  **Outcome (N1, DECIDED):** upstream names (see N1 row); Collapse drops
  tags 6/7 + patch-mode and splits files — dominated. Folder via
  girpr-side enum `File=0/Folder=0x40/Unknown(i32)`, `== Folder`; live
  tally in the probe record above.
- **R2 (item 17, N2) — empty `sdk_version=` handling.** Preliminary finding
  (confirm during plan research): new Starward **drops** an existing empty
  line (`SetGameConfigIniAsync:91` `AppendIfNotEmpty`, and `sdk_version` is a
  PropertyKey excluded from the Settings dump at `:79-85`), while Collapse
  **preserves/writes** empty values (`Hi3Helper.Core/Data/IniFile.cs`
  `SaveInner:160` writes every key including empty; `LoadInner:352-355`
  keeps empty values; `DefaultIniVersion` carries an empty `sdk_version`,
  `GameVersionBase.IniConfig.cs:61`). Decide girpr's existing-empty case.
  **Outcome (N2, DECIDED — passthrough):** full fate tables researched
  (Starward also overwrites channel/sub/game_biz/game_version/sdk-if-
  downloaded/wpf/plugin versions, deletes only `predownload` in update
  flows, keeps wrong-case empty via its comparer bug; Collapse forces
  its own key set and never touches `sdk_version`). No reader
  distinguishes missing vs empty; passthrough-existing + omit-when-
  missing settled (see N2 row).
- **R3 (item 28) — what the out-of-scope functions actually do.** Research
  `HardLinkService` + `GameFileDatabase` (DB location/format, insert/delete
  call sites, whole-file dedup only?), `PreMergeStep` (what is merged, when
  originals are deleted), and `ChunkPredownloadStep` (how predownload differs
  from girpr's staging design). Questions: real disk saving on GI installs,
  hazard under girpr's in-place repair (shared links), purge keep-list needs.
  Output: a future adopt/defer decision, not part of this sync.
- **R4 (item 29) — what the local-res move actually is.** Research the
  `StepBase.MoveCachedResourceAsync` local-res branch (`GameResCutDir` jsonl →
  `LocalResCacheDir→LocalResDir`, target-absent only) and
  `GetIgnoreFileNamesAsync`'s hardcoded hk4e `CutsceneBlockList.jsonl`:
  which `GameConfig` fields drive them (`game_res_cut_dir`, `local_res_dir`,
  `local_res_cache_dir` — girpr's DTO has none of these), whether live GI
  config actually populates them, and the plumbing cost in girpr's metadata
  phase. Output: a future adopt/defer decision, not part of this sync.
- **R5 (item 16, N3) — fallback boundary.** Pin down exactly when the
  heuristic fallback (decision 1) fires: `categories` absent, empty list, or
  present-but-selects-nothing; chunk and patch families; null `Scenarios`
  entries; and what diagnostic (if any) records a fallback.
  **Outcome (N3, DECIDED — option B + fail):** fallback only on
  absent/empty (+`warn!`); present-but-selects-nothing/no-resource →
  hard fail; both families via the shared `select_*` layer. Live probe:
  `categories` always present and exact (probe record above). Note the
  pre-existing empty-*build* residual (zero manifests → same silent
  `config.ini` bump hazard) is outside this predicate — plan item.
- **R6 (item 22, N4) — `.tmp` namespace interaction.** Girpr purge rules
  explicitly do **not** keep `*versions_remote*` / `*.tmp` names
  (`src/repair/purge.rs:524,589-594,618-624`) — confirm renamed repair temps
  purge/resume correctly under those rules, staged-store (`app/staging/`)
  blob naming is a separate namespace, and help-text fixtures
  (`tests/fixtures/help_long.txt`) get the new suffix.
  **Outcome (N4, DECIDED):** safe as-is, migrate immediately, no dual
  suffix (see N4 row; same-commit list includes `repair_machinery.rs:1405`
  leftover detector and the `*.tmp` help glob).
- **R7 (items 25, 33; N6) — simplification documentation.** Verify after the
  doc rewrite that S2 (same-file-only reuse) is stated in findings §2/§4 and
  the `rust-implementation.md` reuse-map row, not only in
  `machine-contracts.md` (S2, L551) and `reuse_slice.rs`; add the archive
  forwarding note (decision 17) at the same time.
  **Outcome (N6, DECIDED):** findings §2/§4 + rust-implementation reuse row
  currently imply (false) Starward parity — insert sentences drafted in
  the research, incl. the historical note: same-file at `df8ae07b`, changed
  to update-only cross-file by the Step-tree rewrite `747ed10b` ("0.19.0",
  2026-11-24; sole rewrite in the 9-commit range, full-history pickaxe).
  Archive bullet after `docs/archive/README.md:116-119`.
- **R8 (item 23, N5) — resume-validation scope.** Confirm validation applies
  to temp mode resume (in-place mode has no temp file), where it hooks in
  (`try_reuse_slice` resume branch), what a mismatch does (re-download the
  chunk vs discard the temp), and whether a diagnostic counter should record
  MD5-validation fallbacks like the existing reuse I/O fallbacks.
  **Outcome (N5, DECIDED):** temp-only, `Resumed` branch, at-open prefix
  snapshot; mismatch → salvage→download that chunk only (no truncate/
  discard); new `resume_md5_fallbacks` counter (see N5 row).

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
upstream. (c) Girpr deviates only by the decided categories fallback
(decision 1 above); the doc must say so for girpr's own rule. (d) Wording
per the settled N3 boundary (fallback only when not provided; present-
but-faulty fails). (e) Rewrite with item 16. (f) OPEN (mechanical).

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
(e) Update with item 21 — upstream names decided (N1), so local frozen
spellings go away except capture-boundary keys. (f) OPEN (dependent).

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
(f) **DECIDED** core (user decision 2). Trigger boundary settled (N3):
fallback to the current heuristic **only** when `categories` is
absent/empty (with `warn!`); present-but-selects-nothing/no-resource
→ hard fail (see N3 row + live probe record). JSON wire values are the
full const names (`CATEGORY_SCENARIO_FULL` etc., `GameBranch.cs` @ae5).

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
(e) Decision taken: adopt omit-when-missing **and passthrough an existing line verbatim-as-parsed, including empty** (N2; full Starward/Collapse fate tables researched — Starward drops only the canonical-spelling empty and keeps wrong-case empty, Collapse never reads/writes `sdk_version`). (f) **DECIDED** both sub-cases.

**18. channel/sub_channel source.** (a) Girpr hardcodes per biz
(`region.rs:136-138`: cn 1/1, global 1/0, bili 14/0). New Starward:
`LauncherConfigModel` built-in defaults (`LauncherConfigModel.cs:223-231`)
→ `ToLauncherConfig()` → request → `GameInstallRunner.cs:171-172` — same
numbers, **not** server-sourced (corrects the brief's "from server
LauncherConfig"). (b) True parity = girpr gains a launcher-config input
(CLI/config surface). (c) Keep biz-keyed hardcode; comment states values
equal new Starward's launcher defaults. (d) Zero value change under (c);
(b) adds surface for a concept girpr's biz-keyed design doesn't have.
(e) Decision taken: keep (c) hardcoding. (f) DECIDED.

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
already-deviated, no new break. (e) Decision taken: keep (c); comment-only. (f)
DECIDED (confirm).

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
(e) Decision taken: keep (c) strict read. (f) DECIDED.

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
uint64 > i64::MAX would wrap, never interpreted). (e) Decision taken (overrides the earlier keep recommendation above): re-vendor with **upstream Starward names**; folder handling via a girpr-side enum (`File=0/Folder=0x40/Unknown(i32)`) over the verbatim `int32` field, folder iff `== Folder`. (f) **DECIDED** (N1; live tally: 77,596 entries, only absent-0 + explicit 64 — see probe record).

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
(e) Decision taken (overrides the earlier keep recommendation above): rename the suffix to `.tmp`, migrate immediately with no dual-suffix resume/purge-keep. Purge-namespace check done (N4): safe as-is, no purge-rule change. (f) **DECIDED**.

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
write-then-final-MD5-fail (already fail-closed). (e) Decision taken (overrides the earlier keep recommendation above): adopt MD5-validation of the resumed prefix. Scope settled (N5): temp-mode only, at-open prefix snapshot, per-chunk salvage→download fallthrough, new `resume_md5_fallbacks` counter. (f) **DECIDED**.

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
parity-vs-deviate fork in this sync. (e) Decision taken: keep (c) salvage
(deliberate deviation from new Starward). (f) DECIDED.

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
against in-place repair is the real cost. (e) Decision taken: do not adopt
(c); document the S2 simplification with the historical provenance note
(same-file-only at `df8ae07b`; update-only cross-file introduced by the
Step-tree rewrite `747ed10b`, "0.19.0", 2026-11-24) in findings §2/§4 and
the `rust-implementation.md` reuse row (N6). (f) DECIDED.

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
evidence 2-retry-whole-file is better. (e) Decision taken: keep (c) per-chunk
retry. (f) DECIDED.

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
(e) Decision taken: keep (c) explicit flags; no HDD-aware default. (f) DECIDED.

**28. Hardlink dedup + predownload-merge surface — scope decision.** (a) New
`HardLinkService`/`GameFileDatabase` (SQLite): `TryHardLinkAsync` in
`ChunkStepBase`/`ChunkUpdateStep`/`PatchUpdateAsync`, `InsertGameFileItem`
on verify, `DeleteGameFileItem` on cleanup; also `PreMergeStep` and
`ChunkPredownloadStep` (predownload merge into live tree). Girpr: none of
these (its predownload staging is its own design). (b) Adopt dedup/merge.
(c) Defer/out of sync scope. (d) New DB surface near the install (girpr
purge would classify its files as orphans unless keep-listed); hardlink
semantics interact dangerously with girpr in-place repair (mutating one
link mutates all). (e) Decision taken: confirm out of scope for this sync;
separate feature decision after research R3. (f) DECIDED (scope).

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
cost: small feature orthogonal to the pin bump. (e) Decision taken: out of
scope for this sync; revisit only after research R4. (f) DECIDED (scope).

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
behavioral effect. (e) Decision taken: keep/no-op (confirm). (f) DECIDED (confirm).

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
(e) Decision taken: keep (c) explicit `-202` mapping (confirm). (f) DECIDED (confirm).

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
tests and `tests/fixtures/help_long.txt` change with the item 22 suffix
rename (item 27 keeps explicit flags, so no jobs-default churn);
`repair_writer`/`repair_limits` resume tests change with item 23.
`crates/proto/tests/generated_surface.rs` + `tools/capture` fixtures change
with the item 21 re-vendor (upstream names + file-type enum per N1: pin
`Folder==0x40`, `Unknown(i32)` round-trip, 0/absent). Session-identity tests
unaffected. New tests implied by N2–N5: existing-empty `sdk_version`
passthrough (and missing stays missing); categories absent/empty →
heuristic fallback, present-but-faulty → hard fail (filter + branch
fixture with full const-name strings); `repair_machinery` `_tmp` detector →
`.tmp`; resume MD5-mismatch → salvage/download fallthrough +
`resume_md5_fallbacks` counter. (b) Update exactly per chosen C-items. (c) n/a.
(d) Test scope was a sensitive function of N1/N3/N4/N5 — all now settled.
(e) Follow C-decisions. (f) OPEN (dependent).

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
value; the optional note is the only candidate. (e) Decision taken: leave
bodies untouched and add the forwarding note during implementation
(decision 17 above), placed in "Forwarding notes for historical mentions"
immediately after the `docs/01 §6` bullet (`docs/archive/README.md:116-119`)
(N6). (f) DECIDED.

**34. `docs/girpr/TEMP-update-predownload-findings.md`.** (a) Zero `Starward`
mentions, zero `cross-file` mentions; "reuse" appears only for girpr's own
`local_maps_from_files` helper (`:128-131`). Its trust/delete mechanics
(`:68-87`) describe girpr behavior and stay accurate under every outcome
above except an item-25 adoption (decision: not adopted). (b) No change.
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
