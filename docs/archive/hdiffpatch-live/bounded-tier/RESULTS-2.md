# RESULTS-2 — banded tier under damage/interruption, all-planned twins, direction ablation, HDD timing

> Run 2026-12-18, branch `update-mode` at `49972640`. Companion to
> [RESULTS](RESULTS.md) and `docs/girpr/TEMP-chunk-banded-tier.md`
> (parent commit `ad66b570` measurements). Scripts + machine-readable
> output in this directory: `damage_sim.py` / `damage-stats.json`,
> `allplanned_sim.py` / `allplanned-stats.json`,
> `direction_ablation.py` / `direction-ablation-stats.json`,
> `hdd_timing.py` / `timing-stats.json`. Nothing downloaded except
> two en-us chunk-manifest blobs (~few MiB, workdir cache only).

## 0. Usage reality check (operator guidance for this research)

- **Typical**: update from one version older; repair of an intact
  up-to-date copy. Live API verified 2026-12-18: `main` tag is still
  **7.3.0** (diff_tags 7.2.0, 7.1.0), so the typical pair is
  7.2→7.3 — our primary population. ≥2 versions older =
  7.1→7.3 (also measured). Local install on this machine:
  `game_version=7.3.0` on E: (Seagate ST1000LM048 HDD), 12 GiB RAM.
- **Typical corruptions**: missing files, interrupted repair.
  Bitrot / truncated files / torrent holes / garbage are
  exceptional (and usually combined with an old copy). They are
  modelled below for correctness/robustness, but no optimization
  decision is allowed to trade the typical cases for them.
- **Preference when forced to decide: smaller network download
  over seek avoidance.** Applied below as retention-first
  lexicographic scoring. Headline: banded needs no such trade —
  it dominates Ordered on wire in every scenario measured.
- Garbage files must be handled (they are: payload 0, full
  download, §1) but do not shape the design.

## 1. Damage & interruption scenarios (`damage_sim.py`)

Worthy-HDIFF13 subset, policies/proxies identical to RESULTS.md.
Pooled over the three pairs (pairs overlap; scale reference).
Demoted subset per scenario/cap. `retained_lt` = files where
banded retained **less** than Ordered (design invariant: 0).

| scenario | cap | demoted | payload (GiB) | Ordered seeks | Banded seeks | ratio | banded−ordered retained | banded precapture |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| pristine (control) | 64 | 221 | 36.92 | 67,832 | 4,039 | 16.8× | +8.8 MiB | 60.2 MiB |
| bitrot 1% | 64 | 220 | 36.48 | 67,011 | 4,314 | 15.5× | +8.8 MiB | 59.1 MiB |
| bitrot 5% | 64 | 218 | 34.92 | 64,203 | 5,144 | 12.5× | +7.8 MiB | 80.9 MiB |
| hole segment 10% | 64 | 205 | 32.05 | 58,832 | 3,390 | 17.4× | +8.8 MiB | 67.6 MiB |
| truncated 50% | 64 | 114 | 13.76 | 25,086 | 781 | 32.1× | +8.8 MiB | 0 |
| missing file | any | 0 | 0 | — | — | — | — | — |
| garbage file | any | 0 | 0 | — | — | — | — | — |
| interrupted Ordered 50% | 64 | 114 | 13.95 | 25,299 | 765 | 33.1× | 0 | 0 |
| interrupted forward 50% | 64 | 110 | 13.03 | 23,816 | 716 | 33.3× | 0 | 1.1 MiB |
| splice prefix 50% (half-applied update) | 64 | 110 | 13.16 | 24,054 | 726 | 33.1× | 0 | 0 |

At 16 MiB the ratios are 7.5–9.3× in every non-vacuous scenario
(precapture pooled totals ≤80.9 MiB against ≥47 GiB payload).
`retained_lt = 0` in all 30 scenario×cap cells.

Answers this settles:

- **Mixed-direction / interrupted states are not a banded
  pathology.** The previously-unmeasured case (a file that is
  part old, part new — interrupted repair or half-applied
  update) was modelled two ways: girpr's own previous attempt
  stopped halfway (its written dests clobber remaining sources
  exactly as the planner's union rule predicts), and a
  sequential-update prefix splice. In both, remaining payload
  roughly halves, demoted files at 256 MiB vanish (nothing left
  exceeds the cap), precapture need is 0–25 MiB pooled, and
  banded seek advantage *grows* (33× at 64 MiB — remaining work
  is just over the cap, i.e. 2–3 bands).
- **Damage does not create retention risk.** Bitrot at 5% —
  far beyond the "exceptional" budget — moves banded precapture
  to 80.9 MiB pooled (0.23% of payload) and changes nothing
  else: sources are lost to all tiers equally, payload shrinks,
  the geometry (single-direction shift) is untouched because
  corruption removes instances, it does not move them.
- **Missing/garbage are vacuous, correctly.** Payload is 0, no
  file demotes at any cap, every tier downloads everything.
  There is no banded pathology to guard against; the planner
  never sees a source.
- **Truncation** (exceptional) shrinks payload to the surviving
  prefix's sources; banded subgroup behaviour is pristine-like.

## 2. All-planned population, audio field, geometry (`allplanned_sim.py`)

- **Worthy-subset bias: none for demoted files.** On all planned
  game files (2,871 files/pair, 133 GiB — not just patch-worthy),
  the demoted subsets at 16/64/256 MiB are *identical* to the
  worthy ones (same counts, seeks, retained, wire). Payload-
  positive files are the same 528/469/603 files. The patch gates
  neither create nor hide demoted files at any swept cap.
- **en-us audio field (fetched live, 7.2→7.3):** 181 files,
  18.1 GiB planned, 34 payload-positive. Demoted@64 MiB: 27
  files; Ordered 3,888 seeks vs Banded 872 vs Staged 836, wire
  equal (3.16 GiB). Banded generalizes across matching fields;
  max payload here is 101 MiB (nothing demotes at 256 MiB).
- **Chunk sizes, all target chunks:** game 122,946 chunks —
  max **4.0 MiB**, **zero** chunks >16 MiB (p50 1.11, p99 2.03);
  en-us 16,516 chunks — max 3.2 MiB, zero >16 MiB. The
  oversized-chunk live-copy fallback and any sub-chunk capture
  machinery are dead code at every realistic cap (≥4 MiB); they
  remain only as graceful degradation for absurd caps <4 MiB.
- **Shift geometry on demoted@64 files** (dest − source offset,
  sourceful bad chunks): p50 1.4 / 5.4 / 5.9 MiB by pair, p90
  8.2 / 13.8 / 19.9 MiB, max 41.4 MiB, min ≈0. The Ordered
  bounce distance is single-digit-to-tens of MiB per chunk —
  the parameter the timing bench (§4) uses.
- **Uncapped default exposure** (plan-order rolling sums of
  staged payload, committed per-file JSONs): jobs=4 windows
  p50 36–38 MiB, p99 397–416 MiB, max 585–758 MiB; jobs=8 max
  722–938 MiB. On this 12 GiB machine the uncapped default is
  not a memory risk; on smaller machines it is a real one.
  (Whether banded should also become the *default* tier with an
  internal band when no cap is set is a product question this
  data informs but does not answer — flagged for the plan.)

## 3. Direction-pick ablation (`direction_ablation.py`)

Pristine demoted files, caps 16/64 MiB. `banded_both` = the
committed sim's pick (both directions planned, retained→seeks→
precapture). `banded_shipped` = forced shipped direction
(max live chunks). `banded_bytes` = forced max live *bytes*.

| pair/cap | seeks: both / shipped / bytes | retained | precapture total: both / shipped |
|---|---|---|---|
| 7.2→7.3 @16 | 4,751 / 4,762 / 4,762 | identical | 16.6 MiB / **0** |
| 7.2→7.3 @64 | 2,003 / 2,005 / 2,005 | identical | 6.6 MiB / **0** |
| 7.1→7.2 @16 | 3,096 / 3,111 / 3,111 | identical | 16.0 MiB / **0** |
| 7.1→7.2 @64 | 1,003 / 1,007 / 1,007 | identical | 31.0 MiB / **0** |
| 7.1→7.3 @16 | 3,855 / 3,879 / 3,879 | identical | 31.9 MiB / **0** |
| 7.1→7.3 @64 | 1,033 / 1,036 / 1,036 | identical | 22.6 MiB / **0** |

- **Both-direction scoring buys ≤0.6% seeks and identical
  retention**, at the cost of precapture work in the flipped
  picks (~5% of files). Under the shipped direction, precapture
  need on demoted pristine files is *exactly zero* — every
  non-live chunk's clobberer is intra-band (band capture already
  saves it) because demoted files carry ~no non-live chunks.
- **Shipped-count and bytes directions pick identically** on
  every demoted file measured. They can only differ on
  mixed-geometry files (unmeasured in pristine data; the splice
  models of §1 show retained-equal outcomes either way there).
- Per-file precapture (both-pick) never exceeds cap/2 (max
  15.5 MiB at cap 64; 4.4 MiB at cap 16).

**Revised B1 recommendation:** force the banded direction to
max-live-**bytes** (tie ascending) — one salvage pass, no
scoring loop, diagnostics comparable to Ordered — and keep the
budgeted precapture mechanism for the (rare, damage/mixed)
files where inter-band need is non-zero. Retention-first is
preserved: bytes-direction maximizes the live set the planner's
precapture then protects. This simplifies the planner vs the
TEMP doc's both-direction proposal; the TEMP doc is not edited
by this research commit (user: still gathering data).

## 4. HDD timing (`hdd_timing.py`, this machine, E:)

384 MiB synthetic uniform-shift transform (1 MiB chunks, 6 MiB
bounce ≈ demoted p50), unbuffered IO (`FILE_FLAG_NO_BUFFERING`),
fresh file copy per rep, 3 reps/policy, medians:

| schedule | median | mean | r+w throughput |
|---|---:|---:|---:|
| staged | 12.58 s | 12.86 s | 61 MiB/s |
| banded (64 MiB bands) | 15.14 s | 15.15 s | 51 MiB/s |
| ordered (desc., 512 KiB pieces) | 19.00 s | 19.66 s | 40 MiB/s |
| seqcopy (identity reference) | 24.79 s | 24.68 s | 31 MiB/s |

- Ordered pays +51% vs Staged, Banded +20% vs Staged, on a
  *contiguous* fresh template. Extrapolated to the 7.2→7.3
  demoted@64 cohort (15.75 GiB payload, read+write ≈31.5 GiB):
  Staged ≈9 min, Banded ≈11 min, Ordered ≈13.5 min of pure
  copy IO (single-stream; jobs overlap on one spindle does not
  beat the disk queue).
- **Caveat (fragmentation):** the bench file is freshly
  allocated (likely one extent; the drive's write cache also
  absorbs part of each run). Real demoted files are not:
  `fsutil file queryextents` on the largest payload file
  (Music19.pck, 418 MiB) shows **15 extents of ~32 MiB with LCNs
  scattered across the platter**. Fragmentation adds common-mode
  seeks to every schedule and can only widen the alternation
  penalty's share; treat the ratios above as conservative.
- `seqcopy` slowest is a bench artifact to not over-read: it
  reads+writes the *same* offsets serially unbuffered (write
  allocate/flush interaction), unlike any shipped schedule.
  The three shipped-shaped schedules are the comparison.

## 5. Additional questions raised by this data

- **Temp mode needs no banded tier.** The temp chunk writer
  (`src/repair/file/temp.rs:278`) already writes ascending with
  sources read from the untouched target — two forward streams,
  full retention by construction. Banded is correctly
  in-place-only. (Patch in temp mode precedes chunk writing
  entirely and is unaffected.)
- **Default-tier question (new):** uncapped runs stage up to
  ~0.76 GiB across jobs=4 windows (max). Should Banded (with an
  internal default band, e.g. 64 MiB) become the default
  in-place tier even without cap flags, demoting Staged to
  "cap ≥ payload" behaviour? Data: §2 windows + the fact that
  banded ≈ staged even at 16 MiB bands. Not decided here.
- **G-only serialization** remains analytic only: with only
  `--max-global-mem-budget-bytes G`, `J_eff = G` charges full
  bands and serializes big files. No new measurement; the
  `G/jobs` guidance stands.
- **Download-window overlap for banded** remains unmodelled
  (sequential downloads assumed). Pristine banded downloads are
  only no-source chunks; in missing/truncated exceptional cases
  downloads dominate and the window question would matter —
  but those cases are explicitly not design drivers (§0).

## 6. Limitations

- Damage/interruption states are *models over pristine
  manifests* (the repo's established method), not captured
  damaged installs. Interrupted-repair models assume the
  previous attempt's landed chunks are correct (hash-gated
  writes) and stopped by count — a kill mid-chunk would leave
  one extra torn chunk, download-redone either way.
- Timing: one machine, one HDD, synthetic contiguous file,
  drive cache partially in play (§4). No SSD timing (the game
  drive here is the HDD; SSD installs would shrink all seek
  terms toward the seqcopy floor).
- en-us audio: one pair, one field. Other audio langs share
  the engine; not individually measured.
- Splice/interruption fractions fixed at 50%; sweep direction
  of results is monotone in remaining payload (verified by the
  cap rows), but a 10%/90% sweep was not run.

## 7. Reproduce

```powershell
python docs/archive/hdiffpatch-live/bounded-tier/damage_sim.py
python docs/archive/hdiffpatch-live/bounded-tier/allplanned_sim.py   # --skip-audio = offline
python docs/archive/hdiffpatch-live/bounded-tier/direction_ablation.py
python docs/archive/hdiffpatch-live/bounded-tier/hdd_timing.py       # ~4 min, writes ~2.3 GiB temp data on E:
python docs/archive/hdiffpatch-live/bounded-tier/planner_limits_sim.py
```

## 8. Planner limits (`planner_limits_sim.py`)

Three design questions, measured on the worthy pristine population.

**A. Banded under cap ≡ Staged?** Files with `0 < payload ≤ 64 MiB`
(425 / 414 / 539 files): Banded (single band) seeks 1,105 / 1,309 /
1,769 vs Staged 1,102 / 1,306 / 1,766 — within 3 events per cohort,
retained and wire *identical*. One-band Banded is schedule-shape
equivalent to Staged; Staged's remaining edges are outside this
proxy: the disjoint download window (fetch/decode overlap) and
forward-only writes.

**B. Balanced bands request less than the cap.** Greedy fill-to-cap
bands charge the full cap (peak p50 = cap at both 64 and 256 MiB).
Balancing the same band count's charge evenly cuts the planned
peak — p50 64→50–52 MiB at cap 64 (−20%), 255→157–167 MiB at cap
256 (−36–39%), p99 256→196 MiB — at identical retained/wire and
seeks within ±11 per cohort. The planner should therefore charge
the *planned peak*, computed from a balanced partition, not the
cap: e.g. a 390 MiB payload under a 256 MiB cap needs two ~195 MiB
bands, not a 256 MiB permit. (Pool admission then admits more
concurrent banded jobs under a global cap, free.)

**C. Caps below one chunk.** Banded vs Ordered on `payload > cap`
files (retained diff = banded − ordered):

| cap | seeks banded vs ordered (7.2→7.3) | retained diff (3 pairs) |
|---|---|---|
| 256 KiB | 43,477 vs 43,487 | 0 / 0 / 0 MiB |
| 512 KiB | 43,436 vs 43,483 | 0 / +0.3 / 0 MiB |
| 1 MiB | 43,013 vs 43,475 | 0 / +1.6 / +1.3 MiB |
| 2 MiB | 36,242 vs 43,417 | +1.2 / +1.6 / +1.3 MiB |
| 4 MiB | 15,385 vs 43,279 | +6.6 / +0.9 / +1.3 MiB |
| 16 MiB | 4,751 vs 40,581 | +8.8 / 0 / 0 MiB |

Below the median chunk size (~1.11 MiB) Banded is Ordered-shaped
(one chunk per band, live-copy fallback) and **never worse** —
retained diff ≥ 0 everywhere (small chunks still capture;
precapture still applies), seeks within noise of Ordered. The
crossover to real seek wins is ~2 MiB (16% fewer) and decisive by
4 MiB (max chunk size, 2.8×). At exactly 0 the plan degenerates to
live-copy/download only — Ordered's dispositions — but the design
still routes `cap == 0` to the shipped Ordered path (exact
semantics/diagnostics; TEMP B3).

**Tier-shape conclusion.** Banded has no internal sub-tiers: one
planner parameterized by budget `B`, whose per-file plan shape
(band count, precapture set, per-chunk dispositions) varies
continuously with `B`/`payload`. The endpoints are Staged-shaped
(`B ≥ payload`: §A above) and Ordered-shaped (`B → 0`: §C). What
remains "tier-like" at system level is only which *executor fast
path* runs: Staged (window + forward writes) when `B ≥ payload`,
Ordered when `B = 0`, Banded between — an optimization/compat
choice, not a semantic cliff: unlike today's binary demotion,
crossing `payload == cap` changes no retained byte and ~no seek
(§A), and lowering the cap degrades seeks smoothly (§C) with
retention constant. Folding the fast paths away (true
replacement) waits on Banded gaining the download window;
until then Staged stays for the under-cap case.
