# HDIFF13 patch applier — implementation plan (Phase 3)

**Status.** Planning record for the three sequential implementation
sessions that build Phase 3 (patch/LDIFF executor) on top of the
decisions in [`TEMP-hdiffpatch-port-findings.md`](TEMP-hdiffpatch-port-findings.md)
and the revival sketch in
[`TEMP-update-predownload-findings.md`](TEMP-update-predownload-findings.md)
(*Phase 3 revival sketch*). Grounding is the code at HEAD `68462cc6`
plus the findings commit. This file is **TEMP**: it is deleted when
Phase 3 ships. At that point the operator contracts move to
`docs/girpr/machine-contracts.md` (new *Patch executor* heading,
beside *Staging store* / *Update operation*) and the library's
contract moves to its crate `lib.rs` header (per `docs/README.md`,
library crates have no README). The findings file's Phase-3-sketch
correction in `TEMP-update-predownload-findings.md` is likewise
retired or pointed at the shipped contract in the same final commit;
the Phase 1–2 record in that file stays. No contract is stated in
full here that `machine-contracts.md` will own — this file states
decisions and file-level work, and points at owners.

## Non-negotiables (not up for re-decision)

From the findings, carried verbatim as constraints on every step:

1. **Separate standalone library crate.** No `girpr-*` dependency, no
   Sophon/protobuf/HTTP/report/ceiling types. Streams in, streams out.
2. **Panic-free on hostile input.** `Result` errors for every malformed
   shape; never panic, abort, or pre-allocate from a declared size
   (`docs/girpr/panic-audit.md` rule, crate-level form). Bounded
   buffers, checked arithmetic, exact end-of-stream validation.
3. **Raw-only first build.** `compressType` empty and every
   `compressedSize` zero, else a typed unsupported error the executor
   downgrades to chunk writing. Never a hard run failure.
4. **GI-first.** Scope is what GI serves: raw-section HDIFF13 Patch
   slices, literal CopyOver. Everything else is the deferred register
   below.
5. **Executor owns policy.** Selection, source/target MD5 gates, temp
   sibling + rename, renames, deletes, staging interaction — all in
   girpr. The library knows none of it.

## Evidence notes from planning exploration (2026-12-15, this checkout)

- `crates/proto/src/generated.rs` (`SophonPatchManifest`,
  `SophonPatchFile`, `SophonDiffInfo`, `SophonDiffFile`) and
  `crates/proto/proto/Sophon.proto` already carry every wire field the
  executor needs: `patch_mode` (proto comment: `0/1` direct copy,
  `2` HDIFF13), per-tag `diffs`, `diff_file.{id, diff_file_size,
  diff_file_md5, diff_offset, diff_length, original_file_name,
  original_file_size, original_file_md5}`. No proto change is needed.
- `app/fetch/src/hyp.rs` `ManifestUrl` currently carries only
  `url_prefix`/`url_suffix`; `compression`/`encryption`/`password`
  are dropped by serde (the test at `hyp.rs` decodes an `encryption:
  "none"`, `compression: "zstd"` diff_download and reads only the
  prefix). `PatchManifestMeta.diff_download` is that same type.
- `app/fetch/src/sophon/patch.rs` `deletes_from_build` already does:
  one `getPatchBuild`, `select_patch_manifests`, per-manifest
  `fetch_verified_blob` under `ManifestBudget` (BestEffort), pre-decode
  entry-count walk (`ensure_patch_manifest_entry_counts`) and decoded
  count gate (`ensure_patch_manifest_decoded_counts`,
  `MAX_PATCH_ENTRIES = 1 << 20` in `app/fetch/src/sophon/stream.rs`),
  protobuf decode. `fetch_patch_manifests` factors this core; it does
  not duplicate it.
- `src/repair/file/temp/sink.rs` `write_downloaded_chunk` is the chunk
  consume seam (staged-blob attempt before download reservation, then
  reserve → stream → settle). Patching is whole-file, so the executor
  does **not** live inside the sink; it sits beside it at per-file
  dispatch (`src/repair/file/mod.rs` `repair_one_file`, before the
  `resolve_mode` dispatch to inplace/temp) and falls back to the
  existing writers untouched. See Step 2.
- `src/repair/file/temp.rs` `attempt_temp`/`repair_attempt_inner`/
  `promote_tmp` own the `{path}.tmp` + whole-file MD5 + rename shape
  the patch executor reuses.
- `src/repair/plan.rs` `effective_package`/`effective_local_build`/
  `effective_tag` already implement selected-package resolution;
  `src/config.rs` `StageTarget` is `Main`/`Predownload` (stage-only
  scoped). Patch eligibility keys off the effective package's
  `diff_tags` — no new target machinery.
- `crates/model/src/region.rs`: `Region` is the three `hk4e_*` regions
  only; `DOWNLOAD_MODE_CHUNK` refusal lives in
  `src/repair/phases/metadata.rs`. Both unchanged by Phase 3.
- Staging store (`app/staging/src/lib.rs`, `StagingStore`): chunk-only
  today, content-addressed by decoded chunk identity. Step 3 settles
  the sketch's open staging question (below).
- Diagnostics precedent: `staging_populate_failures` /
  `staged_corrupt_fallbacks` in `src/repair/diagnostics.rs` are
  internal-only counters (no `SUMMARY` spelling, log-line pinned).
  Step 2 follows it.
- Workspace shape (`Cargo.toml`): members include every `crates/*` and
  `app/*` leaf; `default-members = ["."]`, so a bare root build means
  the product only; `[workspace.lints]` sets `unsafe_code = "deny"`,
  `clippy::all`/`unwrap_used`/`expect_used` = warn (gate adds
  `-D warnings`). Structural template: `crates/chunk-cost`
  (`Cargo.toml` with `[lints] workspace = true`, `//!` header stating
  the one question the leaf answers, unit tests in `mod tests`).
- **`hdiffz` availability (investigated, per plan requirement): not
  obtainable in-tree.** `Get-Command hdiffz,hpatchz` finds nothing on
  this host; no binary is vendored under `reference-projects/`
  (Starward's `publish.cs` downloads `hdiffpatch_v4.12.2` zip at
  publish time; Collapse consumes NuGet `SharpHPatchZ` 3.1.2 whose
  source is not in this tree either); no HDIFF fixtures exist under
  `tests/fixtures/`. Step 1 therefore hand-encodes vectors (below)
  and treats any `hdiffz` cross-check as an optional one-time manual
  step, never a CI dependency.

## Step 1 — Library port (`crates/hdiffpatch`)

### Settled decisions

- **Name/placement: `crates/hdiffpatch`, package `girpr-hdiffpatch`,
  lib `girpr_hdiffpatch`.** Rationale: `crates/` holds shared,
  program-free mechanics leaves (`crates/proto`, `crates/chunk-cost`,
  `crates/chunk-layout`); `app/` holds girpr-only acyclic leaves tied
  to the repair pipeline (`app/fetch`, `app/repair-plan`). This crate
  is format mechanics with no girpr knowledge, like `crates/proto`;
  `crates/` states that. It joins workspace `members` (so
  `cargo nextest run --workspace` and the clippy gate cover it) but
  **not** `default-members` (stays `["."]`; it builds on a root build
  only once girpr depends on it in Step 2). MIT attribution to
  sisong/HDiffPatch in the `lib.rs` header and `Cargo.toml`
  description/license fields.
- **Public API (streams only):**

  ```rust
  pub fn apply<R: Read + Seek, D: Read, W: Write>(
      old: &mut R, diff: &mut D, new: &mut W,
  ) -> Result<u64, Error>
  ```

  Returns bytes produced (`newSize` on success). `old` must be
  seekable (covers jump around it); `diff` is read sequentially
  through bounded section readers; `new` is written sequentially.
  Plus one small helper the executor's sniff needs:
  `pub fn is_hdiff13_slice_prefix(bytes: &[u8]) -> bool` (checks the
  `HDIFF13&` magic) — or the executor checks the magic itself. Prefer
  the helper in the crate so the magic spelling has one owner; it is
  three lines and carries no policy.
- **Errors:** hand-rolled enum in the crate (precedent:
  `StagingError` in `app/staging`, `EntryCountError` in
  `crates/proto`; no `thiserror`/`anyhow` in the leaf), `Display` +
  `std::error::Error`, `From<io::Error>`. Variants at minimum:
  `BadMagic`, `Truncated`, `VarintOverflow`, `BadCompressType`
  (unbounded/unterminated), `UnsupportedCompression { compress_type }`
  and `UnsupportedCompressedSection { index }` (the raw-only gate —
  distinct variants so the executor can log them distinctly),
  `SectionSizeMismatch`, `CoverOutOfBounds`, `OutputOverrun`
  (produced would exceed `newSize`), `TrailingBytes`,
  `Io(io::Error)`. No variant carries a `Vec`.
- **Header validation before any output byte:** magic `HDIFF13&`;
  `compressType` cstring read byte-wise with a hard bound (refuse
  past 64 bytes or at end-of-input without NUL); varints `newSize`,
  `oldSize`, `coverCount`; four `(uncompressedSize, compressedSize)`
  pairs. Raw-only gate: `compressType` non-empty **or** any
  `compressedSize != 0` ⇒ `Unsupported*` before writing anything.
  (Mixed raw/compressed sections exist live — HSR CopyOver — so the
  gate is whole-slice in v1, per findings.)
- **Limits:** no allocation sized by any declared field. Fixed
  buffers only (one bounded copy buffer, const-sized, e.g. 64 KiB,
  allocated once). Varint reader: max 10 bytes for a `u64` (7-bit
  groups, big-endian), checked shift/add per byte ⇒
  `VarintOverflow`/`Truncated`, never wrap. All position arithmetic
  `checked_*` (`u64`/`i64`; delta application via `i128` intermediate
  or checked `i64` then checked widen — implementation detail, tested
  at extremes).
- **Varints per findings:** tagBit 0 = plain sizes; tagBit 1 =
  signed old-position delta (sign in top bit of first byte); tagBit 2
  = RLE (top two bits are run type; run length `unpack + 1`).
- **Covers:** one interleaved stream; per cover read signed delta,
  `copyLength`, `coverLength` (in that wire order — verify against
  upstream `patch.c` `readHalfDiff` order if reachable, else the
  findings order; the hand-encoded vectors pin whichever is chosen
  and the Step-4 review re-checks it against any obtainable oracle).
  Delta base = previous `oldPos + previous coverLength` (checked;
  `oldPos` starts at 0, so first delta is absolute). Per cover check
  `oldPos + coverLength <= oldSize` and the literal+cover output
  against remaining `newSize` before emitting.
- **Output loop:** `copyLength` literal bytes from `newDataDiff`,
  then `coverLength` bytes of `old[oldPos..] + delta` (wrapping `u8`
  add); after the last cover, literal tail to `newSize`. RLE delta
  stream spans **every** output position: literal segments consume
  (and discard) their delta bytes — fast-forward run counts
  arithmetically where possible, still bounded by section size.
- **RLE streaming:** lazy state machine (current run type + remaining
  count + fill byte); `rleCtrl`/`rleCode` read on demand. Runs:
  fill-0, fill-255, fill-byte (from code stream), copy-code-bytes.
  Covers and RLE are never materialised into `Vec`s.
- **End conditions (all required, else error):** exactly `newSize`
  bytes produced; each of the four sections consumed to exactly its
  declared size (counting readers); `coverCount` covers read, no
  more; one extra read on `diff` at EOF ⇒ `TrailingBytes` if any
  byte remains. Exactly-consumed applies to the slice the executor
  hands over (a bounded `Take` over the bundle slice), so trailing
  bundle bytes after the slice are the executor's framing, not the
  library's.
- **Section-reader seam for future zstd (designed, not built):** one
  private factory `fn open_section(...) -> Result<Box<dyn Read>,
  Error>` over the section's `Take` reader, keyed on
  `(compress_type, index, compressed_size)`. v1 returns the raw
  `Take` unchanged (the header gate has already refused every
  non-raw shape, so the factory's non-raw arm is unreachable — keep
  it as an `Unsupported*` return, not a panic). When zstd lands it
  becomes a cargo feature (`zstd`) wrapping the same `Take` in a
  decompress reader; no public signature changes. Document the seam
  in the header.
- **Empty old:** no special case. `oldSize == 0`, `coverCount == 0`
  runs the same loop (tail literals only); any cover claiming old
  bytes fails `CoverOutOfBounds`.

### Files

| File | Action |
|---|---|
| `crates/hdiffpatch/Cargo.toml` | create. Package `girpr-hdiffpatch`, `version.workspace`/`edition.workspace`, description naming HDIFF13 apply + MIT sisong attribution, `[lib] name = "girpr_hdiffpatch"`, `[lints] workspace = true`, **no dependencies**. |
| `crates/hdiffpatch/src/lib.rs` | create. `//!` header: what HDIFF13 apply is, stream contract, panic-free/hostile-input guarantee, raw-only scope, section-seam note, upstream MIT attribution, "no girpr knowledge" boundary. Re-exports. |
| `crates/hdiffpatch/src/error.rs` | create (or inline in `lib.rs` if small — implementer's call, one module preferred). |
| `crates/hdiffpatch/src/varint.rs` | create: tagBit 0/1/2 readers over `&mut dyn Read` (byte-wise; a 1-byte pushback is **not** needed if readers consume exactly — varint reads exactly its own bytes). |
| `crates/hdiffpatch/src/apply.rs` | create: header parse, section readers, RLE state machine, output loop, end validation. |
| `crates/hdiffpatch/tests/vectors.rs` | create: hand-encoded golden vectors (below) + hostile suite. Integration tests in `tests/` so the public API is what is pinned (precedent: `crates/proto/tests/generated_surface.rs`). |
| `Cargo.toml` (root) | edit: add `"crates/hdiffpatch"` to workspace `members` only. |
| `docs/README.md` | edit: no entry (a crate is found via its `lib.rs` header per *Crate documentation*; the TEMP findings entry already exists). Skip. |

### Test vectors (hdiffz unobtainable — method stated)

Primary method: **hand-encoded byte vectors**, built two ways in the
test file, both committed as bytes (no generator runs at test time
beyond constructing the expected bytes in-code):

1. A tiny **reference encoder** in `tests/vectors.rs`
   (`#[cfg(test)]` only): writes header + tagBit varints + interleaved
   covers + RLE runs for a given `(old, covers, literals)` script,
   following the findings spec directly. Golden cases assert
   `apply(old, encoded) == new`. The encoder is test scaffolding,
   never shipped code in the crate.
2. **Hand-computed byte literals** for the smallest cases (empty old
   + zero covers; one literal-only file; one cover with delta 0),
   with byte-by-byte comments, so at least those pins do not depend
   on the encoder sharing a misunderstanding with the decoder.

Cases: literal-only; single cover delta 0; cover with negative and
positive signed deltas; multiple covers (delta base = prev
oldPos+prev coverLength, exercised); literal interleave (copyLength
before/between/after covers); tail-only after last cover; each RLE
run type (fill-0, fill-255, fill-byte, copy-code) including a run
crossing a literal/cover boundary (RLE spans every position);
wrapping-add overflow (`old=200, delta-new byte makes 255+1`);
empty old through the same loop; empty new (`newSize=0`, all sections
zero); varint boundary values (max tagBit-0 encodable in ≤10 bytes,
multi-byte lengths).

**Optional oracle cross-check (documented, not gated):** if the
Step-1 session can fetch the pinned `hdiffpatch_v4.12.2` windows64
zip (URL in Starward `publish.cs` at the pinned submodule) or read
upstream `libHDiffPatch/HPatch/patch.c`, it generates 2–3 vectors
with `hdiffz` (raw/`-p` no-compress) and commits them as additional
golden bytes with a provenance comment (tool version + command).
If unreachable offline, skip and say so in the commit body — do not
block the step on network.

### Hostile/malformed suite (all must be `Err`, never panic)

Truncated header at every prefix length; truncated sections;
unterminated/oversized `compressType`; bad magic; each varint tag
overflowing (11th byte) and running past EOF mid-varint; section
sizes inconsistent with slice length (sum ≠ remaining, one section
overclaiming); `coverCount` larger than covers bytes allow;
`oldPos+coverLength > oldSize`; `copyLength`/`coverLength` overrunning
`newSize`; RLE run longer than remaining output; RLE/code sections
exhausted early; trailing bytes after exact end; huge declared
`newSize`/`oldSize`/section sizes (values near `u64::MAX`) refused
without allocation (test asserts `Err` returns promptly — the
fixed-buffer design is the proof; no timing assert beyond suite
completion); non-empty `compressType` ⇒ `UnsupportedCompression`;
any `compressedSize != 0` ⇒ `UnsupportedCompressedSection`;
`HDIFFSF20`/other magic ⇒ `BadMagic`. A `#[ignore]`d release
throughput case in the `girpr-util-hash` style (print MiB/s, no
assert) over a synthetic ≥64 MiB literal+cover mix; run by hand per
`docs/girpr/development.md`.

### Commits (Step 1, sequential, each green)

1. `feat(hdiffpatch): scaffold standalone HDIFF13 apply crate` —
   `Cargo.toml` files, workspace member, `lib.rs` header, error type,
   varint readers + unit tests. Gate: `cargo nextest run -p
   girpr-hdiffpatch`, `cargo clippy -p girpr-hdiffpatch --all-targets
   -- -D warnings`.
2. `feat(hdiffpatch): streaming raw-section apply` — header parse,
   section factory seam, RLE machine, output loop, end validation;
   encoder + golden vectors. Gate as above, plus
   `cargo check --workspace --lib --bins` still green (member added).
3. `test(hdiffpatch): hostile and malformed slice refusals` —
   hostile suite + hand-computed literals + ignored throughput case.
   Gate: `cargo nextest run -p girpr-hdiffpatch` and
   `cargo nextest run --workspace` (first full-suite gate; sequential,
   nothing else building).

No commit in this step touches girpr production code beyond the root
workspace-members line.

## Step 2 — Patch executor in girpr

Depends on Step 1's committed API (`girpr_hdiffpatch::apply` +
`is_hdiff13_slice_prefix`, error enum). Step 2 must not start until
Step 1's final commit is on the branch.

### Settled decisions

- **Home: new facade module `src/repair/file/patch.rs`, beside the
  sink seam** (`src/repair/file/temp/sink.rs` stays the chunk consume
  seam; patching plugs in at per-file dispatch, per the sketch).
  Rejected: a new crate (executor is girpr policy — MD5 gates,
  ceilings, renames; a crate would drag girpr types across the
  boundary Step 1 just cleaned) and an `app/fetch` sibling (fetch
  returns manifests/bytes; it must not write installs).
- **Entry point:** in `repair_one_file` (`src/repair/file/mod.rs`),
  after the existing skip/dry-run gates the session finds there and
  **before** the `resolve_mode` inplace/temp dispatch. Rationale:
  patch always writes a temp sibling and renames (launchers' shape;
  findings defer in-place patching as nobody's need), so it cannot
  live only inside the temp writer — default `--repair-mode auto`
  resolves to inplace for regular files and patch would never run.
  Patch therefore overrides mode resolution for eligible files,
  subject to the temp-space gate below. `--repair-mode discard` is
  excluded (it deletes the target first, destroying the patch
  source) — discard runs chunk-write as today. `--repair-mode temp`
  and `auto` are both eligible. Read-only modes (`--dry-run`,
  `--check-only`) never reach the executor (existing gates).
- **Pure selection** lives in `app/repair-plan` (precedent: pure
  decisions in the leaf, facade keeps fetch/walk/publish): a new
  `patch_plan` module or extension of `plan.rs` computing, per
  planned file, at most one `PatchCandidate` from the decoded
  `SophonPatchManifest`s: the `SophonDiffInfo` whose `tag` equals the
  local version, its `SophonDiffFile` fields copied into plain values
  (no proto types leak into `FileCtx`). Selection fn is pure and
  unit-tested in the leaf; the facade threads
  `Arc<HashMap<String /* rel */, PatchCandidate>>` through `FileCtx`
  (new field, `None`/empty when no patch build is eligible).
- **Per-file method choice (all must hold, else chunk fallback):**
  1. candidate exists for this rel under the local tag;
  2. manifest-level gate passes (Step 3): `patch_mode` ∈ {0, 2}
     (1 ⇒ fallback, see below), no encryption, compress fields sane;
  3. **patch beats chunk-diff estimate**: slice wire bytes
     (`diff_length`, saturated) `<` the file's chunk-download estimate
     (the same saturating fold `est_file_download_bytes` /
     `DownloadEstimate.by_file` produce — reuse, do not re-derive);
  4. **source verifies**: old path (rename rule below) exists, is a
     regular file, length == `original_file_size`, streamed MD5 ==
     `original_file_md5` (case-insensitive parse, precedent elsewhere);
  5. **temp space fits**: the disk plan's per-file extra-bytes figure
     (existing `DiskPlan` machinery in `src/repair/scope/report.rs`)
     says the whole-file temp fits; if no disk figures exist for the
     run, skip patch for that file (conservative).
  Any failure ⇒ chunk writers, exactly as today. Failure reasons are
  `tracing::warn!`/`debug!` + diagnostics counter (below), never a
  file error.
- **CopyOver / literal handling (combined rule, per findings):**

  | `patch_mode` | Slice shape | Executor action |
  |---|---|---|
  | 0 | literal file bytes (GI CopyOver; `Plugin` magic etc.) | bounded copy slice → temp sibling (no library call) |
  | 1 | unknown (grouped with 0 in Starward's proto comment, never observed) | **fallback to chunk** (deferred-register rule) |
  | 2 | starts `HDIFF13&` | library `apply` (old = `original_file_name` file if present, else empty stream) |
  | 2 | does not start `HDIFF13&` | **fallback to chunk** (never observed; do not guess literal) |
  | other | — | fallback |

  The slice-level magic check uses the Step-1 helper; exact
  consumption is the library's end validation plus the whole-file
  MD5 gate. `SophonDiffFile.original_file_name` empty + mode 2 +
  HDIFF13 magic = empty-old apply (HSR CopyOver shape); empty +
  mode 0 = literal. The proto comment ("empty means new file, copy
  directly") is honoured only under mode 0/magic agreement — magic
  and mode must agree, else fallback.
- **Temp sibling + publish:** write `{final}.tmp` (the temp writer's
  path), gated whole-file (length + MD5 vs planned file) then rename
  — reuse `promote_tmp` from `temp.rs` (widen its visibility to
  `pub(super)` within the `file` module if needed; sibling access
  only, no new pub surface). On **any** patch failure delete the
  temp sibling (patch temps are never resumed — a partial patched
  file must not be trusted by chunk resume beyond its per-chunk
  re-validation, and a clean delete removes the question). Never
  patch in place; the old file is read-only throughout.
- **MD5 gates:** source gate before apply (above); slice gate: when
  the candidate carries `diff_file_md5`, stream-verify the slice
  bytes against it before apply (bounded read from the bundle temp;
  a mismatch is a fallback, and the bundle is suspect — see Step 3
  bundle handling); target gate at promote (existing whole-file
  gate). HDIFF13 has no internal checksum; these gates are the
  integrity story, as for chunk writers.
- **Bounded memory:** the library streams; the executor's slice
  source is a file-backed bounded reader (Step 3's bundle temp +
  `Seek`+`Take`), never a whole-bundle `Vec`. Source MD5 streams.
  CopyOver copies through a fixed buffer.
- **Ceilings/cancellation interaction:** the sink seam has no
  cancellation token (file tasks run on the blocking pool); ceilings
  are the stop mechanism, and patch must honour the same two:
  - *Download*: bundle fetch reserves/settles on the live download
    meter like a chunk body (Step 3); a refused reservation ⇒ run
    stop (`StoppedBy::Download`), **not** chunk fallback (falling
    back would spend more wire against a tripped ceiling).
  - *Write*: a `CeilingWriter` wrapping the temp file charges
    `reserve_write(ctx, piece)` per piece (the sink's discipline).
    On refusal it records `tripped = true` in the writer; the
    executor checks that flag after any apply error and propagates
    the stop instead of falling back. Every other apply/copy error
    ⇒ delete temp, chunk fallback.
  - Verified-write settle (`note_write`) fires once at successful
    promote, mirroring the temp path.

### Files

| File | Action |
|---|---|
| `app/repair-plan/src/patch_plan.rs` (+ `lib.rs` re-export) | create: `PatchCandidate` plain values + pure selection from `&[SophonPatchManifest]` + local tag; unit tests (tag pick, missing tag, empty `diff_file`, first-entry semantics). |
| `src/repair/file/patch.rs` | create: `attempt_patch(...) -> PatchOutcome` (`Applied` / `Fallback(reason)` / `CeilingStop`), source gate, slice gate, `CeilingWriter`, CopyOver bounded copy, library call, temp delete-on-failure, promote reuse. Unit tests with fixture files. |
| `src/repair/file/mod.rs` | edit: `FileCtx` gains the candidate map field; dispatch in `repair_one_file` before mode resolution; thread through existing constructors/test helpers. |
| `src/repair/file/temp.rs` | edit (visibility only): `promote_tmp` reachable from sibling `patch`. |
| `src/repair/diagnostics.rs` | edit: `patch_applied: u64`, `patch_fallbacks: u64` fields + `record_patch_applied()` / `record_patch_fallback()` (internal-only precedent; no `SUMMARY` key in v1). |
| `Cargo.toml` (root) | edit: `girpr-hdiffpatch = { path = "crates/hdiffpatch" }` dependency. |
| `src/repair/file/temp/sink.rs` | **no change** (the seam is where fallback lands, not where patching happens; its tests must keep passing untouched). |

Slice source in Step 2 is an injected file+offset+length (the
executor opens it read-only); Step 2 tests use temp fixture files.
Step 3 supplies real bundle temps. If Step 3 investigation (below)
shows slices are individually addressable objects instead of bundle
slices, the candidate carries that form and only Step 3's plumbing
changes — the executor's file+offset+length input stays.

### Commits (Step 2)

1. `feat(repair-plan): pure patch candidate selection` — leaf module
   + tests. Gate: `cargo nextest run -p girpr-repair-plan`,
   clippy `-p girpr-repair-plan --all-targets -- -D warnings`.
2. `feat(girpr): patch executor beside the sink seam` — `patch.rs`,
   `FileCtx` field, dispatch, `CeilingWriter`, diagnostics counters,
   `girpr-hdiffpatch` dependency. Gate: `cargo nextest run -p girpr
   --lib -E 'test(patch)'`, clippy `-p girpr --all-targets
   -- -D warnings`. Unit pins: mode-0 literal copy; mode-2 empty-old
   apply; mode-2-through-library apply vs hand-encoded slice;
   source-MD5 mismatch ⇒ fallback (temp deleted, target untouched);
   target-MD5 mismatch at promote ⇒ fallback; unsupported
   compression ⇒ fallback; write-ceiling trip ⇒ stop, no fallback;
   discard mode never patches.
3. `test(repair): patch executor falls back to chunk writers` —
   integration cases through `write_downloaded_chunk` unchanged
   (mock still chunk-serves; candidate map empty ⇒ byte-identical
   behaviour, asserted). Gate: `cargo nextest run -p girpr --test
   repair -E 'test(patch)'` (cases may land in Step 3's commit 4 if
   the mock extension is needed first — see ordering note there),
   then `cargo nextest run --workspace`.

## Step 3 — Wiring (fetch, target choice, renames, deletes)

Depends on Step 2. One investigation gate before coding fetch:

- **Bundle addressing (investigate first).** Read Starward
  `ChunkUpdateStep.cs` and Collapse `SophonPatchAsset.Update.cs`
  (`IsChunkActuallyHDiff`, patch application) at the pinned
  submodule commits (`git submodule status` owns the hashes; cite
  per `docs/README.md` reference-project rules if a claim lands in a
  living doc). Confirm: what `diff_download.url_prefix` + what id
  names the downloadable object; whether `diff_offset`/`diff_length`
  slice into one bundle per manifest or each `id` is its own object;
  what `diff_file_md5` covers. Default assumption until confirmed:
  one bundle object per manifest, slices at
  `[diff_offset, diff_offset+diff_length)`, whole bundle fetched
  once per run (streamed to a run temp file; per-slice `Range` is a
  deferred space optimisation per the sketch). If addressing differs,
  adjust only this step's plumbing; Steps 1–2 contracts stand.

### Settled decisions

- **`ManifestUrl` learns the dropped fields** (`app/fetch/src/hyp.rs`):
  `compression` and `encryption`, each deserialised tolerantly as
  **string-or-number** (live shapes disagree: findings table `0/1`,
  archived JSON `"zstd"`/`"none"` — normalise to `String`, empty =
  absent; reuse the `hyp-wire` number-or-string machinery the HYP
  client already uses rather than a new parser). `password` already
  exists on `GameBranchPackage` — no new field. Unknown future keys
  stay ignored by serde defaults (existing discipline).
- **Gates from those fields:** `encryption` present and not
  `""`/`"0"`/`"none"` ⇒ whole patch build ineligible (warn once,
  chunk fallback; deferred-register rule). `compression` non-empty
  and not `"0"` ⇒ slices expected compressed ⇒ library will refuse
  per-slice (fallback); do not hard-gate the build, but log once.
  `patch_mode` ∉ {0,2} ⇒ ineligible (mode 1 handled per-file in
  Step 2's table; an unknown mode ⇒ build-level ineligible).
  SF20: no field announces it today; a future `patch_mode` value or
  slice magic mismatch lands in fallback by construction.
- **`fetch_patch_manifests` sibling** in
  `app/fetch/src/sophon/patch.rs`: factor `deletes_from_build`'s core
  into `manifests_from_build(...) -> Vec<(PatchManifestMeta-clone-
  able fields, SophonPatchManifest)>` + identity, driven by the same
  selection/budget/caps/decode. `fetch_patch_deletes*` become thin
  wrappers deriving delete lists from the same fetch (callers and
  existing tests unchanged). New pub fn returns decoded manifests in
  selection order **plus** per-manifest `diff_download` descriptor
  so the plan can address bundles. One `getPatchBuild` per call;
  the plan-phase caller fetches once and derives both deletes and
  patch candidates from it (thread identity the same way
  `fetch_patch_deletes_with_identity` does today — do not add a
  second round-trip).
- **Target choice (inherits shipped `StageTarget` unchanged):**
  patch build considered iff a local version is known **and**
  `local_version ∈ effective_package(meta).diff_tags`. Then chunk
  latest is still fetched (plan/estimates/fallback need it); patch
  candidates supplement per-file method choice in Step 2.
  `DOWNLOAD_MODE_LDIFF` refusal in `metadata.rs` unchanged — Phase 3
  runs inside chunk mode. `--update` semantics unchanged: trust
  filtering happens in the plan before dispatch, trusted files are
  never patch candidates (they are not units at all).
- **Bundle fetch:** after candidate selection in the plan/execute
  boundary, each *needed* bundle (any candidate referencing it) is
  fetched once: streamed download to a run-scoped temp file,
  download-meter reserve/settle on declared size, no whole-file
  resident bytes. Candidates carry `(bundle_path, diff_offset,
  diff_length)`. Bundle temps are deleted when the unit window
  ends (execute-half cleanup, beside existing temp handling).
  A bundle fetch failure ⇒ its files fall back to chunk (warn);
  never a run failure. Slice MD5 gate in Step 2 validates slices.
- **Renames (minimal correct handling; GI measured 0, HSR 1,436):**
  old path = `original_file_name` if non-empty else the planned
  `rel`. Both spellings `clean_rel`-validated at candidate build;
  an escaping spelling drops the candidate (warn), never handed to
  a filesystem open. Source identity gates against
  `original_file_size`/`original_file_md5` when a name is present;
  with no name, mode-2 empty-old needs no source and mode-0 literal
  needs none. Temp sibling sits beside the *target* path; publish
  renames onto the target. The old (renamed-away) path is **not**
  deleted by the executor — deletion stays with the stage→commit→
  delete ordering: patch publish happens inside the unit window
  (commit), server deletes + stale sweep run after, exactly as
  today; a renamed-away source is removed only if some later sweep
  names it (it is absent from live manifests under its old spelling,
  so the existing sweep logic owns it — Step 3 adds no rename-delete
  machinery; rename *chains* remain unmeasured/deferred).
- **Deletes ordering unchanged:** existing patch-deletes fetch +
  stale sweep sequencing in plan/execute post-phases is not moved.
  Step 3 only ensures the single-fetch refactor above derives the
  same delete lists (existing `patch.rs` tests are the pin).
- **Staging interaction (settles the sketch's open question):**
  v1 store stays **chunk-only**. Patch bundles/slices are not staged
  (`--stage-only`/`--predownload` stage chunks as today; a
  predownload-stage run followed by a consuming run patches from
  the network at consume time). Rationale: the store's identity is
  decoded-chunk content; bundle blobs have no such identity yet.
  Recorded as deferred (below), not silent.
- **Feature flag decision: always-on-with-fallback, no new flag.**
  Weighing: patch is an optimisation inside chunk mode whose every
  failure downgrades to today's writers behind two MD5 gates and a
  per-file win-estimate; chunk reuse itself is always-on best-effort
  precedent; a flag would add fingerprint/`SUMMARY` surface
  (machine-contracts owned) for a kill-switch the diagnostics
  counters already observe. Revisit only on field evidence. (No
  `--patch`/`--no-patch` spelling is added in v1; `--update`,
  `--staging-dir` semantics unchanged.)
- **Reporting:** no new `PLAN`/`SUMMARY`/plan-out keys in v1 (plan
  figures remain the chunk estimates — the pre-patch numbers
  `--plan-out` has always published; savings surface in actual
  `download_bytes`). Observable surface = Step 2 diagnostics
  counters + warn/trace log lines ("patched file …", "patch failed
  for … -> chunk"), pinned verbatim by integration tests (precedent:
  staged-fallback lines). Any future `SUMMARY` spelling is a
  machine-contracts decision with its own consumer.
- **Mock extension (additive, precedent Phase 6a):**
  `app/test-fixtures` `MockOpts` gains scripted patch-build reply
  (manifests with `patch_files` incl. per-tag diffs) + bundle route;
  default (unscripted) stays empty patch build so existing tests are
  byte-identical.

### Files

| File | Action |
|---|---|
| `app/fetch/src/hyp.rs` | edit: `ManifestUrl.{compression,encryption}` tolerant fields; unit tests (string, number, absent spellings; unknown keys ignored). |
| `app/fetch/src/sophon/patch.rs` | edit: factor `manifests_from_build`; add `fetch_patch_manifests`; wrappers preserved; tests pin one-request + caps + bundle-trap (`diff_download` never fetched as a manifest blob — manifests still come from `manifest_download`). |
| `app/fetch/src/sophon/mod.rs` | edit: re-export `fetch_patch_manifests`. |
| `src/repair/plan.rs` | edit: single patch-build fetch deriving deletes + candidates; eligibility (`local ∈ diff_tags` of effective package); bundle fetch + candidate map into plan values; encryption/mode gates with one-time warns. |
| `src/repair/execute.rs` | edit: bundle temp cleanup after unit window. |
| `src/config.rs` / `src/repair/file/mod.rs` (`FileCtx`) | edit only if plan values need threading beyond Step 2's field (prefer plan-value threading; no new `RunCtx` flag — always-on decision). |
| `app/test-fixtures/src/lib.rs` | edit: additive mock patch-build + bundle scripting. |
| `tests/repair_offline.rs` (or the `repair` root's offline module per its header) | add: end-to-end patch-applied run (local tag in `diff_tags`, candidate wins estimate, source verifies → file patched, chunk route untouched for it); renamed-source run; source-corrupt ⇒ chunk fallback; mode-0 literal run; encryption-gated build ⇒ chunk run; `--update` trusted file never patched. |
| `docs/girpr/machine-contracts.md` | edit: new *Patch executor* heading (selection, gates, CopyOver table, ceilings, diagnostics counters, no-new-SUMMARY-keys statement) — pointer-first, contracts stated once here. |
| `README.md` | edit: short operator paragraph under *Update* (patching is automatic inside chunk updates when the server offers it for your version; failures fall back silently apart from log lines). |

### Commits (Step 3)

1. `feat(fetch): carry patch compression/encryption descriptors` —
   `hyp.rs` fields + tests. Gate: `cargo nextest run -p girpr-fetch`,
   clippy `-p girpr-fetch --all-targets -- -D warnings`.
2. `refactor(fetch): one patch-manifest fetch for deletes and diffs`
   — factor core, `fetch_patch_manifests`, wrappers; all existing
   `patch.rs` tests green unchanged (they are the regression pin).
   Gate: `cargo nextest run -p girpr-fetch -E 'test(patch)'` then
   full `-p girpr-fetch`.
3. `feat(girpr): wire patch candidates into the plan` — eligibility,
   bundle fetch/cleanup, candidate threading, mock extension.
   Gate: `cargo nextest run -p girpr --lib -E 'test(patch)'`,
   `cargo nextest run -p girpr --test repair`.
4. `test(repair): patch end-to-end and fallback paths` — integration
   cases above (the Step-2 commit-3 cases land here if the mock
   extension must precede them). Gate: `cargo nextest run --workspace`.
5. `docs(girpr): patch executor machine contract` — machine-contracts
   heading + README paragraph. Docs-only; gate is link/anchor check
   by reading (relative links resolve; headings named exist).

Sequential gates between steps: Step 2 starts only after Step 1's
commit 3; Step 3's coding starts only after Step 2's commit 2 (its
commit 3 may interleave with Step 3 commit 4 as noted). Never build
in parallel with another session; long gates run one at a time.

## Step 4 — Final review (separate session, no new features)

Checklist, each item checked against running code/tests, fixes only
as review commits:

- [ ] Panic audit: new crate has no `unwrap`/`expect`/`panic!`/
      unchecked indexing on server-derived paths (clippy `-D warnings`
      clean); `docs/girpr/panic-audit.md` gains rows or a pointer for
      the new hostile-input surface if the session judges it in scope
      (its sites table is girpr-binary sites; the crate's guarantee
      lives in its `lib.rs` header — decide and state).
- [ ] Format correctness: cover wire order and delta base re-verified
      against any obtainable oracle (upstream `patch.c` or `hdiffz`
      vectors); if Step 1 shipped without an oracle, this review
      either obtains one or records the residual risk explicitly in
      the crate header. Hand-encoder/decoder shared-misunderstanding
      risk is the named residual.
- [ ] Exact consumption everywhere: library end conditions; executor
      slice framing; bundle offsets bounds-checked against actual
      bundle length (a short bundle ⇒ fallback, never a panic/read
      past end).
- [ ] Ceilings: download reserve/settle on bundle fetch; write-ceiling
      trip ⇒ stop-not-fallback pinned by test; disk-estimate gate
      present; read-only modes never patch (`--dry-run`/`--check-only`/
      `--print-plan` byte-identical summaries — existing contract
      tests green).
- [ ] `DOWNLOAD_MODE_LDIFF` refusal untouched; `--update` trust and
      fingerprint untouched (no new fingerprint bit — always-on means
      no config surface changed; verify `CONFIG_REVISION` unchanged
      and justify in commit body).
- [ ] Deletes still last: no code path deletes a patch source before
      its publish; renamed-source case covered by test.
- [ ] Workspace hygiene: `cargo clippy --workspace --all-targets`,
      `cargo check --workspace --lib --bins --all-features`,
      `cargo nextest run --workspace` all green, run sequentially;
      `pwsh -File tests/scripts/clean-target-copies.ps1` after.
- [ ] Docs retirement: this plan file and
      `TEMP-hdiffpatch-port-findings.md` deleted; Phase-3 sketch in
      `TEMP-update-predownload-findings.md` updated to point at the
      shipped *Patch executor* contract; `docs/README.md` index rows
      updated in the same commit; crate `lib.rs` header carries the
      library contract (no README added).
- [ ] Deferred register (below) copied into `machine-contracts.md`
      *Deliberate simplifications* or the crate header as appropriate
      — nothing deferred is silently dropped.

## Deferred register (carried from findings; not in this build)

| Item | Trigger to revisit |
|---|---|
| zstd-compressed sections (feature-gated in-crate) | girpr gains a second game, or GI flips `compression` to 1 |
| Other compressTypes (zlib/lzma/bzip2/lz4…) | captured slice header naming one |
| SF20 (`HDIFFSF20`) | capture showing SF20 magic or new `patch_mode` |
| W26 window diffs / HDIFF19 directory diffs | service shape change (out of scope) |
| bsdiff4 / VCDIFF(xdelta3) | never sent by this service (out) |
| Diff creation (`hdiffz` side) | nobody — applier only |
| In-diff checksums | HDIFF13 has none; MD5 gates are the story |
| Multi-threaded patching | measured need only |
| In-place patching | nobody (temp sibling + rename stands) |
| `patch_mode=1` semantics | live capture; until then fallback |
| `encryption=1` diffs | live capture + known scheme; until then build-ineligible ⇒ chunk |
| Patch bundles in staging store; per-slice `Range` fetch | measured disk/wire need; v1 whole-bundle temp |
| Rename chains / rename-delete machinery | second measured pair showing chains (GI: 0 renames on both measured pairs) |
| Second-from-tag behaviour beyond GI/ZZZ measurement | captured evidence (selection logic here is tag-membership only, no single-tag assumptions) |
| Generalising girpr past GI (`Region` → game descriptor) | prerequisite owned by a future second-game plan |
| `SUMMARY` patch keys | a consumer appears; today diagnostics counters + log lines |

## Settled by this plan vs inherited

Settled here (findings left open): crate name/placement
(`crates/hdiffpatch` / `girpr-hdiffpatch`); public API shape and
error taxonomy; whole-slice raw-only gate; section-factory seam
(private, additive); hand-encoded vector method (hdiffz
unobtainable in-tree — investigated, above); executor home
(`src/repair/file/patch.rs` at `repair_one_file` dispatch, before
mode resolution; discard excluded); CopyOver mode/magic agreement
table (mode 1 and mode-2-non-magic both fall back); pure selection
in `app/repair-plan`; bundle fetch-once-to-temp with per-run cache
keyed by candidate reference (addressing to confirm at Step 3's
investigation gate); staging stays chunk-only in v1; always-on,
**no feature flag**; no new `SUMMARY` keys (diagnostics counters
only); rename handling = read `original_file_name`-or-rel, delete
nothing extra (sweeps own deletes, after publish).

Inherited unchanged: separateness, panic-free, raw-only, GI-first;
`DOWNLOAD_MODE_LDIFF` refusal; `--update` semantics; `StageTarget`
selection; deletes ordering; one-owner doc contracts.

## Open questions for the coordinator

1. **Bundle addressing** (Step 3 investigation gate): confirm from
   Starward/Collapse pinned sources whether slices live in one
   bundle per manifest. The plan codes to the stated default and
   isolates the risk to Step 3 plumbing, so this does not block
   Steps 1–2 — but if the coordinator already knows the answer,
   stating it removes the gate.
2. **Oracle availability**: `hdiffz`/upstream `patch.c` are not in
   tree or on this host's PATH. If the coordinator can supply a
   pinned `hdiffz` binary or upstream checkout for Step 1's optional
   cross-check, the shared-misunderstanding risk in Step 4 drops;
   otherwise Step 4 records it as residual risk behind the MD5 gates.
3. **Always-on vs opt-in** is settled above with rationale; flagged
   here only because it is the one user-visible behaviour decision
   (patching engages automatically for eligible files on chunk
   updates). Objection must come before Step 2 commit 2.
