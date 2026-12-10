# 38 — Trim repeated paragraphs and stale archaeology in hot files

- **Report:** F11 bullets 3–4, lines 598–612. Guardrails: F11 keep list,
  lines 629–632 — invariant/residual warnings tests pin, the exit-code
  contract, and user-visible clap help docs are **not** trimmed.
- **Classification:** pure docs/comments refactor. No behavior risk; runs
  last among code-adjacent work so comment edits cannot conflict with
  moves (report suggested order, lines 794–795).
- **Goal:** in the hot files, each paragraph is stated once at its owning
  item, and stale "moved from … / since R-7 / used to …" archaeology is
  rewritten as present-tense invariant statements.

## Validate first

Work from the report's list, re-derived against current files (many have
moved in tasks 15–20 — find the text, not just the file): `file/mod.rs`
header restating `inplace.rs` and docs/02 step 6, the conservative-reuse
enumeration stated twice, the `kept_bytes` paragraph repeated 20 lines
apart, Starward parity blocks duplicated between `file/mod.rs` and
`temp.rs`, `repair/mod.rs` phase order restated at three doc sites,
"moved byte-for-byte" headers duplicating the `use` blocks below them,
ticket references, "used to / old pass" notes, and the self-described
stale TODO kept to avoid churn (report line 610–611: do the rename or
delete the note — decide by what the code now does).

## Plan (commits)

One commit per file/area touched. For each repetition: keep the statement
at the owning item (the item whose invariant it is), replace other copies
with a one-line pointer or delete if the owning statement fully covers
them. For archaeology: rewrite history into the present-tense invariant
it was protecting; if no invariant survives, delete. Help-text docs in
`cli.rs` `Args` are excluded entirely (byte-snapshotted).

## Validation

- Docs/comments only: verify with a tree grep that each kept statement
  appears exactly once and no unique invariant text was lost (diff review
  is the test here). Run the root-package suite once if any doc lives on
  a public item whose rustdoc is doctested — report what was run.
- Confirm no `#[cfg(test)]` driver rationale (the wiring-test comments
  guarding labeled seams) was trimmed: those are load-bearing.

## Out of scope

- Manifest/lib.rs/nextest trims (task 37) and markdown trims (task 39).
- Any comment that documents a deliberate re-validation or a pinned
  residual (report lines 360–366, 629–632): keep verbatim.
