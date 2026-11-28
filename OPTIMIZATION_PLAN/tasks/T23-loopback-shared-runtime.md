# T23 — Share one runtime in the loopback mock fixture

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Stop spinning a fresh tokio runtime and helper thread for every `ScriptedServer`
in the test-only loopback mock, without changing the synchronous `Drop`
contract callers rely on.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:464-469` — F47, a runtime per
  server and the `Drop` constraint.
- `docs/07-workspace-optimization-research.md:73-75` — A10, one process per
  test; a shared runtime only helps inside one process.

## Boundary / approach

`crates/loopback-mock/src/lib.rs:145-177` spins a current-thread tokio runtime
on a fresh helper thread for every `ScriptedServer` because wiremock's
constructors are async. Replace that with one process-wide shared runtime used
by all servers in the same test process. This helps only within a process (A10);
do not design for cross-test sharing across nextest processes.

`Drop` must stay synchronous for callers (`lib.rs:107-120`). A global runtime
must not be shut down while a server is still being dropped, and a test process
exiting must not hang waiting for it.

## Guardrails

- `Drop` remains synchronous; no test hangs on teardown.
- Server behaviour (routing, scripted responses, request counts) is unchanged.
- Test-only crate: no production behaviour changes.
- No references to this package or the report.

## Proposed commit breakdown

1. Introduce a process-wide runtime and route server construction through it.
2. Add a teardown test and measure runtime/thread creation counts.

## Validation

- Relevant `cargo nextest run` targets using `loopback-mock` are green.
- Count runtime/thread creations before/after within a test process.
- Confirm no hang or panic on process exit and on dropping the last server.
- Confirm scripted responses and request counts match existing tests.

## Done when

All `ScriptedServer`s in one test process share a runtime, `Drop` is still
synchronous, and server behaviour is unchanged.
