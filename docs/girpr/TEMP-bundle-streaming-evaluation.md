# TEMP — Bundle streaming / in-memory bundles: evaluation and decision log

Status: **evaluation only, no implementation designed yet.** Base:
`07ac3e35` on `update-mode`. This file is the input to a subsequent
planning session. Section 6 (§6) is the live decision table: the user
fills in the **Choice** column (by reply), rejected defaults are
recorded, and the planning session designs to the recorded choices.

Goal under evaluation: patch bundles can be consumed **without
`--staging-dir`**, trading RSS for the removal of that requirement,
with lazy / fetch-on-demand / drop-early at section granularity
evaluated as one coupled design (streaming needs section-level
fetching and vice versa).

Out of scope unless a decision below says otherwise: in-place
patching, stepper/planner library APIs, compressed sections,
`--stage-only` bundle staging, any `SUMMARY`/`PLAN` key changes.

## 1. Verified premises (HEAD)

- **Today's bundle fetch** — `fetch_patch_bundles`
  (`src/repair/execute.rs:454`), pre-window (`execute.rs:280`),
  sequential per bundle. Pre-filter: (a) slice beats unstaged chunk
  estimate, (b) disk figure exists, (c) mode-2 source intact
  (`execute.rs:496-569`); first passing rel makes a bundle worthy.
  Miss: reserve `nonneg(declared_size)` on the live download meter —
  refusal **stops the run** (`StoppedBy::Download`), never falls back
  (`execute.rs:675-684`); `stream_raw_file` capped at the reservation
  (`execute.rs:693-702`); settle by consumed on every outcome
  (`execute.rs:736`); gates written==declared, flush+sync, whole-bundle
  MD5, then `store.publish` (`execute.rs:708-728`).
- **Store hit:** `present()` authoritative under the lock; exact
  metadata length + one streamed MD5 at fetch (`execute.rs:602-671`);
  mismatch unlinks corrupt and re-downloads in the same pass.
  **Correction:** `attempt_patch` *also* digests the whole bundle file
  per file when `diff_file_md5` is declared (`src/repair/file/patch.rs:376-402`).
- **Slice shape:** `PatchSliceSource { file, offset, length }`
  (`src/repair/file/mod.rs:742-746`), `Arc<HashMap<…>>` in `FileCtx`
  (`mod.rs:784`, `src/repair/jobs.rs:142`); checked cuts in
  `cut_patch_slices` (`execute.rs:368-406`).
- **Executor:** `SliceClip` (`patch.rs:161-215`); mode 0 = bounded
  literal copy (`patch.rs:638-639`); mode 2 = magic prefix check then
  `girpr_hdiffpatch::apply(old, clip, writer)` (`patch.rs:571-601,749-762`).
  `attempt_patch` is **synchronous**, called from async
  `repair_one_file` (`mod.rs:895`) inside `handle.block_on` on a
  blocking-pool thread at `--jobs` concurrency (default 4,
  `jobs.rs:279-298`). No `.await` exists at apply time; nested
  `block_on` is unavailable. This constrains every lazy-fetch design.
- **Library:** `apply<R: Read+Seek, D: Read+Seek, W: Write>`
  (`app/hdiffpatch/src/apply.rs:513`); four sections share one stream
  via `RefCell` (`apply.rs:537`), all opened upfront (`apply.rs:538-569`)
  but the factory does no I/O; reads seek per pull (`apply.rs:74-92`).
  Internals are `pub` (`app/hdiffpatch/src/lib.rs:68-74`); **no
  `SectionSource` exists in HEAD**.
- **Eligibility:** `derive_patch_candidates` requires `--patch` ∧
  explicit `Temp` ∧ staging available (`src/repair/plan.rs:1038,1448,1081-1084`).
  Bundle identity agreement on `(diff_file_size, diff_file_md5)` is
  decided at grouping; disagreement/unparseable/negative poisons the
  bundle (`plan.rs:1030-1036,1159-1207`).
- **Fetch precedent:** `stream_raw_file` (`app/fetch/src/sophon/stream.rs:1092`)
  — `BodyDeadlines::production` (idle 30 s; total 30 s + 1 s/16 KiB,
  cap 24 h; `app/fetch/src/bounded.rs:145-154`), 5 attempts, consumed
  accumulates every attempt, cap refuses at the crossing piece.
  `BodyDeadlines` is `pub(crate)` in `app/fetch`: any Range fetch must
  live there. **No Range handling exists in girpr today.**
- **Ceiling accounting today:** patch wire is charged to the **live**
  meter only (reserve/settle in the fetch half); patch-applied files
  settle 0 download bytes (`patch.rs:666-669` stats; fold at
  `jobs.rs:859`). Preserve unless DEC-10 decides otherwise.
- **Live shape (recorded):** slices tile each bundle exactly;
  145/150 sampled entries have `diff_file_size > diff_length`
  (`machine-contracts.md:654-656`); bundles observed 44–71 MB,
  unbounded in principle (`machine-contracts.md:833-837`).
- **Reference launchers:** Starward checks the whole-bundle file MD5
  first, else downloads **only the slice via HTTP Range**
  (`ChunkUpdateStep.cs:171-176`; `DownloadService.cs:101-157` sends
  `RangeHeaderValue(offset, offset+size-1)`, resume-append; a 200 body
  would be written at the wrong offset and caught only by target MD5)
  — production evidence the service honors Range for slice windows.
  Collapse downloads the **whole object** (`SophonPatchAsset.Download.cs:76-85,244-248`)
  and slices locally (`SophonPatchAsset.Update.cs:549-551`); no Range
  evidence either way.
- **Mock:** `MockServer::serve_one` (`app/test-fixtures/src/lib.rs:1799`)
  ignores headers, serves `200` + whole body for `/diffs/`
  (`lib.rs:1956-1975`), logs bundle ids only. Range support is new
  work in any Range option.

## 2. Descoped sketch (§3.3 of `e0719831`) — critical notes

Right shape for section-lazy fetching (reopenable `SectionSource`,
lazy-open contract, `apply_sections` core + `apply()` adapter). Gaps:

1. **No async story.** A sync `Read` return forces whole-section-fetch-
   at-open or a channel bridge to an async fetcher. Dominant hidden
   cost of B2/C; unaddressed in the sketch.
2. **Header probe unstated.** A range source must fetch a bounded
   probe before `header_len` is known. Max header = 8 (magic) + ≤65
   (compress type) + 11 varints × ≤10 B = **183 B** ⇒ 256 B probe
   (clamped to slice length) suffices.
3. **`check_trailing` default no-op relaxes exactness.** Replacement:
   library-side arithmetic `header_len + Σ sections == slice_len`,
   checked before any section fetch. Make it a parameter, not a
   per-source callback.
4. **Ceiling-stop vs fallback has no channel.** Factory `Error::Io`
   → executor fallback would spend chunk wire against a tripped
   meter. Needs the `CeilingWriter::tripped` pattern (`patch.rs:119-151`):
   source records the trip in executor-owned state, checked after apply.
5. **Reopen = refetch** for range sources (wire duplication on
   pre-scan+apply). Moot if temp-only `apply_sections` (no stepper).
6. **Mode 0 bypasses sections.** Only whole-slice buffering unifies it.

## 3. Options

Notation: bundle size `S`, slice lengths `L_i` (″slices tile″ ⇒
disjoint `L_i` sum to `S`), jobs `J` (default 4).

### A. Whole-bundle in-memory

Pre-window fetch loop as today, sink = grow-by-streaming `Vec` under
a hard cap (new `app/fetch` sink on the `stream_raw_file` discipline;
piece refused before append past cap; incremental MD5). Slices =
cursors over `Arc<[u8]>` windows.

- **RSS:** retention is the trap — prefetch-all holds Σ over worthy
  bundles. Needs per-bundle cap **and** a global budget (reserve as
  bytes arrive; exhausted ⇒ remaining bundles chunk-fallback). Worst
  case = budget, hard. Never allocate from declared size.
- **Network:** 1 request/bundle, no cross-file duplication. Dies on
  partly-worthy bundles: wire = `S` even if one file patches.
- **Ceiling:** reserve-declared-once/settle-consumed **unchanged**;
  cap/budget refusal is a new *fallback* class, distinct from the
  ceiling *stop*.
- **Integrity:** strongest — size+MD5 once during download; immutable
  `Arc<[u8]>` after; per-file whole-bundle re-digest eliminated.
- **Library:** none (`Cursor` satisfies `apply`; mode 0 copies from it).
- **Executor:** `PatchSliceSource` gains a memory variant; gates
  branch only at open/digest time.
- **Effort:** ~3–5 days incl. tests/docs. Drawbacks: budget policy
  forced; over-cap bundles lose patching entirely.

### B1. Slice-level Range (Starward pattern)

One `Range` GET per slice, fetched **async pre-window** for worthy
slices into capped `Vec`s; applied via `Cursor`.

- **Wire:** Σ `L_i` attempted (≤ `S`); single-worthy-slice bundle
  saves `S − L_i`. Disjoint tiling ⇒ no duplication.
- **RSS:** Σ retained worthy slices pre-window (finer pre-filter than
  A — per-rel gates), same budget machinery as A. Over-cap bundles
  still patch when the slice fits.
- **Integrity:** no whole-bundle MD5; backstop = source MD5 +
  promote target-MD5. `200` detection required (206 +
  `Content-Range` exact match; drop body unread; latch — DEC-08/09).
- **Library:** none. **Effort:** ~5–8 days incl. mock Range support.

### B2. Section-level Range (sketch §3.3)

Header probe (≤256 B) → covers on first pull → RLE-ctrl/code +
literals on first delta/literal demand. ≤5 requests/file (zero-length
sections skipped).

- **Drop-early (only in failure cases):** bad magic/compression
  saves `L_i − probe`; first-cover OOB saves RLE+literals; late
  errors save ~0; whole-section-at-open saves nothing within a
  section. Healthy GI traffic ⇒ expected saving ≈ 0.
- **RSS:** per attempt ≤ `L_i`, × `J` concurrent — bound via RAM
  reservation at attempt start. Hostile section sizes clamped to the
  slice window pre-fetch.
- **Sync bridge:** the apply-time fetch problem (§1, §2.1) — blocking
  HTTP duplicates deadline discipline; channel-to-async adds task
  lifecycle. Hardest part of B2.
- **Ceiling:** per-range reserve/settle; mid-apply trip ⇒ run stop
  via the tripped-flag channel. Retry multiplication (5 ranges ×
  5 attempts) needs a per-file patch-fetch budget decision.
- **Library:** full §3.3 redesign (counting header, `apply_sections`,
  adapter fidelity pinned by unchanged `vectors.rs`).
- **Effort:** ~2–3 weeks incl. mock + pin matrix.

### C. Sequential single-download demux spool

Producer streams one slice download, demuxes into per-section
buffers; consumer `Read`s block on channels.

- **Buffering is forced:** wire order covers→RLE→literals vs
  consumption covers-record→literals→RLE (`apply.rs:578-603`).
  Consumer needs literals (last on wire) after the first cover
  record; producer must spool covers+RLE unconsumed to reach them.
  Bounded queues deadlock; spool must grow to slice cap.
  **Worst-case RSS = slice cap** — no better than B1's buffer.
- **Gain:** time-to-first-byte only; throughput identical to B1.
- **Cost:** §3.3 readers + producer/backpressure/cancellation inside
  blocking-pool units. Highest risk. **Reject** absent measured need.

### D. Hybrid by staging presence

Store configured ⇒ today's path unchanged (hit verify, publish,
per-file digest, `SliceClip`). Absent ⇒ A (recommended pairing) or
B1. Run-level selection, not per-bundle mixing.

- **Prefer store when present: yes** — only path with cross-run wire
  reuse and O(1) RSS; disk retention is the explicit `--staging-dir`
  opt-in already shipped. Cost: two paths to test (unavoidable once
  any no-store path exists); eligibility/help/docs updates.

## 4. Comparison

| | A whole-bundle mem | B1 slice Range | B2 section Range | C demux spool | D hybrid (store+A) |
|---|---|---|---|---|---|
| RSS worst | global budget (hard) | Σ retained slices / budget | `J` × slice cap (RAM-metered) | slice cap (forced) | 0 w/ store; A bound w/o |
| Requests/bundle | 1 | files attempted | ≤5 × files attempted | files attempted | 1 |
| Wire (happy) | `S` / worthy bundle | Σ `L_i` ≤ `S` | Σ fetched ≈ Σ `L_i` | Σ `L_i` | 0 hit / `S` miss+publish |
| Integrity | MD5 once, upfront | promote backstop | promote backstop | promote backstop | today's gates w/ store |
| Ceiling fit | reserve-once (unchanged) | reserve `L_i` | per-range resolve/settle | reserve `L_i` | unchanged |
| Server Range dep | none | yes, detected+fallback | yes, detected+fallback | yes | none (A pairing) |
| Library change | none | none | §3.3 redesign | §3.3 + channels | none |
| Drop-early | none | per-slice | per-section (failure cases) | tail-cancel | A's |
| Effort | 3–5 d | 5–8 d | 2–3 wks | 3–4 wks, high risk | A + 1–2 d |

## 5. Recommendation (current default, DEC-01 pending)

**D + A** — store-preferred, whole-bundle in-memory when absent,
budget-bounded, no library change, ceiling/integrity parity.
Runner-up: **D + B1** if wire savings on partly-worthy bundles or
over-cap salvage outweigh gate parity. B2/C not recommended now.

## 6. Decision table — CURRENT options/decisions

The user replies with choices per DEC id; the planner designs to the
recorded Choice. *Recommendation* = current default assumption if
unanswered. Conditional = only binds under the stated architecture.

| ID | Decision | Options | Recommendation / default | Choice |
|---|---|---|---|---|
| DEC-01 | Architecture | **D+A** store-pref + whole-bundle memory · **D+B1** store-pref + slice Range · **A/B1/B2/C** store-less only · B2 section Range · C spool | D+A (runner-up D+B1) | _pending_ |
| DEC-02 | Store preference when `--staging-dir` present | run-level store path for all bundles (today) · per-bundle hit-only (miss ⇒ memory, never publish) · memory always, store = chunks only | run-level store path | _pending_ |
| DEC-03 | RSS caps: per-bundle cap value | number (MiB) — observed bundles 44–71 MB; or "none, budget only" | 256 MiB/bundle | _pending_ |
| DEC-04 | RSS caps: global in-memory budget value | number (MiB) retained across the run; or "none, per-bundle only" | 512 MiB global | _pending_ |
| DEC-05 | Tie global budget to `--max-ram-bytes`? | (a) explicit `--max-ram-bytes` overrides global budget (extends flag meaning; `0` ⇒ no memory bundles) · (b) budget independent, flag stays in-place-only | (a) | _pending_ |
| DEC-06 | Retention/eviction during run | (a) prefetch-all within budget, excess chunk-fallback · (b) lazy fetch on first attempt/bundle + evict after last rel · (c) per-slice fetch-drop (B1 only) | (a) | _pending_ |
| DEC-07 | Budget exhaustion ordering | plan-order greedy: first bundles win · skip-oversize-and-continue (later smaller bundles still fit) · stop fetching at first exhaustion | skip-oversize, continue | _pending_ |
| DEC-08 | Over-cap bundle (declared > DEC-03) | chunk-fallback + warn · slice-Range salvage if slice fits · ephemeral disk spool (DEC-09) | chunk-fallback + warn | _pending_ |
| DEC-09 | Scope: strictly in-memory? | in-memory only (RSS traded, over-cap ⇒ chunks) · allow run-scoped temp-file spool (deleted at run end, outside staging semantics) for over-cap bundles | strictly in-memory | _pending_ |
| DEC-10 | Accounting/reporting parity | keep: patch wire live-only, no new `SUMMARY`/`PLAN` keys, cap-refusal = fallback vs ceiling-refusal = stop exit 5 · change: settle patch wire / add keys (contract-visible) | keep parity | _pending_ |
| DEC-11 | Bundle-identity poison parity | keep: disagreeing/unparseable `(diff_file_size, diff_file_md5)` ⇒ never patch · relax: MD5-less memory/Range path on promote-gate only | keep | _pending_ |
| DEC-12 | Pre-window fetch parallelism | sequential per bundle (today) · parallel bounded by budget/`--jobs` (latency win, fetch code restructured) | sequential v1 | _pending_ |
| DEC-13 | Validate-before-download pre-filter on memory path | keep (source check gates wire+RSS) · drop (attempt gates revalidate; wasted fetch on bad sources) | keep | _pending_ |
| DEC-14 | Explicit-`temp` requirement | keep temp-only conjunct (patch needs temp sibling) · revisit (separate design; not this task) | keep | _pending_ |
| DEC-15 | Evidence for cap values | proceed on recorded 44–71 MB observations · fresh live probe first (bundle count, files/bundle, size distribution) to size DEC-03/04 | proceed; probe optional | _pending_ |
| DEC-16 | Range-ignored (200) policy — _conditional on B1/B2/C_ | (a) files chunk-fallback + latch per `url_prefix` · (b) whole-bundle GET fallback for that bundle · (c) abort patching run-wide | (a) | _pending_ |
| DEC-17 | Range-failure latch scope — _conditional on B_ | per `url_prefix` · per bundle · per file (re-probe every file) | per `url_prefix` | _pending_ |
| DEC-18 | Per-fetch retry budget — _conditional on B_ | reuse `ATTEMPTS=5` per range/slice · per-file patch-fetch attempt budget across ranges | per-file budget (planner sizes it) | _pending_ |
| DEC-19 | Library redesign scope — _determined by DEC-01_ | none (A/B1) · §3.3 only (B2) · §3.3+stepper (in-place unlock) | none under D+A/D+B1 | _pending_ |

### Notes on the decision set

- DEC-03/04/05 are one coupled choice: whatever numbers are picked,
  the planner must state the worst case as
  `min(budget, Σ caps)` retained bytes and how `--jobs` interacts
  under DEC-06(b).
- DEC-09 is the one option not in the original A–D set: a run-scoped
  temp spool would remove the staging requirement *without* RSS,
  at the cost of ephemeral disk and cleanup semantics. Recorded
  here so the planning session does not silently assume either way.
- DEC-15: bundle *count* per run is currently unrecorded in the
  evaluation evidence; the global budget's usefulness (how many
  bundles fit) depends on it.
- DEC-07 only binds when the budget can actually exhaust
  (DEC-04 finite + DEC-06(a)).
