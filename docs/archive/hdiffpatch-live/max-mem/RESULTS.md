# RESULTS — chunk-tier vs patch-tier RAM charges, pristine and damaged

> Run 2026-12-17, branch `update-mode` at `b4ef4233` (+ uncommitted
> D2 settling). Script + machine-readable output in this directory:
> `max_mem_compare.py`, `max-mem-stats.json`. Reuses the
> `../max-ram/max_ram_semantics.py` salvage port and the same cached
> chunk manifests / per-slice JSONs. Pristine reproduction cross-check:
> est sums match the committed `../max-ram/max-ram-per-file*.json`
> worthy-HDIFF13 sums **exactly** on all three pairs.
>
> Questions: (1) chunk Staged payload use, and the cost of demoting
> to Ordered (wire/retention + seek pattern), under pristine update,
> missing file, and synthetic bitrot; (2) patch slice+journal RAM
> charge vs staged payload on the same files; (3) consequences for
> the P9 disk-journal/spill rung (bounded-spare-disk intent).
> Byte-weighted (planned-bytes) twins of every file-count fraction
> were added the same day; where the two disagree, both are stated
> and the bytes reading is the conservative one.

## 1. Method

Subset: worthy HDIFF13 per pair (1,139 / 1,086 / 1,225 files;
pristine gates gate (a) executor-exact + gate (c) proxy, as in
`../max-ram/RESULTS.md`). Patch charge = `slice + threatened`
(lazy/transient model). Scenarios over the cached manifests:

- **pristine**: local install = old manifest tiles (the max-ram model).
- **missing_file**: local file absent — no sources, no dest_ok.
- **bitrot_p**: each local chunk *instance* independently corrupted
  with probability p ∈ {0.1%, 1%, 5%} (seeded, keyed by
  (offset, identity)). A target chunk is dest_ok only if its
  at-offset instance survived; its source is the first surviving
  same-identity local instance. Patch *eligibility* survival is
  tracked separately: patch needs the whole old file intact
  (gate (c) whole-file MD5), so a file survives patch iff zero of
  its local chunks are corrupted.

Ordered tier = the shipped `reuse.rs` salvage order (one direction
per file, the one keeping more live bytes; tie → ascending).
Seek proxy: source *runs* = maximal contiguous source segments in
tier read order, at chunk granularity (runs−1 ≈ source seeks).
Staged capture reads all sources in dest order into RAM, then
writes forward; Ordered interleaves source reads with dest writes
per chunk in the chosen direction, so its true seek count is
*above* the runs proxy (source↔dest alternation per copy is not
counted) — the proxy understates the Ordered disadvantage.

## 2. Q2 — patch RAM (slice+journal) vs staged payload, same files

Unconditional medians mislead (both charges are 0 on roughly half
the files: payload zero 51–57%, journal zero on safe files). The
conditional picture (from committed per-file JSONs):

| quantity | 7.2→7.3 | 7.1→7.2 | 7.1→7.3 |
|---|---|---|---|
| patch charge (slice+thr) p50 / p90 / p99 (MiB) | 1.29 / 10.4 / 85 | 1.40 / 16.2 / 185 | 1.27 / 16.7 / 186 |
| payload>0 files | 528 (46%) | 469 (43%) | 602 (49%) |
| payload>0: payload p50 / p90 (MiB) | 22.4 / 136 | 17.2 / 81 | 17.8 / 70 |
| staged > slice+thr, given payload>0 | **97.2%** | **82.7%** | **86.5%** |
| staged > slice, given payload>0 | 100% | 94.9% | 94.0% |

Mechanism (max-ram RESULTS §3): payload-positive files are large,
mostly-unchanged blocks whose few bad chunks *moved* — chunk
repair must stage the moved bytes (tens of MiB) while a patch
encodes the move in ~100 B of covers. Payload-zero files are
small genuinely-rewritten files where slice ≈ changed bytes.

Per-job cap coverage (files fitting, worthy HDIFF13):

| cap | patch fits | payload fits | slice alone fits |
|---|---|---|---|
| 16 MiB | 89.7–91.5% | 70.5–77.0% | 94.2–98.0% |
| 64 MiB | 92.4–97.2% | 91.0–94.9% | 99.8–100% |
| 128 MiB | 94.2–100% | 94.6–97.9% | ~100% |
| 256 MiB | 99.5–100% | 98.0–98.8% | ~100% |

At 64 MiB on the 7.1 pairs most patch fails are *journal*-tipped
(80–87 of 82–89; max-ram RESULTS §5) — exactly the tip a disk
journal removes. Slice alone fits a 64 MiB cap on 99.8–100% of
files every pair (exceptions: the two 306.76 MiB UR slices).

**Byte-weighted, the picture is less flattering.** Cohort totals
(MiB): planned 37,475 / 36,082 / 43,799; slice 1,805 / 3,142 /
3,838; patch charge (slice+journal) 6,221 / 13,954 / 15,932;
payload 23,941 / 16,708 / 21,333 — i.e. cohort payload is
**3.85× / 1.20× / 1.34×** the patch charge. Payload-positive
files are 43–49% of *files* but **92.7–95.0% of planned bytes**;
payload-zero files are 51–57% of files but only 5.0–7.3% of
planned bytes. Staged > patch charge on 35.7–45.0% of files but
**55.4–89.2% of planned bytes** (given payload>0: 82.7–97.2% of
files, 59.8–93.9% of planned bytes). Cap coverage in planned
bytes @64 MiB: patch charge fits **61.0–85.5%** of planned bytes
(files: 92.4–97.2%), payload fits **45.1–64.3%** (files:
91.0–94.9%), journal alone fits 62.9–88.6% (files: 92.6–97.7%).
The large files that dominate bytes are exactly the journal-heavy
ones, so any cap/exhaustion policy sized on file counts
overstates coverage where the bytes are.

## 3. Q1 — Staged payload, and what Ordered demotion costs

### 3.1 Memory use

Staged payload is bimodal (§2): 0 on 51–57% of worthy HDIFF13
files — but those files hold only 5.0–7.3% of planned bytes, so
by bytes the payload is *usually positive* (92.7–95.0% of planned
bytes sit in payload-positive files). When positive, p50
17–22 MiB, p90 70–136 MiB, p99 ≈310–345 MiB, max ≈390–399 MiB;
cohort sums 16.7–23.9 GiB uncompressed.
Concurrency (max-ram RESULTS §6, jobs-4 plan-order windows): a
256 MiB global pool fits the summed staged payload in only
91–93% of windows vs 96–100% for slice+threatened.

### 3.2 Wire (retention): Ordered ≈ Staged, invariant under damage

| pair | pristine est staged → ordered | bitrot 5% est staged → ordered | missing file est (both tiers) |
|---|---|---|---|
| 7.2→7.3 | 8.482 GB, **+0.092%** (1 file loses) | 9.910 GB, +0.078% (1) | 36.38 GB, +0% |
| 7.1→7.2 | 14.286 GB, **+0.008%** (2) | 15.342 GB, +0.007% (2) | 35.16 GB, +0% |
| 7.1→7.3 | 16.314 GB, **+0.006%** (2) | 17.682 GB, +0.005% (2) | 43.01 GB, +0% |

Three findings:

- **Shift geometry dominates.** Ascending is the chosen direction
  on 90.0–90.4% of files; genuinely mixed-direction files
  (minority direction keeps >10% of the majority's live bytes)
  are 0.09–0.18%. Real version updates shift content near-uniformly
  per file, so one direction keeps ≥99.9% of salvageable bytes.
  The Ordered-vs-Staged wire gap is a property of the *update's*
  geometry, decided per file at plan time (the planner computes
  both directions exactly) — not of the damage level.
- **Bitrot does not widen the gap** (extra stays ≤0.09% at 5%
  independent chunk corruption; the same 1–2 files lose). Bitrot
  raises *both* tiers' est (dest_ok chunks flip bad, sources are
  lost to both): +1.5–3.7% at 1%, +7–17% at 5%. Cohort payload
  shrinks only ~5% at 5% corruption (23,941→22,721 MiB on
  7.2→7.3): payload chunks are few, and most corruption lands on
  dest_ok chunks, creating downloads rather than removing payload.
  The payload-zero *fraction* is unchanged at 0.1%/1% for a
  structural reason: payload-zero files' bad chunks have no source
  to lose, and becoming payload-positive needs a corrupted dest_ok
  chunk with a surviving duplicate copy elsewhere (rare).
- **Missing file**: payload = 0, both tiers download every chunk
  (36–43 GB compressed cohort vs 8.5–16.3 GB pristine est); the
  tier choice is vacuous and patch is ineligible (no source).

By bytes the same holds: the losing files hold only 134 / 287 /
292 MiB of planned bytes per pair (0.3–0.8% of cohort planned).

So in the measured populations the Staged tier's real value is
**not network** — it is seek pattern and determinism (next §).
Caveat: this model's damage is independent per chunk. A real
interrupted/partial update (mixed old/new content in one file)
is the mixed-direction case; pristine pairs contain almost none,
so its frequency in the wild remains unmeasured.

### 3.3 Seek pattern: the real Ordered cost

Source-run proxies, pristine cohort sums (capture = Staged's
source-read pass; ordered = live sources in write order):

| pair | capture runs Σ | ordered runs Σ | ratio | capture p99/file | ordered p99/file |
|---|---|---|---|---|---|
| 7.2→7.3 | 2,695 | 15,805 | 5.9× | 29 | 266 |
| 7.1→7.2 | 2,063 | 10,323 | 5.0× | 23 | 278 |
| 7.1→7.3 | 2,490 | 12,800 | 5.1× | 24 | 281 |

Per GiB of payload/live bytes the gap is the same story:
capture ≈115–127 runs/GiB vs ordered ≈614–676 runs/GiB pristine
(bitrot 5%: ≈157–167 vs ≈631–690). Per-file medians are 0 for
both (half the files stage nothing);
the p90 is close (5 vs 7–8), but the **tail** is the seek storm:
~1% of files need ~270–280 ordered source runs vs ≤29 capture
runs. Under bitrot 5% capture runs rise 25–29% (new bad chunks'
sources interleave the capture pass) while ordered runs fall ~3%
(smaller live set). And per §1 the proxy understates Ordered:
each ordered copy alternates source-read/dest-write on the same
file handle, while Staged's write phase is a pure forward stream
(sources in RAM, downloads in order). On an HDD the tail files
are where Ordered demotion hurts; on SSD it is mostly latency
noise. No timing was measured — runs are a structural proxy.

## 4. Patch eligibility vs chunk salvage under damage (asymmetry)

Patch gate (c) verifies the *whole* old file: one corrupted local
chunk anywhere in the file kills patch eligibility for that file,
while chunk repair loses only the affected chunks. Survival of
patch eligibility under independent per-chunk bitrot (files with
zero corrupted local chunks):

| p | 7.2→7.3 | 7.1→7.2 | 7.1→7.3 |
|---|---|---|---|
| 0.1% | 97.4% | 96.4% | 96.6% |
| 1% | 79.3% | 80.6% | 78.9% |
| 5% | 55.0% | 56.4% | 52.3% |

By planned bytes the survival is far worse (large files have
more chunks to kill): @1% only **37.2–38.4%** of planned bytes
sit in patch-surviving files (slice bytes: 34.2–59.4%); @0.1%
82.2–87.0%; @5% ≈10%. Patch-eligible *and* fitting a 64 MiB
per-job cap, the planned-byte coverage is 85.5% / 61.0% / 62.5%
pristine (7.2→7.3 / 7.1→7.2 / 7.1→7.3) collapsing to
35.2% / 28.9% / 31.1% at 1% bitrot.

The independent model is pessimistic for sector-localized bitrot
(one unreadable HDD sector ≈ a few adjacent chunks in *one* file —
that file loses patch, chunk repair loses ~1–2 chunks; other
files unaffected). Directionally: **patch is all-or-nothing per
file, chunk salvage is per-chunk graceful.** In damaged repairs
the patch candidate set shrinks to intact-source files, and the
chunk tiers absorb everything else — another reason the ladder
must demote within patch (disk journal) before chunk, and why
chunk rungs must remain regardless of patch availability.

## 5. Implication for the spill/journal rung (P9 intent)

User intent to express: *cannot afford the tmp peak (old+new),
cannot spare the RAM (over cap), do not want to demote to chunk
if possible, but can spare some bounded disk.* Measured sizes:

- **Journal**: ≤64 MiB covers 92.6–97.7% of worthy files (median
  threatened = 0; the disk-journal rung is rarely needed and
  never huge). A 64 MiB/file scratch cap ⇒ disk peak ≤64 MiB ×
  jobs, vs tmp peak = planned size (p50 3.0–15.6 MiB but p99
  323–339 MiB, max 418 MiB — the tail is the problem).
- **Staged payload spill**: a 64 MiB cap covers only 80.5–89.5%
  of payload-*positive* files (payload tail to ~400 MiB) — and
  by payload *bytes* only **32.6–44.1%**: the >64 MiB payloads
  dominate the bytes a spill would have to hold. (Journal bytes
  tell the same story in miniature: ≤64 MiB fits 92.6–97.7% of
  files but only 62.9–88.6% of planned bytes — scratch sizing
  must be done in bytes, not files.)

Proposed shape (for the P9 integration decision, not settled
here): an explicit per-job scratch allowance — e.g.
`--max-spill-bytes <N>` — orthogonal to `--repair-mode`:
mode decides where the *target* is written (inplace vs tmp);
the spill cap authorizes *scratch beside the target* (disk
journal for patch; optionally a spilled-staged file for chunk),
charged to the write ceiling and to PLAN disk peak
(`min(cap, size) × jobs`), deleted on success. Presence of the
flag makes the intent explicit in both `auto` and `inplace`,
dissolving the requested-vs-resolved ambiguity: no flag ⇒ no
scratch rung in either mode; flag ⇒ scratch rung capped at N.
`temp` is out (D2 settled: disjoint tmp patch, no journal).

**Staged spill is asymmetric — do not force it.** A spilled
capture (sources appended to scratch in dest order, then read
back with a sequential cursor during ascending writes) would
reproduce Staged's seek pattern and full retention at the cost
of +2× payload IO (write scratch + read scratch) and payload-
sized disk. On the measured populations that buys back
0.01–0.09% wire (1–2 files/pair) — clearly detrimental as a
*forced* demotion target on HDD IO volume and wear. It only
pays where Ordered actually loses: mixed-direction files
(0.09–0.18% pristine) or seek-tail files (§3.3 p99). Crucially
the planner *knows* per file whether Ordered loses (both
directions are computed exactly), so if staged spill is built
it should be **selective** (predicted ordered-loss or run-tail
above threshold), never the blanket next rung. The patch disk
journal has no such asymmetry: it rescues GBs of wire
(chunk-anything pays 8.5–16.3 GB est vs 2.4–4.5 GB slice wire)
for ≤64 MiB scratch on the files that need it.

> **Follow-up 2026-12-18:** the chunk revisit
> (`TEMP-chunk-banded-tier.md` §E) rejects disk-spill Staged as a
> rung — chunk's within-cap middle tier is the banded design, a
> separate track. The allowance proposed above is therefore
> **patch-only** — disk journal for patch, as
> `--max-patch-journal-bytes <N>` — not a generic scratch/spill
> cap; chunk does not consume it. The journal numbers above are
> unchanged.

## 6. Limitations

- Pristine gates only: gate (c) is the manifest-identity proxy on the
  7.1 pairs (validated 100% against the 7.2→7.3 byte-MD5 verdicts and
  20/20 chunk reconstructions, bundle-streaming RESULTS §11.1); it
  cannot detect a non-pristine hypothetical 7.1 install.
- The damaged scenarios are synthetic models over the pristine
  manifests (independent per-instance corruption, seeded) — no
  damaged install was measured. Real damage is spatially clustered
  (bad sectors, partial updates), and a mixed old/new file from an
  interrupted update is the mixed-direction case, unmeasured here.
- Seek counts are chunk-granularity source-run proxies, not
  timings: they ignore within-run fragmentation, destination write
  seeks, and the per-copy source↔dest alternation that makes
  Ordered worse than the proxy says. No HDD/SSD timing was taken.
- Sliding windows (from the max-ram run) are plan-order proxies
  for `--jobs` concurrency, not timed overlaps.
- Pairs overlap (two share the 7.3.0 patch build); pooled rows are
  scale references only.
- Patch eligibility is modelled as "zero corrupted local chunks"
  (gate (c) whole-file MD5): exact for the model, pessimistic for
  sector-localized damage.
- The at-risk size (§7) uses the salvage order's live predicate,
  which is conservative (a source marked dead may really survive),
  so at-risk is an upper bound; partial-overlap salvage is not
  modelled (chunks are all-or-nothing, as shipped).

## 7. At-risk capture (bounded Staged / source-retention cache)

A source is *at risk* if the write direction destroys it before its
turn: `payload − live` in the direction the salvage order picks.
Capturing exactly those sources before any write keeps every source
alive, so a bounded Staged (or equivalently an Ordered tier with a
retention cache) needs only the at-risk bytes for full retention.
Per-file sums under the shipped direction rule (live chunk count):

| pair | at-risk total | files > 0 | max/file | ≤1 KiB: files / payload | ≤1 MiB: files / payload |
|---|---|---|---|---|---|
| 7.2→7.3 | **8.82 MiB** | 1 | 8.82 MiB | 99.91% / 99.68% | 99.91% / 99.68% |
| 7.1→7.2 | **1.64 MiB** | 2 | 0.88 MiB | 99.82% / 99.95% | 100% / 100% |
| 7.1→7.3 | **1.32 MiB** | 2 | 0.76 MiB | 99.84% / 99.95% | 100% / 100% |

- At-risk is **0.006–0.037% of payload**; choosing the direction per
  file by live bytes instead of live count gives identical totals (the
  same 1–2 files tip).
- The direction choice is what makes it tiny: if writes were always
  forward (never descending), at-risk would be **16.3 / 10.4 /
  12.8 GiB** (68% / 62% / 60% of payload) across 108–120 files.
- Consequence for the tier ladder: a ~1 MiB/file capture would restore
  full wire retention for essentially every file, while the Staged
  payload (p50 17–22 MiB, up to ~400 MiB) remains needed only for its
  different seek profile (all sources pre-read, write phase free of
  source reads) and hash-gated capture. The two are distinct tiers,
  not the same one at a smaller cap.