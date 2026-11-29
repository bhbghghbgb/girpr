# DOCS_SYNC_PLAN — package guide

This directory is a **temporary planning package** for a workspace-wide
documentation sync: prose docs, READMEs, specs, research notes, code comments
(`//!`, `///`, explanatory inline comments) and the external references in all
of them. It and `FINDINGS.md` are deleted when the work is finished, unless the
operator explicitly asks to keep them. No code, test or permanent documentation
may reference either. Any rationale that must survive is written self-contained
at its call site.

`FINDINGS.md` is a **static research baseline**, not instructions. It records
what was observed and where, so tasks can be sized. Every implementor and
reviewer revalidates the facts it cites against the current tree and the live
web. An assumption that turns out wrong is reported, not forced.

## Layout

| File | Role |
| --- | --- |
| `README.md` | This guide: coverage, ordering, checkpoints, rules. |
| `ORCHESTRATION.md` | The orchestration protocol: sessions, state, follow-ups, final sweep. Read before orchestrating. |
| `STATE.md` | The committed checklist. Single source of truth for progress. |
| `FINDINGS.md` | Research baseline with file:line ranges; revalidate before editing. |
| `tasks/T##-*.md` | One large implementation plan per documentation subsystem/project. |

## How a task file is used

A task file contains only the implementation plan for its subsystem. It names:

- the goal and boundary (which docs and which code-comment surface belong to
  it, and what is explicitly outside it),
- the exact `FINDINGS.md` ranges to read,
- guardrails: contracts and invariants that must not change silently,
- a proposed commit breakdown (one task may be several commits),
- validation guidance and a done condition.

An implementing session is given its task file **by path** plus those specific
findings ranges. It may rewrite a document, fold it into another, split it into
new files, or create a new document when that is the cleaner result. It may skip
the task or improvise inside its boundary if the findings are stale. It validates
every claim, path, line number, URL and revision before changing it; it does not
invent a "latest" commit or a plausible URL.

## Ordering and dependencies

Tasks are large and run one at a time in index order. Each covers a complete
subsystem, not a single file or link.

- `T01` owns the two root orientation documents and establishes the shared
  terminology, authority map and reference-citation convention that the other
  tasks follow. It runs first and alone.
- `T02`–`T03` cover the repair spec set: design/findings first, then shipped
  contracts and the panic audit. `T02` consumes `T01`'s authority decisions.
- `T04`–`T05` cover **gircap**: prose docs, then its code-comment surface.
  `T06`–`T07` do the same for **girsync**. The two projects are independent of
  each other but each pair is kept serial so prose and comments agree.
- `T08` covers all three research-project documentation trees; it follows
  `T02` because it cites the same reference-project sources and must use the
  same citation convention.
- `T09` covers the product and shared-crate code-comment surface, including
  every SHA-pinned source link. It follows `T02` and `T08` for the same reason.
- `T10` is the integration pass: test/infra docs and a workspace-wide external
  link/citation integrity sweep for anything no earlier task owned. It runs
  last, before the final changes review sweep described in
  `ORCHESTRATION.md` §9.

A dependency that proves unnecessary is reported by the implementor and recorded
in `STATE.md`; the orchestrator does not reorder blindly.

## Coverage map

Every findings section belongs to exactly one implementation task.

| Findings | Topic | Task |
| --- | --- | --- |
| §1–§2 | Root surface map, README duplication/test-table, REPAIR_FLOW anchor drift | T01 |
| §3 | `docs/01`–`03` design/findings/implementation | T02 |
| §4 | `docs/04`–`06` scope/bridge/panic | T03 |
| §5 | `tools/capture` prose docs | T04 |
| §11 (capture slice) | `tools/capture` code comments | T05 |
| §6 | `tools/sync` prose docs | T06 |
| §11 (sync slice) | `tools/sync` code comments | T07 |
| §7 | Three research documentation trees + test/infra READMEs | T08 (test/infra to T10) |
| §8.1, §8.4, §9, §11 (product slice) | SHA-pinned links, reference-project citations, product/shared-crate comments | T09 (T08 owns research-tree citations) |
| §8.2–§8.3, §10 | Unpinned/external availability, cross-cutting leftovers | T10 |

## Checkpoints

A review-and-fix session runs after each checkpoint, before the next task
starts. Batch size is chosen by amount of work: anchor-heavy or contract-heavy
tasks are reviewed alone or in small groups.

| Checkpoint | After task | Reviews |
| --- | --- | --- |
| CP1 | T01 | T01 |
| CP2 | T03 | T02–T03 |
| CP3 | T05 | T04–T05 |
| CP4 | T07 | T06–T07 |
| CP5 | T08 | T08 |
| CP6 | T09 | T09 |
| CP7 | T10 | T10 |

After all tasks are terminal, follow-ups are batched and treated as described
in `ORCHESTRATION.md` §5. Then **one final changes review sweep session**
reviews the whole effort, as described in `ORCHESTRATION.md` §9. This sweep is
mandatory and is not a task.

## Periodic maintenance

Not tasks, and never mixed with implementation commits:

- **Clippy/build-warning sweep** every few checkpoints and once at the end;
  record the outcome in `STATE.md`. Docs-only work should not introduce these,
  but the gate is cheap and the result is worth recording.
- **Link-integrity spot check** at a few checkpoints: follow a sample of the
  links touched so far, not just the ones the implementor says it checked.

The orchestrator decides these from the state file only. It does not research
the docs itself.

## Volatility policy — do not create fragile docs

The findings inventory deliberately contains counts, file lists and `path:line`
pointers because they were the cheapest way to locate work. They are **research
evidence, not a style to reproduce**. A rewrite that carries them forward
unchanged has only moved the staleness into a new file. Implementors should leave
the documentation more durable than they found it:

- **Prefer semantic anchors.** Name the function, type, event, flag, section or
  heading instead of a line number. Where a reader needs to find code, give a
  targeted `rg -n '<symbol or distinctive string>' <path>` query that still
  works after edits and file moves.
- **Avoid bare counts.** "22 diagrams", "53 workspace members", "3164 rows",
  "5 attempts" and similar inventory figures are the first things to rot. State
  the rule, the contract or the source instead; if a count is genuinely
  load-bearing, let one authority own it and include how to re-derive it, and
  have every other document point there.
- **SHA pins are a fallback, not a default.** A link pinned to a commit is fine
  when a claim must refer to a particular historical revision — it is far more
  stable than a branch-and-line link that silently drifts. But if the same code
  can be identified at the current revision by a symbol or a targeted query,
  prefer that over maintaining a pin and its line ranges. Never retarget a pin
  only to refresh a line number.
- **Measurements stay historical and labelled.** Recorded findings, hashes and
  byte counts are evidence with a context, not current values. Keep them in the
  authority note with that context; do not promote them into a "current" table
  in several documents.
- **Do not add inventories for their own sake.** A new doc that exists only to
  list files, counts or links should instead be a pointer to the authority plus
  a search step.

This policy applies to code comments too: replace "lived in `run.rs`" migration
stories and line-number references with the current fact and a stable lookup.

## Non-candidates — do not create tasks

- Do not change behaviour, published bytes, key order, wire/JSON schemas,
  `--help` or golden output, exit codes, error/warning text, timestamp
  spellings, test names or fixture bytes to make a doc correct. Report the
  mismatch as a follow-up instead.
- Do not hand-edit the generated `notes-short/`, `logs-short/` or
  `snapshots-short/` extracts as a way to change a finding; fix the authoritative
  note and regenerate if the tooling supports it.
- Do not rewrite captured-production-URL fixtures (§8.3) to "current" versions:
  they are evidence of a capture. Add a note that says so.
- Do not invent a commit hash, version, tag, line number or URL. In particular,
  do not retarget the Starward links to upstream head without also fixing the
  renamed `src/Starward.RPC` paths and re-deriving every cited line range
  (§8.1, §9).
- Do not update the reference-project submodules or their nested submodules as
  part of a docs task. A revision claim is about the pinned checkout unless the
  doc explicitly says otherwise.
- Do not turn `§n` prose references into markdown anchors for their own sake;
  do fix anchors that already exist but point at missing headings/files.
- Do not delete research evidence to reduce duplication; fold it into the
  authority document and record where it went.

## Rules for every session

1. Revalidate every named fact against the current tree and the live web before
   editing. The findings are static readings and may be stale.
2. Stop and report when a task is blocked, stale or already done; do not force
   a change for the sake of the plan.
3. Preserve contract surfaces listed in the non-candidates section. A change
   that alters one needs its own separate work, not a docs commit.
4. Check availability of every external link in scope and the newest revision
   of every pinned reference before updating it; see `ORCHESTRATION.md` §6.
5. One authority per fact. Where the same fact appears in several places, decide
   which document owns it and make the others point there or state the same
   thing identically.
6. Suggest follow-ups rather than implementing them outside the assigned
   subsystem.
7. Do not edit `STATE.md` or other orchestration files unless the session is the
   orchestrator.
8. Never add a code comment, test or permanent document that references this
   package or `FINDINGS.md`.
9. Apply the volatility policy above: no new bare counts or inventories, no new
   `path:line` pointers where a symbol/query would do, no repeated version or
   measurement literals, and no SHA pin used merely to preserve a line number.
