# 13 — Make the app/ vs crates/ directory convention honest

- **Report:** F6 directory-semantics paragraph, lines 423–429.
  Guardrails: assumption 3, lines 60–66 (cache locality is why the split
  exists — a move must not defeat it).
- **Classification:** pure refactor (path deps only) **or** docs-only,
  implementer's validated choice between the two outcomes below. Low
  priority; behavior: none either way.
- **Goal:** the convention "`app/` = girpr-only, `crates/` = shared" stops
  being leaky: `app/util-path` is consumed by girsync crates and
  `app/util-ini` by gircap. Either the two crates move to `crates/`, or
  the convention is documented as "`app/` means product-adjacent".

## Validate first

Re-check both crates' consumer sets from manifests + code. Price the move
honestly: ~12 manifests touched, path spelling only — but also check
whether anything (workspace member globs, docs tables, CI-ish scripts in
tree) names the old paths, and whether the move changes which profile or
feature unification applies. If the move is not purely mechanical, prefer
the documentation outcome.

## Decision point (implementer recommends, reviewer confirms)

1. **Move outcome:** relocate both crates to `crates/`, update every
   manifest path and in-tree mention, workspace members unchanged in
   count. Commit split: one crate per commit.
2. **Document outcome:** one short convention paragraph in the surviving
   place that already describes the workspace layout (validate which doc
   owns it; do not create a new doc home). No moves.

Either outcome completes the task; the summary states which was chosen
and why, and the unchosen outcome is **not** left as a follow-up unless
validation found a real blocker worth recording.

## Validation

- Workspace metadata/build check; suites of the two crates and a consumer
  from each program (`cargo nextest`); grep that no stale path remains
  (move outcome) or that the paragraph reads true against the manifests
  (document outcome).

## Out of scope

- The F6 sink/merges (tasks 10–12).
- Standalone lockfiles (report lines 431–438: no action).
