# 34 — Typed errors for capture manifest

- **Report:** F10, lines 540–567 (manifest sites named at lines 545–546).
  Prerequisites: task 01 (the shared wire-walk error boundary — this task
  adopts/completes the typed side of it on the capture side), task 33
  (pattern proven in assemble). Guardrails: assumption 1, lines 45–52.
- **Classification:** API/type refactor; Display bytes pinned.
- **Goal:** the manifest subsystem's string errors become a typed enum,
  integrated with the wire-walk error boundary from task 01: the proto
  leaf already returns a typed/generic error that capture maps to
  wording — this task replaces that mapping's string plumbing with the
  manifest enum, keeping every rendered message identical.

## Validate first

Re-derive after tasks 01/33: which manifest errors are still
`Result<_, String>`, which strings the walk-error mapping produces today,
and which tests pin them. Specifically verify the task-01 boundary's
current shape — if it already lands capture at a typed error, this task
shrinks to adopting it; if task 01 left capture mapping through strings,
that mapping is this task's first migration target.

## Plan (commits)

1. **Manifest error enum** mirroring today's conditions, `Display`
   reproducing current strings byte-for-byte (including walk-error
   messages produced at the task-01 boundary).
2. **Migrate call sites + boundary conversion** at the failure record,
   as in task 33. The proto leaf gains no capture-specific wording — its
   typed error stays generic, the enum owns the rendering.

## Validation

- Capture manifest suite (including the moved wire-walk tests' capture
  wiring tests) and failure/bundle suites (`cargo nextest`), clippy on
  touched crates. Wording tests unchanged-green.

## Out of scope

- Changing the proto leaf's error type or the walk itself (tasks 01–02).
- Assemble/verify/http subsystems (tasks 33, 35, 36).
