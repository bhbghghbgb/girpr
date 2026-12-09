# 37 — Env isolation that holds under both test runners

- **Report:** T-03, lines 714–729; T-04, lines 730–737; claim side D-01,
  lines 845–847 (doc fix itself is task 41 — make the claim true here, the
  doc task aligns wording). Guardrails: negatives, lines 1205–1216.
- **Goal:** spawned-binary tests run with a cleared/controlled environment
  under *both* `cargo nextest` and threaded `cargo test`, and no test
  mutates process env without holding the lock that serialises readers —
  the "deliberately safe under both runners" claim becomes true.

## Validate first

Re-read `tools/sync/test-support` env pinning (the deliberate lock-free
window for the overlap test; unsynchronised `set_var`/`var` under threaded
runs), the named-concurrency test that actually serialises, the
`set_global_default(...).expect` panic surface, the process-global
published-copy registry, and the binary-test harness in `tests/common`
(additive `env` only, no `env_clear` anywhere). Confirm nextest's setup
(`.config/nextest-test-env`) only adds vars. Check edition-2024 `set_var`
safety rules as documented in-tree before designing the fix.

## Plan (commits)

1. **Binary tests clear ambient env (T-04):** the shared spawn helpers
   (`tests/common`, capture/sync equivalents as validation finds them) use
   `env_clear()` plus an explicit allow-list (the vars the binary legitimately
   needs: PATH-like essentials, nextest setup vars, per-test pins). Prove
   it: a test that sets `GIRPR_HYP_BASE`/`RUST_LOG` in the *parent* env and
   asserts spawned behaviour is unaffected. Mind Windows essentials the
   process spawn actually needs — derive from failures, don't guess-allow
   everything back.
2. **Sync test-support windows (T-03):** eliminate the lock-free pin
   window — restructure the overlap test to hold `TEST_ENV_LOCK` (and
   assert overlap via the events it actually claims), or move the pin
   behind the lock with the critical section shrunk to the open call.
   Remove/repair the overstated concurrency claim in the test.
3. **Global subscriber/capture buffers:** tests that `expect` on
   `set_global_default` become skip-or-serialise-safe (serialised on the
   env lock with a clear failure, or routed through the capture buffer
   design other tests use). Published-copy registry: keyed by unique temp
   paths today — pin that invariant with a test or scope the registry per
   test run.
4. Run the affected binaries under **both** runners (nextest and threaded
   `cargo test` with default parallelism, repeated) as the acceptance
   proof; a single green nextest run does not close this task.

## Validation

- `cargo nextest run --workspace` (or affected packages: girpr contracts/
  process, tools/sync, tools/capture) AND threaded `cargo test` on the
  same binaries, multiple repetitions; clippy.

## Out of scope

- Production env-var handling (task 25 owns product-side validation;
  test-side clearing must not mask product bugs — allow-list only what
  spawn mechanics need, per-test pins stay explicit).
