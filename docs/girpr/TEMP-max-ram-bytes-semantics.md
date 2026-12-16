# TEMP: split `--max-ram-bytes` into a per-job memory budget and a waiting global pool

> **TEMP document.** Plan for a change to the RAM budget, no code
> changed yet. It replaces the earlier semantics evaluation at this
> path (the user has chosen the direction: one cap decides the tier,
> one cap only throttles). The evidence that motivated it stays in
> `docs/archive/hdiffpatch-live/max-ram/RESULTS.md` +
> `max-ram-stats.json` (three pairs, 3,829 cases); §9 quotes the
> numbers that still matter for choosing cap values.
>
> Written against branch `update-mode` at `0111bc1b` by direct
> reads. Status: **all decisions settled (P1–P10, §10)**; the rules
> in §2 are the agreed design and this document is ready to drive
> the implementation.

## 1. Why the one-knob model is being replaced

Today `--max-ram-bytes` is a single global-concurrent pool with an
all-or-nothing reservation: a file that cannot reserve *right now*
is silently demoted from the RAM-staged tier to the ordered tier
(`src/repair/file/inplace.rs:390-423`, `app/report/src/ledger.rs:496-552`).
One flag therefore answers two different questions at once:

- **policy** — may this file afford to stage its moving bytes?
- **admission** — is there pool space at this instant?

Because admission depends on *other files' timing*, the tier a file
gets is not a function of that file: the same file stages alone and
demotes under concurrency. And every future RAM consumer (patch
slices, in-place journals) would join the same refusal path, so the
demotion ladder would grow one ambiguous rung per consumer.

Measured consequences (worthy HDIFF13 set, jobs-4 plan-order
windows, `max-ram-stats.json` `window_fit`): at a 64 MiB pool only
63–74% of windows fit the chunk staged payload, and at 128 MiB
77–91% — so with one knob, a 128 MiB flag demotes a large minority of
files for reasons unrelated to their own size. At the same values,
the slice+journal charge fits 73–99% of windows.

The split keeps both questions but gives each its own answer:

| knob | question | effect of shortage |
|---|---|---|
| per-job memory budget, `--max-mem-budget-bytes` (new) | may *this* file afford rung *R*? | demote to the next rung |
| global pool, `--max-ram-bytes` (redefined) | may another job hold these bytes now? | **wait**, then proceed |

A job's tier is therefore decided before it ever touches the pool,
by its own payload and the per-job budget alone. The pool only
delays the start of the hold; it never changes what the hold is.

## 2. The model (normative rules)

Definitions: a **job** is one file attempt (today `repair_one_file`
for one planned file; later one patch/chunk attempt). Its **held
memory** is the sum of the RAM allocations that attempt holds
*simultaneously* (staged payload, in-memory patch slice, RAM journal
+ its interval table, …). `J` is the per-job memory budget, `G` the
global pool. The word *buffer* is reserved for actual copy/network/
file buffers, which the per-job flag deliberately does not name.

- **R1 · Two budgets, two jobs.** `J` answers *which rung* (§3);
  `G` answers *when the bytes may be held*. No other input
  influences either (beyond R6's documented default of `J` from
  `G`). `--jobs` influences only how many jobs can be in flight,
  hence how often `G` is contended.
- **R2 · Tier is a pure function.** The rung is the best one in the
  file's ladder whose simultaneous RAM is `≤ J` (§3). It is
  evaluated once per attempt from file facts; waiting never
  re-evaluates it and never demotes.
- **R3 · Charge the actual size.** A job holds exactly the bytes its
  chosen rung allocates, never `J` and never a worst-case bound it
  does not reach. A 20 MiB payload under a 64 MiB cap charges
  20 MiB, so other jobs can use the rest.
- **R4 · Global admission waits.** If the charge does not fit the
  pool's free bytes (R11's exact test), the job
  waits in FIFO order until it does, then holds it. It is
  not demoted, not failed, and not counted as a shortage.
- **R5 · One permit per job.** At most one RAM permit per attempt,
  acquired before any chargeable allocation and released on drop at
  attempt end (or earlier). A job never waits while holding a
  permit. A rung needing several allocations reserves their total
  once.
- **R6 · Effective per-job cap.** `J_eff = min(explicit J or ∞,
  G if G is set)`. Both unset ⇒ `J_eff = ∞`, `G = ∞`. So a job's
  charge can always fit an eventually-free pool (R4 can terminate),
  and `--max-ram-bytes N` alone keeps today's demotion threshold
  `N`.
- **R7 · Zero.** `J_eff = 0` ⇒ only the zero-RAM rung (today's
  `--max-ram-bytes 0` "stage nothing" mode). `G = 0` implies
  `J_eff = 0` by R6, so no job ever requests a charge it would
  wait for forever.
- **R8 · No refusal.** Neither budget refuses a run or a file; every
  ladder ends in a zero-RAM rung. Exit codes and `stopped=` are
  unchanged (RAM never stops a run).
- **R9 · Cancellation.** A waiter re-checks the run's stop/abort
  flags; when one is set it gives up the wait and the attempt takes
  the existing stopped path *before any write*. A wait is never
  allowed to outlive a ceiling stop or `--fail-fast`.
- **R10 · Reporting.** `SUMMARY ram_bytes=` keeps its meaning: the
  peak bytes held at once. It is emitted iff either flag was
  passed; `limited=1` iff either. No new `SUMMARY` keys.
- **R11 · Saturation and hostile sizes.** Server-controlled sizes
  saturate as today. With a finite `G` the admission test is
  `charge > G - held` (exact for `held ≤ G`), never
  `held + charge > G`, so a near-`u64::MAX` pair of figures cannot
  overflow into a false wait or a false pass. `G = ∞` admits without
  any arithmetic (a saturating charge must never wait on a pool that
  has no limit).
- **R12 · New buffers must declare themselves.** Any future buffer
  that scales with file/slice/journal size charges the gate or is
  documented as uncharged with its hard bound (today: 512 KiB copy
  pieces, 64 KiB apply buffer, download-window piece buffers).

Invariants that follow: (a) a job waits only because of *other*
jobs, never because of its own size (R6); (b) `held ≤ G` always;
(c) the peak reported by R10 is the peak of actual holds, so it is
comparable across runs with different `--jobs`.

## 3. Tier selection: the ladder

The tier decision is a small pure function of the job's rung RAM
figures and `J_eff`; it does not touch the ledger, the pool or the
`Summary`. Each rung lists what it holds simultaneously.

### 3.1 Chunk repair (implemented now)

| rung | RAM held | chosen when |
|---|---|---|
| **Staged** | `payload` = Σ declared uncompressed sizes of bad chunks with an intact same-file source (`staged_payload`, `inplace.rs:768-779`) | `J_eff ≠ 0` and (`payload ≤ J_eff` or `J_eff = ∞`); `payload = 0` needs no charge |
| **Ordered** | 0 | otherwise, including always when `J_eff = 0` |

This is today's table with the reservation removed from it. `J_eff = 0`
stays a *mode* ("stage nothing"), exactly as `--max-ram-bytes 0` is
today: even a zero payload takes Ordered. The salvage order
(`reuse.rs`) is unchanged; a shortage of `J` still records the
existing `ram_shortage` diagnostic (it is a policy shortage, not a
pool refusal).

### 3.2 Patch repair (plug-in contract; not implemented in this change)

`slice_in_ram` is the slice's bytes when the attempt holds the slice
in memory (a BST memory tier), and 0 when it reads it from disk (the
staging store) or streams it through a bounded buffer. `journal` is
the threatened-byte union plus 16 B per threatened interval when the
journal lives in RAM (the earlier in-place evaluation's path C).

| rank | rung | RAM held | notes |
|---|---|---|---|
| 1 | patch + RAM journal | `slice_in_ram + journal` | best patch retention |
| 2 | patch + disk journal | `slice_in_ram` | keeps all patch wire; disk + ≤2× journal IO |
| 3 | chunk Staged | `payload` | |
| 4 | chunk Ordered | 0 | |

First rung with RAM `≤ J_eff` wins. Read it as **Patch before
Chunk**: the patch rungs demote internally (RAM journal → disk
journal), and the chunk rungs demote internally (Staged → Ordered).
Patch outranks chunk because the patch wire saving (worthy cohort:
2.4–4.5 GB slice wire vs 9.0–16.8 GB chunk estimates) is the reason
patching exists; the disk journal is the cheapest way to keep it.

P9 deferred the exact rung availability to the patch integration:
which patch rungs exist depends on `--repair-mode` (`auto`/`temp`
allows a disk journal, `inplace` does not). A note is filed in
`TEMP-bundle-streaming-evaluation.md` to revisit it there. The
per-job budget is designed for this ladder now so the integration
does not have to redesign it later.

## 4. The global pool: waiting admission

### 4.1 Shape

One gate per run, shared by every job (it lives beside today's RAM
meter in `Summary`, `app/report/src/ledger.rs`):

```text
GateState { limit: u64,        // u64::MAX = no limit
            held: u64,
            peak: u64,
            waiters: VecDeque<u64> }   // charge sizes, FIFO
```

- `acquire(n)`:
  - `n == 0` → a zero permit, no lock.
  - lock; push `n` on `waiters`; loop:
    - if a stop/abort flag is set → remove self, notify, return
      `Cancelled`;
    - if `limit == u64::MAX` (no limit, R11) → admit immediately;
    - if self is the front and `n <= limit - held` → pop, `held += n`,
      `peak = max(peak, held)`, notify, return `Held(Permit)`;
    - wait on the condvar (with a bounded `wait_timeout` so a stop
      is noticed even if the notifier is missed).
- `Permit` drop: lock; `held -= n`; notify; the next front re-checks.
- `stop()` / `abort()` notify the condvar so R9 is prompt.

Fairness is strict FIFO: a waiter is admitted in arrival order, so
no job starves behind a stream of smaller ones. The price is
head-of-line blocking (a large front waiter idles the pool while
smaller later jobs could fit); with in-flight jobs bounded by
`--jobs` this is a throughput nuance, not a correctness one (P4).

### 4.2 Why it cannot deadlock

1. A permit is acquired before chargeable work and released by
   `Drop` at attempt end (R5).
2. No job waits while holding a permit.
3. At most `--jobs` attempts are in flight, each on its own blocking
   thread (§6.1); holders keep running while waiters sleep.
4. Every holder eventually reaches attempt end (I/O has the existing
   deadlines/retries; a ceiling stop unwinds and drops the permit)
   and releases.
5. The FIFO front needs `n ≤ G` (R6/R7), so once enough holders
   release it is admitted.

So every `acquire` terminates. The one assumption is (4): a holder
stuck forever in an un-interruptible syscall would stall the pool;
that is a pre-existing property of `--jobs` blocking threads, not a
new one, and the process has no way to make progress on that file
anyway.

### 4.3 What waiting does not do

- It does not change the rung (R2) or the salvage order.
- It does not count as a shortage and does not move `ram_shortage`.
- It does not stop the run, trip a ceiling, or change exit codes.
- It does not reduce `--jobs` parallelism below the number of jobs
  that can hold; a waiting job keeps its unit slot (accepted: "all
  jobs finish eventually").

## 5. Flag surface and contracts

### 5.1 Flags

| flag | field | meaning |
|---|---|---|
| `--max-ram-bytes <N>` (existing) | `max_ram_bytes` | global pool `G`; a job that cannot charge waits |
| `--max-mem-budget-bytes <N>` (new, P1) | `max_mem_budget_bytes` | per-job memory budget `J`; a file whose rung needs more demotes |

Both are `Option<u64>`; absent = unlimited. Both count for
`limited=1` (`Limits::is_active`, `src/repair/scope/limits.rs:90-100`).
P1 chose `--max-mem-budget-bytes` over `--max-job-buffer-bytes`
deliberately: it describes an optional performance budget, and
"buffer" would be mistaken for a copy/network/file buffer.

### 5.2 Help text (draft)

```text
--max-ram-bytes <N>
    Cap the RAM all in-flight jobs may hold at once. A job that cannot
    charge its buffer waits until enough of it is released by jobs that
    finish; it is never demoted by this wait. 0 admits nothing, so every
    job takes its zero-RAM path.

--max-mem-budget-bytes <N>
    Cap the RAM one job may hold while repairing one file. A file whose
    preferred path needs more is repaired by the next cheaper path
    instead (e.g. ordered instead of staged writes). 0 forces the
    cheapest path. Defaults to --max-ram-bytes when that is given.
```

`--help` owns the exact wording and default annotation; the fixture
`tests/fixtures/help_long.txt` is regenerated with it.

### 5.3 `SUMMARY`

- `ram_bytes=` unchanged in meaning (peak held), emitted iff
  `max_ram_bytes.is_some() || max_mem_budget_bytes.is_some()`
  (`src/repair/execute.rs:1313-1314` updated).
- `limited=1` follows `Limits::is_active` (new flag added).
- No new keys: the wait is not an event, and demotions keep the
  existing internal diagnostics (DEC-10 parity of the bundle
  evaluation carries over).

### 5.4 Fast-resume fingerprint (P6: fix, do not extend)

**Neither RAM budget is recorded.** `max_ram_bytes` is *removed* from
`Fingerprint` (`app/fast-resume/src/schema.rs:157-193`) and from
`Fingerprint::differences`, and `--max-mem-budget-bytes` is not
added. Ruling: these flags change *how* a file is repaired, never
what the install becomes, so they are environmental like `--jobs` or
`--chunk-window`, and recording them was the wrong implementation in
the first place.

`CONFIG_REVISION` goes `2 → 3` because the fingerprint's field set
changes (a removed field shifts the positional `postcard` layout);
the revision is stored in meta and checked before the fingerprint
row is decoded (`app/fast-resume/src/db.rs:256-269`), so revision-2
records are discarded once, with the documented warning. The
`--resume` conflict entries for the RAM flags are removed with the
fingerprint entries (`src/cli.rs:134-163`): a flag that changes no
output is settable under `--resume` exactly like `--jobs`.

Files to update: `app/fast-resume/src/schema.rs` (field, differences
list, revision doc comment and the revision pin test),
`app/fast-resume/src/wire.rs` and `src/write.rs`/`src/db.rs`
fingerprint literals, `src/repair/session/identity.rs:40-60,360-400`,
and `docs/girpr/fast-resume.md:80-86,101-118` (move `max_ram_bytes`
to the not-recorded list, name `max_mem_budget_bytes` there too,
explain revision 3).

### 5.5 Other contract docs

`README.md:99`, `docs/girpr/scope-limitations.md:456-461`,
`docs/girpr/machine-contracts.md:69-71`,
`docs/girpr/repair-flow.md:867-869`,
`docs/girpr/repair-chunk-spec.md:226-254`,
`docs/gircap/spec.md:274`, `docs/girpr/rust-implementation.md:148-156`,
`docs/girpr/panic-audit.md:47` (the saturating payload still matters).

## 6. Implementation plan

### 6.1 Where the wait happens

Repair units run on blocking-pool threads:
`jobs.rs:279-295` dispatches each unit with
`girpr_async_join::spawn_blocking_with(setup, move || handle.block_on(fut))`,
bounded to `--jobs` in flight. A blocking condvar wait inside
`attempt_inplace_inner` therefore parks one dedicated thread per
waiting job; holders keep their own threads and finish. That is why
the gate can be a plain `Mutex + Condvar` (std only) instead of
pulling an async primitive into `app/report`. If a future wait site
runs on a runtime worker, it must move the wait into
`spawn_blocking` or the gate grows an async form (P5).

### 6.2 Ordered commits

1. **`report: RAM gate with waiting admission`**
   `app/report/src/ledger.rs`: replace `reserve_ram_bytes`/
   `release_ram_bytes` with the §4 gate (`RamGate`, `Permit`,
   `RamOutcome::{Held, Cancelled}`); keep `set_ram_limit`,
   `max_ram_bytes`, `ram_peak_bytes`. Migrate the ledger unit tests
   (`ledger.rs:945-1011`) and `app/report/src/tests.rs` Summary
   literals to the new fields. New tests: FIFO order, block-until-fit,
   zero charge, exact peak, cancellation, no lost wakeup under
   threads.
2. **`cli: split the RAM budget flags`**
   `src/cli.rs`: add `max_mem_budget_bytes`, keep `max_ram_bytes`,
   and **remove both from the `--resume` conflict list** (P6);
   `src/repair/scope/limits.rs`: new field + `is_active` +
   `effective_mem_budget_bytes()` (R6);
   `src/config.rs:448-457`: `ram_budget()` stays the global, add
   `mem_budget()`; `src/repair/session/identity.rs` and
   `app/fast-resume`: **drop `max_ram_bytes` from the fingerprint,
   do not add the new flag, `CONFIG_REVISION = 3`** (§5.4);
   cli contract tests + help fixture.
3. **`repair: decide the RAM tier from the per-job cap`**
   `src/repair/file/inplace.rs`: `choose_tier` becomes pure
   `decide_tier(payload, cap) -> Tier` (no `Summary`, no
   reservation); `attempt_inplace_inner` acquires the gate after the
   decision and holds the permit for the attempt; `RamReservation`
   is replaced by the gate permit; a `Cancelled` acquire returns the
   existing stopped outcome. After `stage_sources`, settle the permit
   down to the captured total (the declared sum can overstate when a
   source fails its read/hash gate) so R3 holds at both ends.
   Rewrite the tier table test (`inplace.rs:1237-1271`) without a
   `Summary`.
   `src/repair/execute.rs:1203-1210` keeps installing the global
   limit; `src/repair/jobs.rs:193` logs both budgets.
4. **`tests: migrate the RAM-tier pins`**
   The `--max-ram-bytes 0` uses that exist to force ordered (they
   keep working under R6, but now mean "global 0"): switch the ones
   about demotion to `--max-mem-budget-bytes 0`, keep at least one
   global-0 case as the compatibility pin. Files:
   `tests/repair_machinery.rs:297-298,949-993,1014,1053,1075,1104,1153,1195,1253,1286,1314,1799`,
   `tests/repair_scan.rs:44-55,268`,
   `tests/repair_writer.rs:348,452`,
   `tests/repair_offline.rs:288,307,330,337-341`,
   `tests/cli_contract.rs:409,646,1034,1575-1583,1684`.
   Add the new waiting tests (§7).
5. **`docs: restate the RAM budget contract`** (§5.5).

Estimated 5 commits, no change outside `app/report`, `app/fast-resume`,
`src/cli.rs`, `src/config.rs`, `src/repair/*`, tests and docs.

## 7. Test plan

New behaviour tests (names are claims):

| test | asserts |
|---|---|
| `a_job_over_the_pool_waits_and_keeps_its_tier` | two files, each payload ≤ `G` but sum > `G`, `--jobs 2`: both end Staged (no `ram_shortage`, full reuse), `ram_bytes=` peak ≤ `G` |
| `the_per_job_cap_decides_the_tier_before_any_wait` | with `J < G`, a payload in `(J, G]` demotes even while the pool is empty |
| `a_wait_never_changes_the_rung` | the waiter's staged capture / reuse count equals the solo run's |
| `waiters_are_admitted_in_order` | ledger unit test with three threads and a small limit |
| `a_stopped_run_cancels_waiters_before_any_write` | trip `--max-write-bytes` in one job; a waiting job returns stopped promptly and its target is untouched |
| `zero_pool_stages_nothing_and_never_waits` | `--max-ram-bytes 0`: ordered everywhere, completes (R7) |
| `the_peak_is_the_held_total_not_the_sum_of_peaks` | ledger unit test |
| `a_hostile_charge_cannot_overflow_the_admission_test` | finite `G`, `held` near `G`: the exact-difference test decides; with `G = ∞` a huge charge is admitted without waiting (R11) |

Preserved pins: `the_three_tiers_produce_the_same_file`
(its 16-byte case now pins R6: with only the global flag,
`J_eff = G`, so the tier decision alone demotes),
`a_refused_reservation_is_not_the_same_thing_as_staging_nothing`
(rename the "refused reservation" wording to "per-job shortage"),
the ordered-direction tests, `SUMMARY ram_bytes=` gating, the
fast-resume fingerprint round-trip (P6: a resume with a different RAM
budget must not reject the record), and the `--help` contract.

Verification: `cargo nextest run` (workspace), `cargo clippy
--all-targets`, `cargo fmt --check`.

## 8. Migration and compatibility

- `--max-ram-bytes N` keeps demoting above `N` (R6) and now waits
  instead of demoting when concurrent holds exceed `N`. That is the
  requested behaviour change; the flag keeps its spelling.
- `--max-ram-bytes 0` stays "stage nothing" (R7): existing scripts
  keep their outcome.
- The new `--max-mem-budget-bytes` is the explicit per-job knob; the
  old flag alone still works because of R6.
- `--max-ram-bytes` is no longer fingerprinted and no longer conflicts
  with `--resume` (P6, §5.4). Revision-2 records are discarded once
  on upgrade.
- No `config.ini`, `PLAN` or exit-code change.

## 9. Sizing data for cap values (from the archived research)

Worthy HDIFF13 per-file charges, three pairs (7.2→7.3 / 7.1→7.2 /
7.1→7.3), MiB:

| cap | staged payload ≤ cap (files) | slice+journal ≤ cap (files) | jobs-4 windows fitting, staged | jobs-4 windows fitting, slice+journal |
|---|---|---|---|---|
| 16 | 70.8% / 77.1% / 73.2% | 90.7% / 89.6% / 89.0% | — | — |
| 64 | 91.1% / 95.0% / 94.9% | 97.2% / 92.5% / 92.8% | 62.5% / 74.2% / 73.1% | 87.7% / 73.5% / 73.2% |
| 128 | 94.6% / 97.9% / 97.2% | 100% / 94.8% / 94.3% | 77.0% / 90.7% / 86.4% | 98.9% / 78.3% / 78.6% |
| 256 | 98.8% / 98.2% / 98.1% | 100% / 99.5% / 99.6% | 92.9% / 92.5% / 91.3% | 100% / 96.1% / 96.2% |
| 512 | 100% | 100% | 99.8% / 99.7% / 100% | 99.7% / 99.7% / 100% |

Reading: the per-job cap is a per-file knob, so it selects the rung
for the *tail* of files; the global pool is what a concurrent sum
needs. For a 4-job run the measured window sums suggest ~256 MiB as
the smallest round pool that fits the staged payload in ~92% of
windows; as a per-job cap, 64 MiB already demotes only 5–9% of
chunk files and 128 MiB demotes 0–5% of patch+journal files. These
are sizing aids, not defaults (defaults stay "unlimited", §2 R6).

The archived `RESULTS.md` §3 also records the structural finding
that survives this redesign: a nonzero chunk staged payload is
almost always larger than the patch slice+journal charge for the same
file (median payload-positive slice ≈100 B vs payload p50 17–22 MiB),
so a demotion ladder must order rungs by *what they save*, not by
"which needs less RAM" in the abstract. The ladder in §3.2 does.

## 10. Decisions to confirm

| # | Decision | Choice | Status |
|---|---|---|---|
| P1 | Name of the per-job flag | `--max-mem-budget-bytes` — it is an optional performance budget, and "buffer" would be mistaken for a copy/network/file buffer | DECIDED |
| P2 | `J_eff` when only the global flag is given | `J_eff = G` (R6): no unsatisfiable charges, today's threshold preserved | DECIDED |
| P3 | Explicit `J > G` | Clamp to `G` with a startup warning (predictable, no hang) | DECIDED |
| P4 | Waiter discipline | Strict FIFO; head-of-line blocking accepted | DECIDED |
| P5 | Wait primitive | `Mutex + Condvar` in `app/report` (blocking threads, no new dep) | DECIDED |
| P6 | Fingerprinting the RAM flags | **Fix, do not extend:** remove `max_ram_bytes` from the fingerprint, do not add `max_mem_budget_bytes`, drop both `--resume` conflicts, bump `CONFIG_REVISION` to 3. These flags change how a file is repaired, not the output | DECIDED |
| P7 | `ram_bytes=` gating | Either flag | DECIDED |
| P8 | A cancelled wait's outcome | The existing stopped path, no write | DECIDED |
| P9 | Patch ladder order (§3.2) | **Patch before Chunk**; patch demotes internally, chunk demotes internally. Integration deferred: the exact rungs depend on `--repair-mode` (`auto`/`temp` allows a disk journal, `inplace` does not) — revisit note filed in `TEMP-bundle-streaming-evaluation.md` | DEFERRED |
| P10 | Retained memory (BST) in this pool | Later integration; retention charges the pool, evictable entries may release under waiter pressure. Revisit note filed in `TEMP-bundle-streaming-evaluation.md` | DEFERRED |

## 11. Risks and limitations

- **Long waits serialize a window.** A job holding a large permit for a
  slow file delays up to `--jobs − 1` others. Accepted by the user;
  P4's FIFO makes the delay bounded and order-independent of sizes,
  and R9 keeps a stop prompt.
- **Retained memory could starve transients.** If BST retention holds
  pool bytes for a whole run, waiting jobs can be delayed a long time.
  Not part of this change; P10 records the eviction question.
- **Blocking waits depend on the blocking-thread model** (§6.1). A
  future async caller must not wait on a runtime worker (P5).
- **Per-job cap is per attempt, not per file across retries.** A retry
  re-decides and re-acquires; the peak can be reached by different
  attempts.
- **Damaged installs are unmeasured** in the archived research; the
  ladder's zero rung keeps them correct, and the per-job cap keeps
  their tier predictable, but the cap values in §9 come from pristine
  populations.
- **One pair family** (`hk4e_global`, `game`): other regions and
  manifests may shift the distributions, not the rules.

## Appendix A · Worked examples

Assume `J = 64 MiB`, `G = 150 MiB`, four jobs in flight (a, b, d
start; e and f arrive while they run):

| file | payload | rung | charge | admission |
|---|---|---|---|---|
| a | 20 MiB | Staged | 20 | immediate (held 0 → 20) |
| b | 50 MiB | Staged | 50 | immediate (20 → 70) |
| c | 90 MiB | Ordered (90 > 64) | 0 | none |
| d | 60 MiB | Staged | 60 | immediate (70 → 130) |
| e | 60 MiB | Staged | 60 | waits (130 + 60 > 150) until a or b drops |
| f | 16 MiB | Staged | 16 | waits behind e (FIFO) even though 130 + 16 would fit now |

No file is ever demoted by admission: c was demoted by its own
payload, e and f keep Staged while waiting. f also shows the FIFO
price: a later smaller charge does not overtake e.

## Appendix B · What changes from the superseded one-knob model

| aspect | before | after |
|---|---|---|
| tier input | payload vs remaining pool (timing-dependent) | payload vs `J` (pure) |
| pool shortage | demote now | wait FIFO |
| charge | payload, all-or-nothing | payload, all-or-nothing after wait |
| `0` | stage nothing | `J_eff = 0` ⇒ stage nothing (unchanged) |
| peak | ≤ limit, lowered by demotions | ≤ limit, reached by waiting |
| future consumers | each adds a demotion rung | each adds a rung to `J`'s ladder; pool unchanged |
