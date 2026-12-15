# RESULTS — 7.1.0 → 7.3.0 full live in-place patching statistics

> Full run, 2026-12-15, branch `update-mode`. Pair: `hk4e_global`,
> manifest `game`, **pre_download package** (predownload tag 7.3.0,
> build `BtRWXiaLg4hN` — the same patch build/manifest as the
> 7.2→7.3 run), from-tag **`7.1.0`** (two-version jump; confirmed in
> the fetched branch doc: `diff_tags [7.2.0, 7.1.0]`, same manifest
> `manifest_28fc188e…` with 1,397 files-with-patches infos for
> tag 7.1.0). Companions: `RESULTS.md` (7.2→7.3) and
> `RESULTS-7.1-to-7.2.md` (main package). Decision context:
> `TEMP-hdiffpatch-inplace-evaluation.md` A/C/D, D1/D5/D9 —
> **C@64 MiB slice retention drops to 64.75% on this pair; see §8
> for the revised cap/fallback recommendation.**

Machine-readable outputs beside this file:
`inplace-stats-7.1-to-7.3.json` + `inplace-per-slice-7.1-to-7.3.json`,
`extra-cuts-7.1-to-7.3.json`, `pair-cuts-7.1-to-7.3.json`,
`chunk-verify-7.1-to-7.3.json`, `bundle-stats-7.1-to-7.3.json`.

## 1. Method

Identical machinery to `RESULTS-7.1-to-7.2.md` §1, with:

```powershell
python fetch_cases.py --package pre_download --from-tag 7.1.0 --head-probe `
    --workdir "E:\Symlinks\Temp\opencode\hdiffpatch-live\7.1-to-7.3"
python in-place/analyze_covers.py `
    --workdir "E:\Symlinks\Temp\opencode\hdiffpatch-live\7.1-to-7.3" `
    --verify-apply 0 --out in-place/inplace-stats-7.1-to-7.3.json
python stats_bundles.py --workdir "...7.1-to-7.3" --probe-heads `
    --out in-place/bundle-stats-7.1-to-7.3.json
python in-place/extra_cuts.py --input in-place/inplace-per-slice-7.1-to-7.3.json `
    --out in-place/extra-cuts-7.1-to-7.3.json
python in-place/pair_cuts.py --per-slice in-place/inplace-per-slice-7.1-to-7.3.json `
    --cases "...7.1-to-7.3\cases.json" --out in-place/pair-cuts-7.1-to-7.3.json `
    --compare in-place/inplace-per-slice.json
python in-place/chunk_verify.py --per-slice in-place/inplace-per-slice-7.1-to-7.3.json `
    --cases "...7.1-to-7.3\cases.json" --workdir "...7.1-to-7.3" `
    --out in-place/chunk-verify-7.1-to-7.3.json
```

- Separate index-keyed workdir `7.1-to-7.3\` (never mixed with the
  other pairs; `cases.json` retained there for reuse). Parallel
  fetch/retry defaults; all 1,397 heads HTTP 206, 0 failures
  (~26 s wall).
- Planner definitions/denominators as in `RESULTS.md` §1;
  HDIFF13 planner set n = 1,237 here. Per-pair output naming in
  `analyze_covers.py` prevents clobbering the 7.2→7.3 files.
- Verify-apply via Sophon-fetched 7.1.0 olds (no local 7.1.0
  install): `chunk_verify.py`, 7.1.0 chunk manifest build
  `sMXGW2ll3Fuu` cached under `chunk-cache-7.1.0\` (§7).

## 2. Counts and safe fraction

Same manifest as 7.2→7.3 (2,871 files, 1,397 with patches);
from-7.1.0 selection: **1,397 cases in 151 bundles**
(15,494,760,431 bundle bytes — the `7.1.0` stats line of the
predownload manifest, vs 96 bundles / 10.51 GB for from-7.2.0).

| kind | files |
|---|---|
| literal (CopyOver, no old declared) | 160 |
| HDIFF13 safe | 576 |
| HDIFF13 unsafe | 661 |
| HDIFF13 unsupported / invalid | 0 / 0 |
| HDIFF13 total | 1,237 |

Safe over the HDIFF13 planner set (n = 1,237; 46,641,275,392
planned bytes; 4,646,192,021 slice bytes):

| subset | files | planned bytes | slice bytes |
|---|---|---|---|
| safe | 576 (**46.56%**) | 18,075,207,126 (**38.75%**) | 29,144,653 (**0.63%**) |
| unsafe | 661 (53.44%) | 28,566,068,266 (61.25%) | 4,617,047,368 (99.37%) |

**Same-file-source = the whole HDIFF13 set** (1,237/1,237,
576 safe; **0 rename-source cases**). Literals: 160 files,
10,848,568,410 planned bytes (18.87% of all-cases planned
57,489,843,802), `slice == planned` throughout.

**Does the two-version jump convert HDIFF13 to literals?**
Barely, and only compositionally. Literal count rises
104 → 160 vs the from-7.2.0 selection *on the same manifest*,
but the kind-transition matrix over all 1,255 shared targets
(rows = 7.2→7.3 verdict, cols = here) explains it exactly:

| 7.2→7.3 ↓ \ here → | literal | safe | unsafe |
|---|---|---|---|
| literal | 104 | 0 | 0 |
| safe | **47** | 440 | 29 |
| unsafe | **0** | 20 | 615 |

The 47 safe→literal files are exactly the set first shipped in
7.2.0 (no 7.1.0 original exists; cf. `RESULTS-7.1-to-7.2.md`
§5, same 47). **Zero unsafe→literal conversions.** The other
+9 literals sit among the 142 targets present only in this
pair's case set (changed 7.1→7.3, no 7.2→7.3 patch: 116 safe /
17 unsafe / 9 literal here). Verdicts on shared targets are
otherwise sticky: unsafe→unsafe 615, safe→safe 440.

## 3. Literal / unsupported / invalid; structural totals

- **Unsupported: 0** (all compress types empty, all sections raw).
- **Invalid: 0** — no recorded fetch anomaly (1,397/1,397 heads
  206, covers all fetched first pass), header sizes match the
  manifest everywhere, `literals_disagree = 0`.
  **No structural invalids in the wild on this pair.**
- Structural totals over 1,237 slices (1,709,679 covers;
  cover_count p50 6, p90 307, p99 13,410, max 716,026):
  zero-length covers **0**; backward deltas **591,851**;
  copyLength traps **2,992**; covers at old end **0**;
  literals disagree **0/1,237**; unsafe covers 951,964;
  tail literals 484,708,534 B.

## 4. Geometry and journal-cap fit

Unsafe (n = 661): **deficit p50 57,902 B, p90 143,926,802 B,
p99 271,453,614 B, max 343,968,728 B** (sum 16,151,421,511).
**Threatened p50 380 B, p90 131,093,154 B, p99 208,798,450 B,
max 233,142,855 B** (sum 12,708,961,908); threatened fraction
p90 **75.02%**, max 93.13%. Threatened buckets: ≤1 KiB 406 (61.4%),
1 KiB–1 MiB 115, 1–8 MiB 27, 8–64 MiB 32, 64–128 MiB 20,
128–256 MiB 61, ≥256 MiB 0 — the 128–256 MiB band alone is
61 of the 81 above-cap files.

First unsafe cover: p50 1, p90 4, p99 21, max 1,337; index 0:
311 (47.0%), index 1: 237 (35.9%), ≤5: 635/661 (96.1%) — the
two-version jump makes cover 0 unsafe even more often than
7.2→7.3 (17.3% at index 0 there).

**Journal fit over all 1,237 HDIFF13:**

| cap | files | planned retained | slice retained |
|---|---|---|---|
| 0 (safe only, = A2) | 46.56% | 38.75% | **0.63%** |
| ≤1 MiB | 88.68% | 43.22% | 38.25% |
| ≤8 MiB | 90.86% | 49.66% | 47.43% |
| ≤64 MiB | 93.45% | 68.51% | **64.75%** |
| ≤128 MiB | 95.07% | 74.84% | 70.60% |
| ≤256 MiB | 100% | 100% | 100% |
| ≤1% planned | 83.91% | 42.77% | 34.34% |
| ≤5% planned | 88.52% | 55.88% | 50.33% |

(256 MiB = 100% since max threatened 233,142,855 B. Percentile
journals reference in `pair-cuts` JSON: all-slice p50 19 B,
p90 5,348,769 B, p99 166,342,318 B.)

`extra_cuts.py`: cap-64 cohort journal sum 1,022,462,256 B
(975.1 MiB); concurrency top-1/2/4/8 at cap 64 =
58.6 / 116.6 / 218.6 / 386.2 MiB, plan-order sliding-4 peak
82.3 MiB (top-4 uncapped 891,986,125 B). Threatened intervals:
p50 1, p90 83, p99 8,928, max 156,103, sum 659,122. Section
volumes: covers 8,787,996 B, RLE ctrl+code 75,729,906 B,
literals 4,561,639,397 B.

**Above-64 MiB cohort: 81 files, all `.pck`**, 14,686,236,298 B
planned, **1,637,896,147 B slice bytes (35.25% of patch bytes)**,
max threatened 233,142,855 B (`BeydBanks2.pck`, 80.92% of its
288,130,165 B planned, slice 51,399,585 B, first unsafe cover
1), max planned 308,615,452 B. Above-128 MiB: 61 files,
11,736,805,333 B planned, 29.40% of slice bytes. Same 81-file
cohort as 7.1→7.2 (80 `.pck` + exe there): the BeyondUGC/Banks
rebuild for 7.2 dominates every 7.1-origin pair; from a 7.2.0
base those same banks only threaten ≤114 MB.

## 5. Clustering (pattern holds, tails heavier)

By planned size: <1 MiB 46/64 safe; 1–10 MiB 28/519 (5.4%);
10–50 MiB 501/528 (94.9%); ≥50 MiB 1/126 (0.8%). By slice size:
<1 KiB 496/502 safe; 100 KiB–1 MiB **0/23**; ≥10 MiB **0/99**.
By type: `.blk` 529/1,040 safe; **`.pck` 0/118 safe** (all of the
above-cap cohort); `.dll` 24/37. The 7.2→7.3 shape (unchanged
blocks safe, rewritten assets unsafe from cover 0/1) is
preserved; the two-version jump mainly deepens the unsafe tail
(planned ≥50 MiB grows 113 → 126 files, threatened p90 fraction
28% → 75%).

## 6. Bundle headline (this pair; main pair in its RESULTS)

151 bundles, tiling **151/151 ok**; bundle size p50 82,655,131 B,
p90 228,192,064 B, max 375,752,320 B, sum 15,494,760,431 B;
files/bundle p50 6, max 60; slice p50 1,504,977 B. Whole-bundle
wire = slice-Range wire (saved 0) as on both other pairs.
Sections raw 1,237/1,237, unsupported 0; literals section p50
1,317,291 B, sum 4,561,639,397 B. Per-pair file:
`bundle-stats-7.1-to-7.3.json` (shared `out/bundle-stats.json`
untouched).

## 7. Verify-apply via Sophon chunks (option b)

Olds reconstructed from the 7.1.0 chunk system as in
`RESULTS-7.1-to-7.2.md` §7 (build `sMXGW2ll3Fuu`, per-chunk and
final MD5 gates vs both manifests). Picks: smallest slices
≥256 KiB per class with old ≤4 MiB (2 + 2):

| index | verdict | slice B | old B (chunks) | planned B | disjoint | same-file 4096 | same-file 65536 |
|---|---|---|---|---|---|---|---|
| 185 `27889265.blk` | safe | 1,484,226 | 1,395,022 (2) | 1,484,659 | ✓ | ✓ | ✓ |
| 1079 `20839593.blk` | safe | 1,485,729 | 1,400,112 (2) | 1,486,116 | ✓ | ✓ | ✓ |
| 602 `HoYoChannel.dll` | unsafe | 311,183 | 2,340,264 (3) | 1,342,376 | ✓ | ✗ | ✗ |
| 1354 `globalgamemanagers` | unsafe | 418,615 | 1,974,028 (2) | 2,049,580 | ✓ | ✗ | ✗ |

Planner predicts same-file MD5 at both chunk sizes on all 4
picks (8/8 pair-picks across the two 7.1-origin pairs, 23/23
including the 7.2→7.3 run). `inplace-stats-7.1-to-7.3.json`
records `verify_apply: []` (main run `--verify-apply 0`; no
local 7.1.0 install to verify against) — chunk-based results in
`chunk-verify-7.1-to-7.3.json`.

## 8. Recommendation revision (D1/D5/D9 across three pairs)

Slice-byte retention by cap:

| cap | 7.2→7.3 | 7.1→7.2 | **7.1→7.3** |
|---|---|---|---|
| 0 (A2 only) | 1.82% | 1.20% | **0.63%** |
| 1 MiB | 45.30% | 46.27% | **38.25%** |
| 8 MiB | 61.97% | 57.32% | **47.43%** |
| 64 MiB | 92.65% | 62.08% | **64.75%** |
| 128 MiB | 100% | 73.48% | **70.60%** |
| 256 MiB | 100% | 100% | **100%** |

**Verdict: path C still wins everywhere; the specific
"C@64 MiB + A2 above cap" policy from the 7.2→7.3 run does
not.** On both 7.1-origin pairs the same 81-file `.pck` cohort
holds 35–38% of patch bytes above a 64 MiB journal, so:

- **Revised D1: C with 64 MiB journal cap + A1 temp-sibling
  patch above cap** (temp peak for the cohort ≤308,615,452 B
  planned/file here; DiskPlan charges journal peak ≤64 MiB×jobs
  plus above-cap temp peak, per TEMP D7/D8). Patch retention
  ~100% of slice bytes on all three measured pairs with the
  journal peak bounded.
- Alternative: journal cap 256 MiB (100% everywhere measured;
  max threatened observed 233.1 MB) at 4× journal peak and up
  to ~2×12.7 GB cohort journal IO on this pair — worse IO than
  temp-patching that cohort.
- A2 chunk fallback above cap forfeits 35.25% of patch bytes
  here / 37.92% on 7.1→7.2 (vs 7.35% on 7.2→7.3) — no longer
  acceptable as the standing above-cap policy across pairs.
- D remains rejected on all pairs (unsafe planned bytes wasted
  under D: 28,566,068,266 B here). A2-only slice retention
  (0.63–1.82%) is uniformly negligible.

D5 spike now covers three pairs / 3,829 cases; the bimodal
shape (tiny median journal, heavy `.pck` tail) is stable, the
tail's weight is pair-dependent — any cap policy must be set
from the multi-pair curve above, not the 7.2→7.3 pair alone.

## 9. Limitations

- Planner geometry from heads+covers; RLE tiling validated by
  reference apply on 4 chunk-verify picks.
- Chunk-reconstructed olds are MD5-gated vs both manifests;
  4 picks this pair.
- `hk4e_global` game manifest only, live state Dec 2026;
  7.1.0 chunk objects still served at probe time.
- Percentiles per `RESULTS.md` §1 definition.
