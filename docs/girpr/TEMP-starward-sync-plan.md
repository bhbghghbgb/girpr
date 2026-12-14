# TEMP — Starward sync implementation plan (pin `df8ae07b` → `ae5fcf97`)

> **Temporary document — delete when done (see §9).** This plan implements
> the decisions recorded in
> `docs/girpr/TEMP-starward-sync-candidate-changes.md` (the "findings doc"):
> bump the `reference-projects/Starward` submodule pin from
> `df8ae07b5ad4c9c6cb70d288488ce8073ce01478` to
> `ae5fcf9759289d86950ec486cf0daeb9a73616cc` and sync girpr's code, comments,
> tests and living docs to that pin, keeping every deliberate deviation the
> findings doc decided to keep.
>
> **Cleanup contract (binding, §9):** when the implementation below is done
> and green, the implementor **deletes this plan and the findings doc** and
> in their place **creates `docs/girpr/TEMP-starward-sync-post-implementation-research.md`**
> listing the remaining post-implementation research points (R3/R4 and any
> residual found while implementing). Neither TEMP doc may survive the sync,
> and no living doc or code comment may cite either one (they would dangle).
>
> Written 2026-12-14 at girpr HEAD `aeb5ddd9` (branch `update-mode`), on top
> of the findings doc's second round (decisions N1–N6 + live-API probe).
> Collapse and CollapseLauncher-ReleaseRepo pins are out of scope and
> unchanged.

## How to read this pair of documents

- **The findings doc decides; this plan sequences.** Finding items are
  numbered 1–35 there, second-round decisions N1–N6, research points R1–R8.
  This plan refers to them by those numbers. Where a per-item "(e)
  recommendation" line in the findings doc disagrees with its "Decisions
  taken" / "Second-round decisions" tables, **the tables win** (noted there
  for items 21, 22, 23).
- **Line numbers in the findings doc are locators, not anchors.** They were
  accurate when written; own-code references in this plan are by
  file + symbol (the `docs/README.md` rule for this repo's code) — re-find
  them with targeted search. Starward claims must be re-verified at
  `ae5fcf97` before they are written into a living doc or comment, and then
  cited in the full form (`docs/README.md`, *Citing code*: path, symbol,
  line, full pinned hash, GitHub link). Do not copy a Starward line number
  from the findings doc into a living doc without re-reading that passage
  at the new pin.
- **If the new pin contradicts a findings claim**, stop that item, keep the
  DECIDED outcome's intent, and record the discrepancy in the
  post-implementation research doc (§9) instead of improvising a new
  decision. DECIDED keeps/confirms in §2 are not re-opened by this plan.

## 1. Preflight

1. Clean tree (`git status`): the only expected dirt is this plan's commit.
   Note the starting HEAD; all work lands on top of it.
2. Confirm the target object is available locally:
   `git -C reference-projects/Starward cat-file -t ae5fcf9759289d86950ec486cf0daeb9a73616cc`
   (verified present in this clone on 2026-12-14). If absent, fetch it in
   the submodule first. Do **not** use `git submodule update --remote`
   (that tracks a branch head, not this pin).
3. Skim the findings doc's two decision tables and the live-probe record
   once; keep §C item text open per step below — it carries the Starward
   counterpart paths/symbols at `ae5fcf97` for every rewrite.

## 2. Scope: what changes, what is kept, what is out

**Changes** (findings items): pin bump (1); living-doc rewrites (2–8);
code-comment retargets (9–14); behavior — `cps` passthrough (15),
category-based manifest selection with N3 fallback/fail (16),
`sdk_version` omit-when-missing (17), proto re-vendor + file-type enum
(21/N1), `.tmp` suffix (22/N4), resume MD5 validation (23/N5); tests (32);
archive forwarding note (33).

**Kept deliberately — do not "fix" toward new Starward** (findings
decisions): same-file repair salvage (24); no update-time cross-file reuse,
documented as simplification S2 with `747ed10b` provenance (25/N6);
per-chunk 5-attempt retry (26); explicit `--jobs`/`--chunk-window`, no
HDD-aware default (27); `channel`/`sub_channel` hardcoding per biz (18);
section-preserving `config.ini` rewrite, `game_biz` still forced (19);
strict version read (20); deprecated-files pair as-is (30); explicit
`-202` → `SophonNotFound` (31). Items 18–20, 26, 27, 30, 31 are
comment-only or no-op.

**Out of scope — no code, no behavior change in this sync:**
hardlink dedup / `PreMergeStep` / `ChunkPredownloadStep` (28 → research
R3); local-res cache move + `CutsceneBlockList.jsonl` source (29 → R4);
new-Starward decompressed manifest cache (girpr's no-cache fetch stays,
item 3 wording only); `.gitmodules` (already names the Starward repo);
`docs/girpr/TEMP-update-predownload-findings.md` (34 — untouched; it is
**not** one of the two TEMP docs §9 deletes).

## 3. Plan-settled details (left as "plan detail" in the findings doc)

These were explicitly deferred to this plan (N1 enum placement, N3
empty-build residual, item 15 tuple shape) or are sequencing choices.
They are settled here; changing one is a user decision, not implementor
discretion.

- **PD1 — File-type enum lives in `crates/proto`** (hand-written in
  `crates/proto/src/lib.rs`, beside the generated types, not generated):
  `File = 0`, `Folder = 0x40`, `Unknown(i32)`, built from the raw `int32`
  field; folder iff `== Folder`. Both consumers (`app/fetch` map/filter
  and `tools/capture`'s `SophonChunkFileExt::is_folder_entry`, which keeps
  its trait and delegates) read the one definition, so girpr and gircap
  cannot drift on what a folder is. API sketch (names adjustable to the
  generated field spelling prost emits for `type`): a constructor from
  `i32`, `raw() -> i32`, `is_folder()`, and a `SophonChunkFile` accessor.
- **PD2 — `cps` removed everywhere:** `write_config_ini`/`merge_ini`
  take a **pair** `(channel, sub_channel)`; `merge_ini` no longer inserts
  `cps` at all. `Region::cps()` is **deleted** and
  `Region::channel_tuple()` in `crates/model` becomes a pair — the
  shared-crate ripples are in scope: `tools/capture`'s `Biz` loses its
  `cps` field and triple `channel_tuple()`, and its tests follow.
  `post.rs` passes `(ctx.biz.channel(), ctx.biz.sub_channel())`.
  (User-confirmed 2026-12-14, ambiguity A3.)
- **PD3 — Empty build:** a chunk build with `manifests == []` is a hard
  metadata error (exit 2 path, `§5` step 3), same as the N3
  present-but-faulty predicate — a silent zero plan must not bump
  `config.ini`. Patch builds are exempt (no patch manifests ⇒ no
  deletes, which is a safe empty result). *This extends N3 by one
  predicate; user-confirmed 2026-12-14 (ambiguity A1).*
- **PD4 — Capture artifact keys adopt upstream spellings; bump
  `SCHEMA_VERSION`** (user override of N1's freeze clause, confirmed
  2026-12-14, ambiguity A2). No serde renames and no dump DTOs: generated
  serde emits the upstream names/types (`chunk_files`, `type`,
  `unknown: u64`, `patch_files`, `patch_mode`, diff fields), and the
  capture-owned boundary artifacts follow suit — `paths.tsv`'s last
  column becomes the raw `type` value (via `SidecarRow`, header renamed),
  `BlobProps.unknown_field6: i64` becomes `unknown: u64`. Increment
  `SCHEMA_VERSION` in `tools/capture/src/lib.rs` (3 → 4) in the same
  change, and update every reader of the old keys in the same commit:
  schema doc (`docs/gircap/artifact-schema.md` §7/§8, plus any
  `docs/gircap/spec.md` key mentions), bundle-differ tools beside
  `tools/capture`, artifact replay/verify paths, measured/hand fixtures
  and dump-key assertion tests. Audit first: any reader that must still
  consume a pre-bump bundle (e.g. the artifact bridge replaying an old
  captured bundle) accepts the old keys as aliases — a reader silently
  misreading an old bundle is the failure this bump exists to avoid.
  Girpr's replay path consumes archive bytes + `paths.tsv`, so its
  reader update is the `paths.tsv` column.
- **PD5 — Landing shape:** one implementation commit containing pin +
  code + tests + living docs together (item 1: the pin must never land
  alone — ~39 citation links falsify instantly), then the §9 cleanup
  commit. No intermediate published commit may carry stale Starward
  citations at the new pin. (User-confirmed 2026-12-14, ambiguity A5.)

## 4. Step 1 — pin bump (local, uncommitted until the bundle is ready)

```powershell
git -C reference-projects/Starward checkout ae5fcf9759289d86950ec486cf0daeb9a73616cc
git add reference-projects/Starward   # stage the gitlink; commit only in the §8 bundle
git submodule status                  # must show ae5fcf97
```

From here on, read Starward at the new pin in the working tree
(`git -C reference-projects/Starward show HEAD:<path>` also works).
Collapse/CollapseLauncher-ReleaseRepo gitlinks do not move.

## 5. Step 2 — proto re-vendor, regeneration, file-type enum (item 21/N1, PD1, PD4)

1. Replace `crates/proto/proto/Sophon.proto` with upstream
   `src/Starward.GameInstall/Sophon.proto` at `ae5fcf97`, verbatim:
   namespace `Starward.GameInstall`, `chunk_files=1`, `int32 type=3`,
   `uint64 unknown=6`, `patch_files=1`, `patch_mode=3`,
   `SophonDiffInfo`/`SophonDiffFile` (`diffs`, `diff_file`,
   `diff_file_size`, …). Delete the local FROZEN-PIN rename for tag 6 and
   rewrite the file header: vendored verbatim at the pin, wire layout
   unchanged; artifact keys follow upstream under the PD4 schema bump.
   Tag 7 (`compressed_md5`) stays — keep the misparse warning in
   `crates/proto/src/lib.rs` honest (rewrite its "Field names are
   byte-critical" section: Rust and serde names are now upstream's; the
   capture schema bump is PD4's).
2. Regenerate `crates/proto/src/generated.rs` with the scratch-crate
   recipe in that file's header (`prost-build = "=0.14.6"`,
   `protoc-bin-vendored = "=3.3.0"`, scratch crate **outside** the
   workspace). No serde renames (PD4) — generated keys are upstream's.
   Output filename follows the new namespace (`starward.game_install.rs`
   — confirm from the actual build output). Never hand-edit message
   types.
3. Add PD1's enum in `crates/proto/src/lib.rs` (hand-written code after
   the generated re-exports) + unit tests: `0`/absent → `File`,
   `64` → `Folder`, `65`/`-1` → `Unknown(v)` preserved, `is_folder()`
   true only for `Folder`. (Live tally behind this: findings probe
   record, 77,596 entries, only absent-0 and explicit 64.)
   (User-confirmed 2026-12-14, ambiguity A4.)
4. Update `crates/proto/tests/generated_surface.rs`: schema table to
   upstream names/types (`int32 type=3`, `uint64 unknown=6`, diff
   messages), expected serde keys now the upstream spellings (PD4). This
   test is the drift guard for the wire surface.
5. Mechanical consumer sweep (compiler-guided; grep to enumerate):
   `chuncks`→`chunk_files`, manifest `.patches`→`.patch_files`,
   `SophonPatchFile.patches`→`.diffs`, `SophonPatchInfo`→`SophonDiffInfo`
   (`.patch`→`.diff_file`), `SophonPatch`→`SophonDiffFile` field renames,
   `compress_mode`→`patch_mode`, `unknown_field6` reads→`unknown`,
   `is_folder` field reads→PD1 accessor. Sites include
   `app/fetch/src/sophon/{stream,map,patch,proto}.rs` and, in
   `tools/capture`: `manifest/{mod,proto,dump,diff}.rs` (incl.
   `is_folder_entry` delegating to PD1; `SidecarRow`/`paths.tsv` header
   to raw `type` per PD4), `blobs/props.rs` (`unknown_field6: i64` →
   `unknown: u64`), `emit/mod.rs` test builders, and every
   struct-literal fixture using `is_folder:` / `unknown_field6:` in
   both crates' tests. Then the PD4 bump itself: increment
   `SCHEMA_VERSION` (`tools/capture/src/lib.rs`, 3 → 4), update the
   readers/fixtures/key-set tests enumerated in PD4, and keep pre-bump
   bundle readers honest (old-key aliases where PD4's audit requires
   them).

## 6. Step 3 — categories DTO + manifest selection (item 16/N3, PD3)

### 6.1 DTO (`app/fetch/src/hyp.rs`)

- Add to `GameBranchPackage`: `categories: Vec<GameBranchCategory>` with
  `#[serde(default)]` — so absent and `[]` both collapse to empty (the
  fallback trigger), while an explicit JSON `null` stays a loud parse
  error (plain `Vec`, **not** `Option`). Do not add `Option` flattening
  anywhere on this field.
- `GameBranchCategory { category_id, matching_field, #[serde(rename =
  "type")] category_type, scenarios }`, all `#[serde(default)]`.
  `scenarios` needs the null case upstream tolerates (null/whitespace ⇒
  FULL, `GameConfigService.GetMatchedCategoryIds` at `ae5fcf97` — re-read
  it): use `Option<Vec<String>>` *inside* the category so `null` ⇒ FULL
  without making top-level `categories: null` forgiving. Wire strings are
  the full const names (`CATEGORY_TYPE_RESOURCE`, `CATEGORY_TYPE_AUDIO`,
  `CATEGORY_SCENARIO_FULL`, `CATEGORY_SCENARIO_BASE` — spellings from
  `GameBranch.cs` at the pin; the probe record confirms these are the
  live wire values).
- Constants for the RESOURCE/AUDIO types and FULL/BASE scenarios live
  with the DTO (or in `filter.rs` beside the rule) — one spelling site.

### 6.2 Selection rule (`app/fetch/src/sophon/filter.rs`)

Rework `select_by` into the upstream rule, keeping the existing
`ManifestIdentity` first-occurrence dedup (a harmless girpr addition):

1. Compute matched category ids from `categories` when non-empty:
   for each category — scenario gate first (FULL present, or PD §6.1
   null/empty ⇒ FULL; BASE-only never matches), then ignore gate
   (`ignore.contains(matching_field)` ⇒ excluded, **before** type/audio —
   this is the deliberate flip from today's bypass), then type:
   RESOURCE ⇒ match; AUDIO ⇒ match iff `MatcheAudioLanguage` (matching
   field non-empty, audio selection non-empty, and the field contains a
   selected canonical audio code `zh-cn`/`en-us`/`ja-jp`/`ko-kr` —
   mirror upstream's `Contains`, using `AudioCode`'s canonical spelling);
   any other type ⇒ no match (verify against the `ae5fcf97` switch).
2. Selected manifests = build entries whose `category_id` is matched,
   deduped by `ManifestIdentity`, in build order. (Order change vs
   today's keep-pass-then-audio-pass is expected and correct.)
3. **Fallback:** `categories` empty (absent/`[]`) ⇒ run today's heuristic
   verbatim (`keep_manifest` + audio re-add) and `tracing::warn!` once
   per selection call. Uniform for chunk and patch families.
4. **Hard fail:** `categories` non-empty, build has manifests, and the
   result is empty **or** no selected manifest was matched via a RESOURCE
   category ⇒ return an error (see 6.3). Plus PD3: chunk build with
   `manifests == []` ⇒ error. No fallback, no zero plan.
5. Signature: `select_manifests`/`select_patch_manifests` take the
   package's categories and return `Result<Vec<_>>`. Error wording names
   the branch tag and counts (categories received, manifests received,
   selected) — enough to diagnose a server payload change from a log.

### 6.3 Caller plumbing (propagate, never swallow except where noted)

- `src/repair/phases/manifest.rs`: `ManifestFetch` gains the categories
  slice (from the branch package the build came from — trace `Meta`
  construction in `phases/metadata.rs` and add the field there if the
  package is not retained); `ManifestFetches::start` becomes fallible
  and propagates **before any fetch future is spawned** (it already
  selects first). The error surfaces on the existing metadata-failure
  path (exit 2) — verify the mapping at the call site; invent no new
  exit code.
- `app/fetch/src/sophon/patch.rs`: both delete-list entry points already
  hold `pkg: &GameBranchPackage` — pass `pkg.categories` into
  `deletes_from_build` → `select_patch_manifests`; `anyhow` propagation
  already exists there.
- `src/repair/session/observations.rs::manifest_observations_of`: same
  inputs the plan phase already selected successfully, so failure here
  is unreachable in practice; on `Err`, `warn!` and produce no chunk
  owners for that call (the existing aligned-length guard already
  tolerates owner-less rows). Do not change this function's signature
  for the sync.
- Hyp branch-JSON fixtures (unit tests in `hyp.rs`, mock shapes in
  `app/test-fixtures`) gain `categories` entries with full const-name
  strings where a fixture models a live branch payload.

### 6.4 Tests (filter + DTO)

Flip/retire: `the_audio_shape_counts_characters_not_bytes` (obsolete —
the heuristic survives only as fallback; keep a fallback-mode version
asserting it still applies when categories are absent), the ignore-bypass
half of `patch_manifest_filter_matches_the_chunk_filter` (ignored
selected audio is now **dropped**). Keep both dedup tests (adapted).
New: FULL/BASE-only/null-scenarios matching; ignore-first for RESOURCE
and AUDIO; audio `Contains` matching incl. empty audio ⇒ no audio match;
unmatched manifest ids ignored; categories absent **and** `[]` ⇒
heuristic + fallback; present-but-zero-selected ⇒ `Err`; present-but-
audio-only-selected ⇒ `Err` (zero RESOURCE); chunk `manifests == []`
⇒ `Err`, patch `manifests == []` ⇒ empty-ok (PD3); `categories: null`
⇒ DTO parse error; GI-shaped main+audio package selects game +
selected audio exactly as live (probe record numbers).

## 7. Step 4 — `config.ini`: `cps` passthrough + `sdk_version` (items 15, 17, 18, 20; PD2)

In `crates/util-ini/src/ini.rs` (`merge_ini`, `write_config_ini`):

1. Delete the `cps` insert (PD2 pair signature). An existing `cps=` line
   — any biz, any spelling the section collection preserves — passes
   through untouched; when absent it stays absent. Never invent one.
2. Delete the `sdk_version`-creation block. Missing ⇒ no line. Existing
   ⇒ preserved as parsed by the section collection, **including an
   existing empty line** (N2 passthrough; not byte-verbatim beyond what
   `collect_sections` already does — that caveat is already documented
   for this file's parse, keep it).
3. `channel`/`sub_channel` (from the PD2 pair) and `game_biz` remain
   forced; everything else passthrough. Section-preserving render
   unchanged (19). `read_game_version` strictness unchanged (20) —
   comment retarget only (§8 step 7).
4. Rewrite the forced-keys doc table on `write_config_ini`/`merge_ini`
   to state exactly this (forced: `game_version`, `channel`,
   `sub_channel`, `game_biz`; passthrough-never-created: `cps`,
   `sdk_version`, `uapc`, `wpf_version`, `predownload`, `plugin_*`).
   These comments are the spec for the forced keys — they change in the
   same commit as the behavior.
5. Call site `src/repair/phases/post.rs` (the `config_bump` write):
   pass the PD2 pair.

Tests (`crates/util-ini`): update `config_bump_forces_target_keys`,
`config_bump_creates_missing` (now: creates neither `cps` nor
`sdk_version`), `config_bump_preserves_sections`,
`parse_merge_and_render_pin_the_section_rules`, and the ~30
`write_config_ini` call sites' tuple literals (drop the third element).
New assertions: custom existing `cps=` survives a bump verbatim;
existing empty `sdk_version=` survives; missing `sdk_version`/`cps`
stay missing. `crates/model` region tests: tuple assertions become
pairs and the `cps()` assertions are deleted (PD2); `tools/capture`
`Biz` tests follow its `cps` field removal (PD2).

## 8. Steps 5–7 — `.tmp` suffix, resume validation, comment retargets

### Step 5 — temp suffix `_tmp` → `.tmp` (item 22/N4)

- Change the single construction site (search `push("_tmp")` in
  `src/repair/file/` — `attempt_temp`'s tmp-path builder in `file/mod.rs`
  today) to append `.tmp`; update the contract comment there (suffix now
  matches Starward `ChunkStepBase`).
- Sweep every girpr-repair `{path}_tmp` / `*_tmp` / `foo.dat_tmp` literal:
  `tests/repair/*` (writer, limits, offline, plan, scan, staging,
  machinery incl. its leftover detector), `tests/fixtures/help_long.txt`
  (via the `cli.rs` help wording it pins — `{path}_tmp` in the
  `--repair-mode` help becomes `{path}.tmp`), `README.md` *Write modes*,
  `docs/girpr/{repair-chunk-spec,repair-flow,scope-limitations,development}.md`,
  `src/repair/file/{mod,temp}.rs` comments. **Exclude** `docs/archive/**`
  (frozen) and tools/sync's own unrelated `_tmp` namespaces.
- No dual-suffix behavior: an old `*_tmp` leftover is an ordinary orphan
  (purge/Starward sweep handles it; nothing salvages or renames it).
  **No purge-rule change** (N4 verified `.tmp` strips only rules 4–5
  keep-protection; verdict `Purge` either way). Acceptance: grep for
  `_tmp` in living docs/code (excluding archive + the §9 TEMP docs)
  returns only non-repair hits.

### Step 6 — resume MD5 validation, temp mode only (item 23/N5)

In `src/repair/file/temp/reuse_slice.rs::try_reuse_slice` +
`temp.rs::attempt_temp` + `src/repair/diagnostics.rs`:

1. `attempt_temp`: snapshot the at-open clamped length
   (`let resume_prefix_len = tmp_len;` after the oversize clamp) and
   pass it into `ReuseCall` as a new immutable field. The mutable
   `tmp_len` keeps its current meaning (rollback bookkeeping); the
   snapshot never grows during the run.
2. In the `Resumed` branch (`end <= resume_prefix_len` — the exact slice
   length-trust would have kept): seek the tmp handle to the chunk
   offset, capture the slice via the existing `capture_slice`, and
   compare MD5 to `c.uncompressed_md5`. `W` gains a `Read` bound
   (production handle is opened read+write already; add `Read` impls to
   the test sink doubles). Validation reads must not move `tmp_len` and
   must not truncate anything.
   - Match ⇒ `ChunkOutcome::Resumed` as today.
   - Mismatch / short / read-failure ⇒ `diagnostics` increment (below),
     then **fall through** to the existing salvage-candidate path for
     that chunk only (verified same-file slice first, download last) —
     Starward `ChunkStepBase` semantics. Never delete/truncate the tmp
     for a validation failure; the download path seeks and overwrites,
     and a failed download still rolls back to the chunk offset as today.
3. New diagnostics counter `resume_md5_fallbacks: u64` +
   `record_resume_md5_fallback()` in `diagnostics.rs`, documented as
   distinct from `reuse_io_fallbacks` (whose contract explicitly
   excludes MD5 mismatches). In-place mode is untouched (no tmp file;
   its reuse path in `inplace.rs` does not change).
4. Rewrite the resume-by-length comment block (the old-Starward
   `fs.Length` cite goes; cite `ChunkStepBase.cs` at the pin for the
   MD5-validate-then-fall-through shape) and the S2 comment above
   `try_reuse_slice` per §8 step 7 (in-place/update wording per items
   24/25: girpr salvage is same-file-only by design; new Starward repair
   has no salvage, new update reuse is cross-file — girpr adopts
   neither).
5. Tests: `reuse_slice` unit tests — good prefix ⇒ `Resumed`, counter
   0; corrupt prefix + salvage candidate ⇒ `Reused` from salvage,
   counter 1; corrupt prefix, no candidate ⇒ `Download`, counter 1;
   fix `a_rollback_moves_the_resume_point_back_to_the_failed_chunk`
   (its fixture chunk md5 must be the slice's real digest for the first
   `Resumed` assertion to survive validation; suffix `.tmp`); add a
   repair-writer/limits case: corrupt `.tmp` prefix is re-downloaded,
   correct prefix is not re-fetched (mock `chunk_hits`).

### Step 7 — code-comment retargets, no behavior change (items 9–14)

Retarget every old-pin path/symbol citation in code comments to its
`ae5fcf97` counterpart (findings §B lists each site; re-verify at the
pin, format per `docs/README.md` *Citing code* where the comment asserts
behavior as evidence):

- `app/fetch/src/sophon/{filter,stream,proto,patch}.rs` headers
  (`EnsureSophonManifestFileAsync` → `HoYoPlayService.DownloadManifestWithCacheAsync`
  — note the cache is now **decompressed**; "caches the compressed
  manifest" claims are false and must go).
- `app/fetch/src/hyp.rs` (`BuildUrl` → `BuildHypUrl`/`BuildSophonUrl`;
  deprecated-pair provenance now matches new Starward; `DownloadMode`
  cite path unchanged).
- `app/report/src/emit.rs` (`GameInstallService…` →
  `GameConfigService.SetGameConfigIniAsync` in `src/Starward.GameInstall/`).
- `crates/proto/src/lib.rs` + `.proto` header (done in step 2; generated.rs
  filename note if it changes).
- `crates/util-ini/src/ini.rs` (`read_game_version`, `write_config_ini`,
  `merge_ini` — with §7's table rewrite).
- `src/repair/**`: `file/mod.rs` tmp contract, `temp/sink.rs`,
  `temp/reuse_slice.rs` (step 6.4), `file/mode.rs` (`PrepareStep.cs`),
  `phases/metadata.rs` (likely no-op), `phases/post.rs` header,
  `phases/post/audio_move.rs` (`StepBase.MoveCachedResourceAsync` +
  `ChunkRepairStep`/`ChunkUpdateStep` callers).
- `crates/model/src/region.rs` (`channel_tuple()` pair, `cps()` deleted
  — PD2) and its `tools/capture/src/biz/mod.rs` consumer.

## 9. Step 8 — living-document rewrites (items 2–8, 33)

Rewrite in `docs/girpr/repair-findings-and-verdict.md` (the owner; every
other doc points here): §1 local version/metadata/endpoints, manifest
fetch (decompressed cache) + proto shapes, filtering + legacy fallback
(`-202` never retcode-checked upstream); §2 comparison table all five
rows (repair latest-only + `.tmp`-only salvage, update `_oldChunkDict`
cross-file, hash row `.tmp`) **plus the N6 S2 sentences after the table**
and §4 Reasons 2–3 — with the historical provenance note (same-file at
`df8ae07b`; update-only cross-file born in Step-tree rewrite `747ed10b`,
"0.19.0", 2026-11-24); §3 disk behavior (`.tmp`, per-chunk MD5 resume,
`HardLinkService`/`GameFileDatabase` presence, `DeprecatedFileStep` +
`ConfigIniStep.CleanTempFiles`, `PreMergeStep` deletes-originals wording,
`config.ini` provenance); §5 file index (deleted `GamePackageService.cs`
etc., Dapper/SQLite + Polly libs); §6 **reverse** the persistent claim
(`GenshinHotUpdateStep.WritePersistentFilesAsync` writes the block;
reader `GenshinHotUpdateService.Check*Async`) — girpr's own persistent
handling is unchanged, doc-only. Fix the citation-rules example path
(`Starward.RPC/GameInstall/` → `Starward.GameInstall/`).

Then the dependents: `repair-chunk-spec.md` deprecated-files heading
symbol + `config.ini` provenance (per-biz table is old Starward);
`rust-implementation.md` §3 rows — manifest fetch (after findings fix),
reuse map **relabeled S2** (not new-Starward parity), unit executor
(new repair is `.tmp`-then-move; girpr in-place is its own deviation),
post deletes/config (`game_biz` provenance); `machine-contracts.md`
version-read citation retarget only (S2 text at the reuse contract
unchanged); `scope-limitations.md` `select_manifests` wording if the
signature changed; root `README.md` core-pairing claim softened (item
7) + `.tmp` mentions (step 5); `docs/archive/README.md` forwarding
bullet immediately after the `docs/01 §6` bullet (item 33/N6) — frozen
archive bodies themselves are **never edited**;
`docs/gircap/artifact-schema.md` §7/§8 updated to the upstream key
spellings and raw `type` column, recording the `SCHEMA_VERSION` 3 → 4
bump (PD4); `docs/gircap/spec.md` key mentions follow.
`repair-flow.md` diagram labels for `_tmp` (step 5) ride along.

## 10. Verification gate (item 35, expanded)

Run from the repo root, in this order, all green before §11:

1. Stale-citation grep — zero hits outside `docs/archive/` and the two
   §11 TEMP docs (deleted by then on the re-run):
   `rg -n "df8ae07|Starward\.RPC|GetLocalGameVersionAsync|EnsureSophonManifestFileAsync|DownloadChunksToFileAsync|FromSophonChunkFile|PrepareForInstallOrRepairAsync|ExecuteRepairTaskAsync|ClearDeprecatedFiles" docs app crates src tools tests`
   (`docs/archive/` hits are frozen evidence — expected, ignore them;
   `TEMP-update-predownload-findings.md` has zero Starward mentions.)
   Also grep `TEMP-starward` tree-wide: living docs/comments must never
   cite the TEMP pair.
2. Every new Starward citation re-read at `ae5fcf97` (path, symbol,
   line, full hash, GitHub link — `docs/README.md` *Citing code*).
3. `git submodule status` shows `ae5fcf97…` for Starward, tree clean
   apart from intended files; Collapse pins untouched.
4. Test/lint gate per `docs/girpr/development.md` *Build checks*:
   `cargo clippy --workspace --all-targets`,
   `cargo check --workspace --lib --bins --all-features`,
   `cargo nextest run --workspace`, then
   `cargo check -p girsync -p gircap -p girsync-cache-json` and the
   gircap suites explicitly (proto consumers are not default members),
   `cargo nextest run --release -p girpr-log` (unchanged but in the
   gate), finally `pwsh -File tests/scripts/clean-target-copies.ps1`.
   Pay special attention to: `crates/proto/tests/generated_surface.rs`,
   capture dump/paths/blob-props tests (PD4: new keys, schema 4,
   pre-bump readers still honest),
   `filter.rs` + `hyp.rs` fixture tests (§6.4), `crates/util-ini` bump
   tests (§7), repair resume/suffix tests (§8), help-text fixture.
5. Artifact bridge (`tests/artifact_repair_bridge.rs`, `#[ignore]`d):
   this sync changes temp/resume behavior, so run it if a bundle is
   available (`cargo build -p gircap`, then the §Testing commands);
   if no bundle exists, say so in the commit message rather than
   silently skipping.
6. Smoke if a local install is available: `--print-plan` / `--dry-run`
   (writes nothing). Optional, never blocking.

## 11. Commit, then cleanup: delete this plan + findings, seed the research doc

**Commit 1 (implementation, PD5):** pin + steps 2–8 in one commit, e.g.
`sync(starward): bump pin to ae5fcf97; category selection, proto names, .tmp resume validation`.
Body: decision summary by findings item, deliberate keeps, gate results.

**Cleanup (commit 2)** — only after §10 is green on commit 1:

1. Create `docs/girpr/TEMP-starward-sync-post-implementation-research.md`
   containing, verbatim in substance from the findings doc's research
   note: **R3** (hardlink dedup / `PreMergeStep` / `ChunkPredownloadStep`
   — what they do, disk saving on GI installs, in-place-repair hazard,
   purge keep-list needs; future adopt/defer decision) and **R4**
   (local-res cache move + `CutsceneBlockList.jsonl` — config fields,
   whether live GI config populates them, plumbing cost; future
   adopt/defer decision). Append a "Residuals found during
   implementation" section: one entry per surprise (the PD3
   empty-build extension if it shipped, any findings-vs-pin discrepancy
   §0 stopped on, any PD4 pre-bump reader that could not keep accepting
   old keys), each stating
   what was decided anyway and what research remains. Header states:
   temporary seed created by the sync cleanup; not a contract; research
   outcomes fold into the owning living docs and this file is then
   deleted — the same lifecycle as the pair it replaces. It is **not**
   added to the `docs/README.md` index (same treatment the findings doc
   and this plan received).
2. `git rm docs/girpr/TEMP-starward-sync-plan.md docs/girpr/TEMP-starward-sync-candidate-changes.md`
   — `TEMP-update-predownload-findings.md` stays.
3. Re-run §10.1's greps (now the TEMP pair is gone: zero hits outside
   `docs/archive/`) and a fast `cargo nextest run` sanity pass (doc-only
   change; full gate already ran on commit 1).
4. Commit, e.g. `docs(girpr): retire Starward sync plan and findings; record post-implementation research`.

## Acceptance checklist (findings item → done when)

- [ ] 1 Pin at `ae5fcf97`, landed only with the bundle (PD5).
- [ ] 2–8 Living docs §1–§6, chunk spec, rust-implementation (S2
      relabel + N6 sentences), machine-contracts/scope-limitations
      retargets, root README softened; §6 persistent claim reversed.
- [ ] 9–14 All code-comment citations true at the new pin.
- [ ] 15 `cps` never created, existing preserved (PD2); 17
      `sdk_version` omit-if-missing, passthrough-if-present incl. empty;
  18/19/20 confirms are comment-only.
- [ ] 16 Category rule + N3 fallback/fail (`warn!` only, no SUMMARY
      key), PD3 empty-build fail; `--audio` surface unchanged.
- [ ] 21 Proto verbatim + PD1 enum (`== 0x40` only) + PD4 upstream
      artifact keys with `SCHEMA_VERSION` 3 → 4 and readers audited.
- [ ] 22 `.tmp` everywhere, no dual-suffix, no purge change.
- [ ] 23 Temp-mode resume MD5-validated per chunk, fallthrough to
      salvage→download, `resume_md5_fallbacks` counter; in-place same.
- [ ] 24 Salvage kept; 25 cross-file **not** adopted, S2 documented
      with `747ed10b` provenance; 26/27/30/31 kept/confirmed.
- [ ] 28/29 Untouched (seeded as R3/R4 in the post-implementation doc).
- [ ] 32 Tests flipped/added per §§6.4, 7, 8; suite green.
- [ ] 33 Archive bodies untouched; forwarding note added.
- [ ] 34 `TEMP-update-predownload-findings.md` untouched.
- [ ] 35 §10 gate green; §11 two commits; TEMP pair deleted;
      post-implementation research doc created.
