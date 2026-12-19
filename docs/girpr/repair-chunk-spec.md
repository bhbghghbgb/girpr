# Repair spec - Repair-by-Chunk (language agnostic) - GI low-disk patcher

Goal: bring a possibly-corrupt, possibly-any-older-version GI install to the current live
version with minimal extra disk usage, unattended (args + exit code + logs).

This file owns the algorithm; the launcher evidence is in
[repair findings and verdict](repair-findings-and-verdict.md), the citation rules for
reference-project claims are owned by [`docs/README.md`](../README.md) ("Citing code"), and the
Rust mapping is in [`docs/girpr/rust-implementation.md`](rust-implementation.md).

Non-goals (v1): hdiff/patch-diff updates, 7z package installs, patch-mode predownload, speed
limit, SDK/WPF downloads, quota dialogs, hardlinks, UI/progress bars.
(Chunk *staging* to the `pre_download` package — `--staging-dir`/`--stage-only`/`--predownload`
— and the `--update` trust filter are caller-level source/plan choices around this algorithm,
owned by [machine contracts](machine-contracts.md); the per-file algorithm below is unchanged
except for the staged source tier in Step 6.)

## 0. Constants (GI)

HYP and Sophon hosts, launcher/game ids and channel tuples live in
`crates/model/src/region.rs` (`Host::hyp_base` / `Host::sophon_base`,
`Region::endpoints` / `channel_tuple`) and change only with that code; the
launcher evidence behind them is [repair findings and verdict](repair-findings-and-verdict.md)
§1. Audio matching fields are `zh-cn, en-us, ja-jp, ko-kr` (plus `mini-*`
variants, treated as audio; base field is `game` — Step 3 owns the filter).
Hashes are lowercase-hex **MD5**: every file and chunk carries `(size, md5)`,
chunks additionally `(offset, compressed_size, uncompressed_size,
compressed_md5)` — the `SophonChunkManifest` fields in
[repair findings and verdict](repair-findings-and-verdict.md) §1.

## 1. Inputs / outputs

`--help` is the single authority for exact flag spellings and defaults;
[machine contracts](machine-contracts.md) is the single authority for
exit-code assignments and report keys. Exit codes and defaults mentioned below are shorthand
for the outcome this algorithm requires, not a second CLI reference.

Inputs: `game_dir`, `biz ∈ {hk4e_cn, hk4e_global, hk4e_bilibili}`,
`audio_langs ⊆ {zh-cn,en-us,ja-jp,ko-kr}` or explicit empty (game-only; Step 1
owns the omitted-flag default and the scan-file rules), and the run flags
(`--purge-before`, `--purge-after`, `--check-only`, `--dry-run`, …). Flag
spellings, aliases and defaults are owned by `--help`, and usage-error classes
and exit assignments by [machine contracts](machine-contracts.md); this
spec states only the outcome each input requires.
Outputs: the game at the latest version, `config.ini:game_version=<latest>` on
a fully verified run, the record stream (begin `REPORT`, Step 2.5; `PROGRESS`
ticks and a `PLAN` line when asked; final `SUMMARY`, all mirrored to the log)
and the exit code. Numeric exit-code assignments are owned by
[machine contracts](machine-contracts.md) and drawn, with the fatal-vs-counted split, in
[`repair-flow.md`](repair-flow.md) ("L0 — Exit-code decision map"): fatal errors carry their class at the
raise site (`config::RunFailure`, `FATAL` only, no `SUMMARY`); per-file verify
failures are the exception — counted across files into `Ok(summary, 3)` with
`SUMMARY … failed>0`, post-phase skipped. Step 8 reports the summary shape.

## 2. Procedure

### Step 0 — Prepare `game_dir`
1. A missing `game_dir` means a fresh install (local version = none). The plan half only
   canonicalizes the path; `create_dir_all` is deferred to `prepare_install` in the execute
   half, so a run that refuses in the plan half leaves nothing behind.
   The files-cleanup is NOT run here: its expected set needs the latest manifest
   paths (Steps 3–4), so `--purge-before` executes as Step 5.

### Step 1 — Read local state
1. Parse `game_dir/config.ini` for `game_version=` (last match wins); a missing
   file or no match → `none`. A file that exists but cannot be read is an error
   (exit 1), not a fresh install: treating it as one would let the post-phase
   overwrite the version record.
2. Read `res_category_dir` ignore list if game config names it (see step 2): file of JSON lines
   `{"category":"<matching_field>","is_delete":true}` → ignore set. An absent file is an
   empty set; an unreadable one is an error. Same rule for the blacklist file.
3. Determine effective audio langs: explicit `--audio` wins, including `--audio none`
   (explicit empty = game-only, scan file overwritten with an empty list); an omitted flag
   keeps the detected selection. The scan file comes from the server's
   `audio_pkg_scan_dir` and holds display names (`Chinese|English(US)|Japanese|Korean`
   → `zh-cn|en-us|ja-jp|ko-kr`). An **absent** scan file — or an unconfigured scan dir —
   defaults to `{en-us}` so automation gets a launchable game; an **unreadable** file is
   an error, never a silent default. A **readable empty** file is the game-only selection
   written by `--audio none` and is kept as-is (`resolve_effective_audio`). A non-empty file
   whose lines name none of the supported display names is also an error (exit 1) naming
   the file and the first unrecognized line — an empty result would read as game-only
   and hide the selected language from the purge keep set. An unrecognized line beside
   a recognized one is warned and ignored; a leading UTF-8 BOM is stripped before
   parsing. A file whose only content is a BOM is non-empty and is refused; genuinely
   blank lines are game-only.
   Write the scan file back when an explicit selection was given (including `none`),
   except in `--dry-run` / `--check-only` / `--print-plan` (no writes) or when the scan
   dir is unconfigured. The write happens in the execution phase, after every refusal
   in the plan half, so a refused run leaves the install untouched. It is atomic
   (temp + rename in the same directory).

### Step 2 — Fetch server metadata
1. `GET getGameConfigs?launcher_id=&language=&game_ids[]=` → pick entry for game id. Keep:
   `audio_pkg_scan_dir, audio_pkg_cache_dir, audio_pkg_res_dir, res_category_dir,
   blacklist_dir (+enable_resource_blacklist), default_download_mode`. Assert chunk-capable:
   `default_download_mode` must be exactly `DOWNLOAD_MODE_CHUNK` (the only value this tool can patch — `DOWNLOAD_MODE_FILE` and
   `DOWNLOAD_MODE_LDIFF` need the 7z/hdiff paths v1 does not implement). Anything else, including
   an empty/missing value, aborts with exit 1 rather than failing later at `getBuild`.
2. `GET getGameBranches?launcher_id=&language=&game_ids[]=` → pick entry for game id →
   `main{package_id,branch,password,tag,diff_tags[]}`. `latest = main.tag`.
3. `GET getBuild?branch=&package_id=&password=` (no `tag`) → latest chunk build
   `{build_id,tag,manifests[]}`. If server returns retcode -202 → abort (GI must be chunk mode).
4. If local version known: `GET getBuild?...&tag={local}` → local chunk build, best-effort
   (failure → proceed with `local=null`; costs only dedup, not correctness).
5. Emit the begin `REPORT` line to stdout (mirrored to the log), so a parser sees
   the on-disk version and the target version before any repair starts:
   `REPORT local_version=<v|none> latest_version=<latest> biz=… exe=… download_mode=… branch=… package_id=… build_id=… audio_langs=… diff_tags=…`
   (`local_version` and the effective `audio_langs` from Step 1; the rest from
   the calls above — API-sourced, not from config). Under `--output json` this is
   a JSON object instead.
6. `GET getGameDeprecatedFileConfigs?...&channel=&sub_channel=` → deprecated file names
   list. This call is fetched best-effort during the plan phase, never in
   `--check-only`/`--print-plan`, and in `--dry-run` because the execute-half stale-file
   sweep lists the deletes it would make; a failure only warns. `channel`/`sub_channel` are the
   **per-launcher** pair (cn `1/1`, global `1/0`, bili `14/0`, i.e. `LauncherConfig.Channel` /
   `.SubChannel`) — the list is filtered by them, so sending the global pair for cn/bilibili
   returns the wrong set. It is the only one of these API calls that carries them.

Each HYP response is `{"retcode":0,"message":"...","data":{"<node>":...}}`; `retcode != 0` → error.

### Step 3 — Fetch + verify + parse manifests (latest [+ local])
For each wanted manifest in latest build (filter: drop `matching_field ∈ ignore_set`; drop every
`*-??` audio field except selected audio langs; keep `game` + selected):
1. `manifest{id,checksum,compressed_size}` + `manifest_download{url_prefix}`, `chunk_download{url_prefix}`.
2. Download `GET {manifest_prefix}/{id}` (single GET, retried with jittered exponential backoff).
3. The blob is **streamed**: it is zstd-decoded as it arrives into a buffer sized by the
   API's `uncompressed_size`, so the compressed body is never resident and the decode never
   has to grow the buffer → compute MD5 of **decompressed** bytes → must equal `checksum`
   (case-insensitive); mismatch → retry the whole fetch with jittered exponential backoff → still
   mismatch → abort (exit 2).

   The reported size is a **hint, not a promise**: it is a raw number out of the API's JSON
   and nothing has checked it, so it only ever sizes the buffer (clamped). A blob bigger than
   the hint grows the buffer; a wrong number cannot ask for an impossible allocation.
4. Protobuf-decode `SophonChunkManifest{chunk_files: [{file, chunks:[{id,uncompressed_md5,offset,
   compressed_size,uncompressed_size,unknown:uint64=6,compressed_md5=7}], type, size, md5}]}`
   (upstream field spellings, kept verbatim locally; keep opaque field 6 `unknown`;
   `compressed_md5` is tag 7; `type` is `0` for a file, `0x40` for a folder).
   Drop folder (`type == 0x40`) entries from the work list (create dirs on demand instead).
5. Same for the local build if present (used only for chunk reuse, §Step 4). Cache manifests outside
   `game_dir` (e.g. system temp keyed by manifest id) or keep in memory; never store in `game_dir`.

### Step 4 — Build work list
For each latest file `F{path,size,md5,chunks[]}`:
- Once the blacklist/scope/dedup filters have run, every surviving non-folder
  entry is range-validated: a negative `size`, a
  negative chunk `offset`, `uncompressed_size` or `compressed_size`, an
  `offset + uncompressed_size` overflow, or a chunk end past `size` is a plan
  error (exit `2`) **before any mode runs**, including `--check-only`,
  `--dry-run` and `--print-plan`. A zero-size chunk is still allowed and is
  dropped from the work list; a negative one is refused, not dropped. An entry
  the filters exclude cannot block the rest of the plan. The same eligibility
  decides the manifest-phase content validation (Step 3): a surviving entry
  whose chunk declares a negative `compressed_size`, an `uncompressed_md5`
  that is not a 32-digit digest, an empty id, or an identity conflicting with
  another entry carrying the same chunk id — or the same range under a
  different digest — is refused there as a metadata error, before any write.
  A gap or a partial overlap is not refused: the writers zero-fill the gap
  and let the later chunk win the shared range, judged by the whole-file
  digest either way.
- `local_F` = same `path` in local build manifest (may be absent/different).
- Build `chunk_plan[]`: for each chunk `C{offset,uncompressed_size,uncompressed_md5}`:
  `reuse = (local_F contains chunk with same (uncompressed_md5, uncompressed_size))`
  → record `(reuse_path=game_dir/local_F.path, reuse_offset)`, else `reuse=null`.
  (Cross-file dedup by md5 is allowed but optional; same-file covers the common GI cases.)
- If blacklist enabled and `game_dir/{blacklist_dir}` exists (JSON-lines `{fileName}`),
  drop listed paths from the work list. They stay part of the expected install:
  the files-cleanup keeps them (Step 7), so a blacklist entry excludes repair,
  never the file itself.

### Step 5 — Files-cleanup before (reclaim space before repairing)
Optional `--purge-before` (Collapse `GenshinInstall.GetUnusedFileInfoList` parity —
evidence in [repair findings §3](repair-findings-and-verdict.md#3-disk-space-behavior-the-deciding-factor)): run the
§Step-7 cleanup *now* — after the plan exists, before any repair — to free space
for the repair itself. Same file set as `--purge-after`; only the timing differs.
Counts to `deleted_extra_bytes`; `--dry-run` only logs; skipped entirely in
`--check-only` (verification must not delete). The per-pass dry-run listing
rules are owned by [machine contracts](machine-contracts.md) ("Read-only modes").

### Step 6 — Repair files (bounded parallelism, resume-safe, idempotent)
Concurrency: one bounded spawn/join window over **units** — base files and persistent
assets — (`repair::jobs::run_units`, at most `jobs` in flight, one progress ticker).
A base-file unit is the steps 1–6 sequence below; a persistent-asset unit has the same
verify → repair → reverify shape: `hotfix_is_intact` → skip, else download → size/hash
gate → atomic publish → mandatory re-read. Both kinds share the one `--jobs` window and
one ticker, so a disk-bound verification overlaps a network-bound download on another
unit. Inside one file the banded tier and the temp path stay strictly
sequential; the disjoint staged tier overlaps the fetch and zstd decode of up to
`chunk_window` download chunks, each written at its own offset through its own
checked-out handle from a pool (`window_download_chunks` in
`src/repair/file/inplace/window.rs`, with `CHUNK_FETCH_WINDOW` defined in
`src/repair/file/mod.rs`). The flag that raises that window and its default belong to
`--help`. Failed units are retried with backoff.

The write modes, chosen per file by `--repair-mode`; §3 owns the per-mode
disk model and comparison, and flag values are owned by `--help`:

- **in place**: the target is opened `read+write` and only the bytes that are
  wrong are written, at the offsets they belong at. No `.tmp` file is created.
- **temp**: the repair is assembled in `{path}.tmp` and renamed over the target, so the
  **target file is never modified** and the swap is atomic — a repair that fails leaves the
  target exactly as it was. It is the mode to pick when the target must not be touched, and
  the way a file is written when its target cannot be opened for writing.
- **discard**: the target is deleted and the file written from scratch through the in-place
  path, so nothing is reused and every chunk is fetched.

**Corruption versus upgrade.** The in-place path is not a defragmentation, and the difference decides the
design. There is no staging area anywhere in it — a reuse source and its destination are
both inside the same file, and the copy between them uses a fixed-size copy buffer
(`COPY_BUF`) and nothing else.

- **Corruption repair** — the file is the right size and most chunks are intact. A chunk's
  reuse source is at *its own offset* (`r_i == o_i`), so the bad chunk is simply overwritten
  where it lies. **No bytes move.** There is no ordering constraint and nothing to stage:
  this is a patch, not a relocation.
- **Version upgrade** — the file's content shifted, so a chunk's source is elsewhere and its
  bytes have to physically move from `r_i` to `o_i`. *This* is the defrag-shaped case.

The second regime is the classic "relocate blocks inside a file without a staging area"
problem, and its answers are: **order the relocations** so no source is
overwritten before it is read, or **stage the moving bytes in RAM**. The first is free and
forces the writes into one direction (a backwards-seek pattern); the second costs RAM and
buys everything else. Which one a file gets is decided per file, so the in-place path is
not one algorithm but distinct tiers:

| tier | when | extra disk | RAM | reuse | writes | direction |
|---|---|---|---|---|---|---|
| **RAM-staged** | the moving payload fits the per-job cap (`--max-job-mem-budget-bytes`, defaulting to `--max-global-mem-budget-bytes`), or no cap is set | `0` | the payload as an admission charge, once the global pool admits it; released per chunk as writes land (seeded from the kept total), dropped before verify | all | only the wrong chunks | ascending |
| **banded** | the moving payload is over a nonzero cap (budget B), or the cap is `0` (B=0: no staging, live-copy/download only) | `0` | the planned peak (≤ cap; `0` at B=0, no permit charged) as an admission charge, once the global pool admits it; released to planner-emitted per-chunk floors as chunks land (never below the bytes still live: unwritten precaptured plus the current band's unwritten captures, simultaneously live so they add, and later bands' peaks), dropped before verify | as Staged on pristine sources at a nonzero budget; at B=0, the salvage direction's live set | the wrong chunks, in bands | the salvage direction |

Both tiers produce **the same file**; they differ in how much staging they hold, how much reuse
they keep, and in which direction they write.

Per file `F`:
1. **Scan** — one read of `game_dir/F.path` that answers everything: the whole-file MD5 (the
   skip check), which chunks are already correct where they belong, and which reuse sources
   are intact. `if len==F.size and md5==F.md5` → **skip** (log `check: md5 match -> skip`,
   count as verified, no download). Else proceed.
2. **Stage** — the bytes of the chunks that have to *move* inside the file are read into RAM
   (the hold is admitted by the global `--max-global-mem-budget-bytes` pool), so the write order cannot
   destroy them. A chunk needs staging only if its reuse source is *elsewhere* in the file
   and the chunk is actually wrong: a source at the chunk's own offset is the bad chunk
   itself, so it is not a source at all.

   | regime | wrong chunks | sources elsewhere? | payload |
   |---|---|---|---|
   | corruption repair | a few | no — normally `r_i == o_i`, and that source *is* the bad chunk | **0** |
   | version upgrade | most | yes | ~`S` |
   | mixed re-flow | some | some | the sum over those chunks |

   So the common repair case stages **nothing**. The tier is decided per file against the
   per-job cap; the pool is **run-level** and admits the hold, because `jobs` files are in
   flight at once: a job that cannot charge its bytes yet waits until enough is released —
   by jobs that finish or by running jobs giving back bytes they no longer hold — and the
   wait never demotes it. Against that cap, a file whose
   moving payload fits the cap (or no cap is set) is
   RAM-staged; a file over a nonzero cap is repaired in bands within the cap
   (Banded(B)), and `0` repairs with no staging (Banded at B=0:
   live-copy/download only) — neither demotes the file to a cheaper path nor fails it,
   and every tier produces the same file.
3. **Patch** — the wrong chunks are written, ascending in the RAM-staged tier and in bands
   in the salvage direction in the banded tier: from the staged bytes
   when there are any, from the staging store when a gated blob supplies the chunk (see the
   precedence note in [machine contracts](machine-contracts.md#staging-store)),
   from a download otherwise. A download is `GET {chunk_prefix}/{C.id}` → response bytes
   are **zstd-compressed** chunk payload → the body is **streamed**: it is decoded as it
   arrives and the decoded bytes are written at `C.offset` as they are produced, digested on
   the way past, so the chunk is never resident as a whole. `uncompressed_size` is enforced
   as the bytes go, and `uncompressed_md5` is verified when the stream ends — mismatch fails
   the attempt and retries the whole file (up to the retry budget).
4. **Trim** — the file is cut to `F.size`: a shorter file grows, a longer one loses its dead
   tail. A hole in the chunk coverage (a range no chunk claims) is zero-filled.
5. **Verify** — one read answers the gate: the whole-file digest. `if md5==F.md5` the file is
   good, and the structured `repaired` event is logged (`chunks_total`/`chunks_reused`/
   `chunks_downloaded`/`chunks_kept`, `download_bytes`, `final_md5`). Else a second read
   supplies the per-chunk verdicts that name the culprit, and only those are redone; if they
   still do not match, the file is counted as failed and the run continues — after all files,
   `Ok(summary, 3)` (skips the post-phase so `config.ini` is not bumped while damaged) — not
   `Err(RunFailure::write)`.
6. A target that cannot be opened for writing is written the temp way, loudly: write
   `{path}.tmp` (kept, not truncated), work only on chunks with
   `offset+uncompressed_size > have` (the already-complete prefix is kept; the final
   whole-file MD5 gates the rename), then `if len(tmp)==F.size and md5(tmp)==F.md5` → atomic
   `rename(tmp → final)` (overwrite), else delete `tmp`, log error, count the file as failed
   and continue.
7. `--check-only`: a **purpose of the same executor**, not a separate pass. It
   verifies the units without writing — base files plus per-item persistent
   checks in one window (step 1's gate over current bytes), warnings folded in
   plan order after the base pass — and reports damage; no lock is taken.

**The salvage-order rule (the banded tier's direction basis).** Write chunk `i`'s
destination `W_i = [o_i, o_i+s_i)` from its reuse source `R_i = [r_i, r_i+s_i)` in the
same file. The `W`s are disjoint and, after the zero-fill, tile `[0, size)`. So:

- **ascending order** (smallest `o` first): before chunk `i` the written region is
  `[0, o_i)`. `R_i` survives ⟺ `r_i ≥ o_i` (and `r_i+s_i` is inside the file).
- **descending order**: before chunk `i` the written region is `(o_i+s_i, size)`. `R_i`
  survives ⟺ `r_i ≤ o_i` (and `r_i+s_i` is inside the file).

Neither condition mentions any other chunk, so both are **exactly computable at plan
time** — no simulation, no heuristic. A pure function marks, for each direction, the
surviving (live) chunks; the banded planner picks the direction (see below), and at
B=0 the live set is exactly the chunks it live-copies, the rest downloading.
`r_i == o_i` counts for both. If the layout has holes, the zero-fill happens *after*
the writes, so during the writes the written region is a subset of the one the rule
assumes and both conditions stay conservative — never wrong, occasionally pessimistic.

A uniform upward shift of a file's content (everything moved later) is the descending case;
a downward shift is the ascending case. A file whose chunking re-flowed has sources in both
directions and keeps the half the planner picks (heaviest live set by bytes; ties ascending).

Illustration — content shifted one chunk to the right:

```
on disk (old):      [0,4)=AAAA  [4,8)=BBBB  [8,12)=CCCC  [12,16)=DDDD
target  (manifest): [0,4)=0000  [4,8)=AAAA  [8,12)=BBBB  [16-)=CCCC
reuse sources:        none        r=0        r=4          r=8

descending: CCCC@12 <- @8   ✓  r=8  <= o=12
            BBBB@8  <- @4   ✓  r=4  <= o=8
            AAAA@4  <- @0   ✓  r=0  <= o=4
            0000@0  <- --      no source -> download          3/4 salvaged
ascending:  AAAA@4  <- @0   x  r=0  <  o=4  (already overwritten by 0000)
            BBBB@8  <- @4   x
            CCCC@12 <- @8   x                                        0/4
```

**The banded tier's rule.** When the moving payload is over a nonzero cap (budget B),
or the cap is `0` (B=0), the file is still repaired in place — in **bands** within the
cap at a nonzero budget, and with no staging at B=0: a pure planner splits the wrong
chunks, in the salvage direction, into balanced bands and assigns each chunk one
disposition. The direction is the one whose salvage-rule live set is heaviest in live
**bytes** (ties go ascending) — a byte pick, not a count pick. At a nonzero budget,
bands are balanced by charge (`k = ceil(chargeable / budget)` bands split evenly by
chargeable bytes, where chargeable is the sourceful bytes not precaptured and
download-only chunks ride at zero charge); partition and precapture are iterated to a
fixed point (at most six passes; if six passes do not converge, the last partition
stands with precapture trimmed to the budget). The permit is charged on the planner's
**planned peak** — the most bytes held at once (precaptured bytes not yet written plus
one band's captures), at most the cap rather than the cap itself — acquired from the
global pool **before the precapture pass** as an admission charge. As each chunk lands
the charge is released to the planner-emitted per-chunk floor for that chunk: never
below the bytes still live (unwritten precaptured plus the current band's unwritten
captures, simultaneously live so they add, and later bands' peaks), and `0` after the
last chunk; the permit is dropped before verify. A failed precapture does not release
its charge early — the bytes stay charged until that chunk's write point (the
conservative planner floors). A cancelled pool wait bails before any write, as
in the RAM-staged tier. At B=0 the planner short-circuits before any capture: no
precapture, no band capture and no permit (the planned peak is `0`); every chunk is
**LiveCopy** if its source survives every earlier scheduled write in the chosen
direction, otherwise **Download** — the no-staging bound the scan models.

- **Precaptured** — captured before any write, because a source meets a strictly earlier
  band's writes and would be overwritten by then. If the precapture need exceeds the cap,
  selection is by wire density (`compressed_size / uncompressed_size` descending, chunk
  index as tiebreak), keeping those that fit within the cap; the rest download. The pass
  reads sources whole, hash-gated, in **source-ascending** order.
- **BandCaptured** — intact at its band's start and within the band's capture budget
  (`cap − precaptured bytes not yet written at band start`), so it is captured,
  source-ascending, before any write in the band; intra-band writes then cannot clobber
  it. The band's captures drop after the band is written.
- **LiveCopy** — copied live at its write: its source meets no earlier scheduled write,
  earlier bands and earlier writes in its own band included (the union check, not only
  the salvage rule's directional shorthand).
- **Download** — no usable source, no capture budget left for it, or a precapture the
  cap did not select.

Execution is downgrade-only: a precapture or band capture that fails its read/MD5 gate
leaves its entry empty, and a live copy whose source cannot be read whole likewise falls
through — the chunk **downloads at the same destination, in the same order**, through the
same streamed seam as the other tier (staging-store hits included). Banded downloads are
sequential: there is no download window in this tier (the window is RAM-staged only),
because a window write would land at its destination before later bands read their
sources. Precaptured entries drop as written; the hole zero-fill and the final length
follow the last band, as in the other tier.

A chunk larger than the budget left to its band rides in a singleton band and degrades
**per chunk, never per file**: if its source survives every earlier scheduled write it is
live-copied, otherwise it downloads — and the rest of the file bands normally around it.
At sub-chunk caps (cap below every chunk) every chunk degrades this way individually, so
the tier converges to no-staging-shaped execution plus whatever precapture the cap still
admits. At cap `0` (B=0) no capture budget remains at all: each chunk is LiveCopy if its
source survives every earlier scheduled write, otherwise it downloads.

**The eager trim.** `trim_is_free(file)` = "no reuse candidate has `r + s > size`". That is
the whole test: an entry in the local reuse map past the target's end can only ever be a
source, and only if the file shrinks a lot. When it is true the tail is dead weight and
`set_len` releases it before a single byte is written. When it is false and `O − S` is
large, the trim is deferred to the end (the file grows during the repair instead) and the
reason is logged.

**How the two modes resume.** In place there is no artefact to resume from and none is
needed: the scan of step 1 finds the chunks that are already correct where they belong, so
the next run rewrites only the rest — and a corrupt prefix is not something it can inherit.
The temp mode resumes by **per-chunk MD5 validation**: a chunk whose end lies inside the
at-open `.tmp` prefix is a resume candidate only after its slice is re-read and its MD5
matches; a mismatch, short slice or read failure falls through to same-file salvage then
download for that chunk only (the `.tmp` is not truncated for a validation failure). A
chunk that fails its digest on download is **rolled back**: the `.tmp` is truncated to
that chunk's offset, so the resume point stays honest — the bytes before it were each
digest-checked when they were written, and everything from it on is gone. The
whole-file MD5 is the gate in both, and the version in `config.ini` is advanced only by a
run in which every planned file verified.

**The invariant.** Every byte written lands in a region that was **already wrong at the
moment of the write**, and the whole-file MD5 decides whether the file is good.

A *downloaded* chunk cannot be hash-gated before it lands: the digest of a decoded stream is
only known when the stream ends, and the stream ends after the last byte has been written.
What replaces the gate is checkable in the code rather than hopeful:

- the in-place path writes only to the chunks the scan found wrong, and to the ones the
  whole-file MD5 still finds wrong after a re-do — so the bytes it lands replace bytes that
  were already bad;
- a downloaded (or staging-store-supplied) chunk's bytes come from outside the file, so it
  consumes no source region: the salvage rule is not *weakened*, it just loses a candidate when a
  download fails its digest — the region it overwrote may have been another chunk's source, and the
  next scan re-checks every source, so the cost is a download, never a wrong byte (a staged source
  is size+MD5-gated before it is written, like a staged RAM source);
- the in-place path has **no rollback**, and does not need one: it has no resume artefact, and
  the next attempt's scan finds the chunk wrong and rewrites it. The temp mode is the other
  way round — it resumes an MD5-validated prefix, so a chunk that failed its digest is
  rolled back to its offset;
- the temp path is safe by construction: the `.tmp` is promoted only after the whole-file
  MD5 passes, and the rollback above keeps its *resume* honest;
- a staged source's MD5 is still checked before it is staged, so that path keeps the
  stronger property it always had.

Why this is "repair": no step assumes the old bytes are intact — a staged source is
hash-gated, and the final whole-file MD5 gates the file. Any-version → latest works
because the plan is derived from the latest manifest alone (local manifest is a pure
optimization).

### Step 7 — Post-phase (deletes + config)

Post is the **single commit barrier after all units** have finished. Under
`--with-persistent` it publishes mirrors before markers and bumps `config.ini` last;
the base hash marker is re-read from the post-unit bytes, never from the pre-repair
file. The whole publication is withheld on a failed unit, a delete ceiling, path
scope, dry run and `--purge-only`.

**Starward-handling remainder** (`DeprecatedFileStep` + `ConfigIniStep.CleanTempFiles` +
`StepBase.MoveCachedResourceAsync` + `GameConfigService`; evidence in
[repair findings §3](repair-findings-and-verdict.md#3-disk-space-behavior-the-deciding-factor)):
1. The stale-file sweep runs in the prerequisite phase, before any repair or
   purge: it deletes the union of `getGameDeprecatedFileConfigs` names and the
   delete tags in the selected `getPatchBuild` patch manifests, minus every path
   present in the live chunk manifests. Both fetches are best-effort (a failure
   only warns), and the sweep is skipped by `--check-only` and `--print-plan`,
   listed under `--dry-run`, and run under `--purge-only`. Its bytes count toward
   `deleted_extra_bytes` and are charged to `--max-delete-bytes` on the sweep's own
    total; over the ceiling the sweep deletes nothing and the run refuses with the
    limit exit before repairing.
2. If audio cache dir ≠ res dir and both configured: move `cache/**/*` → `res/<relative>` (overwrite)
   (Starward parity — [repair findings §3](repair-findings-and-verdict.md#3-disk-space-behavior-the-deciding-factor)). Only files are moved;
   leftover empty cache dirs are removed by the files-cleanup's emptied-dir sweep
   whenever either `--purge-before` or `--purge-after` runs (the sweep is the
   `remove_emptied_dirs` step at the end of `repair::purge::apply_purge`, and a
   `--dry-run` returns before it).
3. Rewrite `config.ini` (Collapse `GameVersionBase` parity:
    section-preserving surgical update, never a wholesale rewrite; evidence in
    [repair findings §3](repair-findings-and-verdict.md#3-disk-space-behavior-the-deciding-factor)):
    every `[section]` survives in first-seen order (duplicates merged, names
    case-insensitive); only keys inside `[General]` (case-insensitive) are
    touched. Force `game_version=<latest>`, `game_biz`, and
    `channel`/`sub_channel` per biz (cn `1/1`, global `1/0`, bili `14/0` — the
    values upstream forces from its launcher-config defaults, findings §3;
    girpr hardcodes the same per-biz values, a deliberate keep). `game_biz` is a
    deliberate Starward carryover — Collapse never writes it, but
    game/launcher interop expects it. `cps` is passthrough-only: an existing
    `cps=` line survives untouched and a missing one is never created (upstream
    likewise never forces one, findings §3). `sdk_version` is preserved when
    present — including an existing empty line — and omitted when missing;
    never created (the real SDK version lives in `plugin_sdk_version`, never
    touched). `uapc`/`wpf_version`/`predownload`/`plugin_*` are pure
    passthrough, never created. Comments and blank lines
    are dropped, keys within a section are sorted alphabetically, blank line
    after each section. Create `[General]` if missing.

**Files-cleanup** (optional `--purge-after`, same function as Step 5 —
`GenshinInstall.GetUnusedFileInfoList` parity — [repair findings §3](repair-findings-and-verdict.md#3-disk-space-behavior-the-deciding-factor); no SDK/WPF union):
1. Build expected set + keeps, else purge: a path in the live manifest
   expected set or kept by the purge keep rules survives; everything else
   purges (including temps, unselected audio, `ScreenShot/`, logs and server
   bookkeeping files). The keep rules are stated once, in order, by
   `classify_purge_path_visible` in `src/repair/purge.rs` (rule-2 root keeps:
   `purge::keep_set` there); timing, the dispatcher persistent paths in the
   expected set (and the on-disk mirror placements on a plain purge-enabled
   run), and `--plan-out` consequences are owned by
   [machine contracts](machine-contracts.md#purge); the Collapse evidence for
   the temp spellings is [repair findings and verdict](repair-findings-and-verdict.md) §3.
2. Enumerate `game_dir/**/*` (files only); delete anything not in the expected
   set, then remove emptied dirs (dir sweep runs whenever a purge runs with writes
   enabled, i.e. both `--purge-before` and `--purge-after`; skipped in `--dry-run`).
   `--dry-run` only logs candidates + bytes and leaves `deleted_extra_bytes` at 0 by design.
   The per-pass `purge dry-run` line and the shared listing across passes are
   owned by [machine contracts](machine-contracts.md) ("Read-only modes").
   Counts to the single `deleted_extra_bytes` counter (shared with deprecated-file
   deletes above). `--purge-before` runs
   this same cleanup at Step 5. Manifests are never cached inside `game_dir`; the only
   in-`game_dir` transient is the atomic temp sibling `write_atomic` claims beside
   `config.ini` for the bump — a random `tempfile` name in `game_dir`, renamed
   over `config.ini` on publish (a crash can leave that temp, never a truncated
   `config.ini`).
   An in-install `--plan-out` document is an ordinary unexpected file: the
   `--purge-after`/`--purge-only` re-plan runs after it is written and deletes
   it, while `--purge-before` acts on the cleanup plan built before the document
   exists and leaves it in place. The full order is owned by
   [machine contracts](machine-contracts.md#purge); write it outside `game_dir`
   when combining it with `--purge-after`/`--purge-only`.

### Step 8 — Report
Log + stdout summary: `{total, skipped, repaired, failed, download_bytes,
deleted_extra_bytes, exit}` (numeric-only; the versions were already
reported at Step 2.5; conditional keys such as `limited` and `stopped` appear only when
their flag is active). The exit-code class follows §1; [machine contracts](machine-contracts.md) owns
the numeric assignment. Rerun is safe
(skips intact files, and re-verifies the rest: the in-place path finds the chunks that
are already right where they belong, the temp path resumes the MD5-validated `*.tmp` prefix).

## 3. Disk-usage argument (why minimal)

This section is the single per-mode disk model for this series; §Step 6 owns
the procedure and points here, and the operator manual's "Write modes and disk
use" ([`README.md`](../../README.md#write-modes-and-disk-use)) keeps only the
per-mode peak-extra-disk summary rows. With `S` = target size and `O` =
current on-disk size (0 if absent), growth is `max(0, S − min(O, S))`. The
peak across a run is `jobs ×` the per-file peak in the table below (0 for a
same-size in-place repair); under `--repair-mode temp` with `jobs=1` the tool
needs only `max_file_size` free bytes beyond the game (vs 2× game for
zip-based installers). `auto` (the default) resolves per file to `inplace`,
or to `temp` when the target is not an in-place target or cannot be opened
for writing (`resolve_mode_from_target` in `app/repair-policy/`).

| mode | bytes written per repaired file | peak extra free space | if the run is interrupted |
|---|---|---|---|
| `inplace` | only the chunks that are wrong *or moved* | `max(0, S − min(O, S))` | a mixed file, re-verified next run |
| `temp` | `S` — the whole file | `S`, so `jobs × S_max` across a run | the old file untouched + a partial `*.tmp` |
| `discard` | `S` | `max(0, S − min(O, S))` | a partial file |

The rows are ways to spend disk, not rungs of a safety ladder: `inplace` spends the
least and writes the least, and `temp` spends the whole file in exchange for the target
never being modified. For a corrupt-but-right-sized file — the common repair case —
`inplace` needs **zero** extra space and writes only the corrupt bytes. For a file that
grows by `Δ`, `inplace` needs `Δ`, not `S`. For a fresh install nothing is saved because
nothing is on disk to save. `discard` is `inplace` with the target deleted first: it never
holds a second copy, but a truncated target still needs its growth, so its peak extra
space is the same as `inplace` (0 only when the target is already full size).

**The bytes the repair did not have to touch.** `SUMMARY kept_bytes` is the run's disk claim:
the bytes already correct where they belonged. It is the complement of the **settled** writes —
the file's, accumulated across its attempts, not the last attempt's — so a chunk an abandoned
attempt landed is not "kept" on the next attempt. The full contract is owned by
[machine contracts](machine-contracts.md#record-stream); the counter is
`Summary::kept_bytes` in `app/report/src/summary.rs`.

## 4. Failure modes

| Failure | Handling |
|---|---|
| Manifest MD5 mismatch | retry the whole fetch, then abort exit 2 (never patch from bad metadata) |
| Chunk download corrupt (chunk MD5 fail) | the attempt fails and the file is retried: the in-place path re-scans, finds the chunk wrong and rewrites it; the temp path rolls the chunk back to its offset and re-downloads it, keeping the good prefix. The file is then gated by the whole-file MD5, and a file that still fails is counted and the run exits 3 |
| Whole-file MD5 mismatch | the temp path deletes `.tmp` and retries the file; the in-place path redoes only the chunks the verdicts name; then fail file exit 3 |
| Reused slice mismatch | treat as cache miss → download that chunk |
| Unknown local version | `local=null` → all chunks download-on-demand; still correct |
| Missing server diff support (-202) | abort (GI is chunk-only; no legacy path in v1) |
| Interrupted run | the in-place path re-verifies and continues (the chunks that are already right stay right); the temp path resumes the MD5-validated `*.tmp` prefix (a corrupt prefix slice falls through to salvage/download); a leftover `*.tmp` is purged only via `--purge-before`/`--purge-after` |
| A manifest whose chunks do not tile the file | checked and logged at plan time; the hole is zero-filled |
| Power loss mid-repair | the whole-file MD5 fails on the next run, which re-verifies and continues |
| The volume fills while a file grows | the file fails, is counted, retried and reported; `--repair-mode temp` is the mode for a volume with no room for the growth |
| A read-only attribute on a game file | cleared before the write, the way the launcher does it |
| Concurrent `girpr` runs against one install | the single-writer lock refuses the later one (exit 3, a write-path failure) by name, and by pid when the body is readable (an exclusive lock can hide it on Windows) |

## 5. Deliberately not implemented

- hdiff/patch-diff updates (faster downloads, needs intact source + `ldiff/` space) — repair uses
  chunk verification only.
- 7z/legacy package path, patch-mode predownload, SDK/WPF/plugin zips, quota dialogs, hardlinks,
  speed limiter — launcher conveniences; the game launches without them. (Chunk staging to the
  `pre_download` package as a stage target is shipped; see the note at the top and
  [machine contracts](machine-contracts.md#staging-store).)
- Dispatcher persistent files and `ctable.dat` are maintained by the `--with-persistent` opt-in tier
  ([repair findings and verdict](repair-findings-and-verdict.md) §6; implementation design in
  [`docs/girpr/rust-implementation.md`](rust-implementation.md#7-persistent-directory-update---with-persistent) §7).
