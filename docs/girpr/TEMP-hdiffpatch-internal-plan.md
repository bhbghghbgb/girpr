# TEMP: reframe `hdiffpatch` as internal girpr machinery — validation + plan

> **TEMP document.** This file is deleted when the reframe ships. The
> settled contracts land at that point in `crates/hdiffpatch`'s successor
> home (`app/hdiffpatch/src/lib.rs` header),
> `docs/girpr/machine-contracts.md` (*Patch executor*), and
> `docs/girpr/panic-audit.md`, as designed in §5 below. Nothing here is a
> living contract; it is the implementation plan for one task.
>
> Verified against branch `update-mode` at `765dfb85` (ahead 11, tree
> clean) on 2026-12-15. This session validated premises and designed the
> reframe only: no code changed, no builds beyond `cargo metadata`.
>
> **Amended to S1-only scope by user correction (2026-12-15).** The
> examples above (in-place patching, bundle streaming/in-memory
> bundles, lazy/fetch-on-demand/drop sections) are future
> optimizations this reframe must not preclude — not work for this
> task. Sections 3–7 below are replaced by the descoped record; the
> premise validation (§2) stands as history. This file is still
> deleted when S1 ships (§5 commit 4).

## 1. Direction (coordinator)

Reframe the `hdiffpatch` crate as internal girpr machinery, not a
separate library. Library-facade framing blocks girpr-specific
optimizations (in-place patching; bundle streaming instead of writing
the bundle to disk first — keep in memory, possibly a complex
multi-section input API instead of simple `Read + Seek`, allowing
sections or parts of them to be dropped preemptively during patching or
fetched only when required). The reframe must allow exposing internal
machinery, adding internal APIs and girpr optimizations. No library
facade needs preserving; changing or adding API is not discouraged.

Coordinator rulings binding scope, **as corrected**: ladder **S1 only**
(§4) — placement/docs reframe plus visibility-only exposure of the
existing internals; executor behaviour, eligibility gates (`--patch`,
explicit `temp`, staging-dir), `apply()` semantics, and error
precedence unchanged; S2, S3, and S4 all deferred as future
optimizations needing their own evaluation/selection; package/lib
names kept; library stays std-only and dependency-free; MIT sisong
attribution retained; `tests/vectors.rs` byte-identical (moved with
the crate) as the regression pin; no operator-facing change.

## 2. Premise validation (V1–V7)

Citations are by file + symbol (repo rule, `docs/README.md` *Citing
code*). Verdicts: **PASS** = premise holds as stated; **PARTIAL** =
holds with a correction that changes costing or design.

| # | Verdict | Evidence |
|---|---|---|
| V1 Library-facade constraints | **PASS** | `crates/hdiffpatch/src/lib.rs` header: standalone framing ("knows nothing about where a slice came from: no manifests, no bundles, no files, no checksums"), a three-stream stream contract, a panic-free-on-hostile-input guarantee, and a promise that a future decompressor becomes "a cargo feature … with no public signature change" behind the private section factory. `apply` in `crates/hdiffpatch/src/apply.rs` is `apply<R: Read + Seek, D: Read + Seek, W: Write>(old, diff, new)`. Private today: `Header` struct, `read_header`/`read_magic`/`read_compress_type`, `SectionReader` struct, `open_section` factory, `RleDecoder` + `PendingRun`, section constants `SECTION_*`/`SECTION_COUNT`, `MAGIC` const. Varint readers are `pub(crate)` (`read_with_tag`, `read_plain`, `read_signed`, `read_rle_run`, `RleRun`). Public surface is exactly three items, re-exported in `lib.rs`: `apply`, `Error`, `is_hdiff13_slice_prefix`. The crate `Cargo.toml` is dependency-free (empty `[dependencies]`), `license = "MIT"`. |
| V2 Executor consumption surface | **PARTIAL** (correction below) | Whole-tree grep for `girpr_hdiffpatch`: the only production consumer is `src/repair/file/patch.rs` — `is_hdiff13_slice_prefix` in `attempt_with_slice` (mode-2 magic gate) and `apply` ×2 in `apply_slice` (source handle / empty `Cursor`). Root `Cargo.toml` is the only path dependency (`girpr-hdiffpatch = { path = "crates/hdiffpatch" }`); no other crate depends on it (also `cargo metadata`: sole dependent is the root package). **Correction:** the executor does *not* match `Error` variants — `apply_slice` maps any error to a fallback string via `Display` (`"hdiffpatch refused the slice: {e}"`). Variant-matching freedom is therefore total: no executor code pins variant spelling. The `Read + Seek` diff requirement forces the file design at exactly these sites: `PatchSliceSource { file, offset, length }` in `src/repair/file/mod.rs` (consumed via `FileCtx::patch_slices`, built by `cut_patch_slices` in `src/repair/execute.rs`), the executor's `File::open(&slice.file)` + whole-file stat/MD5 in `attempt_patch` (`src/repair/file/patch.rs`), and `SliceClip` (seekable, slice-relative) constructed in `attempt_with_slice` and handed to `apply_slice`. |
| V3 In-place blockers | **PASS** | Patching always writes a `{path}.tmp` sibling and promotes: `attempt_with_slice` creates the temp (`OpenOptions` read+write+truncate on `tmp_path`), writes through `CeilingWriter`, then `promote_tmp` in `src/repair/file/temp.rs` (length+MD5 gate, then `rename` over the target). Dispatch requires explicit temp: `repair_one_file` in `src/repair/file/mod.rs` re-checks `ctx.repair_mode == RepairMode::Temp` before `attempt_patch`; derivation in `derive_patch_candidates` (`src/repair/plan.rs`) returns empty with a warn for any non-`Temp` mode; `fetch_patch_bundles` (`src/repair/execute.rs`) re-guards `repair_mode != Temp`. Library `apply` takes three disjoint streams with no same-file or segment-planning capability; `add_cover` in `apply.rs` seeks `old` per cover. Nuance: a caller *could* today pass two handles to the same file as `old`/`new` — the library would interleave seek-read/write with no safety check and silently corrupt an unsafe slice. That is precisely what a planner must make impossible-by-construction for any future in-place caller. What in-place needs: (i) same-file read/write cursor discipline (seek before every chunk read/write; chunk = read into bounded buffer, then write); (ii) a read-before-overwrite safety condition over covers (formalized in §3.4); (iii) final `set_len(new_size)` since new ≠ old length in general. If the target MD5 gate then fails, the verified source is already destroyed (when source == target). Recovery exists: `promote_tmp` refusal → `PatchOutcome::Fallback` → `repair_one_file` falls through to the chunk writers, which rewrite the file from downloaded chunks — the network cost is real but bounded by the normal chunk path. Worse case: a write-ceiling trip mid-in-place is a run **stop** (`CeilingStop`), not a fallback, so today’s “temp deleted, target untouched” guarantee would not hold in-place; an S4 design must own that (own requirement, §6). |
| V4 Bundle-streaming blockers | **PARTIAL** (nuance below) | Bundles download whole into the staging store before the unit window: `execute_phase` in `src/repair/execute.rs` calls `fetch_patch_bundles` pre-window; its miss path streams the whole declared bundle into a shard `ClaimedTemp`, gates size+MD5, `store.publish(...)`, then `cut_patch_slices` cuts `PatchSliceSource { file: blob_path, offset, length }` per rel. `PatchSliceSource` is file-backed (`file: PathBuf, offset, length`). `SliceClip` is a seekable file clip over one `File`. In the library, all four sections share **one** seekable diff stream through `RefCell<&mut D>` (`SectionReader.src` + `shared` in `apply`). Blockers per capability: multi-section/offline split sources — `apply`’s single `D: Read + Seek` plus `SectionReader<'a,'b,D>` lifetimes tied to the shared borrow give no per-section factory hook; per-section range fetching — same, plus no section-boundary signalling (a byte-level `Read+Seek` range fetcher is *conceivable* but the API cannot express “open/drop/fetch this section”, cannot drop the literals section preemptively, and forces slice framing (`length` check) before any read). **Nuance:** a whole-slice in-memory source works at library level today (`Cursor` in the `apply` doctest and in `vectors.rs`); what is impossible through the current API is split/per-section sources and any drop/fetch-when-required behaviour. The executor additionally cannot supply memory sources at all because `PatchSliceSource` is file-shaped. |
| V5 Fetch-when-required / drop-early | **PARTIAL** (cost today is nil; structure confirmed) | All four section readers are opened before the output loop: four `open_section` factory calls in `apply` precede the cover loop, though reads are lazy (`SectionReader::read` seeks/reads on demand; `RleDecoder::load_next_run` loads runs lazily via `skip`/`add`). An early failure (first cover `CoverOutOfBounds`, or the executor’s ceiling trip inside `CeilingWriter::write`) still “opens” every section. Correction on impact: today’s factory performs **no I/O** — it constructs a struct and applies the raw-only gate — so the wasted cost of upfront opening is currently zero. Laziness only becomes valuable once the factory opens files/ranges (S2), where upfront opening would fetch sections that a first-cover refusal never reads. The design in §3.3 therefore specifies lazy-open semantics as a contract, not just a refactor. |
| V6 Placement precedents | **PASS** (plus one gap) | `crates/` vs `app/`: `docs/girpr/development.md` entry-point rows consistently describe `crates/*` leaves as *shared* across programs (`crates/log` “shared log policy”, `crates/proto` “shared Sophon protobuf wire types”, `crates/digest`, `crates/cli`) and `app/*` leaves as girpr-only acyclic leaves the facade depends on directly (`app/staging`, `app/repair-plan`, `app/chunk-verify`, `app/dispatch`, `app/fast-resume`). Precedent commit `8ddd15cf` (“Move six girpr repair leaves into the app subtree”) relocated girpr-only leaves `crates→app`. Leaf shape (`app/staging/Cargo.toml`, `app/repair-plan/Cargo.toml`): `version.workspace`, `[lib] name/path`, `[lints] workspace = true`, path deps with `../../crates/...` / `../...` spellings, `lib.rs` header as the documentation home. Sole dependent of `girpr-hdiffpatch` is the root girpr package (V2) ⇒ girpr-only by the repo’s own rule. Docs rule: `docs/README.md` — “Library crates have no README. A library crate's `lib.rs` header and its `Cargo.toml` description are its documentation” (restated in *Crate documentation*); this holds for internal crates too. Owners today: `machine-contracts.md` *Patch executor* calls the applier “the standalone `crates/hdiffpatch` crate … stream-in/stream-out with no girpr types … behind its private section-factory seam”; `panic-audit.md` has a pointer row for `crates/hdiffpatch/src/**` (“Guarded by the crate guarantee”) plus rows for `SectionReader::read`, RLE buffer slices, and section indexing. **Gap:** `development.md`’s entry-point table has *no* `hdiffpatch` row today — the move commit should add one. |
| V7 Test structure | **PASS** | `crates/hdiffpatch/tests/vectors.rs`: 28 public-API tests (`use girpr_hdiffpatch::{Error, apply}`) — hand-computed literals, a test-only reference encoder, three `hdiffz` v4.12.2 oracle vectors round-tripped through `hpatchz`, the hostile suite (every proper prefix, bad magic, compress bounds, varint overflow/EOF, section-size mismatches, cover bounds, output overrun, RLE malformations, trailing bytes, huge declared sizes), plus an ignored throughput case. Unit tests: `varint.rs` (8), `lib.rs` (1, magic prefix), `error.rs` (1, variant rendering/source). Under **(a) directory move** `crates→app` with package/lib names kept: imports, `-p girpr-hdiffpatch` gates, and test code are untouched; only path comments move (§5). Under **(b) merge into the girpr binary**: `vectors.rs` must become an explicit `[[test]]` root in the root `Cargo.toml` (`autotests = false`), imports repoint to girpr-internal paths, the public-API-only pin of the hostile suite is lost (internal modules become reachable), every hdiffpatch edit relinks the facade’s test binaries, and the `-p girpr-hdiffpatch` fast gate disappears. (b) buys the weakest visibility control at the highest iteration cost — rejected in §3.1. |

## 3. Design — descoped by user correction

> **Scope correction (2026-12-15, after the validation above).** The user
> clarified that the examples behind this reframe — in-place patching,
> bundle streaming / in-memory bundles, and lazy / fetch-on-demand /
> drop-early sections — are **future optimizations** this reframing must
> not preclude. They are not to be implemented now; each needs further
> evaluation and selection first, and the internal API may be redesigned
> again at that time. Everything below that was designed for them is
> therefore a **record of a descoped design**, not a shipped or scheduled
> API. No code or shipped docs may claim it exists.

What shipped (S1, §5): placement at `app/hdiffpatch` with package/lib
names kept, the internal-machinery docs reframe, and visibility-only
exposure of the existing internals (§3.2, reduced to `pub` on what
already exists). The sketch-level designs that were prepared and are
**descoped unbuilt** were:

- **Multi-section source (designed, not built).** A reopenable
  per-section source trait with lazy opening (header at construction,
  covers on first pull, RLE/literals on first demand), a counting
  header reader to learn relative section bases without a seek, an
  `apply_sections` core, and `apply()` reimplemented as a
  single-stream adapter over it. The executor migration that would
  have consumed it (a `SectionSource` impl for `PatchSliceSource`,
  mode-2 via the core, mode-0 keeping `SliceClip`) is likewise
  descoped: the executor is untouched by this task.
- **Segment stepper and in-place planner (designed, not built).** A
  streaming `SegmentStepper` yielding literal/cover segments over the
  same source trait, and a pure-arithmetic `plan_in_place` verdict
  (`old_i >= out_before_i + copy_i` per cover, with the copyLength
  trap, zero-length vacuity, and backward deltas as designed). No
  stepper, planner, or in-memory split-source test was built.

## 4. Adoption ladder — S1 shipped; S2, S3, S4 deferred

- **S1 — placement + docs reframe + visibility-only exposure; executor
  unchanged. SHIPPED by this task.** `git mv crates/hdiffpatch
  app/hdiffpatch`; workspace member + root path dep repointed;
  `lib.rs` header rewritten (internal machinery, no stability promise,
  `pub` = workspace-internal convention, MIT sisong attribution
  retained, panic-free guarantee retained as an internal invariant);
  `Cargo.toml` description updated; existing types/functions made
  `pub` additively (no signature changes, no new types); the missing
  `development.md` entry-point row added. The executor still calls
  `apply()` through `SliceClip` exactly as before.
- **S2 — multi-section source API + executor migration. DESCOPED**
  (was: `SectionSource` trait, counting header, `apply_sections`,
  `apply()` as adapter, `vectors.rs` unchanged as the pin, executor
  mode-2 migrating off `SliceClip`+`apply` with all gates untouched).
  Deferred with the other future optimizations below; re-evaluate when
  an actual consumer (bundle streaming) is selected.
- **S3 — stepper/planner library APIs + tests. DESCOPED** (was:
  `SegmentStepper`, `plan_in_place`, vectors-through-stepper and
  planner boundary tests, in-memory `Cursor`-sections source).
  Deferred with in-place patching below.
- **S4 — in-place executor and bundle streaming. OUT, as before, and
  now explicitly deferred follow-ups needing their own evaluation:**
  in-place patching (planner-gated same-file discipline, `set_len`,
  relaxing the explicit-`temp` requirement); network-range or
  in-memory executor bundle streaming (relaxing the staging-dir
  requirement, per-section fetch); lazy / fetch-on-demand /
  drop-early sections generally. None is precluded by S1 — the
  machinery is `pub` workspace-internally — and the internal API may
  be redesigned again when one is selected. None of S2–S4 is claimed
  by any shipped doc as existing behaviour.

## 5. Commits (as executed, reduced scope)

1. **`refactor(hdiffpatch): move crate crates to app and reframe docs`**
   — `git mv`; root `Cargo.toml` member + path dep; moved crate's
   `Cargo.toml` description; `lib.rs` header rewrite; path sweep in
   `panic-audit.md`, `machine-contracts.md` (interim applier wording),
   `tests/repair_offline.rs` comment, and the one
   `TEMP-update-predownload-findings.md` mention (updated, not frozen:
   that file is a living record); `development.md` gains the missing
   `app/hdiffpatch` row. Gates: crate nextest, crate clippy, girpr lib
   patch filter — green.
2. **`docs(girpr): amend internalization plan to S1-only scope`** —
   this amendment. Committed alone.
3. **`feat(hdiffpatch): expose existing internals (visibility only)`**
   — additive `pub` on the existing `Header` + fields, `read_header`,
   `SectionReader` + its existing methods, the `open_section` factory,
   `RleDecoder` + its existing methods, the `SECTION_*` constants,
   `MAGIC`, and the varint readers widened from `pub(crate)` to `pub`,
   with re-exports in `lib.rs`. No signature changes, no new types.
   Gates as (1).
4. **`docs(girpr): settle hdiffpatch internal contracts`** — final
   shipped contract language only: `machine-contracts.md` *Patch
   executor* applier-ownership paragraph (the executor owns
   eligibility, gates, ceilings, publish; the internal crate owns
   slice mechanics; no section-source seam is claimed as shipped) and
   simplifications restated accordingly; `panic-audit.md` pointer row
   retargeted; `development.md` row final wording; delete this TEMP
   file. `README.md` (operator manual) is unaffected — no operator
   behaviour, flag, or output changes. Gates (workspace): clippy
   all-targets `-D warnings`, check `--lib --bins --all-features`,
   nextest workspace, `cargo fmt --check`, target-copies cleanup.

## 6. Non-goals / deferred register

- Multi-section inputs, lazy/fetch-on-demand/drop-early sections,
  in-memory or network-range bundle streaming, in-place patching —
  all deferred future optimizations (§4); each needs its own
  evaluation/selection, and the internal API may be redesigned then.
  Nothing in S1's visibility-only exposure is a promise that these
  shapes are already the right ones.
- Compressed sections / decompressor features, new formats
  (SF20 etc.), multi-threaded patching — unchanged simplifications,
  owned by `machine-contracts.md` bullets.
- Any operator-visible change: flags, help, `SUMMARY`/`PLAN` keys,
  exit codes. Eligibility gates (`--patch`, explicit `temp`,
  staging-dir) are untouched.

## 7. Risks and open questions — closed by the correction

- The earlier open questions (confirm S2 in-task; `check_trailing`
  ownership; `SectionId` vs `SECTION_*` spelling; planner verdict
  granularity) are **moot**: S2/S3 are descoped, so there is no
  trailing-bytes split-source question, no new canonical section
  spelling to choose (`SECTION_*` constants stay, now `pub`), and no
  planner. The executor store-source trailing/window-bounds work was
  never built and is not owed.
- Adapter fidelity, stepper/planner correctness, and laziness-pinning
  risks from the original design do not arise: `apply()`'s signature
  and semantics are unchanged, and `tests/vectors.rs` (moved with the
  crate, byte-identical) remains the regression pin for the shipped
  behaviour exactly as before the move.
- Visibility creep remains the one live consideration: `pub` internals
  are workspace-internal by convention, stated in the `lib.rs` header;
  the crate stays a path-only workspace leaf.
