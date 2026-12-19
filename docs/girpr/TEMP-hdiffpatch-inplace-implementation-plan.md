# TEMP: in-place HDIFF13 patching (Path C journal) — implementation plan

> **TEMP document.** Planning only (no feature code in this
> commit): the task/commit breakdown, review checkpoints and
> rollback notes for implementing in-place HDIFF patching.
> Deleted, with both TEMP evaluations, when the work ships (task
> I9). **Status: all decisions settled** — §2 is the record;
> §7 lists implementation-time questions marked `OPEN-IN-PLAN`
> that must be answered at the named checkpoints before the
> coding they block.
>
> Verified against branch `update-mode` at `82049f21` on
> 2026-12-20 by direct file reads and grep. Line numbers are at
> that commit and will drift — each task re-greps its named
> symbols before editing. Test runner throughout is
> `cargo nextest` (per `AGENTS.md`). "Full gate" means the four
> commands in §6.
>
> **Precondition (settled sequencing):** bundle streaming lands
> FIRST (`TEMP-bundle-streaming-implementation-plan.md` tasks
> S1–S7, CP-S-final go). Record the S-task hashes at CP-I-mid1;
> this plan’s I6 is the first commit that consumes streaming's
> descriptors/latch/fetch API in `auto`/`inplace` modes. Two
> linked plan docs (not one combined) so streaming closes out
> and deletes independently — justification in the streaming
> plan’s header. The joint final checkpoint after this feature
> lands is §6 CP-JOINT here.

Inputs (read first; decisions there are settled, not re-litigated):

| Input | Ref | What this plan takes from it |
|---|---|---|
| `docs/girpr/TEMP-hdiffpatch-inplace-evaluation.md` | `82049f21` (decisions `997623f0`, ladder revisit `82049f21`) | §6 D1–D20 choices (restated in §2), §2 planner gaps, §4C journal shape, §5 live distributions (64 MiB cap evidence), §3 substrate |
| `docs/girpr/TEMP-bundle-streaming-evaluation.md` | `82049f21` | §7 P9 ladder text as settled (patch rungs demote internally before chunk rungs; disk journal is patch-only under `--max-patch-journal-bytes`), §7 BST+INP shared-J revisit note (→ R-I8 here) |
| `docs/girpr/TEMP-bundle-streaming-implementation-plan.md` | companion doc | Memory slice source (`PatchSliceSource::Memory`), prologue descriptor/latch/permit shape, R-S1 sequencing question this plan reopens for the aggregate charge (R-I2) |
| Living contracts | at `82049f21` (streaming S6 will have updated patch text once) | `machine-contracts.md` *Patch executor* `:565-775`, simplifications `:791-860`; `scope-limitations.md` `:458-478`; `fast-resume.md` `:105-124`; `repair-chunk-spec.md` `:11,576` (hdiff listed non-goal/deferred — reword in I7); `repair-flow.md` (no patch-executor section today) |
| House style | `ba695b7e`, `b26b3077` | Ordered commits, per-commit files/tests, checkpoints, OPEN sub-decisions |

## 1. Sequencing and the shape of the feature

Explicit `temp` keeps today’s atomic temp patch **always** (D2).
`auto`/`inplace` gain patching for the first time (D10 relaxes
the temp conjunct at this landing; `discard` never patches, D12).
Per file, the ladder is settled (D1/D9):

```
planner invalid ──────────────────────────────► chunk Staged/Banded
journal > 64 MiB ─────────────────────────────► A1 temp-sibling (ONLY A1 trigger)
charge (slice_in_ram + journal + table) ≤ J_eff ► in-place RAM journal
charge > J_eff ∧ --max-patch-journal-bytes N ≥ journal
        ──────────────────────────────────────► in-place disk journal
charge > J_eff ∧ no/insufficient allowance ──► chunk Staged/Banded (never A1)
```

Safe slices (journal 0) are the RAM rung with charge
slice+table; mode-0 literals and disjoint rename-source diffs
write directly with no planner (D11). Commit order (§5):

```
I1 library planner+stepper ──► I4 executor core (RAM/safe/disjoint/A1)
I2 DiskPlan peaks ───────────► I5 disk-journal rung
I3 --max-patch-journal-bytes ► I6 derivation/dispatch relax (wiring live)
                               I7 docs/help ──► I8 prove-it ──► I9 close-out
```

Dependencies forcing this order: planner/stepper (I1) before any
executor branch can consume a verdict; DiskPlan charging (I2)
before derivation relaxes (I6) or PLAN figures lie; the flag
(I3) before the disk rung (I5) per settled sequencing; executor
core + disk rung (I4/I5) unit-tested against hand-built contexts
before dispatch relaxes (I6) — their production reachability
arrives only at I6, carried meanwhile by `#[allow(dead_code)]`
with a remove-at-wiring note (banded T0.1 precedent);
docs (I7) after the ladder is live, prove-it (I8) last.

## 2. Settled decisions — do not reopen

From `TEMP-hdiffpatch-inplace-evaluation.md` §6 (all decided
2026-12-19/20). The ladder above is D1+D9 as revisited
2026-12-20; it supersedes the evaluation’s earlier
“C@64 + A2-above-cap” text (eval §5, §6 D1/D9 rows carry the
supersession note).

| ID | Choice (settled) |
|---|---|
| D1 | **Path C journal + A1 temp-sibling above the 64 MiB journal cap — A1’s only trigger.** Charge > `J_eff` without sufficient disk allowance ⇒ chunk, not A1 |
| D2 | Explicit `temp` **always** temp-patches (settled 2026-12-17); no journal ever needed there |
| D3 | **Hybrid-on-failure accepted** in `auto`/`inplace` (chunk-writer precedent): mid-apply I/O or ceiling = hybrid target, `Stopped` or same-run chunk fallback, next run repairs; correctness never at risk |
| D4 | **Re-read MD5 verify** after `set_len` (last); **permit released before verify** (chunk early-release precedent) |
| D6 | **Full structural pre-validation** by one shared cover parser/bounds implementation across planner + applier + stepper (`plan_in_place` + stepper refactor of the apply loop in `app/hdiffpatch`; `vectors.rs` must pass unchanged) |
| D7 | **Per-path disk gate** at attempt time: planner-known journal vs cap for journal rungs; whole-file figure for the A1 temp rung (existence figure, as today — no free-space probe exists in girpr code, grep-verified §3) |
| D8 | **Charge DiskPlan peaks**: journal `min(cap, planned) × jobs` plus above-cap temp peak; **no new PLAN keys** (formula reading: R-I5) |
| D9 | **64 MiB journal cap** per file + patch-only `--max-patch-journal-bytes <N>` allowance flag: absent = `0` = no disk rung; orthogonal to `auto`/`inplace`; disk-journal copies → write ceiling, RAM journal → RAM pool; unfingerprinted per D16. Disk-spill for chunk Staged/Banded is **not** a consumer |
| D10 | Relax the `--staging-dir` + temp conjuncts **at in-place landing**: sources are streaming’s memory B1 cursors or store `SliceClip`s. (Streaming already removed the staging conjunct for temp; this removes the temp conjunct for auto/inplace) |
| D11 | Mode-0 writes the target **directly** (no planner); rename-source writes directly after identity check; unknown identity ⇒ D14 |
| D12 | `discard` **never patches** (v1) |
| D13 | Reuse `open_inplace` (clears RO attribute); symlink/dir target ⇒ temp route pre-check **before** `open_inplace` (it follows symlinks); one RW handle verify→apply for same-file |
| D14 | Unknown identity (zero file-index/inode sentinel) ⇒ **same-file conservative** (planner/journal correct under both truths) |
| D15 | **No new SUMMARY keys**: in-place-patched counts `Mode::Inplace`, temp-branch `Mode::Temp` |
| D16 | **No `CONFIG_REVISION` bump** (`--patch` already unfingerprinted, mode already fingerprinted; `--max-patch-journal-bytes` likewise unfingerprinted/environmental) |
| D17 | Orphans: **overwrite-next-attempt**, never trusted across runs; distinct journal suffix, **never `{path}.tmp`**; no startup sweep (purge sweeps it as an extra file) |
| D18 | **Accept planner pre-scan cost** (pre-permit, allocation-light; measured covers volume 6.8 MiB over 1,151 slices) |
| D19 | Operator wording updated as explicit tasks: `--help`/README/contracts state the new mode matrix + hybrid-failure semantics (I3 help for the flag; I7 for the matrix) |
| D20 | `machine-contracts.md` ceiling wording restated per path (I7): temp-branch trip deletes tmp and stops pristine-target; in-place trip = hybrid target + stop, journal-phase trip = pristine target + stop |

Binding precedent from shipped work: ER-1…ER-7 permit discipline
(`app/report/src/ledger.rs:371-422`; consumers
`src/repair/file/inplace.rs:214-253,886,1025,292-298`) — charge
before allocation, `release_to` monotonic/final, physical drop
before accounting release, drop before verify. D4’s
permit-before-verify is ER-7 applied to patch.

## 3. Premise verification (against HEAD `82049f21`)

| Premise | Verdict | Evidence |
|---|---|---|
| No planner/stepper exists; `apply()` is the only applier, loop inline | **PASS (refs drifted from eval)** | grep `plan_in_place\|SegmentStepper\|SectionSource` in `app/hdiffpatch` — zero hits. Current `apply` at `app/hdiffpatch/src/apply.rs:628`, loop `:693-721`, per-cover checks `:698-717`, exactness tail `:727-748`; `read_header` `:315-366`; RLE `skip`/`is_exhausted` `:439-474,533-537` |
| Internals are `pub` workspace API; executor deliberately does not match `Error` variants | **PASS** | `app/hdiffpatch/src/lib.rs:71-77`; `src/repair/file/patch.rs:761` (stringify only) — a new stepper `Error` variant is safe |
| `vectors.rs` encoder + golden/hostile suites pin `apply()` through the public API | **PASS** | `app/hdiffpatch/tests/vectors.rs:1-28,115-192` (`CoverSpec:37`, `encode:115`); package name `girpr-hdiffpatch` (`app/hdiffpatch/Cargo.toml`) |
| Three Temp gates: derivation, dispatch, execute re-guard (+ help) | **PASS** | `src/repair/plan.rs:1075-1080`; `src/repair/file/mod.rs:893-894`; `src/repair/execute.rs:474` (streaming S4 rewrites the surrounding branch); help `src/cli.rs:376-388`, fixture `tests/fixtures/help_long.txt:107` |
| `patch_disk` built whenever candidates exist; executor gate is existence-only today | **PASS** | `src/repair/plan.rs:1484-1503,1616-1641`; `src/repair/file/patch.rs:309-320` |
| `DiskPlan` mode/extra from requested+target fact; peak = max per-file × jobs | **PASS** | `src/repair/scope/report.rs:138-197` (`resolve_mode_from_target:167`, temp extra=size `:171`, inplace=growth `:179`, peak×jobs `:195`); `for_id:202-204` |
| `open_inplace` RW, clears RO, follows symlinks; `resolve_mode` symlink/dir⇒Temp via `symlink_metadata` | **PASS** | `src/repair/file/mode.rs:28-87`; `app/repair-policy/src/lib.rs:110-120` (`resolve_mode_from_target:82-88`) |
| Identity facts comparable, unknown = `None` on zero sentinel; binary crate already depends on the leaf | **PASS** | `crates/fs-identity/src/lib.rs:81-90,190-214` (`facts_of`); precedent `src/repair/session/gate.rs:187-194` |
| Source resolution: named rename-source / planned-path / none; RO verify helper shared with pre-filter | **PASS** | `src/repair/file/patch.rs:454-479,512-552,490-504` |
| No free-disk-space probe exists in girpr production code | **PASS (grep)** | `free_space\|GetDiskFreeSpace\|statvfs` hits only under `reference-projects/` and unrelated comments — D7 is figure-existence + planner cap, no new probe (I4) |
| Chunk in-place precedent: `set_len` last, permit dropped before verify | **PASS** | `src/repair/file/inplace.rs:495,918` (`set_len`), drop-before-verify `:292-298` |
| **Blocker B-I1: streaming I6-consumed seams do not exist yet** — memory prologue acquires slice-only permit for Temp; INP needs planner-known aggregate for auto/inplace before mutation | **CONFIRMED GAP → R-I2** | Streaming plan S4 step 4; bundle eval §7 shared-J note |
| **Blocker B-I2: `CeilingWriter` is sequential-write only; in-place segments write at `out_pos` seeks** | **CONFIRMED GAP → I4 seek method** | `src/repair/file/patch.rs:119-151` |

## 4. Current pins (disposition per task)

| Location | Pins today | Disposition |
|---|---|---|
| `tests/repair_offline.rs:2236` `patch_flag_on_wrong_mode_warns_once_and_chunks` (auto/inplace cells) | auto/inplace ⇒ warn once, chunk route, `files_inplace=1`, no `.tmp` | **I6 inverts**: auto/inplace **patch in place** (applied=1, no chunk hits for the file, `files_inplace=1` via patch stats, no `.tmp`); add discard cell (still warns+chunks, new wording) |
| `tests/repair_offline.rs:2335` wrong-mode-warns-only-when-on-offer | auto-on-offer warns; check-only silent | **I6**: auto cell inverts (derives+patches, silent); discard-on-offer cell warns once (new wording); check-only/`--stage-only` silent cells unchanged |
| `tests/repair_offline.rs:2290` temp-no-staging (post-streaming-S4 inverted form) | Temp patches via Range temp-branch | **Unchanged** (D2 temp proof: unsafe slice in Temp still temp-patches, no journal file ever — pin added I6) |
| `app/hdiffpatch/tests/vectors.rs` (entire file) | Golden + hostile `apply()` pins | **Untouched** — `git diff` for this file must be empty at CP-I-mid1 and CP-JOINT (D6) |
| `src/repair/scope/report.rs` tests (`:921-1160` region) | `from_figures` mode/extra/peak tables | **I2** extends with candidate-charging rows; non-candidate rows byte-identical |
| `tests/cli_contract.rs:224-233` help fixture | `--patch` paragraph + (after I3) journal flag | **I3** regen for flag; **I7** regen for mode matrix |
| `src/repair/file/patch.rs` tests (temp-branch cases) | Temp patch gates/promote/ceiling | **Unchanged**; I4 extracts the temp core under them (behaviour-identical refactor step) |
| `docs/girpr/machine-contracts.md:809-810,816-847,835-844` | “In-place patching — nobody”; whole-bundle-only; in-memory deferred | **I7** rewrites/removes once both features shipped (streaming S6 may have pre-rewritten parts — I7 grep gate decides final text) |

## 5. Tasks and commits

Conventions: one task = one commit, green on its own; subjects
follow repo style. 9 implementation commits. Line numbers at
`82049f21` (streaming S1–S7 will have shifted `plan.rs`/
`execute.rs`/`patch.rs` — re-grep per task). `cargo nextest`
throughout.

| Task | Commit subject | Blocked by |
|---|---|---|
| I1 | `hdiffpatch: add plan_in_place and the segment stepper` | streaming landed (precondition only; no API dependency) |
| I2 | `repair: charge patch peaks in the disk plan` | — |
| I3 | `cli: add --max-patch-journal-bytes as an environmental allowance` | — (consumer lands I5) |
| I4 | `repair: apply same-file patches in place under a RAM journal` | I1; streaming S3 (`Memory` source + generalised readers) |
| I5 | `repair: add the disk-journal rung under --max-patch-journal-bytes` | I3, I4 |
| I6 | `repair: offer patching in auto/inplace and finish the prologue composition` | I2, I4, I5; **R-I2 decided and recorded before coding** |
| I7 | `cli: restate the patch mode matrix; docs(girpr): sync the contracts` (two commits if the diff splits naturally — `cli:` then `docs(girpr):`, same checkpoint) | I6 |
| I8 | `tests: pin the in-place ladder, ceilings and hybrid outcomes` | I6 |
| I9 | `docs(girpr): delete the shipped TEMP evaluations and plans` | CP-I-final + CP-JOINT go (§6) |

### I1 — Library: `plan_in_place` + segment stepper (`app/hdiffpatch`)

- **Purpose:** the D6 substrate — one shared cover parser/bounds
  implementation serving planner, stepper and (rewritten)
  `apply()`, with full structural pre-validation. No executor
  changes; `vectors.rs` untouched and green.
- **Files:** `app/hdiffpatch/src/apply.rs` (shared parser +
  stepper + `apply()` rewrite), `app/hdiffpatch/src/plan.rs`
  (new; planner), `app/hdiffpatch/src/lib.rs` (module +
  re-exports `:71-77`), `app/hdiffpatch/src/error.rs` (one new
  variant + its test-list entry `:134-152`),
  `app/hdiffpatch/tests/inplace.rs` (new). `vectors.rs` — no diff.
- **Shared parser (D6 core):**
  `read_cover_record(covers, &mut old_pos_back, header, out_pos)
  -> Result<CoverRecord, Error>` encapsulating today’s
  `:694-717` verbatim-semantics body (signed delta, copy_len,
  cover_len varints; `old_pos` bounds vs `header.old_size`;
  cover/ output overrun checks; `old_pos_back` advance with
  checked add). `apply()`, stepper and planner all call it —
  drift between them becomes impossible by construction.
  Also factor the four-section open (`:652-684` `RefCell` +
  `open_section` ×4) into one helper used by all three.
- **Stepper:**
  ```rust
  pub enum Segment {
      Literals { out_pos: u64, count: u64 },
      Cover { out_pos: u64, old_pos: u64, len: u64 },
  }
  impl<'a,'b,D: Read+Seek> SegmentStepper<'a,'b,D> {
      pub fn new(diff: &'a mut D) -> Result<(Self, Header), Error>
      pub fn next_segment(&mut self) -> Result<Option<Segment>, Error>
      pub fn copy_literals(&mut self, seg: Segment, out: &mut impl Write) -> Result<(), Error>
      pub fn add_cover(&mut self, seg: Segment, old: &mut (impl Read+Seek), out: &mut impl Write) -> Result<(), Error>
      pub fn finish(&mut self, out: &mut impl Write) -> Result<u64, Error> // tail + exactness :720-748
  }
  ```
  Semantics pinned: (i) a record is parsed **and bounds-checked
  before** its literals segment is emitted (today’s check order
  `:698-711` — hostile suites pin error identity/order);
  (ii) zero-copy produces no `Literals` segment, zero-cover
  produces no `Cover` segment but **does** advance
  `old_pos_back` and the cover index (existing zero-cover
  cursor pin); (iii) consuming a segment other than the pending
  one, consuming twice, or consuming after `finish` ⇒ new
  `Error::SegmentMismatch` (executor stringifies errors,
  `patch.rs:761` — no variant matching to break);
  (iv) `next_segment` after records exhausted returns `None`
  idempotently; `finish` runs the tail-literals copy and the
  `:727-748` exactness checks, returning `header.new_size`.
  `apply()` is rewritten as a stepper loop (segments dispatch to
  the supplied `old`/`new`), preserving every refusal point.
- **Planner:**
  ```rust
  pub struct ThreatenedInterval { pub start: u64, pub len: u64 }
  pub struct InPlacePlan {
      pub new_size: u64, pub old_size: u64,
      pub first_unsafe_cover: Option<usize>,
      pub journal_bytes: u64,
      pub intervals: Vec<ThreatenedInterval>, // merged, old-offset order
      pub intervals_complete: bool,           // false ⇒ executor must not journal (R-I1)
  }
  pub fn plan_in_place<D: Read+Seek>(diff: &mut D, slice_len: u64,
      old_size: u64, journal_cap: u64) -> Result<InPlacePlan, Error>
  ```
  Full pre-validation (D6), in order: `read_header` (magic,
  raw-only gate, checked section arithmetic `:315-366`);
  header-declared slice end (`bases`/cursor return) vs
  `slice_len` (`cursor < slice_len` ⇒ `TrailingBytes`,
  `cursor > slice_len` ⇒ `Truncated`); `old_size` param vs
  `header.old_size` (`OldSizeMismatch`); per record via the
  shared parser: Σcopy accumulation, RLE `skip(copy)`
  (`:439-474`), threatened interval
  `[old_pos, min(old_pos+cover_len, Q))` with
  `Q = out_pos_before + copy_len` when `old_pos < Q` and
  `cover_len > 0` (zero-cover vacuous-safe), `first_unsafe_cover`
  = first record index with a non-empty threatened interval;
  after the loop: output tiling + literals arithmetic in one
  check (`new_size − out_pos == literals_declared − Σcopy`,
  both subtractions guarded by the parser’s overrun checks),
  `rle.skip(tail)`, covers consumed exactly, `rle.is_exhausted()`
  (`:533-537`). Literals bytes are never read by the planner —
  arithmetic (c) is the pre-validation. Intervals merged
  (sort + coalesce overlapping/adjacent); `journal_bytes` =
  checked Σ merged lens (saturating); safe ⇔
  `first_unsafe_cover.is_none()` ⇔ `journal_bytes == 0`.
  Allocation bound per **R-I1** (§7): stop storing intervals
  past a stated bound, keep validating, set
  `intervals_complete = false` and clear the vec; executor
  treats incomplete as over-cap (A1). Planner never allocates
  from declared `cover_count` — records stream from the actual
  covers section.
- **Tests** (`tests/inplace.rs`; minimal encoder duplicated
  from `vectors.rs:37-177` subset with a keep-in-sync comment —
  factoring a shared test module would touch `vectors.rs`,
  which D6 forbids; the smallest hand-computed literal vector
  is included in both files as a cross-check):
  property — deterministic pseudo-random scripts (fixed-seed
  LCG, no new dev-dep) × chunk sizes {1, 7, 64 KiB}: planner
  safe ⇒ same-file simulated apply (buffered old, in-place
  writes) ≡ disjoint `apply()`; planner journal ⇒
  journal-emulated apply (threatened bytes snapshotted first,
  reads consult snapshot ∪ live) ≡ disjoint `apply()`.
  Edge pins: `old_i == Q_i` safe; `Q_i − 1` unsafe with exact
  interval; zero-cover at `old_i == old_size` safe and cursor
  advances; backward deltas both directions; cover-at-end with
  `len > 0` ⇒ planner `CoverOutOfBounds` pre-write;
  hostile `cover_count` ≫ actual records ⇒ `Truncated` (and
  completes — no proportional allocation); cap boundary
  `journal == cap` (complete) vs `cap + 1` (over-cap verdict);
  trailing-bytes and short-slice arithmetic errors; stepper:
  segment-stream output ≡ `apply()` on the same scripts,
  out-of-order/double consume ⇒ `SegmentMismatch`, zero-cover
  scripts tile correctly.
- **Verification:** `cargo nextest run -p girpr-hdiffpatch`
  (vectors + new suite) — vectors expectations byte-identical.
- **Checkpoint:** CP-I-mid1 (§6). Executor untouched.

### I2 — DiskPlan peak charging (D8)

- **Purpose:** PLAN/plan-out figures stop understating patch
  peaks the moment I6 makes auto/inplace candidates real.
  Behaviour-neutral while derivation is still Temp-only
  (temp-mode candidates already charge whole size; formula
  below is max-idempotent there — pin that).
- **Files:** `src/repair/scope/report.rs` (const + charging +
  tests), `src/repair/scope/limits.rs` (nothing — const lives
  in `report.rs` as `pub(crate) const PATCH_JOURNAL_CAP_BYTES:
  u64 = 64 << 20`, the DiskPlan owner; executor imports it from
  there), `src/repair/plan.rs` (three `DiskPlan::new` sites
  `:1470,1495,1630` pass the candidate rel set — derivation at
  `:1447` already ran, so the set exists for both the
  publishing pass (unfiltered plan; match by `rel`) and the
  filtered `patch_disk` pass), `src/repair/file/patch.rs`
  test helper (`:888` passes empty set).
- **Change:** `DiskPlan::new`/`from_figures` gain
  `patch_rels: &HashSet<String>`. In `from_figures`
  (`:167-192`), after mode/extra: if `patch_rels` contains the
  file’s rel **and** resolved mode is `Inplace`:
  `extra = max(extra, min(CAP, size), size if size > CAP)`
  (per-file peak components; aggregate remains
  `peak × jobs` at `:195` — formula reading per **R-I5**).
  `est_write_bytes`, mode strings, and all non-candidate rows
  unchanged. No new keys (D8).
- **Tests** (`report.rs` `from_figures` tables): candidate +
  auto-resolved in-place, small file ⇒ extra = size (journal
  bound `min(CAP,size)`); candidate large ⇒ extra = size (temp
  bound); candidate + temp-requested ⇒ unchanged size;
  non-candidate ⇒ unchanged growth figure; peak×jobs arithmetic
  on a mixed fixture; unresolved-rel candidate row stays
  `inplace/0` (existing `:153-159` rule).
- **Verification:** `cargo nextest run -p girpr scope` +
  offline patch suite (temp DiskPlan path unchanged).

### I3 — `--max-patch-journal-bytes` flag plumbing (D9/D16)

- **Purpose:** the allowance exists, is environmental, and is
  consumed by nobody yet (I5). Placed before I5 per settled
  sequencing; intermediate inertness is stated in the help text
  truthfully (“…in auto/inplace patching” describes the shipped
  end state — the window is two commits; CP-I-mid2 greps it).
- **Files:** `src/cli.rs` (field after
  `max_job_mem_budget_bytes` `:298` + help; `into_ctx` RunCtx
  literal `:663-716` sets it beside `patch_enabled` (`:691`) —
  environmental: taken from this run’s flags in **both**
  resume branches, like staging), `src/config.rs` (`RunCtx`
  field after `patch_enabled` `:279-287`, doc: environmental,
  never fingerprinted/restored, absent = 0 = no disk rung;
  **not** a `Limits` field — no preflight, does not set
  `limited=1`), `tests/fixtures/help_long.txt` (regen).
  `fingerprint_of`/`Fingerprint` untouched (D16).
- **Change:** clap `Option<u64>` named
  `--max-patch-journal-bytes <N>` (negative/non-numeric = exit 1
  by the existing u64 parser, no custom validation). No
  `requires`/`conflicts` (patch-only consumer; inert without
  `--patch`, help says so). `0` ≡ absent at the use site.
- **Tests:** cli test mod — flag parses to `RunCtx` value +
  absent ⇒ `None` (mirror RAM-budget environmental pins
  `:1774-1826`); beside `--resume` the flag comes from own
  flags and is **not** restored when absent (round-trip test
  `:2252+` environmental list gains the case);
  `CONFIG_REVISION` value unchanged (asserted via existing
  seed/revision tests passing unmodified — any revision bump
  would break them loudly).
- **Verification:** `cargo nextest run -p girpr cli` + help
  fixture test.

### I4 — Executor core: same-file RAM journal, safe, disjoint, mode-0, A1

- **Purpose:** the Path C driver, exercised by `patch.rs` unit
  tests against hand-built contexts (dispatch still Temp-only
  until I6; `#[allow(dead_code)]` remove-at-I6 on the new entry
  point, banded precedent).
- **Files:** `src/repair/file/patch.rs` (core; bulk),
  `src/repair/file/mod.rs` (doc comment on dispatch `:878-892`
  updated only if wording forces it — expected untouched until
  I6), `src/repair/file/mode.rs` (nothing).
- **Step 0 — temp-core extraction (behaviour-preserving):**
  refactor `attempt_with_slice` (`:560-700`) into
  `apply_patch_to_temp(ctx, candidate, slice: &PatchSliceSource,
  slice_file: Option<File>, source_file: Option<File>, file,
  final_path, tmp_path, writes) -> PatchOutcome` building its
  reader by slice kind internally (streaming S3’s reader
  generalisation is the starting point); `attempt_patch` calls
  it exactly as today. All temp pins green untouched.
  `CeilingWriter` gains `seek_to(&mut self, pos)` (I4’s
  segment writes seek; temp path never calls it).
  `open_and_verify_source` (`:512-552`) refactors to share
  `verify_source_on_handle(&mut File, candidate, file)`
  (size+MD5+rewind) — RO path behaviour identical; RW path
  (below) reuses it. `PatchOutcome::CeilingStop` doc widened:
  reuse for prologue/driver stop outcomes (cancelled waits,
  download-stop settle) — “run stopped”, no new variant.
- **Entry:** `attempt_patch_inplace(ctx, file_id, file,
  final_path, tmp_path, writes, slice: PatchSliceSource,
  slice_permit: Option<RamPermit>) -> PatchOutcome`.
  `slice` by value: `Memory(Arc)` ownership lets the driver
  drop the bytes physically before verify (ER-4, D4) — the
  temp branch’s map-singleton trick (streaming S4) is *not*
  reused here. Invariant: `Memory` ⇒ `slice_permit.is_some()`
  (violation ⇒ fallback internal reason; unit pin).
  Shared entry gates mirror temp (fallback counter single
  writer via existing `fallback()` `:94-98`): candidate present
  (dispatch pre-checks; driver re-checks cheaply), encryption/
  mode gates (`:252-273` wording), `slice.len() ==
  nonneg(diff_length)`, estimate gate (`:295-303`), disk-figure
  existence (`:309-320`, D7 entry gate for every branch).
- **Branch dispatch (mode 2):**
  - `resolve_patch_source` (`:454-479`) ⇒ `None` (empty old):
    disjoint-empty direct apply. Header pre-check via
    `girpr_hdiffpatch::read_header` on a fresh slice reader
    (`(new_size, old_size)` must equal `(nonneg(file.size), 0)`
    else fallback **pristine**); RW open; existing
    `apply_slice(None, …)` into seeked `CeilingWriter`;
    `set_len`, drop permit+slice, re-read verify (below),
    `Mode::Inplace` stats.
  - `Some(path)` with `path == final_path` spelling: **same-file
    path** — if target absent (`symlink_metadata` err) ⇒
    fallback before any create (source-missing; pin: no file
    created). Else RW-open once (`open_inplace`, D13 — caller
    I6 pre-routed symlink/dir to temp; driver defensive
    `resolve_mode` check ⇒ fallback), verify **through the RW
    handle** (`verify_source_on_handle`), planner (below).
  - `Some(path)`, spelling differs (rename-source): RO-open +
    verify source (existing helper); RW-open target
    (`open_inplace`, creates if absent — intended here);
    identity via `girpr_fs_identity::facts_of` on both handles
    (`session/gate.rs:187-194` precedent): both `Some` and
    unequal ⇒ **disjoint direct** (header pre-check
    `old_size == verified source len ∧ new_size ==
    nonneg(file.size)` else pristine fallback; apply
    RO→RW; set_len; verify; Inplace). Equal or either `None`/
    error ⇒ **same-file conservative (D14)**: drop RO handle,
    re-verify through RW handle, planner path (the extra RO
    read is rename-case only; measured population is 100%
    spelling-equal, eval §5).
  - Mode 0 (any source spelling): **direct** (D11) — no source
    open at all (literal needs no old data). Pre-check
    `slice.len() == nonneg(file.size)` else pristine fallback.
    RW-open (creates if absent), seek 0, generalised
    `copy_literal` (streaming S3) into `CeilingWriter`,
    `set_len(len)`, drop slice+permit, verify, Inplace stats.
    Ceiling trip ⇒ `CeilingStop` with hybrid target (D3 pin).
- **Planner invocation (same-file):** fresh slice reader
  (`SliceClip` over reopened slice file at its offset / `Cursor`
  over memory Arc) → `plan_in_place(reader, slice.len(),
  verified_old_len, PATCH_JOURNAL_CAP_BYTES)`.
  `Err(e)` ⇒ fallback, target pristine (only RO-attr clearing
  may have happened — bytes untouched; state in code comment).
- **Ladder (same-file, planner `Ok`):**
  1. `journal_bytes > CAP || !intervals_complete` ⇒ **A1**:
     `apply_patch_to_temp` (tmp_path, source = RW handle moved
     in — dropped inside before promote per `:627-650`
     Windows-rename discipline; memory slice needs no file).
     Disk gate already passed at entry (D7 whole-file figure).
     Stats `Mode::Temp` (D15).
  2. **RAM rung:** `table_bytes = intervals.len() × 24`
     (start+len+u64 offset; const in `patch.rs` with comment),
     checked mul. Rung arithmetic first (ER-6: never acquire
     what can’t admit): store slice charge = `journal +
     table`; memory slice charge = `slice_len + journal +
     table` (slice permit already held). Charge > `J_eff`
     (when `Some`) ⇒ rung 3/4 below, checked **before** any
     acquire. Fits ⇒ journal permit: store slice acquires
     `journal + table` (skip if 0 — safe slices take no
     permit); memory slice acquires `journal + table` as a
     second, fixed-order acquire (**R-I2 shape A**, §7 — the
     shape I4 implements; if the I6 checkpoint chooses shape B
     instead, only this arm + I6’s prologue change, to
     `release_to(actual)` on a pre-charge).
     `Cancelled` (either acquire) ⇒ `CeilingStop` (pre-write;
     target pristine).
  3. (I5 disk rung inserts here.)
  4. Else ⇒ chunk fallback (debug log: journal/charge/`J_eff`/
     allowance; **never A1** — pin: no `.tmp` created).
  - Journal copy (RAM): `Vec::try_reserve_exact(journal_bytes)`;
    intervals in old-offset order (planner returns merged
    sorted): seek RW handle, read exactly `len` (8 KiB pieces,
    `extend_from_slice` — capacity pre-reserved, no realloc),
    **before any write**. Concatenated layout; per-interval
    journal offsets = cumulative lens (the `+8` in table).
  - Apply: `JournaledReader { live: File (second RO handle on
    final_path), journal: Ram{bytes, intervals, offsets},
    old_size, pos }` (`Read+Seek`, `i128`-checked seeks like
    `SliceClip:198-215`; reads split interval/live runs,
    binary-search interval by `pos`). Open the RO handle
    **after** the RW handle (Windows sharing: read-open beside
    RW-open same process — pin with a read-only-attribute
    fixture, R-I4). Stepper loop: per segment, seek writer to
    `seg.out_pos`, consume via stepper. Errors: writer
    `tripped` ⇒ delete nothing (no tmp/journal file in RAM
    rung), `CeilingStop`, hybrid target (D3/D20); stepper/IO
    error ⇒ fallback (hybrid; chunk writers repair same run);
    journal-read IO error surfaces as `Error::Io` ⇒ fallback.
  - Finish: flush → `set_len(new_size)` **last** → drop journal
    vec, driver slice Arc, journal permit, slice permit →
    **verify**: re-read whole-file MD5 from the RW handle
    (seek 0, `md5_reader_digest_with_buf`, scratch precedent
    `:537-539`) + handle length == `new_size`, vs `file.md5`/
    `file.size`. Match ⇒ `note_write(ctx, writes,
    writer.written)` settle (target bytes only — journal
    copies never settle, I5), stats `mode = Mode::Inplace`
    (mirror temp stats `:666-690`), `record_patch_applied`.
    Mismatch ⇒ fallback (hybrid; D3).
- **Tests** (`patch.rs` unit mod; reuse `patch_ctx` `:856+` and
  encoder fixtures, new ctx variants per mode):
  safe same-file (store slice, charge 0 journal) applies
  in-place, mode stat Inplace, no `.tmp`; unsafe small-journal
  RAM applies (journal ≤ cap), target correct, journal vec
  dropped (assert via permit bytes 0 post-attempt on the
  summary gate where observable); shrinking file (`new < old`,
  tail-cover reads) correct — the `set_len`-last pin;
  growing file correct; planner-invalid slice ⇒ fallback,
  target byte-identical; over-cap ⇒ A1 (temp promote, mode
  Temp, no journal artefacts) — journal >64 MiB fixture is
  heavyweight; do the >cap A1 pin at library level in I8 with
  a patterned ~65 MiB tempdir case and keep I4’s A1 arm pinned
  by a **cap-parameterised** unit path only if a test seam
  already exists (it does not — do not invent one; I4 pins A1
  arm by code review + I8 e2e); mode-0 direct (existing +
  absent target created); mode-0 ceiling trip ⇒ `CeilingStop`,
  target hybrid (prefix of literal), no chunk fallback;
  rename-disjoint direct (distinct files); rename-spelling-
  equal-via-hardlink ⇒ same-file planner path (D14 shape:
  two paths, one inode — outcome correct either way, assert
  final bytes + no corruption); same-file absent target ⇒
  fallback, file still absent; identity-unknown unit (facts
  helper with cleared handles) ⇒ treated same-file.
- **Verification:** `cargo nextest run -p girpr patch::` +
  offline patch suite (temp path regression).
- **Checkpoint:** eyeball at CP-I-mid2 (§6): driver unreachable
  in production until I6 (`git grep attempt_patch_inplace`
  shows tests only until then).

### I5 — Disk-journal rung (D9)

- **Purpose:** ladder rung 3 — journal on disk under the
  allowance, copies charged to the write ceiling, journal-phase
  ceiling trip leaves the target pristine.
- **Files:** `src/repair/file/patch.rs` (driver rung +
  `JournaledReader::Disk` + journal file helpers),
  `src/repair/jobs.rs` (`FileCtx.max_patch_journal_bytes` field
  + `build_unit_ctx` threading from `RunCtx` — the I3 field
  reaches the driver here), `FileCtx` literal sites get the new
  field (`None` defaults; grep `FileCtx {`).
- **Change:**
  - Insert rung 3 between RAM-too-big and chunk fallback:
    `allowance = ctx.max_patch_journal_bytes.unwrap_or(0)`;
    `allowance >= journal_bytes` (and journal > 0 — journal 0
    is RAM rung charge slice+table, never disk) ⇒ disk rung.
    `allowance < journal_bytes` (incl. absent/0) ⇒ chunk (pin:
    no journal file, no `.tmp`).
  - RAM charge on disk rung: table only. Store: acquire
    `table_bytes` permit (skip if 0; `Cancelled ⇒ CeilingStop`).
    Memory: slice permit held + journal-permit-for-table per
    R-I2 shape (fixed-order second acquire).
  - Journal file: `final_path` + `".patch-journal"` (OsString
    push beside the `.tmp` construction `mod.rs:874-876`),
    `OpenOptions read+write, create, truncate` (D17
    overwrite-next-attempt). Copy intervals sequentially
    through a `CeilingWriter` over the journal handle —
    reserves live write-ceiling per piece (`reserve_write`),
    **never** `note_write`-settles (sibling bytes, deleted at
    outcome; the ceiling charge is the point — D9). Trip
    during copy ⇒ delete journal (best-effort), `CeilingStop`,
    **target pristine** (no segment written yet — pin bytes).
    Flush+sync journal before apply (reads must see copies).
  - `JournaledReader::Disk { file: File (try_clone of journal
    handle), intervals, offsets }`: interval reads seek+read
    at journal offsets; live reads as I4.
  - Terminal paths: journal file deleted best-effort on
    success (after apply, before verify — bytes dead), fallback,
    and stop; orphan only on kill/power-loss (D17). Deletion
    helper mirrors `delete_patch_tmp` (`:104-112`).
  - Purge verify (in-commit grep): unknown sibling suffix is
    swept as an extra file, not keep-listed
    (`src/repair/purge.rs` keep rules) — record result; if it
    *is* kept, that is a stop-and-escalate, not a purge change
    in this commit.
- **Tests:** disk rung applies end-to-end (unit: ctx allowance
  = journal, `J_eff` below RAM charge) — final bytes correct,
  journal file absent after, mode Inplace, write-ceiling live
  figure includes journal bytes (assert via summary meter in
  unit ctx); allowance = journal−1 ⇒ chunk fallback, no
  journal file created; allowance huge + journal > CAP ⇒
  still A1 (rung order pin — needs the I8 heavyweight pattern
  or arm-level unit via planner-injected… CAP is a const: pin
  rung order in I8’s >64 MiB e2e, note here); journaling
  ceiling trip (tiny `--max-write-bytes`… unit ctx summary
  limit): `CeilingStop`, target byte-identical (pristine pin),
  journal deleted; apply-phase ceiling trip (limit trips only
  mid-apply): hybrid target pin (≠ old, ≠ new, length ==
  old len pre-`set_len`).
- **Verification:** `cargo nextest run -p girpr patch::`.

### I6 — Derivation/dispatch relax + prologue composition (wiring live)

- **Purpose:** auto/inplace patch; temp unchanged (D2); discard
  never (D12); memory-slice aggregate composition settled
  (R-I2) and implemented. First commit where I4/I5 run in
  production.
- **Blocked by:** I2, I4, I5, and **R-I2 decision recorded in
  the commit body before coding** (§7).
- **Files:** `src/repair/plan.rs` (derivation mode conjunct +
  warning + doc `:985-991`), `src/repair/execute.rs` (re-guard
  removal `fetch_patch_bundles`), `src/repair/file/mod.rs`
  (dispatch restructure `:878-917` + doc), `src/repair/file/
  patch.rs` (prologue composition for the in-place branch;
  remove I4’s `allow(dead_code)`), `src/repair/jobs.rs`
  (nothing new expected), `tests/repair_offline.rs` (inverts).
- **Change:**
  1. **Derivation:** replace the Temp conjunct (`plan.rs:1075`,
    as left by streaming S4) with a Discard refusal: modes
    auto/inplace/temp derive; `discard` ⇒ warn once (build-on-
    offer discipline `:1046-1052` unchanged — mode check stays
    after the silent early returns) “patching never runs with
    --repair-mode discard …”. Encryption/compression/build
    gates, poison grouping, trust-filter ordering untouched.
  2. **Execute re-guard:** `fetch_patch_bundles` serves all
     deriving modes; store branch (run-level DEC-02 from
     streaming) and memory-descriptor branch unchanged apart
     from the mode condition.
  3. **Dispatch** (`mod.rs:893-917` restructured):
     gate = `!dry_run ∧ repair_mode != Discard ∧ candidate ∧
     !target_already_correct`. Branch on
     `resolve_mode(ctx.repair_mode, &final_path)`:
     - `Mode::Temp` (explicit temp, or auto/inplace with
       symlink/dir target — D13 pre-check happens *here*, via
       the same `symlink_metadata` probe `resolve_mode` makes,
       before any `open_inplace`): streaming S4 temp dispatch
       verbatim (prologue memory fetch, slice permit,
       `attempt_patch`, temp sibling). D2 pin: explicit temp +
       unsafe slice still temp-patches, journal file never
       appears.
     - `Mode::Inplace`: prologue composition (R-I2 shape):
       store `File` slice ⇒ pass through, `slice_permit=None`
       (driver plans pre-permit over the file slice — planner
       reads only the covers section + RLE positionally,
       D18 cost accepted). Memory: descriptor + latch +
       reserve/settle as streaming, permit per R-I2, fetch,
       then `attempt_patch_inplace(..., slice=Memory{bytes},
       slice_permit)` **by value**. Outcome mapping identical
       (`Applied⇒Repaired`, `CeilingStop⇒Stopped`,
       `Fallback⇒` chunk writers — including driver fallbacks
       after hybrid writes: chunk writers re-scan and repair,
       D3).
  4. **Diagnostics:** exactly one `patch_applied` per applied
     file (any branch), one `patch_fallbacks` per declined
     attempt (single writer `fallback()`), `Mode` stats per
     D15. No new counters.
- **Tests (offline inversions/additions):** split
  `patch_flag_on_wrong_mode_warns_once_and_chunks`: auto +
  inplace cells now patch in place (fixture slice from
  `patch_case_fixture` `tests/repair_offline.rs:1561-1582` is
  one full-file cover at old_pos 0 with copy 0 ⇒ `Q=0`,
  `old_i=0 ≥ Q` ⇒ **safe** — journal 0; assert applied=1,
  chunk hits empty, files_inplace=1, no `.tmp`, no warn);
  discard cell: warns once (new wording), chunk route,
  applied=0. `patch_wrong_mode_warns_only_when_on_offer`:
  auto-on-offer cell inverts to silent+patched; discard-on-
  offer warns; check-only/`--stage-only` silent cells
  unchanged. Temp-unchanged pin: explicit temp + unsafe
  fixture slice (new small encoder case: cover at old_pos 0,
  copy_len > 0 ⇒ threatened) ⇒ temp patch, `.tmp` promoted,
  **no `.patch-journal` file**, mode Temp count. Store+auto
  pin: with staging, auto run patches via store slice
  (`bundle_range_hits` empty — DEC-02 across modes).
- **Verification:** full gate at CP-I-mid2 (§6).

### I7 — Operator wording + living contracts (D19/D20)

- **Purpose:** every operator-visible sentence matches the
  shipped matrix. (Flag help shipped in I3; this commit does
  the `--patch`/mode-matrix text and the contracts.)
- **Files:** `src/cli.rs` (`--patch` doc `:376-388` rewrite;
  `--repair-mode` doc `:300-308` gains one patch sentence),
  `tests/fixtures/help_long.txt` (regen),
  `README.md` (`--patch` row `:107`, journal flag row after
  `--max-job-mem-budget-bytes` `:100`, *Patch bundles* prose
  `:326-327,382-393`, write-modes section if it names the
  patch restriction — grep in-commit),
  `docs/girpr/machine-contracts.md`,
  `docs/girpr/scope-limitations.md`,
  `docs/girpr/repair-chunk-spec.md` (verify; expected one
  clarifying clause at `:576-577` — hdiff patching is opt-in
  patch-executor scope, chunk repair itself stays
  chunk-verification — tiers table untouched), `docs/girpr/repair-flow.md` (add the patch
  branch to the executor flow only if the section structure
  has a natural home — grep showed none today; expected:
  one paragraph or recorded null), `docs/girpr/fast-resume.md`
  (environmental list `:117-124` gains
  `--max-patch-journal-bytes`; `CONFIG_REVISION` paragraph
  `:80-90` gains “unchanged by patch journaling/streaming”
  only if the list edit touches it — verify-only otherwise).
- **Change (machine-contracts *Patch executor*):** eligibility
  — mode matrix (temp⇒temp-patch always; auto/inplace⇒Path C
  ladder; discard⇒never; staging run-level store/memory from
  streaming carried forward verbatim) + warning discipline
  restated; fetch section — memory sub-path already there from
  streaming S6: add “in auto/inplace the same memory slice (or
  store clip) feeds the planner”; per-file gates — branch
  table (mode0 direct / disjoint direct / same-file ladder /
  A1 temp) with identity rule (D14), `open_inplace` one-handle
  rule (D13), planner pre-validation scope (D6, one sentence),
  `set_len`-last + re-read verify + permit-before-verify (D4);
  ceilings (D20) — per branch: temp trip pristine+stop;
  journal-phase trip pristine+stop; apply-phase trip
  hybrid+stop (`SUMMARY stopped=` names the ceiling, file is
  next-run-repairable, `config.ini` not bumped on stop);
  publish/renames — in-place branches rename nothing, journal
  suffix + D17 orphan rule, A1 branch renames as today;
  reporting — `Mode::Inplace`/`Mode::Temp` counting, no new
  keys (D15). Simplifications: delete/rewrite the “in-place
  patching — nobody” (`:809-810`), whole-bundle-only
  (`:816-822` as left by streaming S6), and in-memory-deferred
  (`:835-844`) bullets to shipped truth or striking them.
  `scope-limitations.md`: RAM paragraph gains patch charges
  (slice; journal+table as the in-place rung charge; peak key
  semantics unchanged) and a short allowance paragraph
  (`--max-patch-journal-bytes`: patch-only, absent=0, does
  **not** set `limited=1`, never fingerprinted — D9/D16).
- **Verification:** full gate; grep gate at CP-I-final (§6).

### I8 — Prove-it matrix (ladder, ceilings, hybrids)

- **Purpose:** boundary/ceiling/concurrency pins too broad for
  the wiring commits. Relations asserted, not timings.
- **Files:** `tests/repair_offline.rs`, `tests/repair_machinery.rs`,
  `src/repair/file/patch.rs` tests (only pins that fit the unit
  ctx better than e2e).
- **Pins:**
  - Ladder matrix (auto, store slice, table-driven):
    safe ⇒ in-place no journal artefacts; unsafe journal≤cap +
    fits `J_eff` ⇒ RAM in-place; unsafe + over `J_eff` + no
    allowance ⇒ chunk (no `.tmp`, no journal, chunk hits >0);
    same + allowance ≥ journal ⇒ disk in-place (journal gone
    after, mode Inplace); allowance = journal−1 ⇒ chunk;
    journal > 64 MiB (patterned ~65 MiB old/new tempdir
    fixture, one heavyweight test) ⇒ A1 temp (`.tmp` promoted,
    mode Temp, allowance irrelevant — also pin allowance-huge
    still A1: only-trigger rule).
  - Ceilings: journaling trip ⇒ pristine + `stopped=
    --max-write-bytes` exit 5; apply-phase trip ⇒ hybrid
    (assert target length == old length, bytes ≠ old, ≠ new) +
    stop; mode-0 trip ⇒ hybrid stop (from I4 unit, e2e mirror
    optional); temp-branch trip unchanged (existing pin).
  - Verify-mismatch fallback: slice bytes valid-framed but
    wrong (store blob mutated post-plan via scripted bundle
    bytes) ⇒ same-file apply produces wrong output ⇒ re-read
    verify fails ⇒ chunk writers repair in-run; final file
    correct, fallbacks=1, chunk hits >0.
  - Identity/mode edges e2e: rename-source disjoint (source
    file distinct, target absent ⇒ created correct, source
    bytes intact); rename spelling-equal hardlink ⇒ correct
    final bytes; symlink target in auto ⇒ temp branch (assert
    promoted new bytes + mode Temp; pin the observed link
    semantics — rename replaces the link — with a comment);
    read-only-attribute target ⇒ cleared + in-place (mode.rs
    precedent fixture style).
  - Concurrency bound: `--jobs 2`, G between one and two RAM
    charges, two unsafe slices ⇒ both in-place eventually,
    `peak_mem_budget_bytes ≤ G` (bounds only).
  - Resume interaction: `--fast-resume` run with in-place
    patch, then `--resume` with different
    `--max-patch-journal-bytes` ⇒ accepted (environmental),
    record round-trips (extends I3 unit pin to e2e once).
- **Verification:** full gate at CP-I-final.

### I9 — Close-out bookkeeping

- **Files:** delete `docs/girpr/TEMP-hdiffpatch-inplace-evaluation.md`,
  `docs/girpr/TEMP-hdiffpatch-inplace-implementation-plan.md`
  (streaming plan already deleted at its S8; streaming
  evaluation banner from S8 now deleted too:
  `docs/girpr/TEMP-bundle-streaming-evaluation.md`).
- **Change:** none else. Joint-checkpoint answers (§6 CP-JOINT:
  R-I2 final shape, R-I3/R-I8 revisit scheduling decision)
  recorded in this commit’s body.
- **Verification:** full gate re-run (docs-only; fixture is
  code-adjacent by precedent).

## 6. Review checkpoints

Full gate = `cargo nextest run --workspace`,
`cargo clippy --all-targets --workspace`, `cargo fmt --check`,
help fixture test
(`cargo nextest run -p girpr --test cli_contract help_output_matches_the_expected_render`).

### CP-I-mid1 — after I1 (library substrate)

- **Must be green:** full gate; `girpr-hdiffpatch` suite
  (vectors byte-identical expectations green).
- **Eyeball:** `git diff --stat` for I1 — `vectors.rs` absent;
  `apply()` behaviour diffs limited to the stepper rewrite
  (vectors green is the proof); `Cargo.toml` gains no
  production deps. Streaming S-hashes recorded in the
  checkpoint note (precondition evidence).
- **Go:** property suite green at all three chunk sizes;
  refusal-variant identity on hostile vectors unchanged.
- **No-go:** any `vectors.rs` edit needed to make the refactor
  pass (stop — the refactor, not the vectors, is wrong);
  planner allocating ∝ declared `cover_count` in any pin.
- **Rollback:** revert I1 (library-only; nothing consumes it).

### CP-I-mid2 — after I6 (feature live)

- **Must be green:** full gate; I6 inversions; temp-branch
  suite byte-identical outcomes (D2); streaming suite
  (`repair_offline patch` incl. S4/S7 pins) green in auto via
  store path.
- **Eyeball:** (i) `git grep -n "requires --repair-mode temp"
  -- src` empty; discard warning present exactly once;
  (ii) R-I2 decision + deadlock/peak argument in I6 commit
  body; (iii) `attempt_patch_inplace` reachable only via the
  `resolve_mode == Inplace` dispatch arm; `allow(dead_code)`
  from I4 gone; (iv) explicit temp run never creates
  `.patch-journal` (pin green); (v) no new SUMMARY/PLAN keys
  in any S4-style key-set comparison.
- **Known-stale (not failure):** help/contracts/journal-flag
  prose (I7 queue).
- **No-go:** temp-mode behaviour change; second fallback
  counter; journal file under explicit temp; permit acquired
  post-mutation anywhere in the new driver (grep the acquire
  sites — all precede journal copy).
- **Rollback:** revert I6 (dispatch/derivation) → feature
  unreachable again, I4/I5 driver inert; then I5, I4, I3, I2,
  I1 independently in reverse.

### CP-I-final — after I8 (before I9)

- **Must be green:** full gate; I8 matrix all cells.
- **Grep gate:** living texts: `git grep -n "never patch" --
  README.md docs/girpr/machine-contracts.md src/cli.rs`
  eyeballed (only discard-scoped sentences survive);
  `git grep -n "In-place.*nobody\|in-place patching are
  deferred\|slices are never fetched" -- docs/girpr/machine-contracts.md`
  empty; `CONFIG_REVISION` diff empty across the whole range
  (`git log -p` scoped check or diff against CP-I-mid1 base).
- **Eyeball:** ladder matrix relations (peak ≤ G; journal ≤
  cap on RAM/disk rungs; A1 only over cap); hybrid pins show
  length==old pre-`set_len` on apply trips.
- **Go:** all cells; grep clean.
- **Rollback:** per-commit reverse (I8 tests → I7 docs →
  I6 …). Docs-only reverts after I6 reintroduce lying docs —
  feature rollback is the range.

### CP-JOINT — after I8, before I9 (both features landed)

- **Must be green:** full gate **plus** streaming-specific
  reruns explicitly named: `cargo nextest run -p girpr --test
  repair_offline patch` (store-preference zero-Range pin,
  latch pin, S7 bounds) and `cargo nextest run -p girpr-fetch`
  (S2 suite) — joint regressions hide at the seams (dispatch
  restructure, descriptor branch, shared `FileCtx`).
- **Checkpoint questions (answer in I9 commit body; scheduling
  decisions, not silent drops):**
  1. **R-I8 shared-J optimisation:** does the simultaneous-sum
     charge (slice + journal + table) bind admissions in any
     measurable fixture? If yes, scope the follow-up
     (streaming-to-patcher with discard, where slice bytes
     cease to be wholly resident while the journal peaks) as
     its own evaluation — **not** started here.
  2. **R-I3 journal release floors:** paged RAM journal +
     planner last-use floors (release per cover, banded-floor
     analogue) — worth it at measured journal sizes, or is
     hold-to-apply-end the settled v1? Record outcome.
  3. **R-I2 final shape sanity:** reported
     `peak_mem_budget_bytes` on memory+RAM-journal fixtures
     matches the chosen shape’s accounting (two-permit actual
     aggregate vs pre-charge bound) — eyeball one fixture
     number against the hand sum.
- **Go:** joint suite green; three answers recorded.
- **No-go:** any streaming pin weakened to pass (stop —
  reconcile at the seam, don’t tune fixtures);
  `vectors.rs`/`CONFIG_REVISION` diffs anywhere in the joint
  range.
- **Rollback:** see §8 joint statement.

## 7. Risks / unknowns — OPEN-IN-PLAN (resolve at the named checkpoint)

- **R-I1 Planner pre-permit allocation bound.** *Blocks I1
  finalisation.* The planner runs before any permit (journal
  size is the charge input — D18), so its `Vec` is pre-permit
  allocation. Bound options: (A, recommended) store intervals
  until `intervals.len()` exceeds `journal_cap / 16` (table
  bytes ≤ journal cap), then clear + `intervals_complete =
  false`, keep validating (executor ⇒ A1: correctness-safe,
  retention loss only on pathological interval counts);
  (B) bound by `slice_len / 3 × 24` bytes (record-count bound
  from actual input). Either way the invariant to pin: planner
  allocation is a stated function of `journal_cap`/`slice_len`,
  never of declared `cover_count`, and the hostile-truncation
  pin completes in bounded time/memory. Pick at I1; CP-I-mid1
  eyeballs the pin.
- **R-I2 Aggregate permit composition (memory slice + journal).**
  *Blocks I6 coding; decision recorded in I6 commit body.*
  Streaming S4 settled slice-only sequencing for Temp (its
  R-S1). For auto/inplace the charge may be
  slice+journal+table (D9). Options:
  (A, recommended) **ordered two permits for memory slices**:
  prologue acquires slice permit (streaming shape), driver
  acquires journal/table permit after planning, always in that
  order. Deadlock argument to record: wait graph edges only
  slice→journal; journal holders never wait for slice permits;
  both acquires complete pre-mutation (cancellation still
  pre-write, target pristine). Total held = D9 aggregate
  exactly; reported peak = actual aggregate. Store slices keep
  one permit (journal only, planner first). Deviates from
  eval D9’s “one permit” wording in permit *count* for the
  memory case while preserving the settled *charge*.
  (B) **single pre-charge**: acquire
  `slice + min(CAP, old_size) + table_bound(slice)` before
  fetch (ER-6 rung-checked vs `J_eff`), `release_to(actual)`
  after planning (staged-correction shape). Costs: inflated
  admission charge + inflated reported peak during
  fetch+plan; table bound must be derived pre-plan
  (`slice_len/3 × 24` saturating). If (A) is rejected at the
  checkpoint, (B) is specified enough to implement by changing
  only I6’s prologue + I4’s ladder arm (noted there).
  Either way pins must show: peak ≤ G at jobs=2, cancelled
  second acquire ⇒ pristine target, no acquire after first
  segment write.
- **R-I3 Journal-side early release (floors).** *Scheduled,
  not in I4–I8.* v1: RAM journal + slice permits held whole
  apply, dropped (physically, then accounting) before verify
  (D4). Finer release needs a paged journal (a flat `Vec`
  cannot drop interior pages) + planner last-use-per-interval
  table + stepper cover-index callbacks — the banded
  `release_floor_after` shape (`src/repair/reuse.rs`
  `BandedPlan`, consumed at `inplace.rs:1025`). Raised as CP-JOINT question 2
  with measured journal sizes; disk journal has no permit to
  release. v1 peak statement unchanged either way (ER-5).
- **R-I4 Old-bytes read strategy during apply.** *Blocks I4
  tests.* Recommended: second read-only `File` handle for live
  ranges (`JournaledReader`) beside the RW handle — solves the
  borrow split vs `CeilingWriter` cleanly; Windows sharing
  (RO-open ∧ RW-open, same process) pinned by a
  read-only-attribute fixture. Fallback if sharing refuses:
  platform `pread` shim (`FileExt::seek_read` on Windows /
  `read_at` on Unix — `crates/fs-identity` already cfg-splits
  such calls) behind the same trait-object-free enum. Decision
  recorded by which pin passes; no third shape.
- **R-I5 DiskPlan peak formula reading.** *Blocks I2 numbers.*
  D8 text: “journal `min(cap, planned) × jobs` plus above-cap
  temp peak”. Reading A (recommended, physical simultaneity):
  per-file peak component `max(growth, min(CAP,size),
  size-if-size>CAP)`, aggregate `max × jobs` (existing
  `:195` shape) — a job holds journal **or** temp, never both.
  Reading B: aggregate = `jobs × journal_max + temp_max`
  (literal “plus”). B overstates simultaneity but is the
  plainer reading of “charges both peaks” (eval §5). I2 pins
  A; if the checkpoint prefers B, only the aggregate fold in
  `from_figures` changes (+ its table tests). Either is a
  correct *bound*; A is the tighter correct bound.
- **R-I6 Journal suffix + purge.** `.patch-journal` proposed.
  I5 verifies purge classification (extra-file sweep) in-commit;
  a keep-list hit escalates. Suffix must also not collide with
  `{path}.tmp` resume artefacts (`temp.rs:237-263` — the chunk
  temp shares `.tmp`; never reused here, D17).
- **R-I7 Stepper surface details.** Segment enum field names,
  `finish` call-once enforcement, `SegmentMismatch` naming —
  implementer detail inside I1’s pinned semantics; the
  vectors/hostile suite is the arbiter. Multi-segment
  (per-cover) vs per-record batching stays as §5 I1 specifies
  unless the borrow checker forces a shape change, which must
  keep semantics (i)–(iv).
- **R-I8 BST+INP shared-J optimisation.** *Explicit later
  task/checkpoint question (bundle eval §7).* v1 charges the
  simultaneous sum (streaming plan §7 R-S6). Scheduling: CP-JOINT
  question 1 (§6) — answered with fixture evidence after both
  consumers exist; a streaming-to-patcher variant (slice
  discarded as consumed, journal peaking meanwhile) would need
  its own evaluation if pursued. Not a blocker for I4–I8.

## 8. Close-out criteria and revert points

Close-out (CP-I-final + CP-JOINT go, I9 landed):

- Ladder matrix green incl. only-trigger A1 and never-A1 chunk
  demotion; temp mode byte-identical behaviour (D2 pins);
  discard never patches; no new SUMMARY/PLAN keys;
  `CONFIG_REVISION` untouched across S+I ranges; `vectors.rs`
  untouched; help/README/contracts grep-clean; both evaluations
  + this plan deleted (I9), streaming plan already deleted (S8).

Revert points (record task→hash at each checkpoint):

- **INP range alone (I1–I9):** revert in reverse restores
  Temp-only patching with streaming intact (derivation again
  requires temp; I6’s revert is the behaviour switch — I1–I5
  become inert library/driver code, then revert cleanly).
  I2/I3 revert independently before I6 (DiskPlan/charging and
  an inert flag are both keepable-shaped, but revert = whole
  range for a clean tree).
- **Joint revert (both features):** INP range first, then
  streaming S1–S8 (streaming plan §8). Reverting streaming
  alone after I6 does not compile (I6 consumes descriptors,
  latch, fetch API, `Memory` source) — order is mandatory,
  ranges themselves are clean.
