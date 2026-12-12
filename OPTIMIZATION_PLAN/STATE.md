# Optimization orchestration — state

Committed checklist state. The orchestrator is the only writer, in separate STATE-only commits (task -> `pending review` right after its implementer returns; batch outcomes after each checkpoint review). Statuses: `todo` · `pending review` · `done` · `skipped` (stale/blocked premise, reason noted) · `reverted` (reviewer undid it; not retried unless a triaged follow-up re-scopes it) · `blocked` (needs a decision; question in persistent notes).

Standing context (full text in ORCHESTRATION.md): never run the built girpr binary with the repo root or `.` as `--game-path` — fresh temp directory only, `git status` before/after, and if game artifacts unexpectedly appear at the repo root, stop the writer and record it under Persistent notes. No session mechanics/identifiers, dates, machine data, or change-history narration in this file. Implementation must not reference this directory or the research report; both are deleted at the end.

## Tasks (execution order; dependencies noted in each task file)

| # | Task | Status | Note |
|---|---|---|---|
| 1 | [T1](tasks/T1-girsync-gate-timeout.md) | done | |
| 2 | [R3](tasks/R3-larger-copy-pieces.md) | done | |
| 3 | [R2](tasks/R2-buffered-download-writes.md) | done | |
| 4 | [R8](tasks/R8-purge-double-sort.md) | done | |
| 5 | [R1](tasks/R1-persistent-hotfix-io.md) | done | |
| 6 | [R6](tasks/R6-contained-join-root-reuse.md) | done | |
| 7 | [R7](tasks/R7-check-only-persistent-parallel.md) | done | |
| 8 | [B1](tasks/B1-reqwest-features.md) | done | |
| 9 | [B2](tasks/B2-prost-generated-code.md) | done | |
| 10 | [B4a](tasks/B4a-async-trait-and-tracing-attrs.md) | done | |
| 11 | [T2](tasks/T2-test-binary-grouping.md) | done | |
| 12 | [T3](tasks/T3-buffered-sibling-gates.md) | done | |
| 13 | [T4](tasks/T4-overlap-arrival-gates.md) | done | |
| 14 | [T5](tasks/T5-paused-clock-sleeps.md) | done | |
| 15 | [T6](tasks/T6-cli-contract-in-process.md) | done | |
| 16 | [T7](tasks/T7-mockserver-manifest-length.md) | done | |
| 17 | [R11](tasks/R11-audio-move-byte-compare.md) | done | |
| 18 | [R9](tasks/R9-fast-resume-snapshot-reuse.md) | done | |
| 19 | [R10](tasks/R10-plan-clone-range-checks.md) | done | |
| 20 | [R12](tasks/R12-minor-cpu-repetitions.md) | done | |
| 21 | [R5](tasks/R5-pathroot-join-allocation.md) | done | |
| 22 | [R4](tasks/R4-default-concurrency-product.md) | skipped | Evidence insufficient for any shape: scattered-write probe found no HDD penalty at product 16, and every alternative needs an invented number — decision question recorded under Persistent notes. |
| 23 | [B4b](tasks/B4b-remaining-proc-macros.md) | done | |
| 24 | [B5](tasks/B5-duplicate-version-edges.md) | done | |
| 25 | [B7](tasks/B7-bench-gate-and-profile.md) | done | |
| 26 | [B9](tasks/B9-small-fry-manifest-trims.md) | done | |
| 27 | [B10](tasks/B10-feature-unification-trial.md) | done | |
| 28 | [B6](tasks/B6-sole-source-parsers.md) | done | |
| 29 | [T8](tasks/T8-fetch-origin-dedup.md) | done | |
| 30 | [T9](tasks/T9-python-gate-shared-bundle.md) | done | |
| 31 | [T10](tasks/T10-nextest-terminate-after.md) | done | |
| 32 | [D2](tasks/D2-verbatim-boilerplate.md) | done | |
| 33 | [D9](tasks/D9-template-rationales.md) | done | |
| 34 | [D8](tasks/D8-long-function-docs.md) | done | |
| 35 | [D4](tasks/D4-module-maps.md) | done | |
| 36 | [D1](tasks/D1-root-manifest-essays.md) | done | |
| 37 | [D7](tasks/D7-crate-doc-headers.md) | done | |
| 38 | [D3](tasks/D3-manifest-boundary-essays.md) | done | |
| 39 | [D5](tasks/D5-readme-sections.md) | done | |
| 40 | [D10](tasks/D10-bridge-spec-dedup.md) | done | |
| 41 | [D6](tasks/D6-docs03-docs02.md) | done | |
| 42 | [D11](tasks/D11-description-fields.md) | done | |

## Review checkpoints

| Checkpoint | Tasks | Status |
|---|---|---|
| 1 — quick wins + 30 s test fix | T1, R3, R2, R8 | done | |
| 2 — persistent hotfix core | R1, R6, R7 | done | |
| 3 — reqwest trim (large alone) | B1 | done | |
| 4 — prost codegen + macro trim | B2, B4a | done | |
| 5 — test grouping (large alone) | T2 | done | |
| 6 — gated/arrival test proofs | T3, T4 | done | |
| 7 — paused clocks + CLI spawns + fixture start | T5, T6, T7 | done | |
| 8 — remaining runtime | R11, R9, R10, R12, R5 | done | |
| 9 — concurrency default decision (alone) | R4 | done | |
| 10 — remaining build + parser investigation | B4b, B5, B7, B9, B10, B6 | done | |
| 11 — test hygiene remainder | T8, T9, T10 | done | |
| 12 — mechanical docs | D2, D9 | done | |
| 13 — stale-doc fixes + module maps | D8, D4 | done | |
| 14 — manifest essays + crate headers | D1, D7 | done | |
| 15 — per-crate manifest essays (large alone) | D3 | done | |
| 16 — README sections (large alone) | D5 | done | |
| 17 — spec dedup | D10, D6 | done | |
| 18 — optional descriptions + final review | D11 | done | |

## Follow-ups

Unevaluated suggestions land here verbatim-short from implementer/reviewer returns; dispositions are set only by checkpoint review or triage. Format: `- [follow-up] <one-line technical suggestion> (from: <task/checkpoint id>; disposition: unevaluated | accepted | rejected | deferred — <one-line reason>)`. Triage batches accepted items before any is implemented. Post-triage programme (F1–F4): accepted items below are batched for implementation in order F1 (docs parity + help wording), F2 (ini bug-fix, alone), F3 (zz_probe repair), F4 (socket-origin conversions, alone and last); each batch gets one implementing session then a checkpoint review. Closed, rejected, merged, and dropped items were removed at triage; deferred items keep their triggers below. Batch status: F1 done (reviewed, all items confirmed); F2 implemented, pending review; F3–F4 todo.

- [follow-up] Re-measure stranded-AV move / hotfix publish throughput on the HDD host class to confirm the expected syscall reduction in practice (from: R3; disposition: deferred — syscall reduction is arithmetic (8 KiB → 512 KiB pieces); measure only if a future task tunes sizes)
- [follow-up] If user-set job counts can grow very large, consider whether the per-publish 512 KiB buffer + 512 KiB copy piece transient footprint needs tying to the job bound (from: R3; disposition: deferred — consistent with existing per-worker 512 KiB allocations; revisit only if the jobs bound changes)
- [follow-up] If a future task measures download throughput, revisit the sink buffer size (e.g. 1 MiB) (from: R2; disposition: deferred — 512 KiB matches the established COPY_BUF precedent; nothing measured suggests it is insufficient)
- [follow-up] The dev-only axum/hyper graph still pulls h2 into the lockfile; trimming that is a test-graph matter outside the shipped-graph scope (from: B1; disposition: deferred — h2 is now confined to the test graph; the shipped graph is verified h2-free)
- [follow-up] Re-measure the proc-macro/syn graph now that async-trait is gone workspace-wide and tracing-attributes survives only in girsync builds, before considering any syn-major elimination alongside the remaining consumers (from: B4a; disposition: deferred — fold the re-measurement into B4b scoping; its implementer revalidates anyway and a standalone measurement goes stale when B4b lands)
- [follow-up] tools/capture/docs/02-plan.md's test table still lists per-file suites; the files/modules are unchanged so it remains accurate, but a note that they compile into the capture/bundles binaries could be added if that table is ever revised (from: T2; disposition: deferred — add the note only if that table is next revised for another reason; a standalone edit is not worth a commit)
- [follow-up] zz_probe bin() assumes a deps/ exe layout while this repo builds exes under build/gircap/<hash>/out/ — pre-existing deterministic failure at probe_captures, identical pre/post T2; fixing bin() (e.g. CARGO_BIN_EXE_gircap or an ancestor search) recommended as separate work (from: checkpoint 5 review; disposition: accepted — batch F3 (probe repair, alone): identical bin() change in both zz_probe copies only, no probe.ps1 or other capture tests)
- [follow-up] If a third manual-drive user appears, consider extracting WakeCount and the drive-until-quiet loop into girpr-test-http; two tailored copies were kept deliberately (from: T3; disposition: deferred — two bounded, structurally identical copies; extract only if/when a third manual-drive site appears)
- [follow-up] The patch test's remaining ~0.11–0.18s is mostly 1ms park rounds during connection setup; tighter only if profiling shows it matters (from: T3; disposition: deferred — no profiling evidence it matters at suite scale; shrinking the park reintroduces timing sensitivity for ~0.1s)
- [follow-up] If a third gated-origin copy appears, consider hoisting the handler shape into shared test support (from: T4; disposition: deferred — two fetch-local copies with different routing/hit-counting plus the root's pre-existing test_origin shape; revisit only on a third fetch-crate copy)
- [follow-up] Other delayed-reply tests exist outside T4's three sites (hyp.rs node/direct delayed servers, stream.rs frame delays, prefetch.rs 10s stamp-delay drop test which bounds Drop rather than proving overlap); worth a separate audit if desired (from: T4; disposition: deferred — hyp/stream delays are T5's paused-clock scope and the prefetch test bounds Drop detachment; a separate audit should start from those distinctions, not a blanket conversion)
- [follow-up] Convert the remaining socket-origin delay tests with gated/counted shapes (checkpoint-6 arrival-gate precedent) rather than paused clocks; measured costs from a full-suite run: byte-dribble deadline hit 1.152s, both-json header timeout 0.922s, both-json stalled body 0.774s, manifest-at-ceiling accepted 0.770s, headerless stream tests ~0.47s each, persistent headerless tests 0.16–0.45s (from: T5; disposition: accepted — batch F4 (socket-origin conversions, alone and last): per-case commits, fetch test code + test-http helpers only, no paused clocks on sockets, no production seams — a case that cannot be gated without one stays real-time and is reported back)
- [follow-up] Extract gircap's exit-code mapping closure to its lib, then convert its pure rejection rows to the in-process pattern (from: T6; disposition: deferred — it churns a deliberately documented main/lib boundary for a sub-second saving in a non-default-member suite; revisit only if gircap contract timing becomes a target)
- [follow-up] build_responses clones local/extra manifest bodies into Responses per start while the fixture Arc also retains them; serving those from the fixture Arc directly would remove the copies (small, invasive-ish) (from: T7; disposition: deferred — the clones are builder-tiny and the change must re-prove served-filter/routing semantics; bundle it with the next MockServer::start change)
- [follow-up] If plan-build ever profiles hot on the fast-resume path, combining cached per-file hashes for the subset fingerprint would cut most of filter's ~47 ms without an index view (from: R10; disposition: deferred — only if a profile shows filter/fingerprint hot on the fast-resume path)
- [follow-up] If a hand-built plan ever feeds the writer in production, consider encoding "ranges validated" as state on RepairPlan (set by build_plan, preserved by filter) instead of relying on the documented caller contract (from: R10; disposition: deferred — trigger is a future production hand-built-plan→writer path; none exists today and the caller contract is documented at from_files)
- [follow-up] If a future profile shows non-I/O plan-phase CPU mattering, cache Sources in the scan report and serve estimate + in-place writer from it (guarded by the existing plan fingerprint), and/or add a sorted-offset salvage fast path with a property test against survives (from: R12; disposition: deferred — trigger is a future profile showing non-I/O plan-phase CPU mattering; salvage fast path would need a property test against survives)
- [follow-up] For the JSON routes, a RawValue envelope could keep retcode-first classification while avoiding the second parse, if those bodies ever grow (from: R12; disposition: deferred — only if route bodies grow materially; retcode-first classification must be preserved)
- [follow-up] The stale-swap test family is Windows-junction-only; a Unix symlink counterpart for the swapped-ancestor cases would give parity on Unix hosts, where symlinks are unprivileged (from: R5; disposition: deferred — trigger: Linux-support decision yes, or next swap-test touch on a Unix host; cfg(unix) code is unverifiable on this Windows host and the target's support is itself undecided. Note coverage is partial, not zero: static escape/dangling symlink tests exist; only the cached-parent swap-recheck family is windows-only)
- [follow-up] Build the repair-level bench: download-heavy fixture on a fragmented multi-file install, HDD vs SSD, varying --jobs/--chunk-window with network-paced fetches — settles both the R4 hazard and the optimal product (from: R4; disposition: deferred — trigger: credible HDD-contention evidence or a proposal to change the default; no such harness exists, needs an HDD host + fragmented fixture + network pacing, and Checkpoint 9 provisionally settled 4×4-with-guidance — building it to re-open a settled provisional answer is runaway scope)
- [follow-up] If drive detection is ever pursued: spec fallback semantics first (any doubt ⇒ current defaults), add an injection seam so into_ctx tests stay drive-independent, and validate RAID/USB/UNC/junction cases (from: R4; disposition: deferred — only worth designing if seek-penalty auto-adjust is reopened; direct-drive discrimination does not generalize)
- [follow-up] Scope a separate removal of the prost runtime derive feature (hand-written Message impls for the generated and dispatch types, with wire-format byte tests) — the only remaining syn-2 parent in the girpr graph and the real blocker for syn-major elimination (from: B4b; disposition: deferred — trigger: a measurement showing material syn-2 cost, or the next schema-driven proto touch (impls edited anyway); no measurement of the remaining cost was ever taken, and hand-writing 13 Message impls against wire-format risk is disproportionate without one. The B4a syn re-measurement and the syn-split half of the B5 item fold into this precondition)
- [follow-up] Revisit the async-join thiserror hand impl only if the cobs/tracing-appender thiserror edges ever leave the shipped graph; until then it buys nothing (from: B4b; disposition: deferred — trigger absent, both edges verified still present)
- [follow-up] If girpr-loopback-mock ever drops wiremock, gircap-http's dead futures dev-dep (and then the workspace futures entry, whose last remaining consumer it is) becomes removable with a real saving; a future hygiene pass could also remove the unused declaration knowing the graph is unchanged (from: B9; disposition: deferred — trigger absent: wiremock still pulls the futures facade into gircap-http's dev tree, verified)
- [follow-up] Girsync could later declare exact tracing-subscriber features (ansi, env-filter, fmt, json, defaults off) in its own manifest to drop tracing-log/smallvec from girsync-only builds too — separate trial; its console colour currently depends on the default ansi (from: B10; disposition: deferred — re-scoped to girsync at triage: gircap has no direct tracing-subscriber dep and already gets exact features via girpr-log; the remaining defaults-on site is girsync's own declaration, and dropping defaults there changes girsync's third-party log forwarding, which needs a decision first)
- [follow-up] Revisit globset only if the tracing-subscriber env-filter surface and the girsync::globset public re-export are ever deliberately re-decided; measure the actual binary/build delta first (from: B6; disposition: deferred — trigger absent: regex stack remains via tracing-subscriber env-filter and the re-export contract stands; measure before any reopening)
- [follow-up] docs/01 §3's expected-set sentence likewise lacks the plain-run clause (only "plus dispatcher persistent paths under --with-persistent") — same parity gap, deliberately left untouched per F1 scope (from: F1; disposition: accepted — same flagged-only parity gap §4 had; worth closing (clause or pointer) at the next triage)
- [follow-up] README's "Deliberate simplifications" paragraph still describes the purge keep-set as config.ini + girpr.lock only, omitting pkg_version and the fast-resume pair now cross-referenced in the purge bullet (from: F1; disposition: accepted — contradicts keep_set()'s five entries; fix by enumeration or cross-reference at the next triage)
- [follow-up] A quoted value ending in a backslash immediately before the closing quote (path="C:\games\") is separate pre-existing parser arcana (closing quote consumed as literal), untouched by F2; worth pinning deliberately if quoted trailing-backslash paths ever become a concern (from: F2; disposition: unevaluated)
- [follow-up] The F2 fix relies on the parser trimming trailing whitespace from standard values; if rust-ini is ever replaced or upgraded, the backslash cases in the suite are the regression net and should be re-run first (from: F2; disposition: unevaluated)
- [follow-up] The stalled-body and dribble origins in hyp/persistent share scaffolding and could take the announced Content-Length (and drip cadence) as parameters — only with the differing lengths called out explicitly at each site, since they are currently load-bearing literals (from: T8; disposition: deferred — real but small maintenance; bundle with the next fetch-origin touch, keeping lengths 16/64/4096 explicit at each site)
- [follow-up] The dropped_hotfix_origin/stalled_hotfix_origin pair in persistent.rs share their write-then-probe shape minus the final read; a future pass could unify them behind a "hold or drop after partial body" flag, only if the partial-body bytes stay identical (from: T8; disposition: deferred — verified write-identical so unification is trivially safe, but ~25 lines in one file does not earn standalone churn; bundle with the next persistent-test touch)
- [follow-up] If operators ever run the throughput probes with massively env-inflated sizes, a per-test override exempting just those two ignored probes from termination would preserve measurement freedom (from: T10; disposition: deferred — only if/when env-inflated probe runs actually approach 600 s; defaults are seconds-scale, trigger absent)
- [follow-up] If a future pre-release bridge run on a much slower host ever approaches the 600 s per-case bound, a per-binary override raising only the bridge cases would be the precise lever (from: T10; disposition: deferred — only if a future slower host's measured per-case time approaches 600 s (~10× slowdown); raising it preemptively would blunt hang detection)
- [follow-up] The deliberate-deviation sentence is near-identical in gircap-http, gircap-hash, gircap-test-support (plus a fuller copy in the capture main header); a later task could collapse the three siblings to a pointer at the capture header (from: D2; disposition: deferred — revisit with D3/next capture touch once the header's canonical role is settled; the warning's locality at each sibling manifest has value meanwhile)
- [follow-up] If desired, add one general caching-mechanism sentence to the README Logging opener, then trim the per-leaf cached tails in README prose — needs an editorial decision on whether naming each native tree is worth keeping (from: D9; disposition: deferred — D5 scope; needs the editorial decision on keeping native-tree names before any prose trim)
- [follow-up] Remaining purge repeats live in README/docs/02 (temps and marker enumerations) — candidates for a cross-doc pass if the full report-estimate saving is still wanted (from: D8; disposition: deferred — to D6: collapse only inside D6 with a chosen canonical home, not as a standalone saving chase)
- [follow-up] Consider exact rows for tools/capture and tools/sync roots if the README entry-point table should be exhaustive over all 51 members rather than production-complete (from: D4; disposition: deferred — to D5: covered by subcrate rows + Tools prose under the table's own "index, not a count" disclaimer; exhaustive-vs-production-complete is a policy call for the README dedupe pass)
- [follow-up] README's later leaf-prose paragraphs (digest/fs-names/cli/model/filter/proto restatements) now duplicate the new entry-point rows and could be collapsed by a later dedupe pass (from: D4; disposition: deferred — to D5: squarely D5's target surface; a pre-D5 collapse would redo D5)
- [follow-up] Apply the same verified-home treatment to remaining template instances: tools/sync cluster, app/audio, app/report, app/dispatch, app/lock, app/fast-resume, app/repair-plan, app/util-hash, crates/{time,request-url,redb-batch} manifests, and the per-dep boundary notes in tools/capture/http (deviation sentence done; per-dep notes remain) (from: D3; disposition: deferred — fold each into that crate's next docs/manifest touch under the per-file stop-a-file rule; several carry manifest-local facts with no verified home, so a standalone sweep would either lose facts or churn N6-compact manifests)
- [follow-up] tools/capture's chrono dep (default-features=false + clock) carries no comment while sibling manifests explain equivalent choices — reviewer may want a one-line note or none (from: D3; disposition: deferred — the choice is self-evident (clock ↔ the sole Utc::now(); mirrors crates/time) and does not earn a standalone commit; add the one-liner only if/when the capture manifest is next touched for another reason)
- [follow-up] The tools' own READMEs still restate nextest/lint rationale; a later cross-doc pass could pointer-ify those (from: D5; disposition: deferred — fold into the cross-doc pass (D6) or the next tools-README touch; a standalone pointer-ify churns large keeper module maps)
- [follow-up] tests/artifact_repair_bridge.rs header (~106 lines) restates docs/05 §1.1/§3.1/§3.2 at length — candidate for a later pointer pass if keeper-header churn is accepted (from: D10; disposition: deferred — keeper-header churn not justified standalone)
- [follow-up] If a house length threshold for crate descriptions is ever wanted, the 10 kept >110-char fields (notably tools/capture at 182) would be candidates for a separate explicitly-scoped pass (from: D11; disposition: deferred — no house length threshold exists and the spot-checked long fields carry substantive enumeration/ownership content; revisit only if a display-length policy is adopted, then per-field)

## Warnings sweeps

- [x] Periodic sweep (after a checkpoint whose batch touched manifests/features/profiles, or when a session reports new warnings) — clean, zero warnings, no fixes needed
- [ ] Final sweep before finishing (mandatory)

Leftovers deliberately kept (with reason) go under Persistent notes.

## Flaky tests

Format: `- [flaky] <test name> — <symptom/evidence> (status: recorded | investigating | fixed | environmental-only — <conclusion>)`. Pre-existing flakes are in scope and fixed independently.

- (none recorded yet)

## Persistent notes

Durable technical context only (skip/revert reasons worth keeping, premise corrections, blocked questions, sweep leftovers, game-artifact incidents). No dates, session identifiers, machine data, or history narration.

- Purge `finish_plan` trusts the sorted-input invariant from `walk_and_classify`, guarded only by `debug_assert`: any future stage inserted between the sort and `finish_plan` must preserve order or re-sort (release builds will not assert).
- In the chunk sink, flush-before-seek in `restart` and the final flush in `write_downloaded_chunk` are load-bearing for correctness; write errors surface at flush points by design.
- The girsync copy-gate `GATE_WAIT` bound is unchanged (30 s); the explicit caller-held release is additional to, not a replacement for, the failure-release path.
- Hotfix rename publish and single-digest observation are the landed savings; both intact checks and the mandatory post-publish re-read are deliberately retained as concurrent-publish and landed-bytes defences and must not be trimmed without a contract change.
- Check-only persistent verification runs per-item on the jobs window sharing the execute `PathRoot` (Mutex parent cache, stale re-check per hit); counters fold on completion, warnings strictly assets→mirrors→markers after the base pass and summary line, marker refresh (with its one-tick unreadable-base early return) off-worker before the window. Parallel mirror leaves can each hold up to the 16 MiB capped mirror buffer simultaneously (bounded by `--jobs`); revisit only if the jobs bound grows substantially.
- Standalone lockfiles are outside the workspace gate: `tools/capture/manual-tests` is a separate workspace the gate never compiles, so its tracked lockfile must be refreshed whenever workspace-inherited dependencies change (the batch left it stale; a reviewer fix refreshed it). The other standalone locks (`iot-bench`/`iotime`) were checked and unaffected.
- The reqwest cold-build timing improvement is implementer-reported only (not independently re-run at review); package counts (440→404 lockfile, 283→267 shipped graph) are independently verified.
- No test in the suite performs an actual TLS handshake (all mocks are plaintext loopback; TLS is exercised only through client construction) — pre-existing, so the native-tls change's live-TLS behaviour rests on construction + feature resolution, not an end-to-end encrypted request.
- The prost drift guard is fail-closed by design: its narrow schema parser panics on any construct it does not understand, so a future schema feature fails the test loudly rather than drifting (verified biting in both directions).
- Closure counting caveat: default `cargo tree -p girpr-proto` includes dev edges (19 pkgs); the build-relevant normal+build closure is 15. `tracing-attributes` remaining in the root lock is expected (girsync members); absence claims are per-`-p girpr` graph. All three standalone lockfiles verified resolving `--locked` after Checkpoint 4.
- Hand-run capture probe parity was restored after test grouping (copied-in `zz_probe` target now declared explicitly where autodiscovery is off) and a pre-existing `probe.ps1` short-hash breakage (variable-length `--short` output vs a hardcoded 7-char compare) was fixed in its own commit; the probe still cannot complete a capture due to the pre-existing `zz_probe` `bin()` layout assumption (see follow-ups).
- Reviewer-process caveat: building a throwaway worktree against the main `CARGO_TARGET_DIR` leaves stale units embedding the worktree's `CARGO_MANIFEST_DIR` that combined-package invocations can reuse after the worktree is deleted — use a separate target dir for throwaway worktrees, or `cargo clean -p <pkgs>` afterwards. Contaminated runs from this are not suite flakes.
- Manual-drive settled-state tests: a quiet round alone does not prove the sibling landed — require a wake recorded after sibling release (proof of landing) plus a subsequent poll before reading counters; the 1 ms park is only a scheduling yield. (A third manual-drive copy must not reintroduce the handler-gone-only break.)
- Accepted residual shape in the converted buffered-sibling tests: the in-loop `later_hits == 0` assert can panic before the slow gate is released (in practice it fails fast and cannot hang the suite); release-before-assert strictly holds for the post-settle asserts. T4's persistent instantaneous `at_gate == 2` snapshot is backed for third-slot exclusion by the final monotonic gate-peak assertion.
- Paused-clock rule: `start_paused` is safe/deterministic for in-memory streams whose deadlines read the tokio clock, but must not be used against socket/loopback origins (auto-advance fires timeout guards against real I/O) — those cases need counted/gated seams or injected deadlines.
- The 429 test now proves the requested wait at the `Sleep` seam exactly, rather than wall-clock spend of the production sleeper; `RealSleep` itself is no longer exercised with a nonzero duration by that test. Accepted trade; do not cite the test as end-to-end sleeper proof.
- Mock manifest `uncompressed_size` is derived from the served bytes themselves (encoder-written frame header, decode fallback otherwise), never stored separately; the pre-existing local-manifest `uncompressed_size: 0` in the mock's local build answer is a deliberate leftover outside that task's scope.
- The writer no longer re-checks chunk ranges; safety rests on the documented `from_files` caller contract (audit: only `build_plan`/`filter` plans reach the writer in production today — a future production hand-built-plan path must validate first).
- Fast-resume prepare's second-read error contexts were removed with the redundant reads; decode failures surface only at the validated open, under the same classification.
- Audio-move byte-compare is stricter than MD5-equality on crafted collisions (safer direction: Different keeps the source); its `Unverifiable` log error no longer names the failing open path (warning fields still carry both paths).
- R12's salvage/JSON bullets were skipped on re-derived op/alloc counts, not implementer numbers alone; both revisit only on profiling evidence.
- Chrono trim nuance: js-sys/wasm-bindgen remain in all lockfiles via iana-time-zone (chrono `clock`→Local); the saving is feature-level (oldtime/wasmbind off chrono's own dependency list; wasm crates never compiled on native targets) — shorthand "left all locks" overstates it.
- Attribution: zerocopy left the workspace lock at B7 (criterion exit), not B5; B5 removed 7 packages from the lock and 8 from the girpr-only tree.
- The standalone bench lock already drifts at patch level from workspace pins (e.g. chrono 0.4.46 vs root 0.4.45) despite matching manifest reqs; harmless but why bench pin bumps must include a lock refresh. Standing rule: mirror anyhow/criterion pin bumps in the standalone bench package and refresh its lock at the next workspace bump (converted from a follow-up at triage).
- The B6 suites deliberately pin current behaviour including the ini trailing-backslash swallowing bug and globset error wording; any future fix/bump must update those tests consciously — never adjust tests to match a silent drift. Standing rule: any future parser replacement attempt starts from these suites, adds the named unpinned arcana (glob POSIX fallbacks/escapes; ini unbalanced-quote asymmetries, [[General]]/[a]b] leftovers) before writing code, and hashbrown-0.14 rides any ini reconsideration — never as a standalone task (converted from a follow-up at triage).
- Operator-visible: in girpr builds, third-party `log`-crate records (globset/reqwest still link `log`) are no longer forwarded since the tracing-log drop; girsync builds retain the bridge via their own tracing-subscriber defaults.
- The case_coverage gate depends on the python instrument staying strictly read-only against the shared bundle tree; any future write into the bundle by the instrument would corrupt parallel gates sharing the revision (the hash/mtime snapshot check reproduces the verification cheaply).
- Root `.config/nextest.toml` changes (incl. terminate-after) do not reach the standalone manual-tests workspace under either invocation shape (empirically verified) — manual bundle-shape runs remain unbounded by design.
- differ_smoke remaining probe-only is deliberate (it builds synthetic bundles and mutates them by design), not a missed half of the shared-bundle change.
- D9's remaining cached/historical instances are site-specific rebuild-set/boundary facts, kept per the stop rule — later docs tasks (D1/D3/D5/D7) must re-check per instance rather than chase the report's line estimate; canonical mechanisms already live in README/nextest.toml/root manifests.
- Lint pointer premise corrected at triage: root Cargo.toml already points directly at the README lint section (the former two-hop chain no longer exists; D1's repoint landed it).
- D8's "never-gate rationale restored" provenance is overstated (the clause was dropped in compaction; the rationale survives elsewhere in the doc and code comments) — record-keeping only; behaviour/docs remain correct.
- docs/03 §1 says the README table covers "every workspace crate"; strictly it is production-complete (35/35 girpr-reachable) plus subcrate rows for both tool trees — accurate in effect given the table disclaimer, exhaustiveness wording is the loose end behind the deferred tools-roots follow-up.
- Two pre-existing `cargo doc` warnings in crates/util-path (`readers_equal`/`copy_stream` link to private `STREAM_PIECE`) predate Checkpoint 13; left for whoever next touches that crate.
- Two minor pre-existing wording imprecisions preserved (not introduced) by the D1 compression: "process/test-util are dev-only below" (root dev-deps enable `process` only; `test-util` lives in girpr-report/girpr-fetch dev-deps, as the following comment clarifies), and the tempfile line's clean-artifact list (direct root use is the audio-move fallback; the broader atomic-publish surface is via util-path). Awareness only; neither justifies a fix.
- D7's net −27 lines vs the report's ~250–350 estimate: after prior cuts the 41 headers are predominantly unique boundary prose and the templated tails were the only safely removable material — estimate miss is a property of the baseline, not over/under-trimming.
- The capture-header clause cut by D3 ("the config writer … stay[s] in the repair binary") was already false at HEAD — `write_config_ini` is public in the util-ini leaf; the cut removed a stale claim, not a fact.
- Pre-existing wording tension (not introduced by D3; later spec-dedup territory): the capture spec §2 hash row says the `zstd_measure` pair "stays deliberately duplicated", while the hash crate doc says the loop is shared and only the formatter differs.
- Compression caution realized twice in D5's Testing collapse (a false "documented on the tests" pointer; exception-free generalizations each with exactly one exception — app/fast-resume lint subset, tools/sync/cache-names workspace lints): for later doc compressions, verify every "documented at X" pointer actually carries the fact and hunt exceptions before generalizing a subject. Both fixed at checkpoint review.
- Accepted residual after D5: fetch/report/lock cached-tree consequences are implicit-only (headers state direct consumption; expensive-tree naming survives for sync-cache/fast-resume/capture leaves in rows + headers). No contract lost.
- Checkpoint 17 pointer fixes (reviewer, contained): docs/05 §4.2 absent-manifest attribution to the response branch, docs/03 §7.4 persistent failure classes restored + §7.6 constants homes corrected, docs/02 purge temp spellings attributed to the classify doc. Pointer targets in compressed docs need the same exception/attribution hunt as pointers themselves.
- Premise correction (F1 item 4, code-verified): tokio `fs` IS present in the `-p gircap` normal graph via gircap-http's workspace reqwest `stream` feature — capture manifest wording is conditional for that reason; the former "fs absent from this package's own graph" claim was false.
- Description fields >110 chars now total 13 = 10 kept-long + 3 shortened-but-still-long (fs-names 135, retry 123, audio-language 121); the still-long shortened fields retain their distinguishing parameters deliberately. path-shape inclusion in D11 was same-pattern and lossless.
- R4 decision question (open): the shipped 4×4 default (jobs × chunk-window = 16 writers) stands unless a decider chooses otherwise. Evidence: help already warns HDD users to size the product (`--jobs 1-2` or `--chunk-window 1`); a scattered-write probe on an HDD host found product 16 not slower than 1 (41 vs 37 MiB/s, flush-timed) and flat on SSD; seek-penalty detection discriminated correctly on that host but is unproven for RAID/USB/UNC/junction paths and would be invasive. Caveat: the probe was single-file on a mostly-empty volume (physical contiguity likely), burst local writes rather than CDN-paced, no concurrent scan/read load, one run per configuration, direct-attached drives only for detection — "hazard unconfirmed," not refuted; do not overweight the 16-vs-1 result. Options: (1) keep 4×4 with documented HDD guidance (implementer's recommendation, confirmed at checkpoint review), (2) commission repair-level HDD-vs-SSD timing across products 16/8/4 on a fragmented install with network pacing, then pick shape + number, (3) direct a specific shape (which dimension) and value anyway, accepting judgment over measurement. Nothing was measured end-to-end (repair wall-clock vs flags); no bench harness exists. See also the accepted wording-tension follow-up (README "non-contending" claim at the default product).
- Linux-support decision (open, converted from a follow-up at triage — not a task; only a decider can answer it): whether a Linux build of the shipped binary is a supported target is undecided. Current state is Windows-first (native-tls/schannel; Linux would need system OpenSSL dev files). If Linux is declared supported, either document the OpenSSL dev-file requirement or replace the native-tls swap with a ring-provider install at the production builder sites plus the test client sites. Non-blocking; no supported path is currently broken on the evidence in-tree.
- R4 premise correction: the chunk window engages only for disjoint staged in-place layouts (ordered-salvage/overlap/temp stay sequential per file), so product 16 is an upper bound, not the typical case; `--jobs` also bounds scan/hash phases, so lowering jobs has effects beyond writes.

