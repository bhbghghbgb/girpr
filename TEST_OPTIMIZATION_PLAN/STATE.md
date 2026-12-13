# Test optimization orchestration — state

Committed checklist state. The orchestrator is the only writer, in
separate STATE-only commits (task -> `pending review` right after its
implementer returns; batch outcomes after each checkpoint review).
Statuses: `todo` · `pending review` · `done` · `skipped` (stale/blocked
premise or measurement did not support it, reason noted) · `reverted`
(reviewer undid it; not retried unless a triaged follow-up re-scopes it)
· `blocked` (needs a decision; question in persistent notes).

Standing context (full text in ORCHESTRATION.md): never run the built
girpr binary with the repo root or `.` as `--game-path` — fresh temp
directory only, `git status` before/after, and if game artifacts
unexpectedly appear at the repo root, stop the writer and record it
under Persistent notes. Standing citation rules (full text in
ORCHESTRATION.md and `docs/README.md`, "Citing code"): file/line
citations belong only in temporary report/plan files, never in retained
documentation; retained docs cite this repository's own code by symbol
plus targeted lookup, do not write volatile content (counts, timings,
before/after results) where unnecessary, and cite referenced projects
only with a specific commit hash (with line numbers where a focused
scope is wanted) and a GitHub link. Goal: reduce build time on change,
test run time, and resource use in tests — especially HDD traffic.
No session mechanics/identifiers, dates, machine data, timing figures,
or change-history narration in this file. Implementation must not
reference this directory or the research report; both are deleted at
the end.

## Tasks (execution order; dependencies noted in each task file)

| # | Task | Status | Note |
|---|---|---|---|
| 1 | [T01](tasks/T01-gate-command-shape.md) | done |  |
| 2 | [T02](tasks/T02-shared-target-dir.md) | done |  |
| 3 | [T03](tasks/T03-girsync-mem-backend-audit.md) | done |  |
| 4 | [T04](tasks/T04-girsync-publish-flush.md) | skipped | post-T03 remaining publishes are publish-subject or publish nothing; measured no-flush ceiling within noise, so no seam justified |
| 5 | [T05](tasks/T05-fixture-redb-durability.md) | done |  |
| 6 | [T06](tasks/T06-target-copy-cleanup-wiring.md) | done |  |
| 7 | [T07](tasks/T07-tempdir-root-and-drop.md) | done |  |
| 8 | [T08](tasks/T08-fixture-writer-parents.md) | skipped | measured: correct prototype's suite delta inside noise; expected saving milliseconds per full gate |
| 9 | [T09](tasks/T09-girsync-test-roots-merge.md) | done | experiment: timing decides |
| 10 | [T10](tasks/T10-gircap-test-roots-merge.md) | done | experiment: timing decides |
| 11 | [T11](tasks/T11-nextest-parallelism.md) | done | experiment: do not pin blind |
| 12 | [T12](tasks/T12-paused-clock-deadlines.md) | done | experiment: proof run per case |
| 13 | [T13](tasks/T13-fast-resume-test-seam.md) | done | experiment/design choice |
| 14 | [T14](tasks/T14-bench-fixture-reuse.md) | done | low priority; hand-run only |
| 15 | [T15](tasks/T15-trycmd-removal.md) | done | low priority |
| 16 | [T16](tasks/T16-mock-stack-unification.md) | skipped | header condition unmet: no forcing change in the mock area, and measured exclusive-subtree cost is a few percent cold-only with zero steady-state cost |

## Review checkpoints

| Checkpoint | Tasks | Status |
|---|---|---|
| 1 — gate shape (alone) | T01 | done |
| 2 — shared target dir (alone) | T02 | done |
| 3 — girsync mem-backend audit (alone) | T03 | done |
| 4 — girsync publish flush | T04 | done |
| 5 — fixture redb durability (alone) | T05 | done |
| 6 — target-copy cleanup wiring | T06 | done |
| 7 — tempdir syscalls | T07, T08 | done |
| 8 — girsync roots merge experiment (alone) | T09 | done |
| 9 — gircap roots merge experiment (alone) | T10 | done |
| 10 — nextest parallelism decision (alone) | T11 | done |
| 11 — paused-clock deadlines | T12 | done |
| 12 — fast-resume seam design (alone) | T13 | done |
| 13 — bench fixture reuse | T14 | done |
| 14 — trycmd removal | T15 | done |
| 15 — mock unification disposition + final review | T16 | done |

## Warnings sweeps

- [x] After T02 (build-config batch landed; gate as ratified by T01)
- [x] After T05 (fixture durability sweep landed)
- [x] After T08 (tempdir helpers landed)
- [x] After T13 (experiments landed)
- [x] Final sweep before deletion (mandatory)

## Flaky tests

Entries: test name, symptom, reproduction evidence, investigation
outcome. Pre-existing flakiness is fixed independently (see
ORCHESTRATION.md) — record it here when found, do not silently retry
past it.

- `repair_machinery::a_file_that_grows_writes_only_the_growth` and `repair_machinery::a_refused_reservation_is_not_the_same_thing_as_staging_nothing`: config.ini publish fails with access-denied at the atomic-writer rename; each passes isolated, no recurrence in later measurement runs at any setting and none in the checkpoint-10 review runs. Investigation concluded a transient third-party lock refusing the rename; a bounded denied-rename retry in the shared atomic publish primitive (same synced temp, ordering unchanged) has landed and passed review (with a comment correction narrowing the claim to the target refusal the denied-only predicate covers). Entry closed as fixed.
- `persistent::tests::a_stalled_hotfix_body_times_out_and_is_retried` (girpr-fetch): consumed fewer stalls than expected under the highest candidate concurrency; the case uses a real short idle deadline, a load-sensitive signature. No failure at the landed pin during measurement or in the checkpoint-10 review runs. Investigation found the paused-clock pattern does not transfer to this real-socket case (proved under load); a test-only widened real-clock bound with unchanged assertions has landed and passed review. Entry closed as fixed. This pre-empts the paused-clock task's conversion of this one case.
- `persistent::tests::a_trickling_hotfix_body_hits_the_total_deadline_and_is_retried` (girpr-fetch): under synthetic overload the total deadline expires before any trickled byte crosses, failing the consumed-bytes assertion while the deadline error is present; passes at the landed pin, isolated, and single-process. Same real-short-deadline class as the entry above; paused-clock conversion over a real socket is proved unsafe for that sibling, so an in-memory dribbled-stream shape is the candidate direction. Routed to the paused-clock task: converted there to an in-memory paused dribbled stream (socket fixture removed, deadline/gap values unchanged, retry coverage argued via the stalled-hotfix case through the same timeout arm) and passed review with no recurrence in proof repetitions. Entry closed as fixed by that batch.

- `prefetch::tests::drop_detaches_a_hung_helper_after_the_bound` (girpr-dispatch): failed once at the extreme candidate setting (helper had not recorded its stamp call before the real short drop-join bound expired under load); clean at the landed pin and below across the re-measure exposures. Load-sensitive real-short-deadline shape, same family as the deferred dispatch slow-fetcher item. Independently reproduced once at the extreme setting on review with the identical symptom and clean at the landed pin throughout both measurement sessions. Entry closed as candidate-setting-only; reopen only if a higher pin is ever proposed or it recurs at the landed pin.
- `process::phase_completion_timings_follow_the_flags` (girpr contracts): spawned-binary log missing its completion line in one whole-gate run at a lower candidate setting; clean at the landed pin across the re-measure. Transient host-stall pattern; clean at the incumbent and higher candidate across both measurement sessions. Entry closed as transient host-stall at a barred lower setting; reopen on recurrence at the landed pin. Amended conclusion after the log-drain fix review: that case also reads a spawned binary's log immediately after process exit, so it had the identical missing-tail exposure — plausibly the same former sink abandonment precipitated by host slowdown, now superseded by the lossless joining writer (the specific past instance cannot be proven from what was recorded); entry stays closed, reopen only on recurrence at the landed pin after the fix.
- `blobs::tests::a_shorter_later_prefix_keeps_the_newest_candidate` (gircap): mock accept timed out in one whole-gate run at a lower candidate setting during a documented host-wide slowdown window; clean at the landed pin across both measurement sessions. Entry closed as transient host-stall at a barred lower setting; reopen on recurrence at the landed pin.
- `process::a_fatal_run_flushes_its_last_line_to_the_log_file` (girpr contracts): in one parallel whole-gate run at the landed pin the spawned binary exited with the expected fatal code but the log tail was an early debug line with no fatal line; the case passes isolated. Resembles the closed transient missing-completion-line entry but is a different test. Investigation concluded a genuine product-side loss: the shared log sink's worker guard abandoned the drain after a hard-coded shutdown timeout, so a fatal exit could return before the fatal line landed; a lossless writer whose guard joins the worker has landed and passed review (including a strengthened gated-writer pin). Entry closed as fixed.
- `hyp::both_json_paths_time_out_waiting_for_response_headers` gated half: under a whole-test paused clock the virtual header bound fired before the real gated arrival completed, spending a retry (observed twice in the conversion proof repetitions). Whole-test conversion reverted in-task; the case was split into a paused stall half and a real-clock gated half, and passed review with both halves green across proof repetitions. Entry closed as fixed by construction.

## Follow-ups

Unevaluated suggestions land here short, from implementer/reviewer
returns; dispositions are set only by checkpoint review or triage.
Format: `- [follow-up] <one-line technical suggestion> (from:
<task/checkpoint id>; disposition: unevaluated | accepted | rejected |
deferred — <one-line reason>)`. Triage batches accepted items before
any is implemented; it may also delete follow-ups to prevent run-away.
Triage after the main list (all 16 tasks + 15 checkpoints terminal),
and at any time run-away is suspected.

- [follow-up] Use the landed gate shape for later sweeps/verifications so timings stay comparable (from: T01; disposition: rejected — already standing procedure)
- [follow-up] Consider lint parity for simultaneous-feature code in the scoped all-features pass (from: T01; disposition: deferred — no current lint gap and no default-off shipped feature landed; test-support features are test-only, not the trigger; revisit if a default-off shipped feature lands)
- [follow-up] Harmonizing the dev-tools example commands elsewhere in the development doc with the gate prose as optional tidying (from: T01; disposition: rejected — targeted examples already consistent, cosmetic churn only; the documentation batch must not expand into it)

- [follow-up] Drop vestigial private-target ignore lines once outside-tree launches are treated as unsupported (from: T02; disposition: rejected — zero-cost guard against staging a recreated private tree)
- [follow-up] Note criterion output now living under the shared target directory in the bench docs if tidy-up expectations matter (from: T02; disposition: rejected — premise stale for documented launches, nothing to correct)

- [follow-up] Correct test-support documentation (`opts_mem`/`cache_at` docs) and girsync suite headers (`cmd_sync`, `cmd_update`/`cmd_compare`, `cmd_compare_self` module headers) that state a blanket file/real-cache suite mapping (from: T03; disposition: discharged — documentation batch landed and passed review (with a one-line doc-link correction); merges the two bundled doc corrections)
- [follow-up] Convert remaining file-pinned CLI-runner cases, including the stat-trust logged update case, per-case to the memory backend (from: T03/CP3; disposition: deferred — merges the stat-trust and CLI-runner lines; memory helpers exist but conversion needs a cold-start audit showing a material saving and a profiled-hot case; neither recorded)
- [follow-up] Respell an output-suite compare call to its memory variant (from: T03; disposition: rejected — extracted options already feed a memory-backed resolution; respelling changes nothing)
- [follow-up] Revisit a data-carried flush skip scoped to setup publishes only if the cache publish tests ever profile hot (from: T04; disposition: deferred — ceiling small on cache publish tests and nil on girsync suites; an in-crate test-only carrier precedent exists if ever triggered)
- [follow-up] Check folder-side memory for the hash-mode end-to-end compares if that suite ever profiles hot; the record side must stay a real file (from: T04; disposition: deferred — single-case saving, no evidence the suite profiles hot)
- [follow-up] Consistency look at the sync pre-step backup publish ignoring the memory-backend choice (behavior, not flush timing) (from: T04; disposition: rejected — latent only; memory is test-only in-process and no caller mixes modes)

- [follow-up] A fixture seam for the fast-resume open-create table-creation commit (production path here; belongs with the later seam design if anywhere) (from: T05; disposition: discharged — absorbed by the fast-resume seam design ratified at checkpoint 12; seam symbols and leaf witnesses present, no design work remains)
- [follow-up] An analogous fixture handle for girsync-cache test fixture commits when that territory is scheduled (from: T05; disposition: deferred — no girsync-cache task scheduled; revisit when that territory opens)

- [follow-up] Evaluate pruning now-empty fingerprint directories the cleanup script leaves behind, as a separate change to its deletion contract (from: T06; disposition: deferred — empty dirs are metadata-scale; needs measured directory-growth evidence first)
- [follow-up] Revisit cleanup cadence frequency if its per-gate walk cost is judged too high (from: T06; disposition: deferred — walk cost share of full-gate time unmeasured; revisit only if shown material)

- [follow-up] Drop the non-owned-tree drop probe in arms where a removal reports success or both report not-found (from: T07; disposition: rejected — those drops are rare by design and the probe is their only leak signal)

- [follow-up] Revisit a builder-scoped parent cache only if a future fixture builder writes hundreds of files into one directory per test (from: T08; disposition: deferred — trigger absent today; revisit only if such a builder pattern lands)

- [follow-up] Reuse the identical lib-touch timing method (samples per side plus peak-memory sampling) for the later capture root-count task (from: T09; disposition: discharged — the later capture experiment used the paired alternated method with peak sampling)
- [follow-up] Use firmer per-process peak accounting if a future root merge is larger than this one or if resource symptoms appear at the parallelism pin (from: T09/T11; disposition: deferred — merges the two peak-accounting lines; warranted only if a future merge is materially larger, peaks approach host limits, or pin symptoms appear; none recorded, and the pin re-measure watches/reports only)

- [follow-up] Re-measure the parallelism pin if host core count or the suite wait profile changes materially (from: T11; disposition: discharged — pin re-measure batch rechecked–no-change and independently reproduced on review (whole-gate plateau at the higher candidate with order-sensitive apparent wins and tighter incumbent variance, lower candidate slower-or-flaky, extreme candidate barred by a reproduced load-sensitive failure); pin stays at the incumbent value)

- [follow-up] Consider the transient-denied publish retry for the remaining direct persist sites only if evidence appears there (from: flaky investigation; disposition: deferred — evidence-gated; no recorded denial at those sites)
- [follow-up] Revisit publish-retry pause lengths only if publish-failure cases ever profile hot (from: flaky investigation; disposition: deferred — only observed cost is the exhaustion delay on the single publish-failure pin)

- [follow-up] Re-proof the remaining pure-stall paused cases under synthetic overload beyond the landed pin (from: T12; disposition: deferred — no concrete trigger; revisit if the pin re-measure raises the pin above the landed plateau or overload failures appear, which the re-measure's re-validation covers at the incumbent pin)
- [follow-up] Convert the dispatch slow-fetcher real-sleep case only when that file is next touched (from: T12; disposition: deferred — trigger absent; the triaged batches do not touch that file, so revisit opportunistically when it is next edited for other reasons)
- [follow-up] Alternative witness arrangement if the kept real-time dribble case is ever preferred converted (from: T12; disposition: rejected — the kept witness is mandated and no replacement preserves its subject)

- [follow-up] Revisit a spawned-binary-only relaxation only with profile evidence (from: T13; disposition: deferred — evidence-gated; no profile shows spawned cases dominate)
- [follow-up] Consider whether other integration roots that set fast-resume state should share the relaxed-context opt-in (from: T13; disposition: deferred — spot-checked: only the fast-resume integration root sets the relaxed flag today; revisit if another root stores fast-resume state in-process)

- [follow-up] Re-save criterion baselines from before the bench fixture change if they are still used; they are not comparable to post-change numbers (from: CP13; disposition: rejected — no baselines are tracked in the repository; nothing in-tree to re-save)
- [follow-up] A cold-read bench variant only if cold-cache cost becomes an actual question (from: CP13; disposition: deferred — trigger absent; the bench now states plainly it measures the warm path)

- [follow-up] Pin no-color rendering in the test-only long-help render helper so the pin stays deterministic under a tty or forced-color environment (from: CP14; disposition: rejected — premise false for this helper: the locked renderer's plain display is color-unaware and forced-color probes pass)
- [follow-up] Tidy the help-render length-mismatch diagnostic wording for trailing-newline-only differences (from: CP14; disposition: deferred — cosmetic only; triage batches do not touch that helper, revisit opportunistically when it is next touched)

- [follow-up] Revisit mock-stack unification only when something forces the area (dependency update of the mock leaf or an edit to it for other reasons) (from: T16; disposition: deferred — this is the standing trigger itself; nothing to implement absent it)
- [follow-up] Remaining duplicate dependency versions are separate triage territory, untouched by mock-stack removal (from: T16; disposition: deferred — duplicates are transitive/upstream-pinned; revisit on dependency updates)

- [follow-up] Correct a production comment that shorthand-names a mixed-backend suite among file-keeping tests (from: Batch 1 review; disposition: discharged — retained-comment correction landed and passed review as comment-only and accurate)

## Persistent notes

- Blocked questions: none yet. A blocked question is written here in
  plain text and surfaced to the user; do not guess around it.
- Ratified decisions (gate shape, parallelism pin, seam designs),
  skip/revert reasons, triage dispositions, flaky conclusions, sweep
  leftovers, and premise corrections a session proved: append short
  technical notes here — conclusions in words, never timing figures,
  dates, session identifiers, or machine data.
- Ratified gate shape (from checkpoint 1): `cargo clippy --workspace --all-targets`, then `cargo check --workspace --lib --bins --all-features`, then `cargo nextest run --workspace`. The workspace dependency-edge feature union currently equals the all-features set; the scoped pass guards shipped-code feature combinations no edge selects. All later sweeps, timings, and verification runs use this shape. A default-off shipped feature would reopen the scoped pass's lint-parity question (deferred follow-up above).
- Ratified shared-target mechanism (from checkpoint 2): a repository-level cargo config target-dir entry points standalone packages at the shared workspace `target/`; closer per-package configs and explicit flags/env still win where they exist. The manual-tests package carries the workspace test profile in its own manifest so shared-target builds actually reuse fingerprints; the bench package keeps its own bench profile. The standalone-workspace exclusion from the gate is unchanged and was demonstrated, not assumed. Premise correction proved by checkpoint 2: the I/O-profile tools were already redirected under the shared target by closer configs and explicit flags, so their private duplication was already negligible.
- Premise correction proved at checkpoint 3: most counted girsync file-backend call sites were already effectively memory-backed through harness overrides; only a small number of runs truly flipped backend. Remaining file-backend sites are file-subject (backup/bound, byte-identity, existence, record inputs, durable-commit hooks) or effective-memory spellings. T04's conditional question therefore rests on the genuinely remaining file-backed exposure, as its task file scopes it.
- T04 skip confirmed at checkpoint 4: the publish-flush ceiling measured small on the cache publish tests and nil on the girsync suites, and every remaining publisher is publish-subject, publish-nothing, or a setup publisher under that negligible ceiling — no seam justified. An environment-carried skip is correctly ruled out by girsync's injected-data contract; any future carrier is data/thread-local test-only.
- Experiment conclusion proved at checkpoint 8: girsync's four test roots are merged into one grouped integration root. The lib-edit compile cycle is faster merged and link output per cycle is structurally far smaller, run phase and peak single-process memory are flat, and the accepted cost is slower case-file edits in formerly small groups (grouping blast radius). No nextest override named the old girsync binaries.
- Experiment conclusion proved at checkpoint 9: gircap's capture and bundles roots are merged into one grouped integration root, while the pinned case-coverage and differ-smoke roots stay exactly separate with their overrides firing. Link output per lib-edit cycle is structurally about halved (one link instead of two), peak single-process memory and run phase are flat, the compile-wall advantage is positive on average but noisy per pair, and case-edit cost stayed within noise. The landing rests on the deterministic link-traffic saving plus the absence of any measured downside beyond noise.
- Ratified parallelism decision (from checkpoint 10): `test-threads = 8` in the default nextest profile, globally, with no per-class split. The measured direction is above the core count in both workload classes (the suite is wait/latency-bound, so concurrency overlaps waits); lower settings were monotonically slower and the default was rejected by paired data on independent re-timing. A higher candidate on the same plateau was traded away for lower peak concurrency and its sole load-sensitive failure. The pin is an absolute count and does not track host size; re-measure if core count or wait profile changes materially (accepted follow-up above).
- Experiment conclusion proved at checkpoint 11: pure-stall fetch deadline cases run on paused clocks, cases mixing a stall half with a real gated-arrival half are split (stall paused, gated real-clock), and the trickling case runs as an in-memory paused dribbled stream; one real-socket dribble case stays real-time as witness. Suite wall showed no credible improvement (converted cases are short and parallel-hidden); the landing rests on per-case wall removal and removal of the load-sensitive real-short-deadline races. Paused clocks over real sockets remain unsafe where a virtual bound races a real arrival.
- Ratified fast-resume seam design (from checkpoint 12): a data-carried relaxation flag on the run context (default and CLI off), resolved leaf-side in one place so only a test-support-carrying build can resolve non-durable commits and every shipped/other build resolves durable regardless of the request. Both production commit paths in the store flow through it; leaf durability pins are unmodified and each path keeps named production-durability witnesses (in-process and spawned — spawned cases inherit nothing). The environment-hook carrier was rejected on the code's own evidence (global export defeats per-case witnesses, cached read defeats opt-out, threaded siblings race, spawned inheritance would relax witnesses). Measurement conclusion in words: the integration root's run time drops by a clear margin in both parallel and serial modes, reproduced on independent re-timing.
- Bench measurement conclusion proved at checkpoint 13: the girsync criterion bench now builds each fixture shape once per benchmark and reuses it across warm-up and samples (lazy initialization verified against the pinned criterion source and by list/filtered runs building nothing). The bench header states plainly that it measures the warm repeated-read path, not cold reads; the prior per-sample rebuild was never a cold measurement (just-written pages are cache-resident) and its creation churn dominated the bounded hand-run. Relative shape ordering is preserved across the change.
- Follow-up triage (after the main list): two implementation batches in order — a documentation batch correcting the blanket file/real-cache suite mapping in test-support docs and girsync suite headers, then a parallelism pin re-measure as an experiment alone (pin changes only on a paired reproduced win with no load-sensitive or resource cost; otherwise discharged as rechecked–no change). Two items discharged as absorbed/consumed, one item dropped (its premise evaporated), two deferred pairs merged, no deferred item promoted, all rejected items unchanged.
- Pin recheck conclusion (follow-up batch 2, independently reproduced): after the paused-clock conversions and the fast-resume seam changed the wait profile, the incumbent pin value was re-measured against lower, higher, and extreme candidates. The higher candidate is a whole-gate plateau (apparent wins are order/load-state-sensitive and do not reproduce across sessions) with wider variance and higher peak concurrency; the lower candidate is slower-or-equal with transient failures; the extreme candidate reproduces a load-sensitive failure. No resource symptoms at or below the higher candidate. The incumbent pin is retained; the re-measure trigger now requires a further material profile or core-count change.
- Deletion readiness: this directory and
  `docs/test-optimization-research.md` are deleted together at the end
  (see ORCHESTRATION.md, Finish).
