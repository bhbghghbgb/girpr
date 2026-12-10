# 10 — Sink util-counter into the report crate

- **Report:** F6 sink/merge table, lines 376–390 (util-counter row,
  line 380). Guardrails: assumption 3, lines 60–66.
- **Classification:** pure refactor (dependency-graph only).
- **Goal:** `app/util-counter` (one consumer: `app/report`) becomes a
  module inside `app/report/src/`; the workspace loses one member and one
  rustc invocation with no dependency-graph harm.

## Validate first

Confirm `app/util-counter` still has exactly one consumer
(`app/report`, per its manifest and the two use sites) and no other
workspace member depends on it. Confirm its three functions are dep-free
as reported. If a second consumer has appeared, stop and report stale.

## Plan (commits)

1. **Sink the module:** move the crate's code (and its test module) into
   `app/report/src/` as a private-or-module-scoped unit matching report's
   existing layout; update `app/report`'s uses, its manifest, and the
   workspace members list. No code changes beyond visibility fixes the
   move forces.

## Validation

- Report crate suite (`cargo nextest`), workspace metadata/build check for
  the removed member, clippy on `app/report`.
- Grep that no manifest still references the sunk crate.

## Out of scope

- The other three F6 merges (tasks 11–12) and the directory-honesty task
  (task 13) — same checkpoint, separate commits/tasks.
- Any counter semantics change.
