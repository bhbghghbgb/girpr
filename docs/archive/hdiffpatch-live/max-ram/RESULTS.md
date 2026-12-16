# RESULTS — `--max-ram-bytes` joint charge measurement (three pairs)

> Run 2026-12-16, branch `update-mode` at `189e77ca`. Decision
> context: `docs/girpr/TEMP-max-ram-bytes-semantics.md` (the fallback
> question when patch repair also charges `--max-ram-bytes`).
> Scripts + machine-readable output in this directory:
> `max_ram_semantics.py`, `max-ram-per-file*.json` (3,829 per-file
> records), `max-ram-stats.json`. Nothing downloaded for this run:
> committed per-slice JSONs joined to the cached chunk manifests in
> the workdir `E:\Symlinks\Temp\opencode\hdiffpatch-live` (the same
> caches the worthy-fraction runs used).

## 1. Method

For every case in the three pristine-update populations
(7.2→7.3: 1,255; 7.1→7.2: 1,177; 7.1→7.3: 1,397) one record carries
all four candidate RAM charges on the *same file*:

| field | definition (executor-exact) |
|---|---|
| `slice_bytes` | patch slice length (BST B1 charge); bundle charge in `bundle_bytes` |
| `threatened_bytes` | INP journal size (path C formula, in-place runs) |
| `staged_payload_bytes` | chunk Staged payload: Σ uncompressed sizes of bad chunks with an intact same-file source (`inplace.rs staged_payload`) |
| `est_chunk_*_bytes` | chunk download wire (compressed Σ): staged = chunks with no source; ordered = chunks the salvage order does not keep live |

Pristine model (identical to `worthy_fraction.py`): the local
install is exactly the local chunk manifest's tiles, so `dest_ok` =
a local chunk at the same offset with the same identity, and every
same-file source present locally is intact. The salvage order is a
line-for-line port of `reuse.rs salvage_order_refs` (verified
against its three worked unit cases). Gate (a) recomputed
executor-exactly, gate (c) by the manifest-identity proxy
(bundle-streaming RESULTS §11.1, validated 100%).

**Cross-checks (all pass, asserted in the JSON `checks`):**
recomputed gate-(a) counts 1,151 / 1,092 / 1,237 and worthy counts
1151 / 1092 / 1237 equal the committed worthy JSONs; worthy slice
sums equal `wire_B1_bytes` exactly on all three pairs.
Percentiles are `common.dist_stats` floor-index. `--stats-only`
reproduces every statistic from the committed per-file JSONs alone
(only the `checks` provenance block differs).

Caveats up front: pristine scenario only (damaged installs differ —
see TEMP doc §9); plan order = manifest order; sliding windows are
order proxies for `--jobs` concurrency, not timed measurements;
the two 7.3 pairs share a patch build, so pooled rows double-count
files (per-pair rows are the evidence).

## 2. The three charges per file (worthy HDIFF13)

| charge (MiB) | pair | n | p50 | p90 | p99 | max | Σ cohort |
|---|---|---|---|---|---|---|---|
| slice | 7.2→7.3 | 1,139 | 1.27 | 3.09 | 17.51 | 41.35 | 1,805 |
| | 7.1→7.2 | 1,086 | 1.37 | 3.74 | 29.51 | 306.76 | 3,142 |
| | 7.1→7.3 | 1,225 | 1.26 | 5.87 | 31.84 | 306.76 | 3,838 |
| threatened (journal) | 7.2→7.3 | | 0 | 1.04 | 76.57 | 108.87 | 4,415 |
| | 7.1→7.2 | | 0 | 4.87 | 155.67 | 222.31 | 10,812 |
| | 7.1→7.3 | | 0 | 4.04 | 158.64 | 222.34 | 12,094 |
| slice+threatened | 7.2→7.3 | | 1.29 | 10.37 | 85.02 | 116.40 | 6,221 |
| | 7.1→7.2 | | 1.40 | 16.23 | 184.71 | 307.32 | 13,954 |
| | 7.1→7.3 | | 1.27 | 16.66 | 185.91 | 307.32 | 15,932 |
| staged payload | 7.2→7.3 | | 0 | 39.84 | 303.27 | 399.32 | 23,941 |
| | 7.1→7.2 | | 0 | 32.28 | 311.88 | 391.80 | 16,708 |
| | 7.1→7.3 | | 0 | 33.68 | 313.93 | 389.84 | 21,333 |
| bundle (A charge, per file record) | all | | 55–61 | 97–100 | 146–181 | 259–340 | — |

All-planned staged payload (1,255 / 1,177 / 1,397 files): zero for
57.9% / 60.2% / 56.8%, p90 37.0 / 31.0 / 32.3 MiB, p99 ≈295–310 MiB,
max ≈390–399 MiB.

## 3. "Chunk RAM is usually lower" — false where it matters

Unconditionally the staged payload looks cheap (median 0). That is
a mixture of two populations (worthy HDIFF13, `payload_split`):

| subset | pair | n | staged payload | slice p50 | planned p50 | safe % |
|---|---|---|---|---|---|---|
| payload > 0 | 7.2→7.3 | 528 | p50 22.38 MiB, p90 135.9 | **95 B** | 39.8 MiB | 78.8% |
| | 7.1→7.2 | 469 | p50 17.23 MiB, p90 80.9 | **125 B** | 40.5 MiB | 75.9% |
| | 7.1→7.3 | 602 | p50 17.78 MiB, p90 69.9 | **115 B** | 39.3 MiB | 79.2% |
| payload = 0 | all | 611–623 | 0 | ~1.55 MiB | ~1.5 MiB | 15–16% |

- Given a nonzero payload, `staged > slice` for **94–100%** of
  files (7.2→7.3: 100%, minimum ratio 4.9×; conditional median
  ratio ≈10⁵× because the median payload-positive slice is ~100 B
  — a cover-only patch over moved chunks). `staged > slice+
  threatened` for 83–97% of payload-positive files.
- Mechanism: payload-positive files are large, mostly-unchanged
  blocks whose few bad chunks *moved* — chunk repair must stage
  the moved bytes (tens of MiB); a patch encodes the move in
  ~100 B of covers. Payload-zero files are small, genuinely
  rewritten files: nothing to stage, patch slice ≈ changed bytes.
- So a patch-RAM failure demoted to chunk-Staged usually
  *increases* the RAM demand, by orders of magnitude, whenever
  there is a payload at all. It fits a given cap only when the
  payload happens to be small or zero.

## 4. Ordered ≈ Staged on network (pristine)

| pair (worthy) | est if Staged | est if Ordered | Δ | files losing anything |
|---|---|---|---|---|
| 7.2→7.3 | 8,954,089,209 | 8,961,847,998 | +7.8 MB (0.09%) | 1 / 1,151 |
| 7.1→7.2 | 14,502,252,304 | 14,503,385,040 | +1.1 MB (0.01%) | 2 / 1,092 |
| 7.1→7.3 | 16,786,390,236 | 16,787,289,500 | +0.9 MB (0.01%) | 2 / 1,237 |

The salvage order keeps essentially every intact source live in
these populations (ordered-live uncompressed ≈ staged payload,
25.09 vs 25.10 GB on 7.2→7.3): pristine updates shift content
directionally, and one direction per file keeps ≥99.9% of
salvageable bytes. Demoting Staged→Ordered therefore costs ~zero
wire *here* — the tier's real pristine-era value is seek pattern
and determinism, not network. (Damaged/mixed-direction files are
exactly where this can fail; unmeasured, see §7.)

What demotion *does* cost is the patch saving itself: patch-RAM
failure → chunk anything pays `est` (cohort 8.95–16.79 GB worthy)
instead of slice wire (2.37–4.50 GB). A disk patch rung keeps the
saving; chunk rungs do not.

## 5. Demotion cross-tab at per-file caps (worthy set)

Patch RAM charge = slice+threatened (lazy/transient model).
"Staged fits" = `staged_payload ≤ cap` for the same file.

| cap | pair | patch fails | of which slice-tipped | journal-tipped | staged fits fails | converse: patch fits, staged > cap |
|---|---|---|---|---|---|---|
| 16 MiB | 7.2→7.3 | 107 (9.3%) | 33 | 74 | 25 (23%) | 254 |
| | 7.1→7.2 | 114 (10.4%) | 58 | 56 | 60 (53%) | 196 |
| | 7.1→7.3 | 136 (11.0%) | 81 | 55 | 68 (50%) | 263 |
| 64 MiB | 7.2→7.3 | 32 (2.8%) | 0 | 32 | 2 (6%) | 73 |
| | 7.1→7.2 | 82 (7.5%) | 2 | 80 | 50 (61%) | 23 |
| | 7.1→7.3 | 89 (7.2%) | 2 | 87 | 55 (62%) | 29 |
| 128 MiB | 7.2→7.3 | 0 | — | — | — | 62 |
| | 7.1→7.2 | 57 (5.2%) | 2 | 55 | 57 (100%) | 23 |
| | 7.1→7.3 | 71 (5.7%) | 2 | 69 | 71 (100%) | 35 |
| 256 MiB | 7.2→7.3 | 0 | — | — | — | 14 |
| | 7.1→7.2 | 5 (0.5%) | 2 | 3 | 5 (100%) | 20 |
| | 7.1→7.3 | 5 (0.4%) | 2 | 3 | 5 (100%) | 24 |

At 64 MiB the journal is the tipping charge on 7.1 pairs (80–87 of
82–89 fails) — and a disk journal removes exactly that tip
without touching patch retention. At 256 MiB the only fails are
the two 306.76 MiB UR slices (×2 pairs) plus three journal-tipped
files.

## 6. Coverage and concurrency windows

Per-file charge ≤ cap (lazy/transient reading; a file over cap is
in the *next* tier, not lost — see TEMP doc). Worthy set,
slice+threatened: at 64 MiB, 92.5–97.2% of files (45–89% of patch
bytes); at 128 MiB 94.3–100% (52–100%); at 256 MiB ≥99.5%
(77–100%). Slice alone at 64 MiB: 99.8–100% of files on every pair.
Threatened alone (RAM-journal tier reach): ≤1 MiB covers
89.0–90.1% of worthy files, cohort journal sum 15.6–19.9 MiB
(files under cap); ≤64 MiB covers 92.7–97.7%.

Plan-order sliding windows of 4 worthy-HDIFF13 files (`window_fit`,
fraction of windows whose summed charge ≤ pool):

| charge, win4 | ≤64 MiB | ≤128 MiB | ≤256 MiB | ≤512 MiB | max window |
|---|---|---|---|---|---|
| slice | 99–100% | 99.3–100% | 99.3–100% | 100% | 51–317 MiB |
| slice+threatened | 73–88% | 78–99% | 96–100% | 99.7–100% | 184–641 MiB |
| threatened | 74–90% | 82–99.5% | 98.6–100% | 100% | 152–544 MiB |
| staged payload | 63–74% | 77–91% | 91–93% | 99.7–100% | 502–723 MiB |

Contrast with prefetch-all retention under the same pool value
(worthy sims, committed JSONs): at a 128 MiB budget B1 prefetch
retains 97 / 153 / 272 slices of 1,151 / 1,092 / 1,237 (8–22% of
files) vs lazy per-file ≤128 MiB charge covering 94–100% of
files. At 256 MiB: 173 / 233 / 458 slices (15–37%) vs ≥99.5%.
Retention shape, not the flag value, decides what a tight
`--max-ram-bytes` does to patch coverage.

Interval-table RAM (disk-journal branch): ×16 B/entry —
p50 16 B, p90 ≤1.4 KiB, p99 ≈0.13 MiB, max 2.5–2.7 MiB per file.

## 7. Limitations

- Pristine installs only. In a damaged install, `source_ok`/`dest_ok`
  come from the scan (corrupt sources drop out of both payload and
  salvage), payloads shrink toward the intact subset, and
  mixed-direction reflow can make Ordered lose real wire vs
  Staged. The pristine Ordered≈Staged result must not be quoted
  for damaged runs.
- Sliding windows assume the four consecutive plan-order files are
  simultaneously in flight with full charges held for their whole
  attempts — a jobs-window proxy: pessimistic for short files,
  optimistic when long files overlap across window boundaries.
- `usable_len` for the salvage port is the local file size;
  the eager-trim variant (report.rs/inplace.rs) can only shrink
  it when every source already fits the target size, which does
  not change live verdicts. Staged capture failures (hash/IO)
  that demote individual chunks to downloads in the real writer
  are modelled as success (pristine ⇒ correct).
- Pairs overlap (shared 7.3.0 patch build); pooled rows are scale
  references only.
- Bundle-A concurrency uses the earlier grouped/manifest lazy
  proxies (bundle-streaming RESULTS §6.5); not recomputed here.
