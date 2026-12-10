# 28 — Split sync-cache open.rs registries from init

- **Report:** F7 bullet 2, lines 450–453. Prerequisite: task 26 (the
  shared redb leaf changes this crate's shape — re-derive seams after it).
  Guardrails: assumption 1 (cache row/published bytes), lines 45–52.
- **Classification:** pure refactor, move-only.
- **Goal:** `tools/sync/cache/src/open.rs` (1,327 prod lines; the tests
  after line 1328 stay with their code) splits so the published/hold
  registries (~635 lines) separate from `open_db`/init and the
  retain/meta helpers.

## Validate first

Re-derive the three concern ranges from current code (module docs,
`open_db`, registries, retain/meta helpers) after task 26 landed. Confirm
the registries and init are separable without a shared-state tangle; if
init reaches into registry internals pervasively, adjust the seam (e.g.
registries expose a narrow init API) or stop for that extraction and
report. Count prod vs test lines as they are now, not as reported.

## Plan (commits)

1. **Registries module:** move-only extraction of the published/hold
   registries with their tests; same-commit visibility fixes only.
2. **Retain/meta helpers:** move-only extraction if validation confirms
   the seam; `open_db` and module docs stay in `open.rs`, trimmed to
   what the residual file owns (no doc-content rewrite beyond removing
   references to moved sections — the docs trim is task 38).

## Validation

- girsync-cache suite (`cargo nextest`), clippy on the crate. Cache
  open/publish/hold contract tests pass unchanged.

## Out of scope

- Any schema, registry-semantics, or row-byte change (task 26 owns the
  leaf; this task only rearranges files).
- Splitting the inline test module into separate files as a goal in
  itself (house style is inline tests, F12 line 705 — tests move with
  their prod code only).
