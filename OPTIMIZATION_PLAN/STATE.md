# Optimization checklist state

Single source of truth for orchestration. Updated by the orchestrator in commits
separate from implementation commits. See `ORCHESTRATION.md` for the protocol
and `README.md` for ordering, checkpoints and coverage.

Initial state: no task started, no reviews done, no follow-ups.

## Tasks

Status values: `todo`, `in progress`, `pending review`, `completed`, `reverted`, `skipped`.

| ID | Task file | Status | Commits | Notes |
| --- | --- | --- | --- | --- |
| T01 | `tasks/T01-proto-build-script-rerun.md` | completed | `build(proto): scope codegen rerun to the proto input` (crates/proto/build.rs) | Follow-up FU1 proposed. |
| T02 | `tasks/T02-target-tree-hygiene.md` | completed | `build: bound dev-profile debug info and document target cleanup` (Cargo.toml, README.md, tests/scripts/io-profile/README.md) | Follow-ups FU2, FU3 proposed. Debugger source-line resolution unverified here. |
| T03 | `tasks/T03-all-features-gate.md` | completed | `docs: narrow the canonical nextest gate to the workspace default` (README.md) | Follow-up FU4 proposed. |
| T04 | `tasks/T04-girsync-cache-cold-load.md` | completed | `test(girsync-cache): fold cache-size parsing cases into one process` (tools/sync/cache/src/db/backend.rs) | Follow-up FU5 proposed. No concurrency override committed (wall regression). |
| T05 | `tasks/T05-pure-clusters-capture.md` | completed | `test(capture): fold pure assertion clusters in gircap and gircap-http` (tools/capture/src/verify/tests.rs, tools/capture/src/emit/index.rs, tools/capture/src/verify/materialize.rs, tools/capture/http/src/tests.rs) | Follow-ups FU8, FU9, FU10, FU11 proposed. Symlink-skip cases kept separate. |
| T06 | `tasks/T06-pure-clusters-girpr-sync.md` | completed | `test(repair): fold ceiling assertion cases into one process` (src/repair/scope/limits.rs); `test(fetch): fold pure HYP assertion cases into one process` (app/fetch/src/hyp.rs); `test(girsync): fold pure path and key cases into one process` (tools/sync/src/util.rs) | Follow-ups FU12, FU13, FU14 proposed. No nextest override touched; host-stamp and socket/deadline cases kept separate. |
| T07 | `tasks/T07-bounded-window-dedup.md` | completed | `test(capture-http): drop duplicate window/cancel proofs, keep one wiring smoke` (tools/capture/http/src/tasks.rs) | Follow-ups FU15, FU16, FU19 proposed. Only gircap-http had exact duplicates; distinct premises and authoritative leaf set kept. |
| T08 | `tasks/T08-compare-fixture-opens.md` | completed | `test(compare): seed fixture caches instead of running updates` (tools/sync/tests/compare.rs) | Follow-ups FU17, FU18, FU20 proposed. Ordering case still uses real read-write folder cache; both distinct remedy assertions kept. |
| T09 | `tasks/T09-artifact-manifest-cache.md` | completed | `test(artifact-server): publish manifest bytes for cross-process reuse` (Cargo.lock, app/test-fixtures/Cargo.toml, app/test-fixtures/src/artifact_server.rs); `test(artifact-server): align cache spec and keep its fallback under target` (app/test-fixtures/src/artifact_server.rs, docs/05-artifact-bridge-spec.md) | Follow-ups FU21, FU22, FU23, FU27 proposed. No wall or read-byte win measured on this host; contracts and isolation held. |
| T10 | `tasks/T10-property-payload-sizes.md` | completed | `test(digest,hash): shrink oversized pure property payloads` (crates/digest/src/stream.rs, tools/capture/hash/src/tests.rs) | Follow-ups FU24, FU25, FU26 proposed. RFC 1321 KAT, gzip threshold, 16 KiB-boundary case and ignored throughput cases deliberately untouched. |

## Reviews

| Checkpoint | Reviews | Status | Outcome |
| --- | --- | --- | --- |
| CP1 | T01–T04 | done | All four kept; no fixes or reverts. Gate and validation clean. |
| CP2 | T05 | done | Kept; no fixes or reverts. 608/608 capture tests green; assertion and skip inventory audited. |
| CP3 | T06 | done | Kept; no fixes or reverts. 459/459 girpr+fetch+girsync lib tests green; overrides and isolated cases audited. |
| CP4 | T07–T08 | done | Both kept; no fixes or reverts. Premise inventory and real-cache ordering assertion audited; 28/28 and 14/14 green. |
| CP5 | T09–T10 | done | T09 fixed and kept (cache spec aligned, fallback kept under target); T10 kept. No reverts. Bridge 6/6, contract 4/4, digest/hash 44/44 green. |

## Follow-ups

Status values: `proposed`, `accepted`, `declined`, `done`. Accepted items are
grouped into batches when treatment starts; a removed item is deleted from this
table with a one-line reason in persistent context below.

| ID | Source | Recommendation | Status |
| --- | --- | --- | --- |
| FU1 | T01 | Batch A — Source-only touch still rechecks downstream crates because Cargo invalidates the girpr-proto lib target, not just its build script. Measure a structural split (generated re-exports vs Rust-only code) before adopting; do not assume a portable wall gain. Implemented: `test(proto): move wire regressions out of the generated lib target` (crates/proto/src/lib.rs, crates/proto/tests/generated_surface.rs). | done |
| FU2 | T02 | Batch B — Script the target-copy cleanup (workspace command or Cargo alias) and run it on a cadence so the HDD workflow benefits instead of relying on the documented manual step. Implemented: `build: script stale target-copy cleanup and pin profiler target dirs` (README.md, tests/scripts/clean-target-copies.ps1, tests/scripts/io-profile/README.md, two new standalone .cargo/config.toml files); fixed: `fix(build): keep newest binary copy pair in target cleanup` (README.md, tests/scripts/clean-target-copies.ps1). | done |
| FU3 | T02 | Batch B — Set `CARGO_TARGET_DIR` in `.cargo/config.toml` under `tests/scripts/io-profile/iotime/` and `iot-bench/` so commands launched inside those standalone workspaces also keep target trees out of `tests/`. Implemented by the Batch B commit above. | done |
| FU4 | T03 | Batch A — Harden structurally rather than by documentation: move the manually-gated `bundle_shapes` test target into a package that is not a workspace member so `--all-features` cannot reach it, and confirm the hand-run command still works from that package. A crate-level `cfg` alone is insufficient because Cargo would still link an empty binary. Implemented: `test(capture): move hand-run bundle shapes outside the workspace` (.gitignore, root README.md, tools/capture/Cargo.toml, tools/capture/README.md, tools/capture/docs/02-plan.md, new tools/capture/manual-tests/ package). | done |
| FU5 | T04 | A `threads-required` override pinning `girsync-cache` to two slots cuts cumulative time ~35% on a 4-core HDD host but costs ~30% wall (`-j 1` costs ~70% wall). Re-measure on CI hardware before adopting; adopt only if cumulative drops there without a wall-time regression on low-core runners. | declined |
| FU6 | T02 | Verify with an actual debugger on a host where one is available that dev-profile line tables still resolve source lines; the review could only confirm the compiler flag and gate health. | declined |
| FU7 | T03 | Execute the three ignored `bundle_shapes` cases by hand on a host with capture fixtures; the review verified build and selection via `nextest list`, not their execution. | declined |
| FU8 | T05 | Apply the labelled-runner fold to the next largest safe clusters (`gircap` `assemble::tests` 35, `blobs::tests` 28, `manifest::diff` 27; `gircap-http` `error_bodies::tests` and `tasks::tests`) only after CI hardware confirms process overhead dominates there too; keep symlink-skip and log-capture cases separate. | declined |
| FU9 | T05 | Re-measure on CI/RAM-disk hardware before treating the cumulative-time win as portable; post-change cumulative varied 89.7–93.8 s across two runs on this host. | declined |
| FU10 | T05 | If further clusters are folded, extract a shared labelled-case runner into test support rather than duplicating `check_case` in each module. | declined |
| FU11 | T05 | The 12 kept-separate gircap skip cases have no `success-output = "immediate"` override in the nextest config, so their skip lines are discarded for passing tests on hosts without symlink privilege. Pre-existing, not a T05 regression; if skip visibility is required, add narrowly package/binary-pinned overrides. | declined |
| FU12 | T06 | After CI hardware confirms process overhead still dominates, fold the next largest safe clusters: root `repair::phases::post::tests` (18) and `repair::file::temp::tests` (18, after log-capture triage), `girpr-fetch` `sophon::map::tests` (7), `girsync` `planner::pairs::tests` (13) / `planner::coverage::tests` (12). Keep symlink skips, log-capture users and host-stamp cases separate. | declined |
| FU13 | T06 | Re-measure on CI/RAM-disk hardware before treating the cumulative-time win as portable; this host's per-test overhead (~0.02–0.04 s) and full-suite variance (9.25–13.04 s) make absolute savings host-specific. | declined |
| FU15 | T07 | Re-measure the two-process reduction on CI/RAM-disk hardware before treating it as a portable cumulative-time win; on a 4-core HDD host the removed cases were cheap and run-to-run variance dominated. | declined |
| FU16 | T07 | If CI confirms process overhead still dominates in `gircap-http`, fold the remaining `join_failure` wording and blocking-pool cases into the single smoke using labelled subcases, while keeping thread-pool and panic-payload premises explicitly asserted. Do not fold deadline-guard or log-capture cases. | declined |
| FU17 | T08 | Re-measure on CI/RAM-disk hardware before treating the wall/cumulative drop as portable; this host's per-case times ranged 0.69–1.16 s and 1.75–2.39 s between runs. | declined |
| FU18 | T08 | Batch C — After verifying which fixtures assert on cache-file side effects, apply the same seeding/in-memory split to the remaining ~1.5 s compare cases (`run_update_then_compare_equal`, `run_compare_rejects_same_cache`, `compare_self_accepts_dry_run_with_a_warning`), keeping file/backups assertions real. Carry FU20's shared-seeding-helper note as a non-blocking recommendation. Implemented: `test(compare): drop remaining file-backed fixture opens` (tools/sync/tests/compare.rs). | done |
| FU21 | T09 | Re-measure on CI/RAM-disk hardware before treating the cross-process manifest cache as a portable win; adopt only if a material wall/cumulative drop appears there, since this host showed ~0.2% wall and zero read-byte change. | declined |
| FU22 | T09 | If a read-byte counter reduction is actually required, evaluate zero-copy serving from a memory-mapped published archive behind `cfg(windows)` (the workspace denies `unsafe_code`, so a scoped policy change or portable crate would be needed) and measure wall time alongside the counter. | declined |
| FU23 | T09 | Consider bounded eviction of stale content-keyed entries in `target/tmp/girpr-artifact-manifests`, since regenerated bundles leave old keys behind. | declined |
| FU24 | T10 | Re-measure this suite on CI/RAM-disk hardware before treating the ~90% `one_pass_agrees` drop as portable; on this host cumulative times overlap heavily and process startup dominates the smaller cases. | declined |
| FU25 | T10 | The RFC 1321 million-a KAT still allocates and hashes 1 MiB in three consumers. If more allocation reduction is wanted, evaluate a shared precomputed static or a chunked-feed variant that preserves the published digest contract rather than changing the input. | declined |
| FU26 | T10 | `tests.rs:561` still uses 100,000 B for the streaming-measurement agreement case, pinned to the documented "> 16 KiB read buffer" condition. Verify that condition with a smaller body before changing it. | declined |
| FU27 | T09 | The on-disk key is FNV-1a over path + size + mtime, not a digest of the bytes. A same-size/same-mtime replacement or a 64-bit collision could serve a stale entry; a length check only catches truncation. If exact served-byte integrity is required, key by an actual archive digest or verify bytes on read. | declined |
| FU28 | Batch A review | Consider a lightweight sync note or `--locked` check in the hand-run docs for the standalone manual-tests package's own lockfile so workspace dependency bumps do not silently leave it stale. Declined: self-heals on first run and is low value for a one-off hand-run package. | declined |
| FU29 | Batch B review | Consider a workspace Cargo alias or scheduled invocation if periodic manual running proves unreliable. Declined: the alias route is unsupported by current Cargo, the repeatable script is already delivered, and host-side cadence is outside this work. | declined |
| FU30 | Batch B review | Consider deriving profiler `--target-dir` values from a shared variable so they cannot drift from the standalone configs. Declined: speculative, no confirmed drift, and the values are already validated in both launch modes. | declined |

## Persistent context

Initial standing context, carried forward as decisions are made. Update this
section rather than relying on conversation history.

- PC1 — The findings report is a static reading on one host. Every task is a
  hypothesis to validate against the current tree. A task that is stale,
  already done, or blocked is skipped with a reason, never forced.
- PC2 — A measured win is not portable. Report both wall and cumulative time
  where relevant; lowering concurrency can trade one for the other. No finding
  is treated as proven on another host without a fresh measurement.
- PC3 — Already-landed optimizations are facts, not candidates: no-fsync hooks,
  shared tempdir/test-support crates, leaf extraction, `profile.test` tuning,
  gated `bundle_shapes`, merged gircap `config`/`select`/`measured_fixture`
  clusters, pinned toolchain and `rust-lld`. Do not re-recommend them.
- PC4 — Program policy is a contract: published bytes, `--help` text, exit
  codes, report/golden output, NDJSON/bundle schemas, file-name reservations and
  host-dependent skip visibility do not change silently.
- PC5 — The nextest process model (A1/A2) drives the test-merging tasks: a
  process-wide `OnceLock` cannot be shared across tests, merging functions
  removes spawns, and parameterized macros add them. Do not re-add sleeps or
  "without fail-fast"/"without terminal 404" control runs (A6).
- PC6 — Explicit non-candidates (report lines 255-273): further fixture
  scaling, lowering `GIRSYNC_CACHE_SIZE_MIB`, removing wiremock from
  `crates/loopback-mock` as build hygiene (A9), and touching any test named in
  `.config/nextest.toml` without updating its filter in the same change.
- PC7 — Checkpoint sizing follows amount of work, not task count. Each large
  cluster fold is reviewed alone; the small hygiene tasks are reviewed as a
  batch. An early checkpoint is allowed when state shows unusual work or a
  runaway follow-up list.
- PC8 — This package and `docs/07-test-run-optimization-research.md` are
  deleted at finishing. No code or permanent documentation may reference them;
  rationale that must survive is written self-contained at its call site.
- PC9 — Follow-ups are bounded. A batching review decides worth, grouping and
  removal before any follow-up is implemented; the orchestrator records those
  decisions here and does not research code itself.
- PC10 — T01 was mis-scoped: its goal claims downstream rebuilds stay local to
  the edited package, but Cargo still invalidates the girpr-proto lib target and
  its dependents on a source-only touch. Only the codegen/build-script rerun is
  avoided. Its done condition was met, so it was kept; FU1 records the split.
- PC11 — CP1 kept T01–T04 with no fixes or reverts. Report line ranges and
  commit subjects/scopes were validated by the reviewer; no follow-up was
  implemented at the checkpoint.
- PC12 — T09's goal wording ("stop re-reading the served manifest archives once
  per nextest process") overstates what was delivered: each process still issues
  the same number of read() calls, against a published copy under target/tmp.
  The done condition is met structurally and the report's proposed approach
  allows each case to read the published file, so it was kept, not reverted as
  speculative. Treat it as a re-measure candidate (FU21), not a proven win.
- PC13 — CP5 fixed T09 in place: the permanent bridge spec described the cache
  as process-global only and was updated; the cache-directory fallback could
  land outside ignored target/ and now resolves under the workspace target/.
  T10 was kept unchanged. All ten tasks are now terminal.
- PC14 — The batching review accepted three batches: A (FU1, FU4 — structural
  build/test hardening), B (FU2, FU3 — target-tree hygiene), C (FU18 — compare
  fixture cache seeding). It declined the CI/RAM-disk re-measurements (FU5,
  FU9, FU13, FU15, FU17, FU21, FU24), the CI-gated fold extensions (FU8, FU12,
  FU16), external verifications (FU6, FU7), and conditional or speculative
  items (FU10, FU11, FU22, FU23, FU25, FU26, FU27): either the gate cannot be
  met here, the change is already terminal, or no need is confirmed. Removed
  FU14 (duplicate of the declined FU10), FU19 (subcase of the declined FU16),
  and FU20 (carried as a non-blocking note inside accepted Batch C). No new
  follow-ups were created.
- PC15 — Batch A (FU1, FU4) was kept with one fix commit:
  `fix(test): restore em dash and final newline in moved test files`
  (crates/proto/tests/generated_surface.rs,
  tools/capture/manual-tests/tests/bundle_shapes.rs). FU1's measured gain is
  confirmed but applies only to edits of the moved Rust-only test file, not to
  the generated re-export lib. FU7 is now moot: the review hand-executed all
  three ignored bundle_shapes cases, 3/3 passed. FU28 was evaluated and
  declined as low value for a one-off hand-run package.
- PC16 — All three accepted batches are implemented, reviewed and `done`:
  A (FU1, FU4), B (FU2, FU3), C (FU18). All tasks and all follow-ups are
  terminal, so the finishing step in ORCHESTRATION.md section 9 is next.
- PC18 — Batch C was kept unchanged: `test(compare): drop remaining
  file-backed fixture opens` (tools/sync/tests/compare.rs). File-side-effect
  assertions were preserved, the path-based same-cache rule and byte-identity
  checks still run against real files, and the already-converted ordering case
  is untouched. No new follow-ups were recommended.
- PC17 — Batch B was kept with one safety fix:
  `fix(build): keep newest binary copy pair in target cleanup`
  (README.md, tests/scripts/clean-target-copies.ps1). FU2's literal wording
  ("newest copy set per package") is unsafe: grouping by package would delete
  unrelated binaries' only copies and could drop live build outputs. The safe
  interpretation pairs by (package, binary name) and skips build-script and
  orphan PDBs; that is the boundary that was implemented and reviewed. FU29
  and FU30 were evaluated and declined as speculative or already covered.
