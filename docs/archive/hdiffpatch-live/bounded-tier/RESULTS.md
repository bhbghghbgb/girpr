# RESULTS — bounded (banded) chunk tier vs Staged/Ordered demotion

> Run 2026-12-18, branch `update-mode` at `ad66b570`. Script +
> machine-readable output in this directory: `bounded_tier_sim.py`,
> `bounded-tier-stats.json`. Companion to [../max-mem/RESULTS.md](../max-mem/RESULTS.md)
> and [../max-mem/DEMOTION.md](../max-mem/DEMOTION.md); design record:
> `docs/girpr/TEMP-chunk-banded-tier.md`. Nothing was downloaded; the
> script reuses the same cached chunk manifests / cases and the
> `max_mem_compare.py` pristine model.

> Supersedes a throwaway Temp simulation of the same question
> (`bounded_tier_sim.py` workdir copy, never committed): its `wave`
> policy captured sources after earlier waves had clobbered them and
> undercounted retention. This script simulates band-start
> intactness exactly and asserts the banded peak never exceeds the cap.

## 1. Question

For files the shipped `decide_tier` demotes from Staged to Ordered
(staged payload > per-job cap), can a chunk tier that treats the cap
as a *budget to work within* recover Staged's seek pattern without
its RAM hold — and at what retention/wire cost? DEMOTION.md sized the
demotion (frequency, byte weights, run-proxy seek cost); this record
prices the candidate middle tiers.

## 2. Method

Population: worthy-HDIFF13 subset, pristine gates (identical to
`max_mem_compare.py`): 1,139 / 1,086 / 1,225 files. Every row below
is the **demoted subset at that cap** (`payload > cap`), the files a
middle tier would actually serve differently.

Policies (per file, cap `M`):

- `ordered` — today's Ordered: shipped direction (max live chunks,
  tie ascending), live sources copied at write time, rest downloaded.
- `staged` — today's Staged, reference only (violates `M`): capture
  every source-bearing bad chunk, forward writes.
- `ar` — Ordered direction + precapture of the at-risk set
  (`payload − live`, RESULTS §7 of max-mem) subset fitting `M`.
- `partial` — forward writes; capture first-fit in dest order up to
  `M`; the rest ascending-live copy or download.
- `banded` — rolling capture: partition the write order into bands
  whose captured bytes fit `M` minus precaptured bytes still held;
  capture each band's intact sources, then write the band. Sources
  clobbered by strictly earlier bands are precaptured up front
  (all of them if they fit, else a wire-density-selected subset).
  A chunk larger than its band budget falls back to live copy (if it
  survives all earlier scheduled writes) or download. Both
  directions are planned; the pick is retained bytes, then seeks,
  then precaptured bytes, then ascending.

**Seek proxy (changed from the run proxies):** exact chunk-granularity
event streams over the one in-place handle (reads and writes in
schedule order). *Seeks* = transitions neither forward-adjacent
(`next == prev end`) nor backward-adjacent (`next end == prev
start`); *seek distance* sums `|next − prev end|` over seeks;
*alternations* count read↔write transitions. This counts the
destination writes and source↔dest bounce the max-mem run proxies
omit — absolute numbers are not comparable to DEMOTION.md's run
counts, but all policies here share one scale. Wire = declared
compressed sizes of downloaded bad chunks; retained = uncompressed
bytes of sourceful bad chunks supplied without download.

## 3. Results at 64 MiB (the DEMOTION headline cap)

| pair | policy | seeks | seek dist (GiB) | alternations | retained (GiB) | wire (GiB) |
|---|---|---:|---:|---:|---:|---:|
| 7.2→7.3 (103 files, 15.75 GiB payload) | ordered | 29,101 | 124.1 | 29,101 | 15.74 | 3.71 |
| | **banded** | **2,003** | **16.5** | **537** | **15.75** | **3.70** |
| | staged (ref) | 1,594 | 22.9 | 103 | 15.75 | 3.70 |
| | ar | 29,105 | 124.2 | 29,101 | 15.75 | 3.70 |
| | partial | 1,147 | 14.5 | 103 | 6.42 | 12.30 |
| 7.1→7.2 (55 files, 9.53 GiB) | ordered | 17,483 | 113.7 | 17,483 | 9.53 | 2.80 |
| | **banded** | **1,003** | **11.6** | **315** | **9.53** | **2.80** |
| | staged (ref) | 758 | 14.2 | 55 | 9.53 | 2.80 |
| | ar | 17,483 | 113.7 | 17,483 | 9.53 | 2.80 |
| | partial | 599 | 8.7 | 55 | 3.43 | 8.77 |
| 7.1→7.3 (63 files, 11.64 GiB) | ordered | 21,248 | 175.9 | 21,248 | 11.64 | 3.17 |
| | **banded** | **1,033** | **13.9** | **389** | **11.64** | **3.17** |
| | staged (ref) | 725 | 16.3 | 63 | 11.64 | 3.17 |
| | ar | 21,248 | 175.9 | 21,248 | 11.64 | 3.17 |
| | partial | 615 | 9.6 | 63 | 3.93 | 10.71 |

Reading:

- **Banded = Staged retention and wire, at 1.26–1.42× Staged's seek
  count and 14.5–20.6× fewer seeks than Ordered.** Seek *distance*
  is often below Staged's (bands write monotonically in the chosen
  direction instead of capture-then-forward-restart).
- **`ar` fixes the last ≤9 MiB of wire and nothing else:** seek
  counts are Ordered's to within ±4 events. Retention was never
  the demotion cost in these populations (DEMOTION.md §5) — seeks
  are, and `ar` does not batch a single read.
- **`partial` is the seek-optimal policy and still loses:** fewest
  seeks at 64 MiB on two pairs, but it retains only 34–41% of
  payload and downloads +5.96…+8.60 GiB more than Staged. Spending
  the whole budget on one upfront capture is strictly worse than
  re-spending it per band, unless retention is free — which, in
  descending-geometry big files, it is not (nothing is
  forward-live).

## 4. Cap sweep (demoted subsets, all pairs)

Banded seeks / Ordered seeks; banded retained equals payload in
**every** row (precapture + band capture cover all sourceful bad
chunks pristine); banded peak ≤ cap asserted in-script.

| cap | demoted files (3 pairs) | banded seeks | ordered seeks | ratio | banded/staged seeks | bands/file |
|---|---|---|---|---|---|---:|
| 16 MiB | 336 / 250 / 331 | 4,751 / 3,096 / 3,855 | 40,581 / 27,230 / 34,806 | 8.5–9.0× | 2.06–2.20× | 4.3–4.8 |
| 64 MiB | 103 / 55 / 63 | 2,003 / 1,003 / 1,033 | 29,101 / 17,483 / 21,248 | 14.5–20.6× | 1.26–1.42× | 3.1–3.6 |
| 128 MiB | 62 / 23 / 35 | 819 / 147 / 222 | 22,710 / 12,307 / 17,073 | 27.7–83.7× | 1.22–2.49× | 2.2–2.9 |
| 256 MiB | 14 / 20 / 24 | 56 / 90 / 115 | 8,272 / 11,200 / 13,452 | 117–148× | 1.72–2.00× | 2.0 |

Precaptured bytes (cohort totals at 16/64 MiB; 0 at ≥128 MiB on the
7.1 pairs): 16.6/16.0/31.9 MiB and 6.6/31.0/22.6 MiB — the
inter-band-clobbered set is one to two orders below payload, grows
as bands shrink (more clobberers land in strictly earlier bands),
and stays far below any cap in these populations. It is *not*
bounded in general (mixed-direction geometry, §6) — the planner
budgets it and downloads the overflow.

Sourceful bad-chunk sizes across the worthy subsets (21,798 /
15,242 / 19,426 chunks): p50 1.11 MiB, p90 1.48 MiB, p99 ≈2.0 MiB,
max 4.0 MiB on every pair. A 16 MiB band therefore holds ~14 median
chunks — banding is already effective at the smallest cap swept,
and no measured chunk exceeds any swept cap, so the
oversized-chunk live-copy fallback never fires pristine.

## 5. What this settles

- The middle tier exists and is not a compromise: **within the cap
  it achieves Staged's retention/wire and ~Staged's seek count**
  on the measured populations, for every cap ≥16 MiB. The binary
  Staged/Ordered choice at the cap is a false dichotomy caused by
  treating the budget as a threshold instead of a reusable buffer.
- There is no file-level cutoff at which falling back to Ordered
  (for cap > 0) is preferable in this model: banded seeks decrease
  monotonically in cap, retention is Staged-equal throughout, and
  the oversized/tiny-band cases degrade per-chunk to Ordered's own
  dispositions. Cutoff analysis is in the TEMP design doc §5.
- Upfront-capture policies (`partial`, and `ar`+cache-fill in the
  superseded sim) are dominated by per-band reuse of the same
  budget, except for raw seek count where `partial` wins by
  sacrificing GiB of wire.

## 6. Limitations

- Same as max-mem RESULTS §6: pristine gates, synthetic damage not
  re-run here, no timings (event proxies, chunk granularity; the
  512 KiB piece alternation inside a live copy is not modelled,
  which understates Ordered/banded-fallback copies equally).
- **Mixed-direction geometry is the unmeasured case** (an
  interrupted/partial update in one file). Banded correctness does
  not depend on it (planner simulates the written union exactly;
  misses download), but precapture need and seek quality there are
  model predictions, not measurements. A damaged-install sim
  (bitrot + mixed old/new splices over these manifests, as in
  max_mem_compare scenarios) is the natural follow-up before
  shipping, and the planner's budgeted precapture is designed for
  exactly the case where at-risk stops being tiny.
- Downloads are modelled as sequential dest writes in band order;
  the shipped Staged disjoint window (fetch/decode overlap) has no
  banded counterpart in v1 — pristine banded downloads are the
  no-source chunks only, but latency-bound installs would feel it.
- Pairs overlap; pooled readings are scale references only.

## 7. Reproduce

```powershell
python docs/archive/hdiffpatch-live/bounded-tier/bounded_tier_sim.py
# offline; reads the cached manifests/cases in
# E:\Symlinks\Temp\opencode\hdiffpatch-live (GIRPR_LIVE_WORKDIR or
# --workdir to override); writes bounded-tier-stats.json beside itself
```
