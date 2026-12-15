# RESULTS — 7.1.0 → 7.2.0 full live in-place patching statistics

> Full run, 2026-12-15, branch `update-mode`. Pair: `hk4e_global`,
> manifest `game`, **main package** (live tag 7.2.0, build
> `msj5r4DqSLOw`), from-tag `7.1.0` (`diff_tags [7.1.0, 7.0.0]` in the
> fetched branch doc). Companion files: `RESULTS.md` (7.2.0→7.3.0
> predownload pair) and `RESULTS-7.1-to-7.3.md` (two-version jump).
> Decision context: `TEMP-hdiffpatch-inplace-evaluation.md` paths
> A/C/D, decisions D1/D5/D9 — **the C@64 MiB recommendation from the
> 7.2→7.3 run does not hold unchanged on this pair; see §8.**

Machine-readable outputs beside this file:
`inplace-stats-7.1-to-7.2.json` + `inplace-per-slice-7.1-to-7.2.json`
(planner), `extra-cuts-7.1-to-7.2.json` (`extra_cuts.py`),
`pair-cuts-7.1-to-7.2.json` (`pair_cuts.py`), `chunk-verify-7.1-to-7.2.json`
(`chunk_verify.py`, §7), `bundle-stats-7.1-to-7.2.json`
(`stats_bundles.py`, §6).

## 1. Method

```powershell
cd docs/archive/hdiffpatch-live
python fetch_cases.py --package main --from-tag 7.1.0 --head-probe `
    --workdir "E:\Symlinks\Temp\opencode\hdiffpatch-live\7.1-to-7.2"
python in-place/analyze_covers.py `
    --workdir "E:\Symlinks\Temp\opencode\hdiffpatch-live\7.1-to-7.2" `
    --verify-apply 0 --out in-place/inplace-stats-7.1-to-7.2.json
python stats_bundles.py --workdir "...7.1-to-7.2" --probe-heads `
    --out in-place/bundle-stats-7.1-to-7.2.json
python in-place/extra_cuts.py --input in-place/inplace-per-slice-7.1-to-7.2.json `
    --out in-place/extra-cuts-7.1-to-7.2.json
python in-place/pair_cuts.py --per-slice in-place/inplace-per-slice-7.1-to-7.2.json `
    --cases "...7.1-to-7.2\cases.json" --out in-place/pair-cuts-7.1-to-7.2.json `
    --compare in-place/inplace-per-slice.json
python in-place/chunk_verify.py --per-slice in-place/inplace-per-slice-7.1-to-7.2.json `
    --cases "...7.1-to-7.2\cases.json" --workdir "...7.1-to-7.2" `
    --out in-place/chunk-verify-7.1-to-7.2.json
```

- **Separate workdir per pair** (`7.1-to-7.2\` under the shared temp
  root): heads/covers/slices caches are index-keyed and must never
  be mixed across pairs. `cases.json` stays there for the
  bundle-streaming session. Nothing downloaded is committed.
- Parallel fetch/retry as in the 7.2→7.3 run (`--workers` 16,
  `--retries` 3; full head fetch 1,177/1,177 HTTP 206, 0 failures,
  ~35 s wall including manifest fetches).
- Planner/verdict/deficit/threatened definitions identical to
  `RESULTS.md` §1 (sketch §3.4; percentiles = `common.dist_stats`
  floor-index). Denominators: HDIFF13 planner set n = 1,097 here.
- `analyze_covers.py` now derives the per-slice detail filename
  from `--out` (`inplace-stats-<pair>.json` →
  `inplace-per-slice-<pair>.json`), so per-pair runs cannot
  overwrite the 7.2→7.3 outputs (verified: default naming
  unchanged, 7.2→7.3 JSONs untouched by this run).
- **Old-file content:** this machine has only the 7.2.0 install, so
  no 7.1.0 originals exist on disk. Planner geometry needs none
  (headers + covers via Range). Verify-apply was **not** skipped:
  old bytes for 4 picks were fetched via the Sophon chunk system
  (`chunk_verify.py`, §7) and MD5-gated — the 7.1.0 chunk manifest
  (build `sMXGW2ll3Fuu`, `manifest_671e1a92…`,
  2,744 files) is cached under
  `E:\Symlinks\Temp\opencode\hdiffpatch-live\chunk-cache-7.1.0\`.

## 2. Counts and safe fraction

Manifest `manifest_970ab336…`: 2,795 files, 1,314 with patches;
from-7.1.0 selection: **1,177 cases in 95 bundles**
(7,887,653,763 bundle bytes).

| kind | files |
|---|---|
| literal (CopyOver, no old declared) | 80 |
| HDIFF13 safe | 461 |
| HDIFF13 unsafe | 636 |
| HDIFF13 unsupported / invalid | 0 / 0 |
| HDIFF13 total | 1,097 |

Safe over the HDIFF13 planner set (n = 1,097; 38,626,234,371
planned bytes; 3,800,622,462 slice bytes):

| subset | files | planned bytes | slice bytes |
|---|---|---|---|
| safe | 461 (**42.02%**) | 13,637,841,114 (**35.31%**) | 45,793,194 (**1.20%**) |
| unsafe | 636 (57.98%) | 24,988,393,257 (64.69%) | 3,754,829,268 (98.80%) |

**Same-file-source subset = the whole HDIFF13 set again**
(1,097/1,097 same-file, 461 safe; **0 rename-source cases** among
all 1,177). Literals: 80 files, 4,087,031,301 planned bytes
(9.57% of all-cases planned 42,713,265,672), `slice == planned`
for every one. Versus 7.2→7.3 (44.83% / 39.50% / 1.82%): the
file/planned safe fractions are a few points lower, the
slice-byte safe fraction is again ~1% — A2-only retention is
pair-independent bad news (§8).

## 3. Literal / unsupported / invalid; structural totals

- **Unsupported: 0.** All 1,097 headers have empty compress type,
  all sections raw (`sections_compressed_any = 0`).
- **Invalid: 0.** No fetch anomaly was recorded (1,177/1,177 heads
  HTTP 206; all covers fetched on first pass). Header `old_size`
  and `new_size` matched the manifest for every slice.
  **No structural invalids in the wild on this pair either.**
- Structural totals over 1,097 slices (1,984,857 covers;
  cover_count p50 6, p90 300, p99 25,623, max 1,047,926):

| flag | total |
|---|---|
| zero-length covers | **0** |
| backward deltas | **719,989** |
| copyLength traps | **3,148** |
| covers at old end | **0** |
| literals disagree | **0 / 1,097** |
| unsafe covers | 1,306,162 |
| tail literals | 459,601,261 B |

## 4. Geometry and journal-cap fit

Unsafe (n = 636): **deficit p50 39,852 B, p90 137,176,555 B,
p99 265,302,888 B, max 426,523,792 B** (sum 14,125,160,944).
**Threatened p50 338 B, p90 119,911,274 B, p99 208,053,202 B,
max 233,111,494 B** (sum 11,546,438,287); threatened fraction of
planned: p50 0.0220%, **p90 70.44%**, p99 90.35%, max 94.76% —
the top decile threatens most of each file, far heavier than
7.2→7.3 (p90 28.47%). Threatened buckets (unsafe): ≤1 KiB 396
(62.3%), 1 KiB–1 MiB 119, 1–8 MiB 23, 8–64 MiB 17, 64–128 MiB 41,
128–256 MiB 40, ≥256 MiB 0. The median unsafe slice still
threatens almost nothing; the tail is the whole story.

First unsafe cover: p50 1, p90 4, p99 17, max 5,835; index 0:
222 (34.9%), index 1: 261 (41.0%), ≤5: 602/636 (94.7%).

**Journal fit over all 1,097 HDIFF13** (retention = files /
planned / slice bytes kept on the patch path at that cap):

| cap | files | planned retained | slice retained |
|---|---|---|---|
| 0 (safe only, = A2) | 42.02% | 35.31% | **1.20%** |
| ≤1 MiB | 88.97% | 41.07% | 46.27% |
| ≤8 MiB | 91.07% | 51.32% | 57.32% |
| ≤64 MiB | 92.62% | 62.49% | **62.08%** |
| ≤128 MiB | 96.35% | 78.92% | 73.48% |
| ≤256 MiB | 100% | 100% | 100% |
| ≤1% planned | 83.23% | 40.36% | 41.67% |
| ≤5% planned | 88.51% | 56.56% | 53.02% |

(≤256 MiB is 100% because max threatened here is 233,111,494 B.
All-slice journal: p50 26 B, p90 5,538,793 B, p99 163,465,283 B.)

`extra_cuts.py` cuts: at cap 64 MiB the cohort journal sum is
457,506,200 B; concurrency upper bounds top-1/2/4/8 =
37.2 / 68.9 / 120.8 / 196.3 MiB, plan-order sliding-4 peak
41.4 MiB (top-4 uncapped would be 890,838,911 B). Threatened
intervals: p50 1, p90 109, p99 9,107, max 341,724, sum 900,120.
Section volumes (planner IO): covers 10,474,876 B total,
RLE ctrl+code 165,186,871 B, literals 3,624,929,790 B.

**Above-64 MiB cohort: 81 files** (80 `.pck` + `GenshinImpact.exe`),
14,488,945,050 B planned, **1,441,313,118 B slice bytes (37.92%
of all patch bytes)**, max threatened 233,111,494 B, max planned
451,130,280 B. Above-128 MiB: 40 files, 26.52% of slice bytes.
Top threatened are the BeyondUGC banks rebuilt for 7.2, e.g.
`BeydBanks2.pck` threatened 233,111,494 B (81.03% of planned
287,693,563 B, slice 50,023,143 B, first unsafe cover 1) — in
7.2→7.3 the same banks have 0.8–5 MB slices and ≤79 MB
threatened. This cohort is why cap-64 retention collapses here.

## 5. Clustering (same shape as 7.2→7.3, sharper)

By planned size: <1 MiB 44/63 safe; 1–10 MiB 42/519 (8.1%);
10–50 MiB 375/402 (93.3%); **≥50 MiB 0/113 safe** (7.2→7.3 had
exactly 1). By slice size: <1 KiB 377/383 safe (98.4%);
100 KiB–1 MiB **0/19**; ≥1 MiB slices 30/615 safe. By type:
`.blk` 417/914 safe (89.89% of `.blk` planned, 3.51% of `.blk`
slice bytes — unchanged blocks again); **`.pck` 0/105 safe**
(21,677,859,400 B planned, 1,489,121,950 B slice, all unsafe);
`.dll` 22/37; `.exe` 2/5 by file but ~0% by slice bytes (the big
7.2 `GenshinImpact.exe` slice is in the above-64 cohort);
`.usm` 2 files, both unsafe HDIFF13 in this pair (they are
literals in the 7.2→7.3 pair).

Kind transitions vs the 7.2→7.3 pair (1,007 shared targets;
rows = verdict in 7.2→7.3, cols = verdict here): safe→literal 47
(files first shipped in 7.2.0: no 7.1.0 original exists, so from
7.1.0 they are CopyOver; from 7.2.0 they patch safely),
safe→safe 293, safe→unsafe 46, unsafe→safe 48,
unsafe→unsafe 573. No 7.2→7.3 literal target appears in this
pair's case set at all.

## 6. Bundle headline (main package, this pair)

95 bundles, tiling **95/95 ok**; bundle size p50 63,902,302 B,
p90 104,849,379 B, max 356,436,693 B, sum 7,887,653,763 B;
files/bundle p50 8, p90 29, max 56; slice size p50 1,497,409 B.
Whole-bundle wire = slice-Range wire (saved 0) — slices tile
bundles exactly, as in 7.2→7.3. Sections raw 1,097/1,097,
unsupported 0; literals section p50 1,333,640 B (sum
3,624,929,790 B). Full numbers: `bundle-stats-7.1-to-7.2.json`
(written per-pair under `in-place/`; shared `out/bundle-stats.json`
untouched).

## 7. Verify-apply via Sophon chunks (option b — it was quick)

Old bytes fetched from the 7.1.0 chunk system: getBuild
`tag=7.1.0` (build `sMXGW2ll3Fuu`, game manifest
`manifest_671e1a92a6cf53ff_8d4dfb34d2ee2cf64aae45a9b1ecf58d`,
MD5-checksummed) → per-file chunk list → chunk objects at
`chunk_download.url_prefix + "/" + id` (zstd, compression=1) →
concat → MD5-gated against the patch manifest's
`original_file_md5` (and per-chunk `uncompressed_md5`). Picks:
smallest slices ≥256 KiB per class with old ≤4 MiB (2 safe +
2 unsafe; whole slices Range-downloaded into the pair workdir).

| index | verdict | slice B | old B (chunks) | planned B | disjoint | same-file 4096 | same-file 65536 |
|---|---|---|---|---|---|---|---|
| 966 `31034286.blk` | safe | 1,288,124 | 1,246,591 (2) | 1,288,470 | ✓ | ✓ | ✓ |
| 504 `23834746.blk` | safe | 1,293,938 | 1,252,979 (2) | 1,294,364 | ✓ | ✓ | ✓ |
| 987 `globalgamemanagers` | unsafe | 298,503 | 1,974,028 (2) | 1,993,868 | ✓ | ✗ | ✗ |
| 648 `Mmoron.dll` | unsafe | 433,924 | 3,328,936 (2) | 3,357,096 | ✓ | ✗ | ✗ |

Planner verdicts again predict same-file MD5 perfectly at both
chunk sizes, now with 7.1.0 olds reconstructed from chunks. The
analyze_covers stats JSON records `verify_apply: []` because the
main run used `--verify-apply 0` (no local 7.1.0 install exists
to verify against); the chunk-based checks live in
`chunk-verify-7.1-to-7.2.json`.

## 8. Recommendation revision (D1/D5/D9)

Slice-byte retention by cap, three pairs (this pair bold):

| cap | 7.2→7.3 | **7.1→7.2** | 7.1→7.3 |
|---|---|---|---|
| 0 (A2 only) | 1.82% | **1.20%** | 0.63% |
| 1 MiB | 45.30% | **46.27%** | 38.25% |
| 8 MiB | 61.97% | **57.32%** | 47.43% |
| 64 MiB | 92.65% | **62.08%** | 64.75% |
| 128 MiB | 100% | **73.48%** | 70.60% |
| 256 MiB | 100% | **100%** | 100% |

**C@64 MiB does not retain >90% of slice bytes on this pair**
(62.08%; 37.92% sits in the 81-file above-cap `.pck`/`.exe`
cohort). What survives intact: path C still dominates A2 by
50× on slice retention at the same cap, and D is still
rejected outright (636 unsafe files = 24,988,393,257 B of
guaranteed wasted writes). What changes is the cap/fallback
half of D1/D9:

- **Revised D1: C with a 64 MiB journal cap + A1 temp-sibling
  patch for above-cap slices** (instead of the A2 chunk fallback
  recommended after the 7.2→7.3 run alone). Journal peak stays
  bounded (≤64 MiB × jobs; cohort sum here 457,506,200 B), the
  81-file cohort (14.49 GB planned) patches via temp as today —
  DiskPlan must charge both peaks (TEMP D7/D8 consequence, which
  choosing C already requires for the journal part) — and patch
  retention reaches ~100% of slice bytes on this pair.
- Alternative if temp-sibling is rejected on PLAN-simplicity
  grounds: raise the journal cap to 256 MiB (covers the maximum
  threatened observed on any pair, 233 MB; 100% retention
  everywhere measured) at 4× journal peak and up to ~2×11.5 GB
  cohort journal IO for this pair — strictly worse IO than the
  temp route for that cohort.
- A2 chunk fallback above cap would forfeit 37.92% of patch
  bytes here (vs 7.35% in 7.2→7.3); it remains only as the
  failure fallback, not the above-cap policy.

## 9. Limitations

- Planner geometry from heads+covers only; RLE tiling validated
  by reference apply on the 4 chunk-verify picks only.
- Chunk-reconstructed olds MD5-gate against both manifests, so
  verify picks are sound; only 4 picks/pair (vs 15 on 7.2→7.3).
- One region/manifest (`hk4e_global`, `game`), December 2026
  live state of the 7.1.0/7.2.0 builds; Sophon chunk objects for
  tag 7.1.0 were still served at probe time.
- Percentile definition as in `RESULTS.md` §1.
