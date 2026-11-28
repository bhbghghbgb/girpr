# T02 — Classify deterministic failures as fatal and transient statuses as retryable

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Stop spending a full retry budget on deterministic protobuf decode failures,
and stop failing a whole run on a transient HTTP status from a JSON API. The
first is a clear win; the second is a deliberate tradeoff against current
fail-fast and must be decided explicitly, not assumed.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:94-100` — F2, MD5-first verify
  then retrying any parse error, and the JSON/persistent precedent for `Fatal`.
- `docs/07-workspace-optimization-research.md:102-108` — F3, JSON APIs
  bypassing the shared retryable-status classifier, and the budget tradeoff.
- `docs/07-workspace-optimization-research.md:42-48` — A5, attempt counts and
  pinned hit counts.
- `docs/07-workspace-optimization-research.md:28-33` — A3, error text is a
  contract.

## Boundary / approach

In `app/fetch/src/sophon/stream.rs:205-222`, keep the decompressed-MD5 check
first (it is the established policy) and map a parse failure of already verified
bytes to `Fatal`, mirroring `app/fetch/src/hyp.rs:390-400,485-495` and
`app/fetch/src/persistent.rs:161-165`. Deterministic input cannot be fixed by
re-requesting the same body.

For JSON APIs at `app/fetch/src/hyp.rs:357-369` and `:460-469`, route statuses
through the shared classifier in `crates/retry/src/lib.rs:26-41` so 408/429/5xx
become retryable, as they already are on the blob and persistent paths
(`app/fetch/src/sophon/stream.rs:173-179,506-509`,
`app/fetch/src/persistent.rs:135-145`). Keep any retry budget small and bounded;
the report notes this is availability versus fail-fast, not a pure win. If a
bounded budget cannot be justified, leave the path fail-fast and report it as a
follow-up rather than adding a speculative one.

Check current classifier and call-site shape first; line numbers are from the
report checkout.

## Guardrails

- Verify-before-parse ordering and the exact failure text must stay identical.
- First-error ordering and existing attempt/hit assertions must survive unless
  intentionally changed with their tests in the same commit.
- Do not turn deterministic errors into a slower loop; do not retry parse
  failures after a successful checksum verification.
- No silent change to warning/error text, exit codes or published output.
- No references to this package or the report.

## Proposed commit breakdown

1. Map deterministic decode failures to `Fatal` with a regression test using a
   malformed but checksum-correct body.
2. Route JSON API statuses through the shared classifier with a bounded budget
   and tests for an injected transient status.

The two pieces are independent and may be split or combined.

## Validation

- Relevant `cargo nextest run` targets for fetch are green.
- A malformed verified manifest produces one request, not five, and keeps the
  same error text.
- An injected 503 on `getGameConfigs` / `getBuild` / `getPatchBuild` no longer
  fails the run outright, with the retry count explicitly bounded.
- Attempt/hit counts asserted by existing tests are unchanged or updated with
  a stated reason.

## Done when

Deterministic verify/parse failures are fatal at the first attempt, transient
JSON statuses are handled by a bounded policy (or the change is deliberately
declined with a follow-up), and all failure-text contracts hold.
