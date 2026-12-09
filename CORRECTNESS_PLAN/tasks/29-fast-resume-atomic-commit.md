# 29 — Fast-resume commit atomicity; remove test-only env seams

- **Report:** S-01, lines 540–550; S-11, lines 647–654. Guardrails:
  negatives, lines 1146–1155, 1201–1204.
- **Goal:** a manifest roll (new digests + identity drops + row removals) is
  committed atomically — an auto-flush can never land mid-roll leaving new
  digests beside stale rolled rows that a later run trusts. And no
  environment variable can alter commit thresholds or durability in the
  shipped binary.

## Validate first

Re-read `app/fast-resume/src/write.rs` (auto-flush thresholds, commit/new
txn), `src/repair/session.rs` store path (meta → identities → drops →
recorder rows through one `StateWrite`; ~16 ops before drops), and
`manifest_roll_of`. Reproduce the split: force a flush between digest write
and drops (small thresholds via the existing test seams *before* removing
them), crash-equivalent reopen, observe equal digests with stale rows
surviving. Inventory every `GIRPR_FAST_RESUME_TEST_*` reader and its test
users.

## Plan (commits)

1. **Remove env seams (S-11) first:** delete the threshold/durability
   env overrides from production code; tests that used them switch to the
   crate's internal/test-only construction (constructor params behind
   `#[cfg(test)]` or a test-support builder — follow the repo's existing
   test-seam patterns, e.g. sync cache's `GIRSYNC_TEST_*` design noted in
   `.config/nextest.toml` comments, but keep fast-resume production honest:
   durability override must not exist in the shipped binary unless it
   warns loudly — prefer gone). This commit must be behaviour-neutral for
   production defaults.
2. **Atomic roll commit (S-01):** choose the smallest sound mechanism:
   suppress auto-flush between the start of the roll's write batch and its
   commit (a "pin transaction until explicit commit" mode on the writer),
   or restructure `store()` into an explicit single-transaction batch API
   the session drives. The roll's meta, identities, drops and rows commit
   together or not at all; auto-flush resumes afterwards. Keep the
   orphan-row consequence in view: rows for subsystems no longer recorded
   must not survive a roll — if the mechanism needs a sweep, add it here
   rather than relying on later rolls.
3. **Tests:** mid-roll flush/crash simulation (new seam from step 1)
   asserting all-or-nothing visibility after reopen; threshold env vars
   demonstrably inert (set them, behaviour unchanged); normal store/roll
   flows unchanged (existing fast_resume root).

## Validation

- `cargo nextest run -p girpr-fast-resume` (exact package per manifest)
  and `cargo nextest run -p girpr --test fast_resume`; clippy.

## Out of scope

- Discard lifecycle for corrupt rows (task 30), stat-guard semantics
  (task 31), wire format/schema changes. If atomicity needs a schema
  change, stop and report — that is a migration design, not this task.
