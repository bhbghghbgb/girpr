# 34 — Counter, `SUMMARY` flag and store-outcome truthfulness

- **Report:** S-09, lines 619–635; S-10, lines 636–646; S-13, lines 665–670.
  Guardrails: negatives, lines 1156–1164, 1193–1195.
- **Goal:** counters charge/refund symmetrically, `SUMMARY` persistent/purge
  keys describe what actually happened (including check-only and re-plan
  outcomes), store outcome wording matches what was written, and rendered
  progress lines are internally consistent.

## Validate first

Re-read `persistent_exec.rs` reservation/refund + charge-before-publish
sites (and its pinning test), base-chunk settle-by-consumed model in
`temp.rs` (the correct precedent), the raw `fetch_add`/plain-`+` bypasses
(`summary.rs`, `jobs.rs`, `file/mod.rs`), `emit.rs` progress double-load,
`mod.rs` flag folding (base `files_failed` → `persistent=failed`; check-only
persistent failures un-folded; `purge_errors`/`purge_hidden` from initial
plan only), and `session.rs` store-outcome computation order. README's
SUMMARY contract (A5) arbitrates every wording choice; key *order* is
already correct (negative) — do not touch it.

## Plan (commits)

1. **Persistent accounting (S-09a/b):** refund the reservation on pre-body
   failure paths; charge settled bytes only for what publish actually
   lands (move the charge after the ceiling gate or refund on
   publish-abort), aligning with README's "bytes that landed from a gated
   source". Replace the pinning test (`settled=64`, nothing published)
   with the corrected expectation and say why in the commit message.
2. **Counter hygiene (S-09c/d):** route the bypass sites through the
   saturating counter leaf; `progress_record` loads the counter triple
   once and derives `done` consistently within the line.
3. **SUMMARY flags (S-10):** `persistent=failed` only when persistent work
   actually failed; fold check-only persistent bad counts into the
   persistent counters/flags so `persistent_failed` can't read 0 over
   damaged assets; refresh `purge_errors`/`purge_hidden` from the
   post-repair re-plan (and never delete against a stale lower-bound list
   silently when no ceiling is set — warn if the re-plan list grew).
4. **Store outcome (S-13):** compute `added`/`reused` after the stat loop
   from actually-written rows, so vanished/re-proved rels describe reality
   (`resume_state=updated|reused` per README vocabulary).
5. **Tests:** per item, at the layer that decides (unit for counters/
   flags folding, session tests for store outcome, persistent_exec tests
   for charge timing). Existing SUMMARY snapshot tests updated only where
   the corrected semantics change output — list them in the summary.

## Validation

- `cargo nextest run -p girpr-report` (exact package per manifest) and
  girpr suites touching SUMMARY/persistent/store (`fast_resume`,
  `repair_post`); clippy.

## Out of scope

- Key order/additions to SUMMARY (contract change — follow-up if wanted),
  meter/budget pool redesign (tasks 06/11), exit codes (task 28).
