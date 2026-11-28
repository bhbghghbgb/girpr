# T14 — Remove persistent-plan copies, double renders and redundant writes

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Stop copying manifest bodies and paths that the caller already owns, stop
rendering the same markers twice, and skip rewriting mirrors and markers whose
bytes have not changed.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:303-308` — F28, raw manifest
  bodies cloned into mirrors.
- `docs/07-workspace-optimization-research.md:310-316` — F29, markers rendered
  twice with identical inputs and the distinct post-repair render to preserve.
- `docs/07-workspace-optimization-research.md:318-322` — F30, expected paths
  cloned twice.
- `docs/07-workspace-optimization-research.md:324-331` — F31, mirrors and
  markers rewritten on every run and the compare-before-write precedent.
- `docs/07-workspace-optimization-research.md:62-67` — A8, crash-safety
  ordering.

## Boundary / approach

`app/persistent-plan/src/plan.rs:31-36,97-108` takes `&[ManifestInput]` and
clones `input.raw` into mirrors. The caller owns the `Vec<ManifestInput>` at
`src/repair/persistent.rs:340` and discards it at `:354-361`. Consume the vector
and move `raw`/`rows`/`descriptor` instead of copying three verified bodies; this
is a public API change, so update all callers together.

At `app/persistent-plan/src/plan.rs:111`, markers are rendered and the
`base_res_version_hash` MD5 computed (`marker.rs:29`), then the caller renders
again at `src/repair/persistent.rs:362` because only `marker_paths` is returned
(`plan.rs:112`, `value.rs:98-99`). Return the rendered bytes (or share them) so
one MD5 and one render suffice. The deliberately different post-repair render
at `persistent.rs:281-310` must stay.

For F30, borrow or share an `Arc<[String]>` for expected paths at
`app/persistent-plan/src/plan.rs:114-122` and `src/repair/mod.rs:537-540`; callers
only need `&[String]`.

For F31, `src/repair/phases/post.rs:208-237` publishes every mirror and marker
through `write_atomic`, creating a temp file and renaming even when bytes are
unchanged. Follow the compare-before-write pattern at
`tools/sync/src/effective/entry.rs:327-339`. Validate the assumption that an
extra read is cheaper than a write, and preserve "marker block last" and crash
ordering.

## Guardrails

- Marker and mirror bytes are identical; the post-repair render is unchanged.
- "Marker block last" and crash-safety ordering are preserved (A8).
- No change to published plan output or error text.
- Do not touch the shared atomic helper's fsyncs (covered by T12).
- No references to this package or the report.

## Proposed commit breakdown

1. Consume `ManifestInput` and move bodies/rows/descriptors.
2. Render markers once and share the result.
3. Share expected paths via `Arc<[String]>`.
4. Add compare-before-write for mirrors and markers.

## Validation

- Relevant `cargo nextest run` targets for persistent-plan and repair are green.
- Mirror/marker bytes are byte-identical on clean and dirty fixtures.
- Repeat a run and confirm unchanged mirrors/markers are not rewritten.
- Confirm the marker block is still published last and an interrupted run
  cannot expose a half-updated set.

## Done when

Bodies and paths are moved or shared rather than cloned, markers are rendered
once per phase, and unchanged mirrors/markers are not rewritten.
