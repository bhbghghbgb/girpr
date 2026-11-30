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
| `FINDINGS.md` | Research baseline with file:line pointers; revalidate before editing. |
| `tasks/T##-*.md` | One large implementation plan per documentation subsystem/project. |

## How a task file is used

A task file contains only the implementation plan for its subsystem. It names:

- the goal and boundary (which docs and which code-comment surface belong to
  it, and what is explicitly outside it),
- the exact `FINDINGS.md` sections to read,
- guardrails: contracts and invariants that must not change silently,
- a proposed commit breakdown (one task may be several commits),
- validation guidance and a done condition.

An implementing session is given its task file **by path** plus those specific
findings sections. It may rewrite a document, fold it into another, split it
into new files, or create a new document when that is the cleaner result. It may
skip the task or improvise inside its boundary if the findings are stale. It
validates every claim, path, reference, URL and revision before changing it; it
does not invent a "latest" commit or a plausible URL.

## Ordering and dependencies

Tasks are large and run one at a time in index order. Each covers a complete
subsystem, not a single file or link.

- `T01` owns the two root orientation documents and establishes the shared
  authority map, anti-volatility rules and reference-citation convention that
  the other tasks follow. It runs first and alone.
- `T02`–`T03` cover the repair spec set: findings/design first, then shipped
  scope/bridge contracts and the panic audit. `T02` consumes `T01`'s decisions.
- `T04`–`T05` cover **gircap**: prose docs, then its code-comment surface.
  `T06`–`T07` do the same for **girsync**. Each pair is kept serial so prose and
  comments agree; the two projects are otherwise independent.
- `T08` covers all three research documentation trees plus their fixture docs.
  It follows `T02` because it cites the same reference-project sources and must
  use the same citation convention.
- `T09` covers the product and shared-crate code-comment surface, including
  every upstream source path and line pin. It follows `T01`/`T02`/`T08`.
- `T10` is the integration pass: test/infra docs and a workspace-wide external
  link/citation integrity sweep for anything no earlier task owned. It runs
  last, before the final changes review sweep in `ORCHESTRATION.md` §9.

A dependency that proves unnecessary is reported by the implementor and
recorded in `STATE.md`; the orchestrator does not reorder blindly.

## Coverage map

Every findings section belongs to exactly one implementation task.

| Findings | Topic | Task |
| --- | --- | --- |
| §1 | Documentation surface map and authority ranking | T01 |
| §2 | Root orientation: README/REPAIR_FLOW contradictions and volatile content | T01 |
| §3 | `docs/01`–`03` design/findings/implementation | T02 |
| §4 | `docs/04`–`06` scope/bridge/panic | T03 |
| §5 | `tools/capture` prose docs | T04 |
| §11 (capture slice) | `tools/capture` code comments | T05 |
| §6 | `tools/sync` prose docs | T06 |
| §11 (sync slice) | `tools/sync` code comments | T07 |
| §7 | Research trees and fixture docs (test/infra READMEs to T10) | T08 |
| §8, §10 | External availability, cross-cutting volatility | T10 (T08 checks research-tree links) |
| §9, §11 (product slice) | Reference-project revisions and product/shared-crate comments | T09 |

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

## Non-candidates — do not create tasks

- Do not change behaviour, published bytes, key order, wire/JSON schemas,
  `--help` or golden output, exit codes, error/warning text, timestamp
  spellings, test names or fixture bytes to make a doc correct. Report the
  mismatch as a follow-up instead.
- Do not hand-edit the generated `notes-short/`, `logs-short/` or
  `snapshots-short/` extracts as a way to change a finding; fix the authoritative
  note and regenerate if the tooling supports it.
- Do not rewrite captured-production-URL fixtures to "current" versions: they
  are evidence of a capture. Add a note that says so.
- Do not invent a commit hash, version, tag, line number or URL. Do not retarget
  reference-project links to upstream head without also fixing the renamed
  `src/Starward.RPC` paths and re-deriving every cited line range (§9, §11).
- Do not update the reference-project submodules or their nested submodules as
  part of a docs task. A revision claim is about the pinned checkout unless the
  doc explicitly says otherwise.
- Do not turn `§n` prose references into markdown anchors for their own sake;
  do fix anchors that already exist but point at missing headings/files.
- Do not delete research evidence to reduce duplication; fold it into the
  authority document and record where it went.
- Do not delete a dated research measurement merely because it is a number.
  An experiment's result is the finding; qualify it, do not erase it.

## Rules for every session

1. Revalidate every named fact against the current tree and the live web before
   editing. The findings are static readings and may be stale.
2. Stop and report when a task is blocked, stale or already done; do not force
   a change for the sake of the plan.
3. Preserve the contract surfaces listed in the non-candidates section. A change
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
