# Docs-sync checklist state

Single source of truth for orchestration. Updated by the orchestrator in
commits separate from implementation commits. See `ORCHESTRATION.md` for the
protocol, `README.md` for ordering/checkpoints, and `FINDINGS.md` for the
research baseline that every implementing session must revalidate.

Initial state: no task started, no reviews done, no follow-ups, no final sweep.

## Tasks

Status values: `todo`, `in progress`, `pending review`, `completed`, `reverted`,
`skipped`.

| ID | Task file | Status | Commits | Notes |
| --- | --- | --- | --- | --- |
| T01 | `tasks/T01-root-orientation-docs.md` | todo | — | — |
| T02 | `tasks/T02-repair-design-docs.md` | todo | — | — |
| T03 | `tasks/T03-repair-contract-and-audit-docs.md` | todo | — | — |
| T04 | `tasks/T04-gircap-prose-docs.md` | todo | — | — |
| T05 | `tasks/T05-gircap-codedocs.md` | todo | — | — |
| T06 | `tasks/T06-girsync-prose-docs.md` | todo | — | — |
| T07 | `tasks/T07-girsync-codedocs.md` | todo | — | — |
| T08 | `tasks/T08-research-projects-docs.md` | todo | — | — |
| T09 | `tasks/T09-product-and-shared-crate-codedocs.md` | todo | — | — |
| T10 | `tasks/T10-test-infra-and-global-link-sweep.md` | todo | — | — |

## Reviews

Status values: `open`, `done`.

| Checkpoint | Reviews | Status | Outcome |
| --- | --- | --- | --- |
| CP1 | T01 | open | — |
| CP2 | T02–T03 | open | — |
| CP3 | T04–T05 | open | — |
| CP4 | T06–T07 | open | — |
| CP5 | T08 | open | — |
| CP6 | T09 | open | — |
| CP7 | T10 | open | — |

## Follow-ups

Status values: `proposed`, `accepted`, `declined`, `done`. Accepted items are
grouped into batches when treatment starts; a removed item is deleted from this
table with a one-line reason in persistent context below.

| ID | Source | Recommendation | Status |
| --- | --- | --- | --- |

## Final sweep

Status values: `todo`, `in progress`, `done`.

| ID | Status | Commits | Outcome |
| --- | --- | --- | --- |
| FS1 | todo | — | — |

## Persistent context

Decisions, discovered constraints, skip and revert reasons, accept/decline
decisions and reasons. No dates, session ids, commit hashes or machine paths.

- Initial decision: the findings report is a static research baseline. Every
  factual claim, path, line number, link and revision is revalidated against the
  current tree and the live web before it is changed; an unverifiable reference
  is left alone and reported as a follow-up.
- Initial decision: tasks are assigned by documentation subsystem/project, not
  by individual file or single link. A prose docs task and a codedocs task for
  the same tool are kept serial so their claims agree. A task may rewrite,
  fold, split or create documents inside its boundary when that is cleaner.
- Initial decision: behaviour, published output and test contracts are out of
  scope. A docs task that discovers a real code/doc mismatch reports it instead
  of changing code.
- Initial decision: no new counts, line numbers or live HTTP measurements go
  into maintained docs. A dated research observation is evidence, not a current
  value; keep it labelled or fold the finding into prose.
- Initial decision: external facts get one canonical statement; other docs link
  to it. `docs/01:22-30` already owns the reference-project citation convention
  and must not be duplicated.
- Known cross-task contradiction to resolve: `salvage_order` versus
  `salvage_order_refs`, `RepairMode` ownership and the purge classifier name
  appear differently in `README.md`, `REPAIR_FLOW.md`, `docs/03` and `docs/04`.
  T01 owns the root docs and T03 owns `docs/`; they must converge on one name.
