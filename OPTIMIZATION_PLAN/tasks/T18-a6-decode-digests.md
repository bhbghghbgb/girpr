# T18 — Record A6 digests during the memoized decode

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Make one blob read and decode serve both the rebuild and A6, instead of reading
and decompressing the same blob twice, while keeping A6 an independent check of
the stored bytes.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:385-392` — F37, the duplicate
  blob read/decode, the digest-recording idea and the streaming alternative.
- `docs/07-workspace-optimization-research.md:57-60` — A7, deterministic decode
  and first-match ordering.
- `docs/07-workspace-optimization-research.md:28-33` — A3, A16/A6 strings and
  ordering are contracts.

## Boundary / approach

`tools/capture/src/verify/checks.rs:32-50,98,136-154` uses `std::fs::read` to
hold an entire blob in memory and calls `zstd_measure`;
`tools/capture/src/verify/materialize.rs:251,313` decodes the same blobs again
for the rebuild. Record compressed and decompressed digests during the
memoized decode so one read/decode serves both, and use the streaming
`zstd_measure_from` path (`tools/capture/hash/src/lib.rs:594-617`) to cut peak
RSS where it fits.

This task follows T17 because it consumes the memoized-decode shape of the
rebuild-only path, but it can stand alone if T17 is skipped. Do not assume the
new shape exists; validate the current code first.

## Guardrails

- A6 must stay an independent check of the **stored** bytes; recording digests
  during decode must not make it trust the rebuild output.
- Identical A6 strings and ordering in output (A3).
- Peak RSS should go down, not up; do not hold whole blobs longer than today.
- A16 proof and the full-verify path are untouched.
- No references to this package or the report.

## Proposed commit breakdown

1. Record compressed/decompressed digests in the memoized decode.
2. Have A6 consume them and use the streaming measure path where applicable.
3. Update/verify the pinned output strings and ordering tests.

## Validation

- Relevant `cargo nextest run` targets for capture are green, including A6 and
  A16 checks.
- Compare output strings and row ordering with the current verifier on the
  reference bundle; they must match exactly.
- Count blob reads/decompressions before/after; expect roughly half.
- Report peak RSS before/after.

## Done when

Each blob is read and decoded once for rebuild plus A6, A6 still checks the
stored bytes with identical strings and ordering, and peak RSS is not increased.
