# T06 — Fold pure assertion clusters in girpr, fetch and girsync

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Cut nextest process spawns for the largest tight pure clusters in the root
library, `girpr-fetch` and the `girsync` library, keeping every assertion and
every host-dependent skip.

## Report references (read only these)

- `docs/07-test-run-optimization-research.md:175-190` — F5, the unmerged
  clusters, their sizes and the validation rule.
- `docs/07-test-run-optimization-research.md:38-46` — A1, one process per test.
- `docs/07-test-run-optimization-research.md:48-54` — A2, cold binary load.
- `docs/07-test-run-optimization-research.md:78-87` — A6, sleeps and deadline
  guards; do not add waits.
- `docs/07-test-run-optimization-research.md:94-97` — A8, measure before/after.

## Boundary / approach

Candidate clusters named by the report (validate counts against the current
tree): the root library's `repair::*` unit tests (~212 cases) under `src/repair/`,
`girpr-fetch` (~63) under `app/fetch/`, and the `girsync` library (~197). These
suites are large: choose a bounded set of the tightest pure clusters rather than
attempting every case, and explain the selection in the report.

Group tight pure assertions into labelled single tests with a message per case
so a failure still identifies its premise. Preserve assertion messages and the
intent of doc comments. The root library has many tests pinned by
`.config/nextest.toml` overrides (host-dependent skips and clock fixtures);
those must not be renamed or merged unless the filters are updated in the same
change. Avoid log-capture users and cases whose premise needs process isolation.

## Guardrails

- No production behaviour change; repair fixtures, chunk sizes and published
  output are contracts.
- No new sleeps or longer waits (A6); no parameterized macros.
- Do not merge any test matched by a `.config/nextest.toml` override without
  updating that filter in the same change.
- Do not touch the ignored throughput cases or hand-run bridge tests.
- No references to this package or the report.

## Proposed commit breakdown

1. Fold one bounded cluster in `src/repair/`.
2. Fold a bounded cluster in `app/fetch/` or the `girsync` library.
3. Final assertion-inventory and filter check.

The breakdown is a hypothesis; regroup by suite if a different boundary is
better.

## Validation

- `cargo nextest run -p girpr --lib`, plus targeted runs for `girpr-fetch` and
  `girsync`, are green; host-dependent skips still report their skip lines.
- Report test counts and cumulative seconds before and after; check cumulative
  time dropped, not just wall time.
- Inventory every original assertion in the folded clusters and confirm it is
  still present under a label.
- Every nextest override filter still matches the same case it did before.

## Done when

The chosen pure clusters are folded into labelled tests, cumulative seconds
dropped, and no assertion, skip visibility or distinct premise was lost.
