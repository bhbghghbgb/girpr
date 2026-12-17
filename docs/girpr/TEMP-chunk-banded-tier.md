# TEMP: bounded (banded) chunk tier — a middle ground for the Staged→Ordered demotion

> **TEMP document.** Read-only evaluation + simulation (no code
> changed) of a third in-place chunk tier that works *within* the
> per-job RAM cap instead of demoting over it. Deleted or folded
> into the living contracts (`repair-chunk-spec.md` Step 6,
> `machine-contracts.md`, flag help) when it ships. **Status:
> awaiting user decisions** — §7 is the decisions table; the
> recommendation (§6) is settled enough to implement against
> unless a decision row says otherwise.
>
> Verified against branch `update-mode` at `ad66b570` on
> 2026-12-18 by direct file reads. Measurement:
> `docs/archive/hdiffpatch-live/bounded-tier/RESULTS.md`
> (script + JSON beside it), companion to `max-mem/RESULTS.md`
> and `max-mem/DEMOTION.md`.

## 1. Premise (from the committed measurements, not re-derived here)

- Demotion is byte-heavy: at a 64 MiB cap, 5–9% of files but
  36–55% of planned bytes (56–67% of payload bytes) demote
  (`DEMOTION.md` §4). Largest payload 399 MiB; 512 MiB demotes
  nothing.
- Demotion's pristine cost is **seeks, not wire**: Ordered retains
  ≥99.9% of salvageable bytes (+0.006–0.092% wire, 1–2 files/pair),
  while its source-run proxy is ~10× capture's on the demoted set
  and the true cost (per-chunk source↔dest alternation on one
  handle) is above the proxy (`DEMOTION.md` §5, `RESULTS.md` §3.3).
- At-risk bytes under the chosen direction are 0.006–0.037% of
  payload (`RESULTS.md` §7); always-forward at-risk is 60–68%.
  Retention and seek batching are therefore *separable* budgets.
- Chunk sizes (sourceful bad chunks, worthy subsets): p50
  1.11 MiB, p99 ≈2 MiB, max 4 MiB (`bounded-tier/RESULTS.md` §4).

**Question posed:** is the middle ground a separate chunk-repair
implementation, a derivative of Staged/Ordered, or a feature on
top of them? What is the cutoff for preferring it over Ordered?
Should it replace both tiers?

## 2. Premise verification (against HEAD)

| Premise | Verdict | Evidence |
|---|---|---|
| Tier decision is binary on the per-job cap | **PASS** | `decide_tier(payload, cap)` (`src/repair/file/inplace.rs:439-445`): `Some(0)` → Ordered, `payload > cap` → Ordered, else Staged. `Tier` enum (`:818-828`). |
| Staged captures all payload, hash-gated, forward writes | **PASS** | `staged_payload` (`:790-801`, saturating); `stage_sources` (`:465-511`, read+MD5 gate, per-chunk fallback to download); permit acquired before staging (`:161-173`), settled to kept bytes (`:186-193`). |
| Ordered picks one direction by live **count**, copies live sources at write time | **PASS** | `reuse::salvage_order_refs` (`src/repair/reuse.rs:118-147`, tie → ascending); `copy_ordered_source` (`inplace.rs:538-578`, read failure → download fallback). Live rule is union-exact (`reuse.rs:160-200`). |
| Disjoint Staged layouts overlap downloads in a window | **PASS** | `disjoint_downloads = tier == Staged && overlaps.is_empty()` (`inplace.rs:618`); `window_download_chunks` (`inplace/window.rs`). Ordered/overlap stay sequential. |
| Verify/redo tail is tier-agnostic | **PASS** | `verify_and_retry` (`inplace/verify.rs:17-89`) re-downloads still-wrong chunks; no tier input. Safe to leave untouched. |
| Cap plumbing: `J_eff = min(J, G)`, pool wait never demotes | **PASS** | `Limits::effective_mem_budget_bytes` (`src/repair/scope/limits.rs:117-123`); `Summary::acquire_ram` FIFO gate (`app/report/src/ledger.rs:706-711`), `RamPermit::settle` down-only (`:385-395`). |
| `reuse.rs` was designed for a planner swap | **PASS** | Module doc "The deferred optimum" (`reuse.rs:58-64`): full interval-graph optimum not implemented; order is one pure function "so that it can be swapped without touching the writer". |
| `--scan` download estimate assumes Ordered figure | **PASS** | `est_download_bytes_by_file` (`src/repair/scan.rs:143-154`) documents taking the ordered (larger) figure as the budget-blind upper bound. Banded realizes ≤ that, so the estimate stays sound. |
| Flag semantics today: over-cap → cheaper rung; 0 → cheapest | **PASS** | `src/cli.rs:288-293`, `README.md:100`, `scope-limitations.md:460-463`. These texts change under this design (§6.4). |

## 3. Options considered

Measured in `bounded-tier/RESULTS.md` (demoted subsets, caps
16–256 MiB). Seek counts there are event-stream seeks over one
handle; all policies share the scale.

### A. Partial Staged

Capture a first-fit subset of payload up to the cap (dest order),
write forward; the rest copy ascending-live or download. *Seeks:
best or near-best (forward capture + forward writes).* Retention
is the failure: in descending-geometry big files almost nothing
is forward-live, so retained ≈ cap/payload (34–41% at 64 MiB) and
wire grows +6.0…+8.6 GiB per pair vs Staged. It spends the entire
budget once, upfront, on bytes that mostly could have been copied
live in the right direction. **Reject** — it optimizes the metric
that was already fine (seeks, relatively) by destroying the one
Ordered gets for free in the other direction. (Its only virtue:
smallest diff — `stage_sources` gains a budget, patch loop gains
a live-copy arm. Not worth it.)

### B. Ordered + at-risk precapture only

Capture `payload − live_D` before writes (≤ cap subset), run
Ordered otherwise. Restores the ≤0.09% wire gap for ~1 MiB/file
pristine; seek counts identical to Ordered (±4 events at 64 MiB).
**Insufficient alone** — it answers the retention question nobody
asked. Retained as a *component* of the recommendation: inter-band
precapture is the same mechanism generalized to bands.

### C. Upfront cache fill

At-risk plus extra live chunks captured up front to fill the cap
(`ar+small` / `ar+runs` in the superseded Temp sim): copies fall
~50% at 64 MiB but seeks stay ~11k vs Banded's ~2k. Each captured
byte is used once; banding reuses the same RAM per band.
**Dominated by D.** (No committed measurement; superseded sim
only — listed because it was the obvious first design.)

### D. Banded rolling capture — **recommended**

Partition the write order into bands; per band, capture its
still-intact sources, then write the band. Precapture (option B's
mechanism) covers sources an earlier band would clobber. Full
spec §6.1; measured: Staged-equal retention/wire, 1.26–2.20×
Staged seeks, 8.5–148× fewer seeks than Ordered across caps
16–256 MiB, peak ≤ cap by construction (asserted in-script).

### E. Disk-spill Staged (P9 scratch rung)

Capture all payload to a scratch file (sequential), write forward
reading scratch sequentially. Retention full, seeks structured —
at +2× payload IO volume and payload-sized disk × jobs.
`max-mem/RESULTS.md` §5 already adjudicates: *selective only*
(predicted Ordered-loss / run-tail files), never the blanket rung;
it also spends a **disk** budget, which is a different operator
intent than the RAM cap this question is about. **Defer** as the
orthogonal rung for `cap=0` + scratch-allowed runs; do not build
it as the answer here.

### F. Full topological scheduling (the deferred optimum)

Compute the clobber graph (`W_j` ∩ `R_i` ⇒ read `i` before write
`j`), then choose write order + capture/download set minimizing
downloads + seeks subject to a live-buffer bound — a pebble-game /
feedback-vertex problem. Banded is its monotonic-direction
special case. The measured geometry (90%+ single-direction,
uniform shift) is exactly where the special case is near-optimal,
and the seek objective has no agreed scalarization. **Defer**;
`reuse.rs`'s pure-function seam is where it would land, and the
Banded planner is written to be replaced by it.

### G. Replace both tiers with Banded (budget-parameterized unification)

Banded with `B ≥ payload` ≡ capture-everything (= Staged modulo
write order and the download window); `B = 0` ≡ Ordered modulo
the executor loop. Tempting cleanliness, wrong first move:

- Staged's disjoint download window is a real network-overlap win
  on the *common* path (uncapped runs, payload ≤ cap files —
  the default run is untouched by this whole feature).
- One-band Banded writes in the salvage direction (often
  descending); Staged writes forward. Equivalent on HDD
  (reverse-sequential), but "equivalent" needs a timing study
  nobody has run.
- Ordered-at-0 has pinned diagnostics/tests (`ram_shortage`,
  direction lines) that a folded implementation must reproduce
  byte-for-byte to be a pure refactor.

**Verdict:** Banded *subsumes* both conceptually; ship it as a
third tier beside them (§6), keep Staged permanently unless the
window is generalized to banded downloads, and only fold Ordered
away after a B=0 equivalence test suite exists.

## 4. Answer to "separate implementation?"

**No.** It is a derivative feature inside the existing in-place
writer, reusing both machineries:

- capture+hash-gate from Staged (`stage_sources` → per-chunk
  helper),
- direction/live machinery from Ordered (`salvage_order_refs`
  union rule, `copy_ordered_source`),
- permit/scan/trim/verify/redo/download plumbing untouched.

Nothing changes in `repair_one_file` dispatch, `repair-policy`
mode resolution, the temp writer, or the patch executor. The
only new code: a pure planner in `reuse.rs` and a band loop in
`inplace.rs` (submodule if it grows, mirroring
`window.rs`/`verify.rs`). It is *not* a bolt-on to the Ordered
loop either — partition/precapture must be planned before the
first write, which is why the planner is a separate pure
function and the executor stays dumb.

## 5. The cutoff question

**Rule: `payload ≤ cap → Staged; cap == 0 → Ordered; else Banded.
No other cutoff.** Rationale:

- **Banded ≥ Ordered by construction** (planner proof obligation,
  §6.1): every `live_D` chunk is band-captured, precaptured, or
  live-copied; runtime downgrades move dispositions only toward
  download, with dest writes in the same order the planner
  accounted for. Retention ≥ Ordered always; seeks ≤ Ordered
  whenever bands average ≥2 chunks (measured ≥2.0 bands/file
  even at 256 MiB, ~14 chunks/band at 16 MiB given p50 1.11 MiB).
- **Tiny caps degrade per-chunk, not per-file.** A chunk larger
  than its band budget (measured max 4 MiB, so only under a
  <4 MiB cap pristine) falls back to live-copy/download
  individually. At `cap → 0⁺` Banded converges to Ordered-shaped
  execution plus a ≤cap precapture subset — still ≥ Ordered.
  A file-level cutoff (e.g. "payload > 10×cap → Ordered") would
  only reintroduce the cliff for the biggest files, which are
  exactly where banding wins most (256 MiB row: 117–148×).
- **The one real cutoff is operator intent:** `cap == 0` means
  "stage nothing" today (`Some(0)` is a mode, not a shortage —
  `inplace.rs:143-145`, `diagnostics.rs:52-55`); preserving it
  costs nothing and keeps the zero-RAM path byte-identical.
- Costs at small caps are bounded and honest: planner O(bad)
  with interval unions; MD5 gating of captured bytes (Staged
  already pays it uncapped; Ordered's live copies notably do
  *not* hash-gate — Banded captured chunks regain the stronger
  invariant, live-copy fallbacks keep Ordered's scan-reliance).

*Operator interaction (document, don't engineer around):* with
only `--max-global-mem-budget-bytes G` set, `J_eff = G`, so a
Banded file charges up to ~`G` and big files effectively
serialize through the pool while `jobs` slots wait. That is the
pool working as specified (wait, never demote), but the help
text should steer operators wanting banded parallelism to set
`--max-job-mem-budget-bytes ≈ G/jobs`. (Decision B6, §7.)

## 6. Recommendation

### 6.1 Planner (`reuse.rs`, pure)

`banded_plan(chunks, sources, source_ok, usable_len, budget)` over
the bad-chunk sublist, beside `salvage_order_refs`:

1. **Directions**: build the plan for both; pick lexicographic
   (retained bytes desc, estimated seeks asc, precaptured bytes
   asc, ascending tie). Estimated seeks from the plan's own event
   ranges (bands × boundary transitions + capture adjacency
   breaks + live-copy count) — planner-local, no IO.
2. **Partition** (fixed-point with precapture, ≤6 iterations,
   deterministic): greedy bands in write order; band budget =
   `budget − precaptured bytes not yet written at band start`.
   Download-only chunks ride at zero charge. Oversized chunk →
   singleton band, disposition resolved at step 4.
3. **Precapture need**: simulate the merged written-union band by
   band (reuse `survives`' interval code); a sourceful chunk
   whose source meets any *strictly earlier* band's writes needs
   precapture. If total need > budget, select by wire density
   (`compressed_size / uncompressed_size` desc, index tiebreak);
   the rest are downloads (their dest writes are in the plan
   either way, so the written accounting is unchanged).
4. **Dispositions** per bad chunk: `Precaptured`, `BandCaptured`
   (intact at band start; intra-band clobbers are safe because
   capture precedes all band writes), `LiveCopy` (survives every
   earlier *scheduled* write incl. intra-band — the union check,
   not just the directional shorthand), `Download`. Also emit
   planned peak (max over time of precaptured-held + band
   captured) and expected retained bytes.

Correctness must not depend on planner optimality: the executor
rechecks nothing except hash gates, and every runtime downgrade
(capture read/hash failure, live-copy read failure) lands on a
download at the same dest in the same order — the semantics
`copy_ordered_source` already establishes.

### 6.2 Executor (`inplace.rs`)

- `Tier::Banded`; `decide_tier` gains the one cell (§5). The
  over-cap info log becomes a banded-tier line; `ram_shortage`
  is no longer recorded for over-cap files (no demotion occurs —
  update `diagnostics.rs` doc; the field remains for API/test
  stability, or is renamed in the same commit series).
- Permit: acquire planned peak (≤ cap ≤ `J_eff`, so admission
  can terminate) before the precapture pass; `Cancelled` bails
  before any write, same stopped-path semantics as Staged.
  v1 holds the peak for the attempt (banded occupancy stays
  ~budget throughout by construction, so this is honest);
  settle-down on failed precaptures and per-band permits are
  later refinements if pool contention shows up in practice.
- Precapture pass reads in source-ascending order (free before
  any write; merges into sequential runs). Per band: capture
  (source-ascending) → write band in plan order → drop captures.
  Precaptured entries drop as written (actual RAM release, not
  just accounting). Zero-fill + `set_len` after the last band,
  as today. Downloads sequential via the existing streamed seam
  (staging-store hits included); **no download window in v1**
  (window writes land at dest immediately and would clobber
  future bands' sources).
- `stage_sources` refactored to `capture_source(...)` shared by
  Staged and Banded, preserving warn/count/silent semantics and
  its existing tests.

Overlap layouts: planner union simulation handles them (later
chunk wins, as today); holes zero-filled after the loop, so
planner written-sets exclude hole ranges exactly like
`survives`. Discard mode has no sources (`payload == 0` →
Staged-trivial) and never reaches Banded.

### 6.3 Diagnostics / reporting

Record direction + retained salvaged via existing
`record_order`; add banded counters to `RepairDiagnostics`
(files, bands, precaptured bytes — test seam only, **no SUMMARY
key in v1**, staging-precedent). `peak_mem_budget_bytes` needs
no change: permits are the same ledger.

### 6.4 Contracts to update (same series, not follow-ups)

- `src/cli.rs:288-293` + `tests/fixtures/help_long.txt` +
  `README.md:100` + `scope-limitations.md:460-463`: cap text
  changes from "repaired by the next cheaper path / demoted" to
  "repaired in bands within the cap; 0 forces the zero-RAM
  ordered path", plus the `G/jobs` guidance (§5).
- `repair-chunk-spec.md` Step 6 tier table (add Banded row) and
  ordered-tier rule subsection (add band rule + precapture rule).
- `machine-contracts.md` RAM-peak conditional key wording if it
  names demotion anywhere (checked: only the `limited`/peak
  emission conditions, `machine-contracts.md:71-72` — likely
  untouched).

### 6.5 Tests

- Planner tables in `reuse.rs` (house style): uniform shift
  up/down at 2 chunks/band → full retention, dispositions exact;
  swap pair at 1-chunk bands → precapture rescues both; chunk >
  budget → LiveCopy; source past EOF → Download; overlap union
  case mirroring `an_earlier_long_chunk_overwrites_a_later_source`;
  precapture-need > budget → density selection, rest Download;
  both-direction pick (retained tie → seeks).
- `decide_tier` table pin updated (one byte over cap → Banded;
  `Some(0)` → Ordered unchanged).
- Integration (`tests/repair_machinery.rs`): over-cap shift file
  at small cap → repaired, zero chunk downloads for retained
  set, `peak_mem_budget_bytes ≤ cap`, no `ram_shortage`;
  `the_per_job_cap_decides_the_tier_before_any_wait` inverts
  (swapped file, job cap 100 < payload 128: Banded precaptures
  one chunk, reuses both, peak 64 — the test's point becomes
  "cap decides banding before any pool wait"); cap=0 pins
  unchanged; interrupted-attempt resume (partial bands written,
  next run completes, downloads only the clobbered-source set).

Estimated effort: 4–6 commits (planner+tests, executor+tests,
diagnostics/help/docs, contract pins).

### 6.6 Explicitly deferred

- Banded download-window prefetch (needs staging-store or
  charged-RAM prefetch design).
- Sub-chunk segment capture for chunk > cap (piece-pipelined
  capture; unnecessary while max measured chunk is 4 MiB —
  revisit only if a real manifest shows >cap chunks).
- Duplicate-source capture dedup within a band.
- Banded-aware `--scan` estimate (thread `J_eff` into
  `scan.rs`; today's upper bound stays sound).
- Damaged/mixed-direction simulation of the planner (the
  correctness argument is model-independent; the *quality*
  claim there is unmeasured — follow-up in the bounded-tier
  study series).
- Folding Ordered/Staged away (option G) and the disk-spill
  rung (option E) — separate decisions, separate docs.

## 7. Decisions table

| ID | Decision | Options | Recommendation |
|---|---|---|---|
| B1 | Planner direction pick | (a) shipped rule (live count) (b) both-direction plan scoring | **(b)** retained→seeks→precapture→asc; planner simulates exact outcomes per direction anyway |
| B2 | Precapture selection when need > budget | (a) density desc (compressed saved / RAM byte) (b) dest order (c) largest first | **(a)** — maximizes wire saved per budget byte; deterministic tiebreaks |
| B3 | `cap=0` stays Ordered | (a) preserve exact path (b) fold into Banded B=0 | **(a)** v1; revisit after B=0 equivalence tests |
| B4 | Staged fast path | (a) keep (b) one-band Banded | **(a)** keep — download window + forward writes + uncapped default untouched |
| B5 | New opt-out flag | (a) none; cap=0 is the opt-out (b) `--chunk-banded/--no-banded` flag | **(a)** — no CLI surface change; semantics of existing flags only |
| B6 | G-only band sizing | (a) band = `J_eff=G` + document `G/jobs` guidance (b) rescale by jobs internally | **(a)** — don't silently reinterpret either flag; guidance in help text |
| B7 | Downloads in bands | (a) sequential v1 (b) window/staging prefetch v1 | **(a)**; (b) is §6.6 follow-up |

## 8. Risks

- **Planner/executor drift** is the safety-critical risk: a
  disposition bug writes wrong bytes that only the whole-file
  MD5 catches (then downloads in redo — cost, not corruption,
  because every captured byte is hash-gated and the final gate
  is whole-file). Mitigation: planner is the *only* place the
  written-union simulation lives; executor downgrade-only
  semantics (§6.1); planner table tests mirror `survives`
  boundary cases exactly.
- **Pool serialization** (§5 B6) can make `jobs` banded files
  run one-at-a-time under G-only budgets — a throughput
  regression vs today's parallel Ordered storm on HDD-bound
  runs. Accepted + documented; measure before complicating.
- **Mixed-direction damage** is unmeasured (bounded-tier
  RESULTS §6): precapture-need could approach payload there,
  in which case Banded degenerates toward "precapture subset +
  downloads" — still ≥ Ordered retention, seeks between the
  two. No correctness exposure.
- **Hash CPU** on captured bytes (~payload per file): bounded
  by the same work Staged does uncapped; on SSD-only installs
  with tight caps this is the one axis where Banded can be
  slower than Ordered. No media detection exists in the tree;
  not introducing any for this.
