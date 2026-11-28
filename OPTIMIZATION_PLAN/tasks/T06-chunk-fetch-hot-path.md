# T06 — Shrink per-chunk URL and decoder work in the fetch hot path

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Reduce per-chunk parsing, validation and decoder allocation so a file with
~10⁵ chunks does not repeat the same URL work and decoder setup on every chunk
and every retry. Raise the HTTP idle pool cap to match peak concurrency without
raising the active window.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:154-162` — F9, repeated
  `url_base`, `join_blob`, validation and base re-parsing, and the shared-prefix
  assumption.
- `docs/07-workspace-optimization-research.md:164-172` — F10, the idle pool cap
  versus `--jobs × CHUNK_FETCH_WINDOW`.
- `docs/07-workspace-optimization-research.md:190-193` — F13, a fresh zstd
  decoder per chunk and the API-reset caveat.
- `docs/07-workspace-optimization-research.md:69-71` — A9, `unsafe_code = deny`.
- `docs/07-workspace-optimization-research.md:28-33` — A3, byte contracts.

## Boundary / approach

In `app/fetch/src/sophon/stream.rs`, `url_base(url_prefix)` is called per chunk
at `:441-449`, and each attempt calls `join_blob` at `:497-501`, which re-runs
six `validate_blob_id` checks (`:685-700`), `Url::join` and two assertions
(`:707-720`). `crates/request-url/src/lib.rs:118-137` re-parses the base each
time. Hoist the parse/validation to one operation per file using
`PlannedFile::url_prefix` (`src/repair/file/mod.rs:679`, `temp.rs:753`), while
running the security checks at least once per blob id. Validate the
shared-prefix assumption before relying on it.

At `app/fetch/src/hyp.rs:293-298`, raise or derive `pool_max_idle_per_host`
from `--jobs` so surplus connections are returned to the pool instead of
closed. Do not change the active fetch window; an oversized idle pool is only
harmless if concurrency is unchanged.

For F13, check whether zstd 0.14.5 exposes a reset that preserves the configured
dictionary/window before reusing a decoder (`stream.rs:593-598`). If it does
not, stop that piece and report it as a follow-up instead of changing decoder
parameters. No `unsafe` leaf without a separate crate, explicit lint exception
and measurement.

## Guardrails

- Security validation still runs at least once per blob id; no bypass.
- First-sighting/first-match ordering is published behaviour (A7).
- HTTP active window and on-disk bytes unchanged.
- No `unsafe_code` exception without explicit justification.
- No references to this package or the report.

## Proposed commit breakdown

1. Hoist URL base parse and blob-id validation to one per file.
2. Derive the idle pool cap from `--jobs`.
3. Reuse the zstd decoder only if the API supports a safe reset.

## Validation

- Relevant `cargo nextest run` targets are green.
- Invalid blob ids are still rejected with identical error text.
- Measure parse/validation call counts and decoder allocations before/after;
  report wall and cumulative time.
- Confirm the active connection count is unchanged at default and high `--jobs`.

## Done when

URL work is once per file rather than per chunk per retry, the idle pool cap
matches peak concurrency without raising it, and decoder reuse is either
implemented with a safe reset or explicitly deferred.
