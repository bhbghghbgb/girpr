# T22 — Small per-request and per-key allocation pass

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Remove a few small, high-count allocations: the two-pass hex normalize, the
per-request timestamp string and header clones, and the serializer used to
render a three-value slug. This task is worthwhile only as a wider allocation
pass; do not treat any single piece as a standalone win.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:272-277` — F24, the double scan
  in `normalize_hex` and the in-place alternative.
- `docs/07-workspace-optimization-research.md:445-450` — F44, per-attempt RFC
  3339 strings and request-record clones at ~113k requests.
- `docs/07-workspace-optimization-research.md:452-454` — F45, `to_string` for a
  three-value slug.
- `docs/07-workspace-optimization-research.md:28-33` — A3, key bytes and request
  log schemas are contracts.

## Boundary / approach

`crates/digest/src/lib.rs:120-124` calls `bytes().any(ascii_uppercase)` and then
allocates a lowercase `String`; `String::make_ascii_lowercase` folds in place in
one pass with no allocation and identical bytes. It is called three times per
chunk by `tools/capture/src/manifest/proto.rs:118,160,161`.

`tools/capture/http/src/fetcher.rs:1142-1154` allocates an RFC 3339 `String` per
HTTP attempt via `http/log.rs:248-250` → `crates/time/src/lib.rs:35-42`, and
clones `url`, `final_url`, `range` and headers into each `RequestRecord`. Use a
stack buffer written into the record's own storage to remove one allocation per
request without changing the log schema.

`tools/capture/src/verify/list.rs:258-261` uses `serde_json::to_string` to
render a three-value slug; replace it with a `match`/`as_str` to avoid a
serializer and allocation per bundle.

## Guardrails

- Hex key bytes, request-log bytes and slug text are identical.
- No change to log schema or timestamp spelling (A3).
- Do not add `unsafe`; the workspace denies it (A9).
- No references to this package or the report.

## Proposed commit breakdown

1. Fold hex normalization in place.
2. Remove the per-request timestamp allocation and avoidable clones.
3. Replace the slug serializer.

Combine as convenient; the whole task may be one commit.

## Validation

- Relevant `cargo nextest run` targets for digest, capture and capture-http are
  green.
- Key bytes and request-log bytes are identical on existing fixtures.
- Count allocations on a large manifest/request sample before/after.
- Drop any piece that adds complexity without a measurable allocation change.

## Done when

The three allocation sources are removed with identical bytes and schemas, or
any unproductive piece is explicitly left out with a reason recorded.
