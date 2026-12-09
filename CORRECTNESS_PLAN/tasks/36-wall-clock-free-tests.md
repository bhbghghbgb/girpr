# 36 — Remove wall-clock verdicts from girpr tests

- **Report:** T-01, lines 694–698; T-02 (girpr tests part), lines 699–713;
  T-05, lines 738–742. Guardrails: negatives, lines 1213–1216. (Tool-side
  T-02 items belong to task 40.)
- **Goal:** no girpr test's pass/fail depends on beating a wall-clock budget
  on a slow HDD under parallel load — budgets that prove "no backoff spent"
  become observable-state assertions (attempt counts, injected clocks/
  sleepers), and deadline-gated overlap tests decide by synchronisation,
  not by racing a 20 s deadline.

## Validate first

Re-read the cited assertions: `tests/repair_limits.rs` whole-run budgets
(404 < 5 s, manifest-404 < 5 s, < 30 s), `tests/repair_machinery.rs`
overlap test (mock hook breaks its hold at 20 s; busy-spin arm starving the
server thread), `loopback-mock` drop-<2 s assertion, and the
`MockServer`/`Rig` lifecycle (no `Drop`, `stop()` never called). Run the
affected suites once under nextest to see current behaviour on this host;
note any already-flaky test found — per orchestration rules it becomes a
tracked fix here, not a shrug.

## Plan (commits)

1. **repair_limits budgets (T-01):** replace elapsed-time assertions with
   state assertions: number of requests/attempts the mock server saw,
   recorded sleep durations from injected sleepers, terminal error class.
   Where a coarse sanity bound remains necessary, loosen it to something a
   merely-slow host passes while a backoff-spending regression still fails
   (derive from the backoff schedule, e.g. ≥ sum of all retry sleeps), and
   comment the derivation.
2. **Overlap test (T-02):** restructure so the mock hook's hold is released
   by test synchronisation (condvar/barrier the test controls), not by a
   deadline; remove the busy-spin starvation mode (park/yield with backoff
   or block on a channel). The comment claiming "no wall-clock decides"
   must become true.
3. **Mock lifecycle (T-05):** `MockServer` gains `Drop` that stops the
   accept loop (idempotent with `stop()`); `Rig` teardown calls it. Verify
   no nextest behaviour change (per-process isolation hides this today;
   `cargo test` threaded runs are the beneficiary — run one threaded pass
   of the affected binary to prove it).
4. **loopback-mock drop bound:** if the <2 s wall-clock assertion is in
   this task's scope per validation, convert to a completion assertion
   (all servers stopped) without the time bound, or bound generously per
   step 1's rule.

## Validation

- Affected binaries: `cargo nextest run -p girpr --test repair` subsets
  (limits/machinery modules) repeatedly (e.g. 3 runs) to show stability;
  one `cargo test` threaded run of the machinery/limits tests; clippy.

## Out of scope

- Tool-tree timing tests (task 40), env isolation (task 37), weakening any
  assertion that genuinely proves a timing contract of the *product*
  (product timing contracts belong in injected-clock unit tests instead).
