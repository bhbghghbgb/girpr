# TEMP: early (partial) release of RAM-budget charges — plan

> **TEMP document.** This file records a research/plan-only proposal
> (no code changed for the plan itself) for letting a RAM-charged job
> release part of its `--max-global-mem-budget-bytes` charge
> mid-execution, at the moment the charged bytes are provably dead.
> It is deleted or folded into the living contracts when the phases
> below ship. **Status: decisions in §9 are settled/open as marked** —
> §9 records the user's decisions 1–7 as SETTLED and the remaining
> sub-decisions as OPEN with recommendations.
>
> Verified against branch `update-mode` at `f644a685` (tree clean)
> on 2026-12-19 by direct file reads. No builds or tests were run
> for this plan. Cross-references: the chunk tiers and their RAM
> budgets are specified in `docs/girpr/repair-chunk-spec.md` and
> `docs/girpr/scope-limitations.md`; the two pending patch consumers
> are evaluated in `TEMP-bundle-streaming-evaluation.md` (B1
> in-memory slices, DEC-06(c) chosen 2026-12-17, DEC-01/03/04/05
> still pending) and `TEMP-hdiffpatch-inplace-evaluation.md`
> (in-place Path C journal, D1/D9 still open).

## 1. Premise verification (against HEAD `f644a685`)

| Premise | Verdict | Evidence |
|---|---|---|
| Gate primitive exists: `RamPermit::settle` shrinks monotonically, `notify_all`, peak unchanged | **PASS** | `app/report/src/ledger.rs:385-395` (`settle`, lock only when shrinking, `state.held` saturating-sub, `cv.notify_all()`); peak only raised at admission (`ledger.rs:456-457`), never lowered. Test `a_settled_permit_gives_the_unused_bytes_back` (`ledger.rs:1510-1552`) already proves stepwise admission: settle 100→30 admits a 60-byte waiter, peak stays 100. |
| `RamGate::acquire` FIFO front-only, zero-charge fast path, unlimited saturating arithmetic, cancellation on stop/abort | **PASS** | `ledger.rs:428-474` (zero charge returns a 0-byte permit without lock/queue, `:429-435`; front-only admission test `charge <= limit - held`, `:451-453`; `u64::MAX` limit admits without arithmetic; 100 ms tick re-reads `cancelled`, `:468-472`). `Summary::acquire_ram` (`ledger.rs:706-711`) cancels on `stopped_by() != None \|\| aborted()`. `held <= limit` invariant (`ledger.rs:341-343`). |
| Today the primitive is correction-only; chunk executor is the sole production consumer | **PASS** | Only one production `acquire_ram` call site: `src/repair/file/inplace.rs:213`; only one production `RamPermit::settle` call site: `inplace.rs:246` (staged correction to kept bytes). `Meter::settle` (`ledger.rs:277`) and `Summary::settle_download/write_bytes` are the verified-ceiling meters — a different `settle`, which is the naming collision decision 1 removes. |
| Staged tier settles once after capture; banded holds `planned_peak` for the whole attempt (v1) | **PASS** | Charge choice `inplace.rs:206-211`; wait comment + v1 wording `inplace.rs:198-205`; correction-only settle `inplace.rs:238-247` (banded explicitly excluded, `:236-237`). Spec mirror: `repair-chunk-spec.md:337-341` ("held for the whole attempt (v1: no settle-down when a precapture fails)"). |
| Permit drops only at `attempt_inplace_inner` return, after `verify_and_retry`, though verify never reads staged bytes | **PASS** | Verify call is the tail expression (`inplace.rs:281-292`); `permit` is a local dropped there. `verify_and_retry` takes no captured/permit parameter (`src/repair/file/inplace/verify.rs:17-26`) and its redo path downloads (`verify.rs:57-68`). |
| `J_eff = min(J, G)`; pool installed once; peak key emitted when either flag set | **PASS** | `effective_mem_budget_bytes` (`src/repair/scope/limits.rs:117-123`, doc `:109-116`); `job_mem_budget()` (`src/config.rs:466-468`); `install_run_limits` installs the pool limit (`src/repair/execute.rs:1203-1210`, pool at `:1208`); peak emission (`execute.rs:1312-1317`). Help text `src/cli.rs:277-296`, pinned by `tests/cli_contract.rs:148` + `tests/fixtures/help_long.txt:65,70-71`. |
| Staged captures are per-chunk `Vec<Option<Vec<u8>>>`, hash-gated, written once ascending, never re-read | **PASS** | `stage_sources` (`inplace.rs:525-546`), `capture_source` (`inplace.rs:565-596`), ascending write loop (`inplace.rs:839-864`). Precise drop fact the banded-vs-staged schedules rely on: a successful capture's length **equals** the declared `nonneg(uncompressed_size)` exactly (`read_range` reads exactly `len` or errors, `app/util-hash/src/md5.rs:365-382`; hash gate at `inplace.rs:590-595`). |
| Disjoint-download window runs before the write loop while staged bytes are still needed | **PASS, with the gating nuance** | Window only for disjoint staged layouts (`inplace.rs:795`); `window_download_chunks` runs before the write loop (`inplace.rs:803-812`, impl `src/repair/file/inplace/window.rs:138-203`) and fetches only `captured[i].is_none()` chunks (`inplace.rs:804-808`). Staged bytes are consumed only in the later loop, so no release is possible during the window. |
| Banded: precapture pass before writes; band captures at band start; `.take()` physical drops already happen | **PASS** | `precapture_sources` (`inplace.rs:647-668`, called at `:251-259`); band capture loop (`inplace.rs:913-924`); drops via `.take()` at `:933` (precaptured) and `:939` (band captures), band-end clear `:973-976`. Accounting, not physical drops, is what's missing. |
| Banded planner hold curve is pure and already computes the peak components | **PASS** | `BandedPlan` (`src/repair/reuse.rs:269-284`); peak pass: `remaining_precaptured` at band start + `captured_used` per band, max at `reuse.rs:410-462` (peak at `:453`). B=0 short-circuit plans peak 0 (`reuse.rs:346-376`) → charge 0 → no permit (`inplace.rs:212`, `:201-202`). |
| Temp chunk writer charges nothing; reused buffers retain capacity | **PASS** | `scratch`/`slice_buf` allocated once per file and reused across chunks (`src/repair/file/temp.rs:265-273`), sequential loop (`temp.rs:278ff`). Scan/decoder/manifest buffers likewise uncharged today; the budget models staged payload, not process RSS (see §10). |
| Outer retry re-acquires per attempt; patch dispatch is temp-only today | **PASS** | Retry closure calls `attempt_inplace` per attempt (`src/repair/file/mod.rs:944-971`); permit is local to one attempt (`inplace.rs:212-293`). Patch dispatch (`mod.rs:893-917`) is gated `RepairMode::Temp`; `PatchOutcome::CeilingStop → Repaired::Stopped` at `:910-912`, `Fallback` falls through at `:913-915`. |
| Patch today: disk slice via `SliceClip`; sequential literal copy; whole-bundle MD5 re-digest | **PASS** | `SliceClip` (`src/repair/file/patch.rs:161-215`); `copy_literal` (`patch.rs:716-742`); `apply_slice` (`patch.rs:749-762`); whole-bundle digest per file (`patch.rs:376-402`). `attempt_patch` is synchronous, called from async `repair_one_file` inside `block_on` (bundle doc §1) — this is what forces a B1 fetch into the async prologue. |
| hdiffpatch apply interleaves sections; section consumption is monotonic; trailing check seeks `slice_end` | **PASS** | Loop `app/hdiffpatch/src/apply.rs:693-721` (literals before each cover at `:711`, cover at `:713`, tail literals at `:721`); `SectionReader::consumed()` is `pos` (`apply.rs:88-90`); `fetched` (`:80`) leads `pos` only by the unconsumed window cache bounded by `SECTION_CACHE_SIZE = 4096` (`:40`, `:71-74`); refill seek (`:126`), bypass seek (`:161-162`); trailing check (`:736-748`). Wire order covers/ctrl/code/literals (`apply.rs:15-18`). |
| Exact-peak machinery tests at `tests/repair_machinery.rs:1128-1156` (peak==128 at G=200) and stopped-waiter `:1250-1289` | **PASS** | Both files stage 128 B (2×64 B swapped chunks, fixture `tests/repair_machinery.rs:1087-1101`). §7 dispositions each. |

**Corrections/refinements to the handed-in findings (none overturn a premise):**

1. **"Charge > G impossible" needs the full proof chain, not just
   `planned_peak <= budget`.** Staged: `payload <= J_eff` by
   `decide_tier` (`inplace.rs:508-514`, payload > cap → Banded).
   Banded: `planned_peak <= budget` by the planner's per-band
   capture budget (`reuse.rs:418,426,453`). With only G set,
   `J_eff = G` (`limits.rs:121`); with neither set, the pool limit
   is `u64::MAX`. So every possible charge satisfies
   `charge <= limit` whenever the limit is finite — the invariant
   a future patch pre-check must re-establish (decision 6).
2. **The stopped-waiter test survives by geometry only under
   per-chunk granularity** (decision 2): holder releases 64 of 128 B
   after its first chunk write, waiter needs 128 > 64 freed, still
   waits, stop cancels it. Under a hypothetical whole-payload-at-once
   release-before-verify it would also survive, but the per-chunk
   geometry is the load-bearing fact worth pinning in a comment.
3. **Banded physical drops already occur** (`.take()`); the missing
   piece is purely accounting. Staged physical drops do **not**
   occur today (captured is borrowed `&[Option<Vec<u8>>]`,
   `inplace.rs:764`): phase 1 must add the `.take()` drops, which
   is also a real RSS saving, not just accounting.

## 2. Current system map

**The gate.** One global pool `G` (`--max-global-mem-budget-bytes`),
FIFO front-only admission with head-of-line blocking accepted
(`ledger.rs:330-331`: "a later, smaller charge cannot overtake the
front"), held/peak tallies under one mutex, `notify_all` on every
release. Admission is all-or-nothing **before** allocation: a holder
never waits for RAM again inside the attempt (see §5,
charge-as-you-grow). A wait never demotes the job (tier decided
before the wait, `inplace.rs:140-142` + `:191-197`).

**The two budgets.** `J_eff = min(J or ∞, G if set)` picks the tier
per file (`limits.rs:117-123`); the pool only decides *when* the
charge may be held. Neither refuses: over-cap files band within the
cap; a full pool makes jobs wait.

**Chunk tiers (the only consumers today).** Charge is taken once at
`inplace.rs:212-224`, before any capture:

| tier | charge | capture phases | write phases | release today |
|---|---|---|---|---|
| Staged (`payload <= J_eff`) | `payload` (declared sum) | all staged sources upfront (`stage_sources`) | window downloads (disjoint only), then ascending loop | one correction settle to kept bytes after capture (`:238-247`) |
| Banded, B>0 | `planned_peak` (≤ B) | precapture pass, then per-band captures | band-by-band sequential (no window) | none — held whole attempt, incl. verify |
| Banded, B=0 | 0 — **no permit** | none (live-copy/download) | as banded | n/a |

**Lifetimes.** Permit is attempt-scoped: acquired at tier dispatch,
dropped when `attempt_inplace_inner` returns — i.e. after patch,
hole-fill, `set_len`, **and** verify/redo (`inplace.rs:261-292`).
The outer file retry (`mod.rs:944-971`) calls the attempt afresh,
so finality of any mid-attempt release is per-permit/per-attempt,
never per file or run. Cancellation surfaces only at the initial
acquire (`inplace.rs:218-220`), when nothing has been written —
that property must be preserved (§3, rule ER-1).

**What gets no benefit today:** while a holder is in its download
seams, hole-fill, or verify/redo tail, its full charge sits idle
against the pool. A waiter that could have been admitted on dead
bytes waits for attempt end instead. That idle tail is the whole
opportunity; simultaneous peak does not change (§9, decision 7).

## 3. Design

### 3.1 Rules

- **ER-1 (one permit, charged once, before allocation).** One
  aggregate `RamPermit` per attempt/job, acquired in full before
  any allocation it covers, exactly as today. Holders never
  re-acquire. Cancellation can therefore only occur before the
  first write, as today (`inplace.rs:218-220`).
- **ER-2 (release is final per permit).** `release_to` only ever
  shrinks the hold; released bytes cannot be asked for again within
  the same permit. Rationale: once a waiter is admitted on freed
  bytes and allocates, re-asking would double-spend the pool; and
  prioritising a running job's hypothetical future need over a
  waiting new job is undecidable. (Per-file/per-run finality is
  *not* claimed: the outer retry acquires a fresh permit per
  attempt, `mod.rs:944-971`.)
- **ER-3 (floor).** At any point, the permit's hold after a release
  step must be at least the **floor**: the maximum, over all future
  points of the same attempt, of the bytes that will be physically
  live then (actual captured bytes where known, declared sizes for
  captures not yet attempted). Releasing to the floor is both safe
  (future captures fit inside the retained charge) and maximal
  (anything above the floor is provably dead capacity).
- **ER-4 (drop before release).** Physical drop first
  (`.take()` + scope exit / explicit `drop(bytes)`), accounting
  release second, adjacent in code. Releasing before the drop
  would admit a waiter while the releaser still physically holds
  the bytes — transient physical use above `G` (the inversion this
  rule forbids).
- **ER-5 (peak unchanged).** Admission-time charge and the
  `peak_mem_budget_bytes` definition do not change; release shrinks
  duration, never simultaneous peak. Caps and tier semantics are
  untouched (decision 7).
- **ER-6 (charge > G guard, future patch consumers).** A consumer
  whose charge can exceed the finite pool limit must pre-check
  (`charge > J_eff` ⇒ chunk/fallback path) *before* acquiring —
  never acquire-and-wait, since `RamGate::acquire` with
  `charge > limit` can never admit at the FIFO front
  (`ledger.rs:451-453`) and would hang until a stop cancels it.
  No new `RamOutcome` variant (decision 6). Today this is
  impossible by construction (§1, correction 1).
- **ER-7 (drop before verify).** The chunk executor drops permit
  and staged captures immediately after the patch phase, before
  `verify_and_retry` (decision 4). Verify/redo is streamed and
  downloads (`verify.rs:57-68`), so nothing is lost; this
  forecloses only a hypothetical staged-reuse-on-redo optimisation
  that does not exist today.

### 3.2 Gate API (decision 1)

Rename `RamPermit::settle` → **`release_to(&mut self, bytes)`**
("reduce my hold to at most `bytes`") and add
**`release(&mut self, n)`** convenience ("give back `n` bytes",
saturating at zero, defined via `release_to(self.bytes - n)`).
Both keep today's semantics exactly: monotonic shrink only,
no-op (and no lock) when the target is ≥ current hold, `notify_all`
only on an actual shrink, peak untouched. `Meter::settle` and the
verified-ceiling settles keep their names — that collision is why
the permit method changes. Sole production call site updated in
phase 0 (`inplace.rs:246`).

### 3.3 Staged schedule (phase 1)

Executor-derived (there is no planner for this tier; the kept-total
correction at `inplace.rs:238-247` is already executor-derived).

1. Acquire `payload` (unchanged). Capture all staged sources.
2. Correction: `release_to(kept_total)` (renamed settle).
3. **Disjoint window** (`inplace.rs:803-812`): **no release**.
   Staged bytes are still needed by the write loop after the
   window; `window_download_chunks` receives no permit handle, so
   this holds by construction.
4. **Write loop** (`inplace.rs:840-864`): `captured` changes from
   `&[Option<Vec<u8>>]` to `&mut [Option<Vec<u8>>]`
   (`inplace.rs:764`). Per staged chunk: `take()` the bytes,
   `write_at`, `drop(bytes)`, then
   `remaining = remaining.saturating_sub(len)`;
   `permit.release_to(remaining)`. Download chunks (sequential
   path) change no staged state — no release call needed. This is
   the per-chunk granularity of decision 2 with a running counter
   (no per-chunk re-summation of the Vec).
5. Hole-fill (`inplace.rs:870-872`) runs after all writes: staged
   bytes are already dead (`remaining == 0` after the last staged
   write, even if downloads follow it) — correctly released before
   the fill.
6. After `patch_chunks` returns: `drop(permit); drop(captured);`
   then `verify_and_retry` (ER-7). `captured` slots are all `None`
   by then (taken), so the Vec drop frees only the slot array.

Error path: a failed `write_at` propagates with `?` before any
release; locals unwind in declaration order — `captured` (declared
after `permit`, `inplace.rs:225` vs `:212`) drops before the permit,
and the permit's `Drop` flushes the remainder. The
physical-before-accounting order (ER-4) therefore holds on panic
paths too, provided the permit stays declared before the capture
buffers.

### 3.4 Banded schedule (phase 2) incl. decision-3 evaluation

Timeline: acquire `planned_peak` → precapture pass (physical
precaptured bytes accumulate; **no release** — the floor before
band 0's captures is `planned_peak` itself) → per band: band
captures (source-ascending, `inplace.rs:913-924`) → writes in plan
order, each chunk's captured bytes dropped via `.take()` scope
(`inplace.rs:932-943`) → after the chunk is fully written
(after its download fallback completes, if downgraded),
`release_to(floor_after_chunk[k])` → … → floor 0 after the last
chunk → drop before verify as in §3.3 step 6.

**The floor formula.** For band *b* let `precap_b` = sum of declared
sizes of `Precaptured` chunks in *b*, `bandcap_b` = sum for
`BandCaptured` (the planner's `captured_used`, `reuse.rs:419,426`),
and `peak_b = (Σ_{c>=b} precap_c) + bandcap_b` — the planner's
`held_at_band_start + captured_used` (`reuse.rs:417,453`), so
`planned_peak = max_b peak_b`. Define
`suffix_peak_after(b) = max_{c>b} peak_c` (0 if none). Then

```
floor_after_chunk(k written in band b)
  = max( precap bytes in bands >= b not yet written after k,
         bandcap bytes in band b not yet written after k,
         suffix_peak_after(b) )
```

This is non-increasing over execution order and ends at 0.
Worked pins (reuse.rs test fixtures): swap pair at cap 4
(sizes 4,4; bands `[[0],[1]]`; dispositions `[LiveCopy, Precaptured]`;
`planned_peak` 4): floors `[4, 0]` — no release until the
precaptured chunk itself lands, which is correct: its bytes are
live throughout. Uniform shift at cap 8 (bands `[[0,1],[2]]`, all
`BandCaptured`, sizes 4): floors `[4, 4, 0]` — one chunk's worth
frees after chunk 0 writes, kept for band 2's captures; the last
band releases progressively. Note the general shape: in non-final
bands the floor is usually pinned by `suffix_peak_after`, so the
visible mid-attempt admissions concentrate in the final band and
after precapture-heavy prefixes — honest, and exactly what ER-3
permits.

**Decision 3 — who derives the floor? Evaluation:**

| criterion | (E) executor-derived | (P) planner-emitted suffix floors |
|---|---|---|
| Single source of truth | Two hold-curve implementations: planner's `planned_peak` (`reuse.rs:410-462`) and executor's re-derivation from `bands`/`dispositions`/sizes. If they disagree low, accounting drops below future physical need → silent pool over-admission (file bytes stay MD5-correct; the *budget model* breaks, which is the feature's whole point). | One owner: floors are computed where `peak_b` already is. The executor cannot disagree with the planner because it only applies numbers. |
| Purity | Planner stays pure, but the curve's second copy lives in the async FS writer. | `banded_plan` remains a pure function (`reuse.rs:314-320`); floors are pure data in `BandedPlan`. |
| Testability | Only machinery e2e (timing-sensitive peaks, multi-job fixtures) can observe floors. | Table tests at planner scale (existing fixtures `reuse.rs:1073+`): monotonicity, final 0, `max` relationships to `planned_peak`, per-band pins — cheap and deterministic. |
| Failure actuals | Uses actual captured lengths: a failed precapture frees its declared bytes immediately after the precapture pass. | Declared sizes: a failed precapture's bytes stay charged until that chunk's write point. Conservative; identical in spirit to today's accepted v1 behaviour ("no settle-down on failed precaptures", `inplace.rs:203-204`). Success lengths equal declared exactly (§1), so this only ever over-retains on the failure path, where a download is already being paid. |
| Churn | No `BandedPlan` change; ~40 lines in `patch_banded_chunks` re-deriving `remaining_precaptured`/band sums from `file.chunks[bad[k]]`. | One additive field (`release_floor_after: Vec<u64>`, parallel to `dispositions`); construction sites are exactly two (`reuse.rs:365`, `:464`); no test constructs a whole-plan literal (tests assert fields, e.g. `reuse.rs:1081-1093`), so churn is small. |

**Recommended pick: (P) planner-emitted per-chunk suffix floors.**
The deciding evidence is the failure mode asymmetry: (E)'s drift
failure is silent budget-model corruption observable only by
timing-sensitive e2e tests, while (P)'s failure-path conservatism
costs a little admission latency on chunks that are downloading
anyway. (P) also matches the existing division of labour — the
executor already charges the planner's `planned_peak` rather than
recomputing it (`inplace.rs:206-211`), and already treats the plan
as dumb data (`banded_salvaged`, `inplace.rs:614-640`). The staged
tier stays executor-derived (§3.3) because it has no planner and
its floor is a single running counter over bytes already in hand.
Failure-adjusted banded floors are recorded as open sub-decision
O1 (§9), not built in phase 2.

## 4. Phased implementation steps

Each phase is independently shippable; phases 3–5 are gated on the
pending-feature decisions named. No phase changes flags, SUMMARY/PLAN
keys, or the fast-resume fingerprint (§8).

### Phase 0 — gate rename (no behaviour change)

- Files: `app/report/src/ledger.rs` (`RamPermit` impl `374-396`,
  docs `368-384`); `src/repair/file/inplace.rs:246` (sole call site →
  `release_to(kept)`).
- Rename `settle` → `release_to`, add `release(n)`, rewrite the
  section doc to state ER-2/ER-3 (finality, floor contract).
- Rename test `a_settled_permit_gives_the_unused_bytes_back` →
  `a_released_permit_gives_the_unused_bytes_back`; add `release(n)`
  decrement + saturate-at-zero + never-increase + peak-unchanged
  cases in the same module.
- Invariants: byte-identical accounting; `cargo nextest` ledger
  suite green.

### Phase 1 — staged early release + drop-before-verify

- Files: `src/repair/file/inplace.rs` only (`Patch.captured`
  `&mut`, `:758-768`; write loop `:840-864`; threading the permit
  into `patch_chunks` `:771-779`; caller drop-before-verify
  `:261-292`; v1 comments `:198-205,234-237` rewritten to the
  schedule). `window.rs` and `verify.rs` unchanged.
- Steps per §3.3. Permit threading shape is implementation detail
  (sub-decision O3); recommended: an extra
  `permit: &mut Option<RamPermit<'_>>` parameter to `patch_chunks`,
  keeping `window_download_chunks` permit-free by construction.
- Invariants: ER-3 floor = running `remaining`; ER-4 drop-then-
  release adjacency; no release inside the window; error paths
  release nothing explicitly (Drop flushes).
- Tests: machinery dispositions in §7 (one rework, two geometry-
  pinned survivals); staged file bytes unchanged in all existing
  tier tests.

### Phase 2 — banded early release (planner-emitted floors)

- Files: `src/repair/reuse.rs` (`BandedPlan` field `:269-284`;
  B=0 construction `:365-375` → all-zero floors; floor pass after
  the disposition loop `:409-462`; planner tests `:1053+`);
  `src/repair/file/inplace.rs` (`patch_banded_chunks` release
  point `:926-976`; comment `:198-205`).
- Executor change is mechanical: restructure the
  `Precaptured`/`BandCaptured` arms so the taken `bytes` drops at
  arm end, then — after the reused/download block for chunk *k*
  completes — `release_to(plan.release_floor_after[k])` under the
  `Option` permit. LiveCopy/Download chunks call the same line
  (floor unchanged ⇒ `release_to` early-returns without locking).
  The band-end clear loop (`:973-976`) becomes redundant for taken
  entries but harmless; it may stay.
- Invariants: floors non-increasing in write order, final floor 0,
  `floor_after_chunk[k] >=` every future band's `peak_c` contribution
  actually still to come (by construction); B=0 plan carries no
  permit, floors never consulted.
- Tests: planner floor tables + properties (§7); machinery
  single-job exact peaks unchanged (§7).

### Phase 3 — B1 in-memory patch slices (conditional)

Entry conditions: bundle DEC-01 picks B1 (D+B1), DEC-03/04/05 caps
settled (their *values* do not relax under this feature, decision 7),
DEC-06(c) fetch-drop as chosen. Progress seam per decision 5:
**S2** (hdiffpatch `apply()` progress callback reporting per-section
`consumed()`) if B1 lands before the stepper; **S3** (stepper-emitted
consume events) if in-place lands first/together; **S1** (paged
reader inferring intervals from `fetched`) only as documented
fallback — rejected as primary because the reader would have to
replicate section/callback semantics (`fetched` leads `pos` by up
to the 4 KiB cache, `apply.rs:71-74,80`), while the library is the
authoritative source of consumption.

- Charge point: async prologue of the patch branch in
  `repair_one_file` (`mod.rs:893-917`), *before* the synchronous
  `attempt_patch` — the only place an `.await`-based fetch and a
  cancellable acquire can live (bundle doc §1: no `.await` exists
  at apply time). Pre-check per ER-6: `slice_len > J_eff` (when
  `J_eff` is `Some`) ⇒ skip patch entirely, chunk writers take the
  file; never acquire.
- Acquire `slice_len`; `Cancelled` ⇒ stopped mapping (sub-decision
  O2; recommended reuse of `PatchOutcome::CeilingStop` so dispatch
  returns `Repaired::Stopped`, `mod.rs:910-912` — falling back to
  chunk writers against a stopped run would be wrong).
- Fetch the slice (Range, per B1's own plan) into a **paged** store;
  `release_to(actual_len)` once the fetch lands (declared-vs-actual
  correction, the analogue of the staged settle). If the store is a
  single `Vec` instead of pages, no mid-apply release is possible —
  release is then just the drop at apply end; mid-apply release
  requires pages that are physically dropped as the floor passes
  them (ER-4), driven by the S2/S3 callback.
- Floor during apply: pages overlapping any not-yet-consumed byte
  of any section (header included) stay; a page drops when every
  section covering it has `consumed()` past its end. Mode 0 is the
  trivial sequential case: the executor's own copy loop
  (`patch.rs:716-742` today) releases per page behind its cursor —
  no library seam needed.
- Drop store + permit right after apply returns, before
  `promote_tmp`'s streamed MD5 gate (ER-7 analogue; promote reads
  the temp file, not the slice).
- Tests: inherited from B1's plan (mock Range, capped fetch);
  add: charge->G pre-check falls back without acquiring; cancelled
  acquire yields Stopped and writes nothing; peak <= G under
  `--jobs 2` with two large slices (bounds assertion only).

### Phase 4 — in-place Path C journal (conditional)

Entry conditions: TEMP-hdiff D1 settles on C (with caps per D9),
the stepper lands (S3). This phase adopts the same discipline; it
does not decide D1/D9.

- **Planner pre-scan floor:** a separate pre-scan reads covers/RLE
  (`TEMP-hdiffpatch-inplace-evaluation.md` §2.1, §4C) over the
  slice *before* apply re-reads them, so during planning the slice
  floor is the **full slice length** unless the stepper fuses
  planner+apply into one pass over the covers (then S3 events
  release as it goes). State this explicitly in that feature's plan;
  do not release planning-consumed cover bytes early.
- **RAM journal:** planner emits threatened intervals + a per-page
  last-use table (covers read old ranges in arbitrary order —
  backward deltas are ubiquitous, 455,731 in the measured pair;
  interval counts p50 1 / p99 9,620 / max 167,112, TEMP-hdiff §5 —
  hence pages over the merged intervals, not per-interval Vecs).
  After cover *k* completes in the stepper, journal pages with
  `last_use == k` drop physically, then `release_to` the combined
  floor (slice pages still live + journal pages not yet dead).
- **Disk journal:** no RAM permit (only the write-ceiling charge
  for journal bytes, TEMP-hdiff D9). **Safe slices:** journal
  length 0, no journal charge. Above-cap slices go to the temp
  sibling per D9's revised policy — no journal permit.
- Charge composition when a memory slice (phase 3) and a RAM
  journal coincide is sub-decision O4 (one aggregate permit, ER-1;
  the arithmetic is that feature's to settle, not pre-decided here).
- Tests: inherited from Path C's plan (planner property tests,
  same-file simulation); add peak <= cap bounds and a
  last-use-release pin at ledger/planner level where possible.

### Phase 5 — whole-bundle A retention (conditional, deferred)

Only if bundle DEC-01 picks A: the retained bundle charge releases
**at eviction only** in v1. Per-page slice refcounts against a
retained `Arc<[u8]>` are deferred with the P10 retained-pool
question and any DEC-06 re-decision (bundle §7); early release
within a single slice's apply is not attempted against retained
bytes — that accounting would be fiction without refcounts.

## 5. Comparison vs alternatives

| alternative | verdict | reason |
|---|---|---|
| Status quo (correction-only settle, hold to attempt end) | Baseline | Zero risk, but the pool sits idle through downloads, hole-fill, and verify — exactly the tail phases (§2). Every waiter pays for it. |
| **This plan: monotonic release to a suffix floor** | **Chosen** | Deadlock-free (holders never re-wait, ER-1), FIFO preserved, peak unchanged, floors are checkable arithmetic. |
| Release + re-acquire later in the same attempt | Reject | The re-acquire joins the FIFO back (`ledger.rs:439,451-453`): either it jumps the queue (breaks accepted head-of-line P4, `ledger.rs:330-331`) or it waits behind newer jobs mid-file with writes already landed — a progress guarantee the current design deliberately has ("wait never demotes", and cancellation only before first write). Worse, released bytes already admitted to a waiter are spent; the re-ask can block indefinitely behind a chain of later jobs. |
| Per-phase split permits (acquire per phase, drop between) | Reject | Each phase boundary re-queues at the FIFO front behind other waiters while the job still occupies a `--jobs` slot — slot occupancy wasted waiting; a mid-file `Cancelled` after writes have landed has no clean outcome (today cancellation is pre-write only, `inplace.rs:218-220`); simultaneous permits invite circular waits (§6). |
| Incremental charge-as-you-grow | Reject | Deadlock: every holder blocks acquiring its next increment while holding partial charges; the FIFO front growth-request needs bytes that only other blocked holders could free, and nobody releases while growing. Today's all-or-nothing charge before allocation exists precisely to make progress unconditional. |
| Capture-write-release interleaving *as a staged replacement* | Reject (out of scope) | That is a different algorithm — it *is* the banded planner's job (bounded captures, salvage order). Replacing Staged with interleaving would change tier semantics/reuse, not accounting. Banded already serves files that cannot stage whole. |
| Priority / lending admission (reserve for runners' future needs, or let waiters borrow predicted releases) | Reject | Breaks the accepted FIFO head-of-line rule (P4) that the gate's fairness rests on; prediction of a runner's future need is the undecidable question ER-2 refuses. |
| Rejected-plan variants: whole-attempt release at patch end only | Subsumed | Phase 1 without step 4 (release only via drop-before-verify). Kept as the fallback if per-chunk floors prove contentious in review — it captures the verify-tail idle time, the largest single chunk of waste, at minimal complexity. The plan still recommends per-chunk (decision 2). |

## 6. Risks / failure modes

1. **Floor too low (release bytes still needed).** Accounting held
   drops below physically-live bytes; the pool over-admits and real
   RSS can exceed `G` (model breach, possible OOM pressure on
   constrained hosts). File correctness is *not* at risk: any later
   phase that finds its bytes gone downgrades to download (banded
   executor is downgrade-only by construction, `inplace.rs:885-890`;
   staged chunks with `None` download, `inplace.rs:852-863`), and
   the whole-file MD5 gates every outcome. Mitigation: the floor
   formula is pinned by planner/ledger tests (§7); the staged
   counter is a single subtraction.
2. **Floor too high.** Only lost parallelism. This is the safe
   direction of every error above, including failed captures under
   planner-emitted floors (§3.4).
3. **Accounting-before-physical-drop inversion (ER-4).** Releasing
   then dropping admits a waiter who allocates while the releaser
   still holds the Vec — transient physical use above `G`. The
   code ordering rule (drop, then release, adjacent) plus keeping
   `.take()` scopes tight is the mitigation; reviewers should treat
   any `release_to` before its corresponding scope-end as a defect.
4. **Lock/notify cost.** `release_to` takes the gate mutex and
   `notify_all`s only on an actual shrink (`ledger.rs:390-393`);
   calls with an unchanged floor return before locking. Per-chunk
   calls are therefore O(chunks) worst-case lock acquisitions
   against O(file bytes) of I/O — negligible, and no batching
   machinery is warranted. (If a future consumer releases per
   *page* at high frequency, the no-op-when-unchanged property is
   what keeps it cheap; keep that property in phase 0.)
5. **Exact-peak test nondeterminism.** Any multi-job exact-peak
   assertion can become timing-dependent once a waiter can be
   admitted mid-attempt. §7 dispositions every existing pin;
   the rule for new tests is bounds (`<= G`, `>=` own admission
   charge) unless a geometry argument like §1 correction 2 makes
   an exact value deterministic.
6. **Multi-permit-per-job circular wait.** Two permits held
   simultaneously by jobs acquiring in different orders can wait
   on each other forever (front-of-queue growth). Forbidden by
   ER-1 (one aggregate permit per attempt). The one place pressure
   exists — memory slice + RAM journal in Path C — is sub-decision
   O4, to be settled there with a fixed acquisition order if it
   must exist at all.
7. **Panic/drop safety.** Permit `Drop` releases the remainder
   (`ledger.rs:398-410`), zero-byte drops take no lock. Declaration
   order in `attempt_inplace_inner` (permit before capture
   buffers) and the `Patch`-owned banded state ensure physical
   buffers drop before the permit flushes on unwind (§3.3).
8. **Patch-phase cancellation mapping.** A cancelled acquire in a
   future patch prologue must not fall back to chunk writers (the
   run is stopping; chunk wire against a tripped/stopped run is
   wrong — the same reasoning as `PatchOutcome::CeilingStop`,
   `patch.rs:652-656`). Phase 3 maps it to the Stopped outcome (O2).

## 7. Test plan

Phase 0 (ledger, `app/report/src/ledger.rs` tests): renamed
stepwise-admission test; `release(n)` decrement/saturate/
never-increase; peak invariant across releases; zero-permit
release no-op. Existing suites for both `settle` meanings compile
unchanged except the renamed permit test.

Phase 1–2 (machinery, `tests/repair_machinery.rs`) — disposition of
every exact-peak pin at HEAD:

| test | pin | disposition |
|---|---|---|
| `a_job_over_the_pool_waits_and_keeps_its_tier` (`:1128-1156`) | peak == 128 at G=200, jobs=2 | **Rework.** After the holder's first chunk write it frees 64; the waiter needs 128 ≤ 200−64, so admission mid-attempt is legitimate and peak ∈ {128, 192} by timing. Assert `128 <= peak <= 200` (lower bound is deterministic: first admission charges 128) + all outcome assertions unchanged (both staged, tier kept, no downloads). |
| `a_wait_never_changes_the_rung` (`:1207-1238`) | solo peak 128; pair peak 128 at G=128 | **Survives unchanged.** Waiter needs 128 > 64 freed after chunk 1, so it is admitted only at floor 0 (or drop-before-verify), when the holder holds 0. Add a comment pinning this geometry so a future fixture change revisits it. |
| `a_stopped_run_cancels_waiters_before_any_write` (`:1250-1289`) | exactly one untouched target | **Survives unchanged** by the same geometry (128 needed vs 64 freed, §1 correction 2). The promptness property (waiter cancels, run exits) is unaffected. |
| `the_per_job_cap_decides_banding_before_any_pool_wait` (`:1164-1201`) | peak == 64 | **Survives.** Single job: peak is the admission-time charge (`planned_peak` 64); the precaptured chunk is held until the final band anyway. |
| `both_tiers_produce_the_same_file_in_three_runs` (`:963+`) | peaks 64 / 0 / 0 | **Survive** (admission charges unchanged). |
| Swept-cap banded cells (`:1666-1842`) and balanced peak (`:1784-1810`) | exact peaks 0/64/256, 192 | **Survive.** `run_at_cap` is single-file/single-job (`:1577-1586`): peak == admission charge == `planned_peak`, which phase 2 does not change. |
| `<= cap` / `<= G` bounds (`:1354,1451,1613,1991,2033`) | inequalities | **Survive** (pool invariant). |

Phase 2 (planner, `src/repair/reuse.rs` tests): floor tables for
the §3.4 worked pins (swap pair `[4,0]` at cap 4; uniform shift
`[4,4,0]` at cap 8); property assertions over existing fixtures —
floors non-increasing in write order, last floor 0, every
`floor_after_chunk[k] >= suffix_peak_after(its band)`, B=0 floors
all zero, and `planned_peak` values unchanged everywhere they are
already pinned (`reuse.rs:1092,1114,1135,1239,1306`).

Phase 3–4: inherited from the consumers' own plans (§4) plus the
bounds/pre-check pins listed there. New multi-job admission tests
must use bounds assertions only (§6 risk 5).

## 8. Docs / help / fixture updates

Touched when the corresponding phase ships (not by this plan):

| file | change |
|---|---|
| `app/report/src/ledger.rs` | `RamPermit` docs: `release_to`/`release` semantics, ER-2 finality, ER-3 floor contract (phase 0). |
| `src/repair/file/inplace.rs` | v1 comments (`:198-205,234-237`) replaced by the release schedules (§3.3/§3.4). |
| `docs/girpr/repair-chunk-spec.md` | Tier table RAM column (`:228-229`) and banded paragraph (`:337-345`): planned peak/payload are *admission* charges, released to the floor as chunks land; B=0 unchanged. |
| `docs/girpr/scope-limitations.md` | RAM paragraph (`:458-473`): a running job may release provably-dead bytes mid-attempt; the wait still never demotes; peak semantics unchanged. |
| `src/cli.rs` + `tests/fixtures/help_long.txt` | Help (`:277-296`): global flag "released by jobs that finish" → also by running jobs releasing dead bytes; the job-flag serialisation note (`:292-294`) may be softened (early release mitigates, does not remove, serialisation — do not overpromise). Regenerate the fixture per `tests/cli_contract.rs:229`. |
| `docs/girpr/rust-implementation.md` | RAM paragraph (`:148-160`): staged payload is released chunk-by-chunk as writes land. |

Explicitly **unchanged**:

- `docs/girpr/machine-contracts.md` peak definition
  (`peak_mem_budget_bytes=` "the peak RAM held at once", `:70-72`;
  emission `execute.rs:1315-1317`): still exact under early release.
- No `SUMMARY`/`PLAN` key, flag, or vocabulary changes in any phase.
- No fast-resume fingerprint / `CONFIG_REVISION` change: the RAM
  budget *values* are already environmental (`src/repair/session/identity.rs:419-422`,
  pinned by `fingerprint_ignores_environmental_fields`), and release
  timing changes how a file is repaired, never what the verified
  install becomes (`docs/girpr/fast-resume.md:119-120`).
- The two sibling TEMP docs are not edited by this plan. Cross-ref
  notes for their owners: TEMP-bundle DEC-03/04/05 wording is
  unaffected (decision 7 — caps do not relax because duration
  shrinks); TEMP-hdiff D9's "peak charge `64 MiB × jobs`" remains a
  correct *peak* statement under early release (duration shrinks,
  peak does not). One clarification worth folding into D9 when it
  is next revised: a RAM-journal copy is charged to the RAM pool,
  not the write ceiling; the write-ceiling charge applies to disk
  journal bytes (cf. TEMP-hdiff §4C).

## 9. Decision table

Status key: `SETTLED` = user decision recorded; `OPEN` = needs a
choice, recommendation given.

| # | Decision | Choice / recommendation | Status |
|---|---|---|---|
| 1 | Rename `RamPermit::settle` → `release_to` (+ `release(n)` convenience), with the chunk phase (phase 0+1) | **Yes.** `settle` collides conceptually with `Meter::settle` / verified-ceiling settles (`ledger.rs:277,571,660`); the permit method is a hold reduction, not a verified-ceiling commit. | **SETTLED** |
| 2 | Release granularity: band-boundary-only vs per-chunk with suffix-floor counters | **Per-chunk with suffix-floor counters** (§3.3 running counter; §3.4 planner floors). Band-boundary-only was the simpler fallback and remains available if per-chunk proves contentious (§5). | **SETTLED** |
| 3 | Floor derivation source: executor-derived vs planner-emitted suffix peaks/hold-curve | **Recommended pick: planner-emitted for banded** (`release_floor_after`, phase 2); executor-derived for staged (no planner exists). Evaluated in §3.4 — single hold-curve owner, pure testability, small churn (two construction sites); executor derivation's failure-path exactness buys little against its silent-drift risk. Planner API change is allowed for this. | **SETTLED as to method** (evaluate per §3.4 criteria at phase-2 implementation, then confirm the pick; not pre-committed blindly) |
| 4 | Drop permit (and staged captures) before `verify_and_retry` | **Yes** (ER-7). Verify/redo streams and downloads today (`verify.rs:57-68`); this forecloses a hypothetical staged-reuse-on-redo optimisation that does not exist. | **SETTLED** |
| 5 | Future patch progress seam | **S2** (library progress callback in hdiffpatch `apply()`) if B1 lands before the stepper; **S3** (stepper consume events) if in-place lands first/together. **Not S1** (paged reader inferring fetched intervals) except as documented fallback. Conditional on bundle DEC-01/DEC-19 sequencing. | **SETTLED** (conditional) |
| 6 | Charge > G guard for future patch consumers | Executor pre-check → chunk fallback (e.g. `slice_len > J_eff`), **not** a new `RamOutcome::TooLarge`. Rationale: `acquire` with `charge > limit` waits forever at the FIFO front (`ledger.rs:451-453`); today impossible by construction (§1 correction 1). | **SETTLED** |
| 7 | Peak caps vs early release | **Unchanged.** Bundle DEC-03/04/05 values and `J_eff` tier semantics do **not** relax because of early release: release shrinks duration, not simultaneous peak. A staged payload over `J_eff` still bands; a slice over the DEC-03/J_eff bound still chunk-falls-back. | **SETTLED** |
| O1 | Banded failure-adjusted floors (recompute after failed precaptures/band captures) vs conservative planner floors | **Conservative planner floors in phase 2** (today's accepted v1 behaviour). Revisit only with workload evidence that failure-path over-retention binds admissions. | OPEN — recommendation: defer |
| O2 | Patch `Cancelled` acquire mapping: reuse `PatchOutcome::CeilingStop` vs new `Stopped` variant | Reuse `CeilingStop` (dispatch already maps it to `Repaired::Stopped`, `mod.rs:910-912`) with a comment widening its meaning to "run stopped". A new variant is cleaner naming but touches the dispatch match and test helpers for no behavioural gain. | OPEN — recommendation: reuse |
| O3 | Permit plumbing into `patch_chunks`/`patch_banded_chunks` (extra `&mut Option<RamPermit>` param vs `Patch` field) | Extra parameter; `Patch.captured` becomes `&mut` regardless. Settle at phase-1 coding time; no design impact. | OPEN — recommendation: parameter |
| O4 | Path C aggregate charge when memory slice + RAM journal coincide; journal/slice page size | One aggregate permit (ER-1) charged at the combined simultaneous peak once both sizes are planner-known; if the slice is disk-resident during planning (charge 0) the journal permit can be acquired after planning with no composition problem. The memory-slice case needs that feature's planning pass to fix composition and page size (candidates: reuse the existing I/O piece size, `src/repair/file/mod.rs:154`). Do not block phases 0–2 on it. | OPEN — deferred to Path C planning |
| O5 | S2 callback shape/granularity (per-section `consumed()` snapshot at cover/literal boundaries) | Design inside phase 3/4 sequencing (decision 5); invariant is only that callbacks report consumption, never that the library touches the pool. | OPEN — by phase |
| O6 | Whole-bundle A in-pool accounting (P10) and eviction-only release | Eviction-only release in v1 if A is ever chosen (phase 5); per-page refcounts deferred with P10/DEC-06. Inherited from the bundle doc, not reopened here. | OPEN — inherited |

## 10. Out of scope / non-consumers

- **Temp chunk writer** (`temp.rs:265-273,278ff`): charges nothing
  today and stays that way. Its `scratch`/`slice_buf` retain
  capacity across chunks; charging them honestly would require
  alloc-per-chunk to model live bytes, which is explicitly out of
  scope. Streamed chunk downloads (decoder buffers, scan buffers,
  manifest buffers) are likewise uncharged today — the budget
  models staged payload, not process RSS, and this plan does not
  widen that model.
- **Manifest fetch permits** (`app/fetch` budget/semaphore permits,
  `src/repair/phases/manifest.rs`): a different budget with a
  different lifetime (permit travels with the decoded body). Not
  consumers of the RAM pool and not touched.
- **Capture-write-release interleaving** as a staged replacement:
  that is the banded planner's algorithm, not an accounting change
  (§5). The planner's banding/cap logic itself (`reuse.rs:314-471`)
  is unchanged except for emitting floors.
- **Staged disk spill, priority/lending admission, per-page
  refcounts for retained bundles**: rejected or deferred per §5 and
  phase 5.
- **Any flag, key, cap, or fingerprint change**: none (§8). In
  particular DEC-03/04/05 values, `J_eff`, and the tier decision
  (`decide_tier`, `inplace.rs:508-514`) are untouched (decision 7).
