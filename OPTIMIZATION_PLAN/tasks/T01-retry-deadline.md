# T01 — Bound total retry sleeping per file

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Make a permanently failing file fail in seconds rather than after roughly two
minutes of nested retry sleep, without silently changing attempt contracts or
published failure text. Correct the stale backoff documentation that currently
biases performance reasoning.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:85-92` — F1, the nested file/blob
  retry amplification and the existing `--fail-fast` cap.
- `docs/07-workspace-optimization-research.md:195-198` — F14, the stale
  "1+2+3+4 s" / "linear backoff" descriptions.
- `docs/07-workspace-optimization-research.md:42-48` — A5, the real backoff
  policy, hard-coded attempt counts and pinned test hit counts.
- `docs/07-workspace-optimization-research.md:28-33` — A3, warning/error text
  and `--help` output are contracts.

## Boundary / approach

Start at the nested file-attempt → blob-attempt loops documented at
`src/cli.rs:226-231`, `src/repair/file/mod.rs:107-108` and
`app/fetch/src/sophon/stream.rs:646-652`, together with the retry driver and
policy in `crates/retry-driver/src/lib.rs` and `crates/retry/src/lib.rs`.
Introduce a shared deadline or a collapsed inner budget so the total sleep for
one file is bounded independently of the nesting. A CLI control for attempts or
base delay is an option only if its `--help` text is updated in the same change;
do not add one merely to have a knob. `--fail-fast` already caps a file to one
attempt and must keep doing so.

Correct `app/fetch/src/sophon/stream.rs:646` and
`docs/04-scope-limitation-spec.md:503` to the actual jittered exponential
policy (A5). This is a documentation fix only; do not change the policy to
match the old text.

Validate the exact loop nesting and attempt constants before choosing the seam;
the report is a static reading and those lines may have drifted.

## Guardrails

- Attempt counts and hit counts pinned by existing tests are contracts; any
  intentional change updates those tests in the same commit.
- The first error and its ordering through the nested loops must survive.
- No change to warning/error text, exit codes or `--help` without updating the
  contract tests and docs in the same change.
- Keep the retry driver's no-sleep-after-last and immediate-fatal rules
  (`crates/retry-driver/src/lib.rs:88-126`, `crates/retry/src/lib.rs:130-147`).
- Do not add sleeps or longer waits anywhere.
- No references to this package or the report.

## Proposed commit breakdown

1. Add the shared deadline/budget seam and thread it through the nested file
   and blob retry loops.
2. Adjust attempt/hit-count tests and any contract/help text affected.
3. Correct the two stale backoff descriptions.

The breakdown is a hypothesis; the seam may be a single commit if small.

## Validation

- Run the relevant `cargo nextest run` targets for repair, fetch and the retry
  crates; all green.
- Inject a permanently failing file with a local mock and measure total sleep
  before/after; confirm fail-fast still performs one attempt.
- Confirm the pinned attempt/hit assertions still express the intended policy,
  not just a rewritten expectation to match new behaviour.
- Confirm the doc text matches `BackoffPolicy::real()`.

## Done when

Total retry sleep for a failing file is bounded by an explicit budget, the
pinned contracts still hold or were updated in the same change, and both stale
descriptions describe jittered exponential backoff.
