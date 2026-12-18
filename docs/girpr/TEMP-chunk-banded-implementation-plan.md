# TEMP: bounded (banded) chunk tier — implementation plan

> **TEMP document.** Planning only (no feature code in this
> commit): the task/commit breakdown, review checkpoints and
> rollback notes for implementing the bounded (banded) chunk tier
> designed in `TEMP-chunk-banded-tier.md`. Deleted or folded into
> the living contracts when the work ships (task T4.4). **Status:
> decisions settled 2026-12-18** — the user accepted the B1–B7
> recommendations (§2), decided the `ram_shortage` replacement
> (tier file counts, §2, executed in T1.2) and deferred the
> default-tier question until after phase-3 measurements (§2).
> "Blocked by" below now means settled basis / sequencing
> gate if a decision were reopened, not a pending question.
>
> Verified against branch `update-mode` at `ce067f3e` on
> 2026-12-18 by direct file reads and grep. Line numbers below
> are at that commit and will drift — each task re-greps its
> named symbols before editing. Test runner throughout is
> `cargo nextest` (per `AGENTS.md`).

## 1. Inputs inventory (commit refs)

| Input | Ref | What this plan takes from it |
|---|---|---|
| `docs/girpr/TEMP-chunk-banded-tier.md` | `ce067f3e` (design originally `49972640`/`ad66b570`) | §6 recommendation (planner in `reuse.rs`, executor in `inplace.rs`, balanced bands, planned-peak permits, B1 revised to max live bytes), §6.7 sequence phases 0–4, §7 decisions B1–B7, §8 risks. This plan adds no new design; § references below are to that doc unless named otherwise. |
| `docs/archive/hdiffpatch-live/bounded-tier/RESULTS.md` | run at `ad66b570` | Pristine demoted subsets at caps 16–256 MiB: banded = Staged retention/wire, 8.5–148× fewer seeks than Ordered; `partial`/`ar` rejected (§3). |
| `docs/archive/hdiffpatch-live/bounded-tier/RESULTS-2.md` | run at `49972640`; §8 planner limits via `f67250d8` | §1 damage/interruption (retained ≥ Ordered in all 30 cells; precapture ≤81 MiB pooled), §2 all-planned/en-us twins (max chunk 4.0 MiB over 139,462 chunks), §3 direction ablation (basis for revised B1), §4 HDD timing, §8 under-cap equivalence / balanced peaks / sub-chunk caps. |
| Companions cited by the above (`max-mem/RESULTS.md`, `max-mem/DEMOTION.md`) | — | Sized at `ad66b570`/`dc6f2984`. Not re-read for this plan; figures are taken as the design doc §1 states them. |
| `docs/girpr/TEMP-bundle-streaming-evaluation.md` | `ce067f3e` | §7 P9 ladder text, lines 400–421 (see §4.3). |
| `docs/girpr/TEMP-hdiffpatch-inplace-evaluation.md` | `ce067f3e` | §6 D9 row, line 329 (see §4.3). |
| `docs/girpr/TEMP-update-predownload-findings.md` | `ce067f3e` | Checked for tier/ladder text: none (see §4.3). |
| Code and test pins at `ce067f3e` | — | `decide_tier` table, `ram_shortage` pins, help fixture — inventoried with exact lines in §4.1/§4.2. |

Simulation scripts and raw stats live beside RESULTS/RESULTS-2
(`bounded_tier_sim.py`, `damage_sim.py`, `allplanned_sim.py`,
`direction_ablation.py`, `hdd_timing.py`, `planner_limits_sim.py`
and their JSONs). Only the phase-0 checkpoint (§6) touches them.

## 2. Decisions (settled 2026-12-18)

From design doc §7. **All recommendations accepted by the user
on 2026-12-18**; this plan is written against them as settled.
The right-hand column records which tasks rely on each row —
reopening a row reopens those tasks (most are small; B4/B7
would expand scope and require a replan).

| ID | Decision | Settled recommendation (design §7, accepted) | Relies on it |
|---|---|---|---|
| B1 | Planner direction pick: (a) live count (shipped) (b) both-direction scoring (c) max live **bytes** | **(c)** — ablation (`RESULTS-2.md` §3): (b) buys ≤0.6% seeks at identical retention; (c) ≡ (a) on all pristine demoted files, retention-first | T0.1 (planner), T1.2 (executor logs/diagnostics), T3.1 (expected retained sets), T4.2/T4.3 (B=0 direction must reproduce Ordered — see risk R5, §7) |
| B2 | Precapture selection when need > budget: (a) wire-density desc (b) dest order (c) largest first | **(a)** — most wire saved per budget byte, deterministic tiebreaks | T0.1, T3.1 (over-budget precapture fixture) |
| B3 | `cap=0`: (a) keep Ordered in v1, fold in phase 4 (b) fold immediately | **(a)** for phases 0–3; **(b)** is phase 4, after the B=0 equivalence suite | T4.1–T4.4 entirely. Phase 2 wording is written for (a) and re-synced in T4.4 |
| B4 | Staged fast path: (a) keep (b) one-band Banded | **(a)** — download window, forward writes, uncapped default untouched; folding Staged is out of scope (§3.2) | T1.2. If (b): stop and replan — window generalization becomes prerequisite work |
| B5 | New opt-out flag: (a) none (b) `--chunk-banded/--no-banded` | **(a)** — `cap=0` is the opt-out; existing flag semantics only | T2.1 (help surface), T4.4. If (b): add cli/config/limits wiring tasks across phases 1–2 |
| B6 | G-only sizing: (a) band budget = `J_eff=G` + document `G/jobs` guidance (b) rescale by jobs internally | **(a)** — don't reinterpret either flag silently | T1.2 (permit = planned peak ≤ cap ≤ `J_eff`, no rescaling), T2.1 (`G/jobs` guidance text) |
| B7 | Downloads in bands: (a) sequential v1 (b) window/staging prefetch v1 | **(a)**; (b) is design §6.6 follow-up (window writes would clobber future bands' sources) | T1.2. If (b): stop and replan — prefetch/charging design is new scope |

Two further points, not in B1–B7, **settled by the user
2026-12-18**:

- **`ram_shortage` is replaced by tier file counts.**
  `RepairDiagnostics.ram_shortage: bool` and
  `record_ram_shortage()` are removed in T1.2 (not deferred:
  after phase 1 the bool could never be set again) and
  replaced by two `u64` test-seam counters, **no SUMMARY key
  in v1** (staging precedent, design §6.3):
  `chunk_staged_files` — files repaired with the chunk
  Staged tier — and `chunk_banded_files` — files repaired
  with the chunk Banded tier. Counting point: incremented
  once per file at dispatch into that tier's in-place patch
  (the point where `record_ram_shortage`/`record_order` fire
  today, `inplace.rs:155,641`), i.e. an attempt-level count,
  stated in the field doc comments — not a success-fold
  count. Ordered files at `cap=0` (phases 0–3) increment
  neither counter; from T4.2 they increment
  `chunk_banded_files`. All test asserts migrate in T1.2
  (§4.1); the bands/precaptured-bytes counters in §6.3 of
  the design remain as additional banded seams.
- **Default-tier question deferred, Staged stays.**
  (`RESULTS-2.md` §§2, 5: uncapped windows reach ~0.76 GiB
  at jobs=4.) Settled: keep Staged for `payload ≤ cap`
  including uncapped (B4a) through this plan; revisit
  whether Banded should become the uncapped default only
  **after the phase-3 measurements (T3.1)**, as a separate
  decision with its own tasks if adopted. No task here
  changes the uncapped default.

## 3. Scope

### 3.1 In scope: phases 0–4 (design §6.7, exactly)

| Phase | Goal | Tasks |
|---|---|---|
| 0 | Planner only, no behaviour change | T0.1 |
| 1 | Banded tier live for over-cap files | T1.1, T1.2 |
| 2 | Contracts sync (help, living docs, other TEMP docs) | T2.1, T2.2, T2.3 |
| 3 | Prove it: swept caps, peaks, retention, resume | T3.1 |
| 4 | Fold Ordered into Banded at B=0 (equivalence suite first; deletion commit separate) | T4.1–T4.4 |

Cutoff rule (design §5, unchanged by phasing except phase 4):
`payload ≤ cap → Staged`; `cap == 0 → Ordered` (phases 0–3) /
`Banded(B=0)` (phase 4); else `Banded`. No other cutoff.
Sub-chunk caps degrade per chunk, never per file.

### 3.2 Explicitly out of scope

- Folding **Staged** away (design §3G, §6.6): needs the download
  window generalized to banded downloads first. Separate
  decision, separate doc.
- Disk-spill Staged rung (design §3E): deferred orthogonal rung
  for `cap=0` + scratch-allowed runs; not the answer here.
- Full topological scheduling (design §3F): the planner is
  written to be replaced by it later; not built here.
- Banded download window/prefetch (B7a), sub-chunk segment
  capture for chunk > cap, duplicate-source capture dedup
  (design §6.6) — the last two are measured unnecessary
  (`RESULTS-2.md` §2: max chunk 4.0 MiB) and covered by the
  per-chunk LiveCopy fallback.
- Banded-aware `--scan` estimate (design §6.6): scan keeps the
  Ordered figure as budget-blind upper bound; `scan.rs`
  untouched (wording refresh only, T2.2).
- Temp mode (no banded tier needed, `RESULTS-2.md` §5),
  the patch executor, `repair-policy` mode resolution, the
  verify/redo tail (`inplace/verify.rs`) — all untouched.
- Any `SUMMARY` key for banded counters in v1 (design §6.3):
  test-seam diagnostics only. (The tier file counts of §2
  are likewise test-seam only.)
- Changing the uncapped default tier (§2, settled): Staged
  stays the default; revisit after T3.1 measurements only.

## 4. Current pins and contract texts (verified at `ce067f3e`)

### 4.1 Tests that pin demotion — update or invert (by task)

| Location | Pins today | Disposition |
|---|---|---|
| `src/repair/file/inplace.rs:1242-1257` `the_tier_decision_table_is_pinned` (assert at `:1252`: `decide_tier(11, Some(10)) == Ordered`; comment `:1250` "one byte over demotes") | Over-cap → Ordered; `Some(0)` → Ordered (`:1248-1249`) | **T1.2**: `:1252` → `Banded`, comment reworded. Rest unchanged. **T4.2**: `:1248-1249` → `Banded` (B=0); T4.3 keeps. |
| `tests/repair_machinery.rs:961-1014` `the_three_tiers_produce_the_same_file`, shortage sub-run `:997-1013` (global 16 < payload 64: `peak_mem_budget_bytes == 0`, `ram_shortage`) | Over-cap (via `J_eff`) → Ordered, peak 0, shortage recorded | **T1.2**: invert shortage sub-run — `chunk_banded_files == 1`, `chunk_staged_files == 0` (the §2 replacement for `ram_shortage`); peak ≤ cap (exact value per planner disposition for a 64-byte chunk at cap 16 — pin from the T0.1 table, do not assume). Staged arm gains `chunk_staged_files == 1`; cap=0 arm both counts 0 (phases 0–3). **T4.3** (optional rename): name/comments say "three tiers". |
| `tests/repair_machinery.rs:1019-1035` `a_per_job_shortage_is_not_the_same_thing_as_staging_nothing` (`:1034` shortage assert at job cap 16) | Shortage vs mode distinction | **T1.2**: invert and rename/recomment — cap=0 mode: both file counts 0; over-cap: `chunk_banded_files == 1`, `chunk_staged_files == 0` (e.g. "the zero mode and the banded rung are different decisions"). |
| `tests/repair_machinery.rs:1119-1138` `the_per_job_cap_decides_the_tier_before_any_wait` (job 100 < payload 128, pool 1000: `ram_shortage`, peak 0, `:1132-1136`) | Cap decides demotion before any pool wait | **T1.2**: invert per design §6.5 — Banded precaptures one 64-byte chunk, reuses both, peak 64, `chunk_banded_files == 1`, no chunk hits; point becomes "cap decides banding before any pool wait". |
| `tests/repair_machinery.rs:1087-1114` `a_job_over_the_pool_waits_and_keeps_its_tier`; `:1144-1171` `a_wait_never_changes_the_rung`; `:1227-1245` `zero_pool_stages_nothing_and_never_waits` | Pool wait never demotes; zero pool = mode | Tier outcomes **unchanged phases 0–3** (payloads fit `J_eff` or cap=0 → Ordered); **T1.2** migrates only their `!ram_shortage` asserts (`:1103,1166,1238`) to count asserts per §2 (two-file stagings: `chunk_staged_files == 2`; zero pool: both 0). **T4.1** adopts them as B=0 equivalence pins; from T4.2 the zero-pool arm's counts become `chunk_banded_files == 2` (the one deliberate label change, T4.2), everything else verbatim. |
| `tests/repair_machinery.rs:1259-1469` direction suite at cap 0 (`a_uniform_upward_shift_…:1259`, `…downward…:1320`, `a_tie_goes_to_the_ascending_order:1386`, `an_overlapping_layout_salvages_only_a_source_no_earlier_write_overwrote:1423`; asserts `diag.ascending/salvaged/salvaged_of` + fetch sets `:1444-1467`) | Ordered direction, salvage counts, fetch sets at `cap=0` | **Unchanged phases 0–3. T4.1** is the equivalence core: this suite (plus gaps filled there) must pass on the old Ordered code, then again after T4.2 routing and T4.3 deletion. |
| `src/repair/file/inplace.rs:1082-1153` `an_unreadable_staged_source_falls_back_to_download`; `:1162-1226` `an_unreadable_ordered_source_falls_back_and_a_write_refusal_does_not` | Capture/live-copy fallback semantics | **T1.1**: staged test unchanged through the `capture_source` refactor. **T4.3**: ordered test keeps passing if `copy_ordered_source` is renamed (update name/comments only). |
| `tests/cli_contract.rs:224-233` `help_output_matches_the_expected_render` + `tests/fixtures/help_long.txt:71` | Long-help render incl. "next cheaper path (e.g. ordered instead of staged writes). `0` forces the cheapest path" | **T2.1**: no test-code change; regenerate fixture from the new render per the panic instruction at `cli_contract.rs:227-231` (keep `[EXE]`). **T4.4**: regenerate again for the B=0 wording. |

`ram_shortage` replacement sites (§2, executed in **T1.2**):
`src/repair/diagnostics.rs:52-55` (field), `:205-208`
(`record_ram_shortage`); `src/repair/file/inplace.rs:155`
(only call); tests at `tests/repair_machinery.rs:1011,1026,
1034,1103,1132,1166,1238` — all migrate to
`chunk_staged_files`/`chunk_banded_files` asserts in T1.2,
and `grep -rn ram_shortage src tests` must be clean from
T1.2 on (phase-1 grep gate, §6).

### 4.2 Operator and living-contract texts that restate demotion

| Location | Text today | Task |
|---|---|---|
| `src/cli.rs:288-291` doc on `--max-job-mem-budget-bytes` | "repaired by the next cheaper path instead (e.g. ordered instead of staged writes). `0` forces the cheapest path" | T2.1 → "repaired in bands within the cap; `0` forces the zero-RAM ordered path" + `G/jobs` guidance (B6a). Global-flag doc `:277-280` (wait never demotes) stays true — check, expected untouched. Test comment `:1380-1381` ("keeps the demotion threshold") reworded in the same commit. |
| `src/config.rs:459-465` `job_mem_budget` doc | "repaired by the next cheaper rung … with less reuse" | T2.1 (comment only; behaviour of `J_eff` unchanged). Found by grep at `ce067f3e`; not in design §6.4's list. |
| `src/repair/scope/limits.rs:87-94` field doc; `:110-116` `effective_mem_budget_bytes` doc | "next cheaper rung … less reuse"; "old demotion threshold"; "zero-RAM rung" | T2.1 (comments only). Same grep provenance. |
| `README.md:100` flag table | "repaired by the next cheaper one. `0` forces the cheapest path" | T2.1. `:99` (global) stays true. |
| `docs/girpr/scope-limitations.md:456-468`, esp. `:460-463` | per-job budget "picks the repair rung … next cheaper one … `0` forces the cheapest" | T2.1. |
| `docs/girpr/repair-chunk-spec.md:226-230` tier table; `:251-256` rung paragraph; `:257-258`; `:287-305` ordered-tier rule | Two tiers only; "payload does not fit → ordered" (`:229`); "written in the ordered direction instead" (`:254-256`) | T2.2: add Banded row, rewrite the rung paragraph, add band rule + precapture rule beside the ordered rule. Scan wording `:298-305` of `scope-limitations.md` also refreshed in T2.2 (ordered figure stays as budget-blind upper bound — numbers unchanged). |
| `docs/girpr/machine-contracts.md:70-72` (and `:30-31`) | `peak_mem_budget_bytes=`/`limited=1` emission conditions; names no demotion | T2.2 **verify-only** (design §6.4 agrees): expected no edit; if touched, wording only in the same commit. |
| `src/repair/file/inplace.rs:143-156,430-445` comments + over-cap info log | "policy demotion … ordered tier" log line `:150-154` | T1.2 (with the behaviour change; log becomes the banded-tier line). |
| `src/repair/diagnostics.rs:52-55,205-208` | `ram_shortage` bool + recorder ("ordered tier was chosen because of a shortage") | T1.2: **replace** with `chunk_staged_files`/`chunk_banded_files` counters (§2); field and recorder deleted in that commit. |

### 4.3 Other pending TEMP docs (grep-verified at `ce067f3e`)

- **`TEMP-bundle-streaming-evaluation.md` §7, lines 400–421 —
  edit (T2.3).** The P9 bullet (`:408-421`) reads the ladder as
  Patch-before-Chunk with chunk rungs demoting internally
  "(Staged → Ordered today; the bounded/banded tier is a
  separate chunk track…)" (`:410-412`). After phase 1 the
  three-rung truth is: Staged (`payload ≤ cap`) → Banded
  (over cap, cap > 0) → Ordered (`cap == 0` only). The
  "Staged disk-spill is **not** a consumer" clause (`:419-420`)
  stays true (design §3E/§6.6) — widen at most to
  disk-spill for either RAM tier. **T4.4 must re-edit
  `:410-412` again** when Ordered folds (ladder collapses to
  Staged vs Banded(B)).
- **`TEMP-hdiffpatch-inplace-evaluation.md` §6 D9, line 329 —
  verify, at most a clause-widening (T2.3).** Its only
  chunk-tier mention is "chunk Staged disk-spill rejected, not
  a consumer" inside the D9 medium-split cell, cross-referring
  bundle §7 P9. Banded does not change that ruling (disk-spill
  stays deferred, §3.2), so D9's status (`OPEN`) and choice are
  untouched; the expected edit is only "Staged" → "Staged/
  Banded" if the implementer touches the clause at all. All
  other "chunk" mentions in that doc (`:21,25,110,199`…) are
  patch/temp writers, not the RAM tier ladder — no edit.
- **`TEMP-update-predownload-findings.md` — no edit expected
  (T2.3 verification only).** Grep at `ce067f3e` for
  `Ordered|Staged|demot|ladder|rung|Banded` (case-sensitive
  tier spellings) returns **zero** hits. Its "chunk staging"
  mentions (`:3`, `:50`, `:244-245` "Staging stays chunk-only")
  are the staging *store*, not the RAM tier. T2.3 re-runs the
  grep and records the null result; a hit would become a
  wording fix in the same commit.

## 5. Tasks and commits

Conventions: one task = one commit, green on its own; subjects
follow repo style (`repair: …`, `tests: …`, `cli: …`,
`docs(girpr): …` — cf. `9e5217cb`, `e72f043c`, `ce067f3e`).
11 implementation commits. Line numbers are at `ce067f3e`;
re-grep before editing. Every verification command uses
`cargo nextest`.

| Task | Commit subject | Basis (settled §2) |
|---|---|---|
| T0.1 | `repair: add the banded planner to reuse.rs` | B1, B2 |
| T1.1 | `repair: extract shared staged-source capture` | — |
| T1.2 | `repair: repair over-cap files in bands within the cap` | B1, B4, B6, B7 (recommendations) |
| T2.1 | `cli: restate the per-job RAM cap for banded repair` | B5(a), B6(a) |
| T2.2 | `docs(girpr): add the banded tier to the chunk spec` | — (inherits T2.1 wording) |
| T2.3 | `docs(girpr): sync the TEMP evaluations to the banded ladder` | — (T4.4 re-syncs bundle P9) |
| T3.1 | `tests: prove banded peaks and retention at swept caps` | B1, B2 |
| T4.1 | `tests: pin Ordered behaviour for the zero-budget fold` | B3(b) |
| T4.2 | `repair: route the zero cap through the banded planner` | B3(b), B1 |
| T4.3 | `repair: fold Ordered into Banded at budget zero` | B3(b) (fold, §2) |
| T4.4 | `docs(girpr): collapse the tier ladder after the Ordered fold` | B3(b) |

### Phase 0 — planner only

#### T0.1 Banded planner in `reuse.rs` (no callers)

- **Commit:** `repair: add the banded planner to reuse.rs`
- **Basis (settled §2):** B1, B2.
- **Files:** `src/repair/reuse.rs` only (planner beside
  `salvage_order_refs:118-147`, reusing the `survives`
  interval sweep `:160-200`; module doc "The deferred optimum"
  `:58-64` updated to name the planner as the swap point).
- **Change (design §6.1):** pure
  `banded_plan(chunks, sources, source_ok, usable_len, budget)`
  over the bad-chunk sublist returning per-chunk dispositions
  (`Precaptured`, `BandCaptured`, `LiveCopy`, `Download`),
  band boundaries in write order, planned peak and expected
  retained bytes. Direction = max live **bytes**, tie →
  ascending (one `survives` pass per direction — note the
  shipped pick in `order_from:137-138` counts chunks, so the
  planner computes its own byte sums; do not reuse its pick).
  Partition = balanced, `k = ceil(chargeable / budget)`,
  fixed-point ≤6 iterations, deterministic; precapture need
  from the merged written-union simulation band by band;
  over-budget precapture selected by wire density
  (`compressed_size / uncompressed_size` desc, index
  tiebreak), rest `Download`. Oversized chunk → singleton
  band, disposition per step 4 (LiveCopy if it survives every
  earlier scheduled write). Download-only chunks charge 0.
  Holes excluded from written sets exactly as `survives`.
  Two obligations the design leaves implicit, pinned here:
  **(i)** `budget == 0` short-circuits before any division —
  no bands capture; dispositions are `LiveCopy` for the live
  set, `Download` otherwise (T4.2 depends on this);
  **(ii)** if the fixed point has not converged in 6
  iterations, fall back to the last partition with precapture
  trimmed to budget (rest `Download`) — peak ≤ budget must
  hold unconditionally. Nothing calls the planner yet; add a
  narrow `#[allow(dead_code)]` with a remove-at-wiring
  comment if the non-test build warns, deleted in T1.2.
- **Tests added** (house table style, names prefixed
  `banded_` for nextest filtering; design §6.5 planner rows):
  uniform shift up and down at 2 chunks/band → full
  retention, dispositions exact; swap pair at 1-chunk bands →
  precapture rescues both; chunk > budget → LiveCopy;
  source past EOF → Download; overlap-union case mirroring
  `an_earlier_long_chunk_overwrites_a_later_source`
  (`reuse.rs:432`); precapture need > budget → density
  selection, rest Download; direction-fixture where count
  and bytes picks diverge → bytes direction wins, tie →
  ascending; balanced peak < greedy peak at equal band count
  just over cap; budget < chunk size → LiveCopy with
  retained == Ordered salvage on the same fixture; plus the
  `budget == 0` row from (i) above.
- **Verification:**
  `cargo nextest run -p girpr banded` and
  `cargo nextest run -p girpr salvage` (existing reuse pins
  unchanged).
- **Checkpoint:** phase 0 in §6.

### Phase 1 — banded tier live

#### T1.1 `capture_source` refactor (no behaviour change)

- **Commit:** `repair: extract shared staged-source capture`
- **Basis (settled §2):** — (none).
- **Files:** `src/repair/file/inplace.rs` (`stage_sources`
  `:465-511` refactored to a per-chunk `capture_source`
  helper shared by Staged and, from T1.2, Banded; warn/count/
  silent semantics preserved exactly).
- **Tests:** none added or changed. Existing pin
  `an_unreadable_staged_source_falls_back_to_download`
  (`:1082-1153`) and the `stage_sources` call sites
  (`:1098,1121,1137`) must pass unmodified — that is the
  point of splitting this commit out.
- **Verification:**
  `cargo nextest run -p girpr an_unreadable_staged_source_falls_back_to_download`
  and `cargo nextest run -p girpr the_staged_payload_counts_only_salvageable_chunks`.
- **Checkpoint:** phase 1 in §6 (after T1.2; standalone green
  is this task's own gate).

#### T1.2 Banded executor, tier cell, diagnostics, inverted pins

- **Commit:** `repair: repair over-cap files in bands within the cap`
- **Basis (settled §2):** B1, B4(a), B6(a), B7(a) recommendations.
- **Files:** `src/repair/file/inplace.rs` (executor; band loop
  in `patch_chunks` or a new `inplace/banded.rs` submodule if
  it grows, mirroring `window.rs`/`verify.rs` — either way,
  this one commit); `src/repair/diagnostics.rs` (tier file
  counters replacing `ram_shortage`, §2, + banded counters +
  `record_order` reuse);
  `tests/repair_machinery.rs` (inverted pins, §4.1);
  `src/repair/reuse.rs` **only** if a planner API fix from
  T0.1 proves necessary — call it out in the commit body.
- **Change (design §6.2/§6.3):** `Tier::Banded` added
  (`:820-828`); `decide_tier` (`:439-445`) gains the over-cap
  cell, doc `:430-438` rewritten; over-cap info log
  (`:143-156`) becomes a banded-tier line and
  `record_ram_shortage` is deleted with the field (§2):
  instead the tier dispatch records `chunk_staged_files` /
  `chunk_banded_files` once per file entering that tier's
  patch. Permit = planner's **planned peak** (never the cap),
  acquired before the precapture pass; `Cancelled` bails
  before any write, same stopped semantics as Staged
  (`:161-173` pattern); v1 holds the peak for the attempt.
  Precapture pass reads source-ascending; per band: capture
  (source-ascending, via T1.1's helper) → write band in plan
  order → drop captures; precaptured entries drop as written.
  Runtime downgrades (capture read/hash failure, live-copy
  read failure) land on download at the same dest in the same
  order — the semantics `copy_ordered_source` (`:538-578`)
  already establishes; `verify_and_retry` untouched.
  Disjoint download window stays Staged-only
  (`:618`); banded downloads sequential via the existing
  streamed seam (staging-store hits included). Zero-fill +
  `set_len` after the last band, as today. `disjoint` layout
  shape, discard mode (`payload == 0` → Staged-trivial) never
  reach Banded. Diagnostics: record direction + retained via
  existing `record_order` (`diagnostics.rs:182-188`) — the
  task must pin down what `salvaged`/`salvaged_of` mean for
  Banded (retained sourceful count of sourceful bad chunks)
  in the doc comment and tests, since T4.1's equivalence
  depends on it; replace `ram_shortage` with the §2 tier
  file counters (`chunk_staged_files`, `chunk_banded_files`)
  and add the remaining banded counters (bands, precaptured
  bytes) as test-seam fields, **no SUMMARY key** for any of
  them. Ordered files increment neither file counter in
  this phase.
  `peak_mem_budget_bytes` needs no change (same ledger).
- **Tests changed:** §4.1 rows 1–5 (decide_tier table cell;
  `the_three_tiers…` shortage sub-run; `a_per_job_shortage…`;
  `the_per_job_cap_decides…` inverted with reused==2, no
  chunk hits, peak 64, `chunk_banded_files == 1`); every
  surviving `ram_shortage` assert migrates to the §2 counts
  in this commit — `grep -rn ram_shortage src tests` clean
  afterwards.
- **Tests added** (`tests/repair_machinery.rs`, design §6.5):
  over-cap shift file at small cap → repaired, zero chunk
  downloads for the retained set (`mock.chunk_hits()` empty
  for retained chunks), `peak_mem_budget_bytes ≤ cap`,
  `chunk_banded_files == 1` and `chunk_staged_files == 0`;
  interrupted attempt (partial bands written
  — emulate via existing disk-fixture seams in `Rig:161ff` /
  `with_disk`, or a same-file helper if the seams cannot
  express it) → next run completes, downloads only the
  clobbered-source set.
- **Verification:**
  `cargo nextest run -p girpr the_tier_decision_table_is_pinned`;
  `cargo nextest run -p girpr the_three_tiers_produce_the_same_file`;
  `cargo nextest run -p girpr the_per_job_cap_decides_the_tier_before_any_wait`
  (this test is renamed in this commit — re-run it under its
  new name, grep to confirm); then the phase gate in §6.
- **Checkpoint:** phase 1 in §6.

### Phase 2 — contracts sync

#### T2.1 Operator flag texts + help fixture

- **Commit:** `cli: restate the per-job RAM cap for banded repair`
- **Basis (settled §2):** B5(a), B6(a).
- **Files:** `src/cli.rs:288-291` (help doc) and `:1380-1381`
  (test comment); `tests/fixtures/help_long.txt:71`
  (regenerated render, `[EXE]` kept); `README.md:100`;
  `docs/girpr/scope-limitations.md:460-463` (in the RAM-budget
  paragraph `:456-468`); `src/config.rs:459-465` and
  `src/repair/scope/limits.rs:87-94,110-116` (doc comments
  only — no behaviour change; `J_eff` arithmetic untouched).
- **Change:** "next cheaper path" → "repaired in bands within
  the cap; `0` forces the zero-RAM ordered path", plus the
  B6 guidance: with only `--max-global-mem-budget-bytes G`
  set, banded files can charge up to ~G and serialize — set
  `--max-job-mem-budget-bytes ≈ G/jobs` for banded
  parallelism (design §5). Global-flag texts
  (`cli.rs:277-280`, `README.md:99`,
  `scope-limitations.md:458-460`) say "wait never demotes" —
  still true, expected untouched.
- **Tests:** none added/changed in code;
  `help_output_matches_the_expected_render`
  (`tests/cli_contract.rs:224`) goes green on the regenerated
  fixture. `the_mem_budget_is_none_unless_it_was_asked_for`
  (`cli.rs:1374`) behaviour asserts unchanged.
- **Verification:**
  `cargo nextest run -p girpr --test contracts help_output_matches_the_expected_render`
  and `cargo nextest run -p girpr the_mem_budget_is_none_unless_it_was_asked_for`.
- **Checkpoint:** phase 2 in §6.

#### T2.2 Living contracts (chunk spec, scan wording, machine check)

- **Commit:** `docs(girpr): add the banded tier to the chunk spec`
- **Basis (settled §2):** — (none) (wording inherits T2.1).
- **Files:** `docs/girpr/repair-chunk-spec.md` (Step 6);
  `docs/girpr/scope-limitations.md:298-305` (scan paragraph);
  `docs/girpr/machine-contracts.md:70-72` (**verify only**).
- **Change:** tier table `:226-230` gains a Banded row
  (when: payload over a nonzero cap; RAM: planned peak ≤ cap;
  reuse: as Staged pristine; writes: wrong chunks in bands;
  direction: salvage direction) and the ordered row's "when"
  narrows to "the cap is `0`"; rung paragraph `:251-256`
  rewritten (over-cap is banded within the cap, not demoted);
  `:257-258` patch sentence gains "and in bands in the
  banded tier"; new band-rule subsection beside "The ordered
  tier's rule" (`:287-305`): bands, precapture rule,
  dispositions, planned-peak permit, per-chunk degradation
  at sub-chunk caps. Scan paragraph: ordered figure remains
  the budget-blind upper bound banded realizes ≤ it — wording
  only, `scan.rs` untouched. `machine-contracts.md:70-72`:
  checked at `ce067f3e`, names no demotion (`limited`/peak
  emission conditions only) — expected **no edit**; do not
  invent one.
- **Tests:** none (docs). Grep verification in §6.
- **Checkpoint:** phase 2 in §6.

#### T2.3 Other TEMP docs sync (named edits, §4.3)

- **Commit:** `docs(girpr): sync the TEMP evaluations to the banded ladder`
- **Basis (settled §2):** — (none).
- **Files:** `docs/girpr/TEMP-bundle-streaming-evaluation.md`
  §7 (`:408-421`); `docs/girpr/TEMP-hdiffpatch-inplace-evaluation.md`
  §6 D9 (`:329`, clause only, if touched);
  `docs/girpr/TEMP-update-predownload-findings.md` (expected
  untouched — verification only, §4.3).
- **Change:** bundle P9 bullet: replace "(Staged → Ordered
  today; the bounded/banded tier is a separate chunk track)"
  (`:410-412`) with the three-rung ladder; disk-spill clause
  (`:419-420`) widened at most to "chunk (Staged/Banded)
  disk-spill"; patch-only disk-journal ruling unchanged.
  Inplace D9: "chunk Staged disk-spill rejected" →
  "chunk Staged/Banded disk-spill rejected" **only if** the
  implementer touches the clause — the ruling (reject, per
  design §3E/§6.6) and D9's OPEN status do not change.
  Predownload: re-run the §4.3 grep; record "no tier text —
  no edit" in the commit body.
- **Tests:** none. Grep verification in §6.
- **Checkpoint:** phase 2 in §6.

### Phase 3 — prove it

#### T3.1 Swept-cap proof tests through the real paths

- **Commit:** `tests: prove banded peaks and retention at swept caps`
- **Basis (settled §2):** B1, B2.
- **Files:** `tests/repair_machinery.rs` only (reuse
  `shift_down:432`/`shift_up:455`/`swapped:1046` fixtures and
  the `Rig` harness).
- **Change:** expand T1.2's integration coverage into the
  phase-3 matrix (design §6.7): the bounded-tier fixtures at
  caps 16/64/256 — in fixture units, byte-scale analogues of
  the sim's MiB caps; do not allocate MiB fixtures merely for
  units. Per fixture × cap: file byte-exact; retained ≥ the
  same fixture run at `cap=0` (Ordered baseline in-test);
  `peak_mem_budget_bytes ≤ cap`; zero chunk hits for the
  retained set; tier counts match the expected tier per
  cell (`chunk_banded_files == 1`, `chunk_staged_files == 0`
  over cap; both 0 at the cap=0 baseline). Include: shift
  up/down (direction both ways), swap (precapture rescue),
  just-over-cap balanced-peak case (peak strictly below cap
  — the T0.1 planner expectation carried end-to-end),
  sub-chunk cap (cap < every chunk → LiveCopy-shaped,
  retained == Ordered baseline; mixed sizes → retained ≥
  baseline per `RESULTS-2.md` §8C), interrupted-attempt resume expanded
  from T1.2 (partial bands → resume downloads only the
  clobbered set). Seek counts are **not** asserted — there is
  no seek counter in the harness; phase 3 proves retention,
  wire and peaks, and cites RESULTS/RESULTS-2 for seeks.
- **Tests added:** `banded_*`-named cases in
  `tests/repair_machinery.rs` as above.
- **Verification:**
  `cargo nextest run -p girpr --test repair banded`;
  then the phase gate in §6.
- **Checkpoint:** phase 3 in §6.

### Phase 4 — fold Ordered (B=0 equivalence first)

#### T4.1 B=0 equivalence suite (tests only, on the old code)

- **Commit:** `tests: pin Ordered behaviour for the zero-budget fold`
- **Basis (settled §2):** B3(b).
- **Files:** `tests/repair_machinery.rs` (additions only);
  `src/repair/file/inplace.rs` unit tests only if a gap is
  found there (name the gap in the commit body).
- **Change:** **no behaviour change.** Pin, at `cap=0`, the
  full observable Ordered surface the fold must reproduce:
  dispositions (fetch sets via `mock.chunk_hits()`),
  `diag.ascending`/`salvaged`/`salvaged_of` and chunk stats
  (`chunks_reused`/`chunks_downloaded`/`chunks_kept`), tier
  file counts (both 0 at cap=0 pre-fold — the **one**
  deliberate observable change at T4.2, where they become
  `chunk_banded_files == <files>`, `chunk_staged_files == 0`),
  `peak_mem_budget_bytes == 0`, byte-exact outputs — on
  fixtures covering: uniform shift up (`:1259`), down
  (`:1320`), tie → ascending (`:1386`), overlapping layout
  (`:1423`), mixed-direction (sources both ways — fill if
  missing), and the T0.1 planner's `budget == 0` table rows
  as the expected disposition sets. Most of this exists
  (§4.1); this task fills gaps and states the suite as one
  filterable set (shared `banded_b0_` prefix or a comment
  block naming the constituent tests). **Must pass on the
  pre-fold code** — that is the control run.
- **Tests added:** gap-fills only, per above.
- **Verification:**
  `cargo nextest run -p girpr --test repair banded_b0` (plus
  the pre-existing direction filters from §4.1) and
  `cargo nextest run -p girpr banded` (planner B=0 rows).
- **Checkpoint:** phase 4 gate 1 in §6 — suite green
  **before** any routing change.

#### T4.2 Route `cap == 0` through the planner

- **Commit:** `repair: route the zero cap through the banded planner`
- **Basis (settled §2):** B3(b), B1.
- **Files:** `src/repair/file/inplace.rs` (`decide_tier:439`
  `Some(0)` cell → `Banded` with budget 0; patch dispatch;
  permit skipped when planned peak is 0; `record_order` fed
  from the planner's live/retained set); `src/repair/reuse.rs`
  only for a B=0 planner edge found by T4.1's rows.
- **Change:** Over-cap files unchanged. At B=0 the executor
  runs the band loop with LiveCopy/Download dispositions
  only (no capture, no permit), incrementing
  `chunk_banded_files` per dispatched file (§2); the Ordered branch remains in
  the tree but unreachable from `decide_tier` until T4.3 —
  comment it as such. The old over-cap log line is already
  gone (T1.2); the cap=0 path must emit no new log line that
  T4.1's pins would see (eyeball in §6).
- **Tests changed:** `the_tier_decision_table_is_pinned`
  `Some(0)` rows (`:1248-1249`) → `Banded`; tier-count
  asserts at cap=0 (T4.1 pins, `three_tiers` cap=0 arm,
  `zero_pool…`) both-0 → `chunk_banded_files == <files>`.
  No other T4.1 assertion changes.
- **Tests added:** none — T4.1's suite is the test.
- **Verification:** T4.1's exact commands, re-run; plus
  `cargo nextest run -p girpr the_three_tiers_produce_the_same_file`
  (cap=0 sub-run: peak 0, byte-exact, fetch set unchanged).
- **Checkpoint:** phase 4 gate 2 in §6.

#### T4.3 Delete the Ordered branch (separate, revertable)

- **Commit:** `repair: fold Ordered into Banded at budget zero`
- **Basis (settled §2):** B3(b) (fold in phase 4).
- **Files:** `src/repair/file/inplace.rs` (delete `Tier::Ordered`
  `:820-828` and the ordered arm of the patch loop
  (`:618-695` region: `disjoint_downloads` Staged-only check
  stays; `record_order` call `:641` replaced by the planner-
  fed recording from T4.2); `copy_ordered_source:538-578`
  **survives** as the shared live-copy helper (rename to
  `copy_live_source` permitted here — then update its unit
  test `:1162-1226` name/comments; behaviour asserts
  unchanged); `src/repair/reuse.rs` (`salvage_order_refs`
  remains as the planner's live computation — do not delete;
  the cfg(test) `salvage_order` helper stays).
  `ram_shortage` is already gone since T1.2 (§2) —
  `grep -rn ram_shortage src tests` stays clean here.
  `decide_tier` collapses to Staged vs Banded(B).
- **Tests changed:** decide_tier table (final form: no-cap/
  fits → Staged; `Some(0)` and over-cap → Banded);
  `the_three_tiers_produce_the_same_file` renamed/recommented
  if the implementer prefers (two tiers, three sub-runs).
  No assertion in T4.1's suite may change.
- **Verification:** T4.1's commands re-run (third time:
  before, after routing, after deletion), plus full phase
  gate `cargo nextest run -p girpr`.
- **Checkpoint:** phase 4 gate 3 in §6.

#### T4.4 Contracts re-sync + TEMP drop

- **Commit:** `docs(girpr): collapse the tier ladder after the Ordered fold`
- **Basis (settled §2):** B3(b) (via T4.3 landing).
- **Files:** `src/cli.rs:288-291` + `tests/fixtures/help_long.txt:71`
  (regenerated; "`0` forces the zero-RAM ordered path" →
  "`0` repairs with no staging (live-copy/download only)");
  `README.md:100`; `scope-limitations.md:460-463`;
  `src/config.rs:459-465`, `src/repair/scope/limits.rs:87-94,110-116`
  (comment wording: "zero-RAM rung" etc.);
  `docs/girpr/repair-chunk-spec.md` (tier table: ordered row
  deleted, Banded row's "when" gains `cap == 0` at B=0; band
  rule from T2.2 becomes the only non-Staged rule);
  `docs/girpr/TEMP-bundle-streaming-evaluation.md:410-412`
  (P9 ladder collapses to Staged vs Banded(B) — still a
  pending TEMP, sync only);
  `docs/girpr/TEMP-hdiffpatch-inplace-evaluation.md:329`
  (re-verify D9 clause — disk-spill ruling unchanged, expect
  no edit); `docs/girpr/TEMP-update-predownload-findings.md`
  (re-run §4.3 grep — expect no edit). Finally delete
  `docs/girpr/TEMP-chunk-banded-tier.md` and this plan file
  per their banners, **in this commit**, once the living
  contracts carry the semantics.
- **Tests:** `help_output_matches_the_expected_render` on the
  regenerated fixture; greps in §6.
- **Verification:**
  `cargo nextest run -p girpr --test contracts help_output_matches_the_expected_render`;
  `cargo nextest run -p girpr`.
- **Checkpoint:** phase 4 gate 4 in §6 (close-out).

## 6. Review checkpoints (per phase)

Each phase is shippable and leaves the tree green (design
§6.7). "Full gate" below means `cargo nextest run -p girpr`.
Rollback is per-commit revert in reverse order; phases 0–3
revert independently of each other, and T4.3's deletion is
its own revertable commit.

### Phase 0 — after T0.1

- **Must be green:** `banded` planner tests + existing `salvage`
  pins (§5 T0.1). `git diff` touches `reuse.rs` only.
- **Eyeball:** planner emits planned peak ≤ budget on every
  fixture (assert in-test); dispositions on the swap fixture
  show `Precaptured` for both chunks at 1-chunk bands;
  no new compiler warnings (the `#[allow(dead_code)]` note).
- **Sim-parity spot check (design §6.7):** transcribe one
  `bounded_tier_sim.py` case (shift + swap) into planner
  fixtures and compare dispositions. Caveat: the committed
  sim plans **both** directions (retained→seeks pick);
  under revised B1 the parity target is the `banded_bytes`
  ablation (`RESULTS-2.md` §3 — seeks identical to shipped/
  bytes on every pristine row), so compare dispositions and
  retained under the forced bytes direction, not the sim's
  headline pick. A mismatch is a stop-and-reconcile, not a
  tune-the-test.
- **Go:** all above green; B1/B2 settled (§2) — no design
  change needed mid-phase.
- **No-go:** peak > budget anywhere; fixed-point fallback
  (T0.1 ii) exercised by a pristine fixture (indicates the
  partition logic, not the fallback, is wrong).
- **Rollback:** revert T0.1. Dead code only; nothing to
  unpick.

### Phase 1 — after T1.2

- **Must be green:** full gate. Specifically the inverted
  pins (§4.1 rows 1–4) and the unchanged cap=0/uncapped
  sub-runs (`the_three_tiers…` Staged and by-mode arms,
  direction suite `:1259-1469` untouched at cap 0).
- **Eyeball:** (i) log: over-cap files now log a banded-tier
  line; the old "do not fit the RAM budget -> ordered tier"
  line (`inplace.rs:150-154`) never appears; (ii)
  `peak_mem_budget_bytes ≤ cap` on every over-cap fixture
  and `< cap` on the just-over-cap balanced case;
  (iii) tier counts on all over-cap tests
  (`chunk_banded_files` ≥ 1, `chunk_staged_files == 0`), and
  `grep -rn ram_shortage src tests` clean (§2 replacement
  landed in T1.2);
  (iv) retained counts: `chunks_reused` equals the Staged
  arm's on shift/swap fixtures, `chunk_hits()` empty for the
  retained set; (v) banded diag counters move (files ≥ 1,
  bands ≥ 2 on the multi-band fixture, precaptured bytes > 0
  only on the swap fixture); (vi) cap=0 diagnostics
  (`ascending`/`salvaged`) byte-identical to pre-phase-1.
- **Known-stale-not-yet-synced (not a failure):** T2.1/T2.2
  texts (`cli.rs`, `config.rs`, `limits.rs`, README,
  `scope-limitations.md`, chunk spec) still say "next
  cheaper" — they are phase 2's queue. Grep-clean is a
  phase-2 gate, not this one.
- **Go:** full gate green; no cap=0 or uncapped observable
  changed; peak invariant holds on all fixtures including
  interrupted resume.
- **No-go:** any retained < Ordered-baseline on pristine
  fixtures (design invariant breach — stop, do not tune
  fixtures); any peak > cap; the resume test cannot be
  expressed with existing seams and needs harness surgery
  beyond this commit (split it out rather than weakening
  the assertion).
- **Rollback:** revert T1.2, then T1.1. Restores exact
  demotion behaviour; contracts were not yet synced, so no
  doc revert needed.

### Phase 2 — after T2.3

- **Must be green:** `help_output_matches_the_expected_render`
  (regenerated fixture); full gate (docs-only commits, but
  the fixture is code-adjacent).
- **Eyeball:** help render diff is confined to the per-job
  flag paragraph (+ `[EXE]` intact); `git diff --stat` per
  commit matches §5 file lists (T2.2's machine-contracts and
  T2.3's predownload expected absent).
- **Grep gate:** no text outside the historical records
  (design doc, `docs/archive/…`, this plan) still says
  over-cap → Ordered / "next cheaper" / "one byte over
  demotes". Sample searches:
  `git grep -n "next cheaper" -- src docs/girpr README.md` and
  `git grep -n "payload does not fit" -- docs/girpr/repair-chunk-spec.md`
  must be clean (living docs + code comments).
- **Go:** grep gate clean; bundle P9 shows the three-rung
  ladder; inplace D9 verified (edit or recorded no-edit);
  predownload null-grep recorded in T2.3's commit body.
- **Rollback:** revert T2.3/T2.2/T2.1 individually (docs
  only). Note: once phase 2 ships, reverting docs alone
  reintroduces lying docs — rollback means reverting the
  phase-1 code too.

### Phase 3 — after T3.1

- **Must be green:** `banded` integration filters + full
  gate.
- **Eyeball:** the §8 expectation table — per fixture×cap:
  `peak_mem_budget_bytes ≤ cap` (strictly `<` on balanced
  cases), retained ≥ cap=0 baseline, fetch sets match the
  planner dispositions from T0.1, resume downloads exactly
  the clobbered set. Numbers are fixture-scale; compare
  *relations* (peak vs cap, retained vs baseline), not the
  sim's GiB-scale seek counts, which tests cannot observe.
- **Go:** every matrix cell satisfies retained ≥ Ordered
  baseline and peak ≤ cap; interrupted-resume cells green.
  After the gate, the default-tier question (§2) is
  revisited with these measurements as a separate user
  decision — it acquires tasks only if adopted then.
- **No-go:** any retained regression at any cap (including
  sub-chunk caps — `RESULTS-2.md` §8C says ≥ 0 everywhere;
  a negative diff falsifies the planner on that geometry).
- **Rollback:** revert T3.1 (tests only; no behaviour to
  restore).

### Phase 4 — gates 1–4 (T4.1–T4.4)

- **Gate 1 (before routing, after T4.1):** equivalence suite
  green on the **old** Ordered code. This is the control
  run; if a needed pin cannot be made to pass pre-fold, the
  fold does not start. (The tier-count asserts pinned here
  are the one deliberate label change T4.2 makes, §2.)
- **Gate 2 (after T4.2):** the identical suite green after
  routing (except the deliberate tier-count label change:
  cap=0 now `chunk_banded_files == <files>`); decide_tier
  table updated; **eyeball stdout/stderr
  for new log lines on the cap=0 path** (there must be none
  the suite's fetch-set/diagnostic pins would miss — log
  text is eyeballed, not asserted, unless a pin exists).
  `peak_mem_budget_bytes == 0` at cap 0 everywhere.
- **Gate 3 (after T4.3):** suite green a third time;
  full gate green; `git grep -n "Tier::Ordered" -- src` is
  empty, and `copy_ordered_source` appears only as the
  shared live-copy helper under its kept name (or not at
  all, if renamed in T4.3). Direction risk R5 (§7) is discharged or
  escalated here: if a mixed-direction fixture's
  bytes-direction pick differs from Ordered's count-direction
  pick, retained/log lines will differ — that is a B1
  consequence to surface at this gate, not to patch around
  by editing the fixture.
- **Gate 4 (after T4.4):** grep gate re-run (phase-2
  searches, now also clean for "zero-RAM ordered path" in
  living texts); TEMP design + plan deleted; bundle P9
  collapsed ladder; full gate green.
- **Rollback:** T4.1 tests-only revert; T4.2 revert restores
  Ordered for cap=0 while Banded over-cap stays (planner
  B=0 rows become unused again); **T4.3 deletion reverts as
  one commit** — it is deliberately separate from T4.2 so
  the deletion never has to be untangled from the routing;
  T4.4 docs revert independently (but after T4.3 ships,
  docs revert alone reintroduces lying docs, as phase 2).

## 7. Risks and unknowns carried forward

From design doc §8 — carried here so the plan cannot lose
them; none is retired by writing the tasks down.

- **R1 Planner/executor drift (safety-critical).** A
  disposition bug writes wrong bytes that only the
  whole-file MD5 catches — then the redo downloads (cost,
  not corruption: every captured byte is hash-gated and the
  final gate is whole-file). Mitigation: the planner is the
  *only* place the written-union simulation lives; executor
  downgrade-only semantics (§6.1); T0.1's table mirrors
  `survives` boundary cases exactly (overlap union, source
  past EOF, own-destination exemption).
- **R2 Pool serialization.** Under G-only budgets (`J_eff =
  G`, B6a) big banded files charge up to ~G and effectively
  serialize while `jobs` slots wait — a throughput
  regression vs today's parallel Ordered storm on HDD-bound
  runs. Accepted + documented (T2.1 guidance); measure
  before complicating (no internal rescaling in this plan).
- **R3 Real damaged geometry ≠ models.** `RESULTS-2.md` §1
  models bitrot/hole/truncated/interrupted/splice
  (retained ≥ Ordered everywhere, precapture ≤81 MiB pooled
  at 16 MiB), but a real damaged install may differ from
  both models. Bound: budgeted precapture + download
  fallbacks cap the worst case at Ordered-equivalent
  retention by construction — provided T0.1(ii)'s
  never-exceed-budget fallback holds.
- **R4 Hash CPU.** MD5-gating captured bytes is ~payload per
  file — the same work Staged does uncapped, but on
  SSD-only installs with tight caps Banded can be slower
  than Ordered (Ordered's live copies do not hash-gate).
  No media detection exists; none is introduced here.
- **R5 Direction-pick divergence at B=0 (plan-specific).**
  B1(c) bytes-direction ≡ shipped count-direction on all
  *pristine demoted* files measured, but T4.1's
  mixed-direction fixtures are exactly where they can
  diverge, and phase 4 demands byte-identical diagnostics.
  Gate 3 (§6) owns this: a divergence is a B1 escalation,
  not a fixture fix. (Mitigation already in §6.3/T1.2:
  `record_order` semantics for Banded defined in phase 1,
  while both paths still exist to compare against.)
- **R6 Fixed-point termination (plan-specific).** The ≤6
  iteration partition/precapture fixed point (design §6.1)
  must be deterministic and budget-safe on non-convergence
  (T0.1(ii)); a pristine fixture exercising the fallback is
  a phase-0 no-go signal, not a pass.
- **R7 Sim/test scale gap (plan-specific).** Phase 3 proves
  relations on byte-scale fixtures; the GiB-scale seek
  claims (8.5–148×, §8) rest on the event-stream sims and
  the single-machine HDD bench (`RESULTS-2.md` §4:
  ordered 19.0s / banded 15.1s / staged 12.6s on a
  contiguous synthetic file, fragmentation caveat noted
  there). Do not over-claim from green tests.

## 8. Measurement expectations (for phase 3 eyeballs)

From `RESULTS.md` §4 / `RESULTS-2.md` §§1,3,8 — relations to
confirm at fixture scale, not exact numbers:

| Claim | Source |
|---|---|
| Banded seeks vs Ordered (demoted subsets): 8.5–9.0× at 16 MiB, 14.5–20.6× at 64 MiB, 27.7–83.7× at 128 MiB, 117–148× at 256 MiB; vs Staged 1.22–2.49× | RESULTS §4 |
| Damage/interruption: retained ≥ Ordered in all 30 scenario×cap cells; seek ratios 12–33× at 64 MiB; precapture pooled ≤81 MiB | RESULTS-2 §1 |
| Direction ablation: both-direction scoring buys ≤0.6% seeks at identical retention; count ≡ bytes picks pristine; precapture need exactly 0 under shipped/bytes direction on pristine demoted files | RESULTS-2 §3 |
| Under-cap equivalence: one-band Banded ≡ Staged (seeks within 3 events per cohort, retained/wire identical) — the reason B4(a) costs nothing semantically | RESULTS-2 §8A |
| Balanced bands: planned peak p50 64→50–52 MiB at cap 64 (−20%), 255→157–167 MiB at cap 256 (−36–39%), seeks within ±11/cohort vs greedy | RESULTS-2 §8B |
| Sub-chunk caps (256 KiB–1 MiB): Ordered-shaped, retained diff ≥ 0 every pair; real seek wins from ~2 MiB (−16%), decisive by 4 MiB (2.8×) | RESULTS-2 §8C |
| Max chunk 4.0 MiB over 139,462 target chunks (game + en-us), zero >16 MiB — no oversized chunk at any cap ≥4 MiB | RESULTS-2 §2 |

## 9. Close-out criteria

Phases 0–4 done when: T4.4 has landed (living contracts own
the three-tier→two-tier semantics, TEMP design + this plan
deleted, bundle/inplace TEMPs synced at their named lines),
the full gate is green, and the phase-4 grep gate is clean.
Anything settled as deferred (Staged fold, disk-spill,
banded download window, topological planner — §3.2; the
default-tier question, §2: revisit after T3.1 measurements)
remains out of scope per §3.2 — each needs its own decision
row before it acquires tasks.
