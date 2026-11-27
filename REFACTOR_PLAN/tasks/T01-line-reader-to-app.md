# T01 — Move `line-reader` into the girpr crate root

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Make `crates/` contain only genuinely shared crates by relocating the
girpr-only `girpr-line-reader` leaf into the product's crate root. This is a
**location-only** change: the package and lib names stay `girpr-line-reader` /
`girpr_line_reader`, matching every other crate under `app/`.

## Report references (read only these)

- `docs/10-shared-crate-ownership-findings.md:105` — F1 inventory row (girpr-only).
- `docs/10-shared-crate-ownership-findings.md:125-147` — F2, the four direct
  consumers and the overstated "shared" prose.
- `docs/10-shared-crate-ownership-findings.md:256-257` — F7, its own header and
  manifest description overstate consumers.
- `docs/10-shared-crate-ownership-findings.md:282-284` — F8, no rename indicated.
- `docs/10-shared-crate-ownership-findings.md:25-36` — A3, ownership signal.
- `docs/10-shared-crate-ownership-findings.md:76-80` — A11, workspace plumbing.

## Boundary / approach

Move `crates/line-reader/` to `app/line-reader/`. Update the workspace `members`
list, the four product path dependencies reported in F2, and `Cargo.lock`
together (A11). Expected edges to validate: `app/audio`, `app/dispatch`,
`app/persistent-plan`, `app/util-ini` currently point at `../../crates/line-reader`
and should become a sibling `app/` path. Keep the crate's public API and its
`BomPolicy` parameterization untouched: the disagreement about BOM-only files,
key shape, malformed lines and error wording stays at each caller.

Correct the crate's own self-description so it no longer claims workspace-wide
sharing; the four real consumers are all girpr's. Do not add a consumer to make
the prose true (A8), and do not relocate the pure `game_version_from_text`
helper mentioned in F2 — the earlier review declined that (F9).

## Guardrails

- No rename: the `girpr-` prefix already matches the owning project (F8).
- Published bytes are unaffected; do not change BOM handling, line numbering,
  blank-line skipping or any wording.
- Leave `tools/capture*` and `tools/sync*` untouched: no edge to this leaf exists
  there, and capture's own `[General]` first-match scan stays capture-local.
- README inventory rows are handled by T04, not by this task.

## Proposed commit breakdown

1. Move the crate directory and update workspace membership, all path
   dependencies and `Cargo.lock`.
2. Correct the crate's manifest description and module header to describe its
   actual (girpr-only) consumers.

The breakdown is a hypothesis; a different split is fine if the done condition
is met and no published byte changes.

## Validation

- `cargo metadata --no-deps` shows no `crates/line-reader` path and exactly the
  four product consumers on the new path.
- `cargo nextest` for `girpr-line-reader`, `app/audio`, `app/dispatch`,
  `app/persistent-plan`, `app/util-ini` and the root contract tests.
- Search the tree for stale `crates/line-reader` paths.

## Done when

The leaf lives under `app/`, its name is unchanged, every consumer path resolves,
and no source or permanent doc calls it a workspace-shared reader.
