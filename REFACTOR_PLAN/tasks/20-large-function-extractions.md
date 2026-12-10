# 20 — Extract the large-function sections in jobs, cli, metadata

- **Report:** F3 large-function map, lines 198–205 and 222–225.
  Prerequisites: task 06 (jobs helpers), task 07 (cli endpoint sections),
  task 15 (repair split may have moved some of this code — re-derive
  locations). Guardrails: negative findings, lines 735–773.
- **Classification:** pure refactor if move-only per section. Unlike the
  file splits, sections are extracted as functions — each extraction must
  be a verbatim relocation of a branch/comment-delimited section, not a
  rewrite.
- **Goal:** `jobs.rs::run_units` loses its ctx-build and tick-budget
  sections to helpers; `cli.rs::into_ctx` loses its remaining
  resume/fingerprint-resolution section (endpoint resolution already
  extracted by task 07 — do not redo it); `metadata.rs::fetch` loses its
  local-reads wave and build wave to helpers.

## Validate first

For each function, re-confirm the section boundaries (the
branch/comment-delimited structure the report describes) and that the
section is verbatim-relocatable: no captured mutable state that would
force a signature redesign. Where a section turns out not to be cleanly
relocatable, drop just that extraction and report it — partial completion
is a valid outcome. `into_ctx`'s range checks were helper-ized in
task 07; confirm what actually remains.

## Plan (commits)

One commit per extracted section (up to five): jobs ctx-build, jobs
tick-budget, cli resume/fingerprint resolution, metadata local-reads
wave, metadata build wave. Each commit: verbatim section → new function,
call site replaced, tests unchanged. Section-selection order is the
implementer's; commit messages describe the section, not this plan.

## Validation

- Root-package suites for jobs/cli/metadata (`cargo nextest`), clippy on
  the root package. Tick-budget, resume-load, and fetch-wave contract
  tests pass unchanged — they are the behavior pin for verbatim moves.

## Out of scope

- The `build_and_assert_plan` / `execute_phase` / `store` / `prepare`
  bodies (report lines 200–205): no extraction was specified for them
  beyond the file splits; suggest as follow-up only if a seam is obvious.
- Endpoint/range helpers (task 07) and recorder/fail-fast helpers
  (task 06) — reuse, do not re-extract.
