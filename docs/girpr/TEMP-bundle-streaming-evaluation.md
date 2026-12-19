# TEMP — Bundle streaming / in-memory bundles: evaluation and decision log

Status: **evaluation only, no implementation designed yet.** Base:
`07ac3e35` on `update-mode`. Live findings folded in 2026-12-15
(full 7.2.0→7.3.0 pair, `de2008be`; worthy-fraction follow-up
RESULTS §10, `40c5d468`; extended to the 7.1-origin pairs,
RESULTS §§11–14, `2867bac4` — all in
`docs/archive/hdiffpatch-live/bundle-streaming/`). This file is
the input to a subsequent planning session.
Section 6 (§6) is the live decision table: the user fills in the
**Choice** column (by reply), rejected defaults are recorded, and
the planning session designs to the recorded choices. Recommendations
below are updated to the live evidence. **All DEC rows decided
2026-12-19/20** (DEC-06(c) and DEC-15 earlier): DEC-01 = **D+B1**
(DEC-06(c) fetch-drop binds); implementation order vs the in-place
feature: **streaming first** (in-place planner/journal then builds
on memory slices under the P9 ladder, INP D7/D8/D9 settled).

Goal under evaluation: patch bundles can be consumed **without
`--staging-dir`**, trading RSS for the removal of that requirement,
with lazy / fetch-on-demand / drop-early at section granularity
evaluated as one coupled design (streaming needs section-level
fetching and vice versa).

Out of scope unless a decision below says otherwise: in-place
patching, stepper/planner library APIs, compressed sections,
`--stage-only` bundle staging, any `SUMMARY`/`PLAN` key changes.

## 1. Verified premises (HEAD)

- **Today's bundle fetch** — `fetch_patch_bundles`
  (`src/repair/execute.rs:454`), pre-window (`execute.rs:280`),
  sequential per bundle. Pre-filter: (a) slice beats unstaged chunk
  estimate, (b) disk figure exists, (c) mode-2 source intact
  (`execute.rs:496-569`); first passing rel makes a bundle worthy.
  Miss: reserve `nonneg(declared_size)` on the live download meter —
  refusal **stops the run** (`StoppedBy::Download`), never falls back
  (`execute.rs:675-684`); `stream_raw_file` capped at the reservation
  (`execute.rs:693-702`); settle by consumed on every outcome
  (`execute.rs:736`); gates written==declared, flush+sync, whole-bundle
  MD5, then `store.publish` (`execute.rs:708-728`).
- **Store hit:** `present()` authoritative under the lock; exact
  metadata length + one streamed MD5 at fetch (`execute.rs:602-671`);
  mismatch unlinks corrupt and re-downloads in the same pass.
  **Correction:** `attempt_patch` *also* digests the whole bundle file
  per file when `diff_file_md5` is declared (`src/repair/file/patch.rs:376-402`).
- **Slice shape:** `PatchSliceSource { file, offset, length }`
  (`src/repair/file/mod.rs:742-746`), `Arc<HashMap<…>>` in `FileCtx`
  (`mod.rs:784`, `src/repair/jobs.rs:142`); checked cuts in
  `cut_patch_slices` (`execute.rs:368-406`).
- **Executor:** `SliceClip` (`patch.rs:161-215`); mode 0 = bounded
  literal copy (`patch.rs:638-639`); mode 2 = magic prefix check then
  `girpr_hdiffpatch::apply(old, clip, writer)` (`patch.rs:571-601,749-762`).
  `attempt_patch` is **synchronous**, called from async
  `repair_one_file` (`mod.rs:895`) inside `handle.block_on` on a
  blocking-pool thread at `--jobs` concurrency (default 4,
  `jobs.rs:279-298`). No `.await` exists at apply time; nested
  `block_on` is unavailable. This constrains every lazy-fetch design.
- **Library:** `apply<R: Read+Seek, D: Read+Seek, W: Write>`
  (`app/hdiffpatch/src/apply.rs:513`); four sections share one stream
  via `RefCell` (`apply.rs:537`), all opened upfront (`apply.rs:538-569`)
  but the factory does no I/O; reads seek per pull (`apply.rs:74-92`).
  Internals are `pub` (`app/hdiffpatch/src/lib.rs:68-74`); **no
  `SectionSource` exists in HEAD**.
- **Eligibility:** `derive_patch_candidates` requires `--patch` ∧
  explicit `Temp` ∧ staging available (`src/repair/plan.rs:1038,1448,1081-1084`).
  Bundle identity agreement on `(diff_file_size, diff_file_md5)` is
  decided at grouping; disagreement/unparseable/negative poisons the
  bundle (`plan.rs:1030-1036,1159-1207`).
- **Fetch precedent:** `stream_raw_file` (`app/fetch/src/sophon/stream.rs:1092`)
  — `BodyDeadlines::production` (idle 30 s; total 30 s + 1 s/16 KiB,
  cap 24 h; `app/fetch/src/bounded.rs:145-154`), 5 attempts, consumed
  accumulates every attempt, cap refuses at the crossing piece.
  `BodyDeadlines` is `pub(crate)` in `app/fetch`: any Range fetch must
  live there. **No Range handling exists in girpr today.**
- **Ceiling accounting today:** patch wire is charged to the **live**
  meter only (reserve/settle in the fetch half); patch-applied files
  settle 0 download bytes (`patch.rs:666-669` stats; fold at
  `jobs.rs:859`). Preserve unless DEC-10 decides otherwise.
- **Live shape (superseded by the full-pair run, §4a below):** slices
  tile each bundle exactly; 145/150 sampled entries have
  `diff_file_size > diff_length` (`machine-contracts.md:654-656`);
  the previously recorded 44–71 MB bundle sample
  (`machine-contracts.md:833-837`) was small/biased — the full
  7.2.0→7.3.0 population is 96 bundles, p50 77.69 MiB, max 358.35 MiB.
- **Reference launchers:** Starward checks the whole-bundle file MD5
  first, else downloads **only the slice via HTTP Range**
  (`ChunkUpdateStep.cs:171-176`; `DownloadService.cs:101-157` sends
  `RangeHeaderValue(offset, offset+size-1)`, resume-append; a 200 body
  would be written at the wrong offset and caught only by target MD5)
  — production evidence the service honors Range for slice windows.
  Collapse downloads the **whole object** (`SophonPatchAsset.Download.cs:76-85,244-248`)
  and slices locally (`SophonPatchAsset.Update.cs:549-551`); no Range
  evidence either way.
- **Mock:** `MockServer::serve_one` (`app/test-fixtures/src/lib.rs:1799`)
  ignores headers, serves `200` + whole body for `/diffs/`
  (`lib.rs:1956-1975`), logs bundle ids only. Range support is new
  work in any Range option.

## 2. Descoped sketch (§3.3 of `e0719831`) — critical notes

Right shape for section-lazy fetching (reopenable `SectionSource`,
lazy-open contract, `apply_sections` core + `apply()` adapter). Gaps:

1. **No async story.** A sync `Read` return forces whole-section-fetch-
   at-open or a channel bridge to an async fetcher. Dominant hidden
   cost of B2/C; unaddressed in the sketch.
2. **Header probe unstated.** A range source must fetch a bounded
   probe before `header_len` is known. Max header = 8 (magic) + ≤65
   (compress type) + 11 varints × ≤10 B = **183 B** ⇒ 256 B probe
   (clamped to slice length) suffices.
3. **`check_trailing` default no-op relaxes exactness.** Replacement:
   library-side arithmetic `header_len + Σ sections == slice_len`,
   checked before any section fetch. Make it a parameter, not a
   per-source callback.
4. **Ceiling-stop vs fallback has no channel.** Factory `Error::Io`
   → executor fallback would spend chunk wire against a tripped
   meter. Needs the `CeilingWriter::tripped` pattern (`patch.rs:119-151`):
   source records the trip in executor-owned state, checked after apply.
5. **Reopen = refetch** for range sources (wire duplication on
   pre-scan+apply). Moot if temp-only `apply_sections` (no stepper).
6. **Mode 0 bypasses sections.** Only whole-slice buffering unifies it.

## 3. Options

Notation: bundle size `S`, slice lengths `L_i` (″slices tile″ ⇒
disjoint `L_i` sum to `S`), jobs `J` (default 4).

### A. Whole-bundle in-memory

Pre-window fetch loop as today, sink = grow-by-streaming `Vec` under
a hard cap (new `app/fetch` sink on the `stream_raw_file` discipline;
piece refused before append past cap; incremental MD5). Slices =
cursors over `Arc<[u8]>` windows.

- **RSS:** retention is the trap — prefetch-all holds Σ over worthy
  bundles. Needs per-bundle cap **and** a global budget (reserve as
  bytes arrive; exhausted ⇒ remaining bundles chunk-fallback). Worst
  case = budget, hard. Never allocate from declared size.
- **Network:** 1 request/bundle, no cross-file duplication. Dies on
  partly-worthy bundles: wire = `S` even if one file patches.
- **Ceiling:** reserve-declared-once/settle-consumed **unchanged**;
  cap/budget refusal is a new *fallback* class, distinct from the
  ceiling *stop*.
- **Integrity:** strongest — size+MD5 once during download; immutable
  `Arc<[u8]>` after; per-file whole-bundle re-digest eliminated.
- **Library:** none (`Cursor` satisfies `apply`; mode 0 copies from it).
- **Executor:** `PatchSliceSource` gains a memory variant; gates
  branch only at open/digest time.
- **Effort:** ~3–5 days incl. tests/docs. Drawbacks: budget policy
  forced; over-cap bundles lose patching entirely.

### B1. Slice-level Range (Starward pattern)

One `Range` GET per slice, fetched **async pre-window** for worthy
slices into capped `Vec`s; applied via `Cursor`.

- **Wire:** Σ `L_i` attempted (≤ `S`); single-worthy-slice bundle
  saves `S − L_i`. Disjoint tiling ⇒ no duplication.
- **RSS:** Σ retained worthy slices pre-window (finer pre-filter than
  A — per-rel gates), same budget machinery as A. Over-cap bundles
  still patch when the slice fits.
- **Integrity:** no whole-bundle MD5; backstop = source MD5 +
  promote target-MD5. `200` detection required (206 +
  `Content-Range` exact match; drop body unread; latch — DEC-08/09).
- **Library:** none. **Effort:** ~5–8 days incl. mock Range support.

### B2. Section-level Range (sketch §3.3)

Header probe (≤256 B) → covers on first pull → RLE-ctrl/code +
literals on first delta/literal demand. ≤5 requests/file (zero-length
sections skipped).

- **Drop-early (only in failure cases):** bad magic/compression
  saves `L_i − probe`; first-cover OOB saves RLE+literals; late
  errors save ~0; whole-section-at-open saves nothing within a
  section. Healthy GI traffic ⇒ expected saving ≈ 0.
- **RSS:** per attempt ≤ `L_i`, × `J` concurrent — bound via RAM
  reservation at attempt start. Hostile section sizes clamped to the
  slice window pre-fetch.
- **Sync bridge:** the apply-time fetch problem (§1, §2.1) — blocking
  HTTP duplicates deadline discipline; channel-to-async adds task
  lifecycle. Hardest part of B2.
- **Ceiling:** per-range reserve/settle; mid-apply trip ⇒ run stop
  via the tripped-flag channel. Retry multiplication (5 ranges ×
  5 attempts) needs a per-file patch-fetch budget decision.
- **Library:** full §3.3 redesign (counting header, `apply_sections`,
  adapter fidelity pinned by unchanged `vectors.rs`).
- **Effort:** ~2–3 weeks incl. mock + pin matrix.

### C. Sequential single-download demux spool

Producer streams one slice download, demuxes into per-section
buffers; consumer `Read`s block on channels.

- **Buffering is forced:** wire order covers→RLE→literals vs
  consumption covers-record→literals→RLE (`apply.rs:578-603`).
  Consumer needs literals (last on wire) after the first cover
  record; producer must spool covers+RLE unconsumed to reach them.
  Bounded queues deadlock; spool must grow to slice cap.
  **Worst-case RSS = slice cap** — no better than B1's buffer.
- **Gain:** time-to-first-byte only; throughput identical to B1.
- **Cost:** §3.3 readers + producer/backpressure/cancellation inside
  blocking-pool units. Highest risk. **Reject** absent measured need.

### D. Hybrid by staging presence

Store configured ⇒ today's path unchanged (hit verify, publish,
per-file digest, `SliceClip`). Absent ⇒ A (recommended pairing) or
B1. Run-level selection, not per-bundle mixing.

- **Prefer store when present: yes** — only path with cross-run wire
  reuse and O(1) RSS; disk retention is the explicit `--staging-dir`
  opt-in already shipped. Cost: two paths to test (unavoidable once
  any no-store path exists); eligibility/help/docs updates.

## 4. Comparison

| | A whole-bundle mem | B1 slice Range | B2 section Range | C demux spool | D hybrid (store+A) |
|---|---|---|---|---|---|
| RSS worst | global budget (hard) | Σ retained slices / budget | `J` × slice cap (RAM-metered) | slice cap (forced) | 0 w/ store; A bound w/o |
| Requests/bundle | 1 | files attempted | ≤5 × files attempted | files attempted | 1 |
| Wire (happy) | `S` / worthy bundle | Σ `L_i` ≤ `S` | Σ fetched ≈ Σ `L_i` | Σ `L_i` | 0 hit / `S` miss+publish |
| Integrity | MD5 once, upfront | promote backstop | promote backstop | promote backstop | today's gates w/ store |
| Ceiling fit | reserve-once (unchanged) | reserve `L_i` | per-range resolve/settle | reserve `L_i` | unchanged |
| Server Range dep | none | yes, detected+fallback | yes, detected+fallback | yes | none (A pairing) |
| Library change | none | none | §3.3 redesign | §3.3 + channels | none |
| Drop-early | none | per-slice | per-section (failure cases) | tail-cancel | A's |
| Effort | 3–5 d | 5–8 d | 2–3 wks | 3–4 wks, high risk | A + 1–2 d |

### 4a. Live evidence (folded 2026-12-15)

Full population, `hk4e_global` predownload 7.2.0→7.3.0, `game`
manifest: **1,255 cases / 96 bundles / 10,508,574,100 B** declared.
Scripts + machine-readable stats:
`docs/archive/hdiffpatch-live/` (`common.py`, `fetch_cases.py`,
`stats_bundles.py` → `out/bundle-stats.json`,
`bundle-streaming/simulate_strategies.py`, `bundle-streaming/RESULTS.md`).
All-worthy population simulations from that run:

- Bundle size p50 **77.69 MiB**, p90 240.56, max **358.35 MiB**;
  files/bundle p50 12, max 58. Tiling exact **96/96**; bundle-identity
  agreement **96/96** (DEC-11 poison rate 0).
- Fresh head-probe refresh: **1,255/1,255 HTTP 206**, 0× HTTP 200,
  0 failures after retries (≤4 KiB probes; DEC-16/17 evidence).
- Population wire: A = B1 = 10,508,574,100 B (**delta exactly 0**);
  requests A 96 vs B1 1,255 vs B2 4,203–4,973 (+≤195,854 B probe
  duplicate). Literals are 104 cases but **76.01% of slice wire**;
  HDIFF13 sections are 97.16% literals by bytes — B2/C machinery
  operates on ~3% of HDIFF wire. C spool peak p50 = 99.3% of slice
  (Σ peaks 98.58% of HDIFF slice bytes): C stays rejected on evidence.
- Caps (population): A @256 MiB cap excludes 6 bundles (17.7% wire,
  incl. the 281.03 MiB `GenshinImpact.exe` slice); @512 MiB covers
  100%. Prefetch-all budgets: 512 MiB retains 5.10% of wire, 1024 ⇒
  9.79%, 2048 ⇒ 20.24%. Manifest-order lazy-retention proxy peaks
  at 5,419.81–5,733.97 MiB at every jobs value (bundle spans overlap
  almost the whole run) — DEC-06(b) needs guaranteed bundle-grouped
  ordering to be viable at all.

**Worthy-fraction follow-up** (`bundle-streaming/worthy_fraction.py`,
RESULTS §10 — pristine 7.2.0 install → 7.3.0, executor-exact gate
(a) from checksum-verified chunk manifests + gate (c) MD5-verified
sources, 1,139/1,139 ok): all 1,255 cases are planned; gate (a)
passes 1,151 (1,139/1,151 HDIFF13, **12/104 literals** — slice ==
planned size fails the strict gate unless incompressible);
**70/96 bundles worthy**. On the worthy set:

- A wire **5,510,008,406 B** (70 requests) vs B1 wire
  **2,365,195,385 B** (1,151 requests): **B1 saves 3,144,813,021 B
  = 57.1% of A wire**. Median worthy bundle is only 50.7% worthy
  bytes. This resolves the population-simulation's 0 B delta in
  B1's favor for any run where executor gates decide (the
  pristine-update scenario is the conservative end; damaged-repair
  subsets are sparser per bundle).
- Per-slice B1 cap **64 MiB already covers 100% of worthy slice
  wire** (max worthy slice ≤64 MiB here); A needs a 512 MiB
  per-bundle cap for the same coverage. At a 1024 MiB global
  budget (skip-oversize): A retains 265 worthy files vs B1 626
  slices (19.37 GiB planned covered); at 2048 MiB: A 562 files vs
  B1 1,092 slices (94.9% of worthy files). **Cross-pair correction
  (next bullet): the 64 MiB B1 fact is single-pair only.**

**Multi-pair extension (7.1→7.2 main + 7.1→7.3 pre_download,
RESULTS §§11–14).** Gate (c) for 7.1 pairs uses the manifest-
identity proxy (no 7.1 install exists): validated 100% agreement
with the 7.2→7.3 byte-MD5 verdicts (1,151/1,151 cases) and 20/20
chunk-reconstructed 7.1 old files MD5-matching both declared
originals and the 7.1 chunk manifest.

| | 7.2→7.3 | 7.1→7.2 | 7.1→7.3 |
|---|---|---|---|
| cases / bundles / declared B | 1,255 / 96 / 10,508,574,100 | 1,177 / 95 / 7,887,653,763 | 1,397 / 151 / 15,494,760,431 |
| tiling · identity · fresh 206s | 96/96 · 96/96 · 1,255/1,255 | 95/95 · 95/95 · 1,177/1,177 | 151/151 · 151/151 · 1,397/1,397 |
| worthy bundles | 70/96 | 86/95 | 118/151 |
| A worthy wire (req) | 5,510,008,406 (70) | 6,915,601,435 (86) | 9,780,736,817 (118) |
| B1 worthy wire (req) | 2,365,195,385 (1,151) | 3,510,941,758 (1,092) | 4,496,098,201 (1,237) |
| **B1 saving** | **57.1%** | **49.2%** | **54.0%** |
| max bundle / max worthy slice (MiB) | 358.35 / 49.37 | 339.92 / 306.76 | 358.35 / 306.76 |
| @1024 MiB skip: A files vs B1 slices | 265 vs 626 | 278 vs 610 | 282 vs 323 (507 @64 MiB cap) |

- **DEC-03 under A holds everywhere** (max bundle ≤358.35 MiB on
  all pairs; 512 MiB covers 100%). **DEC-03 under B1 does not:**
  both 7.1 pairs have exactly two worthy slices >64 MiB — the same
  AQ70171401 UR `.usm` HDIFF slices (306.76/306.72 MiB, est/slice
  1.08) — so a 64 MiB slice cap covers only 81.7%/85.7% of worthy
  wire there (128 MiB buys nothing); full coverage needs 512 MiB.
  Keeping 64 MiB is defensible only as a deliberate efficiency
  cap: @1024 MiB on 7.1→7.3 it retains 507 vs 323 B1 files (the
  huge slices otherwise eat budget early). **This is now an open
  re-decision inside DEC-03, not a settled default.**
  (Superseded 2026-12-20: DEC-03 cap removed entirely — see §6;
  the 64-vs-512 coverage arithmetic above is retained as
  evidence only.)
- DEC-04 (1024 MiB) holds on all pairs; DEC-06(a)/DEC-07 stand
  (manifest-order lazy peaks 5,733.97 / 6,276.88 / 8,577.04 MiB);
  DEC-08 strengthened (7.1→7.3 salvage at ≤256 MiB slice cap =
  0 B from 0/7 bundles); poison 0/342 bundles; Range 3,829/3,829
  fresh 206s across two patch-build prefixes.
- Surprises: direct 7.1→7.3 beats stepwise wire in both
  architectures (A −21%, B1 −23% vs sum of steps); literal
  gate-(a) passes are `.blk`-only on every pair (12/6/12);
  `GenshinImpact.exe` fails gate (a) on all pairs (est/slice
  0.988 on 7.1→7.2, 0.52 on the 7.3 pairs).

## 5. Recommendation (DEC-01 = D+B1, chosen 2026-12-19)

**Pre-evidence default was D + A. Live evidence (§4a, three pairs)
shifts/strengthens the leaning to D + B1 (chosen):**
on worthy sets B1 saves 49.2–57.1% of A's wire on every pair and
covers ~2× the worthy files at a 1024 MiB budget — at ~16×
requests (parallel prefetch measured feasible), integrity
resting on source+promote MD5 instead of one whole-bundle MD5,
and a hard Range dependency measured at 3,829/3,829 fresh 206s.
**D + A remains a defensible choice** if integrity
parity/exact ceiling semantics/simplicity outweigh wire: it
needs no mock Range support and no library/server surface
change. B2/C are rejected on evidence (zero healthy-traffic
wire saving; ~52×/~13× requests; spool peak ≈ slice). Caps:
A ⇒ 512 MiB/bundle + 1024 MiB global (holds on all pairs;
architecture not chosen);
B1 ⇒ **no per-slice cap — chosen 2026-12-20 revisit** (`J_eff`
alone gates the memory rung; uncapped matches chunk Staged;
hostile bound = checked declared slice length + actual response
bytes + fallible growth, chunk `read_range` precedent); DEC-04/05
restated under the shipped J/G model (per-attempt charge
≤ `J_eff`, waits on `G`) — see §7.

## 6. Decision table — CURRENT options/decisions (all decided 2026-12-19/20)

The planner designs to the recorded Choice per DEC id.
*Recommendation* column records the pre-decision recommendation;
Conditional = only binds under the stated architecture.

| ID | Decision | Options | Recommendation / default | Choice |
|---|---|---|---|---|
| DEC-01 | Architecture | **D+A** store-pref + whole-bundle memory · **D+B1** store-pref + slice Range · **A/B1/B2/C** store-less only · B2 section Range · C spool | **D+B1 on live evidence, strengthened** (worthy wire −49.2…−57.1% on all three pairs, §4a); D+A runner-up on integrity/simplicity grounds. B2/C rejected on evidence | **D+B1 — chosen 2026-12-19** |
| DEC-02 | Store preference when `--staging-dir` present | run-level store path for all bundles (today) · per-bundle hit-only (miss ⇒ memory, never publish) · memory always, store = chunks only | run-level store path | **Run-level store path — chosen 2026-12-20** |
| DEC-03 | RSS caps: per-bundle cap value | number (MiB); or "none, budget only". **Architecture-dependent:** per-*bundle* under A (max observed 358.35 MiB), per-*slice* under B1 (max worthy slice 49.37 MiB on 7.2→7.3 but **306.76 MiB on both 7.1 pairs**) | **A: 512 MiB/bundle holds on all pairs.** **B1: no per-slice cap** (512 MiB coverage cap chosen 2026-12-20, removed same-day revisit: `J_eff` alone gates the memory rung; uncapped = chunk-Staged semantics; hostile bound is declared-length arithmetic + actual bytes + fallible growth, no fixed max — chunk precedent) | **No per-slice cap — chosen 2026-12-20 (revisited)** |
| DEC-04 | RSS caps: global in-memory budget value | number (MiB) retained across the run; or "none, per-bundle only" | **1024 MiB holds on all three pairs** (either architecture; worthy files @1024: A 265/278/282 vs B1 626/610/323-507) | **Closed as moot — 2026-12-20** (DEC-06(c)+DEC-05(a): no retained budget; transient peak ≤ `J_eff` × concurrent attempts admitted by `G`; no-flag peak = Σ actual slice sizes of concurrent attempts (today's unlimited staged semantics, no fixed max)) |
| DEC-05 | Tie global budget to `--max-global-mem-budget-bytes`? | (a) explicit `--max-global-mem-budget-bytes` overrides global budget (extends flag meaning; `0` ⇒ no memory bundles) · (b) budget independent, flag stays in-place-only | (a) — **coupled with DEC-06**: the shipped two-budget model (per-job cap decides rung, global pool waits) and, for A, retention in the pool (P10; moot for B1 under DEC-06(c)) | **(a) restated — chosen 2026-12-20**: slice joins shipped J/G (one permit/attempt, rung vs `J_eff` + DEC-03, waits on `G`; `J=0/G=0` ⇒ no memory slice, Banded@0 repairs). No separate slice budget |
| DEC-06 | Retention/eviction during run | (a) prefetch-all within budget, excess chunk-fallback · (b) lazy fetch on first attempt/bundle + evict after last rel · (c) per-slice fetch-drop (B1 only) | (a) stands for A (above). For B1: **(c)** — see Choice | **(c) per-slice fetch-drop — chosen 2026-12-17** (binds only if DEC-01 picks B1). Rationale: a B1 slice is per-file and single-consumer (disjoint tiling), so there is no cross-file sharing to retain for; fetch-drop makes the slice a transient per-attempt charge under the shipped two-knob model (`J_eff` rung + G waiting admission, one permit per attempt), peaks at concurrent jobs only, and moots the P10 retained-pool/eviction question and DEC-04's retained budget for B1 — at the cost of fetching in the async job prologue before the sync apply. Same happy-path wire/requests as (a). |
| DEC-07 | Budget exhaustion ordering | plan-order greedy: first bundles win · skip-oversize-and-continue (later smaller bundles still fit) · stop fetching at first exhaustion | skip-oversize, continue | **Closed as moot-under-FIFO — 2026-12-20** (DEC-04 moot: no retained budget to exhaust; shipped pool strict FIFO governs, P4 settled — old skip-oversize recommendation superseded) |
| DEC-08 | Over-cap bundle (declared > DEC-03) | chunk-fallback + warn · slice-Range salvage if slice fits · ephemeral disk spool (DEC-09) | chunk-fallback + warn (strengthened: salvage at ≤256 MiB slice cap = 271 MB from 1/6 bundles on 7.2→7.3, 35 MB from 1/2 on 7.1→7.2, **0 B from 0/7 on 7.1→7.3**; at DEC-03=512 under A no pair has over-cap bundles) | **Superseded — 2026-12-20 revisit** (no DEC-03 cap remains: slice > `J_eff` is ordinary rung demotion to chunk (diagnostic, not DEC-08 warn); response exceeding declared slice length is a fetch-integrity failure → fallback + DEC-16 latch; salvage/spool dead by DEC-01/09) |
| DEC-09 | Scope: strictly in-memory? | in-memory only (RSS traded, over-cap ⇒ chunks) · allow run-scoped temp-file spool (deleted at run end, outside staging semantics) for over-cap bundles | strictly in-memory | **Strictly in-memory — chosen 2026-12-20** (spool ≠ in-place disk journal, INP D9; Banded chunk fallback covers over-cap) |
| DEC-10 | Accounting/reporting parity | keep: patch wire live-only, no new `SUMMARY`/`PLAN` keys, cap-refusal = fallback vs ceiling-refusal = stop exit 5 · change: settle patch wire / add keys (contract-visible) | keep parity | **Keep parity — chosen 2026-12-20** |
| DEC-11 | Bundle-identity poison parity | keep: disagreeing/unparseable `(diff_file_size, diff_file_md5)` ⇒ never patch · relax: MD5-less memory/Range path on promote-gate only | keep (measured poison rate **0/342 bundles** across pairs — parity costs nothing here) | **Keep parity — chosen 2026-12-20** |
| DEC-12 | Pre-window fetch parallelism | sequential per bundle (today) · parallel bounded by budget/`--jobs` (latency win, fetch code restructured) | A: sequential v1 fine (≤96 fetches) · **B1: parallel bounded** (1,151 slice fetches; measured 1,255 probes @16 workers in 13.6 s) | **Prologue fetch, jobs-bounded — chosen 2026-12-20** (DEC-06(c) consequence: fetch in async job prologue, concurrency = `--jobs` + pool admission; no pre-window retention) |
| DEC-13 | Validate-before-download pre-filter on memory path | keep (source check gates wire+RSS) · drop (attempt gates revalidate; wasted fetch on bad sources) | keep | **Keep pre-filter — chosen 2026-12-20** |
| DEC-14 | Explicit-`temp` requirement | keep temp-only conjunct (patch needs temp sibling) · revisit (separate design; not this task) | keep | **Keep temp-only for streaming v1 — chosen 2026-12-20** (temp-conjunct relax is the in-place feature's decision; streaming removes only the `--staging-dir` conjunct on the memory path) |
| DEC-15 | Evidence for cap values | proceed on recorded 44–71 MB observations · fresh live probe first (bundle count, files/bundle, size distribution) to size DEC-03/04 | **Resolved across pairs — fresh probes done (§4a); 44–71 MB sample superseded** (342 bundles: p50 60.94–78.83 MiB, max 358.35 MiB) | probe done |
| DEC-16 | Range-ignored (200) policy — _conditional on B1/B2/C_ | (a) files chunk-fallback + latch per `url_prefix` · (b) whole-bundle GET fallback for that bundle · (c) abort patching run-wide | (a) (measured fresh-probe 200 rate **0/3,829** across pairs) | **(a) fallback + latch — chosen 2026-12-20** |
| DEC-17 | Range-failure latch scope — _conditional on B_ | per `url_prefix` · per bundle · per file (re-probe every file) | per `url_prefix` (= per patch build here: `ZUfqimmnrF7f` for 7.2 main, shared `wnEd03ggr5W5` for both 7.3 pairs; ≈ run-wide within a pair) | **Per `url_prefix` — chosen 2026-12-20** |
| DEC-18 | Per-fetch retry budget — _conditional on B_ | reuse `ATTEMPTS=5` per range/slice · per-file patch-fetch attempt budget across ranges | B1: reuse per-slice attempts (1 range/file) · B2: per-file budget (planner sizes it) | **Reuse `ATTEMPTS=5` per slice — chosen 2026-12-20** (B1 = 1 range/file; B2 multiplication problem does not arise) |
| DEC-19 | Library redesign scope — _determined by DEC-01_ | none (A/B1) · §3.3 only (B2) · §3.3+stepper (in-place unlock) | none under D+A/D+B1 | **None for streaming v1 — chosen 2026-12-20** (Cursor apply suffices; stepper/planner is in-place-feature library work, INP §3) |

### Notes on the decision set

- DEC-03/04/05 were one coupled choice, decided 2026-12-20
  (no per-slice cap + DEC-04 moot + DEC-05(a) restated; the
  interim 512 MiB/slice choice was removed same-day revisit):
  the planner states the worst case as transient ≤ `J_eff` ×
  concurrent attempts admitted by `G` under DEC-06(c) — no
  retained-bytes formula applies, and uncapped peak is Σ actual
  admitted slice sizes (chunk-unlimited precedent).
- DEC-09 is the one option not in the original A–D set: a run-scoped
  temp spool would remove the staging requirement *without* RSS,
  at the cost of ephemeral disk and cleanup semantics. **Chosen
  strictly in-memory 2026-12-20** (DEC-09); recorded here so the
  planning session does not silently assume either way.
- DEC-15 is resolved by the live run (§4a): 96 bundles in `game`
  (+35 across audio manifestations, §5 of RESULTS), files/bundle
  p50 12 / max 58. DEC-03/04 numbers above are sized on it.
- DEC-07 only binds when the budget can actually exhaust
  (DEC-04 finite + DEC-06(a)) — **closed moot 2026-12-20**
  (DEC-04 moot + shipped FIFO).
- Evidence files: `docs/archive/hdiffpatch-live/bundle-streaming/RESULTS.md`
  (§§2–9 population sims, §10 worthy fraction, §§11–14 multi-pair) +
  per-pair `bundle-streaming-stats-*.json` / `worthy-*.json`;
  simulators rerun offline from cached cases/heads.
  Caveat carried forward: worthy-set numbers are the pristine
  full-update scenario (all planned files attempted, executor
  gates applied); damaged-repair subsets are sparser per bundle,
  which widens B1's wire advantage and changes budget fractions.
  7.1-pair gate (c) is the manifest-identity proxy (validated
  100% vs 7.2→7.3 byte verdicts + 20/20 chunk reconstructions;
  cannot detect a non-pristine hypothetical 7.1 install — by
  scenario definition there is none).
- DEC-03 under B1 was the one genuinely reopened decision: the
  prior "64 MiB covers 100%" was a 7.2→7.3-only fact. Interim
  **512 MiB/slice chosen 2026-12-20, removed same-day revisit:
  no per-slice cap** — planner must not carry either the 64 MiB
  or 512 MiB cross-pair cap forward; hostile bound is chunk-style
  (checked declared length, actual bytes only, fallible growth).

## 7. Notes from the max-RAM plan (revisit at patch integration)

From the shipped two-budget split (per-job memory budget +
waiting global pool; `scope-limitations.md` RAM budgets,
`repair-chunk-spec.md` tiers — formerly
TEMP-max-ram-bytes-semantics.md §3.2, deleted at implementation),
P9/P10 deferred:

- **Patch/chunk rung interaction (P9).** Read the ladder as
  **Patch before Chunk**: the patch rungs demote internally (RAM
  journal → disk journal), and the chunk rungs demote internally
  (Staged (`payload ≤ cap`, or no cap) → Banded(B) (over cap at a
  nonzero budget, and at `cap == 0` with B=0: live-copy/download
  only)). The disk-journal rung
  is **patch-only** and is not granted by `--repair-mode`: it
  exists only under an explicit patch-journal disk allowance
  (`--max-patch-journal-bytes <N>`, proposed), orthogonal to
  `auto`/`inplace` — no allowance ⇒ no disk journal in either
  mode, allowance ⇒ disk journal capped at N per file (`temp` is
  out: disjoint tmp patch, no journal — INP D2 settled). Chunk
  (Staged/Banded) disk-spill is **not** a consumer of this allowance
  (rejected for chunk, banded doc §E). Cap/gate/PLAN wiring
  **settled at in-place integration decisions D7/D8/D9**
  (2026-12-20): per-path gate, DiskPlan peak charging, 64 MiB
  journal cap + allowance flag — no longer a revisit. **Ladder
  settled 2026-12-20 revisit (INP D1/D9):** journal >64 MiB →
  A1 temp-sibling (the only A1 trigger); RAM charge ≤ `J_eff` →
  in-place RAM journal; charge > `J_eff` + `N ≥ journal` →
  in-place disk journal; charge > `J_eff` + no allowance
  (`N` absent/`0`/`< journal`) → chunk Staged/Banded, not A1.
- **Early RAM release (chunk side, shipped).** The chunk side now
  releases RAM charges mid-attempt to floors — Staged per chunk as
  writes land, Banded to planner-emitted floors, permit dropped before
  verify — patch-side consumers DEC-01/03/04/05 are **now decided**
  (2026-12-20, D+B1 fetch-drop under J/G; in-place D4 likewise
  releases before re-read verify); those caps/decisions do not
  relax (release shrinks duration, not peak).
- **Retained memory (P10).** Whether retained bundle memory
  (whole-bundle or slice) participates in the same global pool,
  and whether evictable entries release under waiter pressure, is
  deferred to the same integration. DEC-04's retained budget and
  the pool's admission are separate knobs until then. **Closed
  moot 2026-12-20 by DEC-01=D+B1 + DEC-06(c)** (no retained
  slices; DEC-04 closed as moot) — reopens only if DEC-01 is
  revisited toward A.
- **Shared job budget BST+INP (post-implementation revisit,
  noted 2026-12-20).** BST slice and INP journal both charge the
  same per-job budget `J_eff` (v1: one permit per attempt, charge
  = slice, or slice+journal+table for the RAM-journal rung).
  Revisit after implementation how to optimize/balance the
  allowance when both charges coexist — especially if BST gains
  streaming-to-patcher with simultaneous discard, where slice
  bytes may cease to be wholly resident while the journal charge
  peaks. Open optimization question, not a v1 blocker: v1 charges
  the simultaneous sum conservatively (peak statement); early
  release shrinks duration only.
