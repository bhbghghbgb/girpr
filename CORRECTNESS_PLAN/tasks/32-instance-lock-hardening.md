# 32 — Instance-lock split-brain and TOCTOU surfaces

- **Report:** S-05, lines 580–590; S-06, lines 591–597. Guardrails:
  negatives, lines 1134–1137.
- **Goal:** two girpr processes cannot hold "the" instance lock at once
  because of environment-dependent lock-file location or spelling-dependent
  keys, and the lock-body guard cannot be raced or forced into unbounded
  reads — within the stated threat model (report assumption A1).

## Validate first

Re-read `app/lock/src/lib.rs` (temp-dir keyed path, canonicalize-failure
fallback hashing, 64-bit FNV-1a predictable name, body identity checks vs
truncate/write steps, unbounded `read_to_string` in `held()`), and the
pipeline's create+canonicalize mitigation in `mod.rs`. Establish which
surfaces are actually reachable through the shipped binary vs only through
the public leaf API — the report marks several API-only; treat
binary-reachable as must-fix, API-only as pin-or-fix-cheaply. Re-read A1:
a fully hostile local process is partly out of scope; a *colliding honest*
process (different TMP between shells/services) is in scope.

## Plan (commits)

1. **Stable lock location (S-05):** make the lock file location independent
   of per-process temp-env differences where a stable per-user/per-target
   location exists in-tree (prefer locations the pipeline already
   canonicalises; the install dir itself is a candidate — judge writability
   and the never-unlink design). If no stable location is sound for all
   callers, at minimum key the file by canonical target identity computed
   the same way in every process (the pipeline's create+canonicalize first)
   and make the raw-spelling fallback fail closed instead of hashing a
   different key per spelling.
2. **Predictability (S-05):** widen the key (128-bit+ hash or a
   non-cryptographic wider mix — name collision resistance honestly) and/or
   place the file where pre-holding by another local user is prevented by
   permissions. Do not overclaim: document the residual DoS (pre-held lock
   = exit 3) in the module doc if it remains.
3. **Body guard (S-06):** make check+truncate one guarded sequence
   (re-verify identity after write, or write via the verified handle);
   `held()` reads bounded bytes, refuses non-regular/symlink paths without
   following, and parses `pid=`/`started=` defensively (attacker text →
   display only, never acted on beyond the hold refusal).
4. **Tests:** env-divergent lock paths resolve to one file (or fail closed);
   spelling-variant keys converge; hardlink-added-between-check-and-write
   simulation refused; symlink-to-huge-file `held()` refused without big
   read; normal obtain/contend/release unchanged.

## Validation

- `cargo nextest run -p girpr-lock`; girpr-level lock suites; clippy.

## Out of scope

- Unix temp-cleaner unlink race beyond documentation (platform residual;
  note it), fs-identity zero-index weakness (task 35), changing the
  never-unlink-`Drop` design (negative).
