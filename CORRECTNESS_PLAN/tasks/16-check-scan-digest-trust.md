# 16 — `--check-only --scan` must not trust stale digests blindly

- **Report:** R-05, lines 262–270; T-11, lines 788–792. Guardrails:
  negatives, lines 1022–1026.
- **Goal:** `check-only --scan` verdicts are fresh enough to act on — a
  same-length change after the plan scan cannot report clean/exit 0, and a
  since-fixed file cannot report stale damage — or the mode's limits are
  made loud in the contract instead of documented only in code.

## Validate first

Re-read `src/repair/phases/check.rs` (documented behaviour, verdict
selection, the pinning unit test), `src/repair/jobs.rs` selection, and the
repair writer's `reusable_verdict` mtime guard in `file/mod.rs` (the model
this path lacks). Check README's `--check-only`/`--scan` rows and
`REPAIR_FLOW.md` notes. Reproduce: scan a file, change same-length bytes
preserving length (and mtime games within the guard's documented residual),
run check-only --scan → observe the false verdict.

## Decision point

Pick, with justification from the README contract and the writer guard's
precedent:
(a) apply the same mtime/length guard as the repair writer before trusting
a scan verdict (stale → re-verify by hashing, counted as check work);
(b) never reuse scan digests in check-only (always hash) — simplest, loses
the scan's speed purpose;
(c) keep reuse but warn loudly + document in README/help if any verdict was
reused. (a) is the expected shape if the guard composes; do not silently
choose (c) — if validation says (a) doesn't compose, report blocked with the
options for the checkpoint reviewer instead of guessing.

## Plan (commits)

1. Implement the chosen option at the verdict-selection layer (not in the
   scan producer), mirroring `reusable_verdict` semantics incl. its
   documented coarse-mtime residual (report S-04/task 31 owns the residual
   itself; reuse its vocabulary, don't re-decide it).
2. Replace the pinning test at check.rs:1374-1395 ("ok for wrong bytes")
   with tests for the chosen semantics: same-length post-scan change →
   not clean (or loudly caveated, per the decision); unchanged file → clean
   without re-hash where reuse is allowed; since-fixed file → clean.
3. Sync README flag rows (and help text if it promises more than the
   decision delivers) in the same commit series.

## Validation

- `cargo nextest run -p girpr` check/scan subsets (`repair` and contracts
  roots); clippy. Note any exit-code/SUMMARY changes for task 34/41.

## Out of scope

- Hardening the stat guard itself (task 31); changing `--scan` in repair
  (non-check) mode.
