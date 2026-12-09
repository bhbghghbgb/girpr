# 23 — Path-shape, `config.ini` and BOM leaf leftovers

- **Report:** P-08, lines 369–375; P-12, lines 391–396; P-13, lines 397–403;
  P-15, lines 413–416; P-16, lines 417–420; P-17, lines 421–425. Guardrails:
  negatives, lines 1034–1038, 1056–1077.
- **Goal:** server paths with control characters fail as bad metadata at the
  shape layer; `config.ini` reading/writing is BOM- and whitespace-consistent
  in both directions; `clear_readonly` never follows a link to its target;
  the persistent NDJSON reader tolerates a BOM like its sibling readers.
  P-17 (lossy/non-ASCII keys) is acknowledged-residual: close it as
  documented or improve it only if a cheap sound win exists.

## Validate first

Re-read `crates/path-shape` (`Control` only under `Strict`),
`app/util-path/src/path.rs` + `readonly.rs`, `app/util-ini/src/ini.rs`
(reader BOM policy, whitespace version, writer header recognition),
`app/persistent-plan/src/manifest.rs` BOM policy, and the audio/config-list
readers that already strip BOM (the consistency model). Probe each cited
shape: `\t`/`\n` in a server rel under `Normalizing`; `game_version=   `
shadowing a valid earlier line; BOM'd `[Launcher]` section rewrite losing
keys; `[General] ; comment` header dropped; BOM'd NDJSON first row;
symlink passed to `clear_readonly`.

## Plan (commits, one per sub-item)

1. **P-08 control chars:** reject control characters in `clean_rel` for the
   girpr normalization mode (or at the girpr call sites if the leaf's
   `Strict` split is deliberate for other consumers — check consumers
   first); extend exe-stem validation likewise. Fail as bad metadata, not
   at sink time.
2. **P-12 whitespace version:** treat whitespace-only `game_version` as
   absent (trim before the emptiness test), so it can't shadow a real one
   under last-match-wins.
3. **P-13 ini writer:** recognise BOM-prefixed and comment-suffixed section
   headers (strip BOM before header test; allow trailing comment) so
   rewrites preserve sections/keys; reader must also see a BOM'd first
   `game_version=` line. Preserve last-wins/first-seen-spelling semantics
   (negatives lines 1062–1064).
4. **P-16 NDJSON BOM:** strip BOM in the persistent manifest reader like
   audio/config-list readers; keep all other row validation identical.
5. **P-15 `clear_readonly`:** refuse symlink arguments at the leaf
   (`symlink_metadata` check) instead of following to the target.
6. **P-17:** document the residual precisely at `path_key` (lossy collapse,
   ASCII-only fold on Windows) if no sound cheap fix exists; do not churn
   keying semantics this late in the sequence for a theoretical edge.

## Validation

- Leaf suites: `cargo nextest run -p girpr-util-ini`, `-p girpr-util-path`,
  persistent-plan suite, path-shape suite; girpr ini/audio suites if
  touched; clippy per crate.

## Out of scope

- Task 18's contained-join resolution, task 20's persistent determinism
  fixes (coordinate: both touch util-path/persistent-plan — keep commits
  separable for the checkpoint review).
