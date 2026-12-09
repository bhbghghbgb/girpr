# 30 — Fast-resume corrupt-row discard and sidecar lifecycle

- **Report:** S-02, lines 551–557; S-03, lines 558–567; S-08, lines 610–618.
  Guardrails: negatives, lines 1146–1155.
- **Goal:** the documented `--fast-resume` contract ("warn + discard +
  fresh") actually holds: corrupt file/manifest rows trigger discard
  instead of permanent exit 1; a failed discard never lets a "fresh" record
  inherit stale rows; read probes create no files; discard can't unlink a
  database another run just opened.

## Validate first

Re-read `app/fast-resume/src/db.rs` (`validate()` coverage, `open_create`,
`try_lock_sidecar`), `src/repair/session.rs` prepare/discard arms
(`open_existing`-only discard, warn-only discard failure, `Fresh` never
clearing `files`, `note_target_roll` skipping the sidecar check,
`finish_pending_discard` check-then-delete race). Reproduce: truncate/
corrupt one row → every `--fast-resume` run exits 1 with record kept;
simulate undeletable DB (locked) → "fresh" store inheriting old rows;
check-only probe creating the `-lock` sidecar.

## Plan (commits)

1. **Row validation → discard path (S-02):** `validate()` (or the snapshot
   read) detects corrupt `files`/`manifests` rows and routes through the
   existing discard-and-fresh arm under `--fast-resume`, while `--resume`
   keeps its documented hard error. Error classification per task 28.
2. **Discard must succeed or stop (S-03):** if discarding the old DB fails,
   do not proceed to `Fresh` on top of it — fail the run (write class) with
   the discard failure named. `open_create` for a fresh record must start
   from an empty `files`/`manifests` state (clear or recreate), even if a
   previous file survived at the path. Apply the sidecar-free check in
   `note_target_roll` as the deferred discard does.
3. **Sidecar hygiene (S-08):** probes (`sidecar_is_free`, shared/read
   opens) must not create the lock file — open without `create` where
   creation isn't the point (absent sidecar = free). `finish_pending_discard`
   holds the sidecar (or re-checks identity) across the delete so another
   run can't open in between; a swap between check and delete is detected,
   not unlinked blindly.
4. **Tests:** corrupt-row discard → fresh run succeeds, `--resume` still
   errors; failed-discard (injected) → run fails, no store over stale DB;
   swapped-DB-between-prepare-and-store → no inherited rows;
   check-only probe creates no sidecar; concurrent-open-during-discard
   simulation per existing harness patterns.

## Validation

- `cargo nextest run -p girpr-fast-resume`, `cargo nextest run -p girpr
  --test fast_resume`; clippy.

## Out of scope

- Commit atomicity (task 29 — coordinate: both touch session/db; keep
  commits separable), durability of the discard itself beyond the
  sidecar protocol, schema changes.
