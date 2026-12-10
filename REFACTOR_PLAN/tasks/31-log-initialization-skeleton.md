# 31 — Shared log-initialization skeleton in the log leaf

- **Report:** F7 bullet 4, lines 464–473. Prerequisites: task 30 (wrapper
  deletion landed independently). Guardrails: F12 per-binary log contract
  tests, lines 678–684; assumption 1 (log bytes), lines 45–52.
- **Classification:** API refactor in `crates/log`; log bytes are contract.
- **Goal:** the ~25–35-line init sequence re-assembled per program
  (`env_options` + `emit_env_warnings` + `LogPlan::resolve` +
  `subscriber_for` + `try_init` + `announce_log_file!`) becomes one
  parameterized sequence in the log leaf. Legitimate per-tool differences
  (Text/Json format, `SpanFields`, girsync's `redb=warn` directive,
  girpr's static `WORKER_GUARD` vs tools' owned `LogGuard`) become
  explicit parameters; guard ownership stays per-program.

## Validate first

Read all three call sites (girpr `logging.rs`, gircap `logging/mod.rs`,
girsync `logging.rs` -- re-derive paths) and the leaf's `install.rs`.
Difference-list every non-shared step before designing the parameter
surface. If a difference is not parameterizable without leaking one
program's policy into the leaf (assumption 3), that step stays
caller-side — the skeleton covers only the truly shared prefix/suffix.
Re-check the per-binary contract tests that pin default log file and
help naming: they must pass without modification.

## Plan (commits)

1. **Leaf API:** add the parameterized init sequence to `crates/log`
   (format, span fields, directives, guard-ownership shape as
   parameters/defaults), with the existing log tests driving.
2. **Adopt at the three call sites**, one program per commit, deleting
   each re-assembled copy. Log file naming, env vars, warning text and
   announce lines byte-identical at all three.

## Validation

- Suites: log leaf, girpr logging, gircap logging, girsync logging
  (`cargo nextest`), clippy on touched crates.
- The three-binary contract tests
  (`the_default_log_file_follows_the_build_it_built_from` ×3 and friends)
  pass unchanged.

## Out of scope

- Changing any program's log format, defaults, directives, or guard
  ownership model.
- The `AppendFile` deletion (task 30, already landed).
