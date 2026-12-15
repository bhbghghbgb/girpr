# RESULTS — full live in-place patching statistics (7.2.0 → 7.3.0)

> Full run, 2026-12-15, branch `update-mode`. This replaces the biased
> first-40 smoke numbers in `../README.md` (do not quote those).
> Pair: `hk4e_global`, manifest `game`, from-tag `7.2.0` to the
> `pre_download` tag `7.3.0` (build `BtRWXiaLg4hN`). Local install
> `game_version=7.2.0` at `E:\Volume 1\gem\power\Genshin Impact game`.
> Machine-readable output: `inplace-stats.json` (aggregates +
> verify-apply) and `inplace-per-slice.json` (1,255 per-case records).
> Decision context: `docs/girpr/TEMP-hdiffpatch-inplace-evaluation.md`
> (paths A/C/D; decisions D1/D5/D9 — recommendation in §7 below).

## 1. Method

```powershell
cd docs/archive/hdiffpatch-live
python fetch_cases.py --head-probe            # all 1,255 cases, Range heads only
python stats_bundles.py --probe-heads         # bundle context (§6)
python in-place/analyze_covers.py --verify-apply 5
# + supplementary mid-size verify picks (§5), slices excluded if < 256 KiB
```

- Downloads live only in the workdir
  `E:\Symlinks\Temp\opencode\hdiffpatch-live` (`heads/`, `covers/`,
  `slices/`, `old/`); nothing downloaded is committed.
- Fetchers are parallel with retry: `--workers` (default 16) and
  `--retries` (default 3 retries after the first attempt,
  exponential backoff + jitter) in `fetch_cases.py`,
  `stats_bundles.py` and `in-place/analyze_covers.py`, on top of the
  retrying HTTP helpers in `common.py` (transient resets/timeouts and
  HTTP 408/425/429/5xx retried; other HTTP codes recorded as data;
  header-validated cached heads reused unless `--refresh-heads`).
  A full 1,255-head
  refresh took 13.4 s wall; a fully cached rerun of `fetch_cases.py`
  took 3.7 s. Rerunning the rewritten analyzer reproduced the
  pre-rewrite `inplace-stats.json` / `inplace-per-slice.json`
  **byte-identically** (verified by direct JSON equality).
- Planner per slice (sketch §3.4): safe iff every cover satisfies
  `cover_len == 0 or old_pos_i >= Q_i`, `Q_i = out_before_i + copy_i`.
  Deficit and threatened bytes are as defined in `analyze_covers.py`
  (threatened = union of `[old_pos, min(old_pos+cover_len, Q))` over
  unsafe covers = path C's journal size). Percentiles are
  `common.dist_stats`: sorted index `int(q*n)` (floor), capped.
- Denominators: **HDIFF13 planner set n = 1,151** (all slices whose
  header parses and which are not unsupported/invalid — see §3);
  literals (n = 104) are counted separately and never enter planner
  fractions except where an all-cases denominator is stated.
- `--verify-apply` old files are verified against the live install
  (size + MD5 vs the manifest) before applying; whole slices are
  Range-downloaded. All 15 checked slices passed that gate.

## 2. Headline counts and safe fraction

| kind | files |
|---|---|
| total cases (from-7.2.0) | 1,255 |
| literal (CopyOver, no old declared) | 104 |
| HDIFF13 safe | 516 |
| HDIFF13 unsafe | 635 |
| HDIFF13 unsupported-compression | 0 |
| HDIFF13 invalid (after retry, §3) | 0 |
| HDIFF13 total (planner set) | 1,151 |

Safe fraction over the HDIFF13 planner set (n = 1,151,
40,009,924,818 planned bytes, 2,520,761,895 slice bytes):

| subset | files | planned bytes | slice bytes |
|---|---|---|---|
| safe | 516 (**44.83%**) | 15,804,608,077 (**39.50%**) | 45,926,783 (**1.82%**) |
| unsafe | 635 (55.17%) | 24,205,316,741 (60.50%) | 2,474,835,112 (98.18%) |

**Same-file-source subset: identical to the overall HDIFF13 set.**
All 1,151 HDIFF13 cases have `original_file_name == target_file`
(`same_file_source.total = 1,151`, `safe = 516`); across all 1,255
cases there are **zero** rename-source cases (the 104 literals have
empty original name/size). In this pair the planner is therefore
needed for every HDIFF13 slice — the disjoint-source case never
occurs (cf. TEMP §2 gap 3).

For scale only, over all 1,255 cases (47,997,737,023 planned bytes):
safe HDIFF13 = 41.12% of files and 32.93% of planned bytes. Literals
alone are 7,987,812,205 planned bytes (16.64% of all planned,
`slice_length == planned_size` for every one).

The split that matters is the last column: safe slices are
overwhelmingly tiny patches on nearly-unchanged files (median safe
slice 84 B), while unsafe slices carry 98.18% of all patch bytes.
This asymmetry drives the path recommendation (§7).

## 3. Literal / unsupported / invalid — and the 4 apparent invalids

- **Literal: 104.** No HDIFF13 magic; `original_file_size == 0` for
  all 104. Not planner cases.
- **Unsupported: 0.** All 1,151 headers have empty compress type and
  all four section compressed sizes are 0 (`stats_bundles`:
  sections kind `raw: 1151`, `unsupported_compressed: 0`).
- **Invalid: 0 structural.** `parse_covers` succeeded on all 1,151
  slices (bounds, output-overrun and covers-section exactness
  included); header `old_size` matched the manifest original size
  and `new_size` matched planned size for every slice;
  `literals_disagree = 0` (§4). **No structural invalids were found
  in the wild.**

The first pass produced 4 records classified `invalid`; all four
were fetch artifacts, not slice defects, and all four resolve to
safe on retry — which is why the planner set is 1,151, not 1,147:

| index | file | first-pass verdict | cause | retry outcome |
|---|---|---|---|---|
| 628 | `blocks/00/07025029.blk` (49 B slice, 3 covers) | `invalid:<urlopen error [WinError 10053] connection aborted>` | transient network abort mid-fetch | refetched; **safe** |
| 644 | `AssetBundles/silence_revision` (29 B slice, 0 covers) | `invalid:covers HTTP 200 len 0` | covers section is genuinely 0 bytes; the old code issued Range `bytes=start-(start-1)` | **safe** (0 covers, 8 tail literals) |
| 728 | `AssetBundles/data_revision` | same | same | **safe** |
| 836 | `AssetBundles/res_revision` | same | same | **safe** |

Fixes landed in the fetch rewrite: `common.http_range` returns
`(206, {}, b"")` for zero-length ranges without a request, and
`analyze_covers.get_covers` materialises an empty cache file for
zero-length covers sections. Deleting those three cache files and
rerunning recreates them and reproduces the same safe verdicts.
The transient abort at index 628 is exactly the failure class the
new retry/backoff in `common.py` absorbs per request (first-pass
runs recorded it per-case instead of dying — reruns resume from
cache).

## 4. Geometry distributions

Unsafe set only (n = 635), unless stated:

**Max deficit per unsafe slice** (bytes): min 1, **p50 29,125,
p90 80,931,345, p99 194,668,587, max 341,584,458**;
sum 10,641,592,959. Buckets: ≤1 KiB 103 (16.2%), 1 KiB–1 MiB 371
(58.4%), 1–8 MiB 59 (9.3%), 8–64 MiB 34 (5.4%), ≥64 MiB 68 (10.7%).

**Threatened bytes per unsafe slice** (path-C journal size):
min 1, **p50 348, p90 32,713,550, p99 88,866,488,
max 114,154,561**; sum 4,660,228,040. As a fraction of planned
size: p50 0.0216%, p90 28.47%, p99 63.15%, max 90.72%.
Buckets: ≤1 KiB 400 (63.0%), 1 KiB–1 MiB 117 (18.4%),
1–8 MiB 24 (3.8%), 8–64 MiB 68 (10.7%), ≥64 MiB 26 (4.1%).
The distribution is sharply bimodal: most unsafe slices threaten
almost nothing (median 348 B), but the top decile threatens tens
of megabytes. The largest threats are audio banks, e.g.
`Banks23.pck` 114,154,561 B threatened (69.12% of its planned
165,159,773 B), `Banks7.pck` 113,416,942 B (74.18%).

**Journal-size fit over ALL 1,151 HDIFF13 slices** (safe slices
journal 0 — this is the D9 cap question):

| criterion | files | fraction |
|---|---|---|
| threatened = 0 | 516 | 44.83% |
| ≤ 1 MiB | 1,033 | **89.75%** |
| ≤ 8 MiB | 1,057 | **91.83%** |
| ≤ 64 MiB | 1,125 | **97.74%** |
| ≤ 1% of planned size | 968 | 84.10% |
| ≤ 5% of planned size | 1,030 | 89.49% |

All-slice journal distribution: p50 8 B, p90 1,586,608 B,
p99 80,288,903 B, max 114,154,561 B. Of the 635 unsafe slices,
81.42% fit a 1 MiB journal, 85.20% fit 8 MiB, 95.91% fit 64 MiB;
only 26 slices (2.26% of all HDIFF13) exceed 64 MiB threatened.
Note `≤64 MiB or ≤5%` adds nothing over `≤64 MiB` (same 1,125):
every slice above 64 MiB threatened is also above 5% of planned.

**First unsafe cover** (n = 635): min 0, **p50 1, p90 5, p99 20,
max 1,200**. Index 0: 110 (17.3%); index 1: 327 (51.5%);
2–5: 150; 6–10: 31; 11–20: 11; 21–100: 3; >100: 3.
68.8% of unsafe slices are already decided by cover 1 and 92.4%
by cover 5 — but a journal/verdict still needs the full covers
scan (threatened union), and full structural pre-validation
(TEMP §2.1) needs it anyway before any mutation.

**Structural flags over all 1,151 HDIFF13 slices** (1,439,825
covers total; cover_count p50 6, p90 222, p99 10,878,
max 698,394):

| flag | total |
|---|---|
| zero-length covers (`cover_len == 0`) | **0** |
| backward deltas (`delta < 0`) | **455,731** |
| copyLength traps (`old_pos ∈ [out_before, Q)`, `copy_len > 0`) | **2,728** |
| covers at old end (`old_pos == old_size`) | **0** |
| literals disagree (declared ≠ Σcopy+tail) | **0 / 1,151** |
| unsafe covers (within unsafe slices) | 819,142 |
| tail literals (bytes, all slices) | 459,811,474 |

## 5. Verify-apply: planner verdicts vs real same-file applies

Automated `--verify-apply 5` picks (smallest slices per class —
note how trivial most are; this is why the supplementary mid-size
picks were run). Supplementary picks exclude slices < 256 KiB:
391 = smallest safe slice ≥ 256 KiB; 419 = largest safe slice
overall; 792 = unsafe `.blk` of almost identical size to 391;
540 = many-cover `.dll`; 1218 = unsafe with > 1 MiB threatened.

| index | verdict | slice B | old B | planned B | disjoint | same-file 4096 | same-file 65536 |
|---|---|---|---|---|---|---|---|
| 644 `silence_revision` | safe | 29 | 8 | 8 | ✓ | ✓ | ✓ |
| 728 `data_revision` | safe | 29 | 8 | 8 | ✓ | ✓ | ✓ |
| 836 `res_revision` | safe | 29 | 8 | 8 | ✓ | ✓ | ✓ |
| 172 `APMConfig.json` | safe | 32 | 105 | 105 | ✓ | ✓ | ✓ |
| 562 `asb_settings.json` | safe | 32 | 338 | 338 | ✓ | ✓ | ✓ |
| 969 `02953530.blk` | unsafe | 92 | 39,569,471 | 39,548,956 | ✓ | ✗ | ✗ |
| 827 `02842276.blk` | unsafe | 95 | 47,427,000 | 45,499,305 | ✓ | ✗ | ✗ |
| 1203 `15324690.blk` | unsafe | 199 | 45,430,457 | 40,153,121 | ✓ | ✗ | ✗ |
| 86 `26986803.blk` | unsafe | 890 | 760 | 972 | ✓ | ✗ | ✗ |
| 1154 `mihoyo_sdk_res.manifest` | unsafe | 1,212 | 26,077 | 26,750 | ✓ | ✗ | ✗ |
| 391 `20582324.blk` | safe | 1,330,025 | 1,307,910 | 1,330,455 | ✓ | ✓ | ✓ |
| 419 `27078751.blk` | safe | 1,796,413 | 1,760,303 | 1,796,861 | ✓ | ✓ | ✓ |
| 540 `HoYoChannel.dll` | unsafe | 311,150 | 2,340,264 | 1,342,376 | ✓ | ✗ | ✗ |
| 792 `21617934.blk` | unsafe | 1,324,616 | 1,304,484 | 1,325,057 | ✓ | ✗ | ✗ |
| 1218 `globalgamemanagers` | unsafe | 408,572 | 1,993,868 | 2,049,580 | ✓ | ✗ | ✗ |

(Full geometry in `inplace-per-slice.json`.) Summary over all
15 checked slices:
disjoint ≡ planned MD5 **15/15**; safe ⇒ same-file ≡ planned
**7/7 at both chunk sizes**; unsafe ⇒ same-file ≢ planned
**8/8 at both chunk sizes**. Chunk size (4096 vs 65536) never
changed a verdict — consistent with the TEMP §2 argument that the
chunk offset cancels under read-chunk-then-write. The planner
condition correctly predicts real same-file corruption and real
same-file safety, including on the near-identical-size pair
391 (safe) vs 792 (unsafe).

## 6. Bundle context (headline only — bundle session owns this)

From `stats_bundles.py --probe-heads` on the full selection
(the committed `out/bundle-stats.json` in this tree is still the
40-case smoke file; rerunning the command offline from cached
heads regenerates these numbers): 96 bundles, tiling **96 ok /
0 bad**; bundle size p50 81,466,296 B, max 375,752,320 B,
sum 10,508,574,100 B; files/bundle p50 12, max 58; head kinds
`hdiff13: 1151, literal: 104`; sections raw 1,151/1,151,
unsupported 0. Whole-bundle wire (10,508,574,100 B) equals
slice-Range wire exactly — saved 0 — because the selected slices
tile every bundle byte-for-byte.

## 7. Recommendation: paths A / C / D (TEMP D1, D5, D9)

Retention = fraction of the HDIFF13 planner set handled by the
patch path. Above a journal cap the fallback is A2 (chunk repair);
"slice retained" is patch-wire bytes kept on the patch path.

| policy | files | planned retained | slice bytes retained | fallback |
|---|---|---|---|---|
| **A2 only** (safe in-place, unsafe → chunk) | 44.83% | 39.50% | **1.82%** | 635 files, 24,205,316,741 B planned |
| C, cap 1 MiB | 89.75% | 43.41% | 45.30% | 118 files, 22,642,455,112 B planned |
| C, cap 8 MiB | 91.83% | 52.88% | 61.97% | 94 files, 18,851,340,103 B planned |
| **C, cap 64 MiB** | **97.74%** | **88.84%** | **92.65%** | 26 files, 4,466,506,879 B planned |
| C, cap 5% of planned | 89.49% | 61.69% | 68.98% | 121 files, 15,327,940,779 B planned |
| D (planner-free) | 100% attempted | — | — | every unsafe slice wasted (below) |

**A2 stated plainly:** chunk-fallback for unsafe slices loses
**98.18% of patch bytes** (2,474,835,112 of 2,520,761,895 slice
bytes) and pushes 24.21 GB of planned files (60.50% of HDIFF13
planned; 50.43% of all planned) to chunk repair. What A2 keeps is
real but narrow: 15.80 GB of temp-disk saving on mostly
nearly-unchanged files where chunk repair would download few
changed chunks anyway. As a network-saving mechanism A2 is nearly
pointless in this pair — the files patching exists for (genuinely
changed `.pck`/`.exe`/changed `.blk`) are almost all unsafe (§8).

**C stated plainly:** a 64 MiB journal cap retains **92.65% of
patch bytes** (2,335,394,104 B) and 88.84% of HDIFF13 planned
bytes on the patch path; only 26 files fall back (185,367,791 B
of slice bytes, 4,466,506,879 B planned). Cohort journal volume
at that cap is 2,481,934,710 B summed over files (peak is
per-file ≤ 64 MiB × jobs, not the sum); at an 8 MiB cap it is
135,083,797 B but fallback jumps to 94 files / 37.03% of patch
bytes, and at 1 MiB the journal sum is only 20,029,490 B yet
118 files / 22.64 GB planned still fall back. Fraction-of-file
caps are worse than the absolute cap here (≤5% retains only
68.98% of slice bytes): they exclude exactly the large `.pck`
files where patch-vs-chunk saving is greatest.

**D stated plainly:** unsafe is the majority by files (55.17%),
planned bytes (60.50%) and patch bytes (98.18%), so planner-free
in-place would waste a full write + verify of all
24,205,316,741 unsafe planned bytes and *then* pay chunk
downloads — TEMP §5 allows D only if unsafe is rare; measured
unsafe is not rare by any denominator. **Reject D.**

**Recommendation (evidence-based):**

- **D1 = C — planner-gated in-place apply with a journal for
  unsafe slices, A2 chunk fallback above the cap** (not A1
  temp-sibling for v1; the 26 above-cap files are the possible
  later A1 refinement). Safe slices need no journal, so A is the
  substrate and C reuses the same planner/stepper — nothing
  learned here is wasted if the cap is later tuned.
- **D9 cap = 64 MiB absolute per file** (journal copies charged
  to the write ceiling like temp writes today; peak disk
  `64 MiB × jobs` charged in `PLAN` per TEMP D7/D8's per-path
  consequence of choosing C). A 64 MiB journal never exceeds the
  temp-file peak the temp path already allocates for the same
  file (`threatened ≤ new_size`), so C@64 MiB is disk-no-worse
  than today's temp patching per file, while retaining 92.65%
  of patch bytes vs A2's 1.82%. If ×jobs journal peak becomes
  the binding constraint on a given machine class, drop to the
  8 MiB row (91.83% of files, 61.97% of patch bytes) — the table
  above is the sensitivity curve for that knob. Most journaling
  is nearly free (unsafe median threatened 348 B); cost
  concentrates in the 94 files above 8 MiB.
- **D5 spike: done** (this document). The TEMP §5 pivot condition
  fired: unsafe slices are common and most threatened sets are
  small, but the tail is heavy (26 files ≥ 64 MiB, max 114 MiB) —
  hence capped C, not uncapped C, and not A2-only.

Caveats: (i) chunk-fallback *network* bytes for above-cap/default
files are not measured here (changed-chunk fraction is a chunk
experiment); "slice retained" is patch-wire retention, an upper
bound on network saving vs the chunk baseline. (ii) Journal IO
(≤ 2× journal per TEMP §4C) is real on HDD for the 8–64 MiB band;
median-case cost is negligible. (iii) This is one pair
(7.2.0→7.3.0, `game` manifest, global); other pairs/regions may
shift the safe fraction, but the bimodality (tiny-threatened
majority + heavy tail) is the structural fact to design around.

## 8. Surprises / clustering (planner verdict is not size-random)

By planned size (HDIFF13 set): < 1 MiB: 45/63 safe (71.4%);
1–10 MiB: 39/519 (7.5%); 10–50 MiB: 431/456 (94.5%, 96.34% of
that bucket's planned bytes safe); ≥ 50 MiB: **1/113 (0.9%)**.

By slice size: < 1 KiB slices 430/434 safe (99.1%);
1 KiB–100 KiB 56/81 (69.1%); **100 KiB–1 MiB 0/34 safe**;
1–10 MiB 30/566 (5.3%); ≥ 10 MiB 0/36.

By type: `.pck` **0/106 safe** (all huge, all unsafe — the top
threatened/deficit lists are almost entirely `AudioAssets/*.pck`);
`.blk` 470/968 safe by file and 91.41% of `.blk` planned bytes
safe, but only 3.45% of `.blk` slice bytes safe (the safe `.blk`
are the unchanged 10–50 MiB blocks with < 1 KiB slices; the
changed ~1.3 MiB `.blk` are mostly unsafe — see the 391/792 pair
in §5); `.dll` 23/37 safe by file but 0.27% by slice bytes;
`GenshinImpact.exe` contains the largest HDIFF13 slice
(294,681,404 B, 698,394 covers, overall max deficit
341,584,458 B) and it is unsafe. (The largest
slices overall are 375,752,320 B / 375,741,856 B literals —
`.usm` video files with no planner involvement.)

Mechanism in one line: safe ⇔ every cover reads at or ahead of
the write frontier `Q`; unchanged/append-mostly blocks satisfy
this trivially, while genuinely rewritten assets start with
covers near old offset 0 after literals have already advanced Q
(first unsafe cover 0 or 1 in 68.8% of unsafe slices), producing
both the huge deficits and — when the threatened overlap is a
sliver — the many sub-KiB journals that make capped C attractive.

## 9. Limitations

- One pair (`hk4e_global` 7.2.0→7.3.0 predownload, `game`
  manifest only). Other versions/regions/manifests unmeasured.
- Planner geometry computed from heads+covers sections only.
  RLE-stream tiling and literals exactness are validated by the
  reference apply only on the 15 verify slices (§5), not on all
  1,151; covers-level structure (bounds, output overrun,
  section exactness, literals *size* agreement) is validated on
  all 1,151.
- Same-file semantics verified at chunk sizes 4096 and 65536
  only (chunk-independence holds by construction under
  read-chunk-then-write, TEMP §2, but only two sizes were run).
- Old-file MD5 verification against the live install was done
  for the 15 verify picks (all passed), not for all 1,151
  (planner uses header/manifest-declared old sizes, which agreed
  everywhere).
- Percentiles use `common.dist_stats`'s floor-index definition
  (§1); distances to textbook percentile definitions are < 1
  rank step at these sample sizes except the extreme tails.

## Appendix: supplementary decision cuts (`extra_cuts.py`)

`extra_cuts.py` (offline over `inplace-per-slice.json`; results in
`extra-cuts.json`) computes the cuts behind TEMP decisions D1/D7/D8/
D9/D11/D18 that §7 above summarizes but does not tabulate in full:

- **Cap sensitivity curve** (files retained / slice bytes retained /
  fallback planned bytes / cohort journal sum): cap 0 (safe only)
  44.83% / 1.82% / 24.205 GB / 0 · 256 KiB 87.75% / 41.96% /
  22.872 GB / 5.0 MiB · 1 MiB 89.75% / 45.30% / 22.642 GB /
  19.1 MiB · 4 MiB 90.27% / 46.39% / 22.338 GB / 30.2 MiB ·
  8 MiB 91.83% / 61.97% / 18.851 GB / 128.8 MiB · 16 MiB
  93.31% / 77.74% / 14.371 GB / 346.8 MiB · 32 MiB 94.61% /
  82.57% / 10.971 GB / 700.8 MiB · 64 MiB 97.74% / 92.65% /
  4.467 GB / 2,367.0 MiB · 128 MiB 100% / 100% / 0 / 4,444.3 MiB
  (max threatened is 114 MiB, so 128 MiB retains everything).
  Even a 256 KiB journal keeps 87.75% of files — the cap knob's
  value is almost entirely in the 8–64 MiB band.
- **Concurrency peaks at the 64 MiB cap:** top-1/2/4/8 simultaneous
  journal sums 63.8 / 127.4 / 248.9 / 470.7 MiB (upper bounds);
  plan-order sliding-4 peak 138.5 MiB (dispatch-order proxy).
  Top-4 uncapped would be 406.3 MiB. This is the `PLAN` peak
  charge behind TEMP D8/D9 (`64 MiB × jobs` ≈ 256 MiB at jobs=4).
- **Threatened interval counts:** p50 1, p90 68, p99 9,620,
  max 167,112, sum 630,489 — journal copy must run sequentially
  by old offset and cover-read lookups binary-search the merged
  interval table; per-interval seeks would be pathological on
  the >10k-interval tail.
- **Section volumes (planner IO):** covers sections total
  6.8 MiB over all 1,151 slices (D18: pre-scan cost is noise);
  RLE ctrl+code+literals total ≈2.34 GiB (only the verify subset
  pulls these).
- **Above-64 MiB cohort:** 26 files, all `.pck`, 4.467 GB planned,
  max single file 294.3 MiB planned. These are the §7 fallback
  set and the later A1-temp refinement candidates.
- Literals: 104 files, 7.439 GiB planned (D11 direct-write scope).
