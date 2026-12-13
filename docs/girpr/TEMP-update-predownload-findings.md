# TEMPORARY FINDINGS — update / predownload research (Phases 1–2)

> **TEMPORARY FILE — FINDINGS ONLY, NOT A PLAN. DELETE WHEN THE REAL DESIGN
> DOC LANDS.** Written 2026-12-14 on branch `update-mode` @ `3c569912` from
> (a) three dispatched research passes over this repo + references,
> (b) quantification of the local `gircap` capture bundle, and
> (c) a minimal live read-only probe (method in §7). Numbers below that are
> marked *measured* were computed this session; anything else is labelled
> with its source. Phase 3 (Patch/LDIFF executor) is **deferred by decision** —
> §6 records only the research needed to revive it later.

Decisions already taken (not findings): Phase 3 deferred. Phases 1–2 proceed
(Below). Staging format need **not** match either launcher — §3 recommends a
`girpr`-native format. Live API access is available for experiments, but
research must not download whole game assets (the §7 probe stayed at
manifests + ≤48-byte range samples).

---

## 1. Headline measured results (7.1.0 → 7.2.0, hk4e_global + hk4e_cn)

Both regions live at `main.tag=7.2.0`, `diff_tags=["7.1.0","7.0.0"]`,
`pre_download=null` (*measured live*, and identical in the 2026-11-27 capture
bundle and the 2026-11-23 archive probe). Patch-vs-chunk wire cost for the
7.1.0 → 7.2.0 step, game + en-us together:

| | chunk-diff wire | patch/LDIFF wire |
|---|---:|---:|
| changed files | 18,602,018,221 B | 4,138,236,182 B (Patch slices only) |
| added files | 4,169,121,925 B (compressed) | 4,286,250,680 B (literal slices, uncompressed) |
| **total** | **22,771,140,146 B** | **8,424,486,862 B** |

Patch wire is **37% of chunk wire** for this pair — but the entire saving is
on *changed* files (patch slices are 22% of chunk-diff there); on added files
patch is ~3% *worse* (literal uncompressed copies vs compressed chunks).
Per-field patch slices from-tag 7.1.0 (global): game 7,887,653,763 B over
1,177 files (1,097 Patch + 80 CopyOver, 95 bundles); en-us 536,833,099 B
(35P+2C, 8 bundles); zh-cn 440,898,004 B; ja-jp 626,297,656 B; ko-kr
498,589,108 B. From-tag 7.0.0 is roughly 1.8× the 7.1.0 figure (game
14,067,868,494 B).

Chunk side (*measured from bundle* `artifacts/hk4e_global/7.1.0__7.2.0/20261127T020433.687001Z`,
untracked/local-only): game changed D_chunk 14,745,893,409 B, en-us changed
3,856,124,812 B; 647 changed files at ≥90% download ratio = 8.35 GB pool
(repacked `.blk` / audio `External*.pck` / `BeydBanks*.pck` / two 350 MB
`.usm` at 100%). Patch-length/target median: game 0.186 (p90 = 1.0, max 3.625 —
many small files patch at ≥ file size), audio 0.053–0.064 for tag 7.1.0.

## 2. Open questions §5 — disposition

### Q1 patch-vs-chunk sizes — **settled for 7.1→7.2** (see §1)

One pair only; a second pair would test generality, and `pre_download`-target
figures do not exist yet (§5). The only byte-level proof in-tree:
`cri_mana_vpx.dll` in the bundle (99.65% same-offset bytes; chunk mode
downloads 368,209 compressed B to fix 0.35% of bytes).

### Q2 slice encoding — **settled for the current build**

Live 48-byte header samples, every `(kind × tag)` cell in game + en-us
(both regions same shape):

- **Patch slices**: `HDIFF13&\0…` — HDIFF13 with **empty compressType**;
  all four sections stored raw. `diff_download.compression=0`,
  `compress_mode=0` on every manifest in both regions.
- **CopyOver slices**: literal new-file bytes (`AKPK` = `.pck` header,
  `Blb\x03` = `.blk` header), `patch_length == file size`.

Cross-check with reference libraries (research pass): both Starward
(Snap.HPatch) and Collapse (SharpHPatchZ) accept **only HDIFF13**; Starward's
`PatchZstandard` handles raw-section HDIFF13 via its `compressedCount==0`
bypass and zstd-compressed sections via its `is_can_open("zstd")` gate. The
Starward-vs-Collapse CopyOver divergence resolves to: `compression=1` would
mean HDIFF13(+zstd) slices including oldSize=0 CopyOver slices — which
Collapse's `HDIFF`-magic sniff handles and Starward's flag branch handles —
but **that case does not occur in the current GI build**. Consequence for a
future Phase 3: a pure-Rust HDIFF13 applier needs **no decompressor at all**
for current slices (sections raw); zstd section decode is future-proofing,
not a requirement. Still unmeasured: whether a `pre_download` patch build
(or another biz/game) ever uses `compression=1` / SF20 — would need a fresh
capture in that window.

### Q3 bundle packing + Range — **settled**

- Bundles are per-matching-field (zero ids shared across fields), 230 for
  game (both from-tags), median 77,430,047 B, max 420,633,792 B; audio
  bundles median ~60–65 MB. Bundles are almost always single-tag (5 multi-tag
  exceptions in game, with overlapping slices).
- Slices **tile bundles exactly** (225/230 game bundles partition with no
  gaps/overlaps; audio fields 20–23 of 20–24 exact). Whole-bundle download
  waste per needed tag measured **ratio 1.000** in every field — the
  references' whole-bundle approach wastes nothing on this build, and a
  Range-slice fetcher would save staging space, not network.
- **Range is honored**: every sample returned `206` + `Accept-Ranges: bytes`
  with `Content-Range` total == `patch_file_size` (*measured live*).
- HDIFF13 applying needs random-access reads on diff and old file
  (4 independently-read sections), positional writes — a sequential-only
  reader exists only for SF20. Whole-bundle local staging (references' v1
  shape) remains the simple Phase-3 design; Range-per-slice is an optional
  refinement that trades staging space for request count.

### Q4 Rust hdiffpatch options — **recorded, deferred with Phase 3**

No usable crates.io crate exists (API searches return binary-wrapper crates
that don't bundle `hpatchz`; `hdiffpatch-rs` 404s). Ranked options from the
research pass:

1. **Own pure-Rust HDIFF13 applier** in-workspace (`Read+Seek` slice + old →
   `Write`), porting the well-specified header/4-section/covers/RLE logic.
   With Q2 settled (raw sections), no decompressor needed today; workspace
   `unsafe_code="deny"` preserved. Needs upstream-generated test vectors.
2. **Vendored C HDiffPatch via `cc`** (own `hpatch-sys`, following the
   kachina-installer pattern: compile upstream `patch.c` only, Rust zstd
   callback). Needed only if a future capture shows SF20/W26 or non-zstd
   compressed sections.
3. Fork `TwintailTeam/hdiffpatch-rs` (git-dependency, path-based API) —
   dev-time oracle at best.
4. Shelling out to `hpatchz.exe` — rejected for production (process per
   slice, distribution burden).

### Q5 renames — **zero in this pair; ordering design recorded**

- Whole-file renames 7.1→7.2: **0** in chunk manifests (no added file's
  `(md5,size)` exists at any old path and vice versa) and **0** in live patch
  manifests (every `original_file_name == file`). Residual added↔removed
  chunk overlap: 6 chunks total — churn residue, not renames. Deletes are
  game-only (29 files for tag 7.1.0, 12 for 7.0.0); audio manifests have none.
- Consequence: the earlier idea of rename-by-MD5 copy as a Phase-4 extra has
  **measured value zero on this pair** — do not build it on this evidence.
  Cross-path chunk reuse generally is also worthless here (5,932,044 B =
  0.04% of game D_chunk); a global cross-file reuse index is not justified.
- Both references apply patches in parallel with **no rename ordering**:
  Starward silently produces a wrong/missing target on a chain `A→B, B→C`
  (and deletes the source immediately); Collapse detects the hash mismatch
  and re-downloads in full. If Phase 3 is revived, use stage → commit →
  delete ordering: parallel stage (read-only sources, temp siblings, source
  hash gate), then publish, then delete server deletes + inferred renames
  minus every target path, last and sequential. Collapse's `.diff_ref`
  blank-file mechanics (sniff `HDIFF` → patch vs synthesized empty file)
  are documented in the research pass; with Q2 settled (CopyOver is literal
  live), girpr should route by manifest fields + output MD5 gate, keeping a
  *fallback* (never literal-trust) if a slice surprises.

## 3. Phase 1 findings — staging format (girpr-native recommendation)

Full survey in the research pass; essentials:

- **Key blobs by content identity, not chunk id.** Chunk `id` is a
  build-scoped locator: gircap already warns "two builds declare this chunk
  id with different content" (`tools/capture/src/blobs/mod.rs`), and replay
  keys manifests by `(build_id, id)`. Girpr's canonical identity is
  `IdentityKey = (uncompressed_md5, uncompressed_size)`
  (`crates/chunk-identity`). Starward's `chunk/{id}` naming is therefore
  **not** copied.
- **Layout**: `--staging-dir` (user-chosen, may be another volume) containing
  `girpr-staging.json` (`{"format":1}` marker), `girpr.lock`, and
  `blobs/<md5[0..2]>/<uncompressed_md5>_<uncompressed_size>.zst` — compressed
  bytes exactly as served. Filename-as-index: O(1) lookup from a
  `SophonChunk`, no redb, no sidecar index, no `.verified` files (atomic
  rename of a fully-gated temp *is* the marker, matching girpr's
  resume-by-verification philosophy). 256 shards avoid ~113k-entry dirs.
  No per-blob metadata: no chunk id, compressed md5, url_prefix, target
  version, or biz in the store — stale blobs are self-validating garbage
  (consume gate re-verifies against the current manifest), reclaimed by
  sweep/manual deletion. Cross-version/cross-biz sharing is then free.
- **Gates**: stage-time — stream to a `ClaimedTemp` in the shard dir
  (existence of the final name ⇒ skip fetch; finals are never torn),
  enforce compressed-size cap on arrival, then one decode pass checking
  finished frame + decoded size/MD5 == declared (compressed-MD5 mismatch
  alone doesn't block if decompressed gate passes), `sync_all`, rename.
  Consume-time — stat, stream through the *same* `HashingWriter` sink as
  network, post-stream size+MD5 gate; any failure → sink restart → network
  fallback; proven-corrupt blob unlinked best-effort.
- **One seam**: inside `write_downloaded_chunk`
  (`src/repair/file/temp/sink.rs`) before the download-meter reservation.
  Covers temp, inplace-ordered, inplace-window, and verify-redo paths with
  no writer restructuring. Source precedence: already-correct (scan) →
  local reuse slice → **staged blob** → network. Staged hits charge write
  meters, not download meters. Plan estimate becomes
  `!local.contains(c) && !staged.contains(c)` (staged set enumerated
  best-effort at plan time, mirroring `local_reuse_map`'s contract).
- **Keep on consume** (delete-on-consume breaks redo/retries/shared chunks);
  sweep only girpr's own temp pattern (under store lock, at stage start)
  and proven-corrupt blobs. Writer runs take the store lock
  (`girpr_lock::Lock` on the staging dir — reuse, exit 3 if held); consume
  is lock-free (atomic rename ⇒ absent-or-complete).
- **Refuse `--staging-dir` overlapping `--game-path`** (either direction,
  after path resolution): purge walks only the game dir and `keep_set`
  cannot express a subtree keep, so an in-game store would be deleted by
  any purge-enabled run (`staging/` is an explicit test case in
  `src/repair/purge.rs`). Outside-game staging needs zero purge changes.
  Foreign non-empty dir without marker ⇒ refuse; read-only runs never
  create anything in the store.
- **Do not write Starward's `predownload=` config key** in Phase 1:
  `write_config_ini` preserves it today, but writing it would tell the
  official launcher a predownload is complete while blobs sit in a layout
  it cannot consume. Record the target in logs/report only (conditional-append
  SUMMARY/PLAN keys; unflagged runs stay byte-identical).
- **Ceilings**: no new `Limits` field in Phase 1 (avoids fast-resume
  `Fingerprint`/`CONFIG_REVISION` churn). Stage-time network is bounded by
  existing `--max-download-bytes` (pre-flight Σ distinct missing compressed
  sizes + runtime live meter). `--staging-dir` is environmental (like
  `--plan-out`'s path): allowed under `--resume`, never fingerprint-recorded.
- Suggested home: new leaf crate `app/staging/` mirroring `app/fast-resume/`'s
  shape (paths/lock/enumerate/publish; no repair policy).
- **Unresolved for the planning stage**: target package. True predownload
  targets `branch.pre_download`, which is `null` live today (and was null in
  both local captures) — staging against `main`'s old→latest diff is
  testable now and doubles as a general repair cache-warmer, but is not
  predownload in the launcher sense. `HypClient::chunk_build` is already
  generic over `GameBranchPackage` and `GameBranch.pre_download` is already
  deserialized (currently unused); the metadata phase is main-only today.
  Decide at planning time: main-only v1, or both packages behind the flag
  with the pre_download path exercised only when the branch appears.

## 4. Phase 2 findings — `--update` trust-skip (chunk path only)

- **No new executor.** Update = repair planning plus one shortcut: files
  whose old `(md5,size)` == new `(md5,size)` (both from server manifests)
  are skipped **without reading the target**. The reuse map must retain old
  file `(md5,size)` alongside chunk entries (manifests carry them;
  `build_local_chunk_map` discards them today).
- **Measured headroom**: 1,760 of 2,892 common files are identical;
  game identical files total 93,120,828,888 B uncompressed — that's the
  full-read volume a trust-skip avoids vs repair's per-file scan.
  Changed files (1,132) go through existing inplace/temp writers verbatim.
- **Risk is explicit**: a corrupt file under a correct `config.ini` version
  passes update silently (changed files are still slice-MD5-gated per chunk
  and whole-file-MD5-gated at the end; unchanged files are simply trusted).
  `--check-only` remains the detector. This is the references' bargain and
  must be opt-in (`--update`), never default.
- **Degradation**: local build unavailable (-202) ⇒ no old manifest ⇒
  trust-skip impossible ⇒ degrade to plain repair planning (never refuse).
  Deletes in update mode key by from-tag (patch `delete_tags[local]` +
  old-only paths) instead of repair's union-all-tags sweep policy.
- **Open for planning**: trust is output-affecting, so unlike `--staging-dir`
  it cannot be purely environmental under fast-resume — decide whether
  `--update` joins the `Fingerprint` (with `CONFIG_REVISION` bump) or simply
  conflicts with `--resume`/`--fast-resume` in v1. Persistent tier is
  unaffected (its files are already individually gated).

## 5. Captured-data inventory (what exists vs had to be probed)

- **Local bundle B** (above): full chunk manifests both versions, per-file
  `D_chunk` for all 2,892 common paths (`diff/candidates.json`), patchmaps,
  6 materialized files — but **zero patch data**: gircap never calls
  `getPatchBuild` (45 requests, all GET; closed request-kind vocabulary
  `api|manifest|chunk|probe`). Extending gircap to capture patch bodies +
  bundles touches `tools/capture` hyp/http/record/emit/select + schema
  version + artifact-bridge's synthesized empty patch build. Only needed if
  Phase 3 is revived or a `pre_download` capture is wanted; the §7 ad-hoc
  probe was enough for Q1–Q3/Q5 numbers.
- **Archive probe** (`docs/archive/persistent-sophon-research/`): a real
  `getPatchBuild` was fetched 2026-11-23 (`patch_id=ZUfqimmnrF7f` — same
  build as today's live probe), but bodies were discarded and the saved
  JSON head truncates mid-`compression` key. Superseded by §7.
- **Girpr product today**: `get_patch_build` + `PatchBuild` DTO exist but
  `ManifestUrl` drops `compression`/`encryption` and `PatchBuild` drops
  `stats`; `fetch_patch_deletes` keeps only `delete_tags` (proto surface for
  `patches[]` is already vendored and entry-capped at `MAX_PATCH_ENTRIES =
  1<<20`, ~200× headroom over the real 901,266 B game patch manifest).
  `DOWNLOAD_MODE_LDIFF` is currently rejected at metadata time (exit 1) —
  relaxing that is a Phase-3 concern only.
- **Absent everywhere**: any `pre_download` package capture (branch field
  null in Nov + Dec samples), any second version pair (rename chains,
  second-entry `diff_tags` behaviour), any bundle with `compression=1`.

## 6. Phase 3 (deferred) — research residue

Recorded so revival starts warm: encoding matrix (§2/Q2), bundle packing +
Range (§2/Q3), Rust options ranking (§2/Q4), rename ordering design
(stage→commit→delete, §2/Q5), gircap capture extension points (§5), and the
per-file method-selection rule (patch only when it beats chunk-diff for that
file *and* source verifies *and* temp space fits the plan estimate; chunk
inplace fallback on any patch failure, Collapse-style downgrade). The
measured 2.7× wire saving (§1) means revival is a real option when the
temp-space + dependency costs are acceptable — it is not needed for
Phases 1–2.

## 7. Live probe method (reproducibility)

Stdlib-only Python (urllib + `compression.zstd`), script and outputs in
`E:\Symlinks\Temp\opencode\girpr-patch-probe\` (`probe_patch.py`,
`analyze.py`, `out/` — **temp dir, may be cleaned; this file carries the
numbers so nothing is lost**). Per region (`hk4e_global`, `hk4e_cn`):
`GET getGameBranches`; `POST getPatchBuild` for the `main` package
(no `pre_download` existed to probe); fetched the 5 patch manifests
(~230 KB total); computed all §1–2 statistics from the decoded protos;
took 16 B Range samples per `(field, kind, tag)` cell (full 48 B headers
for game + en-us). **No patch bundle was downloaded whole and no game
assets were fetched** — worst single response is the 199,587 B game patch
manifest. Patch build ids for cross-checking a rerun: global
`build=msj5r4DqSLOw patch=ZUfqimmnrF7f`, cn `build=asDgc67wRUeO
patch=meL6zdfp3oJS`, both `tag=7.2.0`. Rerun before the next version roll
changes the numbers.

## 8. Corrections to earlier analysis in this session

Recorded so the planning stage doesn't re-derive them:

1. Chunk `id` is **not** a safe content key across builds (gircap conflict
   warning) — §3 keys staging by `(uncompressed_md5, uncompressed_size)`.
2. Whole-bundle download waste is **not** a concern for GI (measured 1.000);
   Range-slicing is a space optimisation, not a network one.
3. The Starward/Collapse CopyOver divergence is **moot live**
   (`compression=0`, raw HDIFF13 sections, literal CopyOver) — §2/Q2.
4. Rename-by-MD5 copy and global cross-path chunk reuse have **measured
   value ≈ 0** on the only real pair available — dropped from Phase 4 ideas.
5. Delete-on-consume staging cleanup is **wrong** (redo/shared chunks);
   keep-on-consume + sweep is the shape — §3.
6. `predownload=` config key must **not** be written by a girpr-only store
   (launcher desync) — §3.
7. D_patch saving is **larger** than the earlier qualitative estimate
   (8.42 vs 22.77 GB) — relevant only when Phase 3 is revived.

## 9. Open items handed to the planning stage

1. Phase 1 target package: `main`-only staging vs `pre_download` plumbing
   (§3) — testability vs launcher semantics; `pre_download` is null today.
2. Phase 2 fast-resume interaction: fingerprint the trust flag (with
   `CONFIG_REVISION` bump) or conflict it with resume modes (§4).
3. `--staging-dir` validation UX details (empty/whitespace, foreign dir,
   marker mismatch all refuse — exact exit classes to pin in contracts).
4. Whether predownload/staging composes with `--with-persistent` in v1
   (recommendation from survey: persistent tier untouched by staging;
   predownload run mode should simply not fetch dispatcher state).
5. PLAN/SUMMARY key names for staged/staging figures (conditional-append
   discipline; exact spellings belong to the plan doc).
6. A `pre_download` capture when the branch next appears (rerun §7 probe
   against the pre_download package; ~15 min of metadata-only work).
