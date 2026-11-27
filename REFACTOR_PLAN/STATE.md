# Refactor checklist state

Single source of truth for orchestration. Updated by the orchestrator in commits
separate from implementation commits. See `ORCHESTRATION.md` for the protocol
and `README.md` for ordering, checkpoints and coverage.

Initial state: no task started, no reviews done, no follow-ups.

## Tasks

Status values: `todo`, `in progress`, `pending review`, `completed`, `reverted`, `skipped`.

| ID | Task file | Status | Commits | Notes |
| --- | --- | --- | --- | --- |
| T01 | `tasks/T01-line-reader-to-app.md` | todo | — | — |
| T02 | `tasks/T02-test-http-to-app.md` | todo | — | — |
| T03 | `tasks/T03-cache-names-to-sync.md` | todo | — | — |
| T04 | `tasks/T04-ownership-docs-alignment.md` | todo | — | — |

## Reviews

| Checkpoint | Reviews | Status | Outcome |
| --- | --- | --- | --- |
| CP1 | T01–T02 | open | — |
| CP2 | T03 | open | — |
| CP3 | T04 | open | — |

## Follow-ups

Status values: `proposed`, `accepted`, `declined`, `done`. Accepted items are
grouped into batches when treatment starts; a removed item is deleted from this
table with a one-line reason in persistent context below.

| ID | Source | Recommendation | Status |
| --- | --- | --- | --- |
| — | — | none yet | — |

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
