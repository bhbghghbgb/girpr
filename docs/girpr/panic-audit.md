# Panic safety at server-derived sites in `girpr`

**Scope:** the manifest, parse, plan, scan and write paths — the places where a
value chosen by the server (or by a hostile local manifest) reaches arithmetic
(the `saturating_*`/`checked_*` helpers, `+=`/`-=` updates), indexing,
integer-width `as` casts, `unwrap`/`expect`, or `panic!`/`unreachable!`. Local
CLI parsing, logging and test-only code are out of scope unless they feed one of
those paths.

**Rule:** no `catch_unwind`. A server-derived value that can panic is converted
into a refusal (a per-file `anyhow::Error`, usually exit `2` metadata or exit `3`
write) or bounded with saturating arithmetic. A value that is a *local*
invariant stays an `unwrap`/`expect`/direct index, with the invariant named.

---

## 1. Sites and dispositions

Sites are named by file and symbol rather than by line number. "Origin" says
whether the value is server-controlled. A row is either a panic-capable site or
a non-panicking clamp in the same region; "Disposition" says which.

| Site | Value | Origin | Disposition |
|---|---|---|---|
| `app/fetch/src/sophon/stream.rs` `manifest_size_hint` | manifest `uncompressed_size` | server | **Guarded**: clamped to a bounded capacity before `Vec::with_capacity`, so a bogus size costs a reallocation, never an allocation panic. |
| `app/fetch/src/sophon/stream.rs` `fetch_manifest`'s protobuf parse (inside `try_fetch_verified_blob`) | manifest bytes | server | **Guarded**: `decode` returns `Result`; malformed bytes are a fatal failure (`Retry::Fatal`), not a panic. |
| `app/fetch/src/sophon/stream.rs` `HashingWriter::write` | network body length | server | `written.saturating_add`, `&buf[..n]` with `n` from the inner `Write` contract — **saturating + invariant**. |
| `app/fetch/src/sophon/stream.rs` `stream_body` (compressed-body sum) | network bytes | server | **Saturating**. |
| `crates/hyp-wire/src/lib.rs` `deserialize_number_from_string` (used by the HYP client) | JSON number/string sizes | server | **Guarded**: the untagged `IntOrStr` parses a JSON number into `i64` and a string into its text, then `FromStr` into the caller's numeric type, so an out-of-range or non-numeric spelling is a deserialization error rather than a wrapped negative; a negative that still parses is refused by `validate_chunk_ranges` or clamped with `max(0)`. |
| `app/repair-plan/src/plan.rs` `validate_chunk_ranges` | chunk `offset`, `uncompressed_size`, `compressed_size`, file `size` | server | **Guarded**: negative/overflow/past-size are `Err` → metadata exit `2`. `checked_add` guards the addition. |
| `app/repair-plan/src/plan.rs` `PlannedFile::layout` | chunk offsets/lengths | server | **Invariant**: runs after `validate_chunk_ranges` in `build_plan`; both operands are non-negative `i64`, and the tile cursor's `checked_add` cannot overflow in that range. |
| `app/repair-plan/src/plan.rs` `est_file_download_bytes` | chunk `compressed_size` | server | **Saturating**. |
| `src/repair/phases/manifest.rs` `ManifestFetches::next_ordered` | manifest result stream and selection index | local | **Invariant**: `results` is a `FuturesOrdered` built by mapping one fetch over `manifests` in selection order, so it yields exactly one result per selected manifest; `next` advances once per yield and `manifests[next]` names that same selection. The fan-out is bounded by a per-fan-out semaphore and the run-wide `ManifestBudget`. |
| `src/repair/reuse.rs` `survives` | local-manifest offset/size plus plan chunk offsets/sizes | server (local manifest and plan) | **Guarded**: the `nonneg` and `fits` leaf helpers clamp then `checked_add` the end; a source past the file is not live. `live` is collected here over the chunk list; its indexed uses in `scan.rs` and `file/inplace.rs` are **invariant** by that same base. |
| `src/repair/scan.rs` `all_chunks_download_bytes` and `est_file_download_bytes` | chunk `compressed_size` | server | **Saturating**. |
| `src/repair/scan.rs` `scan_plan`; `src/repair/file/inplace.rs` `attempt_inplace_inner` and `patch_chunks` | `dest_ok[i]`, `source_ok[i]`, `sources[i]`, `captured[i]`, `bad[k]` | server manifest/plan | **Invariant**: every vector is built from `file.chunks.len()` or from `dest_ranges`/`source_ranges` over the same chunk list in the same function; `bad` is a subset of valid indices. |
| `app/util-hash/src/md5.rs` `scan_reader` | range offset/length | server (plan/source ranges) | **Guarded/invariant**: ranges are interned per chunk; `offset + len ≤ 2^64-2` because both originate as non-negative `i64`; `[a..b]` is bounded by the block read (`b ≤ n ≤ buf.len()`); `order` indices come from `0..ranges.len()`. |
| `app/util-hash/src/md5.rs` `read_range` | chunk size | server | **Guarded + invariant by gate**: `usize::try_from(len)` and `try_reserve_exact` refuse a length that cannot be represented or reserved, with a short-read bail; the staged call is additionally gated on the scan proving the full range intact (`source_ok`), so a merely-declared huge size cannot reach it. |
| `src/repair/file/temp.rs` `chunk_end` | chunk `offset + uncompressed_size` | server | **Guarded**: `u64::try_from` + `checked_add`; failure is a per-file error. |
| `src/repair/file/temp/reuse_slice.rs` `try_reuse_slice` (reuse copy) | offset/size casts after the gate | server | **Guarded**: the caller's `chunk_end` gate precedes the casts; the copy and capture loops are the `girpr-util-io` `copy_bounded` / `capture_bounded` leaves, where the remaining count is bounded by the `min` and the read. |
| `src/repair/file/mod.rs` `copy_within`/`zero_fill` | chunk length/offset | server | **Invariant**: offsets stay within `i64` range, so `src/dst + done` cannot overflow `u64`; the `girpr-util-io` `copy_within_bounded` / `zero_bounded` leaves bound each loop step by `COPY_BUF` and a successful read/write. |
| `src/repair/plan.rs` `publish_plan` (`disk.as_ref().expect`) | disk plan for the report | local | **Invariant**: `disk` is `Some` exactly when `--print-plan` or `--plan-out` is set, the same condition under which `build_and_assert_plan` built it; each `expect` in `publish_plan` is reached only under that condition. |
| `app/lock/src/lib.rs` `may_write_body` (`head[..read]`) | lock-file body prefix | local | **Invariant**: `read` is the count returned by `File::read` into the fixed-size `head` buffer, so `read <= head.len()`; the slice is bounded by the read. |
| `src/repair/scope/report.rs` `DiskPlan::from_figures` (called by `DiskPlan::new`) | file `size` (server) and on-disk length (local) | server + local | **Saturating** (`est_write_bytes`, `est_extra_bytes`, `saturating_sub`, peak `saturating_mul`). |
| `src/repair/scope/report.rs` `PlanDocument::new` (`disk.for_id(...)`) | disk-plan entry for each planned file | local | **Invariant by construction**: `DiskPlan` has no `Default` and no public constructor besides `DiskPlan::new`, which pushes exactly one entry per `plan.iter()` in plan order. A hand-built short table, constructible only inside the module, falls back per file to the unresolved `inplace`/`0` figure instead of panicking or shifting another file's figures. |
| `src/repair/scope/report.rs` `PlanTotals::new` (`max_chunk_bytes`) | chunk `compressed_size` | server | **Guarded**: `max(0)` before the `u64` cast; `max()`/`unwrap_or(0)` is total, so a corrupt size cannot panic. |
| `src/repair/file/inplace.rs` `staged_payload` | chunk `uncompressed_size` | server | **Saturating**: a corrupt sum can only overstate the payload (an over-cap file demotes to ordered) and never wraps below the per-job cap. The pool's admission test is the exact difference (`charge > limit - held`), so a saturating charge cannot overflow into a false pass or a false wait, and an unlimited pool admits it without arithmetic. |
| `src/repair/plan.rs` `estimate_download` fold | per-file estimates | server-derived | **Saturating**. |
| `src/repair/purge.rs` `finish_plan` (`total_bytes`) | on-disk sizes | local | **Saturating**; `apply_purge` counters are local file sizes, not server values. |
| `app/report/src/ledger.rs` `Meter` counters | counters | local | **Saturating compare-and-swap**. |
| `app/hdiffpatch/src/**` (`apply`, `varint`, `error`, `lib`) | diff-slice bytes; declared new/old/section sizes, cover lengths, RLE run lengths | server | **Guarded by the crate's internal panic-free invariant** (pointer row, by decision at final review): the crate's `lib.rs` header owns this surface in full — fixed buffers allocated once, checked `u64`/`i128` arithmetic, varints capped at ten bytes, no allocation from a declared size, every malformed shape an `Error` — including the internals now exposed `pub` workspace-internally (signatures and semantics unchanged), and the hostile suite in `app/hdiffpatch/tests/vectors.rs` pins it. The girpr-binary sites that hand it streams are dispositioned in the rows below; this document does not restate the crate's own audit. |
| `app/hdiffpatch/src/apply.rs` `SectionReader::read`/`refill` (`pos`/`fetched`/`cache_begin`/`cache_end += n`) | declared section lengths | server | **Invariant**: served `n` is at most `remaining = len - pos` (the `want` min) and at most the cached count, and fetched `n` at most `len - fetched`, so `pos`/`fetched` stay `<= len <= u64::MAX`; cache indices stay within the fixed `SECTION_CACHE_SIZE` window by the same mins; seek offsets are `checked_add(base, fetched)`. |
| `app/hdiffpatch/src/apply.rs` RLE `add`/`skip` buffer slices (`buf[filled..filled + take]`, `scratch[..step]`) | RLE run lengths | server | **Invariant**: `take`/`step` are min'd against the remaining buffer/scratch length before any index; `filled` advances only by a taken amount. |
| `app/hdiffpatch/src/apply.rs` `bases[index]` / `sections[index]` | section index | local | **Invariant**: indices are the `SECTION_*` constants or an `enumerate` over the same four-pair array. |
| `src/repair/file/patch.rs` `SliceClip::read` (`buf[..want]`) | slice `offset`/`length` (manifest `diff_offset`/`diff_length`, cut in `execute.rs`) | server | **Guarded**: `remaining` is `saturating_sub`; `want = min(remaining, buf.len())` precedes the cast and the index, so neither can truncate or overrun the buffer. |
| `src/repair/file/patch.rs` `SliceClip::seek` | applier seek targets derived from header-declared section bases | server | **Guarded**: targets resolve in `i128`, then `u64::try_from` plus `checked_add` against the slice start; an outside-window target is an `InvalidInput` io error the applier surfaces as `Error::Io` (fallback), never a wrap. |
| `src/repair/file/patch.rs` `attempt_patch` slice window | `offset + length`; fetched bundle length | server | **Guarded**: `checked_add` on the end, and `metadata().len() >= end` is required before any clip exists; the fetch half bounds the same pair against the bytes that actually arrived (`fetch_patch_bundles`). |
| `src/repair/file/patch.rs` mode-2 magic prefix (`prefix[..read]`) | slice bytes at `offset` | server | **Invariant**: `read` accumulates only counts returned by `read` into the remaining 8-byte buffer, so `read <= 8`; the applier re-checks the magic inside the slice window regardless. |
| `src/repair/file/patch.rs` `copy_literal` scratch sizing (`COPY_BUF.min(length as usize)`) | slice length | server | **Guarded**: the `min` bounds the allocation by `COPY_BUF` even if the cast truncated on a narrower `usize` (the 64-bit-host assumption of §4 applies); a copy that lands short is refused by the `total != length` check. |
| `src/repair/execute.rs` `fetch_patch_bundles` slice cut | `diff_offset`/`diff_length`; declared `diff_file_size` reserve/cap | server | **Guarded**: non-negative gate, then `u64::try_from` and `checked_add`, with `end <= actual_len` required before a slice source exists — the bound is the store blob's verified length on a hit (metadata length exactly the declared size plus a streamed-MD5 gate before slicing; a mismatch unlinks the blob corrupt and falls through to the miss download) and the gated temp's exact written length (== declared size) on a miss; the reserve/cap size is `nonneg(...)`-clamped. Bundle identity parse/agreement happens at derivation (row below), not here. |
| `app/fetch/src/sophon/stream.rs` `try_stream_raw_file` | body bytes against the declared-size cap | server | **Saturating**: `written`/`consumed` advance with `saturating_add`; the crossing piece is counted, then refused, and never reaches the sink. |
| `src/repair/plan.rs` `derive_patch_candidates` | manifest paths, `patch_mode`, diff sizes/offsets | server | **Guarded**: target and rename-source spellings are `clean_rel`-validated before any candidate exists; `patch_mode` outside `{0, 2}` is excluded; the derivation does no arithmetic or casts on the size/offset fields — the fetch and executor rows above dispose of those. The bundle store identity (`bundle_identity`) parses `diff_file_md5` with `Md5::try_parse_hex` and refuses negative `diff_file_size`: unparseable, negative, or cross-candidate-disagreeing declarations degrade to an unstageable bundle (`identity: None`, warned once), never a panic or a guessed key. |

---

## 2. Invariants

Every server field that reaches arithmetic is checked at plan time
(`offset`/`size`/range overflow), clamped (`manifest_size_hint`), or saturated
(every sum that can exceed `u64`). Every direct index is into a vector whose
length is established in the same function or the same plan, not by the server.
An out-of-range number in `deserialize_number_from_string` is a deserialization
error rather than a wrapped negative size; a value that fits but is negative is
still refused by the plan or clamped with `max(0)`. The plan-time range gate
covers the temp-file overflow path. In production the file-task window is
bounded by the unit executor `repair::jobs::run_units` (one `--jobs`-bounded
window over units); `join_file_tasks` in `src/repair/file/mod.rs` is the
whole-plan driver used as a test seam, not the production bound.

---

## 3. Tests that pin the refusals

- `girpr_repair_plan::plan::tests::malformed_chunk_ranges_are_refused_at_plan_time`
  — negative size/offset, `offset + size` overflow, range past file size.
- `girpr_repair_plan::plan::tests::a_zero_length_entry_declaring_a_chunk_is_refused_at_plan_time`
  — the zero-length/range intersection.
- `girpr_repair_plan::plan::tests::an_overflowing_download_estimate_saturates`.
- `repair::scan::tests::an_overflowing_estimate_saturates_instead_of_panicking`.
- `repair::scope::report::tests::an_overflowing_write_estimate_saturates_instead_of_panicking`.
- `repair::scope::report::tests::a_short_estimate_slice_falls_back_to_a_saturating_per_file_estimate`.
- `md5::tests::read_range_refuses_a_length_it_cannot_reserve` (the
  `girpr-util-hash` lib target) — the `try_from`/`try_reserve_exact` guard on the
  staged read.
- `repair::file::inplace::tests::an_overflowing_staged_payload_saturates` and
  `the_staged_payload_boundary_saturates`.
- Integration: `a_hostile_chunk_range_refuses_every_read_only_mode_before_it_runs`
  in `tests/repair_scan.rs` and
  `a_hostile_manifest_saturates_the_plan_figures_instead_of_panicking` in
  `tests/repair_plan.rs`.
- Zero-length probes:
  `a_legitimate_empty_file_passes_every_mode_untouched` and
  `an_empty_file_with_a_non_empty_digest_is_refused_by_the_md5_gate`.
- Patch surface: the `girpr-hdiffpatch` hostile suite in
  `app/hdiffpatch/tests/vectors.rs` (every proper prefix, bad magic,
  compress-type bounds, varint overflow/mid-varint EOF, section-size
  inconsistencies, covers out of bounds, output overruns, RLE
  malformations, trailing bytes, huge declared sizes — all `Err`, none
  panicking), the `SectionReader` sliding-window tests in
  `app/hdiffpatch/src/apply.rs` and `apply_seeks_the_diff_stream_per_window_not_per_byte`
  in `vectors.rs`,
  `repair::file::patch::tests::patch_slice_clip_reads_and_seeks_relative_to_the_slice`,
  and `repair::file::patch::tests::patch_write_ceiling_trip_stops_without_falling_back`.

---

## 4. What this does not cover

- A fuzz target over manifest parsing/planning — the evidence is the source
  sites above plus the hostile cases, not exhaustive input generation.
- Non-`x86_64` `usize` widths: several casts assume a 64-bit host, so this
  audit does not extend its claims to narrower `usize` targets.
- Panics from third-party crates (`reqwest`, `zstd`, `prost`, `walkdir`) on
  hostile bodies; those are wrapped at their `Result` boundary, but their
  internals are not covered here.
