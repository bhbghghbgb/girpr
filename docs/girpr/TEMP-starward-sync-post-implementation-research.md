# TEMP — Starward sync: post-implementation research seed

> **Temporary seed — not a contract.** This file was created by the sync
> cleanup that retired the sync plan and the findings doc it replaced.
> It has the same lifecycle as that pair: research outcomes fold into
> the owning living docs, and then this file is deleted. Nothing in it
> binds behaviour, and no living doc or code comment may cite it (it
> would dangle once deleted). It is deliberately not added to the
> `docs/README.md` index — the same treatment the pair it replaces
> received.
>
> Context in one line: the sync landed green at girpr `dfcb8631`, the
> `reference-projects/Starward` pin then moved to `ae5fcf97` and the
> temporary second checkout was retired (path-only change). What
> follows is only what that sync deliberately did not decide, plus
> residuals found while implementing it.

## R3 — Hardlink dedup, pre-merge, and the predownload step

What the upstream code at the new pin does (findings item 28,
deferred out of sync scope):

- `HardLinkService` together with `GameFileDatabase` (a SQLite
  database): `TryHardLinkAsync` is called from the chunk and patch
  update paths (`ChunkStepBase` / `ChunkUpdateStep` /
  patch-update), `InsertGameFileItem` runs on verify, and
  `DeleteGameFileItem` runs on cleanup. Open questions carried over
  from the findings doc: where the database lives and its format,
  which call sites insert and delete, and whether dedup is
  whole-file only.
- `PreMergeStep`: what is merged, when it runs, and the fact that it
  deletes the originals after merging.
- `ChunkPredownloadStep`: predownload merge into the live tree, and
  how that differs from girpr's own predownload staging design
  (girpr has none of these mechanisms; its staging is its own
  design, and `TEMP-update-predownload-findings.md` — a separate
  record that stays — owns that history).

Questions to answer before any adoption decision:

- What is the real disk saving on Genshin Impact installs? Dedup
  only pays if identical whole files actually recur across versions
  or against the predownload store in problems girpr users have.
- Hazard under girpr's in-place repair: hardlinked files share
  storage, so mutating one link mutates all of them. In-place
  repair rewrites files at their installed paths, which is exactly
  the operation hardlink sharing makes dangerous. Any adoption
  would need a rule for when a shared file must be broken out
  (copy-on-write) before repair touches it.
- Purge keep-list needs: a database living near the install, and
  link targets outside the tree being purged, would be classified
  as orphans by girpr's purge unless explicitly keep-listed. The
  keep-list surface has to be designed before, not after, adoption.
- Interaction with girpr's predownload staging and junction/store
  layout needs mapping against `ChunkPredownloadStep`'s
  merge-into-live-tree model.

**Decided for this sync:** out of scope; no code added.
**Research remaining:** the four questions above, ending in a future
adopt/defer decision recorded as its own feature decision — not as
part of a pin sync.

## R4 — Local-res cache move and the cutscene block list

What the upstream code at the new pin does (findings item 29,
deferred out of sync scope):

- `StepBase.MoveCachedResourceAsync` has a second, local-res
  branch: it reads a `GameResCutDir` jsonl file (one
  `{"fileName": ...}` object per line) and moves each listed file
  from `LocalResCacheDir` to `LocalResDir`, only when the target is
  absent. Girpr's `audio_move.rs` moves audio cache-to-res only;
  there is no local-res branch.
- `GameConfigService.GetIgnoreFileNamesAsync` additionally
  hardcodes an hk4e `CutsceneBlockList.jsonl` source on top of the
  configured blacklist directory (the configured source is gated on
  `EnableResourceBlacklist`). Girpr's blacklist read covers the
  configured `blacklist_dir` only; there is no
  `CutsceneBlockList.jsonl` read.

Questions to answer before any adoption decision:

- Which `GameConfig` fields drive these paths (`game_res_cut_dir`,
  `local_res_dir`, `local_res_cache_dir`)? Girpr's `GameConfig` DTO
  (`app/fetch/src/hyp.rs`) has none of these fields, so adoption
  starts with DTO additions.
- Does live GI config actually populate them? That is a live-config
  question, not answerable from the reference tree alone.
- Plumbing cost in girpr's metadata phase: the fields, the jsonl
  reads, the move, and the extra ignore-file source all land in
  the metadata/post phases, including failure behaviour when the
  jsonl or directories are absent.
- Benefit framing from the findings doc: launcher-parity cutscene
  HD-cache restore, at small-feature cost orthogonal to a pin bump.
  Whether girpr users hit the missing-restore problem at all is
  part of the research, not a premise.

**Decided for this sync:** out of scope; no code added.
**Research remaining:** field population in live config, plumbing
cost, and a future adopt/defer decision.

## Residuals found during implementation

One entry per residual: what happened, what was decided or shipped
anyway, and what research (if any) remains.

### PD3 empty-build extension shipped

- **What happened:** the plan extended the present-but-faulty
  selection predicate by one case — a chunk build whose manifest
  list is empty is a hard metadata error rather than a silent
  zero plan (which would still bump `config.ini`). Patch builds
  are exempt: no patch manifests means no deletes, a safe empty
  result.
- **Decided/shipped:** shipped as decided. Chunk
  `manifests == []` is a hard `Err` on both repair modes' target
  path; the one exception is the best-effort `local_reuse_map`
  caller, where the same error degrades to warn plus an empty map
  instead of failing (see the error-surfaces entry below). Patch
  `manifests == []` stays empty-ok.
- **Research remaining:** none for the predicate itself. Whether
  an empty chunk build can occur in live server payloads at all
  was not probed; if it ever does, the hard error is the intended
  tripwire.

### Chunk-vs-patch error surfaces differ

- **What happened:** manifest-selection errors do not surface
  uniformly. On the chunk target path they propagate to the
  existing metadata-failure path (exit 2). Two other callers
  deliberately degrade instead: `local_reuse_map` turns a
  selection `Err` into warn plus `(empty, empty)`, and the patch
  delete-list selection error is swallowed at the plan phase as
  warn plus empty deletes — neither exits 2.
- **Decided/shipped:** shipped as built; the degradation sites
  keep their pre-existing best-effort contracts (a failed local
  reuse map or delete list must not abort an otherwise valid
  repair), while the chunk target keeps the loud metadata error.
- **Research remaining:** confirm, in the owning living docs, that
  this asymmetry is the documented contract rather than an
  accident of plumbing — in particular that a swallowed patch
  selection error cannot silently resurrect files the server
  retired in a build whose chunk side succeeded.

### Null scenarios tolerance

- **What happened:** girpr's category DTO carries scenarios as an
  `Option` inside each category, so a `null` scenarios value means
  FULL. Upstream's equivalent list is non-nullable: upstream's
  null-means-FULL rule applies to the parameter as a whole, and a
  `null` entry list inside a category would throw upstream rather
  than match.
- **Decided/shipped:** girpr keeps the tolerant reading (null
  inside a category yields FULL, matching the parameter-level
  upstream intent) without making a top-level `null` categories
  value forgiving — that stays a loud parse error.
- **Research remaining:** whether live payloads ever send a null
  entry list. If they do, girpr and upstream diverge by design
  here and the tolerance should be recorded as a deliberate
  deviation in the owning doc, not discovered later.
- **Superseding deviation (2026-12-15, user decision):** the
  top-level `categories: null` parse-error clause above is retired.
  A top-level `categories: null` now parses as the empty list —
  exactly like absent/`[]` — and so drives the existing fallback
  heuristic with its once-per-call `warn!`. Rationale: Starward
  parses `categories: null` fine (a non-nullable `List` gets `null`
  under STJ defaults) and then throws a `NullReferenceException` in
  `GetMatchedCategoryIds` (`foreach package.Categories`,
  `item.Scenarios.Contains` — no null guards); that crash is
  unlikely to be intended behaviour and is probably fixed upstream,
  whereas girpr deviates deliberately: `null` == absent/`[]` ==
  fallback (Collapse likewise accepts `null` as "no information").
  The inner `scenarios: null`→FULL tolerance is unchanged; `null`
  is forgiven at the top level only.

### PD4 capture schema v4 residuals

- **What happened:** several plan assumptions did not survive
  contact with the code, and one schema change landed inside an
  unreleased version:
  - No pre-bump alias readers were required. The bundle version
    gate refuses v3 bundles loudly, and the gate-first order was
    kept, so accepting old keys as aliases would only have
    papered over a refusal that is supposed to be audible.
  - The sole bundle under `artifacts/` is schema v3 and is now
    refused by that gate. The ignored artifact-bridge test
    therefore still cannot run against it.
  - The plan's claim that girpr's replay reader consumes
    `paths.tsv` (plan line 133) was wrong: no girpr-side
    `paths.tsv` reader existed, and none was invented for this.
  - The vendored proto file's UTF-8 BOM was stripped on vendor
    (the parser rejects it); the schema body is otherwise
    verbatim.
  - The `cps` field was removed from the `Biz_` record written
    into `MANIFEST.json` while v4 was still unreleased.
    `SCHEMA_VERSION` stays 4 by lead decision: intermediate v4
    dev bundles tolerate the extra key via serde, so no further
    bump was spent on an unreleased schema.
- **Decided/shipped:** v4 shipped with loud v3 refusal, no alias
  readers, no new `paths.tsv` reader, BOM-stripped vendoring, and
  the `cps` removal folded into the same unreleased v4.
- **Research remaining:** recapture a v4 bundle so the ignored
  artifact-bridge test can run again (see verification
  residuals); nothing else — the v3 refusal is the intended end
  state, not a gap to soften.

### `ReuseCall.tmp_len` field removed

- **What happened:** the resume-validation gate moved to an
  at-open snapshot (`resume_prefix_len`), which made the
  `ReuseCall` field carrying the live temp length dead code.
- **Decided/shipped:** the field was removed from `ReuseCall`.
  The caller's own variable keeps its rollback meaning unchanged;
  only the snapshot gates resume validation, and validation reads
  never assign the live length.
- **Research remaining:** none known. Revisit only if the resume
  gate ever needs the live length again instead of the snapshot.

### Category-mode integration coverage residual

- **What happened:** the branch fixture in `app/test-fixtures` was
  left with categories absent. Its dynamic extra manifests
  therefore exercise the heuristic fallback path in integration
  tests, not category mode.
- **Decided/shipped:** shipped as is. Category mode itself is
  unit-covered in the filter and HYP DTO tests; the fixture's
  fallback coverage is real coverage of a path that still exists.
- **Research remaining:** an integration-level category-mode
  fixture (categories present, dynamic manifests present) would
  close the gap between the unit tests and the fixture. Optional
  coverage work, not a behaviour question.

### N6 provenance phrasing

- **What happened:** living docs refer to "the previous pin"
  without the literal old hash, so the stale-citation grep over
  living docs stays at zero hits. The full provenance belongs in
  git history: the temporary second checkout was added at girpr
  `60e7574e` (its parent already carried `Starward` at the old
  hash), and was removed again by the pin-swap commit once the
  sync landed green.
- **Decided/shipped:** for the record, and only in this temporary
  file, the old pin is written out once here:
  `df8ae07b5ad4c9c6cb70d288488ce8073ce01478`. Living docs keep
  saying "the previous pin". The substance behind the phrasing:
  at the previous pin, upstream reuse was same-file only; the
  update-only cross-file reuse was born in the Step-tree rewrite
  `747ed10b` ("0.19.0", 2026-11-24), which also dropped repair
  salvage. Girpr's same-file-only salvage is therefore a
  deliberate simplification relative to both pins, documented as
  such in the findings doc it now replaces.
- **Research remaining:** none. This entry exists so the hash has
  exactly one written home outside git history while it is still
  needed; when this file is deleted, git history
  (`60e7574e^` upwards) is the record.

### Findings-versus-pin corrections resolved in favour of the pin

- **What happened:** three findings-doc claims were wrong against
  the new pin and were corrected during implementation rather
  than shipped:
  - The suffix claim: at the new pin the upstream URL builder
    appends `?suffix` when the suffix is non-empty, so
    "suffix-ignoring" is false for Starward (it remains true for
    Collapse, whose builder drops it).
  - The `-202` claim: girpr's explicit mapping of retcode `-202`
    in its direct HYP fetch is girpr-only precision. Upstream
    throws on any non-zero retcode and never checks for `-202`
    specifically; the mapping was kept as a deliberate deviation.
  - The temp-suffix alternation attributed to Collapse in the
    findings doc's S3 passage correctly reads as an
    `EndsWith("_tmp")` check on Collapse's own naming — it is not
    a claim about girpr's or Starward's `.tmp` suffix, and no
    girpr code should be shaped by it.
- **Decided/shipped:** pin behaviour won in each case; living
  docs and comments state the corrected forms.
- **Research remaining:** none. Recorded here so a future sync
  does not re-import the original claims from the retired
  findings doc's history without re-checking them at the pin.

### Verification residuals

- **What happened:** two gate items could not be exercised during
  implementation. The artifact bridge was not run because the
  only available bundle is schema v3, which the v4 gate now
  refuses (accepted at gate time, not recaptured). No local
  install was available for a `--print-plan` / `--dry-run` smoke
  run, so that optional gate item was skipped rather than faked.
- **Decided/shipped:** the gate was declared green on the
  workspace test/lint evidence alone, with both gaps stated in
  the commit messages instead of silently skipped.
- **Research remaining:** recapture a v4 bundle and run the
  ignored artifact-bridge test against it; run the dry-run smoke
  against a real local install when one is available. Neither
  blocks the sync, which is already landed.

### Unrelated but landed in the same window

- `30c32f31` fixed the girsync symlink fixture: forward-slash
  relative symlink targets are unopenable on Windows, and
  Developer Mode exposed the latent fixture bug. One line of
  history for completeness; unrelated to the sync.

## Update pass (2026-12-15) — GameInstall features from the rewrite onward

Scope note: the request was "what GameInstall functions Starward
added after its rewrite", clarified to mean "during and after" the
rewrite, so this pass counts the rewrite commit itself
(`747ed10b`, 0.19.0, 2026-11-24) as the starting point. The whole
`Starward.GameInstall` project is created there. The upstream pin
`ae5fcf97` is still `origin/main`, and the latest release is 0.19.4
(2026-12-05): there is nothing newer upstream to inspect. All of
these features are very new; none carries an adopt/defer decision
here, and every one should be revisited at a later date.

Provenance check against the previous pin (`df8ae07b`): the
cutscene, hot-update and local-res pieces are absent there, so
they are genuinely new at the rewrite; the remaining install
logic was reimplemented in the new project.

### Release timeline (GameInstall only)

- 0.19.0 (`747ed10b`): rewrite. Hardlink setting removed and
  hard links forced on; SQLite dedup database; cutscene
  management and hot-update takeover; local-res cache move.
- 0.19.1 (`8282cdf9`): cache-key fix only (branch added to the
  FusionCache keys).
- 0.19.2 (`acb272df`): nothing.
- 0.19.3 (`e4b0769a`): `GameFileDatabase.BackupDatabase` (sole
  caller: the portable→installed migration in Advanced
  Settings), HPatch 0.1.1 `TryPatchAsync` rename, one
  download-resume fix. Announced only as "fixed several issues
  during game updates".
- 0.19.4 (`eb044b1b`): PreMerge (step, window, service,
  operation 9, merge-mode enum), shipped with no announcement
  anywhere; HDD parallelism caps.

### Automatic pipeline, manual feature, or setting

- Hardlink dedup + `GameFile.db` — automatic and forced: no
  working toggle. `AppConfig.EnableHardLink` (default true) has
  zero call sites and no UI, and the 0.19.0 release note says
  the hardlink setting was removed and hard links are forced on.
- HDD seek-penalty parallelism (0.19.4) — automatic, no setting:
  the device probe picks download parallelism 2 and patch
  parallelism 1 on HDD, CPU count otherwise.
- Local-res cache move — automatic in Update and Repair (not
  Install/Predownload) when the server game config carries the
  three dir fields and the jsonl exists.
- `CutsceneBlockList.jsonl` read (ignore source) — automatic
  once the file exists: hk4e only, unconditional on any toggle,
  on top of the configured blacklist.
- Cutscene management (window + `CutsceneManageStep`) — manual:
  per-game `EnableCutsceneManage`, default false.
- HotUpdate takeover (`GenshinHotUpdateStep`) — setting-gated
  detection, manual start: same toggle; the launcher page offers
  the "Hot update" state.
- PreMerge — manual: Toolbox window with its own RPC client and
  a per-run radio (full version / new files only, not
  persisted). Never part of Update.
- Predownload (`ChunkPredownloadStep` / `PackagePredownloadStep`)
  — manual button running its own operation; it downloads
  caches and stamps `predownload=`, and merges nothing.
- Predownload merge into a tree — automatic at Update, manual at
  PreMerge.
- WPF/SDK/plugin/deprecated/config.ini steps — automatic,
  self-skipping when the server resource is absent or current;
  the final step also sweeps `*.tmp`/`*_tmp` tree-wide.
- Uninstall — manual, a direct RPC rather than a step.
- Speed limiter — setting (`SpeedLimitKBPerSecond`, 0 =
  unlimited).

### Cutscene management (the storage-saving candidate)

Highlighted because it matches girpr's goal of saving storage,
and girpr might adopt it some day. The 0.19.0 announcement
markets it as freeing up to 40+ GB by removing the files.

- Entry: launcher settings, Resource Management toggle
  (`EnableCutsceneManage`, per game, default false) reveals a
  Manage Resource button → WebView window backed by a local
  bridge API (`CutsceneResourceWindow`).
- Apply: operation `UpdateCutscene` → `CutsceneManageStep`
  rewrites `<install>/CutsceneBlockList.jsonl` from the request,
  deletes each blocked file, and downloads missing
  `VideoAssets/StandaloneWindows64` chunk files from Main.
- Downstream: the blocklist file is then read by
  `GetIgnoreFileNamesAsync`, so later chunk-mode
  Install/Update/Repair/Predownload skip blocked files. The
  configured-blacklist half is already in girpr.
- The same toggle also enables the hk4e hot-update takeover; its
  persistent-file step partly overlaps girpr's
  `--with-persistent` tier, which deliberately never writes
  `DownloadPref`.

For girpr the relevant hazard is the read side, not the UI: a
user who deleted cutscenes through Starward leaves a blocklist
file behind, and girpr's generic manifest repair will resurrect
the deleted videos because it never reads that file. Reading the
hk4e blocklist is small and needs no new `GameConfig` fields
(the file is a fixed install-relative name). The management
window and the write side are a separate, larger decision.

### R3 answers

- Hardlink database: in Starward's user-data folder, not near
  the install: `<userData>/GameFile.db`, SQLite in WAL mode, one
  `GameFile` table (Path primary key, GameId, NTFS volume/file
  id, Size, MD5, LastWriteTime) with size/MD5 indexes.
  Whole-file only (≥1 KiB, NTFS/ReFS, same volume root, the
  candidate re-hashed before linking). Rows are inserted on
  verify/link success, and deleted on cleanup, superseded
  originals, and uninstall. The game-selector page scans
  installs to refresh rows and shows cross-game shared size from
  the NTFS file ids. Package-mode extracted files are never
  inserted, and the deprecated-file step deletes files without
  purging rows.
- PreMerge: builds a complete next-version tree in
  `<install>/staging/` (clone installed files by hardlink where
  possible, else copy; apply predownload patches; verify;
  download missing; delete outdated files and patch originals
  only in the clone; write staging `config.ini` at the target
  version, dropping `predownload=`). Nothing applies `staging/`
  to the live tree; the user does that manually. New-files-only
  mode skips the clone entirely. The earlier note "deletes the
  originals after merging" is true only inside staging.
- `ChunkPredownloadStep` merges nothing into the live tree: it
  downloads missing compressed chunks or diffs into `chunk/` and
  `ldiff/` under the install and stamps `predownload=`. Girpr's
  staging store is the inverse design (outside the install,
  content-addressed, overlap with the game dir refused).

### R4 answers

- The local-res fields are server-driven
  (`Starward.Core/HoYoPlay/GameConfig.cs`), and the move runs in
  Update and Repair only; PreMerge has a staging-targeted copy
  of it. The `GameResCutDir` ignore-list variant beside the
  blocklist read is commented out upstream.
- Whether live GI config populates the fields is still a live
  probe, not answerable from the tree.

### Not mentioned in the sections above

- HDD seek-penalty parallelism is automatic and announced only
  generically; girpr sizes `--jobs` × `--chunk-window` manually
  with HDD advice in help text.
- Uninstall is absent from girpr with no recorded decision
  anywhere (not in this file's siblings, not in the
  deliberately-not-shipped lists); the closest mechanisms are
  `--purge-only` / `--purge-*`.
- The 0.19.3 `BackupDatabase` exists to back up `GameFile.db`
  during the portable→installed migration; it is not an install
  feature.

Sources: local diffs
`747ed10b..8282cdf9..acb272df..e4b0769a..eb044b1b..ae5fcf97` in
`reference-projects/Starward`, the GitHub release bodies for
0.19.0–0.19.4, and the Starward docs page for cutscene
management.
