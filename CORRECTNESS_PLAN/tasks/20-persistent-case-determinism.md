# 20 — Persistent placement/relocation case determinism

- **Report:** P-03, lines 339–345; P-14, lines 404–412. Guardrails:
  negatives, lines 1050–1055, 1073–1077.
- **Goal:** persistent hotfix placement and AV relocation make the same
  decision on every run for case-colliding names, never overwrite a genuine
  hotfix asset because its case differs, and never rename a non-UTF-8 file
  onto a lossy different name.

## Validate first

Re-read `BaseIndex::new` folding (`app/persistent-plan/src/placement.rs`),
asset ordering/`retain` (`plan.rs`, `value.rs`), the AV relocation check/
destination in `src/repair/persistent_exec.rs`, and `rel_from`'s lossy
conversion. Probe: two case-variant rels with different MD5s across runs
(hash-order flip) — is the fold order actually hash-dependent today?;
case-variant on-disk hotfix vs genuine stranded copy; non-UTF-8 AV filename
relocation destination.

## Plan (commits)

1. **Deterministic first-wins (P-14):** define case-collision resolution by
   a run-independent rule (manifest order wins for exact duplicates today —
   extend the same spirit: first row in manifest order wins the folded key,
   regardless of spelling sort or hash iteration). Sort/retain steps must
   not let uppercase-first sort order override manifest order. Pin with a
   test that shuffles hash seeds/iteration by constructing colliding sets
   repeatedly.
2. **AV relocation (P-03):** classify genuine hotfix protection with the
   folded key check (case-insensitive) so a case-variant hotfix is never
   treated as stranded; for non-UTF-8 names, refuse relocation (leave in
   place + warn) instead of copying to a U+FFFD-collapsed destination and
   removing the source. Byte-exact source removal only after byte-exact
   destination.
3. **Tests:** colliding-rel determinism (same plan bytes across repeated
   builds), case-variant hotfix protected, stranded genuine copy still
   relocated, non-UTF-8 name left untouched with warning.

## Validation

- `cargo nextest run -p girpr-persistent-plan` (exact package per its
  manifest) and girpr persistent suites; clippy on touched crates.

## Out of scope

- Lossy/non-ASCII path keys generally (task 23, P-17) — this task removes
  the two places where lossiness destroys or misplaces data.
