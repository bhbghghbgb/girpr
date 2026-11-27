# Refactor checklist state

Single source of truth for orchestration. Updated by the orchestrator in commits
separate from implementation commits. See `ORCHESTRATION.md` for the protocol
and `README.md` for ordering, checkpoints and coverage.

Initial state: no task started, no reviews done, no follow-ups.

## Tasks

Status values: `todo`, `in progress`, `pending review`, `completed`, `reverted`, `skipped`.

| ID | Task file | Status | Commits | Notes |
| --- | --- | --- | --- | --- |
| T01 | `tasks/T01-line-reader-to-app.md` | completed | `refactor(line-reader): relocate the leaf into the app crate root` (scope `line-reader`) | Valid. Moved to `app/line-reader` with names unchanged; four consumers repointed; self-description corrected; metadata and tests clean. Proposed FU1, FU2. CP1: kept. |
| T02 | `tasks/T02-test-http-to-app.md` | completed | `refactor(test-http): relocate the leaf into the app crate root` (scope `test-http`) | Valid. Moved to `app/test-http` with names and test-only role unchanged; sole root dev-dependency repointed; overstated consumer claims corrected in leaf, root manifest and `src/test_origin.rs`; lockfile unchanged. Proposed FU3, FU4. CP1: kept. |
| T03 | `tasks/T03-cache-names-to-sync.md` | pending review | `refactor(cache-names): move and rename the leaf into the girsync tool root` (scope `cache-names`) | Valid. Moved to `tools/sync/cache-names`, renamed to `girsync-cache-names`, girsync-only edges, tempdir edge removed with filter moved to girsync test support, lockfile refreshed, `girpr-cache` reservation byte-identical. Proposed FU5, FU6. CP2: kept. |
| T04 | `tasks/T04-ownership-docs-alignment.md` | pending review | `docs(ownership): align permanent inventories with the final crate layout` (scope `ownership-docs`) | Valid. README inventory rows repointed to final paths/names, four shared leaves added, capture spec shared-leaf row extended, `docs/03` invariant still accurate, no orchestration/report references added. FU1/FU3/FU5 resolved; proposed FU8. CP3: kept. |

## Reviews

| Checkpoint | Reviews | Status | Outcome |
| --- | --- | --- | --- |
| CP1 | T01–T02 | done | T01 kept, T02 kept; no fixes or reverts; no new follow-ups; metadata and nextest clean (550 passed, 6 unrelated skips). |
| CP2 | T03 | done | T03 kept; no fixes or reverts; no mis-scoping; metadata, nextest and workspace check clean (609 passed, 0 skipped). Added FU7. |
| CP3 | T04 | done | T04 kept; no fixes or reverts; no mis-scoping; documentation-only, stale-reference and inventory sweeps clean. No new follow-ups. |

## Follow-ups

Status values: `proposed`, `accepted`, `declined`, `done`. Accepted items are
grouped into batches when treatment starts; a removed item is deleted from this
table with a one-line reason in persistent context below.

| ID | Source | Recommendation | Status |
| --- | --- | --- | --- |
| FU1 | T01 | `README.md:93` still lists `crates/line-reader/` and "shared text-reader line mechanics"; update in the docs sweep. | done |
| FU2 | T01 | Findings report still cites the old `crates/line-reader/...` path at lines 60, 125, 135-136, 256-257; annotate only if it is meant to stay current rather than historical. | proposed |
| FU3 | T02 | `README.md:57` still lists the old `crates/test-http/` path and "shared axum test-server mechanics"; update in the docs sweep. | done |
| FU4 | T02 | Findings report still cites `crates/test-http/...` historically; annotate only if it is meant to stay current (same class as FU2). | proposed |
| FU5 | T03 | `README.md:53` still lists `crates/cache-names/` and `girpr-cache-names`; flip to `tools/sync/cache-names/` and `girsync-cache-names`, keeping the `girpr-cache` reservation wording. | done |
| FU6 | T03 | Findings report cites the old path/name at lines 45, 51, 177, 192, 197, 202, 220, 251, 258-267, 279; annotate only if it is meant to stay current (same class as FU2/FU4). | proposed |
| FU7 | CP2 | Findings report line 94 (F1 inventory row) still lists `crates/cache-names` with `girpr-tempdir` as a consumer; include in T04 alignment only if the report is maintained as current (FU6 class). | proposed |
| FU8 | T04 | README has no `app/persistent-plan/` row although the crate exists and `docs/03` lists it; add one if the inventory is meant to be exhaustive. | proposed |

## Persistent context

Initial standing context, carried forward as decisions are made. Update this
section rather than relying on conversation history.

- PC1 — Ownership rule (report A3/A4): a crate is *shared* only when it has a
  direct path consumer in at least two program projects (`girpr`, `gircap`,
  `girsync`); dev-dependency edges count; location and a `girpr-` prefix are not
  evidence of sharing. These are the only three mismatches: `line-reader`,
  `test-http`, `cache-names`.
- PC2 — Invariants that outlive the moves: published bytes and the `girpr-cache`
  file-name reservation are contracts; `girpr-tempdir` must stay girsync-free;
  under A10 only `cache-names` changes prefix, not the two girpr-only leaves.
- PC3 — The report is a static reading. A task that is stale, already done or
  blocked is skipped with a reason, never forced.
- PC4 — `Cargo.lock` records package names and versions, not dependency paths:
  a location-only move leaves it unchanged, while a prefix rename (T03) must
  refresh it. Check this rather than assuming a lockfile diff.
