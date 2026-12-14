# HDIFF13 patch applier — port findings and rationale (Phase 3 seed)

**Status.** Research record for the Phase 3 applier decision. Nothing
here is built and nothing here is an implementation plan: the library
design and the `girpr` wiring are planned in separate sessions. When
Phase 3 ships, its operator contracts move to
`docs/girpr/machine-contracts.md` and the library's own documentation
to its crate `lib.rs` header (per `docs/README.md`, library crates
have no README); this file then becomes history. The executor sketch
this decision feeds is the *Phase 3 revival sketch* in
[`TEMP-update-predownload-findings.md`](TEMP-update-predownload-findings.md),
corrected 2026-12-14 to match what follows.

## Decision: a manual HDIFF13 port, as a separate standalone library

The applier will be a **manual pure-Rust port of the HDIFF13
single-file format**, created and treated as a **separate standalone
library crate**:

- **Separate crate, decided now.** The port is its own workspace
  crate — not a module inside the `girpr` binary, `girpr-fetch`, or
  the repair tree. girpr consumes it as a path dependency. (Exact
  crate name and `crates/` vs `app/` placement are left to the
  planning sessions; separateness itself is not up for re-decision.)
- **No girpr knowledge.** The crate depends on `std` (+ any
  feature-gated decompressor, below) and on no `girpr-*` crate, no
  Sophon/protobuf/HTTP types, and no report, ledger, or ceiling
  types. It operates on streams — an old-data reader, a diff-slice
  reader, a new-data writer — and knows nothing of bundles, manifests,
  tags, renames, or deletes. Those remain executor concerns in girpr.
- **Panic-free on hostile input, by construction.** A diff slice is
  server-derived bytes; the crate returns `Result` errors for every
  malformed shape and never panics, aborts, or pre-allocates from a
  declared size. This is the crate-level form of the rule in
  [`panic-audit.md`](panic-audit.md), and it is a design constraint,
  not a testing hope: bounded buffers, checked arithmetic, exact
  end-of-stream validation.
- **Decompression is feature-gated and additive.** The raw-section
  core builds with no decompressor dependency. A compressor becomes
  a cargo feature of the crate when (and only when) a served format
  needs it — see *Missing features*.
- **Tested standalone.** Upstream-generated vectors (`hdiffz` at the
  compress types in scope) and malformed-slice refusals live in the
  crate's own tests, runnable without the girpr pipeline. Upstream
  attribution (MIT, sisong/HDiffPatch) is retained in the crate.

Rationale for separateness, beyond hygiene: the applier is the one
Phase 3 component with a precise external specification and a
hostile-input surface; isolating it lets it be fuzzed, vector-tested,
and reused without dragging the repair pipeline along, and keeps any
future decompressor dependency quarantined behind a feature instead
of inside the shipped binary's always-on graph.

## Why not the alternatives

| Option | Why not |
|---|---|
| Crate dependency on `hdiffpatch-rs` (TwintailTeam) | A pure-Rust HDIFF13-capable implementation exists, but as a dependency it fails girpr's constraints: git-only install (no crates.io release located; its README installs by git), single-author/14-commit history, a path-based `apply() -> bool` public API that prints to stderr, crate-private streaming internals, `expect`-heavy core paths that panic on malformed slices (incompatible with the panic-audit rule above), and unconditional C-backed `bzip2`/`liblzma` dependencies for formats this service never sends. Vendoring and hardening a fork costs the same work as porting the needed subset, with a worse API. It remains useful as a cross-check oracle. |
| Vendored sisong C (`patch.c`) via `cc` + FFI | Byte-exact upstream semantics, but requires an `unsafe_code` exception (the workspace denies it), a C compiler in the build, and a hand-written unsafe stream-callback shim — the riskiest surface available. Both reference launchers in this tree likewise ended at managed ports: Starward's HPatch is a pure managed C# patcher for HDIFF13/SF20/v1 (NuGet `Starward.HPatch`), and Collapse's HDIFF13 path runs through the managed SharpHDiffPatch derived patcher. girpr's single-binary distribution argues the same way, harder. |
| Spawning `hpatchz` | No embeddable Rust packaging found (`hdiff-update-core` wraps the binary plus its own signing/manifest scheme — wrong shape, still needs the binary). Build-time binary download (Starward's old publish flow) is a supply-chain and AV problem. |
| The game's bundled `hdiffz.dll` | Version- and signing-coupled to the install being repaired, absent for stage-only/predownload targets, and FFI-unsafe anyway. |

The manual port's cost is bounded precisely because the needed
format subset is small (next sections) and optimised by the upstream
reference implementations a port can be checked against, all MIT.

## The format a port implements (HDIFF13, single-file)

From upstream `libHDiffPatch/HPatch/patch.c` in sisong/HDiffPatch
(`read_diffz_head`, `_patch_decompress_cache`, `patchByClip`):

```
"HDIFF13&" <compressType cstring> varint(newSize) varint(oldSize) varint(coverCount)
           4 × (varint uncompressedSize, varint compressedSize)
           -- sections in order: covers, rleCtrl, rleCode, newDataDiff
           -- compressedSize == 0 ⇒ section bytes are raw; else one
              independent decompress stream for that section
```

- **Varints** (`hpatch_unpackUIntWithTag`): big-endian 7-bit groups.
  The first byte carries `7−tagBit` value bits plus a continuation
  bit; later bytes carry 7 bits plus bit 7. tagBit 0 = plain sizes,
  tagBit 1 = signed old-position delta (sign in the top bit),
  tagBit 2 = RLE (top two bits are the run type).
- **Covers** are one interleaved stream in HDIFF13: per cover, a
  signed old-position delta, a literal `copyLength`, a `coverLength`.
  The delta base is the previous old position **plus the previous
  cover length** — the legacy v1 serialized format uses separate
  streams and a different base; a port must not conflate them.
  HDIFF13 is the only one of the two this service sends.
- **Output loop** (output order): `copyLength` literal bytes from
  `newDataDiff`, then `coverLength` bytes of
  `old[oldPos..] + delta` (wrapping u8 addition); after the last
  cover, a literal tail to `newSize`. The RLE delta stream spans
  *every* output position — literal segments consume and discard
  their delta bytes.
- **RLE runs**: fill-0, fill-255, fill-byte (byte from the code
  stream), or copy-code-bytes; run length is `unpack(tagBit=2)+1`.
- **End conditions**: exactly `newSize` bytes produced, all four
  sections exactly consumed, slice exactly consumed. HDIFF13 carries
  no internal checksum; integrity gates (source and target MD5) are
  the executor's, as they already are for chunk writers.

## Live evidence (2026-12-14, metadata-only)

Probe bounds matched the archived captures: `getGameConfigs` /
`getGameBranches` JSON, `getPatchBuild` JSON, the small patch-manifest
blobs, and ≤64-byte Range samples at slice starts. No whole bundle
and no game asset was downloaded. Game/launcher ids came from the
Starward id tables
([`GameId.FromGameBiz`](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.Core/HoYoPlay/GameId.cs#L33),
[`LauncherId.FromGameBiz`](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.Core/HoYoPlay/LauncherId.cs#L39));
the archived `capture_pre_download.py` is the method template (the
session probe scripts were not retained in-tree; endpoints and bounds
above reproduce the run). Global probes at 18:52 UTC, CN spot-checks
(hkrpg, bh3) at 19:02 UTC, same day.

| Game | Mode | `diff_tags` | `patch_mode` | `diff_download.compression` | Slice shape |
|---|---|---|---|---|---|
| GI (`hk4e_*`, archived 2026-12-14 capture) | CHUNK | 2 tags | 0 | 0 | Patch: raw `HDIFF13&`, `compressType=""`. CopyOver: literal file bytes |
| HSR (`hkrpg_global/cn` 4.7.0) | CHUNK | 1 tag (`4.6.0`) | 2 | 1 | Patch and CopyOver both `HDIFF13&zstd` per-section; CopyOver is HDIFF13 against empty old |
| ZZZ (`nap_global` 3.4.0) | CHUNK | 2 tags | 2 | 1 | As HSR; 350 patch manifests; CopyOver slices identical across from-tags |
| HI3 (`bh3_global/cn`) | CHUNK | none | — | — | Empty patch build; no patch path exists |

Parsed header samples (one per shape):

- GI Patch: `compressType=''`, new=1,570,091, old=1,524,164,
  covers=7,886, sections `(26981,0)(22502,0)(33606,0)(633699,0)` —
  all raw; header plus sections exactly tile the slice. GI CopyOver
  slice bytes are the file itself (`Blk` magic; slice length ==
  target size).
- HSR Patch: `compressType='zstd'`, sections
  `(3480,3032)(2863,2013)(5396,5239)(147241,143563)`. HSR CopyOver:
  old=0, covers=0, `rleCtrl=(4,0)` raw while `newDataDiff` is zstd —
  per-section independence confirmed in the wild.
- ZZZ Patch (214,702,039-byte target): covers=97, `newDataDiff`
  dominates — the streaming-block shape.

Renames (`original_file_name != file`): GI 0 and ZZZ 0 on the probed
pairs; **HSR game field 1,436** (content-addressed `.block` names).
Rename handling is therefore an executor requirement for HSR, not an
applier feature: the library reads whichever old stream it is handed;
which path that is, and when the old path is deleted, stay in girpr.

Reference-launcher behaviour the decision leans on, at the pins in
`.gitmodules`: Starward gates the patch path on the local tag being
in `DiffTags`
([`ChunkUpdateStep`](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Step/ChunkUpdateStep.cs#L48))
and treats `patch_mode` 0/1 sourceless slices as literal copies,
otherwise HDIFF13
([`ChunkUpdateStep`](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Step/ChunkUpdateStep.cs#L187),
matching the proto comment
[`Sophon.proto`](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Sophon.proto#L40));
Collapse instead sniffs the slice magic to tell a literal CopyOver
from an empty-old HDIFF13
([`IsChunkActuallyHDiff`](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/Hi3Helper.Sophon/SophonPatchAsset.Update.cs#L682)).
The port's executor-side rule (documented in the Phase 3 sketch)
combines both: `patch_mode` as the manifest-level gate, magic
sniffing plus exact-consumption validation as the slice-level check,
chunk fallback on any mismatch.

## GI-first scope: what the first build must support

`girpr` supports exactly one game today (`Region` in
`crates/model/src/region.rs` is the three `hk4e_*` regions), so the
first implementation is scoped to what GI serves. The applier must:

- parse and validate the HDIFF13 header (magic; bounded
  compressType string; section sizes consistent with the slice
  length) before producing output;
- decode varints at tagBits 0/1/2 with overflow and end-of-input
  checks;
- apply **raw sections only** — `compressType` must be empty and
  every `compressedSize` zero; anything else is an error the
  executor downgrades to chunk writing, never a hard failure;
- stream covers and RLE without materialising either, in bounded
  memory, interleaving literals and old-data adds in output order,
  with old/new bounds checked per cover and exact consumption
  enforced at the end;
- apply patches against a possibly-empty old stream through the
  same loop (no special case), so the shape is ready for mode 2.

Everything else this service family sends is documented below as
missing, with its trigger. CopyOver-literal handling needs no
applier code beyond ordinary bounded copying (the slice *is* the
file, gated by the usual MD5), so whether it sits in the library or
the executor is a planning detail, not scope.

## Missing features register

Deliberately **not** in the first build. "Trigger" is the evidence
that should reopen the item; until then each is a per-file fallback
to chunk writing, never a run failure.

| Missing feature | Needed by | Status / trigger |
|---|---|---|
| zstd-compressed sections (`compressType="zstd"`, per-section) | HSR, ZZZ — already live | Documented extension: feature-gate it in the crate when girpr gains a second game, or earlier if GI flips `compression` to 1. The section-reader seam is designed so this is additive. |
| Other compressTypes (zlib, lzma/lzma2, bzip2, lz4, … in upstream's plugin set) | Nobody observed | Unsighted in this service. Trigger: a captured slice header naming one. |
| SF20 (`HDIFFSF20`, single-stream) | Nobody observed | Unsighted in this service (upstream's newer `-SD` format). Trigger: capture showing SF20 magic or a new `patch_mode`. |
| Window diffs (HDIFFW26), directory diffs (HDIFF19) | Nobody | Sophon patch builds are single-file slices. Out of scope unless the service changes shape entirely. |
| bsdiff4 / VCDIFF(xdelta3) compatibility | Nobody | `hpatchz` reads them; this service never sends them. Out. |
| Diff creation (`hdiffz` side) | Nobody | Applier only; girpr never manufactures patches. |
| In-diff checksums (SF20/W26 carry them) | Nobody | HDIFF13 has none; source/target MD5 gates are the executor's existing writers' job. |
| Multi-threaded patching | Perf only | Single-threaded streaming first; revisit only on measured need. |
| In-place patching (old path == new path) | Nobody | The executor writes a temp sibling and renames, as both launchers do. |
| `patch_mode=1` semantics | Unknown | Grouped with 0 (direct copy) in Starward's proto comment, but never observed live. Until captured: unsupported ⇒ fallback. |
| Encrypted diffs (`diff_download.encryption=1`, `password`) | Nobody observed (0 on all probed games) | Unsupported ⇒ fallback. Trigger: a live `encryption=1` capture plus a known scheme. |
| Renames, deletes, bundle/predownload staging | HSR renames; all games' deletes | **Not library features at all** — executor/store policy in girpr (the applier is handed an old stream and a slice). Listed here so the boundary is explicit: the wiring plan owns them. |
| Generalising girpr past GI (game descriptor replacing the GI-only `Region`, ZZZ's 350 manifests / per-character audio fields) | HSR/ZZZ/HI3 support | Prerequisite work outside the applier, owned by whatever plan adds a second game. HI3 additionally has no patch path to support. |

## Risks and open questions

- **Hand-port correctness** is the main risk, mitigated three ways:
  upstream MIT reference logic to check against, `hdiffz`-generated
  vectors in the crate's tests (raw first, zstd when that feature
  lands), and exact-consumption validation plus the executor's
  whole-file MD5 gate — a subtly wrong applier cannot publish bad
  bytes, it can only fall back to chunk writing for a file.
- **Server shape change** (GI flipping to `compression=1`, a new
  `patch_mode`, SF20): every such shape is a fallback trigger, and
  the capture procedure in the Phase 3 sketch's open items governs
  reopening design. The feature-gated section reader is the
  prepared seam for the likeliest change (zstd).
- **Performance**: a streaming byte-add loop is expected to be
  ample next to network/disk, but it is unmeasured until built;
  multi-threading is registered missing above rather than assumed.
- **Second-from-tag behaviour** is measured for GI and ZZZ (two
  `diff_tags`) but HSR currently publishes one; executor selection
  logic should not grow HSR-only assumptions from a single-tag world.

Volumes carried over from the earlier record still frame the
executor's per-file choice — on GI 7.1.0 → 7.2.0 the patch wire was
37% of the chunk wire overall (22% on changed files, ~3% worse on
added files) — see *Measured results* in
[`TEMP-update-predownload-findings.md`](TEMP-update-predownload-findings.md).
Those figures justify *having* the executor; they are not the
applier's contract, and they do not transfer to other games without
their own measurement.
