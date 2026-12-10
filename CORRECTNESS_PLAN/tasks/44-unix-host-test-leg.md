# 44 — Linux build break fix and Unix-only test leg

- **Source:** follow-up triage promotion (merged follow-ups on running
  Unix-only tests and the Linux-target build break).
- **Goal:** the workspace builds for a Unix target, and the Unix-only tests
  that cannot run on the Windows host (FIFO/special-file, dangling-symlink,
  lock symlink-refusal cases) actually execute somewhere reproducible.
- **Validate first:** reproduce the Linux-target break (tracing used under
  `cfg(unix)` in the util-path atomic helper with no tracing dependency),
  then fix it minimally. Inventory the Unix-gated tests that need a Unix
  host.
- **Planned changes:** fix the build break; run the Unix-only tests on a
  Unix host/CI leg if available to the session, otherwise compile-check
  them for the Unix target and report precisely what could not be executed.
- **Tests:** Unix target check/build for touched crates; Unix test cases
  executed where a Unix host is available.
- **Out of scope:** creating new CI infrastructure in-tree if none exists;
  report the hand-run command instead.
