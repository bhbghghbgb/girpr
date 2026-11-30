# Docs-sync checklist state

Single source of truth for orchestration. Updated by the orchestrator in
commits separate from implementation commits. See `ORCHESTRATION.md` for the
protocol, `README.md` for ordering/checkpoints, and `FINDINGS.md` for the
research baseline that every implementing session must revalidate.

Current progress is tracked in the tables below; initial state was no task
started, no reviews done, no follow-ups, no final sweep.

## Tasks

Status values: `todo`, `in progress`, `pending review`, `completed`, `reverted`,
`skipped`.

| ID | Task file | Status | Commits | Notes |
| --- | --- | --- | --- | --- |
| T01 | `tasks/T01-root-orientation-docs.md` | completed | `README.md`: docs: revalidate the root README contract and deduplicate it; `REPAIR_FLOW.md`: docs: regenerate REPAIR_FLOW lookups and diagrams | CP1 kept both commits with no fixes. Authority and naming decisions recorded in persistent context; follow-ups F01–F04 proposed. |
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
| CP1 | T01 | done | Both T01 commits kept, no fixes. 30/30 atlas lookups resolve; spine and diagram symbols verified; 28/28 `test(cli_contract::)` pass plus help snapshot 1/1; no contract surface changed; no external references in scope. |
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
| F01 | T01 validation | The prescribed `binary(cli_contract)` nextest filter selects 0 tests; the cases live at `cli_contract::` in `tests/contracts.rs`. Use `test(cli_contract::)` in maintained validation wording. | proposed |
| F02 | T01 report | T03 stale lines: `docs/03:22` misplaces `RepairMode` in `src/config.rs` (owner is `app/repair-policy`); `docs/03:49` names only `classify_purge_path` (production form is `classify_purge_path_visible`); `docs/04:284` says `salvage_order` liveness (production entry point is `salvage_order_refs`). Converge on the naming decision in persistent context. | proposed |
| F03 | T01 report | T02 stale lines: `docs/02:54-56` says `game_dir` is created during the plan phase if missing; the current code defers `create_dir_all` to `prepare_install` in the execute half. Point at `prepare_install`. | proposed |
| F04 | T01 report | Optional structural: README's entry-point table and long module-ownership prose restate several crate boundaries; consider one canonical module map so each boundary has a single statement. | proposed |
| F05 | CP1 review | REPAIR_FLOW "How to read this atlas": the L3 bullet still lists "write-mode resolution", but the index now classifies it as L4 (#20). Make the level agreement strict in a later tidy pass (pre-existing, not introduced by T01). | proposed |
| F06 | CP1 review | Several atlas mermaid nodes embed exit codes and `--repair-mode … default auto` although the boundary sentence says nodes do not stipulate values; values agree with README, so convert labels to symbol-only form only if a literal reading is wanted. | proposed |
| F07 | CP1 review | README now carries a full copy of `conditional_extras`'s push order; if the code order changes, README must be updated in lockstep. A contract test pinning the agreement is out of scope for a docs task. | proposed |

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
- T01 decision (authoritative naming, T03 must converge): production salvage
  entry point is `salvage_order_refs` (`src/repair/reuse.rs`); `salvage_order`
  is the `#[cfg(test)]` owned form only. `RepairMode` is owned by
  `app/repair-policy` (`src/config.rs` and `src/cli.rs` only import it). The
  production purge classifier is `classify_purge_path_visible`
  (`src/repair/purge.rs`); `classify_purge_path` is the `#[cfg(test)]` wrapper.
  `game_dir` timing: the plan phase only canonicalizes; `create_dir_all` is
  deferred to `prepare_install` in the execute half.
- T01 decision (authority): `README.md` is the sole authority for CLI
  flags/defaults, exit codes, `SUMMARY` keys (including the conditional tail
  order) and operator gates; `REPAIR_FLOW.md` is a derived visual index and
  points to README or the owning symbol rather than restating values. Later
  tasks follow this; point at `docs/01:22-30` as the canonical citation rule.
- T01 constraint discovered: the prescribed `cargo nextest run -E
  'binary(cli_contract)'` filter selects 0 tests; the cases are the
  `cli_contract::` module of `tests/contracts.rs`. The equivalent working gate
  is `test(cli_contract::)`. Validation wording in later tasks should use it.
