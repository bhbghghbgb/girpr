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

Coordinator rulings binding scope: default ladder **S1+S2+S3** (§4),
executor behaviour and eligibility gates (`--patch`, explicit `temp`,
staging-dir) unchanged; S4 deferred; package/lib names kept; library
stays std-only and dependency-free; existing `apply()` public behaviour
survives as an adapter (`tests/vectors.rs` unchanged as regression pin);
no operator-facing change.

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

## 3. Design

### 3.1 Placement (D1) — recommendation: **(a) `app/hdiffpatch`, names kept**

Move `crates/hdiffpatch` → `app/hdiffpatch`; keep package
`girpr-hdiffpatch` and lib `girpr_hdiffpatch`. Rationale:

- Repo convention (V6): girpr-only acyclic leaves live in `app/`;
  `crates/` is for cross-program shared leaves. Sole consumer is the
  girpr root binary. Precedent: commit `8ddd15cf`.
- Keeping names makes the move mechanical: root `Cargo.toml` path dep
  and workspace member change path only; `Cargo.lock` package name is
  path-independent; `vectors.rs` imports and `-p girpr-hdiffpatch`
  gates survive verbatim (V7a).
- Visibility control is identical to today’s leaf model: `pub` means
  workspace-internal by convention (stated in the new `lib.rs`
  header, §5). There is no publishing surface to protect.
- Test iteration: the crate stays a separately-cacheable leaf with its
  own fast nextest gate; an hdiffpatch edit does not relink the girpr
  facade (the reason `app/` leaves exist at all, per
  `development.md` rows for `app/fast-resume`, `app/staging`, …).
- Coupling direction is unchanged and one-way: `girpr → girpr-hdiffpatch`,
  library std-only, zero dependencies. In-place executor logic
  (file mutation, MD5 gates, ceilings, temp/in-place dispatch) stays
  in `src/repair/file/patch.rs`; the library never depends on girpr
  leaves or types. Internal ≠ entangled.
- Rejected (b) merge into binary: loses the leaf cache/gate and the
  public-API pin of `vectors.rs`, gains nothing the `app/` leaf does
  not already provide (V7b). Rejected (c) stay-in-`crates/` docs-only:
  smallest diff, but keeps a directory lie (`crates/` = shared) and
  invites the next reader to preserve a facade that no longer exists.

### 3.2 Internals exposed (D2, part 1)

All currently-private machinery becomes `pub` as workspace-internal
API (no stability promise; the `lib.rs` header states the
convention). Sketch:

```rust
pub enum SectionId { Covers, RleCtrl, RleCode, NewData } // index() -> 0..=3
pub const SECTION_COVERS: usize = 0; // …retained spellings, or drop in favour of SectionId

pub struct Header {
    pub new_size: u64,
    pub old_size: u64,
    pub cover_count: u64,
    pub sections: [(u64, u64); SECTION_COUNT], // (uncompressed, compressed) per SectionId
}

/// Sequential header parse (magic, compress type, sizes, raw-only gate).
/// No Seek: bytes consumed are counted by the caller-facing wrapper below
/// when the header reader is a prefix of a combined stream.
pub fn read_header<R: Read>(reader: &mut R) -> Result<Header, Error>;

/// Owned bounded forward reader over one section (no shared stream,
/// no RefCell): serves at most `len` bytes, tracks consumption.
pub struct SectionReader<R: Read> { /* … */ }
impl<R: Read> SectionReader<R> {
    pub fn new(inner: R, len: u64) -> Self;
    pub fn consumed(&self) -> u64;
    pub fn declared_len(&self) -> u64;
}
impl<R: Read> Read for SectionReader<R> { /* … */ }

/// The section factory seam, over an owned reader: raw-only gate
/// (non-empty compress type / non-zero compressed size → Unsupported*).
pub fn open_section<R: Read>(
    reader: R, len: u64, id: SectionId,
    compress_type: &str, compressed_size: u64,
) -> Result<SectionReader<R>, Error>;

/// Streaming RLE delta decoder over two section readers.
pub struct RleDecoder<C: Read, K: Read> { /* … */ }
impl<C: Read, K: Read> RleDecoder<C, K> {
    pub fn new(ctrl: SectionReader<C>, code: SectionReader<K>) -> Self;
    pub fn skip(&mut self, count: u64) -> Result<(), Error>;   // literal positions
    pub fn add(&mut self, buf: &mut [u8]) -> Result<(), Error>; // cover positions, wrapping
    pub fn is_exhausted(&self) -> bool;
}

// Varints, now pub (signatures unchanged from pub(crate) today):
pub fn read_with_tag<R: Read>(reader: &mut R, tag_bits: u32) -> Result<(u64, u64), Error>;
pub fn read_plain<R: Read>(reader: &mut R) -> Result<u64, Error>;
pub fn read_signed<R: Read>(reader: &mut R) -> Result<i128, Error>;
pub enum RleRun { FillZero(u64), Fill255(u64), FillByte(u64), CopyCode(u64) }
pub fn read_rle_run<R: Read>(reader: &mut R) -> Result<RleRun, Error>;
```

Existing `Error` enum is reused unchanged for every new API (factory
I/O failure mid-apply = `Error::Io`; header/section refusals keep
today’s variants and precedence). No new error type.

### 3.3 Multi-section input (D2, part 2) — lazy section source

A reopenable source trait replaces the single shared `Read + Seek`
diff stream. Library-side laziness is contractual: a section is
opened **on first use**, never upfront; the source may be reopened
for a second pass (pre-scan, then apply).

```rust
pub trait SectionSource {
    type HeaderReader: Read;
    type Reader: Read;

    /// Fresh sequential reader over the header bytes (magic … last
    /// section pair). Each call restarts at the slice start.
    fn open_header(&self) -> Result<Self::HeaderReader, Error>;

    /// Fresh forward reader over exactly one section's declared
    /// bytes. `rel_base` is the section's offset within the slice
    /// (header length + preceding section sizes — computed by the
    /// library from the counted header, so split sources that never
    /// had a combined stream still receive correct bases).
    fn open_section(&self, id: SectionId, rel_base: u64, len: u64)
        -> Result<Self::Reader, Error>;

    /// Exact-end check past the last section byte. Default: no-op
    /// (split sources have no framing bytes). The single-stream
    /// adapter overrides with today's seek-to-`slice_end` + read.
    fn check_trailing(&self, rel_slice_end: u64) -> Result<(), Error> { Ok(()) }
}
```

Design notes:

- **Header interplay.** The header precedes the sections in a
  combined slice, so `read_header` is run over a *counting* reader:
  the library learns `header_len` without `Seek`, computes relative
  bases (`header_len`, then cumulative declared sizes, checked
  `u64` arithmetic as today), and only then asks the source for
  sections. A store-file source opens a fresh `File`, seeks to
  `slice_offset + rel_base`; a memory source slices its bytes; an
  S4 range source fetches that range. The single-stream adapter
  computes the same bases from `stream_position()` exactly as
  `read_header` does today.
- **Laziness contract.** Stepper/core opens Header at construction
  (sizes are needed for validation), Covers on first segment pull,
  RLE ctrl/code on first delta demand, NewData on first literal
  segment. A first-cover refusal therefore opens Header+Covers only.
  Factory I/O errors surface as `Error::Io` at the pull that needed
  the section (D6).
- **Core entry point.**
  `pub fn apply_sections<R: Read + Seek, S: SectionSource, W: Write>(old: &mut R, source: &S, new: &mut W) -> Result<u64, Error>`
  — same validation order and end-of-slice exactness as `apply`
  (header gate → old-size check → per-cover bounds → exact
  consumption → trailing check via `S::check_trailing`).
- **`apply()` as adapter.** `apply(old, diff, new)` constructs a
  `SingleStreamSource(&RefCell<&mut D>)` whose section readers are
  today’s shared-stream `SectionReader` clips, then delegates to
  `apply_sections`. `vectors.rs` (28 tests) must pass unchanged —
  it is the regression pin for adapter fidelity, including
  `TrailingBytes` and error precedence. No vector needs to move
  spelling (lib name kept). If the adapter cannot preserve some
  behaviour bit-for-bit, that is reported before the commit lands;
  the pin is not silently re-spelled.
- **Bounds.** Generic associated readers — no `Box<dyn …>`, no added
  `Send` bound on the core. The executor’s store source is plain
  data (`PathBuf + u64 + u64`: `Send + Sync` by construction, fresh
  `File` per open), so it is usable inside the existing
  `Arc<HashMap<…>>` plumbing; stepper instances are created and
  dropped inside one blocking-pool attempt and never shared.
  Boxed-readers are an implementer option for the executor source
  only, not a library requirement.

### 3.4 Streaming segment stepper + in-place planner (D2, part 3)

```rust
pub enum Segment {
    Literal { len: u64 },                        // bytes from the NewData section
    Cover { old_pos: u64, len: u64 },            // old range, RLE delta applies
}

pub struct SegmentStepper<S: SectionSource> { /* header, lazy sections, RleDecoder, cursors */ }
impl<S: SectionSource> SegmentStepper<S> {
    pub fn new(source: S) -> Result<Self, Error>;          // parses header; opens nothing else
    pub fn header(&self) -> &Header;
    pub fn next_segment(&mut self) -> Result<Option<Segment>, Error>;
    pub fn copy_literal<W: Write>(&mut self, len: u64, out: &mut W) -> Result<(), Error>; // drives RLE skip
    pub fn copy_cover<R: Read + Seek, W: Write>(&mut self, old: &mut R, old_pos: u64, len: u64, out: &mut W) -> Result<(), Error>; // seeks, adds RLE, writes
    pub fn finish(self) -> Result<(), Error>;              // exact-consumption validation (covers/literals/RLE spent)
}
```

- Bounded memory: one segment at a time; **no `Vec` of covers**
  (`cover_count` is hostile). The cover loop, RLE state machine, and
  all bounds checks are today’s `apply` logic, factored — the golden
  vectors re-run through the stepper in S3 tests as the pin.
- Executor uses: (1) drive application segment-by-segment with its
  own writer (ceilings stay executor-side via `CeilingWriter`);
  (2) pre-scan for in-place safety with the planner below. Note S2
  migrates the executor to `apply_sections` only; stepper-driven
  executor application is an S4 option the API unlocks, not S2 scope.
- `finish()` preserves today’s exact-end refusals
  (`SectionSizeMismatch`, `TrailingBytes` via source) so a stepper
  caller cannot silently under-consume.

**In-place planner** — pure arithmetic over Header + Covers section
(opens no RLE/literals readers; a pre-scan never pays for sections
it may reject):

```rust
pub struct InPlaceVerdict {
    pub safe: bool,
    pub first_unsafe_cover: Option<u64>, // cover index, when !safe
}
pub fn plan_in_place<S: SectionSource>(source: &S, header: &Header) -> Result<InPlaceVerdict, Error>;
```

**Safety condition (chunk discipline).** Assume the caller processes
segments in order, and for each cover chunk: reads the chunk into a
bounded buffer, *then* writes it at its output position (with a
seek before each I/O on the shared file). Output is sequential, so
at any moment the already-written file range is the prefix
`[0, W)`. Let cover *i* have preceding literal length `copy_i`,
cover length `cover_i`, old position `old_i`, and let
`Q_i = out_before_i + copy_i` be the cover’s output start. For
chunk *k* of the cover, the read range is `[old_i+k, old_i+k+n)`
and the written-before-read prefix is `[0, Q_i+k)`. The chunk is
safe iff its read range does not intersect that prefix, i.e.
`old_i + k ≥ Q_i + k` ⟺ **`old_i ≥ Q_i`**. The chunk offset cancels:
one per-cover comparison decides the whole cover, and the condition
is also necessary (if `old_i < Q_i` with `cover_i > 0`, the first
chunk’s old bytes have already been overwritten by earlier output).
Per-cover rule, streamed over the covers section:

- safe contribution iff `cover_i == 0` (reads nothing — vacuous,
  including `old_i == old_size`) or `old_i ≥ Q_i` where
  `Q_i` includes `copy_i` (**the copyLength trap**: a cover with
  `old_i ≥ out_before_i` but `old_i < out_before_i + copy_i` is
  unsafe — its own preceding literals overwrote its source);
- all of today’s bounds checks still apply first (`old_i ∈ [0, old_size]`,
  `cover_i ≤ old_size − old_i`, `copy_i + cover_i ≤ new_size − out_before_i`),
  with `old_pos_back = old_i + cover_i` advanced per cover exactly
  as `apply` does — backward deltas are handled naturally because
  each cover is judged against the *current* written prefix;
- tail literals after the last cover read no old data: always safe;
- end-of-file: caller `set_len(new_size)` after the last write
  (growth and shrinkage both); reads never exceed `old_size` by the
  bounds checks, which the pre-write prefix argument does not
  disturb.

Verdict is whole-slice (`safe` = every cover safe) with
`first_unsafe_cover` for diagnostics. A future S4 executor may also
use per-cover verdicts to fall back per-file; S3 proves the
whole-slice verdict and the boundary cases in tests.

## 4. Adoption ladder (D3) — coordinator default **confirmed**

**S1 — placement + docs reframe + expose internals; executor unchanged.**
`git mv crates/hdiffpatch app/hdiffpatch`; workspace member + root
path dep repointed; `lib.rs` header rewritten (internal machinery,
no stability promise, `pub` = workspace-internal convention, MIT
sisong attribution retained verbatim in substance, panic-free
guarantee retained as an *internal* invariant — `panic-audit.md`
points at it); `Cargo.toml` description updated; §3.2 internals made
`pub` (additive only). Executor still calls `apply()`. Cost: move +
~10 path references (§5). Risk: minimal.

**S2 — multi-section API + executor source migration; behaviour and
all eligibility gates unchanged.** Library: §3.3 trait, counting
header, `apply_sections` core, `apply()` adapter over
`SingleStreamSource`; `vectors.rs` unchanged and green. Executor:
`PatchSliceSource` (shape unchanged: `file/offset/length`, still
`Clone/Eq`) gains a `SectionSource` impl (fresh `File` per section
open at `offset + rel_base`, bounded by declared length); the
mode-2 path in `attempt_with_slice`/`apply_slice` replaces
`SliceClip`+`apply` with `apply_sections`. Whole-file stat/MD5
gates, magic-prefix gate, ceiling writer, temp+promote, and
`--patch`/temp/staging eligibility are untouched. Mode-0 literal
copy keeps using `SliceClip` (sequential read; no sections exist).

*S2 is not disproportionate — confirmed with evidence.* The
executor’s slice-opening surface is already centralized:
`PatchSliceSource` construction lives in one place
(`cut_patch_slices`), consumption in one place
(`attempt_patch`/`attempt_with_slice`/`apply_slice`), and the
struct is plain data, so adding a trait impl touches no
construction sites (the many literal `PatchSliceSource { … }` in
`patch.rs` tests are unchanged). The opinionated gates (length
equality, whole-file MD5, magic) happen *before* the clip exists
today and stay exactly where they are. The real S2 risk is
adapter fidelity in the library, which `vectors.rs` pins (§3.3) —
not executor surgery. Recommend **confirm S2 in this task**.

**S3 — stepper/planner library APIs + tests; executor does not patch
in place.** §3.4 implemented in the library only: golden vectors
driven through `SegmentStepper` reproduce identical output; planner
tests cover safe-forward, unsafe-overlap (`old_i < Q_i`),
copyLength-trap, zero-length cover, cover at old end
(`old_i == old_size`, `cover_i == 0`), and backward-delta unsafe.
An in-memory multi-section source test (Header reader + four
independent `Cursor` section readers over split bytes) proves the
no-disk path at API level. Executor temp-only gate stays.

**S4 — OUT of this task** (follow-ups the new APIs unlock, each
needing its own requirement): in-place executor path (planner-gated,
same-file cursor discipline, `set_len`, ceiling-trip/corrupt-target
policy, relaxing temp-only for `inplace`/`auto` when the planner
proves safe); network-range or in-memory executor bundle streaming
(relaxing the staging-dir requirement; bundle MD5 gate rework —
today it digests a whole store file). Neither is designed further
here beyond noting the unlock.

Sequencing note: S2 needs only `apply_sections`; the stepper is
built on the same source trait, so commit order (§5) interleaves
S2/S3 library work before the executor migration lands.

## 5. Commits, files, gates (D5)

Sequential commits, each green. Package name is kept, so
`-p girpr-hdiffpatch` stays valid after the move.

1. **`refactor(hdiffpatch): move crate crates→app and reframe docs`**
   — `git mv`; root `Cargo.toml` member + path dep; moved crate’s
   `Cargo.toml` description; `lib.rs` header rewrite (internal
   machinery, no stability promise, panic-free retained as internal
   invariant, MIT attribution retained in substance, remove the
   “cargo feature, no public signature change” promise and the
   standalone/knows-nothing framing); path-reference sweep:
   `docs/girpr/panic-audit.md` (crate rows + test-suite pointer),
   `docs/girpr/machine-contracts.md` (*Patch executor* applier
   paragraph), `docs/girpr/development.md` (add the missing
   `app/hdiffpatch` entry-point row), `tests/repair_offline.rs`
   comment citing `crates/hdiffpatch/tests/vectors.rs`.
   `docs/girpr/TEMP-update-predownload-findings.md` is itself a TEMP
   record: evaluate updating its one `crates/hdiffpatch` mention in
   this commit or leaving it as frozen history — decide at
   implementation time, note the choice in the commit body.
   Gates: `cargo nextest run -p girpr-hdiffpatch`;
   `cargo clippy -p girpr-hdiffpatch --all-targets -- -D warnings`;
   `cargo nextest run -p girpr --lib -E 'test(patch)'`.
2. **`feat(hdiffpatch): expose internal machinery`** — §3.2 `pub`
   surface (additive). Gates: as (1).
3. **`feat(hdiffpatch): multi-section source API; apply as adapter`** —
   §3.3 (`SectionSource`, counting header, `apply_sections`,
   `SingleStreamSource`, `apply()` reimplemented over the core).
   `vectors.rs` unchanged. Gates: `cargo nextest run -p girpr-hdiffpatch`
   (vectors are the pin); `-p girpr --lib` patch filters as (1).
4. **`feat(hdiffpatch): segment stepper and in-place planner`** —
   §3.4 + vector-through-stepper tests, planner boundary tests,
   in-memory `Cursor`-sections source test. Gates: as (3).
5. **`refactor(repair): patch executor consumes section source`** —
   S2 executor migration (§4): `SectionSource` impl for
   `PatchSliceSource`, mode-2 path via `apply_sections`; gates and
   eligibility untouched. Gates:
   `cargo nextest run -p girpr --lib -E 'test(patch)'` plus the
   crate gate; full patch test module in `patch.rs` must pass
   unmodified except where construction spelling genuinely changes.
6. **`docs(girpr): settle hdiffpatch internal contracts`** — final
   contract language: `machine-contracts.md` *Patch executor*
   (applier-ownership paragraph: the executor owns eligibility,
   gates, ceilings, publish; the internal crate owns slice
   mechanics; the simplifications bullets that cite the old seam —
   “private section-factory seam”, “In-memory bundle streaming is
   deferred … no `girpr-hdiffpatch` change is needed” — restated
   against the section-source seam without changing any deferred
   behaviour); `panic-audit.md` (pointer row retargeted, new
   internal types covered by the crate-guarantee paragraph);
   `development.md` entry-point row final wording. Delete this
   TEMP file in this commit. **`README.md` (operator manual) is
   unaffected** — no operator behaviour, flag, or output changes;
   stated explicitly so the absence of a README edit is a decision,
   not an oversight. `docs/README.md` crate-documentation rule is
   likewise unchanged (the `lib.rs` header remains the doc home).
   Gates (workspace): `cargo clippy --workspace --all-targets`,
   `cargo check --workspace --lib --bins --all-features`,
   `cargo nextest run --workspace`.

## 6. Non-goals (S4, deferred)

- In-place patching in the executor; relaxing the explicit-`temp`
  requirement for `inplace`/`auto`; same-file handle discipline,
  `set_len`, and the ceiling-trip-leaves-corrupt-target policy.
- Bundle streaming in the executor: in-memory bundles, per-section
  network `Range` fetching, relaxing `--staging-dir` for patching,
  per-section MD5 instead of whole-bundle-object digest.
- Stepper-driven executor application (S3 proves the API in the
  library; the executor keeps `apply_sections`).
- Compressed sections / decompressor features, new formats
  (SF20 etc.), multi-threaded patching — unchanged simplifications,
  owned by `machine-contracts.md` bullets.
- Any operator-visible change: flags, help, `SUMMARY`/`PLAN` keys,
  exit codes.

## 7. Risks and open questions (D6)

Risks:

- **Stepper/planner correctness** — mitigated by re-running the
  golden vectors through the new APIs (S3) and by factoring, not
  rewriting, the apply loop’s bounds checks.
- **Planner condition edge cases** — §3.4 proof covers the
  copyLength trap, zero-length covers, cover-at-old-end, and
  backward deltas; tests must include each. The condition is
  whole-slice; a per-cover-fallback executor (S4) needs more care.
- **Factory error/laziness semantics** — a section-open I/O error
  mid-apply is `Error::Io` at first pull; nothing is opened before
  its pull, so refusals never pay for unopened sections. Pre-scan +
  apply over the store source opens the blob file twice (once per
  pass, plus once per section within a pass in S2’s impl) — accepted
  cost, stated here so S4 can revisit with a handle cache if
  measured.
- **Adapter fidelity** — `apply()` must preserve error precedence,
  old-size timing, and `TrailingBytes` exactly; `vectors.rs`
  unchanged is the enforcement mechanism. Any vector that must move
  spelling is reported to the coordinator before landing.
- **Visibility creep** — `pub` internals are workspace-internal by
  convention; the new `lib.rs` header states this, and the crate
  stays unpublishable-by-default in practice (path-only workspace
  leaf, no releases). No `pub(crate)`-instead-of-`pub` middle path
  preserves the executor seam across the crate boundary.

Open questions for the coordinator (defaults assumed in §3–§5;
object or accept):

1. Confirm S2 executor migration in this task (evidence in §4 says
   the surface is small and centralized) — or should execution stop
   at S1+S3-library-only with S2 as an immediate follow-up?
2. Trailing-bytes for split sources: default no-op
   `check_trailing` (§3.3) with the adapter overriding — accept, or
   make the check mandatory per source?
3. `SectionId` enum vs retained `SECTION_*` constants — sketch
   keeps both spellings available; implementation should pick one
   canonical form (enum recommended).
4. Planner verdict granularity: whole-slice `safe` +
   `first_unsafe_cover` (§3.4) — sufficient for the S4 design, or
   does the coordinator want per-cover verdicts exposed now?
