# T20 — Stream large diagnostic sidecars instead of building copies

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Avoid materialising `diff/candidates.json` and the TSV sidecars as full in-memory
documents before writing them.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:414-421` — F40, the `Value` tree,
  pretty `String` copy and the existing streaming writer.
- `docs/07-workspace-optimization-research.md:423-427` — F41, the full-String
  and full-`Vec<u8>` TSV builders.
- `docs/07-workspace-optimization-research.md:429-434` — F42, the temp-file
  trade-off that is explicitly not a task here.
- `docs/07-workspace-optimization-research.md:28-33` — A3, byte contracts.

## Boundary / approach

`tools/capture/src/select/mod.rs:1049-1107` builds a `Vec<Value>`, a nested
`json!` document and a `BTreeMap<String, usize>` of admission ranks;
`tools/capture/src/emit/mod.rs:356-360` then calls `to_string_pretty` into a
second full copy (~1.6 MB on the reference, scaling with rows). Stream typed
rows to `to_writer_pretty` and use a borrowed-key map. The codebase already has
a streaming writer (`emit/mod.rs:440-552`) and tests pin `to_writer_pretty`
byte equality with `to_string_pretty`.

`tools/capture/src/manifest/dump.rs:150-156` returns one `String` per manifest
(up to ~113k rows) and `manifest/diff.rs:687-740` builds a `Vec<u8>` inside a
`csv::Writer` before converting to `String`. Stream rows to a `BufWriter` file
to remove both full-document copies. Bytes are pinned by tests.

Do not touch the manifest full-decode temp file path (F42); that change is a
trade-off pinned by flate2 chunking assumptions and is a non-candidate.

## Guardrails

- Output bytes are identical; `to_writer_pretty` equality with
  `to_string_pretty` holds.
- Admission-rank ordering and first-match ordering are unchanged (A7).
- Sidecar schemas and file names are unchanged.
- F42's temp-file path is untouched.
- No references to this package or the report.

## Proposed commit breakdown

1. Stream `diff/candidates.json` with typed rows and a borrowed-key map.
2. Stream the TSV sidecars to a `BufWriter`.

## Validation

- Relevant `cargo nextest run` targets for capture are green.
- Compare every sidecar byte-for-byte with the current output on the reference
  bundle.
- Count peak allocation and full-document copies before/after.
- Report wall and cumulative time; the win scales with row count.

## Done when

Neither sidecar is materialised as a full document before writing, and every
byte and file name is unchanged.
