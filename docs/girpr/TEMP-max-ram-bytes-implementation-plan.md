# TEMP: execution plan for the RAM budget split

> **TEMP document.** Execution plan for
> `docs/girpr/TEMP-max-ram-bytes-semantics.md` (the design authority; its
> §-references are written `S§n` here). It only sequences the work: five
> tasks, one commit each, each carried out by its own sub-session against
> this checkout, in order. Both TEMP files are deleted once the change is
> green.
>
> Branch `update-mode`, based on `b649de18`. Status: **executing**.

## 0. Ground rules

- The semantics document is the design authority. If this plan and it
  disagree, it wins; report the disagreement instead of improvising.
- One task per session, sequential (`1 → 2 → 3 → 4 → 5`), same checkout:
  later tasks build on the earlier commits. Never two tasks at once.
- Each task ends in exactly one commit with the message this plan gives.
  Do not squash, amend or rebase earlier tasks' commits.
- Every task leaves the workspace compiling
  (`cargo check --workspace --all-targets`) and runs the tests listed for
  it. The final full verification is the lead's review (Section 3).
- Do not touch `docs/archive/`, `reference-projects/`, the semantics
  document, or files outside the task's list except where compiling
  forces it (say so in the report when it does).
- The repository style is load-bearing: comments say *why*, tests are
  named as claims, docs own contracts. Follow the surrounding code.

## 1. Shared design decisions (all tasks follow these)

### 1.1 The gate (`app/report/src/ledger.rs`)

```rust
/// One waiting-admission gate for the run's RAM (S§4.1).
#[derive(Debug, Default)]
pub struct RamGate {
    state: Mutex<RamGateState>,
    cv: Condvar,
}

#[derive(Debug, Default)]
struct RamGateState {
    held: u64,
    peak: u64,
    next_ticket: u64,
    /// FIFO, one entry per waiter. The ticket makes a waiter identifiable for
    /// cancellation; the charge is what it asks for.
    waiters: VecDeque<Waiter>,   // Waiter { ticket: u64, charge: u64 }
}

pub enum RamOutcome<'a> {
    Held(RamPermit<'a>),
    Cancelled,
}

pub struct RamPermit<'a> {
    gate: &'a RamGate,
    bytes: u64,
}

impl RamPermit<'_> {
    /// The bytes this permit currently holds.
    pub fn bytes(&self) -> u64;
    /// Reduce the hold to `bytes` (never increases; no-op otherwise). For a
    /// rung whose declared total overstates what staging actually kept (S§6.2
    /// commit 3). The peak is not lowered: it is the admission-time maximum,
    /// a conservative upper bound.
    pub fn settle(&mut self, bytes: u64);
}

impl Drop for RamPermit<'_> { /* lock, held -= bytes, notify_all */ }
```

`RamGate::acquire(n, limit, cancelled: impl Fn() -> bool)`:

- `n == 0` → `Held` with a zero permit, **no lock, no queue**.
- lock (recover from poisoning with `into_inner`; no panic in `Drop`),
  push a waiter with a fresh ticket, loop:
  - `cancelled()` → remove self by ticket, `notify_all`, return `Cancelled`;
  - front is self and (`limit == u64::MAX` or `n <= limit - held`) → pop,
    `held += n`, `peak = peak.max(held)`, `notify_all`, return `Held`;
  - `cv.wait_timeout(state, 100ms)` then loop (the timeout makes a missed
    wakeup a delay, not a hang).
- The admission test is the exact difference (`n > limit - held` refuses,
  S§R11), never `held + n > limit`; `held <= limit` is an invariant. With
  `limit == u64::MAX` no arithmetic decides admission.
- `notify_all`, not `notify_one`: with a FIFO front a one-wakeup can wake a
  non-front waiter and lose the wakeup for the front.
- `RamGate::wake_all()` notifies; `held()`, `peak()`, `snapshot()` (fresh
  gate, copied held, empty waiters) round it out.

`Summary` keeps `ram_limit: Ceiling`, `ram_bytes` is **removed** (peak moves
into the gate), `ram_reserved` is **removed**, and a `ram_gate: RamGate`
field is added:

- `max_ram_bytes`, `set_ram_limit` unchanged (`--max-ram-bytes`, the global
  pool `G`);
- `ram_peak_bytes()` → the gate's peak;
- `acquire_ram(&self, n) -> RamOutcome<'_>`: reads the limit, calls the
  gate with `cancelled = || self.stopped_by() != StoppedBy::None ||
  self.aborted()`;
- `stop(which)` and `abort()` keep their first-wins stores and then call
  `ram_gate.wake_all()` (S§R9: a wait never outlives a stop);
- `snapshot()` carries the gate snapshot.

### 1.2 Budgets (`src/repair/scope/limits.rs`)

`Limits` gains `mem_budget_bytes: Option<u64>` (`--max-mem-budget-bytes`,
the per-job budget `J`) beside `ram_bytes` (`--max-ram-bytes`, now the
global pool `G`). `is_active` covers both. New:

```rust
/// S§R6: the per-job cap a rung is compared against.
/// J_eff = min(J or ∞, G if G is set); both unset ⇒ None (∞).
pub fn effective_mem_budget_bytes(&self) -> Option<u64>
```

Both flags are `Option<u64>`; absent = unlimited. `G = 0` implies
`J_eff = 0` (S§R7).

`src/config.rs`: `ram_budget()` stays the global pool; add
`mem_budget()` returning the effective per-job cap.

P3 (`J` explicit and `> G`): clamp happens in `effective_mem_budget_bytes`
(the `min`), and **one startup warning** is emitted where the limits are
resolved (`Args::into_ctx`, beside the `--jobs` warning), never per file.

### 1.3 Tier decision (`src/repair/file/inplace.rs`)

`choose_tier` becomes the pure

```rust
/// S§R2: the rung is a function of the file's own payload and J_eff alone.
fn decide_tier(payload: u64, cap: Option<u64>) -> Tier
```

- `Some(0)` → `Ordered` (the "stage nothing" mode, even for a zero
  payload);
- `Some(cap)` with `payload > cap` → `Ordered` (a policy shortage);
- otherwise `Staged` (including `payload == 0` and `cap == None`).

The caller (`attempt_inplace_inner`) keeps the existing `tracing::info!`
and `diagnostics::record_ram_shortage()` **only** for the shortage case
(not for the `Some(0)` mode), then, when the tier is `Staged` and
`payload > 0`, acquires the gate permit **before** `stage_sources`. A
`RamOutcome::Cancelled` returns an error naming the cancellation (the
retry loop's existing branches turn it into the stopped path or the
fail-fast fatal path; nothing was written). After `stage_sources`, the
permit settles to the captured total (sum of captured `Vec` lengths), so
the hold equals the bytes actually held (S§R3). The permit lives until the
attempt ends.

`RamReservation` is deleted. `src/repair/execute.rs` keeps
`summary.set_ram_limit(ctx.limits.ram_bytes)` (the pool) and gates
`SUMMARY ram_bytes=` on either flag (S§5.3, S§R10). `src/repair/jobs.rs`
logs both budgets.

### 1.4 Fingerprint (P6, S§5.4)

Neither RAM flag is recorded. `max_ram_bytes` is removed from
`Fingerprint`, its `differences` list and every literal; the new flag is
not added. `CONFIG_REVISION` becomes `3`. Both flags leave the `--resume`
conflict list and become environmental (settable beside `--resume`, like
`--jobs`).

## 2. Tasks

### Task 1 ─ commit 1: `report: RAM gate with waiting admission`

Scope: `app/report/` only.

1. Implement the gate and the `Summary` changes of Section 1.1
   (`app/report/src/ledger.rs`, `app/report/src/summary.rs`).
2. Migrate the existing RAM tests in `ledger.rs` (the reservation tests
   around lines 937-1025) to the gate: inclusive boundary, zero charge,
   unlimited pool, exact peak, concurrent holds never exceed the limit,
   oversized release impossible by construction (`Permit` owns the bytes,
   so a saturating refund warning disappears with the old API).
3. New unit tests (names are claims):
   - `waiters_are_admitted_in_order` — three threads, charges that fit
     together only after releases; strict FIFO, including a later smaller
     charge not overtaking the front.
   - `a_charge_blocks_until_enough_is_released`
   - `a_zero_charge_takes_no_permit_worth_of_pool` (zero charge succeeds
     at limit 0 and does not move the peak)
   - `the_peak_is_the_held_total_not_the_sum_of_peaks`
   - `a_stopped_summary_cancels_a_waiter` (thread waits, `stop(...)`
     wakes it, it returns `Cancelled`, nothing held)
   - `an_aborted_summary_cancels_a_waiter`
   - `no_wakeup_is_lost_under_threads` (Barrier; every acquire eventually
     returns, held ≤ limit throughout)
   - `a_hostile_charge_cannot_overflow_the_admission_test` (finite `G`,
     held near `G`: the exact-difference test decides; `G = ∞`: a huge
     charge is admitted immediately)
   - `a_settled_permit_gives_the_unused_bytes_back` (settle shrinks held,
     never grows, and a later waiter is admitted with the freed bytes)

Acceptance: `cargo nextest run -p girpr-report` green; `cargo clippy -p
girpr-report --all-targets -- -D warnings`; `cargo fmt --check`. The
workspace still compiles: `src/repair/file/inplace.rs` uses
`reserve_ram_bytes` today, so it must be migrated minimally in this same
commit or the workspace breaks. **Minimal migration only** (keep the old
all-or-nothing tier behavior: read `max_ram_bytes`, acquire, on `Cancelled`
return the stopped error); Task 3 replaces it with the real split.
Alternatively coordinate: if the minimal migration is ugly, migrate the
call site to the gate shape Task 3 will finish. Do not change the tier
rules here.

### Task 2 ─ commit 2: `cli: split the RAM budget flags`

Scope: `src/cli.rs`, `src/config.rs`,
`src/repair/scope/limits.rs`, `src/repair/session/identity.rs`,
`src/repair/execute.rs` (the `ram_bytes=` gating), `app/fast-resume/`,
`app/test-fixtures/src/run_lock.rs`, `tests/fixtures/help_long.txt`.

1. Flags (S§5.1/§5.2): add `--max-mem-budget-bytes <N>` (`max_mem_budget_bytes`)
   and rewrite `--max-ram-bytes`'s doc comment as the global pool (`G`).
   Use the S§5.2 draft as the starting wording; `--help` owns the final one.
2. `Limits`: the new field, `is_active`, `effective_mem_budget_bytes`
   (Section 1.2). `src/config.rs`: `mem_budget()`.
3. `--resume`: remove `"max_ram_bytes"` from `conflicts_with_all`; do not
   add the new flag. In the `Limits` construction both RAM flags come from
   `self` (they are environmental now), not from the record.
4. P3 warning in `Args::into_ctx` when explicit `J > G`.
5. Fingerprint (Section 1.4): remove the field from `Fingerprint`, its
   `differences` list, the revision doc comment; `CONFIG_REVISION = 3` and
   the pin test; every literal (`app/fast-resume/src/{schema,wire,write,db}.rs`,
   `src/cli.rs`, `src/repair/session/identity.rs`).
6. `src/repair/execute.rs`: gate `SUMMARY ram_bytes=` on either flag.
7. Tests: move `--max-ram-bytes` from `OUTPUT_AFFECTING_FLAGS` to
   `ENVIRONMENTAL_FLAGS` and add `--max-mem-budget-bytes` there; update
   `the_ram_budget_is_none_unless_it_was_asked_for`; the resume test that
   asserted the recorded `ram_bytes` now asserts it is not restored and
   that the flag is accepted beside `--resume`; `recorded_fingerprint()`
   loses the field. `run_lock.rs`'s `VALUE_FLAGS` gains the new flag.
8. Regenerate `tests/fixtures/help_long.txt` from the real render
   (`cargo run -- --help`, `[EXE]` for the executable suffix, LF
   line endings).

Acceptance: `cargo nextest run -p girpr-fast-resume -p girpr` (the cli
unit tests and `tests/cli_contract.rs`, `tests/fast_resume.rs`); clippy and
fmt. The behavior of a repair is unchanged in this commit (the tier still
reads the pool), so no repair test changes.

### Task 3 ─ commit 3: `repair: decide the RAM tier from the per-job cap`

Scope: `src/repair/file/inplace.rs`, `src/repair/jobs.rs`,
`src/repair/execute.rs`, `src/repair/scope/limits.rs` (only if a helper is
missing), `src/repair/diagnostics.rs` (doc wording only if needed).

1. `decide_tier` per Section 1.3; delete `choose_tier`'s `Summary` reads
   and `RamReservation`.
2. Gate acquisition and settle per Section 1.3. A cancelled acquire is an
   error, not a demotion and not a shortage; the retry loop decides the
   outcome.
3. `src/repair/jobs.rs:193`: log both budgets (`ram_budget`, `mem_budget`).
4. Rewrite `the_tier_decision_table_is_pinned` (inplace.rs tests) against
   `decide_tier` without a `Summary`: no cap, `Some(0)` mode, exact
   boundary, one byte short, zero payload under each cap.
5. Keep `staged_payload` saturating (S§R11; `panic-audit` still cares).

Acceptance: `cargo nextest run -p girpr` (the unit tests in
`src/repair/file/inplace.rs`); clippy; fmt. Existing integration tests that
use `--max-ram-bytes 0` still pass (R6/R7 keep their outcome); if one fails
for a real behavioral reason, report it instead of editing the test in this
task (Task 4 owns the migration).

### Task 4 ─ commit 4: `tests: migrate the RAM-tier pins`

Scope: `tests/`, `app/test-fixtures/` if a helper is needed.

Rule: a `--max-ram-bytes 0` that exists to **force ordered** becomes
`--max-mem-budget-bytes 0` when it pins *demotion or mode*, and stays when
it pins *the global-0 compatibility* (S§R7). Keep at least one global-0
case as that pin. The files S§6.2 commit 4 lists:
`tests/repair_machinery.rs` (the `run_lib` mapping gains
`--max-mem-budget-bytes`; lines around 297, 931-996, 1014, 1053, 1075, 1104,
1153, 1195, 1253, 1286, 1314, 1799), `tests/repair_scan.rs` (44-55, 268),
`tests/repair_writer.rs` (348, 452), `tests/repair_offline.rs` (288, 307,
330, 337-341), `tests/cli_contract.rs` (409, 646, 1034, 1575-1583, 1684).

Also:
- Rename the "refused reservation" wording to "per-job shortage" (test
  name and comments).
- `the_three_tiers_produce_the_same_file`: the 16-byte case now pins R6
  (global alone ⇒ `J_eff = G`); say so.
- Add the behaviour tests of S§7 that need a real run:
  `a_job_over_the_pool_waits_and_keeps_its_tier`,
  `the_per_job_cap_decides_the_tier_before_any_wait`,
  `a_wait_never_changes_the_rung`,
  `a_stopped_run_cancels_waiters_before_any_write`,
  `zero_pool_stages_nothing_and_never_waits`.
  Model them on the existing `run_lib`/`Rig` machinery; the pool test
  needs two files whose payloads each fit `G` but not together, `--jobs 2`.
- `SUMMARY ram_bytes=` gating: one case per flag.
- Fast-resume fingerprint round trip: a resume with a different RAM budget
  must not reject the record.

Acceptance: `cargo nextest run` for the touched integration test roots is
green; clippy; fmt.

### Task 5 ─ commit 5: `docs: restate the RAM budget contract`

Scope, exactly S§5.5 plus the fast-resume doc:
`README.md:99`, `docs/girpr/scope-limitations.md:456-461`,
`docs/girpr/machine-contracts.md:69-71`,
`docs/girpr/repair-flow.md:867-869`,
`docs/girpr/repair-chunk-spec.md:226-254`,
`docs/gircap/spec.md:274`, `docs/girpr/rust-implementation.md:148-156`,
`docs/girpr/panic-audit.md:47`, `docs/girpr/fast-resume.md:80-86,101-118`.

What they must say:
- `--max-ram-bytes` is the global pool: a job that cannot charge waits, it
  is never demoted by the wait; `0` admits nothing (zero-RAM path).
- `--max-mem-budget-bytes` is the per-job cap that picks the rung; `0`
  forces the cheapest path; it defaults to the pool when only that is
  given.
- `SUMMARY ram_bytes=` = peak held, emitted when either flag was passed;
  `limited=1` for either.
- fast-resume: `max_ram_bytes` is no longer recorded (not-recorded list,
  with `max_mem_budget_bytes` named there too); revision 3 is explained
  (the removed field shifts the positional layout; revision-2 records are
  discarded once with a warning).
- Do not restate the whole design: these docs own contracts, so update
  their contract statements, not the rationale (the semantics doc has it).

Acceptance: docs only; link/anchor sanity by reading, no test run needed
beyond the usual `cargo doc`-free check. `cargo fmt --check` untouched.

## 3. Review and close-out (lead)

After Task 5:

1. `git log --oneline b649de18..HEAD` shows exactly the five commits, in
   order, plus this plan's commit.
2. Full verification, in this order:
   - `cargo nextest run` (workspace),
   - `cargo clippy --all-targets -- -D warnings`,
   - `cargo fmt --check`.
3. Re-read the diff against the semantics document's R1-R12: each rule is
   either implemented or explicitly deferred there (patch ladder P9/P10 are
   deferred; no rule may be silently skipped).
4. If green: delete `docs/girpr/TEMP-max-ram-bytes-semantics.md` and this
   file, commit `docs(max-ram): drop the implemented TEMP documents`.
   If not green: fix before deleting; both files stay until it is.
