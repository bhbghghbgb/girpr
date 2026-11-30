# T09 — Product and shared-crate code documentation

> Temporary plan: these files and `FINDINGS.md` are deleted at completion. Do
> not reference them from code or permanent docs. Validate every claim against
> the current tree before editing; stop if the task is stale or blocked.

## Goal

Make the product and shared-crate comments agree with the code and prose docs:
upstream line pins become symbol searches, the pinned-checkout caveat appears
once per project, and no stale module-ownership or tracing-version claim
survives.

## Findings references (read only these)

- `FINDINGS.md` §11 — line pins, path citations, tracing sites, upstream names.
- `FINDINGS.md` §9 — reference-project revisions and rename.
- `FINDINGS.md` §2 — naming decisions from T01.
- `FINDINGS.md` §8 — external link availability.

## Boundary / approach

Owns `//!`, `///` and explanatory inline comments in `src/`, `app/`, `crates/`
and any not owned by T05/T07 under `tools/`. Does not edit `.md` files or code.

- Convert the known upstream line pins to targeted symbol searches:
  `src/repair/purge.rs:483,540`, `src/repair/phases/post.rs:655`,
  `src/repair/file/mode.rs:24`, `src/repair/persistent_exec.rs:373,394`,
  `app/report/src/emit.rs:173`.
- Revalidate each `NOTE(starward-parity)` / parity claim against the pinned
  clone; delete or rewrite claims whose symbol is gone. Replace bare paths with
  the `rg -n 'Symbol' reference-projects/...` recipe used at
  `src/repair/purge.rs:33`, `src/repair/file/temp.rs:467`,
  `crates/proto/src/lib.rs:32`.
- Only three of ~11 comments referencing the renamed
  `src/Starward.RPC/GameInstall` tree note the rename. Add one short canonical
  caveat per file group (or a pointer to `docs/01:28-29`), not eleven copies.
  `Starward.Core/HoYoPlay/*` and Collapse paths are not part of that rename.
- Revalidate the `tracing-core 0.1.36` / "upstream `main` still affected" claim
  and keep it consistent with T07's treatment; link to one canonical entry.
- Preserve labelled historical observations and real upstream spellings such as
  `GetAvaliableGameSophonPatchManifests`; preserve byte-critical proto names
  (`chuncks`, `unknown_field6`).
- Apply T01's module-ownership decisions (`RepairMode` in `app/repair-policy/`,
  `classify_purge_path_visible` in production) to any comment that states them.

## Guardrails

- Comments only: no behavior, published bytes, schemas, key order, exit codes,
  `--help`, golden output, test names or fixture bytes. No invented hash, URL,
  version or line number. No submodule updates.

## Proposed commit breakdown

1. `docs: convert fetch and proto parity comments to symbol lookups` —
   `app/fetch/**`, `crates/proto/`.
2. `docs: refresh repair, ini, dispatch and report provenance comments` —
   `src/repair/**`, `app/util-ini/`, `app/dispatch/`, `app/report/`.
3. `docs: align shared-crate comments and the tracing caveat` — `crates/**`.
4. `docs: final product codedoc consistency pass` — pointers to T01 decisions.

## Validation

- A search for upstream `:NNN` pins over owned files finds none unless it pins
  wire bytes; every parity claim resolves in the pinned clone.
- `cargo check --workspace --all-targets --all-features` green; diff is comments
  only.

## Done when

Every upstream claim is verifiable, the rename caveat has one home per file
group, and comments agree with the root docs and the code.
