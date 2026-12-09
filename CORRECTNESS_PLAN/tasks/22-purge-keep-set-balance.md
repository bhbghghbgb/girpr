# 22 — Purge keep-set balance: hotfix assets vs over-kept orphans

- **Report:** P-06, lines 358–363; P-11, lines 385–390. Guardrails:
  negatives, lines 1043–1049.
- **Goal:** plain `--purge-after`/`--purge-only` runs stop being able to
  delete prior-run hotfix assets they cannot see, and the deliberate
  over-keep patterns either narrow safely or are documented as the space
  cost they are — without breaking the parity the patterns exist for.

## Validate first

Re-read `purge.rs` keep rules (`PurgeKeys` construction, name-pattern
keeps), `mod.rs` persistent-rels join point (only when current run built
persistent state), and persistent markers/mirrors naming. Reproduce P-06:
run with persistent, then a later plain purge-only run — which hotfix assets
become candidates? For P-11, enumerate today's basename-anywhere keeps and
find which parity cases (other tools' files? older versions?) each protects,
from comments/tests/docs in-tree.

## Decision points

- **P-06 (documented v1 gap):** acceptable outcomes, in preference order if
  validation supports them: (a) plain purge consults persisted expected
  rels when available (markers/persist state from the prior run) before
  candidacy; (b) plain purge keeps everything under the hotfix roots
  (`Persistent/`, `StreamingAssets/` hotfix areas) by path, accepting the
  space cost; (c) keep current behaviour but make it loud — README + help
  + a runtime warning when plain purge will consider hotfix roots. Pick by
  what state a later plain run can reliably read; if none of (a)/(b) is
  sound, that is a finding for the reviewer, not a silent (c).
- **P-11:** narrow only patterns validation shows are pure leak
  (e.g. `_revision`-containing arbitrary names); keep any narrowing
  basename-exact where parity is documented. If a pattern's protection
  can't be proven unnecessary, keep it and pin the leak with a test +
  comment naming the cost.

## Plan (commits)

1. Implement the P-06 outcome; keep rule 0 scope-first ordering intact.
2. Implement/document the P-11 outcome with table-driven keep-set tests
   (protected names × leak names).
3. Sync README/help for whichever semantics landed.

## Validation

- `cargo nextest run -p girpr --test repair_post` purge suites; clippy.

## Out of scope

- Stale-sweep keep-set (task 19 — note the overlap: if task 19's sink
  changes shape, align here rather than duplicating rules),
  `docs/01` purge list drift (task 41 will catch the doc side).
