# T06 — girsync prose docs

> Temporary plan: these files and `FINDINGS.md` are deleted at completion. Do
> not reference them from code or permanent docs. Validate every claim against
> the current tree before editing; stop if the task is stale or blocked.

## Goal

Make the girsync and cache-json prose docs accurate against the code, with a
single canonical statement of the tracing-workaround discussion and no volatile
measurements in the design notes.

## Findings references (read only these)

- `FINDINGS.md` §6 — girsync prose surface.
- `FINDINGS.md` §8 — tracing-issue links and availability.
- `FINDINGS.md` §1 — authority ranking.

## Boundary / approach

Owns `tools/sync/README.md`, `tools/sync/DESIGN-NOTES.md`,
`tools/sync/cache-json/README.md` and any other `.md` under `tools/sync/`.
Does not edit Rust comments (T07).

- Revalidate cache schema, positional `postcard` codec, open/backup/publish
  protocol and CLI claims against `tools/sync/cache/`, `tools/sync/src/` and
  `tools/sync/cache-json/`; rewrite stale sections rather than patching rows.
- Keep literal-byte wire facts that tests pin; keep the property that these two
  large docs currently carry no live-world measurements.
- Fold repeated tracing-issue discussion into one canonical pointer (the shared
  external-reference statement maintained by T07/T09), keeping only the
  girsync-specific consequence here. Do not copy the four-comment explanation
  into prose.
- Check all links to README, the other tool docs and anchors within the files.

## Guardrails

- No changes to cache wire format, CLI output, exit codes, key order, tests or
  fixture bytes. No invented counts, hashes, URLs or line numbers.

## Proposed commit breakdown

1. `docs: revalidate the girsync README and CLI contract` — `README.md`.
2. `docs: rewrite girsync design notes and fold tracing duplicates` —
   `DESIGN-NOTES.md`.
3. `docs: refresh the cache-json README and cross-links` — `cache-json/README.md`.

## Validation

- Cache wire facts still match the literal-byte tests; tracing links resolve;
  no duplicate of the upstream-bug explanation remains.
- `cargo check -p girsync -p girsync-cache-json --all-targets` green.

## Done when

Claims are revalidated, one canonical statement per external fact, no volatile
numbers, all links resolve.
