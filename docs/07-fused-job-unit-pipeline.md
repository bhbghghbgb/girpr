# Research / findings / plan — one fused job-unit pipeline

**Status: design research, not a contract.** This document records what the current code
does, the ordering constraints that are genuinely load-bearing, and the approach judged
best for fusing the work phases into one job-unit pipeline. The plan in §5–§6 is a
*direction*, not a specification to follow literally: the implementor is free to rename,
split, merge, reorder or skip the proposed steps and modules whenever a better local
structure presents itself. What must survive is the behavior listed in §7 and the
contracts named there. `README.md` stays the authority for flags, defaults, exit codes,
`SUMMARY` keys and operator gates; `docs/02-repair-chunk-spec.md` stays the authority for
the repair algorithm; `REPAIR_FLOW.md` is a derived visual index and must be updated to
match whatever is actually implemented.

No line numbers are published here: they drift with every edit. Find a node by the path
and symbol named on it, exactly as in `REPAIR_FLOW.md` → "Locating a node".

---

## 0. Goal and finding in one paragraph

The goal is to replace today's stand-alone global phases — the optional whole-plan
`--scan`, the verify-only `--check-only` phase, the persistent full-file pass, the base
repair loop and its duplicated per-file verification — with a single pipeline whose unit
of work does **verify → repair → reverify**, so that disk-bound verification and
network-bound downloads overlap across units. Research finds that the desired unit
**already exists twice**: `repair::file::repair_one_file` (base file) and
`repair::persistent_exec::download_one` (persistent asset) are each a complete
verify → repair → reverify unit. The serialization is not inside the writers; it is in
`repair::mod::execute_phase`, which awaits one whole pass before starting the next. The
best coherent approach is therefore to fuse at the **scheduler** level, not the algorithm
level: one flat heterogeneous work list, one bounded `--jobs` window, one progress ticker
and one counter fold. Keep the plan half (including `--scan`) and keep a single commit
barrier after all units pass; those two global stages have real dependencies.

---

## 1. As-is architecture (evidence)

### 1.1 Coordinator — `src/repair/mod.rs`

`run` owns `Summary` and the session; `plan_phase` decides everything without writing;
`execute_phase` carries it out. The execute-half order is:

```
prepare_install → acquire_lock → write_explicit_audio → run_stale_sweep
→ persistent_exec::relocate_stranded_av → run_purge_before
→ [check_only: run_check_only → check::verify_plan + check::verify_persistent; return 0/4]
→ [purge_only: run_purge_only → post::run; return]
→ persistent_exec::repair(...).await     ← its own join_indices(jobs) window
→ run_repair → file::repair_all(...).await ← its own join_iter(jobs) window
→ apply_run_flags / failed_file_outranks_limit
→ run_post → post::run (audio move → purge-after → mirrors → markers → config.ini LAST)
→ finish_with_store
```

The seam to remove is the pair of consecutive `.await`s: `Summary` is moved into the
persistent call and returned before the base loop starts. `install_run_limits` is called
twice — once before the persistent path, again at the entry of `run_repair` — which is the
duplicate ceiling wiring a fused executor removes.

`PlanPhase` is the immutable hand-off bag (`game_dir`, `meta`, `http`, `filtered_plan`,
`purge_plan`, `purge_keys`, `scan`, `stale`, `local_map`, `persistent`, `recorder`,
observations). It already shares every value a fused unit would need.

### 1.2 Per-file writers — `src/repair/file/{mod,inplace,temp,mode}.rs`

- `repair_all` wraps `Summary` in `Arc`, builds one shared `FileCtx` (the `local_map` is
  large and must not be cloned per task), starts **one** `ProgressGuard`, and drives
  `join_file_tasks`.
- `join_file_tasks` uses `girpr_async_join::join_iter` with a **lazy** index iterator that
  stops when `summary.aborted()`; each task runs on Tokio's blocking pool via
  `spawn_blocking_with` + `Handle::block_on`, with the tracing dispatcher and
  `DiagnosticsOwner` adopted onto the pool thread. Results arrive in completion order;
  `JoinOutcome::Lost` (panic/cancel) is counted as `files_failed`.
- `file_task` maps `Repaired::{Skipped, Repaired, DryRun, Stopped}` to
  `RecorderOutcome`, folds counters into `Summary`, then calls `note_outcome`.
- `repair_one_file` validates chunk ranges, resolves the path and mode, and loops with
  `MAX_ATTEMPTS` (1 under `--fail-fast`). `Inplace::Unavailable` permanently flips that
  file to `Mode::Temp` without spending an attempt.
- In-place verify chain: `reuse::sources_for` → `scan_ranges` → `open_and_scan` →
  skip on whole-file MD5 match → `plan_bad_chunks` → `trim_dead_tail` →
  `choose_tier`/`stage_sources` → `patch_chunks` → `verify_and_retry` →
  `verify_in_place` → redo only `still_bad` chunks → `read_after_redo` →
  `FinalDigestMismatch` for deterministic inconsistency.
- Temp verify chain: guarded verdict or `open_final_for_check` + `verify_whole_file`;
  `repair_attempt` resumes `{path}_tmp` **by length**, rolls a failed chunk back to its
  offset, and `promote_tmp` gates on a fresh whole-file MD5 before the atomic rename.
- `reusable_verdict` requires all of: a `ScanReport` from the same plan fingerprint,
  matching verdict widths, a `Some(modified)`, an `Ok` stat, exact length, exact mtime,
  and `mtime_predates_scan` (> `COARSE_MTIME_TICK = 2 s`). Fail closed on any uncertainty.
- `window_download_chunks` overlaps up to `CHUNK_FETCH_WINDOW` disjoint chunk downloads
  in the RAM-staged tier with one checked-out file handle per slot; other tiers and the
  temp path stay sequential.

### 1.3 Persistent tier — `src/repair/persistent.rs`, `persistent_exec.rs`, `phases/post.rs`

Plan half: `persistent::query` (dispatcher, keyed by `biz` + `meta.latest`),
`persistent::fetch_manifests`/`parse_manifest` (joined into `fetch_plan_network` under
one `ManifestBudget`), `base_md5_map` (unfiltered), `read_base_hash_source`, and
`persistent::build` → `PersistentState { dispatch, plan, suppression, status,
base_hash_omitted }`. `PersistentPlan` carries `assets`, `mirrors`, `markers`,
`expected_rels` and `total_bytes`; scope rules are `MarkersOutOfScope` /
`MirrorOutOfScope` → usage error, `HotfixOutOfScope` → whole marker block suppressed.

Execute half: `persistent_exec::prerequisites` creates dirs, clears stale `ctable.dat`
and `DXSETUP`; `relocate_stranded_av` runs before purge-before; `persistent_exec::repair`
uses `join_indices(assets.len(), jobs, …)` and `download_one` does:

```
hotfix_is_intact → skip
→ reserve_download_bytes
→ download_hotfix (primary URL, alternate only on 404, stream to NamedTempFile,
   size + XXH64/MD5 gate, BeforePublishHook writes ceiling charging)
→ publish_verified (write_atomic_with, mandatory post-publish verify_path re-read)
→ settle / files_repaired; WriteCeilingStopped → Stopped; error → files_failed
```

`AssetOutcome::{Repaired, Skipped, Failed, Stopped}` is the per-asset vocabulary.
`persistent_repaired` / `persistent_failed` are set from **global** counters at the end
of this pass — i.e. before base repair starts. This snapshot point disappears in a fused
run and must be replaced with per-kind counting.

Post half: `publish_persistent` refreshes the base hash marker from the *post-repair*
bytes, then writes mirrors first and markers last; a delete ceiling in `purge-after`, a
failed unit, or suppression withholds the whole block; `config.ini` is bumped absolutely
last and gated by dry run, path scope and `--purge-only`.

### 1.4 Scan and check — `src/repair/scan.rs`, `phases/check.rs`, `app/chunk-verify`

`scan::scan_plan` is an opt-in **plan-phase** whole-plan read: `join_iter` over
`spawn_blocking` tasks, one `util::scan_reader` pass per file producing `Verdict {
file_md5, dest_ok, source_ok, file_len, modified }`, plus `ScanReport { files, bytes,
damaged_chunks, failures, scanned_at, plan_fingerprint }`. It makes the estimate exact
(`est_download_bytes_by_file`), feeds `PLAN scan_bytes` and `SUMMARY damaged_chunks`, and
provides guarded verdict reuse to the writers.

`phases::check::verify_plan` is a separate early-return pass: its own `PhaseTimer` and
`ProgressGuard`, `join_iter` over blocking tasks, `check_one` → `verify_whole_file` with
`DigestSource::{Scanned, Read}`. Under `--scan` it **trusts the scan digest** with only a
fresh presence/length stat — a same-length change after the scan can be reported intact,
by design. `verify_persistent` checks every asset via `hotfix_is_intact`, every mirror via
`verify_manifest_bytes`, and every marker byte-for-byte against
`refresh_markers_after_repair`. Damage → `RunExit::CheckFailed` (4); a check task that
panics → `RunExit::Write` (3). Check-only takes no single-writer lock
(`lock::takes_lock` returns false for it).

Shared write-free gates already exist in `app/chunk-verify`: `verify_whole_file`
(presence → length → digest, injected I/O, algorithm-agnostic MD5/XXH64),
`verify_in_place` (one digest read; a second range read only on mismatch),
`digest_matches`, `scan_ranges`, `source_ok_by_chunk`, `source_ok_by_range`.

### 1.5 Report plane — `app/report`, `src/main.rs`

One `REPORT`, optional `PLAN`, zero or more `PROGRESS` ticks from **one** `ProgressGuard`
per long-running phase, then exactly one `SUMMARY` emitted by `main`; fatal errors emit
`FATAL` and no `SUMMARY`. Conditional keys are emitted only under their flags and in a
fixed order (`SummaryFlags` / `conditional_extras`), including the persistent group and
`resume_state`/`resume_skipped`. `failed_file_outranks_limit` forces exit 3 whenever
`files_failed > 0`, which also skips post so `config.ini` cannot advance over damage.

---

## 2. Real ordering vs incidental ordering

| Constraint | Real? | Design consequence |
|---|---|---|
| Metadata → manifests → plan → scope/ceiling preflight; refusal writes nothing | **Real** | Keep the plan half unchanged |
| `--scan` before preflight | **Real** | Keep it plan-time; it is the only source of exact estimates, `damaged_chunks=` and `PLAN scan_bytes` |
| Lock, audio write, stale sweep, AV relocation, purge-before before repair bytes | **Real** | Keep as pre-unit setup |
| Persistent prerequisites before any hotfix byte | **Real** | One setup step before units |
| Persistent assets entirely before base files | **Incidental** | The fusion target |
| `check` as an early-return phase | **Incidental** | Becomes a *purpose* of the same executor |
| All work finished before mirrors/markers | **Real** | Keep one commit barrier |
| Any failure/limit before `config.ini` bump | **Real** | Keep `apply_run_flags`, `failed_file_outranks_limit`, `run_post` |
| Mirrors before markers; `config.ini` last | **Real** | Keep inside the commit barrier |

Conclusion: target **setup → one unit executor → one commit barrier**. A full DAG
scheduler over every phase adds no overlap beyond these two barriers and puts the
preflight, lock and byte-identical output contracts at risk.

---

## 3. Findings worth calling out

1. **The unit already exists twice.** No writer rewrite is required to get the
   verify → repair → reverify shape; the win is a shared scheduler.
2. **Both existing loops are already bounded by `--jobs`, but separately.** Today peak
   concurrency is `jobs` in each sequential phase; a fused window keeps peak concurrency
   at `jobs` overall — no increase in resource pressure.
3. **The two verification policies are different and must stay different.** Check mode
   deliberately trusts a same-length plan scan; repair mode re-reads under strict
   fingerprint/length/mtime/age guards. A single "verify" helper that merges them breaks
   both sets of tests.
4. **Persistent counters are a mid-run snapshot of global counters.** Once units
   interleave, they must be folded from persistent outcomes only.
5. **Two tickers cannot coexist.** `ProgressGuard` ownership is one per phase; check and
   repair each start one today.
6. **The join semantics differ.** Base repair folds in completion order with a lazy
   iterator (needed for `--fail-fast` and a live ticker); persistent collects in input
   order with `join_indices` (deterministic first result). A fused executor must choose
   and document one fold policy while preserving deterministic log ordering.
7. **Diagnostics are thread-local to blocking tasks.** `DiagnosticsOwner::adopt` must be
   carried to any new execution site or `take_repair_diagnostics()` tests lose
   `plan_scan_reused`, salvage direction and chunk accounting.
8. **Doc drift exists already**: `scan.rs`'s module comment says the temp path does not
   reuse scan verdicts, but `attempt_temp` does reuse them on the skip gate. Fix while
   touching this area.

---

## 4. Chosen approach — one bounded heterogeneous unit executor

### 4.1 Shape

New coordinator module (suggested `src/repair/jobs.rs`; rename freely):

```rust
enum Unit {
    GameFile(FileId),            // index into filtered_plan
    PersistentAsset(usize),      // index into Arc<[PersistentAsset]>
    PersistentBlock,             // mirrors + markers, check mode only
}
enum Purpose { Repair, Check }
enum UnitOutcome { Skipped, Repaired(UnitStats), DryRun, Stopped, Failed(anyhow::Error) }
```

`UnitCtx` is the existing `FileCtx` widened with the persistent inputs: `http`,
`game_dir`, `root`, `filtered_plan`, `local_map`, `scan`, `persistent`, `summary:
Arc<Summary>`, `recorder`, `repair_mode`, `chunk_window`, `backoff`, `dry_run`, `output`.

Dispatch:

| Unit | `Purpose::Repair` | `Purpose::Check` |
|---|---|---|
| `GameFile` | `file::repair_one_file` | `check::check_one` (verify only) |
| `PersistentAsset` | `persistent_exec::download_one` | per-asset `hotfix_is_intact` (factor out of `verify_persistent`) |
| `PersistentBlock` | — | mirrors via `verify_manifest_bytes`, markers via `refresh_markers_after_repair` |

A unit is deliberately coarse: "leave this item verified, or report why not". Do not
expose `verify`/`repair`/`reverify` as separately callable public phases — the structural
write invariant depends on their internal order (write only into regions already wrong;
no resize before salvage checks; temp promotes only after the final MD5).

### 4.2 Executor

`run_units(ctx, units, shared, purpose, summary) -> Arc<Summary>`:

- One `girpr_async_join::join_iter` over the **flat** unit list, window `jobs.max(1)`,
  lazy index iterator that stops on `summary.aborted()`; tasks on the blocking pool via
  `spawn_blocking_with(setup, Handle::block_on)` with tracing dispatcher **and**
  `DiagnosticsOwner` adopted.
- Exactly one `ProgressGuard`, started here and dropped before snapshotting.
- Fold counters on completion (live ticker), but emit `CHECK fail` / warning lines in
  **unit input order** — `check.rs` already sorts by plan index and persistent folds in
  input order.
- Count both ordinary unit errors and `JoinOutcome::Lost`; honour `--fail-fast`.
- **Flat order:** persistent assets, then base files, then `PersistentBlock` in check
  mode. With `jobs = 1` this reproduces today's sequential order exactly; with `jobs > 1`
  the two kinds interleave and the desired overlap appears.
- Install run limits **once**, before the executor.

### 4.3 Counter and output rules

- `persistent_repaired` / `persistent_failed` fold from persistent outcomes only.
- `files_skipped/repaired/failed`, `files_inplace/temp`, `kept_bytes`, both `Meter`s,
  first-wins `stopped_by` and `note_outcome` keep their current rules; only
  `Skipped`/`Repaired` become session rows.
- `PROGRESS total` stays on the base plan only; persistent units move the numerator, as
  they already do today.
- Keep `publish_check_damaged_chunks`'s "measured zero vs never ran" distinction and the
  fixed `conditional_extras` order; `damaged_chunks=` stays `--scan`-only.
- `--purge-only` bypasses units; `--dry-run` units stop before writes; check-only still
  takes no lock.

### 4.4 Setup and commit stay outside

Before units: `prepare_install`, lock, explicit audio, stale sweep, `relocate_stranded_av`,
`purge-before`, persistent prerequisites. After units: `apply_run_flags` →
`failed_file_outranks_limit` → `run_post` → `finish_with_store`. Mode by which the post
phase is modeled as a terminal `CommitUnit` with dependencies on all other units is
acceptable, but it must still read post-repair bytes for the base hash marker and withhold
markers on failure, delete ceiling, scope or dry run.

---

## 5. Alternatives considered and why not

1. **Persistent assets as pseudo-files in `RepairPlan`** — rejected: XXH64 vs MD5,
   404-only alternate URL, atomic publish, suppression/markers/mirrors, unfiltered
   `base_md5_map` force rule and separate preflight figures would leak dispatcher policy
   into `girpr_repair_plan`.
2. **Two existing windows run concurrently** (spawn persistent future, then base repair,
   join both) — smallest diff and does overlap, but keeps two tickers, two fold paths and
   the persistent-counter snapshot bug. Acceptable only as a temporary migration slice.
3. **Move `--scan` into the job executor** — rejected: it would require reading the
   install after the lock but before downloads, i.e. a new global barrier, and would break
   "exit 5, nothing written" plus the exact `PLAN` figures. Needs a contract change.
4. **Full DAG scheduler for every phase** — rejected: no extra concurrency beyond the two
   real barriers, with substantially more cancellation/ordering risk.

---

## 6. Migration slices

Each slice should be independently green before the next starts.

1. **Verify seams.** Factor a public `verify_hotfix_file(row, path) -> WholeFileVerdict`
   out of `app/fetch/src/persistent.rs::{observe_file, verify_path}`, and split
   `verify_persistent` into per-asset and block-level halves. Keep `verify_whole_file` /
   `verify_in_place` as the shared gates.
2. **Add `Unit` / `run_units`** dispatching to unchanged `repair_one_file` and
   `download_one`; keep the old phase functions as thin adapters. Add an overlap test
   using `MockOpts::on_first_chunk` (assert a hotfix request is observed before all base
   hashes have completed at `jobs ≥ 2`).
3. **Route check-only through `run_units(Purpose::Check)`**; preserve exit 4, the damage
   tally, no writes, no lock and plan-ordered warnings.
4. **Delete the sequential calls** in `execute_phase` and the duplicate
   `install_run_limits`. Leave `apply_run_flags`, `failed_file_outranks_limit` and
   `run_post` alone.
5. **Update docs and tests to match**: `README.md` action graph, `REPAIR_FLOW.md`
   diagrams 3/9/12/19/21 and the one-line summary, `docs/02` Step 6/7 prose, and fix the
   `scan.rs`/temp-path doc drift.

---

## 7. Invariants and byte-identical surfaces to preserve

- Plan-half refusals write nothing; `--print-plan` returns before the executor.
- Single-writer lock before any unit writes; check-only takes none.
- Structural write invariant: every byte written lands in a region already wrong at the
  moment of the write; staged sources re-hashed at capture; temp rollback keeps the
  resume point honest; final whole-file MD5 gates promotion and the version claim.
- Scan verdict guards: plan fingerprint, exact length, exact mtime, > 2 s age; check
  mode's deliberately weaker `--scan` reuse stays separate.
- One ticker; one ceiling install; reservations before spend; first-wins `stop()`.
- `FinalDigestMismatch` terminal; check-task panic = exit 3, not 4; failed unit counted,
  never fatal; panic/`JoinOutcome::Lost` always increments `files_failed`.
- `expected_rels` still seed purge keep-sets; mirrors before markers; `config.ini` last
  and withheld on any failure, ceiling, scope or dry run.
- Conditional `SUMMARY` keys are emitted only under their flags and in the fixed order;
  unflagged runs stay byte-identical in `SUMMARY` and `PLAN`.
- Deterministic plan-ordered warning/log emission despite completion-order counter folds.

### Test guardrails

- `tests/repair_persistent.rs`: joined preflight ceilings, zero write ceiling, failure
  outranking a later ceiling, fresh post-repair base hash, check-only damage cases.
- `tests/repair_scan.rs`: check-only clean/dirty, damage tally with `--scan`, jobs parity.
- `tests/repair_machinery.rs`: scanned vs unscanned parity, both "changed after scan" cases.
- `tests/fast_resume.rs`: persistent row round-trip and identity roll.
- `tests/repair_limits.rs`, `tests/contracts.rs`, `tests/cli_contract.rs`: exit codes and
  byte-identical conditional-key contracts.

---

## 8. Implementer latitude

The module name, enum shapes, method names, slice boundaries and even the exact flat order
are suggestions. What matters is the shape **one scheduler, heterogeneous units, one
ticker, one counter fold**, with the two real barriers left intact and §7 preserved. If a
simpler local structure achieves the same overlap without breaking those invariants, take
it. If a proposed step turns out to change a documented flag/default/exit code/`SUMMARY`
key, stop and update `README.md` plus the tests — do not silently drift the contract.
