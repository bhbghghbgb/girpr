# 31 — Stat-guard hardening within its documented residual

- **Report:** S-04, lines 568–579 (also referenced from R-11's mtime
  residual, lines 305–310). Guardrails: negatives, lines 1225–1231,
  1152–1155.
- **Goal:** shrink the stat guard's false-trust surface where it is cheap
  and sound — sentinel collisions, symlink following, no file-identity or
  regular-file check, store-time re-stat recording ungated bytes — while
  keeping the documented residual (same-size replacement with preserved/
  coarse mtime) explicitly documented rather than silently extended.

## Validate first

Re-read `row_survives_stat` + mtime collapsing (missing/unreadable/pre-epoch
→ 0; far-future → `i64::MAX`; >2 s age rule), the `fs::metadata` symlink
follow, plan-phase filtering vs execute-time (nothing re-stats), and
`store()`'s late re-stat. Check README's residual wording (610–613) — it is
the contract A5 says wins. Probe: recorded mtime 0 vs unknown-mtime file;
symlink-to-file swap with target mtime preserved; change between gate and
store; non-regular file at a recorded path.

## Decision point

README already documents a residual; the question per sub-item is
*harden* vs *document-and-pin*. Expected hardenings (validate each):
unknown/unreadable mtime must not collapse to a recorded-0 match (treat as
non-surviving); require regular-file identity at gate time; re-stat (or
stat-identity check) at store time so rows aren't recorded for bytes that
changed after the gate; symlink targets: gate on the followed file
explicitly or refuse links — pick by what `fs-identity` offers. The
preserved-mtime same-size replacement stays documented residual unless a
cheap additional signal (e.g. ctime where available) is sound on the
primary platform — if unsure, pin-and-document, don't improvise.

## Plan (commits)

1. Implement the validated hardenings at the gate/store sites, keeping
   `CONFIG_REVISION`/fingerprint semantics untouched (negative lines
   1138–1145 — a guard change that alters what's trusted may need a
   revision bump discussion; if validation says rows recorded under old
   semantics must not be trusted, that's a `CONFIG_REVISION` bump with the
   reason recorded — flag it in the summary for the reviewer).
2. Update README residual wording to match the new guard exactly (what is
   still not guaranteed, in one place).
3. **Tests:** sentinel-0 non-match; unreadable-stat non-match; symlink swap
   cases; gate-vs-store race (change after gate → no row / re-gated);
   non-regular recorded path → not trusted; preserved-mtime residual pinned
   as *documented behaviour* with a test marked by comment as the residual,
   so a future hardening notices it.

## Validation

- `cargo nextest run -p girpr --test fast_resume` + session unit suites;
  clippy.

## Out of scope

- Hash-on-trust modes or removing the fast path (product decision beyond
  this task), `reusable_verdict` guard in repair writes (task 16 reuses
  this task's vocabulary — sequence accordingly if 16 lands first).
