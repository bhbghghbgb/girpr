# TEMP: bundle streaming (store-free slice fetch) — implementation plan

> **TEMP document.** Planning only (no feature code in this commit):
> the task/commit breakdown, review checkpoints and rollback notes
> for implementing bundle streaming feature 1 below. Deleted or
> folded into the living contracts when the work ships (task S8).
> **Status: all decisions settled** — §2 is the record; nothing in
> §2 is reopened by this plan (§7 lists the implementation-time
> questions that remain genuinely open, marked `OPEN-IN-PLAN`).
>
> Verified against branch `update-mode` at `82049f21` on 2026-12-20
> by direct file reads and grep. Line numbers are at that commit
> and will drift — each task re-greps its named symbols before
> editing. Test runner throughout is `cargo nextest` (per
> `AGENTS.md`). "Full gate" means the four commands in §6.
>
> **Why two plan docs (streaming + in-place):** the two features
> land in settled sequence (streaming first, in-place on top of its
> memory slices) but are separate subsystems with separate
> close-outs. Two linked TEMP plans let the streaming plan be
> deleted at its own close-out (S8) while the in-place plan —
> `TEMP-hdiffpatch-inplace-implementation-plan.md` — carries the
> joint final checkpoint. A single combined plan would blur the
> per-feature revert points (§8). Cross-feature dependencies are
> stated at the task that consumes them; the in-place plan restates
> the joint checkpoint after its own landing.

Inputs (read first; decisions there are settled, not re-litigated):

| Input | Ref | What this plan takes from it |
|---|---|---|
| `docs/girpr/TEMP-bundle-streaming-evaluation.md` | `82049f21` (decisions `997623f0`) | §6 DEC-01…19 choices (restated in §2), §3 B1 shape, §4a live evidence, §7 P9/P10 notes |
| `docs/girpr/TEMP-hdiffpatch-inplace-evaluation.md` | `82049f21` (decisions `997623f0`, ladder revisit `82049f21`) | Nothing directly — it is feature 2's input. Cited only where streaming leaves a seam it consumes (memory slice source, §7 R-S6) |
| Living contracts | at `82049f21` | `machine-contracts.md` *Patch executor* `:565-775` + simplifications `:791-860`; `scope-limitations.md` RAM paragraph `:458-478`; `repair-chunk-spec.md` tier table `:226-232`; `fast-resume.md` environmental list `:105-124`. Updated per-commit in S5/S6 (§5) |
| House style | `ba695b7e` (banded plan), `b26b3077` (early-release plan) | Ordered commits, per-commit files/tests, review checkpoints with go/no-go and rollback, OPEN sub-decisions with recommendations |

## 1. Sequencing and the shape of the feature

**Store configured ⇒ today’s path unchanged** (DEC-01 D, DEC-02
run-level). **No `--staging-dir` ⇒ B1:** per-slice HTTP Range
fetch-drop — one `Range` GET per candidate slice, fetched in the
async job prologue (DEC-06(c)), held transiently under one RAM
permit (DEC-05(a)), applied through a `Cursor`-equivalent memory
slice, dropped at attempt end. No retained budget (DEC-04 moot),
no per-slice cap (DEC-03), no spool file (DEC-09). Store-present
runs never issue a Range request; store-absent runs never touch
the store.

Commit order (each commit green on its own; §5 has files/tests):

```
S1 mock Range ──► S2 fetch Range ──► S3 executor memory slice ──► S4 prologue wiring
                                                                      │
                                  S5 cli/README ◄─────────────────────┘
                                  S6 living contracts
                                  S7 prove-it pins
                                  S8 close-out (this doc deleted)
```

Dependencies that force this order: mock Range (S1) before any
fetch test can script a 206 through `MockServer`; fetch API (S2)
before the prologue can call it; executor memory source (S3)
before wiring has anything to hand the applier; wiring (S4)
before help/docs can describe shipped behaviour (S5/S6).
The in-place feature’s first consuming commit is its I6 (dispatch
relax); until then this feature’s commits revert as one range (§8).

## 2. Settled decisions — do not reopen

From `TEMP-bundle-streaming-evaluation.md` §6 (all decided
2026-12-19/20). Wording condensed; the evaluation is the record.

| ID | Choice (settled) |
|---|---|
| DEC-01 | **D+B1**: store-preferred (today unchanged) when `--staging-dir` configured; per-slice HTTP Range fetch-drop when absent |
| DEC-02 | Store preference is **run-level** (no per-bundle mixing) |
| DEC-03 | **No per-slice cap.** `J_eff` alone gates the memory rung; uncapped = chunk-Staged semantics. Hostile bound = checked declared slice length + actual response bytes + fallible growth (chunk `read_range` precedent, `app/util-hash/src/md5.rs:365-382`) |
| DEC-04 | **Closed moot**: no retained budget exists under DEC-06(c); transient peak ≤ `J_eff` × admitted concurrent attempts (uncapped peak = Σ actual admitted slice sizes, chunk-unlimited precedent) |
| DEC-05(a) | **Restated**: slice joins shipped J/G — one permit/attempt, rung vs `J_eff` (+DEC-03), waits on `G`; `J=0`/`G=0` ⇒ no memory slice, Banded@0 repairs. No separate slice budget |
| DEC-06(c) | **Per-slice fetch-drop**: fetch in async job prologue before the sync apply; single-consumer slice, nothing retained |
| DEC-07 | **Closed moot-under-FIFO**: no budget to exhaust; shipped pool FIFO governs |
| DEC-08 | **Superseded**: slice > `J_eff` = ordinary demotion to chunk (diagnostic, not a warn-class); response exceeding declared slice length = fetch-integrity failure → fallback + DEC-16 latch |
| DEC-09 | **Strictly in-memory** (no spool; spool ≠ in-place disk journal) |
| DEC-10 | **Accounting parity**: live-only download charging, no new `SUMMARY`/`PLAN` keys; cap-refusal = fallback vs ceiling-refusal = stop (exit 5) |
| DEC-11 | **Poison parity keep**: disagreeing/unparseable `(diff_file_size, diff_file_md5)` ⇒ bundle never patches, memory path included |
| DEC-12 | **Prologue fetch, jobs-bounded**: concurrency = `--jobs` file tasks + pool admission; no pre-window retention |
| DEC-13 | **Pre-filter keep**: gates (a) estimate, (b) disk figure, (c) source intact run before any fetch (per-rel on this path, §5 S4) |
| DEC-14 | **Temp-only v1**: streaming removes only the `--staging-dir` conjunct; the explicit-`temp` conjunct relaxes only in the in-place feature (INP D10) |
| DEC-16(a)+17 | Range-ignored (HTTP 200) ⇒ files chunk-fallback + **latch per `url_prefix`** (no re-probe that run) |
| DEC-18 | **Reuse `ATTEMPTS=5` per slice** (one range per file; B2’s multiplication problem does not arise) |
| DEC-19 | **No hdiffpatch library change** for streaming v1 (`Cursor` apply + mode-0 from cursor; stepper/planner is in-place work) |

Also settled outside the DEC table and binding here: permit
discipline ER-1…ER-7 from the shipped early-release work
(`app/report/src/ledger.rs:371-422` permit docs; chunk consumers
`src/repair/file/inplace.rs:214-253,886,1025`) — one aggregate
permit charged before the allocation it covers, monotonic
`release_to`, drop-before-verify analogue, peak unchanged by
release. And: patch wire stays charged to the **live** download
meter only; patch-applied files settle 0 download bytes in stats
(today `src/repair/file/patch.rs:666-669`, fold in
`src/repair/jobs.rs`) — DEC-10 parity means the slice fetch
reserves/settles the live meter exactly as the bundle miss does
today (`src/repair/execute.rs:675-684,736`).

## 3. Premise verification (against HEAD `82049f21`)

| Premise | Verdict | Evidence |
|---|---|---|
| Derivation requires `--patch` ∧ explicit `Temp` ∧ staging available; bundle identity (poison) decided at grouping | **PASS** | `src/repair/plan.rs:1038` `derive_patch_candidates`; temp conjunct `:1075-1080`, staging conjunct `:1081-1084`; poison grouping `:1159-1207` (`bundle_identity` `:1030-1036`) |
| `fetch_patch_bundles` re-guards Temp and store presence; pre-filter (a)/(b)/(c) sequential, first passing rel makes bundle worthy; store hit verifies then slices; miss reserves declared, streams, gates, publishes | **PASS** | `src/repair/execute.rs:454`; re-guard `:468-483`; gates `:496-569`; hit `:602-671`; miss `:675-750`; `cut_patch_slices` checked arithmetic `:368-406` |
| Executor opens slice as file window, whole-bundle MD5 per file, `SliceClip` concrete, mode-0 bounded copy, mode-2 `apply(old, clip, writer)` | **PASS** | `attempt_patch` `src/repair/file/patch.rs:237`; length gate `:281-290`; digest gate `:376-402`; `SliceClip` `:161-215`; magic `:571-601`; copy `:716-742`; apply `:749-762`; temp+`promote_tmp` `:603-699` |
| `PatchSliceSource` is `{file, offset, length}` in `Arc<HashMap>` on `FileCtx`; 17 test literals + 1 production construction | **PASS** | `src/repair/file/mod.rs:742-747`, field `:785`; `src/repair/execute.rs:385`; literals via grep `PatchSliceSource {` (§4) |
| Dispatch is Temp-only, sync `attempt_patch` from async `repair_one_file`, after `target_already_correct` | **PASS** | `src/repair/file/mod.rs:893-917` (gate `:893-896`); `repair_one_file` `:816`. File tasks run on the blocking pool under `handle.block_on` with a `--jobs` join limit (`mod.rs:643,688-698`) — a blocking permit acquire and an awaited fetch in the prologue both have a proven home thread (§5 S4) |
| `stream_raw_file` discipline: production `BodyDeadlines`, 5 attempts, consumed accumulates every attempt, cap refuses at crossing piece before sink write; `BodyDeadlines` is `pub(crate)` so a Range fetch must live in `app/fetch` | **PASS** | `app/fetch/src/sophon/stream.rs:1092` (`try_stream_raw_file` `:1146`, cap `:1215-1220`); `ATTEMPTS` `:1570`; `app/fetch/src/bounded.rs:115,145-154` |
| No Range handling exists in girpr today | **PASS** | grep `Content-Range` / `Range` header in `app/fetch`, `src/` — zero hits (only unrelated range words) |
| Mock ignores request headers, serves 200+whole body for `/diffs/`, logs bundle ids only; response tuple has no header slot | **PASS — load-bearing for S1** | `app/test-fixtures/src/lib.rs:1799` `serve_one`; head read keeps only request target `:1824-1830`; diffs arm `:1956-1975`; header write `:2097-2100` |
| Fetch-crate tests can script status+headers and inspect request headers | **PASS** | `crates/loopback-mock/src/lib.rs:36-52` `Reply{status,headers}`, recorded request headers `:80-106`; used from `app/fetch/src/sophon/stream.rs:1708` tests |
| `J_eff = min(J, G)`; pool FIFO; `acquire_ram` cancels on stop; peak key emitted when either RAM flag set | **PASS** | `src/repair/scope/limits.rs:117-123`; `app/report/src/ledger.rs:732-743`; emission `src/repair/execute.rs:1315` |
| `patch_disk` figures are built whenever candidates exist (no staging condition in the spawn guard) | **PASS** | `src/repair/plan.rs:1484-1503` spawn guard, `:1616-1641` assembly — so relaxing the staging conjunct in S4 needs no DiskPlan change for the (b) gate |
| **Blocker B-S1: `FileCtx` carries no per-rel bundle addressing.** `url_prefix` lives only in `PatchBundlePlan` (plan half → execute pre-window); candidates carry `diff_id/diff_file_size/diff_offset/diff_length` but no prefix and no agreed declared size | **CONFIRMED GAP** | `PatchCandidate` `app/repair-plan/src/patch_plan.rs:28-55`; `PatchBundlePlan` `src/repair/plan.rs:97-103`; `FileCtx` `src/repair/file/mod.rs:755-806`; `UnitInputs` `src/repair/jobs.rs:121-144` |
| **Blocker B-S2: per-file whole-bundle MD5 gate assumes a file** (metadata bound, digest whole file, reopen) | **CONFIRMED** | `src/repair/file/patch.rs:343-427`. Memory slices cannot take this gate (no whole object); skipped by source kind in S3, backstop = source MD5 + promote MD5 (eval §3 B1) |

**Corrections/refinements to the handed-in findings:**

1. The evaluation’s line refs have drifted where the banded and
   early-release work landed (e.g. executor slice code now at
   `patch.rs:343-427`). Every ref above was re-read at `82049f21`;
   tasks re-grep before editing (house rule).
2. `fetch_patch_bundles` is called only from `execute.rs:280`
   under `install_run_limits`, and `UnitInputs` is constructed at
   three sites (`execute.rs:195,310`, test helper
   `jobs.rs:985`) — S4 threads the new maps through all three;
   the compiler finds any missed literal.
3. `FileCtx` literal constructions are grep-bound (`FileCtx {`):
   ~9 sites (`jobs.rs:601,1011`, `file/mod.rs:838`, `file/mode.rs:112`,
   `file/patch.rs:863`, `file/temp.rs:575`, `file/inplace.rs:1962`
   test ctxs). S4 adds two fields; each site gets the empty/fresh
   defaults mechanically.

## 4. Current pins (disposition per task)

| Location | Pins today | Disposition |
|---|---|---|
| `tests/repair_offline.rs:2290` `patch_flag_on_temp_without_staging_dir_chunks_and_warns` | Temp+no-staging ⇒ staging warn once, no bundle fetch, chunk route | **S4 inverts**: Temp+no-staging patches via Range; no staging warn; Range hit recorded; chunk route untouched. Rename/recomment |
| `tests/repair_offline.rs:2236` `patch_flag_on_wrong_mode_warns_once_and_chunks` (auto/inplace cells) | Non-temp ⇒ repair-mode warn, chunk route | **Unchanged by this feature** (DEC-14). INP plan inverts it — listed here so S4 does not touch it |
| `tests/repair_offline.rs:1617` applied-patch e2e + store-miss/hit/ceiling patch tests (`:2074-2190` region) | Store path byte-for-byte (whole-object GET, publish, digest) | **Unchanged**; S4 adds the run-level pin: store run issues **zero** Range requests (DEC-02) |
| `src/repair/file/patch.rs` tests (`PatchSliceSource` literals `:911-1749`, `patch_ctx` `:856+`) | File-slice gates incl. whole-bundle digest `:376-402` | **S3**: literals become the `File` variant mechanically; digest test stays for file slices; new memory-slice tests alongside |
| `tests/fixtures/help_long.txt:107` + `tests/cli_contract.rs:224-233` | `--patch` help paragraph (temp ∧ staging conjuncts) | **S5** regenerates fixture with the new paragraph (panic instruction at `cli_contract.rs:229-230`; keep `[EXE]`) |
| `app/fetch/src/sophon/stream.rs` tests | `stream_raw_file` retry/cap/deadline pins | **Unchanged**; S2 adds the Range sibling suite beside them |

## 5. Tasks and commits

Conventions: one task = one commit, green on its own; subjects
follow repo style (`fetch: …`, `test-fixtures: …`, `repair: …`,
`tests: …`, `cli: …`, `docs(girpr): …`). 8 implementation
commits. Line numbers at `82049f21`; re-grep before editing.
Every verification command uses `cargo nextest`.

| Task | Commit subject | Blocked by |
|---|---|---|
| S1 | `test-fixtures: serve HTTP Range for patch bundles in the mock` | — |
| S2 | `fetch: add a bounded HTTP Range slice fetch` | S1 (tests script 206s; mock is the e2e harness) |
| S3 | `repair: teach the patch executor about memory slices` | — (parallel-safe with S1/S2; land before S4) |
| S4 | `repair: fetch patch slices by Range in the job prologue when no store is configured` | S1, S2, S3; R-S1 decision (§7) recorded in commit body |
| S5 | `cli: restate --patch for store-free slice streaming` | S4 |
| S6 | `docs(girpr): document store-free slice streaming in the living contracts` | S5 (inherits wording) |
| S7 | `tests: pin streaming admission, latch and accounting bounds` | S4 |
| S8 | `docs(girpr): delete the shipped streaming plan` | CP-S-final (§6) |

### S1 — Mock Range support (`app/test-fixtures`)

- **Purpose:** the mock can answer a `Range` request for a diff
  object with a true 206, or refuse Range (200 whole body) on
  demand — the harness every later test scripts against.
  Production code unchanged; no client sends Range yet.
- **Files:** `app/test-fixtures/src/lib.rs` only.
  - `MockOpts` (`:1064`): new `ignore_diff_range: bool` (default
    `false` = honour Range — but no existing client sends one, so
    every existing fixture stays byte-identical; pin that).
  - `Responses` (`:1283`): thread the flag through
    `build_responses` beside `patch_bundles` (`:1485-1496,1759`).
  - `serve_one` (`:1799`): parse the `Range:` header line from the
    already-read `head` (`:1824`) case-insensitively; only the
    `/diffs/` arm (`:1956-1975`) consults it. Honoured form:
    `bytes=<start>-<end>` inside the body ⇒ status
    `206 Partial Content`, body = slice, extra header
    `Content-Range: bytes <start>-<end>/<total>`. Out-of-bounds or
    malformed ⇒ `416` with `Content-Range: bytes */<total>`
    (pin the choice in a test). Ignored (flag set) ⇒ today’s
    `200` whole body.
  - Response plumbing: the `(status, ctype, body)` tuple gains an
    extra-headers slot (default empty everywhere else) threaded
    to the header write at `:2097-2100`. Chunk/manifest routes
    ignore `Range:` entirely (pin: a chunk request carrying one
    still gets its whole 200 body — no client sends it, but the
    mock must not sprout behaviour nobody asked for).
  - Logging: `bundle_hits()` (`:1254`) format unchanged (id per
    request — many pins read it). Add a parallel range log +
    `bundle_range_hits()` accessor returning
    `Vec<(String, Option<(u64, u64)>)>` (id, requested start–end),
    wired through `MockServer` fields (`:1174-1186`) and the
    spawn (`:1235`) exactly like `bundle_requests`.
- **Tests:** raw-socket tests in the `lib.rs` test mod (`:2106+`)
  against a started `MockServer` with a scripted patch build:
  206 slice bytes + `Content-Range` exact; ignore-flag ⇒ 200
  whole body; malformed range ⇒ 416; no-range diff request
  unchanged. Existing offline patch suite green untouched.
- **Verification:** `cargo nextest run -p girpr-test-fixtures` +
  `cargo nextest run -p girpr --test repair_offline patch`.
- **Checkpoint:** none (feeds CP-S-mid).

### S2 — Bounded Range slice fetch (`app/fetch`)

- **Purpose:** the fetch-crate primitive the prologue consumes.
  It must live in `app/fetch` because `BodyDeadlines` is
  `pub(crate)` (`bounded.rs:115`) — the same reason
  `stream_raw_file` lives there.
- **Files:** `app/fetch/src/sophon/stream.rs` (new API beside
  `stream_raw_file` `:1092`), `app/fetch/src/sophon/mod.rs`
  re-export (`:46-50`). No other crate changes.
- **API (shape pinned here; names may adjust to house style):**
  ```rust
  pub struct RawRangeFetch<'a> {
      pub client: &'a reqwest::Client,
      pub backoff: &'a BackoffPolicy,
      pub base: &'a reqwest::Url,
      pub id: &'a str,
      pub start: u64,
      pub len: u64,
      /// Declared whole-object size when known (bundle identity
      /// agreed): the Content-Range total must equal it.
      pub total: Option<u64>,
      pub consumed: &'a mut u64,
  }
  pub enum SliceFetchError {
      /// Server answered 200 (or another non-206 2xx): Range
      /// ignored. Body dropped unread; caller latches (DEC-16).
      RangeIgnored,
      /// 206 whose Content-Range is missing/malformed/mismatched,
      /// a 416, or a body longer than `len` (DEC-08 integrity).
      BadContentRange(String),
      /// Attempts exhausted / fatal transport (anyhow, as
      /// `stream_raw_file` returns).
      Transport(anyhow::Error),
  }
  pub async fn stream_range_slice(fetch: RawRangeFetch<'_>)
      -> Result<Vec<u8>, SliceFetchError>
  ```
- **Discipline (mirror `try_stream_raw_file` `:1146-1228`):**
  - `len == 0` ⇒ `Ok(vec![])` immediately, no request (a
    `bytes=start-…` range for zero bytes is unspellable; pin it).
  - `end = start.checked_add(len - 1)` overflow ⇒
    `BadContentRange` before any request (checked arithmetic is
    the panic firewall over server numbers).
  - Per attempt (shared `ATTEMPTS=5`, DEC-18): header wait under
    `BodyDeadlines::production(len).idle()`; send with
    `Range: bytes=<start>-<end>`; reuse `send_failure` /
    `status_failure` / `retryable` / `retry_after` verdicts.
  - `200` ⇒ `RangeIgnored`, fatal (no retry — retrying a prefix
    that just ignored Range wastes the DEC-16 latch’s purpose),
    body **dropped unread**, contributes 0 to `consumed`.
  - `206` ⇒ parse `Content-Range` exactly:
    `bytes <start>-<end>/<total>` must equal the requested
    start/end and, when `total` is `Some`, the declared total.
    Any mismatch/missing/malformed ⇒ `BadContentRange`, fatal.
    (`total` absent/`*` handling: R-S4, §7.)
  - `416` ⇒ `BadContentRange`, fatal (the declared range is
    outside the object; retrying the same range cannot help).
  - Body loop under `BodyDeadlines::production(len)` /
    `next_piece`: `written` saturating-adds per piece and is
    folded into `consumed` on **every** exit (the `:1200,1207,
    1216,1222,1226` pattern); crossing piece counted then
    refused **before** append ⇒ `BadContentRange` citing overlong
    body (DEC-08). Clean EOF short of `len` ⇒ retryable transport
    (truncated transfer), sink rewound (`truncate(0)`, capacity
    kept) per attempt; piece/read errors retryable as today.
  - Sink: `Vec` reserved fallibly up front
    (`try_reserve_exact(len)` after `usize::try_from(len)`,
    `md5.rs:370-377` precedent); reserve failure ⇒
    `Transport` fatal (not a server-shape verdict — caller does
    not latch for it).
- **Tests** (`stream.rs` test mod, `ScriptedServer`/`Reply` with
  headers — `crates/loopback-mock/src/lib.rs:36-52,80-106`):
  exact 206 slice + recorded `Range` request header; 200 ⇒
  `RangeIgnored`, exactly 1 request, `consumed == 0`; each
  Content-Range mismatch (wrong start, wrong end, wrong total,
  missing header, garbage) ⇒ `BadContentRange`, 1 request;
  416 ⇒ `BadContentRange`; overlong body ⇒ crossing piece in
  `consumed`, sink never held it; short first body then good
  retry ⇒ success with `consumed` = both attempts; persistent
  transport failure ⇒ `Transport` after exactly 5 requests;
  `len == 0` ⇒ success, 0 requests; overflow start+len ⇒ error,
  0 requests.
- **Verification:** `cargo nextest run -p girpr-fetch`.
- **Checkpoint:** CP-S-mid pre-gate (§6) — S1+S2 alone must be
  able to pass the full gate before S3/S4 start.

### S3 — Executor memory slice source (no wiring yet)

- **Purpose:** `attempt_patch` can consume a memory slice through
  the same gates as a file slice (minus the whole-object digest),
  so S4 is pure plumbing. Behaviour for file slices is
  byte-identical.
- **Files:** `src/repair/file/mod.rs` (`PatchSliceSource`
  `:737-747` → enum), `src/repair/file/patch.rs` (reader
  plumbing), `src/repair/execute.rs` (`cut_patch_slices` `:385`
  construction → `File` variant).
- **Change:**
  - `PatchSliceSource` becomes
    `enum { File { file: PathBuf, offset: u64, length: u64 },
    Memory { bytes: Arc<[u8]> } }` with `len()` / `is_memory()`
    accessors (`Memory` length = `bytes.len()`). It stays
    `Clone + PartialEq + Eq` as today (derive keeps working;
    `Arc<[u8]>` equality is content equality — acceptable for
    test literals).
  - `attempt_patch` (`patch.rs:275-290`): length gate reads
    `slice.len()` for both kinds.
  - File-only gates branch by kind: metadata bound
    (`:358-375`) and whole-bundle digest + reopen (`:376-427`)
    apply to `File` only. `Memory` skips the bundle digest
    (B-S2; backstop = source MD5 + promote gate — pin a corrupt
    memory slice falling back at promote, below).
  - Reader plumbing: `attempt_with_slice` (`:560`) stops taking a
    concrete `File` and instead builds its diff reader by kind —
    `SliceClip` for `File`, `Cursor<Arc<[u8]>>` (via
    `slice::from_ref` window or `Cursor::new(bytes)`) for
    `Memory`. `copy_literal` (`:716`) and `apply_slice` (`:749`)
    generalise from `&mut SliceClip` to `&mut impl Read` /
    `&mut (impl Read + Seek)` respectively; the mode-2 magic
    prefix check (`:571-601`) reads 8 bytes from the built reader
    and seeks back to 0 instead of cloning a file handle to
    `slice.offset`. `SliceClip` itself is untouched (its tests
    pin the seek contract).
  - The 17 test literals in `patch.rs` tests become `File { … }`
    mechanically (compiler-driven). `Memory` is constructed only
    by tests in this commit: carry `#[allow(dead_code)]` on the
    variant with a `remove-at-wiring (S4)` comment — the banded
    plan’s T0.1 precedent — deleted in S4.
- **Tests added** (`patch.rs` test mod, memory variants of the
  existing file-slice cases): mode-0 memory applies; mode-2
  memory applies (same fixture bytes as the file case, asserts
  identical output); memory slice length mismatch ⇒ fallback;
  mode-2 memory without magic ⇒ fallback; corrupt memory bytes
  (valid framing, wrong content) ⇒ promote-gate fallback, target
  untouched, temp deleted. All pre-existing file-slice tests
  pass unchanged in behaviour.
- **Verification:** `cargo nextest run -p girpr patch` (executor
  unit tests) + `cargo nextest run -p girpr --test repair_offline patch`.
- **Checkpoint:** CP-S-mid (§6).

### S4 — Prologue wiring: derivation, descriptors, fetch, permit, latch

- **Purpose:** store-absent Temp runs patch from Range-fetched
  memory slices; store-present runs are byte-identical to today
  (DEC-01/02). This is the only behaviour-changing commit of the
  feature.
- **Blocked by:** S1, S2, S3, and the R-S1 sequencing decision
  (§7) recorded in the commit body before coding starts.
- **Files:**
  `src/repair/plan.rs` (derivation conjunct + warning),
  `src/repair/execute.rs` (descriptor building; return shape),
  `src/repair/file/mod.rs` (`FileCtx` fields, dispatch prologue),
  `src/repair/file/patch.rs` (prologue fetch helper),
  `src/repair/jobs.rs` (`UnitInputs` + `build_unit_ctx`),
  `src/config.rs` (doc comment on `patch_enabled` `:279-287`).
  `FileCtx` literals everywhere get the new fields (§3 note 3).
- **Change, in order:**
  1. **Derivation** (`plan.rs:1075-1084`): delete the
     staging-availability refusal. Temp + `--patch` now derives
     candidates with or without a store; the mode conjunct and
     its warning stay verbatim (DEC-14). `staging_available`
     parameter goes away (or becomes unused-then-deleted — the
     commit deletes it; its only call site is `:1448`).
     `patch_disk` construction needs no change (§3).
  2. **Descriptors** (B-S1 fix): new per-rel map
     `Arc<HashMap<String, PatchSliceFetch>>` where
     `PatchSliceFetch { url_prefix: String, diff_id: String,
     declared_size: u64 }` (offset/length stay on the candidate).
     Built in `execute.rs` from `PatchBundlePlan`s whose
     `identity.is_some()` (DEC-11 poisoned bundles get **no**
     descriptor ⇒ no fetch, same as no slices today), and only
     for rels passing pre-filter (a)+(b)+(c) **per-rel** (DEC-13):
     refactor the existing pre-filter so the blocking source
     check (`:530-554`) returns the passed *rel* set; the store
     path derives “worthy bundle” = bundle with ≥1 passed rel
     (behaviour identical, existing pins are the regression
     test). `fetch_patch_bundles` returns
     `(slices, descriptors)`; run-level branch: store present ⇒
     descriptors empty (DEC-02 — provable by test); absent ⇒
     per-rel descriptors, no bundle download at all. The Temp
     re-guard (`:474`) and store-absent early return (`:481-483`)
     are replaced by this branch; the check-only/dry-run handling
     is unchanged (dispatch never fires there).
  3. **Threading:** `UnitInputs` gains `patch_fetch`
     (`jobs.rs:121-144`); all three constructions
     (`execute.rs:195,310`, `jobs.rs:985`) pass it;
     `build_unit_ctx` (`jobs.rs:601-620`) sets `FileCtx` fields
     `patch_fetch` and `range_latch`
     (`Arc<std::sync::Mutex<HashSet<String>>>`, constructed once
     per window in `build_unit_ctx`, shared by clones — DEC-17
     latch scope is per-run, keyed by `url_prefix` verbatim).
  4. **Prologue** (in `repair_one_file` dispatch,
     `mod.rs:893-917`, after the existing
     `!dry_run`/Temp/candidate/`target_already_correct` gate —
     a correct file never fetches): when the candidate has a
     descriptor and no `File` slice is present, call the new
     async helper in `patch.rs` (sketch):
     ```rust
     enum PrologueOutcome<'p> {
         Fetched(Arc<[u8]>, Option<RamPermit<'p>>), // permit borrows ctx.summary (ledger lifetime)
         Skip(PatchOutcome),     // demote/latch/integrity: chunk writers take the file
         Stopped,                // reserve refusal / cancelled wait / settle-tripped stop
     }
     ```
     Helper steps, each pinned below:
     - checked arithmetic: `diff_offset ≥ 0`, `diff_length ≥ 0`,
       `end = offset+len` checked, `end ≤ declared_size`,
       `len: u64 → usize` fallible — any failure ⇒ `Skip` with a
       logged reason, **no permit, no fetch, no reserve**
       (panic-firewall first, as `cut_patch_slices` does).
     - latch check: `url_prefix ∈ range_latch` ⇒ `Skip` (no
       request of any kind for that prefix again this run).
     - rung (DEC-05(a)): `J_eff = ctx.job_mem_budget`;
       `len > J_eff` (when `Some`) ⇒ `Skip` diagnostic (debug
       log naming slice vs cap; DEC-08 ordinary demotion — the
       fallback counter still moves once, via the same
       `patch::fallback` helper the executor uses, so
       `patch_fallbacks` accounting has one writer).
     - permit + fetch sequencing per **R-S1** (§7; recommended:
       acquire `len` permit **before** fetch — ER-1 — then
       `release_to(actual)` after landing, the staged-correction
       shape at `inplace.rs:251-253`; `Cancelled` ⇒ `Stopped`).
       Zero-length slice takes no permit (charge-0 precedent,
       `inplace.rs:214`).
     - download reserve: `summary.reserve_download_bytes(len)`
       before the fetch; refusal ⇒
       `summary.stop(StoppedBy::Download)` + `Stopped`
       (mirrors `execute.rs:676-684` wording). Every fetch
       outcome settles via
       `settle_download_reservation(summary, len, consumed,
       "a patch slice")` (`file/mod.rs:1219-1244`) **before** the
       outcome is classified; if that settle trips
       `StoppedBy::Download`, `Stopped` wins over `Skip`.
     - fetch via S2 (`stream_range_slice` with
       `total = Some(declared_size)`): `Ok(bytes)` ⇒ build a
       per-file `FileCtx` clone whose `patch_slices` is the
       singleton `{rel: Memory{bytes}}` (the unit of sharing the
       executor already trusts — `FileCtx` is cloned per file at
       `mod.rs:838` anyway) and call `attempt_patch` with it,
       **holding the permit across the whole attempt** (v1
       release point: R-S2). `RangeIgnored | BadContentRange`
       ⇒ insert prefix into latch, `Skip`. `Transport` ⇒ `Skip`
       (no latch — transport is not a server-shape verdict).
     - dispatch mapping (`mod.rs:899-916`): `Fetched→attempt_patch`
       outcomes as today (`Applied` returns, `CeilingStop`
       returns `Stopped`, `Fallback` falls through); `Skip`
       falls through to chunk writers exactly like the
       `Fallback` arm; `Stopped` returns `Repaired::Stopped`.
       Exactly one `patch_fallbacks` increment per declined file
       on every path (test-pinned).
  5. **Store path untouched** beyond the pre-filter refactor in
     step 2: same hit/miss/publish/digest behaviour, same logs.
- **Tests:**
  - Invert `patch_flag_on_temp_without_staging_dir_chunks_and_warns`
    (offline): Temp+no-staging now patches — file == new,
    `patch_applied == 1`, `chunk_hits` empty for the file,
    `bundle_range_hits == [(id, Some((offset, offset+len-1)))]`
    and exactly one whole-object bundle hit count of **zero**
    (no `200` GET), no “patching requires --staging-dir” log.
  - Store-preference pin (DEC-02): existing store e2e run asserts
    `bundle_range_hits` empty and the whole-object GET happened.
  - Poison pin (DEC-11): two candidates sharing a bundle id but
    disagreeing declared size/MD5 (mock needs the disagreement
    scriptable: `MockPatchDiff` derives declarations from the
    bundle today — S1-era follow-up in this commit: optional
    per-diff declared-size/md5 overrides in `MockPatchDiff`,
    defaulting to derived, so the disagreement is expressible) ⇒
    no Range request, chunk route, derivation warn unchanged.
  - 200+latch e2e (`ignore_diff_range`): two files, same prefix,
    `--jobs 1` ⇒ first file Range-ignored → chunk; second file
    issues **no** Range request (range-hits total == 1), chunk;
    `patch_fallbacks == 2`, both files correct.
  - J demotion: `job_mem_budget_bytes = Some(len-1)` and `Some(0)`
    ⇒ no Range request, no permit charge (`peak` key absent/0
    per existing emission rules), file chunk-repaired.
  - Download-ceiling stop: `--max-download-bytes` below slice
    len ⇒ reserve refuses in prologue ⇒ `Stopped`, exit 5,
    `stopped=--max-download-bytes`, target byte-identical,
    `patch_applied == 0` (mirror the bundle-miss ceiling test
    region `repair_offline.rs:2074-2190`).
  - Executor unit tests for helper classification (latch skip,
    arithmetic skip, transport skip) where the helper is
    testable without the mock; e2e pins above are authoritative
    for wiring.
- **Verification:** `cargo nextest run -p girpr patch` +
  full gate at CP-S-mid (§6).
- **Checkpoint:** CP-S-mid after this commit. Known-stale until
  S5/S6: `--patch` help paragraph, README row, machine-contracts
  eligibility/fetch text, `config.rs` doc — listed there, not a
  failure at this gate.

### S5 — Operator wording: help + README

- **Files:** `src/cli.rs` (`--patch` doc `:376-388`),
  `tests/fixtures/help_long.txt` (regenerated),
  `README.md` (`--patch` row `:107`; *Patch bundles* prose
  `:326-327,382-393` refreshed to match).
- **Change:** restate the conjunction as shipped: `--patch` +
  explicit `--repair-mode temp`; `--staging-dir` when present is
  the store-preferred path (bundles fetched once, published);
  without it, slices are fetched individually within the RAM
  budgets (`--max-job-mem-budget-bytes` above the cap ⇒ chunk
  writing for that file). One warning still names a failed
  conjunct — now only the mode conjunct can fail on a
  unit-dispatching run. No flag/signature changes (`--patch`
  stays environmental, never fingerprinted).
- **Tests:** `help_output_matches_the_expected_render`
  (`tests/cli_contract.rs:224`) with regenerated fixture;
  no other test reads the paragraph (grep-verified in-commit).
- **Verification:** help fixture test + `cargo nextest run -p girpr`.

### S6 — Living contracts sync

- **Files:** `docs/girpr/machine-contracts.md`,
  `docs/girpr/scope-limitations.md`,
  `docs/girpr/repair-chunk-spec.md` (verify),
  `docs/girpr/repair-flow.md` (verify),
  `docs/girpr/fast-resume.md` (verify-only, expected null),
  `src/config.rs` doc (`patch_enabled` `:279-287`, wording only
  if S4’s touch left it stale), `README.md` leftovers from S5’s
  grep sweep.
- **Change (machine-contracts *Patch executor* `:565-775`):**
  eligibility bullet (`:593-633`) — staging conjunct replaced by
  the run-level store/memory branch, warnings restated (mode
  conjunct only; no-staging Temp run is silent and patches);
  bundle addressing/fetch (`:674-725`) — add the memory
  sub-path as step 4 (per-rel pre-filter, descriptor, prologue
  Range fetch, latch, no publish, whole-bundle digest n/a,
  backstop gates named); per-file gates (`:726-742`) — slice
  source is file **or memory**, length gate by `len()`, digest
  gate file-only with the reason stated; ceilings (`:750-754`)
  — slice reserve/settle parity, cap-refusal=fallback vs
  ceiling=stop restated for the prologue; reporting unchanged
  (no new keys — restate). Simplifications (`:816-847`):
  whole-bundle-only bullet and in-memory-deferred bullet are
  rewritten to shipped truth (store-preferred, Range fallback
  path, `Range`-ignored latch); whole-bundle re-digest bullet
  (`:845-847`) scoped to store-sourced slices.
  `scope-limitations.md` RAM paragraph (`:458-478`): patch
  slices join J/G as a charged rung (one permit, `J_eff` rung,
  FIFO wait, `peak_mem_budget_bytes` now includes slice charges
  on patch runs — the key already exists; no new key).
  `repair-chunk-spec.md`: the tier table is chunk-only; verify
  no patch-rung sentence contradicts DEC-05(a) (expected: no
  edit — record the grep result in the commit body).
  `repair-flow.md`: no patch-executor section exists (grep
  `attempt_patch|fetch_patch_bundles` — only patch *deletes* at
  `:465`); expected no edit, recorded. `fast-resume.md`:
  `--patch` and RAM budgets were already environmental
  (`:117-124`); memory path adds no flag and no fingerprint
  field — expected no edit, recorded (DEC-16-in-spirit: changing
  how a file is fetched never changes what a verified row
  means).
- **Verification:** full gate (docs-only, but the S5 fixture is
  code-adjacent); grep gate in §6 CP-S-final.

### S7 — Prove-it pins (bounds the wiring tests can’t see)

- **Purpose:** admission/accounting invariants under concurrency
  and the accounting-parity surface, kept out of S4 so the
  wiring commit stays reviewable. Bounds assertions only
  (early-release plan §6 risk 5 discipline: multi-job exact
  peaks are timing-dependent unless geometry pins them).
- **Files:** `tests/repair_offline.rs` (e2e),
  `tests/repair_machinery.rs` (peak bounds, house machinery
  style), `src/repair/file/patch.rs` tests if a unit pin fits
  better there.
- **Pins:**
  - `--jobs 2` + `--max-global-mem-budget-bytes = G` (G ≥ each
    slice, < sum): both files patch via Range, final files
    correct, `peak_mem_budget_bytes ≤ G`, summary
    `download_bytes` == Σ slice wire (live-only parity, DEC-10),
    no new keys (assert the `SUMMARY` key set against a
    store-run baseline render — byte-compare modulo counters).
  - Latch race bound: `--jobs 2`, 200-ignoring origin, two files
    same prefix ⇒ range requests ≤ 2 (both may probe before the
    latch lands), ≥ 1; a third file ⇒ still no new request after
    latch settles (jobs=1 deterministic pin already in S4; this
    pins the concurrent bound, not exactness).
  - Uncapped peak statement: no RAM flags, three slices ⇒ all
    patch; `peak_mem_budget_bytes` key absent (existing emission
    rule `execute.rs:1315` — charge tracks internally, key
    printing unchanged); process-memory model not asserted
    (budget models charges, not RSS — scope-limitations stance).
  - Retry accounting: origin fails a slice body mid-stream once
    then serves it (mock `cut`-style script for diffs if S1
    grew one, else fetch-crate pin from S2 stands and this pin
    is consumed-count only) ⇒ file patches, `consumed` charged
    both attempts in `download_bytes` live figure per
    `settle_download_reservation` semantics.
  - Zero-length slice candidate (`diff_length == 0`, mode 0
    empty file): no Range request, no permit, applies or falls
    back per existing gates — pin whichever the gates produce,
    with the reason in a comment (do not invent new zero-length
    semantics in a tests commit; if the pin turns out to want
    new semantics, stop and escalate per §7 R-S5).
- **Verification:** full gate at CP-S-final.

### S8 — Close-out bookkeeping

- **Files:** `docs/girpr/TEMP-bundle-streaming-implementation-plan.md`
  (deleted), `docs/girpr/TEMP-bundle-streaming-evaluation.md`
  (one-line status banner: shipped via this plan; §7 P9 text
  remains the in-place plan’s input until INP close-out deletes
  both evaluations — not deleted here).
- **Verification:** full gate (docs-only).

## 6. Review checkpoints

Full gate = `cargo nextest run --workspace`,
`cargo clippy --all-targets --workspace`, `cargo fmt --check`,
and the help fixture test
(`cargo nextest run -p girpr --test cli_contract help_output_matches_the_expected_render`).

### CP-S-mid — after S4 (with S1+S2 pre-gated before S3 starts)

- **Pre-gate (after S2):** full gate green; eyeball: no
  production behaviour change yet (`git diff` touches only
  `app/test-fixtures`, `app/fetch`); `vectors`-style discipline
  n/a here. **Go** to S3/S4. **No-go:** any Range-fetch test
  needing a production-code change outside `app/fetch`.
- **Must be green (after S4):** full gate. Specifically: S4’s
  inverted/new offline pins; store-path patch suite
  (`repair_offline patch`) byte-identical in outcomes; wrong-mode
  suite untouched (DEC-14 holds).
- **Eyeball:** (i) store runs issue zero Range requests
  (`bundle_range_hits` empty on the store e2e); (ii) no-staging
  runs issue zero whole-object GETs and zero chunk hits for
  patched files; (iii) log: no “patching requires --staging-dir”
  anywhere; mode warn still exactly once on wrong-mode runs;
  (iv) `patch_fallbacks` increments exactly once per declined
  file across skip/demote/latch/transport paths (asserted in
  pins); (v) R-S1 decision + rationale present in S4 commit body.
- **Known-stale-not-yet-synced (not a failure):** help paragraph,
  README, machine-contracts/scope-limitations patch text (S5/S6
  queue). Grep-clean is CP-S-final’s gate, not this one.
- **No-go:** store-path behaviour change of any kind (stop —
  DEC-02 breach); a second fallback-counter writer; permit
  acquired after fetch without the R-S1 rationale recorded.
- **Rollback:** revert S4 (wiring) → tree is S3 state (memory
  source exists, unreachable in production; derivation again
  requires staging). Then S3, S2, S1 independently.

### CP-S-final — after S7 (before S8)

- **Must be green:** full gate; S7 bounds pins; help fixture.
- **Grep gate:** living texts clean of the old conjunction:
  `git grep -n "staging-dir.*patch\|patch.*staging-dir" -- README.md docs/girpr/machine-contracts.md docs/girpr/scope-limitations.md src/cli.rs`
  eyeballed line-by-line (the store-preferred sentence legitimately
  still names both words); `git grep -n "requires --staging-dir" -- src`
  must show only `--stage-only` refusals
  (`src/cli.rs:567`, `src/repair/execute.rs:114`, and their
  test asserts — a different flag, expected) and **not** the
  patching warn at `src/repair/plan.rs:1082`.
  `docs/girpr/TEMP-…` evaluation/plan mentions are historical
  records, excluded.
- **Eyeball:** budget wording: slice charge appears in
  scope-limitations RAM paragraph; **no** new SUMMARY/PLAN key
  anywhere in diffs; `CONFIG_REVISION` untouched
  (`git diff` empty for `app/fast-resume`).
- **Go:** grep gate clean; zero-Range-on-store pin green;
  peak ≤ G bound green at jobs=2.
- **No-go:** any new key; store run issuing Range; latch
  re-probing after settle in the jobs=1 pin.
- **Rollback:** revert S7 (tests) → S6 → S5 → S4 … in reverse;
  docs reverts alone reintroduce lying docs once S4 ships, so
  feature rollback is the whole S1–S7 range (§8).
- **Joint checkpoint:** owned by the in-place plan (its §6,
  CP-JOINT) after in-place landing — it re-runs this feature’s
  pins against the relaxed dispatch. Not duplicated here.

## 7. Risks / unknowns — OPEN-IN-PLAN (resolve during implementation)

None of these reopens §2; each is a sequencing/mechanics choice
the implementer must settle *explicitly* (recorded in the
relevant commit body) before the coding it blocks.

- **R-S1 Prologue-fetch vs permit-before-fetch sequencing.**
  *Blocks S4.* DEC-05(a) settles one permit/attempt and the
  `J_eff` rung; it does not spell the order against the fetch.
  Options: (A, recommended) acquire-then-fetch — charge declared
  `len`, fetch, `release_to(actual)` on landing (staged
  correction precedent `inplace.rs:251-253`), `Cancelled ⇒
  Stopped` pre-fetch (nothing written, ER-1’s cancellation
  property preserved). Cost: permit held across fetch RTTs
  serialises pool admissions for the fetch duration.
  (B) fetch-then-acquire — uncharged allocation window during
  fetch (RSS overshoot vs `G` for the duration; charge>G hang
  risk must be pre-checked by the rung: `len ≤ J_eff` already
  guarantees `len ≤ G` when finite — `limits.rs:117-123` — so
  (B) cannot hang, but the peak statement during fetch is
  fiction). Recommendation: (A); it is the only order consistent
  with ER-1’s “charged before allocation”. The pin that
  distinguishes them: under (A) a cancelled acquire issues zero
  requests; under (B) it issues one. S4’s tests must pin
  whichever was chosen, and CP-S-mid eyeballs the rationale.
  This question returns at INP wiring for the aggregate
  slice+journal charge (INP plan R-I2) — settling it here for
  the slice-only case is half that answer.
- **R-S2 Permit release point.** *Blocks S4 detail, not shape.*
  V1 as planned: permit held across `attempt_patch` (including
  promote’s streamed MD5 of the temp), dropped in the prologue
  after return. Release shrinks duration, not peak (ER-5), so
  this is a latency/admission optimisation only: releasing
  after apply-but-before-promote (the slice is dead once
  produced; promote reads the temp — ER-7 analogue) requires
  threading `&mut Option<RamPermit>` into `attempt_patch`,
  mirroring `patch_chunks`’ permit parameter
  (`inplace.rs:798`). Recommendation: hold-to-attempt-end in
  S4; schedule the finer release as a post-landing optimisation
  question at CP-S-final (record the decision either way).
- **R-S3 200-response consumed accounting.** S2 pins 0-read ⇒
  consumed 0 ⇒ reservation refunded whole. Live consequence to
  eyeball at CP-S-mid: a Range-ignoring origin’s whole-body
  sends are uncharged beyond the latch’s protection. Accepted
  by DEC-10 parity (live meter charges what the client pulled,
  `try_stream_raw_file` precedent) — stated here so nobody
  “fixes” it silently.
- **R-S4 `Content-Range` total spelling.** When the declared
  total is known, S2 requires exact equality. `*` (unknown
  total) or a missing total on a 206: recommended
  `BadContentRange` + latch (the settled policy is
  exact-match-or-fallback; a `*` total from the measured
  origin class is an anomaly, live probes were 3,829/3,829
  exact — eval §4a). If implementation finds a legitimate
  `*`-total origin shape in test fixtures, escalate rather
  than relax silently.
- **R-S5 Zero-length slices.** S2 returns empty without a
  request; prologue takes no permit/reserve for len 0. Whether
  such candidates then apply or fall back is decided by the
  existing executor gates (`attempt_patch` estimate gate
  `:296-303` will usually decline: `0 >= estimate` unless the
  estimate is also 0). S7 pins observed behaviour; new
  zero-length semantics are out of scope.
- **R-S6 Shared-J optimisation (cross-feature, scheduled).**
  v1 charges the simultaneous sum (slice permit here; slice +
  journal + table in INP) conservatively — bundle eval §7’s
  BST+INP revisit, incl. a future streaming-to-patcher mode
  where slice bytes cease to be wholly resident. Explicitly
  **not** in this plan’s tasks: it is a named checkpoint
  question at the joint checkpoint in the INP plan (§7 R-I8
  there), after both consumers exist. This plan only records
  that S4 must not preclude it (permit `release_to` exists;
  per-descriptor accounting stays per-attempt).

## 8. Close-out criteria and revert points

Close-out (CP-S-final go + S8 landed):

- Store-present runs byte-identical to pre-feature (whole-object
  path, pins green); store-absent Temp runs patch via Range with
  latch/demote/stop semantics pinned; no new SUMMARY/PLAN keys;
  `CONFIG_REVISION` untouched; help/README/contracts greps clean.
- This plan doc deleted (S8); bundle evaluation banner updated
  (deletion deferred to INP close-out, §5 S8).

Revert points (record task→hash mapping at each checkpoint):

- **Before INP I6 lands:** `git revert` of S1–S8 in reverse
  restores exact pre-feature behaviour (derivation requires
  staging again; mock/fetch additions are inert once unwired).
  S1/S2 revert independently at any time before S4 lands
  (nothing else consumes them). S3 alone reverting after S4
  does not compile — revert S4 first (order matters, ranges
  are still clean).
- **After INP I6 lands:** streaming no longer reverts alone
  (INP prologue composition consumes descriptors/latch/fetch).
  Revert order: INP range first, then this range. The joint
  revert is the INP plan’s §8 statement.
