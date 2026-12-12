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
| 36 | [D1](tasks/D1-root-manifest-essays.md) | pending review | |
| 37 | [D7](tasks/D7-crate-doc-headers.md) | pending review | |
| 38 | [D3](tasks/D3-manifest-boundary-essays.md) | todo | |
| 39 | [D5](tasks/D5-readme-sections.md) | todo | |
| 40 | [D10](tasks/D10-bridge-spec-dedup.md) | todo | |
| 41 | [D6](tasks/D6-docs03-docs02.md) | todo | |
| 42 | [D11](tasks/D11-description-fields.md) | todo | |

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
| 14 — manifest essays + crate headers | D1, D7 | todo |
| 15 — per-crate manifest essays (large alone) | D3 | todo |
| 16 — README sections (large alone) | D5 | todo |
| 17 — spec dedup | D10, D6 | todo |
| 18 — optional descriptions + final review | D11 | todo |

## Follow-ups

Unevaluated suggestions land here verbatim-short from implementer/reviewer returns; dispositions are set only by checkpoint review or triage. Format: `- [follow-up] <one-line technical suggestion> (from: <task/checkpoint id>; disposition: unevaluated | accepted | rejected | deferred — <one-line reason>)`. Triage batches accepted items before any is implemented.

- [follow-up] Re-measure stranded-AV move / hotfix publish throughput on the HDD host class to confirm the expected syscall reduction in practice (from: R3; disposition: deferred — syscall reduction is arithmetic (8 KiB → 512 KiB pieces); measure only if a future task tunes sizes)
- [follow-up] If user-set job counts can grow very large, consider whether the per-publish 512 KiB buffer + 512 KiB copy piece transient footprint needs tying to the job bound (from: R3; disposition: deferred — consistent with existing per-worker 512 KiB allocations; revisit only if the jobs bound changes)
- [follow-up] Consider whether the manifest streaming path's Vec<u8> sink or other RestartableWrite implementors want the same buffered treatment (from: R2; disposition: rejected — the Vec<u8> sink is in-memory, no write syscalls to coalesce; the only other file-backed impl is not a product download path)
- [follow-up] If a future task measures download throughput, revisit the sink buffer size (e.g. 1 MiB) (from: R2; disposition: deferred — 512 KiB matches the established COPY_BUF precedent; nothing measured suggests it is insufficient)
- [follow-up] Dropping the post-publish re-read on the rename path (plus the after_publish seam, its three tests, and the "mandatory re-read" doc wording) would save one more read on repaired/absent assets — deliberate contract decision (from: R1; disposition: rejected — the re-read is an explicit landed-bytes defence; the rename already removed the copy read/write)
- [follow-up] Threading an "already checked" flag from the execute half to skip the inner intact check would save one more (mostly page-cache) read per corrupt asset, at the cost of the concurrent-publish TOCTOU defence (from: R1; disposition: rejected — the inner check is the skip contract and concurrent-publish defence; plumbing a flag across the fetch boundary weakens it for one warm read)
- [follow-up] download_one could accept ctx.file.root from jobs dispatch and join via the root; benefit small next to network/dual-hash work (from: R6; disposition: rejected — one join per asset is dwarfed by the mandatory full read/hash in the same unit, and it churns the dispatch signature and many test sites)
- [follow-up] Post-phase publish_bytes still calls contained_join per mirror/marker; threading the root through post::run is a wider signature change (from: R6; disposition: rejected — mirrors/markers are a per-run handful of joins, not a per-file loop; widening post::run costs more than it saves)
- [follow-up] persistent::mirrored_expected_rels does three standalone joins — negligible, probably not worth threading (from: R6; disposition: rejected — three joins once per run in a plan helper; threading would invert the helper's layering for negligible stats)
- [follow-up] Decide explicitly whether a Linux build of the shipped binary is a supported target; if yes, either document the OpenSSL dev-file requirement or revert/replace the native-tls swap with a ring-provider install at the production builder sites plus the test client sites (from: B1; disposition: accepted — recorded decision follow-up, non-blocking; the caveat is an undecided documentation question, not a broken supported path)
- [follow-up] The dev-only axum/hyper graph still pulls h2 into the lockfile; trimming that is a test-graph matter outside the shipped-graph scope (from: B1; disposition: deferred — h2 is now confined to the test graph; the shipped graph is verified h2-free)
- [follow-up] Re-measure the proc-macro/syn graph now that async-trait is gone workspace-wide and tracing-attributes survives only in girsync builds, before considering any syn-major elimination alongside the remaining consumers (from: B4a; disposition: deferred — fold the re-measurement into B4b scoping; its implementer revalidates anyway and a standalone measurement goes stale when B4b lands)
- [follow-up] Separately measure whether tracing-subscriber's default features (e.g. tracing-log, smallvec) can be trimmed in crates/log without changing log behaviour (from: B4a; disposition: deferred — benefit is two small crates already confined to the log facade, and trimming re-opens log-interop proof for minimal gain)
- [follow-up] tools/sync/tests/helpers.rs keeps its historic name/path (other docs and comments cite it); renaming the file/module to something like primitives is now purely cosmetic since it is no longer a binary name (from: T2; disposition: rejected — purely cosmetic; the path is cited from product code, README, and test comments, all still accurate, so renaming churns citations for zero benefit)
- [follow-up] tools/capture/docs/02-plan.md's test table still lists per-file suites; the files/modules are unchanged so it remains accurate, but a note that they compile into the capture/bundles binaries could be added if that table is ever revised (from: T2; disposition: deferred — add the note only if that table is next revised for another reason; a standalone edit is not worth a commit)
- [follow-up] zz_probe bin() assumes a deps/ exe layout while this repo builds exes under build/gircap/<hash>/out/ — pre-existing deterministic failure at probe_captures, identical pre/post T2; fixing bin() (e.g. CARGO_BIN_EXE_gircap or an ancestor search) recommended as separate work (from: checkpoint 5 review; disposition: unevaluated)
- [follow-up] If a third manual-drive user appears, consider extracting WakeCount and the drive-until-quiet loop into girpr-test-http; two tailored copies were kept deliberately (from: T3; disposition: deferred — two bounded, structurally identical copies; extract only if/when a third manual-drive site appears)
- [follow-up] The patch test's remaining ~0.11–0.18s is mostly 1ms park rounds during connection setup; tighter only if profiling shows it matters (from: T3; disposition: deferred — no profiling evidence it matters at suite scale; shrinking the park reintroduces timing sensitivity for ~0.1s)
- [follow-up] If deterministic absence-of-third-arrival is ever wanted, drive the persistent fetch to a settled state (T3 manual-drive shape) before release (from: T4; disposition: rejected — absence is already deterministic: a third arrival overlapping the held pair permanently records gate peak 3, and the final peak assertion covers the whole run)
- [follow-up] If a third gated-origin copy appears, consider hoisting the handler shape into shared test support (from: T4; disposition: deferred — two fetch-local copies with different routing/hit-counting plus the root's pre-existing test_origin shape; revisit only on a third fetch-crate copy)
- [follow-up] Other delayed-reply tests exist outside T4's three sites (hyp.rs node/direct delayed servers, stream.rs frame delays, prefetch.rs 10s stamp-delay drop test which bounds Drop rather than proving overlap); worth a separate audit if desired (from: T4; disposition: deferred — hyp/stream delays are T5's paused-clock scope and the prefetch test bounds Drop detachment; a separate audit should start from those distinctions, not a blanket conversion)
- [follow-up] Convert the remaining socket-origin delay tests with gated/counted shapes (checkpoint-6 arrival-gate precedent) rather than paused clocks; measured costs from a full-suite run: byte-dribble deadline hit 1.152s, both-json header timeout 0.922s, both-json stalled body 0.774s, manifest-at-ceiling accepted 0.770s, headerless stream tests ~0.47s each, persistent headerless tests 0.16–0.45s (from: T5; disposition: accepted — real seconds remain, a gated precedent exists, and paused clocks are the wrong tool against loopback; scope it per-case)
- [follow-up] Extract gircap's exit-code mapping closure to its lib, then convert its pure rejection rows to the in-process pattern (from: T6; disposition: deferred — it churns a deliberately documented main/lib boundary for a sub-second saving in a non-default-member suite; revisit only if gircap contract timing becomes a target)
- [follow-up] build_responses clones local/extra manifest bodies into Responses per start while the fixture Arc also retains them; serving those from the fixture Arc directly would remove the copies (small, invasive-ish) (from: T7; disposition: deferred — the clones are builder-tiny and the change must re-prove served-filter/routing semantics; bundle it with the next MockServer::start change)
- [follow-up] serve_one clones JSON bodies per request; a Cow/borrowed body would trim per-request allocation, but that is per-request, not per-start, and outside T7's scope (from: T7; disposition: rejected — per-request clones of a few hundred bytes are dwarfed by per-request socket work, and a Cow conversion churns every serve_one branch with no measured gain)
- [follow-up] validate() still uses four read transactions (table check + meta + files + manifests); folding them would change error precedence (missing-table vs version-gate) for negligible gain — only worth a deliberate decision (from: R9; disposition: rejected — saves three begin_read opens per run-open, permanently negligible; snapshot grouping/precedence churn not worth it)
- [follow-up] store()'s two snapshots under the exclusive sidecar could share one read transaction; semantics identical, benefit trivial (from: R9; disposition: rejected — one begin_read per store (once per run) against new crate API surface)
- [follow-up] The discarding open_existing wrapper still allocates full row vectors for probe-only callers; a decode-without-collecting fast path is possible but saves only allocations, not the decode itself (from: R9; disposition: rejected — no production caller discards rows anymore (all remaining callers are tests); saves test-only allocations)
- [follow-up] If plan-build ever profiles hot on the fast-resume path, combining cached per-file hashes for the subset fingerprint would cut most of filter's ~47 ms without an index view (from: R10; disposition: deferred — only if a profile shows filter/fingerprint hot on the fast-resume path)
- [follow-up] If a hand-built plan ever feeds the writer in production, consider encoding "ranges validated" as state on RepairPlan (set by build_plan, preserved by filter) instead of relying on the documented caller contract (from: R10; disposition: deferred — trigger is a future production hand-built-plan→writer path; none exists today and the caller contract is documented at from_files)
- [follow-up] If a future profile shows non-I/O plan-phase CPU mattering, cache Sources in the scan report and serve estimate + in-place writer from it (guarded by the existing plan fingerprint), and/or add a sorted-offset salvage fast path with a property test against survives (from: R12; disposition: deferred — trigger is a future profile showing non-I/O plan-phase CPU mattering; salvage fast path would need a property test against survives)
- [follow-up] For the JSON routes, a RawValue envelope could keep retcode-first classification while avoiding the second parse, if those bodies ever grow (from: R12; disposition: deferred — only if route bodies grow materially; retcode-first classification must be preserved)
- [follow-up] The stale-swap test family is Windows-junction-only; a Unix symlink counterpart for the swapped-ancestor cases would give parity on Unix hosts, where symlinks are unprivileged (from: R5; disposition: accepted — bounded test-only work giving Unix hosts parity on a deliberate security re-check (N3) that currently has zero Unix coverage; bundle with next util-path test touch)
- [follow-up] Build the repair-level bench: download-heavy fixture on a fragmented multi-file install, HDD vs SSD, varying --jobs/--chunk-window with network-paced fetches — settles both the R4 hazard and the optimal product (from: R4; disposition: accepted — it is the only measurement that can settle the hazard and pick a product value for any alternative shape; until it exists every alternative number is invented and 4×4 stands)
- [follow-up] If drive detection is ever pursued: spec fallback semantics first (any doubt ⇒ current defaults), add an injection seam so into_ctx tests stay drive-independent, and validate RAID/USB/UNC/junction cases (from: R4; disposition: deferred — only worth designing if seek-penalty auto-adjust is reopened; direct-drive discrimination does not generalize)
- [follow-up] Minor wording tension: chunk-window help says "Keep 4 on HDD" unqualified while jobs help suggests --chunk-window 1 as an HDD option; README's "HDD writes stay non-contending" at the default product should be re-checked against any future bench before being repeated (from: R4; disposition: accepted — bundled with the next help/README touch; the tension is verified in current text and a wording fix needs no invented number, but the README claim must be re-checked against the repair-level bench before being repeated)
- [follow-up] Scope a separate removal of the prost runtime derive feature (hand-written Message impls for the generated and dispatch types, with wire-format byte tests) — the only remaining syn-2 parent in the girpr graph and the real blocker for syn-major elimination (from: B4b; disposition: accepted — scope it as its own vehicle with wire-format byte tests)
- [follow-up] Revisit the async-join thiserror hand impl only if the cobs/tracing-appender thiserror edges ever leave the shipped graph; until then it buys nothing (from: B4b; disposition: deferred — trigger absent, both edges verified still present)
- [follow-up] Measure the release binary size delta from the eight crates removed by the backoff hand-roll if a size figure is wanted for the record (from: B5; disposition: deferred — for the record only, no decision hinges on it and it costs release builds)
- [follow-up] The sole shipped hashbrown (0.14 via rust-ini→ordered-multimap) and the syn 2/3 split via prost-derive remain upstream-shaped items for their own vehicles, not standalone tasks (from: B5; disposition: deferred — fold hashbrown-0.14 into any ini reconsideration and the syn split into the prost-derive follow-up; never standalone tasks)
- [follow-up] The workspace-root [profile.bench] now has no workspace bench targets (standalone bench carries its own profile); decide whether to keep it as standing policy for future workspace benches or drop the duplication (from: B7; disposition: rejected — keep as-is: zero-cost standing policy for future workspace benches; the standalone duplication is necessary because a --manifest-path root cannot inherit it)
- [follow-up] The standalone bench package pins anyhow/criterion versions directly (it cannot inherit workspace pins as its own root); bumps to those workspace pins should be mirrored there by hand (from: B7; disposition: accepted — standing reminder: mirror anyhow/criterion pin bumps and refresh the bench lock at the next workspace bump)
- [follow-up] Cold-cache wall-time savings for the check/clippy gate were proven structurally (dependency graph) but not measured with a clean target/; a before/after timed cold gate run could quantify it (from: B7; disposition: deferred — structural graph proof suffices; a clean-target timing run is host-dependent and no decision needs it)
- [follow-up] If girpr-loopback-mock ever drops wiremock, gircap-http's dead futures dev-dep (and then the workspace futures entry, whose last remaining consumer it is) becomes removable with a real saving; a future hygiene pass could also remove the unused declaration knowing the graph is unchanged (from: B9; disposition: deferred — trigger absent: wiremock still pulls the futures facade into gircap-http's dev tree, verified)
- [follow-up] Gircap could later declare exact tracing-subscriber features (ansi, env-filter, fmt, json, defaults off) in its own manifest to drop tracing-log/smallvec from girsync-only builds too — separate trial; its console colour currently depends on the default ansi (from: B10; disposition: accepted — bounded separate trial mirroring the landed B10 shape, must keep ansi)
- [follow-up] Consider one line in user-facing logging docs noting third-party log-crate records are no longer forwarded into the tracing file/console (operator-visible change from the tracing-log drop) (from: B10; disposition: accepted — the dropped log-crate forwarding is operator-visible in girpr builds)
- [follow-up] Revisit globset only if the tracing-subscriber env-filter surface and the girsync::globset public re-export are ever deliberately re-decided; measure the actual binary/build delta first (from: B6; disposition: deferred — trigger absent: regex stack remains via tracing-subscriber env-filter and the re-export contract stands; measure before any reopening)
- [follow-up] A separate, conscious bug-fix (not dep removal) for the ini trailing-backslash continuation swallowing the next key (from: B6; disposition: accepted — separate conscious bug-fix; the landed suite pinpoints the swallowing behaviour and must be updated deliberately by that fix)
- [follow-up] Any future parser replacement attempt should start from the landed suites and add the unpinned arcana (glob POSIX fallbacks/escapes; ini unbalanced-quote asymmetries, [[General]]/[a]b] leftovers) before writing code (from: B6; disposition: accepted — standing rule for any future parser attempt: start from the kept suites and add the named unpinned arcana before writing code)
- [follow-up] The stalled-body and dribble origins in hyp/persistent share scaffolding and could take the announced Content-Length (and drip cadence) as parameters — only with the differing lengths called out explicitly at each site, since they are currently load-bearing literals (from: T8; disposition: deferred — real but small maintenance; bundle with the next fetch-origin touch, keeping lengths 16/64/4096 explicit at each site)
- [follow-up] The dropped_hotfix_origin/stalled_hotfix_origin pair in persistent.rs share their write-then-probe shape minus the final read; a future pass could unify them behind a "hold or drop after partial body" flag, only if the partial-body bytes stay identical (from: T8; disposition: deferred — verified write-identical so unification is trivially safe, but ~25 lines in one file does not earn standalone churn; bundle with the next persistent-test touch)
- [follow-up] If operators ever run the throughput probes with massively env-inflated sizes, a per-test override exempting just those two ignored probes from termination would preserve measurement freedom (from: T10; disposition: deferred — only if/when env-inflated probe runs actually approach 600 s; defaults are seconds-scale, trigger absent)
- [follow-up] If a future pre-release bridge run on a much slower host ever approaches the 600 s per-case bound, a per-binary override raising only the bridge cases would be the precise lever (from: T10; disposition: deferred — only if a future slower host's measured per-case time approaches 600 s (~10× slowdown); raising it preemptively would blunt hang detection)
- [follow-up] A run-level global-timeout remains available upstream if a whole-run ceiling is ever wanted in addition to the per-test bound (from: T10; disposition: rejected — no whole-run-ceiling scenario exists in-tree; the per-test bound is the precise lever and a global kill risks false-aborting legitimately long gates)
- [follow-up] tools/capture/Cargo.toml's large header essay still restates log/tempdir/deviation policy that also appears at dep sites — candidate for the later capture-header docs task (from: D2; disposition: deferred — D3 already scopes this header as its worst case; fold in there rather than pre-empting its shape standalone)
- [follow-up] The deliberate-deviation sentence is near-identical in gircap-http, gircap-hash, gircap-test-support (plus a fuller copy in the capture main header); a later task could collapse the three siblings to a pointer at the capture header (from: D2; disposition: deferred — revisit with D3/next capture touch once the header's canonical role is settled; the warning's locality at each sibling manifest has value meanwhile)
- [follow-up] Root Cargo.toml's "see their manifests" pointer could eventually point at the README lint bullet instead; left alone as a canonical statement (from: D2; disposition: accepted — bundle with D1/next root-manifest touch: a one-line accuracy fix removing the current two-hop pointer chain)
- [follow-up] If desired, add one general caching-mechanism sentence to the README Logging opener, then trim the per-leaf cached tails in README prose — needs an editorial decision on whether naming each native tree is worth keeping (from: D9; disposition: deferred — D5 scope; needs the editorial decision on keeping native-tree names before any prose trim)
- [follow-up] A manifest-scoped pass could address the remaining template instances in Cargo.toml files if that scope is ever reopened (from: D9; disposition: deferred — no standalone pass; fold remaining instances into D1/D3 per-file scoping under the stop-a-family rule)
- [follow-up] The app/test-support header's bulk-moved sentence and the sync test-support divider's moved-from path could shrink if losing those pointers is acceptable (from: D9; disposition: rejected — standalone shrink loses boundary/moved-from maps that are N6 short-header keeper content; revisit only inside a D3/D7 rewrite with a chosen canonical home)
- [follow-up] docs/02 step 7's expected-set enumeration mentions dispatcher paths only "when --with-persistent is set"; adding the plain-run mirrored-rows clause (as in README/docs/03) would complete parity — belongs to the cross-doc pointer work (from: D8; disposition: accepted — into D6: a parity correctness gap vs plan.rs/README, cheap to close in the cross-doc pass)
- [follow-up] Remaining purge repeats live in README/docs/02 (temps and marker enumerations) — candidates for a cross-doc pass if the full report-estimate saving is still wanted (from: D8; disposition: deferred — to D6: collapse only inside D6 with a chosen canonical home, not as a standalone saving chase)
- [follow-up] Consider exact rows for tools/capture and tools/sync roots if the README entry-point table should be exhaustive over all 51 members rather than production-complete (from: D4; disposition: deferred — to D5: covered by subcrate rows + Tools prose under the table's own "index, not a count" disclaimer; exhaustive-vs-production-complete is a policy call for the README dedupe pass)
- [follow-up] README's later leaf-prose paragraphs (digest/fs-names/cli/model/filter/proto restatements) now duplicate the new entry-point rows and could be collapsed by a later dedupe pass (from: D4; disposition: deferred — to D5: squarely D5's target surface; a pre-D5 collapse would redo D5)
- [follow-up] The tools/capture tokio copy still restates the default-features rationale; collapsing it onto the root normal-dep comment (or deleting in favour of it) remains for the tools-manifest task (from: D1; disposition: unevaluated)
- [follow-up] Member-manifest essays still duplicate several lib.rs boundaries now that root no longer does; the same verified-home treatment applies cleanly there (from: D1; disposition: unevaluated)
- [follow-up] The README Logging section still restates the full log policy; collapsing it to a pointer at crates/log plan.rs is the remaining log duplication, presumably owned by the README docs task (from: D7; disposition: unevaluated)
- [follow-up] app/test-fixtures retains the last "leaves … cached" clause as part of its why-a-library rationale; trim only if phrase-zero in product headers is wanted (from: D7; disposition: unevaluated)
- [follow-up] Two "acyclic leaf" instances remain (dispatch title, repair-plan) as deliberate canonical claims intertwined with no-socket/no-write/exit facts; evaluate only if zero occurrences is wanted (from: D7; disposition: unevaluated)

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
- The standalone bench lock already drifts at patch level from workspace pins (e.g. chrono 0.4.46 vs root 0.4.45) despite matching manifest reqs; harmless but why bench pin bumps must include a lock refresh.
- The B6 suites deliberately pin current behaviour including the ini trailing-backslash swallowing bug and globset error wording; any future fix/bump must update those tests consciously — never adjust tests to match a silent drift.
- Operator-visible: in girpr builds, third-party `log`-crate records (globset/reqwest still link `log`) are no longer forwarded since the tracing-log drop; girsync builds retain the bridge via their own tracing-subscriber defaults.
- The case_coverage gate depends on the python instrument staying strictly read-only against the shared bundle tree; any future write into the bundle by the instrument would corrupt parallel gates sharing the revision (the hash/mtime snapshot check reproduces the verification cheaply).
- Root `.config/nextest.toml` changes (incl. terminate-after) do not reach the standalone manual-tests workspace under either invocation shape (empirically verified) — manual bundle-shape runs remain unbounded by design.
- differ_smoke remaining probe-only is deliberate (it builds synthetic bundles and mutates them by design), not a missed half of the shared-bundle change.
- D9's remaining cached/historical instances are site-specific rebuild-set/boundary facts, kept per the stop rule — later docs tasks (D1/D3/D5/D7) must re-check per instance rather than chase the report's line estimate; canonical mechanisms already live in README/nextest.toml/root manifests.
- Lint pointer chain is currently root ("see their manifests") → tool manifests → README: accurate in two hops; repoint the root sentence at the README bullet when root manifests are next touched (accepted follow-up above).
- D8's "never-gate rationale restored" provenance is overstated (the clause was dropped in compaction; the rationale survives elsewhere in the doc and code comments) — record-keeping only; behaviour/docs remain correct.
- docs/03 §1 says the README table covers "every workspace crate"; strictly it is production-complete (35/35 girpr-reachable) plus subcrate rows for both tool trees — accurate in effect given the table disclaimer, exhaustiveness wording is the loose end behind the deferred tools-roots follow-up.
- Two pre-existing `cargo doc` warnings in crates/util-path (`readers_equal`/`copy_stream` link to private `STREAM_PIECE`) predate Checkpoint 13; left for whoever next touches that crate.
- R4 decision question (open): the shipped 4×4 default (jobs × chunk-window = 16 writers) stands unless a decider chooses otherwise. Evidence: help already warns HDD users to size the product (`--jobs 1-2` or `--chunk-window 1`); a scattered-write probe on an HDD host found product 16 not slower than 1 (41 vs 37 MiB/s, flush-timed) and flat on SSD; seek-penalty detection discriminated correctly on that host but is unproven for RAID/USB/UNC/junction paths and would be invasive. Caveat: the probe was single-file on a mostly-empty volume (physical contiguity likely), burst local writes rather than CDN-paced, no concurrent scan/read load, one run per configuration, direct-attached drives only for detection — "hazard unconfirmed," not refuted; do not overweight the 16-vs-1 result. Options: (1) keep 4×4 with documented HDD guidance (implementer's recommendation, confirmed at checkpoint review), (2) commission repair-level HDD-vs-SSD timing across products 16/8/4 on a fragmented install with network pacing, then pick shape + number, (3) direct a specific shape (which dimension) and value anyway, accepting judgment over measurement. Nothing was measured end-to-end (repair wall-clock vs flags); no bench harness exists. See also the accepted wording-tension follow-up (README "non-contending" claim at the default product).
- R4 premise correction: the chunk window engages only for disjoint staged in-place layouts (ordered-salvage/overlap/temp stay sequential per file), so product 16 is an upper bound, not the typical case; `--jobs` also bounds scan/hash phases, so lowering jobs has effects beyond writes.

