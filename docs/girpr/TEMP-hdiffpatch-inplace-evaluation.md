# TEMP: in-place HDIFF13 patching — evaluation of implementation paths

> **TEMP document.** This file records a read-only evaluation (no code
> changed) of how `--patch` could become usable with
> `--repair-mode inplace`/`auto` (today patching requires explicit
> `--repair-mode temp`). It is deleted or folded into the living
> contracts when the chosen design ships. **Status: awaiting user
> decisions** — §6 is the decisions table; the user replies with
> choices and this file is updated in place.
>
> Verified against branch `update-mode` at `07ac3e35` (tree clean) on
> 2026-12-15 by direct file reads and `git show` of the descoped sketch
> (`e0719831:docs/girpr/TEMP-hdiffpatch-internal-plan.md` §3.4). No
> builds or tests were run for this evaluation.

## 1. Premise verification (against HEAD)

| Premise | Verdict | Evidence |
|---|---|---|
| `app/hdiffpatch` is internal, internals exposed, `apply()` over disjoint old/new streams | **PASS, nuance** | `app/hdiffpatch/src/lib.rs:12-19` (internal machinery, no stability promise); `pub` re-exports `Header`, `read_header`, `SectionReader`, `open_section`, `RleDecoder`, varints (`lib.rs:68-74`; visibility-only commit `8bc8a7ba`). `apply<R: Read+Seek, D: Read+Seek, W: Write>` (`app/hdiffpatch/src/apply.rs:513`). Nuance: disjointness is a *contract*, not enforced — a caller could pass two handles to one file today and silently corrupt an unsafe slice. In-place callers must be planner-gated by construction. |
| Executor always writes `{path}.tmp`; `promote_tmp` renames | **PASS** | Temp creation `src/repair/file/patch.rs:603-617` (`attempt_with_slice`); `promote_tmp` length+MD5 gate then rename `src/repair/file/temp.rs:490-557`. Mode-0 copies share the temp (`patch.rs:716-742`). The patch temp *shares* `{path}.tmp` with the chunk temp writer's resume artefact (`temp.rs:237-263`) — relevant to journal naming (§4C). |
| Derivation and dispatch require `RepairMode::Temp` | **PASS but incomplete: a third gate exists** | Derivation `src/repair/plan.rs:1075-1080` (`derive_patch_candidates`); dispatch `src/repair/file/mod.rs:890` (`repair_one_file`). **Third site:** `fetch_patch_bundles` re-guards `repair_mode != Temp` (`src/repair/execute.rs:474-477`). Plus `--help` text (`src/cli.rs:361-365`, pinned by `tests/cli_contract.rs`, `tests/fixtures/help_long.txt`). |
| `--update` trusted files are never candidates | **PASS** | Trust filter (`src/repair/plan.rs:969-978`, applied `:1395-1424`) runs before derivation (`:1447-1448`); derivation intersects with filtered plan (`:1105-1109,1130-1132`). Unchanged by every path below. |
| Target MD5 gate at promote | **PASS** | `promote_tmp` (`temp.rs:508-543`): `verify_whole_file` from one handle, rename only on match, temp deleted on verdict mismatch. |
| Chunk fallback rewrites from network on any patch failure | **PARTIAL** | (1) `PatchOutcome::Fallback` falls through to chunk writers (`mod.rs:909-912`), which may *reuse local/staged chunks*, not necessarily network. (2) Write-ceiling trip is **not** a fallback: `PatchOutcome::CeilingStop` → `Repaired::Stopped`, run stops (`patch.rs:652-656`). In-place paths inherit (2): a ceiling trip mid-write stops the run with a hybrid file. |
| Descoped sketch §3.4 exists; stepper/planner unbuilt | **PASS** | `e0719831` §3.4; descoped by `1bb777fd` (S1-only), file deleted by `f78f0dfd`. At HEAD there is no `SegmentStepper`/`plan_in_place`/`SectionSource` in `app/hdiffpatch` (grep: zero hits). Only S1 shipped. |

**Load-bearing unknown:** the fraction of real slices that are
planner-safe, and the deficit/threatened-size distribution for unsafe
ones. No measurement exists in the repo (live bundles observed
44–71 MB, `docs/girpr/machine-contracts.md` *Patch executor*, but no
cover geometry). Path selection depends on it — see decision D5.

## 2. Sketch §3.4 — critical evaluation

**Correct.** Safety condition `old_i ≥ Q_i`, `Q_i = out_before_i +
copy_i`, under read-chunk-then-write. The chunk offset cancels, so one
per-cover comparison decides the whole cover for any buffer size,
*provided* each chunk is fully read into the buffer before any byte of
it is written (current `add_cover`, `apply.rs:450-469`, 64 KiB buffer,
already has this shape). CopyLength trap correctly included. Zero-length
covers vacuous-safe (incl. `old_i == old_size`). Tail literals always
safe. Backward deltas handled per-cover against current prefix `[0,W)`.
`set_len(new_size)` **last** is critical (early truncation destroys
unread old tail when shrinking) — treat as pinned invariant.

**Gaps/flaws:**

1. **Planner under-validates.** Beyond bounds+safety it can cheaply
   pre-validate, before any mutation: (a) covers section consumed
   exactly; (b) output tiling `Σ(copy_i+cover_i)+tail == new_size`;
   (c) literals declared size `== Σ copy_i + tail`; (d) whole RLE stream
   tiling via `RleDecoder::skip(new_size)` + `is_exhausted()`
   (`apply.rs:324-359,418-422`) — purely positional, no old data needed;
   (e) no trailing slice bytes (`apply.rs:621-633`). With all five, the
   only mid-write failures left are I/O and ceiling trips. Planner and
   applier must share one cover parser/bounds implementation or drift
   becomes a safety bug.
2. **Stepper signature invites desync.** Sketch `copy_cover(old,
   old_pos, len, out)` takes caller values while the stepper advances
   RLE by `len`; mismatched values silently desync RLE. Segment must be
   bound to consumption (pending-segment check; internal crate may add
   an `Error` variant — executor deliberately does not match variants,
   `patch.rs:761`).
3. **`source ≠ target` case ignored.** `resolve_patch_source`
   (`patch.rs:454-479`): named source (possibly ≠ planned rel),
   planned-path-itself, or none. Planner needed only when source and
   target are the same *file* — check by identity
   (`girpr_fs_identity::identity_of`, volume+index), not path spelling
   (hardlink alias). Unknown identity (zero file index) ⇒ treat as
   same-file conservatively.
4. **No unsafe policy settled** (whole-slice vs per-cover punted).
   Whole-slice is the only sane v1; per-cover mid-file mechanism
   switching multiplies failure states.
5. **No upstream/reference in-place precedent.** sisong `patch.c`/
   `patch.h`: disjoint input/output stream abstractions, no same-file
   API. Its `_IS_NEED_CACHE_OLD_BY_COVERS`/`_patch_step_cache_old`
   (preload shortest covers into bounded caller cache, refuse rather
   than allocate ∝ `coverCount`) is a *seek* optimisation — a credible
   shape precedent for B/C, not a safety mechanism. Starward
   (`ChunkUpdateStep.cs:180-225`) and Collapse
   (`SophonPatchAsset.Update.cs:554-596`) both patch into `.tmp`,
   MD5-gate, rename. Nothing to copy.

## 3. Shared substrate (paths A/B/C)

- **Library:** streaming cover iterator + `plan_in_place` (whole-slice
  verdict + `first_unsafe_cover`; B/C add deficit/threatened accounting
  under a caller cap, refuse past cap — never allocate ∝ hostile
  `coverCount`); stepper refactoring `apply()`'s loop
  (`apply.rs:578-606`) so planner/applier/in-place driver share one
  parser and bounds checks. `vectors.rs` must pass unchanged.
  **No `SectionSource`/multi-section source needed:** a planner pass
  can `read_header` over a fresh `SliceClip` today (executor already
  reopens slice files after digesting, `patch.rs:405-416`).
- **Gating:** all three Temp sites (§1) → mode-aware policy; `--help`
  updated. `patch_disk` is built whenever candidates exist
  (`plan.rs:1484-1503`), so the executor's existence-only disk gate
  (`patch.rs:309-320`, `for_id().is_some()`) keeps working mechanically
  for `auto`/`inplace` — whether existence-only is *sufficient* is D7.
- **RW source handle:** `open_and_verify_source` is read-only
  (`patch.rs:512-552`). For `source == target`, open RW once via
  `open_inplace` (`src/repair/file/mode.rs:28-87`: clears read-only
  attribute, regular-file checks), size+MD5 through that handle, keep
  for apply — also closes most verify→apply TOCTOU. Symlink/dir
  targets must route to temp (mirror `resolve_mode`,
  `app/repair-policy/src/lib.rs:110-120`) *before* `open_inplace`
  (which follows symlinks).
- **Verify:** re-read whole-file MD5 after `set_len` (parity with
  `promote_tmp` and chunk in-place `verify_and_retry`), vs
  hash-on-write in `CeilingWriter` (cheaper, weaker). See D4.
- **Ceilings:** reserve-live/settle-at-verify as today (`patch.rs:685`);
  trip mid-in-place = `CeilingStop` with hybrid target (§1 correction).
  `machine-contracts.md` ceiling wording must be rewritten per path.
- **Tests:** planner property tests in `app/hdiffpatch/tests/` reusing
  `vectors.rs` reference encoder (`CoverSpec`, `vectors.rs:32-48`):
  random scripts × chunk sizes {1, 7, 64 KiB}, safe ⇒ same-file
  simulation ≡ disjoint `apply()`. Edge pins: `old_i == Q_i` safe,
  `Q_i−1` unsafe, zero-cover cursor advancement (`apply.rs:600-602`),
  zero-cover at old end, backward-delta both ways, cover-at-end with
  `len>0` ⇒ pre-write `CoverOutOfBounds`, hostile `coverCount`
  truncations refused without proportional allocation. Executor pins:
  `patch.rs` harness (`patch_ctx`, canned origin `:1427-1454`) +
  `tests/repair_offline.rs` mock e2e per mode (existing
  auto/inplace-never-patch test ~`:2215` inverts).

## 4. Paths

### A. Planner-gated same-file chunked apply

Pre-scan (full validation §2.1). Safe ⇒ stepper-driven seek-read/
RLE-add/seek-write at output cursor through `CeilingWriter`,
`set_len` last, re-read MD5 verify, `Mode::Inplace`. Unsafe policy:
**A1** temp-sibling patch (today's code; retains saving, temp disk,
`PLAN` extra-bytes understatement — `DiskPlan` mode comes from
requested+target fact, `src/repair/scope/report.rs:167-180`) vs
**A2** chunk fallback (just another fallback reason; `PLAN` honest
with zero `DiskPlan` changes; loses patch saving for unsafe slices —
bounded waste, slice was < chunk estimate and bundles fetch
per-object). Mode matrix option: explicit `temp` keeps today's temp
patch always.

Failure: structural defects pre-refused; mid-write = I/O or ceiling
(hybrid target, `Stopped`, next run repairs — overwritten reuse
slices lost, downloads rise, correctness never). Kill/power-loss:
hybrid at old length (pre-`set_len`); chunk repair next run;
`config.ini` not bumped on stop. `--update`: no interaction.

Disk: peak extra `max(0, new−old)` vs temp `new_size` (×`jobs`).
IO equal to temp path in volume; seek pattern worse on HDD.

Effort ~4–5 commits. Viability gated on unknown safe fraction (§1).

### B. Bounded overlap cache / read-ahead window

As tasked ("read ahead of write frontier") a pure sliding window does
**not** work: bytes `[W, W+C)` ahead of frontier `W` are still intact
on disk. Sound B = retention cache: threatened bytes buffered before
the frontier passes them and retained until last read (upstream
`_cache_old` shape). Requires planner liveness analysis — hardest
proof of the four ("no eviction before last read"), mid-chunk
cache/live split reads, new RAM budget charge (cf. `--max-ram-bytes`
machinery), overflow policy. Failure/disk/Windows as A; IO +cache
reads. Effort ~6–8 commits, highest risk. **B's benefit is C with a
RAM tier and a harder invariant — do not build B as an online
window.** (Included for completeness per tasking.)

### C. Hybrid journal

Planner also computes threatened set: per cover
`[old_i, min(old_i+cover_i, Q_i))` when `old_i < Q_i`, union-merged.
Before any target mutation, copy threatened ranges (old-offset order)
to RAM (small tier) or a sibling journal file with a **distinct
suffix** — never `{path}.tmp` (chunk temp resume collision, §1).
Apply as A with cover reads consulting journal ∪ live (disjoint by
planner guarantee). Success: `set_len`, verify, delete journal.
Cap (bytes and/or fraction): above cap ⇒ A1/A2 fallback. Journaling
copies charge the write ceiling like temp writes today.

Journal gives correct *reads during apply*, **not** rollback (only
threatened bytes saved, not all overwritten bytes — full rollback ≈
temp size, defeating purpose). Failure: ceiling during journaling ⇒
target pristine (strictly better phasing); during apply ⇒ hybrid +
journal (deleted best-effort on stop; kill orphan never trusted
across runs, overwritten wholesale next attempt; purge sweeps it as
extra file). Disk peak `max(growth, journal)`; IO ≤ `2×journal`
extra. Effort ~5–6 commits. Depends on spike journal-size data.

### D. Planner-free in-place, post-hoc MD5 only

Two RW handles + today's `apply()` unchanged, `set_len`, re-read MD5,
fallback on failure. **Zero library change; smallest effort (~2–3
commits).** Honest costs: destroys verified source before
verification; every unsafe slice is a *guaranteed* wasted full write
+ verify (+ chunk downloads in fallback — bounded by estimate gate +
per-object bundle fetch, but two full files of IO on HDD). Recovery:
MD5 failure ⇒ chunk fallback same run; ceiling ⇒ stop + hybrid,
next-run repair; kill ⇒ hybrid, next-run repair, no config bump.
Exactly the chunk in-place writer's documented model
(`mod.rs:37-41`) — consistent with `auto`/`inplace`, **breaks
`temp`'s promise outright** (never serve explicit temp). Detection of
all §2 edge cases relies solely on final MD5 (sound for final bytes;
coincidental correctness is honest correctness). Expected value
entirely dependent on unsafe fraction (§1).

## 5. Comparison, recommendation, runner-up

| | A | B | C | D |
|---|---|---|---|---|
| Temp disk saved | Full (safe); A1 none/A2 n/a unsafe | Full if cache fits | Full − capped journal | Full |
| Extra IO vs temp | ≈equal | +cache reads | +≤2×journal | +full rewrite per unsafe slice |
| Ceiling mid-write | Hybrid+stop | Same | Pristine if in journal phase, else hybrid | Hybrid+stop |
| Proof | 1-line per-cover invariant | Interval liveness (hardest) | Static completeness (checkable) | MD5 gate only |
| Coverage in inplace modes | Safe fraction (A2) / all (A1) | Cache-fitting | Cap-fitting | All attempted, unsafe wasted |
| Library change | Planner+stepper | +cache engine | +intervals, stepper | None |
| Commits (est.) | 4–5 | 6–8 | 5–6 | 2–3 |

**Recommendation: Path A, full-validation planner, A2 (chunk
fallback) for unsafe in `auto`/`inplace`, explicit `temp` keeps
today's atomic temp patch — preceded by the measurement spike (D5).**
Only A2 keeps `PLAN` accounting honest with no `DiskPlan` surgery;
structural defects are pre-refused so the mutated window contains no
surprises; risk is confined to modes that already mutate-then-verify.
If the spike shows low safe fraction, pivot to C reusing the same
planner/stepper substrate (work not wasted).

**Runner-up: Path C** (journal with cap; RAM tier only if spike shows
small journals). Dominates A2 if unsafe slices are common but
threatened sets small; loses on complexity and journal-space `PLAN`
honesty. D only if spike shows unsafe rare *and* zero-library-change
is preferred over occasional doubled IO. B-as-window: do not build.

## 6. Decisions table (user to answer; options/defaults current)

Status key: `OPEN` = needs choice · `RECOMMENDED` = evaluation's
recommendation awaiting confirmation · `SETTLED-IN-SUBSTRATE` =
technical consequence of any path, listed for planning awareness.

| # | Decision | Options | Current / recommended | Status |
|---|---|---|---|---|
| D1 | Unsafe-slice policy in `auto`/`inplace` | A1 temp sibling · A2 chunk fallback · C journal (cap) | A2 | OPEN |
| D2 | Explicit `--repair-mode temp` + planner-safe slice | Keep temp patch always (atomicity absolute) · In-place when planner-safe | Keep temp always | OPEN |
| D3 | Atomicity tolerance in `auto`/`inplace` | Accept hybrid-on-failure + chunk/next-run repair (chunk-writer precedent) · Require untouched-on-failure (forces A1-for-unsafe everywhere, temp in temp mode) | Accept hybrid | OPEN |
| D4 | Final verification | Re-read MD5 from disk (parity with `promote_tmp`) · Hash-on-write in `CeilingWriter` | Re-read | OPEN |
| D5 | Measurement spike before path commitment | Approve spike (prototype planner over real bundles; safe %, deficit & journal-size distributions; pivot thresholds pre-agreed) · Proceed on priors | Approve spike | OPEN — **experiment built at `docs/archive/hdiffpatch-live/` (shared with bundle-streaming); smoke run 2026-12-15: first 40 cases 16 safe / 16 unsafe HDIFF13, planner verdicts confirmed by disjoint-vs-same-file MD5 on real slices — biased sample, full run pending** |
| D6 | Planner validation depth | Safety+bounds only (sketch) · Full structural pre-validation §2.1 (RLE/literals/exactness pre-refused) | Full | OPEN — **added in this revision** |
| D7 | Disk gate for in-place patch | Existence-only figure check as today · Per-path space accounting (journal/temp size vs `DiskPlan` extra) | Existence-only under A2/D; per-path under A1/C | OPEN — **added in this revision** |
| D8 | `PLAN`/`--plan-out` honesty | Publish mode-based figures unchanged (document patch peak not modelled) · Charge candidate files temp/journal in `DiskPlan` | Unchanged under A2/D; charge under A1/C | OPEN — **added in this revision** |
| D9 | Journal/cache caps (if C/B) | Absolute bytes × `jobs` peak? Fraction of file size? Charge `--max-write-bytes`/`--max-ram-bytes`? | TBD from spike (D5) | OPEN — **added in this revision** |
| D10 | Staging requirement | Keep `--staging-dir` conjunct for all modes · Relax for in-place (needs bundle streaming redesign — separate task) | Keep | OPEN — **added in this revision** |
| D11 | Mode 0 (literal) + rename-source in `auto`/`inplace` | Write target directly (no planner) · Keep on temp/chunk paths v1 | Direct (mode 0); rename-source direct with identity check | OPEN |
| D12 | `discard` mode | Never patch (v1 exclusion) · Allow rename-source/mode-0 only | Never patch | OPEN |
| D13 | Read-only attribute / symlink targets | Reuse `open_inplace` (clears RO attr; symlink/dir ⇒ temp route pre-check) · Patch-specific open policy | Reuse `open_inplace` + symlink pre-check | OPEN — **added in this revision** |
| D14 | Hardlink/identity uncertainty | Unknown identity ⇒ treat as same-file (planner) · ⇒ temp fallback | Same-file (conservative) | OPEN — **added in this revision** |
| D15 | SUMMARY accounting | In-place-patched counts `Mode::Inplace`; temp-branch `Mode::Temp`; no new keys (internal diagnostics only) · New keys | No new keys | OPEN — **added in this revision** |
| D16 | Fast-resume fingerprint | No `CONFIG_REVISION` bump (patch flag already unfingerprinted; mode already fingerprinted) · Bump + migration | No bump | OPEN — **added in this revision** |
| D17 | Orphan artefacts (C journals, hybrid files) | Overwrite-next-attempt, never trusted; no new sweep · Startup sweep of patch artefacts | Overwrite-next-attempt (matches `.tmp` philosophy) | OPEN — **added in this revision** |
| D18 | Concurrency cost | Accept planner pre-scan + source MD5 reads per candidate under `jobs` (existing pre-filter already verifies sources pre-download) · Gate by cost | Accept | OPEN — **added in this revision** |
| D19 | Operator-visible wording | `--help`/README/contracts updated: temp conjunct removed, mode matrix + hybrid-failure semantics stated · Silent behaviour change | Update all three | SETTLED-IN-SUBSTRATE |
| D20 | Ceiling-trip contract wording | `machine-contracts.md` restated per chosen path (hybrid target on patch ceiling stop in inplace branches) | Restate | SETTLED-IN-SUBSTRATE |
