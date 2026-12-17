# DEMOTION — cap-sweep frequency and seek cost of the chunk Staged → Ordered fallback

> Run 2026-12-17, branch `update-mode`, companion to [RESULTS](RESULTS.md).
> Script + machine-readable output in this directory:
> `demotion_cost.py`, `demotion-stats.json`. It re-runs the frozen
> `max_mem_compare.py` model read-only over the same cached chunk
> manifests / cases, and joins the committed
> `../max-ram/max-ram-per-file*.json`. Nothing was downloaded.
> Population: the same three pristine GI update pairs (7.2→7.3,
> 7.1→7.2, 7.1→7.3), worthy-HDIFF13 subset for the seek half
> (1,139 / 1,086 / 1,225 files), every planned file for the frequency
> half (1,255 / 1,177 / 1,397).

## 1. What this adds to the parent study

[RESULTS](RESULTS.md) already reports the 16/64/128/256 MiB per-job cap
coverage (files and planned bytes), the cohort-wide staged/capture vs
ordered source-run totals, and the at-risk capture size. This record adds
the cap-sweep side of the same question, which the parent left implicit:

- the **512 MiB and 1 GiB rows** (the parent stops at 256 MiB);
- the **all-planned** population twin of every cap row, not just the
  patch-worthy subset;
- the **demoted subset's byte weights** (planned bytes and payload bytes),
  not only its file count;
- the **seek proxy restricted to the demoted files** (capture vs ordered
  source runs), per-file ordered-run percentiles, the demoted share of the
  cohort's ordered runs, and the number of source-copy chunks involved;
- the per-file **payload / file-size ratio** distribution.

## 2. Method

Identical model to `max_mem_compare.py` (pristine gates; a file is demoted
when `staged_payload > cap`, the shipped `decide_tier` rule; the salvage
order is the shipped one). Seek proxy: maximal contiguous source segments
in tier read order, at chunk granularity. Staged capture reads sources in
destination order; Ordered reads each source at write time, interleaved
with destination writes. The proxy counts source-run discontinuities only,
so it **understates** Ordered: it does not count the per-copy
source↔dest alternation, nor destination write seeks. Percentiles are
`common.dist_stats` floor-index. Byte weights are `planned_bytes` unless
labelled payload.

## 3. Staged payload (Q1)

Payload is the RAM hold: the uncompressed bytes of bad chunks that still
have an intact same-file source. Overall p50 is 0 (51–57% of worthy files
stage nothing); the rows below are the rest of the distribution.

| pair | payload Σ | % of worthy planned | % of all planned | files payload>0 | payload/planned given >0 p50/p90/p99 | payload p90/p99/max (MiB) |
|---|---:|---:|---:|---:|---|---|
| 7.2→7.3 | 23.38 GiB | 63.9% | 52.3% | 528 (46.4%) | 57.1% / 89.0% / 97.2% | 39.8 / 303.3 / 399.3 |
| 7.1→7.2 | 16.32 GiB | 46.3% | 41.0% | 469 (43.2%) | 46.7% / 90.7% / 97.5% | 32.3 / 311.9 / 391.8 |
| 7.1→7.3 | 20.83 GiB | 48.7% | 38.9% | 602 (49.1%) | 48.6% / 89.2% / 97.0% | 33.7 / 313.9 / 389.8 |

The two "% planned" columns differ only in the denominator: the payload
sum is the same, but the worthy subset excludes files with no usable
HDIFF13 patch. Payload-positive files are 43–49% of worthy files but hold
92.7–95.0% of worthy planned bytes ([RESULTS](RESULTS.md) §2).

## 4. Demotion frequency (Q2)

No budget is set by default, so no file is demoted unless the operator
passes `--max-job-mem-budget-bytes` / `--max-global-mem-budget-bytes`.
Cells are **files / planned bytes / payload bytes** demoted, per pair
(7.2→7.3 · 7.1→7.2 · 7.1→7.3). Worthy-HDIFF13 subset:

| cap | 7.2→7.3 | 7.1→7.2 | 7.1→7.3 |
|---|---|---|---|
| 64 MiB | 9.0% / 54.9% / 67.4% | 5.1% / 36.3% / 58.4% | 5.1% / 35.7% / 55.9% |
| 128 MiB | 5.4% / 39.3% / 52.9% | 2.1% / 20.1% / 41.5% | 2.9% / 23.8% / 45.1% |
| 256 MiB | 1.2% / 13.1% / 19.4% | 1.8% / 18.3% / 37.8% | 2.0% / 18.5% / 35.5% |
| 512 MiB | 0 / 0 / 0 | 0 / 0 / 0 | 0 / 0 / 0 |

All planned files (frequency only; the committed JSONs store no runs):

| cap | 7.2→7.3 | 7.1→7.2 | 7.1→7.3 |
|---|---|---|---|
| 64 MiB | 8.2% / 44.9% / 67.4% | 4.7% / 32.1% / 58.4% | 4.5% / 28.5% / 55.9% |
| 128 MiB | 4.9% / 32.2% / 52.9% | 2.0% / 17.8% / 41.5% | 2.5% / 19.0% / 45.1% |
| 256 MiB | 1.1% / 10.7% / 19.4% | 1.7% / 16.2% / 37.8% | 1.7% / 14.8% / 35.5% |
| 512 MiB | 0 / 0 / 0 | 0 / 0 / 0 | 0 / 0 / 0 |

The byte weighting is the finding: a 64 MiB cap demotes 5–9% of files but
36–55% of planned bytes and 56–67% of payload bytes. The largest measured
payload is 399.3 MiB, so **512 MiB per job demotes nothing** in every
population.

## 5. Seek cost of the demoted files (Q3)

Worthy-HDIFF13, pristine. `capture` = source runs Staged would read (in
destination order); `ordered` = source runs the Ordered direction actually
reads. `share` is the demoted files' ordered runs over the pair's whole
cohort ordered runs.

| cap | pair | ordered / capture runs | ratio | share of cohort ordered | ordered runs/file p50 / p90 / p99 |
|---|---|---|---:|---:|---|
| 64 MiB | 7.2→7.3 | 14,593 / 1,594 | 9.2× | 92.3% | 122 / 272 / 342 |
| 64 MiB | 7.1→7.2 | 8,764 / 758 | 11.6× | 84.9% | 93 / 303 / 346 |
| 64 MiB | 7.1→7.3 | 10,651 / 725 | 14.7× | 83.2% | 132 / 303 / 344 |
| 128 MiB | 7.2→7.3 | 11,382 / 671 | 17.0× | 72.0% | 146 / 298 / 351 |
| 128 MiB | 7.1→7.2 | 6,165 / 59 | 104.5× | 59.7% | 275 / 315 / 346 |
| 128 MiB | 7.1→7.3 | 8,554 / 102 | 83.9× | 66.8% | 258 / 310 / 344 |
| 256 MiB | 7.2→7.3 | 4,143 / 28 | 148.0× | 26.2% | 298 / 342 / 351 |
| 256 MiB | 7.1→7.2 | 5,610 / 50 | 112.2× | 54.3% | 281 / 337 / 346 |
| 256 MiB | 7.1→7.3 | 6,738 / 67 | 100.6× | 52.6% | 282 / 315 / 344 |

Reading the table:

- Ordered stays at ~910–927 source runs per GiB of live payload at every
  cap; Staged capture on the same files is only ~60–100 runs/GiB. The
  ratio grows with the cap because the files that remain demoted are
  larger and their capture pass is nearly sequential.
- At 64 MiB the demoted files own 83–92% of the cohort's ordered runs
  while being 5–9% of files. In these files Ordered is essentially one
  run per copied chunk (14,593 / 8,764 / 10,651 source-copy chunks, i.e.
  ~142 / 159 / 169 per demoted file): every copy is a source seek, and the
  proxy still does not count the source↔dest alternation or the writes.
- The network cost of demotion stays tiny in these pristine populations:
  +0.006–0.092% wire, 1–2 files per pair, because the direction choice
  keeps ≥99.9% of salvageable bytes ([RESULTS](RESULTS.md) §3.2). The
  at-risk bytes a bounded retention cache would need to restore full
  reuse are 1.3–8.8 MiB total, 0.006–0.037% of payload (§7 there). The
  demotion's cost is seeks and determinism, not downloads.

## 6. Limitations

- Same as [RESULTS](RESULTS.md) §6: pristine gates only, synthetic damage
  was not re-run here, seek counts are structural proxies (no timings),
  windows are plan-order proxies, pairs overlap.
- The all-planned half is frequency only: the committed max-ram JSONs do
  not store per-file source runs, so no seek claim is made over that
  population. Its demoted set is, by construction, almost the same files
  as the worthy one (the payload tail is patch-worthy).
- The run proxy is an undercount for Ordered (§2), so the ratios above are
  conservative.
