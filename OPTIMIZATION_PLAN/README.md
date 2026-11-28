# OPTIMIZATION_PLAN — package guide

This directory is a **temporary planning package**. It and
`docs/07-workspace-optimization-research.md` are deleted when the work is
finished. No code, test, or permanent documentation may reference either. Any
rationale that must survive is written self-contained at its call site.

The report is an **overview of assumptions and findings only**. It states no
order and groups nothing into implementable work. The task files below are the
plans. Every task is a hypothesis to validate against the current tree before
editing; a stale, already-done, or blocked task is skipped, never forced.

## Layout

| File | Role |
| --- | --- |
| `README.md` | This guide: structure, ordering, coverage, checkpoints, rules. |
| `ORCHESTRATION.md` | The orchestration protocol. Read before orchestrating. |
| `STATE.md` | The committed checklist. Single source of truth for progress. |
| `tasks/T##-*.md` | One implementation plan per task. A task file is the only plan an implementing session needs. |

## How a task file is used

A task file contains **only the implementation plan** for that task. It does not
restate the research. It names:

- the goal and the boundary (which retry seam changes, which buffer stops being
  allocated, which document stops being parsed twice),
- the exact report line ranges to read
  (`docs/07-workspace-optimization-research.md:<lines>`),
- guardrails: contracts and invariants that must not change silently,
- a proposed commit breakdown (one task may be several commits),
- validation guidance and a done condition.

An implementing session is given its task file **by path** plus those specific
report line ranges. It is not given the whole report or the whole package. It
validates every claim against the current tree before editing: if the task is
stale, already done, or blocked, it stops and the task is recorded as skipped.
It may improvise where a better boundary is found; the goal is the measured
optimization, not literal compliance with the proposed commits.

## Ordering and dependencies

Tasks run one at a time in index order. The order moves from network/retry
policy (largest cost on failing runs), through the shared hot paths, to the
persistent/gircap subsystems, and ends with a small test-only runtime change.

- `T01`–`T07` are retry, timeout and network policy. `T01` is the contract-heavy
  retry-budget change and runs alone; `T02`–`T04` touch the same fetch/cli seams
  and are sequential to avoid overlapping hunks. `T05`–`T07` are independent
  hot-path changes but keep window/pool changes serial.
- `T08`–`T12` are allocation and syscall fixes in shared libraries. `T08` is a
  logic fix; the rest are mechanical buffer/stat reuse.
- `T13`–`T16` cover the persistent plan and girsync. `T14` follows `T13` because
  both edit the persistent-plan boundary, and `T14`'s publish change follows
  `T12`'s atomic-publish change.
- `T17`–`T23` cover gircap and diagnostics. `T18` follows `T17`: it consumes the
  memoized-decode shape that the rebuild-only path establishes, but can stand
  alone if `T17` is skipped. `T19`–`T23` are independent.

If a dependency turns out to be unnecessary, the implementing agent may say so;
the orchestrator records that in `STATE.md` rather than reordering blindly.

## Coverage map

Every finding in the report is assigned once or deliberately excluded.
Assumptions A1–A11 are cross-cutting guardrails, not tasks.

| Finding | Report lines | Task |
| --- | --- | --- |
| F1 (nested retry amplification), F14 (stale backoff docs) | 85-92, 195-198 | T01 |
| F2 (deterministic parse retry), F3 (JSON non-2xx fatal) | 94-100, 102-108 | T02 |
| F4 (Retry-After / no deadline) | 110-116 | T03 |
| F5 (persistent GETs), F6 (patch manifests), F7 (dispatcher GETs), F11 (manifest budget) | 118-125, 127-134, 136-141, 174-181 | T04 |
| F8 (current install re-fetch) | 143-152 | T05 |
| F9 (per-chunk URL work), F10 (idle pool cap), F13 (zstd decoder) | 154-162, 164-172, 190-193 | T06 |
| F12 (chunk window handles) | 183-188 | T07 |
| F15 (reserve_exact), F18 (unknown-digest ranges) | 202-211, 227-232 | T08 |
| F16 (sync hash buffer), F17 (persistent verify buffer) | 213-218, 220-225 | T09 |
| F19 (zero_bounded seeks), F23 (in-file copy seeks) | 234-238, 265-270 | T10 |
| F20 (lock stats), F21 (hardlink stats), F26 (FNV fold) | 240-247, 249-255, 285-289 | T11 |
| F22 (temp gates), F25 (create_dir_all) | 257-263, 279-283 | T12 |
| F27 (placement_for scan) | 293-301 | T13 |
| F28–F31 (plan clones, double render, expected paths, mirror rewrites) | 303-331 | T14 |
| F32 (dry-run redb transactions) | 333-342 | T15 |
| F34 (DigestSet serde), F35 (unbounded debug payloads) | 351-367 | T16 |
| F36 (materialize full verifier) | 371-383 | T17 |
| F37 (A6 decode reuse) | 385-392 | T18 |
| F38 (double parse), F39 (close-out re-writes) | 394-412 | T19 |
| F40 (candidates Value), F41 (TSV in memory) | 414-427 | T20 |
| F43 (repeated tree walks) | 436-443 | T21 |
| F24 (normalize_hex), F44 (request records), F45 (slug) | 272-277, 445-454 | T22 |
| F47 (loopback mock runtime) | 464-469 | T23 |
| F33, F42, F46, F48–F57 | 344-349, 429-434, 456-462, 471-532 | none; see below |

## Checkpoints

A review-and-fix session runs after each checkpoint, before the next task
starts. Batch size is chosen by **amount of work** so the reviewer is not
overwhelmed: contract-heavy or algorithmic tasks are reviewed alone; small
mechanical tasks are reviewed in groups.

| Checkpoint | After task | Reviews tasks |
| --- | --- | --- |
| CP1 | T01 | T01 |
| CP2 | T04 | T02–T04 |
| CP3 | T07 | T05–T07 |
| CP4 | T10 | T08–T10 |
| CP5 | T12 | T11–T12 |
| CP6 | T13 | T13 |
| CP7 | T16 | T14–T16 |
| CP8 | T17 | T17 |
| CP9 | T19 | T18–T19 |
| CP10 | T23 | T20–T23 |

A checkpoint may also be inserted early if `STATE.md` shows an unusual amount
of work or a runaway follow-up list. See `ORCHESTRATION.md`.

## Periodic maintenance

Not tasks, and never batched with implementation commits:

- **Clippy and build-warning sweep** every few checkpoints and once at the end.
  Record the outcome in `STATE.md` under Maintenance.
- **Flaky tests** are investigated and fixed independently as soon as observed,
  even if the flake predates this orchestration. Record the finding and the fix
  in `STATE.md`; do not fold a flake fix into an unrelated task.

The orchestrator decides when to run these from the state file only. It does not
research code itself.

## Non-candidates — do not create tasks

These are negative findings or explicitly conditional items from the report.
They are standing policy for this package:

- **F33** — the girsync cache sidecar lock scope and the durability syncs
  (A8, F55) are correctness contracts. Do not shorten or batch them without a
  revised protocol.
- **F42** — the manifest full-decode temp file is a trade-off pinned by flate2
  chunking tests, not a clear win. Do not re-land it.
- **F46** — the lossless log sink backpressure changes the diagnostic contract.
  Only consider it when a measurement shows logging is the bottleneck.
- **F48–F57** — already correct or intentionally costly: shared HTTP client,
  bounded fan-out, clone avoidance, one-pass dual digests, indexed reuse map,
  streaming serialization, guarded logging, durability syncs, double
  canonicalization of `game_dir`, and no duplicate chunk downloads. Do not
  re-recommend them.
- No `unsafe_code` exceptions (A9) unless a separate leaf with an explicit lint
  exception is justified by measurement.
- Do not substitute `util_path::path_key` for the Windows-style case folding
  the persistent plan requires (F27).

## Rules for every session

1. Validate against the current code before editing; findings are static
   readings and may be stale.
2. Stop and report instead of forcing a task that is blocked, stale, or
   already done.
3. Program policy is a contract: published bytes, key order, wire/JSON schemas,
   `--help` text, timestamp spellings, warning/error text, exit codes and
   report/golden output do not change silently. A change that alters a contract
   updates its tests and the contract table in the same change. Diagnostic
   output may shrink only where the report explicitly allows it (F36, F35).
4. Measure before/after; a result on one host is a hypothesis elsewhere (A2).
   Report both wall and cumulative time where relevant; syscall and allocation
   counts are more portable than wall time.
5. Suggest follow-ups rather than implementing them unless your session is the
   designated follow-up implementer.
6. Do not edit `STATE.md` or other orchestration files unless your session is
   the orchestrator.
7. Never reference these plan files or the report from code or permanent docs.
