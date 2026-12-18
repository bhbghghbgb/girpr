# hdiffpatch-live — live bundle experiments (active research, not frozen)

Shared experiment tree for the two parallel evaluations that both need
**real 7.2.0 → 7.3.0 patch data**:

- **Bundle streaming** — `docs/girpr/TEMP-bundle-streaming-evaluation.md`
  (whole-bundle vs slice-Range vs section-Range costs; its DEC-15).
- **In-place patching** — `docs/girpr/TEMP-hdiffpatch-inplace-evaluation.md`
  (planner safety geometry; its D5).

The bundle-streaming session should **build on these scripts** rather
than re-deriving endpoints/parsers. In-place-specific analysis lives in
`in-place/`; everything else here is shared.

## Layout

| File | Who | What |
|---|---|---|
| `common.py` | shared | hyp/sophon endpoints, protobuf + patch-manifest parsers (adapted from `../update-predownload-live/capture_pre_download.py`), Range download helpers, HDIFF13 wire parser incl. Python reference `apply_slice` (disjoint + same-file simulation). |
| `fetch_cases.py` | shared | Enumerate from-tag cases for a version pair; cache slice heads (≤4 KiB Range each); optionally download whole slices/bundles, verify+copy old files from a live install into the workdir. Writes `cases.json`. |
| `stats_bundles.py` | shared (bundle-streaming primary) | Bundle/slice/section size distributions, bundle tiling check, wire estimates per strategy. Writes `out/bundle-stats.json`. |
| `bundle-streaming/worthy_fraction.py` | bundle-streaming only | Real gate-(a) estimate vs chunk manifests + gate-(c) MD5 vs install: worthy set, A-vs-B1 wire on worthy bundles, cap/budget sims. Writes `bundle-streaming/worthy-fraction-stats.json`. See `bundle-streaming/RESULTS.md` §10. |
| `bundle-streaming/simulate_strategies.py` | bundle-streaming only | Offline A/B1/B2/C wire+request simulations, DEC-03/04/06/07/08 cap/budget sweeps and lazy-retention proxy from `cases.json` + cached heads. Writes `bundle-streaming/bundle-streaming-stats.json`; see `bundle-streaming/RESULTS.md`. |
| `in-place/analyze_covers.py` | in-place only | Per-slice planner verdicts (safe iff every cover `old_pos ≥ Q`), deficit/threatened distributions, structural flags; optional `--verify-apply` disjoint-vs-same-file MD5 checks on real slices. Writes `in-place/inplace-stats.json` + `inplace-per-slice.json`. |
| `max-ram/max_ram_semantics.py` | max-ram only | Joint per-file `--max-ram-bytes` charges (chunk Staged payload + Ordered salvage port, BST slice/bundle, INP threatened) over the three pairs; demotion cross-tabs and concurrency-window fits. Writes `max-ram/max-ram-per-file*.json` + `max-ram-stats.json`; see `max-ram/RESULTS.md` and `docs/girpr/TEMP-max-ram-bytes-semantics.md`. |
| `max-mem/max_mem_compare.py`, `max-mem/demotion_cost.py` | max-mem only | Chunk-tier vs patch-tier RAM charges, Ordered demotion cost across the cap sweep, at-risk capture sizing. Writes `max-mem/max-mem-stats.json` + `max-mem/demotion-stats.json`; see `max-mem/RESULTS.md` and `max-mem/DEMOTION.md`. |
| `bounded-tier/bounded_tier_sim.py` | bounded-tier only | Middle-ground (banded/rolling-capture) chunk tier vs Ordered/Staged/partial/at-risk policies on demoted files: event-seek streams, retention, wire, peak assertion. Writes `bounded-tier/bounded-tier-stats.json`; see `bounded-tier/RESULTS.md` and `docs/girpr/TEMP-chunk-banded-tier.md`. |
| `bounded-tier/damage_sim.py`, `allplanned_sim.py`, `direction_ablation.py`, `hdd_timing.py` | bounded-tier only | Follow-up research: banded under missing/bitrot/hole/truncated/garbage/interrupted-repair/splice states; all-planned + en-us audio populations, chunk/shift geometry, uncapped windows; direction-pick ablation; unbuffered HDD wall-time of the copy schedules. Writes `damage-stats.json`, `allplanned-stats.json`, `direction-ablation-stats.json`, `timing-stats.json`, `planner-limits-stats.json`; see `bounded-tier/RESULTS-2.md` (incl. §8 planner limits). |

## Data discipline

- **Downloaded bytes never enter the tree.** Default workdir is
  `E:\Symlinks\Temp\opencode\hdiffpatch-live` (override:
  `GIRPR_LIVE_WORKDIR` or `--workdir`): `cases.json`, `heads/`,
  `covers/`, `slices/`, `bundles/`, `old/` (copies grabbed from the
  install, MD5-verified against the manifest before copying).
- **Committed outputs are the small statistics only**: `out/*.json`,
  `in-place/*.json`, and the session's results write-up.
- Region/version defaults match the machine's install: `hk4e_global`,
  from `7.2.0` (install at `E:\Volume 1\gem\power\Genshin Impact game`,
  `game_version=7.2.0`) to the `pre_download` tag (`7.3.0` at setup
  time; `diff_tags` includes both `7.2.0` and `7.1.0`).
- Full pair scale (measured at setup): **1,255 from-7.2.0 cases in 96
  bundles, 10.51 GB of bundle objects** in the `game` manifest alone.
  Planner/bundle statistics need only heads + covers sections
  (kilobytes per slice via Range); whole-slice/bundle downloads are
  for the small `--verify-apply` subset only.

## Smoke run (2026-12-15, setup session — biased sample, do not quote as results)

First 40 plan-order cases (`--max-cases 40 --head-probe --grab-old`):
40/40 heads HTTP 206; 32/32 declared old files size+MD5-verified
against the live install and copied to the workdir; 8 literal
(CopyOver, no old). Planner over the 32 HDIFF13 slices:
16 safe / 16 unsafe. `--verify-apply 2` (smallest slices per class):
safe ⇒ disjoint ≡ same-file ≡ planned MD5 (chunks 4096 and 65536);
unsafe ⇒ disjoint ≡ planned MD5 but same-file ≢ planned MD5 (both
chunk sizes) — the planner condition correctly predicts real
same-file corruption. Bundle tiling in stats is meaningless on a
truncated `--max-cases` selection (only complete bundles tile).

## Running the full experiment

```powershell
cd docs/archive/hdiffpatch-live
python fetch_cases.py --head-probe
python stats_bundles.py --probe-heads
python in-place/analyze_covers.py --verify-apply 3
```

Reruns are offline-fast: heads and covers sections are cached in the
workdir and reused. Python ≥3.14 required (`compression.zstd`).

Always run with defaults first: every script now fetches in parallel
(`--workers`, default 16) with per-request retry/backoff in
`common.py` (`--retries`, default 3 retries after the first attempt;
transient resets/timeouts and HTTP 408/425/429/5xx are retried, other
HTTP codes are recorded as data). A single case that still fails is
recorded in its own record/stats and never aborts the run, so a rerun
resumes from the caches. `fetch_cases.py` also reuses cached heads
whose parsed header matches the case's manifest sizes
(`--refresh-heads` forces a refetch of all heads;
a full 1,255-head refresh took 13.4 s wall in the 2026-12-15 full
run). Zero-length covers sections are handled without a Range request
(their `bytes=start-(start-1)` range is malformed). Full 7.2.0→7.3.0
results for the in-place experiment:
`in-place/RESULTS.md`.

Two further pairs were run the same day into **separate workdirs**
(index-keyed caches must never be mixed across pairs):
7.1.0→7.2.0 (`--package main --from-tag 7.1.0`, workdir
`…\hdiffpatch-live\7.1-to-7.2\`, results
`in-place/RESULTS-7.1-to-7.2.md`) and 7.1.0→7.3.0
(`--package pre_download --from-tag 7.1.0`, workdir
`…\hdiffpatch-live\7.1-to-7.3\`, results
`in-place/RESULTS-7.1-to-7.3.md`). Per-pair outputs use suffixed
filenames (`inplace-stats-<pair>.json`, `extra-cuts-<pair>.json`,
`pair-cuts-<pair>.json`, `bundle-stats-<pair>.json`,
`chunk-verify-<pair>.json`); `analyze_covers.py --out` derives its
per-slice detail name from the stats name. For pairs whose old
version is not installed, `in-place/chunk_verify.py` reconstructs
small old files from the Sophon chunk system (MD5-gated) for
verify-apply picks. Headline cross-pair finding: the C@64 MiB
journal recommendation from 7.2→7.3 retains only 62–65% of slice
bytes on 7.1-origin pairs (81-file `.pck` cohort above cap) —
see the RESULTS §8 revisions.
