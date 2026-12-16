# TEMP: `--max-ram-bytes` semantics when patch repair charges it

> **TEMP document.** Decision research, no code changed. It settles
> (for the user's confirmation, §7) what `--max-ram-bytes` must mean
> once patch repair joins chunk repair as a RAM consumer: BST
> (bundle streaming, `TEMP-bundle-streaming-evaluation.md`) and INP
> (in-place HDIFF13 patching, `TEMP-hdiffpatch-inplace-evaluation.md`).
> Delete or fold into `scope-limitations.md`/`machine-contracts.md`
> when the chosen semantics ships. Evidence:
> `docs/archive/hdiffpatch-live/max-ram/RESULTS.md` (+ script,
> per-file JSONs, `max-ram-stats.json`).
>
> Verified against branch `update-mode` at `189e77ca` by direct
> reads. Live numbers: three pairs, 3,829 cases, pristine-update
> scenario (caveats in RESULTS §7 — damaged installs unmeasured).

## 1. Verified premises (HEAD)

| Premise | Evidence |
|---|---|
| `--max-ram-bytes` today bounds **one** allocation class: chunk in-place Staged payload (`payload > 0` reserves from a global concurrent pool; refusal demotes that file to Ordered, never refuses the run). `Some(0)` = "stage nothing" mode → always Ordered. Unflagged = `u64::MAX` sentinel, reservation always succeeds. | `src/repair/file/inplace.rs:390-423` (`choose_tier`), `app/report/src/ledger.rs:496-552` (`reserve_ram_bytes`/`release_ram_bytes`, all-or-nothing CAS, peak via `fetch_max`) |
| The pool is **global-concurrent**, not per-file and not per-job: `ram_reserved` sums every in-flight Staged payload across all `--jobs`; the per-file payload itself has **no cap**. Peak is reported only when flagged (`SUMMARY ram_bytes=`, `limited=1`). | `ledger.rs:519-552`; `src/repair/execute.rs:1208,1313-1314`; `src/repair/scope/limits.rs:80-87` |
| Chunk temp writer and today's temp patch writer charge **zero**: 512 KiB copy pieces (`app/util-io/src/lib.rs:20`), 64 KiB apply buffer. In `--repair-mode temp` the flag currently has no effect at all except `limited=1`/`ram_bytes=0`. | `src/repair/file/temp.rs`, `patch.rs:714-722`; apply buffer `app/hdiffpatch/src/apply.rs:29` |
| Ordered demotion's cost today is *described* as network ("the same file with less reuse"). Measured on pristine populations it is ≈0 §4/RESULTS — the description is scenario-dependent, not structural. | `inplace.rs:387-389`; RESULTS §4 |
| Patch fetch today is pre-window, sequential, to the disk store; slices stay as `{file, offset, length}` cursors (RAM ≈ 0). BST replaces that with retained bytes (A whole-bundle / B1 slice), charged either prefetch-all (`DEC-06a`) or per-slice fetch-drop. | `execute.rs:262-294,454-477`; TEMP-bundle §1/§3 |
| INP journal (path C) has **two mediums**: RAM copy of threatened ranges, or sibling journal file. The revised INP recommendation already charges a *disk* peak in `PLAN` and journal copies to the write ceiling; whether RAM-journal charges `--max-ram-bytes` is its open D9. | TEMP-inplace §4C, §5 (revised), D9 |
| Flag value is fingerprinted for fast-resume (`max_ram_bytes` in the config fingerprint); widening what it bounds changes no stored spelling. | `src/repair/session/identity.rs:48`; `docs/girpr/fast-resume.md:106` |

## 2. The three charges have different lifetimes

| charge | size (worthy HDIFF13, per pair) | held for | today charged to |
|---|---|---|---|
| chunk Staged payload | 0 for 51–60% of files; >0: p50 17–22 MiB, p99 ≈350 MiB, max ≈390–399 MiB | one file attempt | `--max-ram-bytes` pool |
| BST slice (B1) / bundle (A) | slice p50 1.3 MiB, p90 3–6 MiB, max 41 MiB (7.2→7.3) / 307 MiB (7.1 pairs); bundle p50 55–61 MiB, max 259–340 MiB | prefetch-all: **whole window**; windowed/lazy: one attempt | nothing (new) |
| INP journal (RAM tier) | threatened p50 0, p90 1–5 MiB, p99 77–159 MiB, max 109–222 MiB; ≤64 MiB per-file cap proposed | one attempt (copy → apply) | nothing (D9 open) |

Concurrent sums at `--jobs 4` (plan-order windows, RESULTS §6):
slice+threatened ≤256 MiB in 96–100% of windows; staged payload
≤256 MiB in only 91–93%. A single global pool is therefore
*feasible* for all three — but only if BST retention is
window-shaped (§3 Q3). Per-file caps and the global pool are
different knobs and both are needed (§3 Q2).

## 3. Questions, evidence, recommendations

### Q1 (the asked question): patch RAM charge fails — demote to chunk-Staged, or straight to network chunks?

**Neither first. The ladder is:**

1. **Disk patch rung (0 RAM, wire preserved).** Slice/bundle from
   the staging store (today's path) or a run-scoped spool if that
   DEC-09 option is ever taken; INP journal to disk when only the
   journal charge failed. This rung exists for both features and
   keeps the entire patch-vs-chunk wire saving (worthy cohort:
   slice wire 2.37–4.50 GB vs chunk est 8.95–16.79 GB). Chunk
   rungs forfeit that saving by construction.
2. **Chunk Staged try (only when no disk rung is available** —
   no store, spool disallowed, disk gate fails, or mode forbids a
   temp sibling). Release the patch charges first (§3 Q6), then
   `reserve_ram_bytes(payload)` exactly as today. It is free to
   try and sometimes saves real wire (damaged/mixed-direction
   files), so never skip it — but never *expect* it to fit:
   conditional on patch failure at a 64 MiB per-file cap, staged
   fits for only 6% (7.2→7.3) / 61% / 62% (7.1 pairs) of fails
   (RESULTS §5), and given any nonzero payload it exceeds
   slice+threatened on 83–97% of payload-positive files (§3 of
   RESULTS: payload-positive slice p50 ≈100 B vs payload p50
   17–22 MiB). "Chunk RAM is usually lower" is true only of the
   zero-payload majority, which needs no demotion decision.
3. **Chunk Ordered (0 RAM).** Pristine cost vs Staged measured
   +0.9–7.8 MB over 8.9–16.8 GB est (≤0.09%, 1–2 files/pair) —
   but that is a pristine-population fact, not a theorem; the
   ladder reaches Ordered only after the Staged try, so the
   damaged-case loss is bounded by the same try.

Direct-to-network (skip disk patch *and* skip Staged try) is
never the right rung: it pays the most wire for no benefit.

### Q2: one pool, partitioned pools, or per-file caps only?

**Keep all three layers, with distinct jobs; do not merge them.**

- **Per-file policy caps** (efficiency, architecture defaults,
  flag-independent): journal 64 MiB (INP D9), BST per-bundle
  512 MiB / per-slice cap (BST DEC-03 re-decision). These answer
  "is this allocation worth making at all" (a 222 MiB journal
  loses to temp-patching even when the pool could afford it).
- **BST global retained budget** (BST DEC-04, default 1024 MiB):
  bounds run-long retention. Exists **even unflagged** —
  unflagged prefetch-all over the measured population is
  10.5 GB, so "no flag ⇒ unlimited" (today's chunk rule) cannot
  extend to retention.
- **Global concurrent pool** = `--max-ram-bytes` when flagged:
  bounds Σ in-flight transient charges (staged payloads, RAM
  journals, windowed slices/bundles). This is today's semantics,
  extended to the new transient classes.

Partitioning the pool by consumer (separate BST/transient
sub-pools) was rejected: `SUMMARY ram_bytes=` would become a sum
of non-simultaneous peaks (a lie), and a flag of 64 MiB would no
longer bound total staging RAM (BST sub-pool default 1024 MiB
would sail past it). One pool keeps the peak honest by
construction (`fetch_max` over the live total).

### Q3: retention shape decides what the same flag value does

Prefetch-all (DEC-06a) inside a shared pool is the bad
combination: retained slices fill the pool before any transient
exists, so early files demote journal→disk / staged→ordered
gracefully but wastefully, and at `F=128 MiB` prefetch retains
only 8–22% of worthy files vs 94–100% under a lazy per-file
charge (RESULTS §6). Windowed fetch-drop / fetch-at-attempt
(DEC-06c for B1; bundle-grouped lazy for A) charges the slice
transiently alongside the journal, reuses the pool every file,
and fits ≤256 MiB in 96–100% of jobs-4 windows.

**Recommendation:** confirm DEC-05(a) *coupled* with DEC-06:
if B1 is chosen, DEC-06(c)/windowed charging is the default
shape under a flagged pool (async fetch inside
`repair_one_file` before the sync apply needs no channel bridge
for whole-slice fetch). If A + prefetch-all is chosen instead,
BST retained must still be charged to the pool with a transient
headroom reservation (e.g. budget = min(1024 MiB default,
flag − 256 MiB headroom)); the headroom covers ≥96% of jobs-4
patch windows and ~91–93% of staged windows at jobs=4, with
graceful demotion beyond it. Either way the flag caps retained
bytes: `bst_budget = flag.unwrap_or(1024 MiB)`, further clipped
by the pool mechanism itself.

### Q4: journal medium — RAM-first or disk-first?

**Disk-first is the safe default; RAM journal is a
pool-permitted optimization, never a patch gate.** Journal-RAM
failure must demote to disk journal (write-ceiling charged,
`PLAN` disk peak as INP D8 already specifies), never to chunk
repair. A small-RAM tier (threatened ≤1 MiB: 89–90% of worthy
files, cohort sum 16–20 MiB/pair) avoids a journal file for the
common case; above it the disk journal's ≤2×threatened IO is
the price of a zero pool charge. Interval table (≤2.7 MiB max,
p99 ≈0.13 MiB at ×16 B) is charged when the table is retained
for a RAM journal; for a disk journal it is the same uncharged
small-buffer class as today's 512 KiB pieces (state it, don't
half-charge it).

Note the asymmetry this creates with the write ceiling: a
write-trip during disk journaling stops the run with the target
**pristine** (journal phase precedes mutation, INP §4C), while
the same trip mid-apply leaves a hybrid. RAM-first journals
skip the pristine-stop opportunity on huge-threatened files;
another reason the >cap rung is temp-sibling, not RAM.

### Q5: unflagged, flagged, and `0` — one formula

| case | chunk staged | RAM journal | BST memory | disk rungs |
|---|---|---|---|---|
| unflagged | unlimited (today) | per-file cap 64 MiB only | retained ≤ DEC-04 default 1024 MiB; per-item DEC-03 caps | as today/INP |
| flagged `F` | pool Σ ≤ F | same pool | retained budget = min(default, F) via pool; `F=0` ⇒ none | unchanged |
| `Some(0)` | Ordered always (today) | disk journal only | no memory bundles/slices | disk patch still allowed |

`0` keeps meaning "stage nothing in RAM" uniformly — and keeps
patching available via disk when a store exists, which is the
user-visible difference from chunk repair (whose 0-RAM rung
costs wire).

### Q6: charge/release ordering within one file

- Slice before journal (slice enables the attempt; journal is
  the optimization). Both live during apply — charge both.
- Release patch charges **before** any chunk-fallback reserve;
  under prefetch retention, evict the failed file's slice on
  patch fallback (its wire is sunk; retaining it only blocks
  the fallback's own Staged try).
- Journal charge releases after apply (verify re-read needs no
  journal); staged reservation lifetime unchanged (attempt
  scope). Retries re-reserve per attempt; a retained slice
  must not be held across chunk-retry backoff sleeps.

### Q7: is the flag a refusal anywhere? No.

All-or-nothing reserve + demote, never exit 5, never partial
allocation (today's chunk rule, generalized). It cannot be a
preflight check: staged payload needs the scan, journal needs
the planner, both exist only at attempt time. No new `PLAN` RAM
figure (DEC-10 parity); `PLAN` disk figures already cover the
disk rungs (INP D8).

### Q8: what exactly is counted?

Charged: staged payload bytes (declared sum, today), retained
slice/bundle **actual** bytes (reserve declared
saturating/nonneg, `Vec` capacity-clamped to the reservation —
never allocate from a hostile declared size; actual > declared
releases and demotes), RAM-journal threatened bytes + table.
Not charged (today's precedent, keep): 512 KiB copy pieces,
64 KiB apply buffer, download-window piece buffers, disk-journal
interval table. The flag therefore bounds *girpr-attributable
staging allocations*, not process RSS — `--help` must say so.

### Q9: reporting

`SUMMARY ram_bytes=` redefined: peak concurrent Σ charged
(staging-class), still emitted iff flagged. Chunk-only runs are
byte-identical (existing pins hold). Unflagged BST retention
(≤1024 MiB default) stays unreported like today's unlimited
staging. Demotion diagnostics: reuse the existing ram-shortage
counter with per-path log reasons (internal only, DEC-10).

### Q10: jobs interplay

Pool is global-concurrent, so `--jobs 8` at `F=256 MiB` demotes
far more than `--jobs 1` (win8 slice+threatened max 230–888 MiB
vs win4 184–641 MiB). Help text must state the composition;
no per-job division of `F` (that would change today's chunk
semantics for unflagged-equivalent runs).

### Q11: mode interactions

- `temp`: flag gains its first effect via BST memory (chunk
  temp writer still charges 0). INP journal never arises
  (D2 keeps temp patch atomic on disk).
- `auto`/`inplace`: journal + staged contend in one pool;
  per-file mode resolution unchanged.
- `discard`: payload 0 by construction; patch never runs.

### Q12: fast-resume fingerprint

No `CONFIG_REVISION` bump recommended: the stored value/spelling
are unchanged, resume re-plans under the running binary, and
repair outcomes (final bytes) are semantics-independent. Record
the widening in `fast-resume.md`'s flag list wording only.

## 4. Recommended semantics (one paragraph for `--help`)

> `--max-ram-bytes N` caps the RAM held in girpr's staging-class
> allocations at any instant — in-place chunk staging payloads,
> patch slices/bundles retained in memory, and RAM journals —
> summed over all concurrent files. A file that cannot reserve
> its bytes demotes (disk journal / disk patch / ordered chunk
> writes) and completes anyway; `0` disables all three RAM
> tiers. Unflagged, chunk staging is unlimited (unchanged) and
> memory patch retention is bounded by its own defaults.

## 5. Amendments proposed to the two TEMP decision tables

- **BST DEC-05** → confirm (a), amended: "explicit flag caps
  the shared concurrent pool; BST retained budget =
  `flag.unwrap_or(1024 MiB)` clipped by the pool; `0` ⇒ no
  memory retention. Coupled with DEC-06 (Q3)."
- **BST DEC-06** → reopen for B1: windowed/fetch-drop charging
  becomes the recommendation *because of* the shared pool
  (numbers RESULTS §6); prefetch-all survives only with the
  Q3 headroom rule.
- **INP D9** → split: per-file journal cap 64 MiB stands as
  policy; medium is disk-first with ≤1 MiB RAM tier charged to
  the pool; disk-journal copies charge the write ceiling (RAM
  tier copies charge the pool instead).
  `--max-ram-bytes` governs only the RAM tier.
- **INP D1/D3** unchanged (journal→temp-sibling above cap
  precedes chunk rungs, consistent with Q1 rung 1).

## 6. Implementation consequences (checklist for the planner)

1. Ledger: reuse `reserve_ram_bytes`/`release_ram_bytes` as-is
   (one pool, peak = `ram_bytes`); RAII guard type already
   exists (`inplace.rs:796-808`) — generalize, don't duplicate.
2. BST fetch: reserve before fetch (declared, saturating),
   settle/release on eviction (windowed) or last-file completion
   (bundle refcount); store-hit path charges 0.
3. INP: planner reports threatened + interval count; RAM tier
   reserves threatened (+16 B×intervals) before journal copy;
   failure → disk journal silently (log at debug).
4. Patch dispatch: `PatchOutcome::Fallback` gains a
   release-before-chunk-fallback step (Q6); ceiling-stop
   semantics unchanged (write ceiling ≠ RAM pool).
5. `--help` rewrite (§4 text) + `tests/fixtures/help_long.txt`;
   `scope-limitations.md` RAM paragraph; `machine-contracts.md`
   `ram_bytes=` definition.
6. Pins: chunk-only `ram_bytes=` values unchanged; new pins for
   0-mode (disk patch retained, ordered chunk), tight-pool
   demotion order (disk before staged), peak = concurrent Σ not
   Σ peaks, hostile declared slice > pool refused pre-fetch.

## 7. Decisions for the user

| # | Decision | Recommendation | Status |
|---|---|---|---|
| R1 | Fallback when patch RAM fails | Disk patch → chunk-Staged try → Ordered (Q1) | OPEN |
| R2 | One shared pool vs partitioned sub-pools | One shared pool; per-file caps + BST budget as separate non-pool limits (Q2) | OPEN |
| R3 | BST budget formula | `flag.unwrap_or(1024 MiB)`, pool-clipped; couples DEC-05 to DEC-06 shape (Q3/Q5) | OPEN |
| R4 | Retention shape under a flagged pool | B1 windowed/fetch-drop; A prefetch only with headroom (Q3) | OPEN |
| R5 | Journal medium | Disk-first, ≤1 MiB RAM tier pool-charged (Q4) | OPEN |
| R6 | `SUMMARY ram_bytes=` redefinition | Peak concurrent Σ staging-class, flag-gated (Q9) | OPEN |
| R7 | Unflagged chunk staging | Unlimited stands (no new per-file staged cap) | OPEN |
| R8 | Fast-resume bump | None (Q12) | OPEN |

## 8. Evidence map

`docs/archive/hdiffpatch-live/max-ram/RESULTS.md` §§2–6 (charge
distributions, payload-split, Ordered≈Staged, demotion
cross-tab, window fits) + `max-ram-stats.json` (`dists`,
`compare`, `demote`, `coverage`, `sliding`, `window_fit`,
`payload_split`, `salvage_value`) + `max-ram-per-file*.json`.
Prior inputs: bundle-streaming RESULTS §§6/10–14 (caps, worthy
sets), in-place RESULTS §§4/7 + multi-pair (threatened, journal
cap sensitivity).

## 9. Limitations

Pristine-update scenario only; damaged installs (scan-verdict
payloads, mixed-direction salvage loss) unmeasured — Q1's
Staged-try rung exists precisely for that unmeasured case.
Sliding-window concurrency is a plan-order proxy. `game`
manifest, `hk4e_global` only; other regions/manifests unmeasured
(bundle populations per language in bundle-streaming RESULTS §5
move budget fractions, not the semantics). BST/INP user
decisions (DEC-01…19, D1…D20) remain open; R1–R8 are conditioned
on the recommended branches and degrade gracefully under the
alternatives as noted per question.
