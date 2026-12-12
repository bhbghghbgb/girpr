# Guardrails — negative findings and deliberate non-tasks

Source: the report's negative findings (lines 389-466), plus scope
decisions in its method section (lines 16-35). Pass the relevant
bullet(s) to a session whenever its task touches adjacent material.
These areas are already well-shaped for HDD or deliberately structured;
re-landing, "cleaning up", or restructuring them is out of scope for
every task unless a task file explicitly says otherwise. "Do not churn"
applies to the mechanisms and facts, not to a task file's explicitly
scoped, measured change around them.

## Already well-shaped — do not churn

- **Cargo profiles.** Test profile `debug = 0`, `codegen-units = 4`,
  `incremental = false`; dev keeps `line-tables-only` to shrink per-edit
  binary copies; bench overrides LTO/strip. Incremental-off is a
  deliberate, documented disk bound, not an oversight. `rust-lld` is the
  configured MSVC linker. Revisit none of these without new measurements
  (report lines 391-399). No task file proposes changing them.
- **Grouped test roots.** `autotests = false` with one root per group is
  already applied in girpr, gircap, and girsync. T09/T10 cover only the
  remaining root-count candidates; the two gircap roots pinned by
  nextest name filters (`case_coverage`, `differ_smoke`) must stay
  separate — merging them moves cases out from under pinned
  `success-output` overrides.
- **Nextest process isolation + scratch policy.** Random-named per-test
  trees under one recognizable root, removed on drop, are what make the
  suite safe under both nextest and threaded `cargo test`. Tasks trim
  syscalls around this (T07/T08); none removes the isolation.
- **Existing fsync skips.** `GIRPR_TEST_NO_FSYNC` (runner setup script,
  forwarded to spawned binaries) already covers the `config.ini` durable
  write; girsync's copy flush is skipped by default in its harness.
  Remaining unconditional flushes are redb commits (T05/T13) and the
  cache publish (T04) — conversion or a scoped seam only.
- **In-memory cache seam exists and is used.** The `*_mem` runners and
  `forget_memory_cache` are in place; T03 is only about leftover
  file-backend call sites.
- **Paused clocks where they fit.** Sophon-stream deadline cases and the
  report ticker already use `start_paused`; retry tests inject a
  recording sleeper. These are the model for T12, not targets.
- **Measurements stay out of the gate.** Throughput cases are
  `#[ignore]`d and env-sized; the criterion bench is a standalone
  package; the full-capture `bundle_shapes` cases are `#[ignore]`d in a
  standalone package; the artifact bridge is `#[ignore]`d and hand-run.
  None needs scale reductions for gate time (T14 touches only bench
  fixture churn, and only with its header stating what it now measures).
- **Binary spawns are already downshifted where safe.** `cli_contract`,
  girsync `output.rs`, and gircap's layout suite already classify most
  cases in-process and spawn the real binary only for process-level pins
  (exit codes, argv handling, child env). Remaining spawns pin
  process-level contracts by design: no task removes one without
  replacement coverage, and no seam may become a pretext to spawn more.
- **Persistent fixtures are already minimal.** Canonical inputs total a
  few dozen KB and reach tests via `include_bytes!`/`include_str!` at
  compile time — no per-test copying from disk. Nothing to win.
- **Doctests.** Nextest cannot run them; the two lib-doc examples are
  mirrored by unit tests. Duplicated assertion text, zero extra gate
  builds; not worth restructuring.
- **Python probe.** Called only by the two python-gated suites; under
  nextest each test is its own process, so caching cannot help the gate.
  Leave it.

## Deliberate non-tasks and hard edges

- **No alternate-disk proposals.** The host disk is the constraint;
  solutions live in build/test shape, not in moving `target/` or temp to
  another device. T02 shares the existing target directory; it does not
  relocate it.
- **Production durability is a contract, not overhead.** Fast-resume and
  redb-batch writers pin `Durability::Immediate`, with leaf-level tests
  asserting it; girsync's cache publish flushes before its final name as
  its atomicity argument. Test-only relaxation (T05/T13/T04) must never
  touch the production commit/publish paths, and each path keeps at
  least one case at production durability where T13/T04 scope it.
- **Cases asserting the artifact stay on the real path.** Girsync cases
  that assert the cache *file's* bytes or existence stay on the file
  backend (T03); cases that run two commands on one folder expecting a
  cold cache call `forget_memory_cache` (T03/T04).
- **Pinned binary names are pins.** Nextest `success-output` overrides
  name binaries (`case_coverage`, `differ_smoke`, and others in
  `.config/nextest.toml`); any root merge or rename must re-verify every
  override still matches its cases, not assume it.
- **`TempDir::absent`'s guarantee stands.** Its probe exists so the
  handed-out name was free under the root even against a killed run's
  leftovers. Leave `absent` alone unless T07 measures otherwise and
  defends a replacement guarantee.
- **Standalone-workspace property is load-bearing.** The bench /
  manual-tests / I/O-profile packages are separate workspace roots so
  the main gate cannot reach them. Sharing a target directory (T02)
  must not change that; re-verify, do not assume.
- **Report method is not a task.** Counts are scale only and must not be
  copied into retained docs or STATE.md; speedups were not measured.
  Every task times its own affected gate before/after.
- **Citation rules are standing, not a task.** File/line citations only
  in temporary report/plan files; retained docs cite own code by symbol
  plus targeted lookup and referenced projects only by pinned commit
  hash (line numbers where a focused scope is wanted) with a GitHub
  link. No task re-decides this.
