# Update / predownload — Phases 1–2 implementation record; Phase 3 seed

**Status.** Phases 1 (chunk staging) and 2 (`--update` trust-skip) are
implemented in commits `40318dc7..e500e0c5`, plus this final docs commit
which rewrites this record and archives the live re-probe. Phase 3
(patch/LDIFF executor) remains deferred by decision. The contracts for
what shipped are owned by `docs/girpr/machine-contracts.md`; this file is
history and rationale only, per the one-owner rule in `docs/README.md` —
it restates no contract in full and is not a second contract copy.

## What shipped

Pointer-first; each item names its owning contract heading:

- **Staging store** — layout, validation/exit matrix, lock order,
  read-only purity, stage target, stage-only and pre-stage population,
  consume seam, ceilings and report keys: `docs/girpr/machine-contracts.md`,
  *Staging store*. Operator summary: `README.md`, *Staging*.
- **Update operation** — the trust guarantee table (including the
  corrupt-but-version-correct trusted file passing silently while
  `config.ini` bumps), identity rule, degradation, tag-keyed deletes and
  the fingerprint bit: `docs/girpr/machine-contracts.md`, *Update
  operation*; record format in `docs/girpr/fast-resume.md`. Operator
  summary: `README.md`, *Update*.
- **Flags and exits** — flag spellings are owned by `--help` (indexed in
  `README.md`, *Flags*); exit classes by `docs/girpr/machine-contracts.md`,
  *Exit codes*. The new surface is `--staging-dir`, `--stage-only`,
  `--predownload` and `--update`; unflagged runs stay byte-identical in
  their `SUMMARY`/`PLAN`/plan-out surfaces.
- **Deliberately unchanged** — the `DOWNLOAD_MODE_LDIFF` refusal, the
  `ManifestUrl` fields dropped in `app/fetch/src/hyp.rs`, and the
  launcher's `predownload=` config key (never written or cleared; an
  existing key is preserved).

## Deviations from the findings' recommendations, and plan-vs-code resolutions

Grouped by area; each entry states what was recommended or first written,
what shipped, and why.

### Stage target and population

- **Explicit `--predownload` stage target (D1), behind-live allowed.**
  The findings left the Phase 1 target undecided (main-only vs both
  packages). Shipped: an explicit `StageTarget` — `main` by default,
  `--predownload` selects the `pre_download` package, stage-only-scoped
  (every other spelling is exit 1, never silently `main`). Behind-live
  runs (`local ≠ main.tag`, or no local version) are allowed with one
  warning naming all three tags, rather than copying the launcher UI's
  at-live gate: chunk staging is any-version, and patch eligibility
  stays `diff_tags`-gated for a future Phase 3.
- **Stage-only + pre-stage population, not tap-population.** The store
  is populated by a `--stage-only` run and by a best-effort pre-stage
  pass before the unit window of a consuming repair/`--update` run —
  not by tapping the unit window's own downloads. A blob fetched by the
  unit window's network path is therefore not published to the store;
  the pre-stage pass is the population point, and the network fallback
  is the backstop when it fails.
- **`effective_local_build` is selection-aware.** The accessor as first
  written (`target_local_build.unwrap_or(local_build)`) contradicted the
  widening rule: a selected target whose local leg under the predownload
  package settled unserved must widen to "nothing reusable locally", not
  borrow `main`'s local manifests under the wrong package. Resolved in
  code: when a target was selected the accessor returns
  `target_local_build` exactly (possibly `None`); only an unselected run
  reads main's local build. One serving package per target, no
  cross-package mixing.

### Update trust and deletes

- **Fingerprinted `--update` as an operation.** Rather than conflicting
  `--update` with the resume modes, the trust bit joined the
  `Fingerprint` (`update_trusted`, `CONFIG_REVISION` 1 → 2): `--resume`
  restores it, a differing bit is a named mismatch, and trusted files
  never become recorder rows. The operation is exactly a plan filter, a
  narrowed delete sweep, the fingerprint bit, and degradation to plain
  repair when no old manifest is available — never a refusal.
- **Tag-keyed deletes carry an extra availability condition.** The
  narrowed (from-tag) patch deletes apply only when trust is actually
  available: `--update` passed, a local version is known to key on, **and**
  `effective_local_build.is_some()`. On a `-202`/failed local build the
  run is plain repair, so today's union-all-tags sweep applies unchanged
  (a `-202` local build would otherwise key deletes on a version whose
  manifests were never served).
- **Old-only stale paths are gated on `update_trusted` alone.** The
  stale list gains the old-file map's keys iff `ctx.update_trusted` —
  not on trust availability — because when degraded the map is empty by
  construction, so the extra input is a no-op exactly when it must be.
- **Key spellings (D7).** As approved and shipped: PLAN `staged_chunks=`,
  `staged_bytes=`; SUMMARY `staged_hits=`, `staged_bytes=` (stage-only:
  `staged_bytes=` only); SUMMARY `trusted=`, `trusted_bytes=` under
  `--update` only. Definitions live in *Staging store* / *Update
  operation* above.

### Store and fetch mechanics

- **Negative-size keys are unstageable.** An identity with a negative
  size names no blob: `present` reads it absent, `publish` refuses it,
  and enumeration skips every spelling a negative (or over-`i64`) size
  would need. Such a chunk simply always falls back to network.
- **`publish` replaces; no-clobber applies only to the marker.** Blob
  publish is a replacing rename (a second gated temp over an existing
  complete blob wins — finals are absent-or-complete, and two writers
  are serialized by the store lock besides). The no-clobber publish is
  reserved for the marker write, where losing the race to a foreign
  writer re-reads and validates the winner instead of clobbering it.
- **Fetch tap shape.** `ChunkFetch` gained a `'t` lifetime carrying the
  compressed tap as `dyn ChunkSink + Send`; the tapped body loop is
  `stream_body_with_context_tapped`, and the staged decode helper
  (`decode_staged_chunk`) *mirrors* that loop piece-for-piece rather than
  sharing a factored core — the two loops are kept in sync by comment
  and by tests, in exchange for not bending the async path's deadlines
  and retry discipline around a synchronous file reader. The staging
  decoded sink is `HashingWriter<DiscardSink, …>`: a plain
  `HashingWriter<io::Sink>` does not meet the `ChunkSink` bound (the
  digest leaf's blanket impl needs a restart that sinkhole writes must
  ignore), so `DiscardSink` is the restartable no-op sinkhole.
- **Enumeration starts pre-metadata.** The plan-time store enumeration
  is spawned before the metadata fetch (local I/O only, creates
  nothing) and awaited after the manifest fan-out, so it overlaps both
  instead of serializing after them. Dropping the handle on an early
  metadata failure merely detaches a read.
- **Scan staged threading goes through `estimate_download`.** The scan
  itself reads the install and takes no staged input; the staged set
  threads into the *estimate computed from* the scan (or the unscanned
  fallback) via `estimate_download`, which intersects the staged set on
  every path (temp, inplace, discard, unreached) exactly as the
  unscanned predicate does.
- **`local_maps_from_files` is the one-walk helper.** The reuse map and
  the old-file identity map are folded in a single cleaned walk of the
  local manifests, so the two maps can never disagree about which rels
  exist.

### Executor and reporting

- **The staging executor owns a `DecodePool` and installs its own
  limits.** `run_staging` builds its own `DecodePool` and calls
  `install_run_limits` before the first unit (the same install the unit
  window performs), so pre-stage reservations are bounded by
  `--max-download-bytes` even though the pass moves no ticks; the unit
  window's later install writes the same values over it.
- **Ceiling-stopped units are not failures.** A unit stopped by the
  download ceiling is neither a tick nor a failure in either mode; the
  stop marker is the run's reason. A stage-only run's exit follows:
  any failed blob is exit 3 and outranks a ceiling stop (exit 5,
  `stopped=--max-download-bytes` still recorded).
- **Stage-only `SUMMARY` comes via `apply_staging_flags` only.** The
  stage-only early return sets its staged keys through the same
  `apply_staging_flags` helper as every other return path (stage-only:
  `staged_bytes=` only, never `staged_hits=`), so no return path can
  forget the keys.
- **A second stage-only run reports `staged_bytes=0`.** Blobs already
  present at plan time are excluded from the work list, so there are no
  units to tally; the figure is the Σ over units ending present, which
  is empty. (The "found already present" tally arm remains for the
  definition's totality under the lock.)
- **Plan-half `SUMMARY` seeding (6b).** The staged keys are seeded at
  `0` in the plan half, beside the trusted pair, so the plan-half early
  returns (`--print-plan`, ceiling refusals) and check-/purge-only runs
  under staging report them; the execute half's `apply_staging_flags`
  overwrites them from the atomics.
- **Diagnostics counters are internal-only, log-line pinned.** The two
  new counters (`staging_populate_failures`, `staged_corrupt_fallbacks`)
  have no `SUMMARY` spelling by design; their observable surface is the
  warning log lines ("prestage failed; …", "staged blob failed gate ->
  network"), which the integration tests pin verbatim.

### Test-found fixes and the live probe

- **Mock extensions (6a) exposed two production bugs.** The integration
  step extended the offline mock additively (a distinct `pre_download`
  package with a predownload-only local build, tag-keyed patch deletes,
  per-chunk fail-first-N 500 scripting). The new pins then found and
  fixed two mechanism bugs minimally: the inplace-window staged fold
  dropped staged chunk accounting (`chunks_staged` / `staged_bytes`
  were not folded on that path), and the check-only/purge-only early
  returns never applied the staged `SUMMARY` flags. Both fixes are in
  the integration commit; the pins stay as regression tests.
- **Revision-1 seeding adaptation.** The rev-1 record test does not
  write an old wire format; it seeds a current record under
  `--fast-resume` and edits the stored `config_revision` meta row to 1.
  That pins the shipped behaviour (discard + fresh under
  `--fast-resume`, usage refusal with the record kept under `--resume`,
  refusal naming "config revision 1") without freezing a dead format.
- **Live `pre_download` re-probe (2026-12-13T21:56:23.624626+00:00).**
  Read-only `getGameBranches` on both regions (hk4e_global launcher
  `VYTpXlbWo8` / game `gopR6Cufr3` at `sg-hyp-api.hoyoverse.com`;
  hk4e_cn launcher `jGHBHlcOq1` / game `1Z8W5NHUQb` at
  `hyp-api.mihoyo.com`), via the stdlib-only checker archived with this
  record: both regions still answer `main.tag=7.2.0`,
  `diff_tags=[7.1.0, 7.0.0]`, `pre_download=null` (HTTP 200 each). No
  capture was taken — there is no package to capture — and the archived
  record (`docs/archive/update-predownload-live/README.md`, with
  `probe_branches.py` and the metadata-only `capture_pre_download.py`)
  states the null result and how to capture when the branch appears.
  The predownload plumbing therefore remains validated against mock
  packages only; see Open items. **Addendum (2026-12-14T03:08:33+00:00):**
  the branch appeared later the same day on both regions
  (`pre_download` tag 7.3.0, `diff_tags=[7.2.0, 7.1.0]`,
  `branch=predownload`) and was captured metadata-only into the same
  archive tree (patch + chunk build JSON, patch manifests, slice
  statistics): every field still reports `compression=0` /
  `encryption=0` with raw-section HDIFF13 Patch slices and literal
  CopyOver, and `getBuild(pre_download, tag=7.2.0)` serves the
  identical build/manifests as main's latest — so the shipped
  target selection and target-local resolution match the live shapes
  at the at-live position. The behind-live warning path remains
  mock-validated only; see the archive record's capture section.

## Measured results carried over (pre-implementation)

Carried over unchanged from the pre-implementation research: one pair
only (7.1.0 → 7.2.0, hk4e_global + hk4e_cn), measured from the
2026-11-27 capture bundle and the 2026-12-14 live probe. Phases 1–2 did
not re-measure these figures.

| | chunk-diff wire | patch/LDIFF wire |
|---|---:|---:|
| changed files | 18,602,018,221 B | 4,138,236,182 B (Patch slices only) |
| added files | 4,169,121,925 B (compressed) | 4,286,250,680 B (literal slices, uncompressed) |
| **total** | **22,771,140,146 B** | **8,424,486,862 B** |

Patch wire is **37% of chunk wire** for this pair — but the entire saving is
on *changed* files (patch slices are 22% of chunk-diff there); on added files
patch is ~3% *worse* (literal uncompressed copies vs compressed chunks).

## Phase 3 revival sketch

How the patch/LDIFF executor would land after Phases 1–2, against the
seams now shipped. Nothing here is built. Correction (2026-12-14,
[`TEMP-hdiffpatch-port-findings.md`](TEMP-hdiffpatch-port-findings.md)):
the patch executor is an optimisation *inside* `DOWNLOAD_MODE_CHUNK`
updates — the local tag being in `diff_tags` is its gate, exactly as the
target-choice bullet below already assumed — not a
`DOWNLOAD_MODE_LDIFF` mode. The `DOWNLOAD_MODE_LDIFF` refusal is
unchanged and needs no relaxation for Phase 3; the legacy LDIFF package
path (whole-archive delivery) remains out of scope. The applier itself
is decided: a manual HDIFF13 port built as a separate standalone
library crate (see the applier bullet below and the linked findings
record, which carries the live cross-game evidence and the missing-
features register).

- **Executor home and method selection.** A patch path beside the sink
  seam — a new patch executor module consuming `SophonPatchManifest`
  entries — with per-file method selection: patch a file only when the
  patch beats chunk-diff for that file **and** the source verifies
  **and** temp space fits the plan estimate; any patch failure falls
  back to the chunk writers (Collapse-style downgrade). The consume
  seam in `write_downloaded_chunk` (`src/repair/file/temp/sink.rs`) is
  where that chunk fallback plugs in, not where patching happens.
- **Target choice (already shipped).** `StageTarget` and the
  `effective_*` accessors select the package — `main` for
  update/repair, either package for a stage-only run. Phase 3 inherits
  this unchanged: within the selected package, a patch build iff
  `local ∈ target.diff_tags`, else chunk latest + local-under-target.
  `--update` + patch mode would target `main`; a future
  `--update --predownload` spelling is a new decision, not an extension.
- **Manifest plumbing to add then.** `ManifestUrl` in
  `app/fetch/src/hyp.rs` must learn `compression`/`encryption` (still
  dropped today, deliberately, in Phases 1–2) plus the
  `patch_mode`/SF20-vs-HDIFF13 gate; a `fetch_patch_manifests` sibling
  of the patch-deletes fetch returning decoded patch manifests (entry
  caps already exist). The `DOWNLOAD_MODE_LDIFF` refusal does **not**
  relax: Phase 3 runs inside chunk mode (first paragraph of this
  sketch). Live evidence scoped per game (2026-12-14 probe in
  [`TEMP-hdiffpatch-port-findings.md`](TEMP-hdiffpatch-port-findings.md)):
  GI serves raw-section HDIFF13 with `compression=0` and literal
  CopyOver slices, so a GI-first applier needs no decompressor; HSR
  and ZZZ already serve `patch_mode=2` with per-section zstd — a
  documented extension, not a hypothetical.
- **Applier.** Decided: a manual pure-Rust HDIFF13 port, created and
  treated as a **separate standalone library crate** — its own
  workspace crate depending on no `girpr` internals, girpr consuming
  it as a path dependency — scoped first to what GI serves (raw
  sections, literal CopyOver). Not a vendored-C FFI and not the
  `hdiffpatch-rs` crate as a dependency; rationale, live evidence,
  and the missing-features register are in
  [`TEMP-hdiffpatch-port-findings.md`](TEMP-hdiffpatch-port-findings.md).
  Upstream test vectors are required either way.
- **Staging interaction.** Bundles stage whole first (whole-bundle
  waste measured 1.000; `Range` per slice is a space optimisation, not
  a network one). Whether the staging store gains a second blob kind
  for bundles or stays chunk-only is undecided — decide when Phase 3
  is designed.
- **Ordering.** Stage → commit (publish) → delete: parallel stage with
  read-only sources and temp siblings behind a source hash gate, then
  publish, then server deletes for the from-tag plus inferred renames
  minus every target path, sequential and last. Zero renames were
  measured on 7.1.0 → 7.2.0, so rename machinery stays out until a
  second pair shows chains.
- **Captures still needed.** The live `pre_download` validation event
  happened on 2026-12-14 (see the addendum above and the archive
  capture section): metadata-only, so chunk-manifest bodies for
  7.2.0 → 7.3.0 — and with them a second pair's chunk-diff figure —
  remain uncaptured. A `gircap` patch-body capture extension is
  needed only if Phase 3 proceeds; the standalone applier library's
  own tests instead use upstream-`hdiffz`-generated vectors (see
  [`TEMP-hdiffpatch-port-findings.md`](TEMP-hdiffpatch-port-findings.md)).

## Open items

Carried forward, not closed by Phases 1–2:

1. **Live `pre_download` capture.** Done 2026-12-14 (addendum above):
   both regions published tag 7.3.0 with `diff_tags=[7.2.0, 7.1.0]`;
   `compression=0`/`encryption=0` everywhere, HDIFF13 raw-section
   Patch slices, literal CopyOver, zero renames, and target-local
   chunk builds answering under the `pre_download` package. Archived
   in `docs/archive/update-predownload-live/` (capture section).
2. **Second version pair.** All patch-vs-chunk figures rest on the
   single 7.1.0 → 7.2.0 pair; rename chains and second-entry
   `diff_tags` behaviour remain unmeasured. The 2026-12-14 capture
   adds the patch side of 7.2.0 → 7.3.0 (slice totals and zero
   renames there too) but no chunk-diff figure, since chunk-manifest
   bodies were not fetched.
3. **`compression=1` / SF20 sighting procedure.** No GI build has
   shown compressed HDIFF13 sections or SF20 — but other games of the
   same company already serve them in zstd form (`patch_mode=2` on
   HSR/ZZZ, `compression=1`), measured 2026-12-14 in
   [`TEMP-hdiffpatch-port-findings.md`](TEMP-hdiffpatch-port-findings.md).
   For GI, if a future manifest advertises either, capture it
   (metadata + Range samples only) before designing around it; SF20
   remains unsighted anywhere.
4. **Store eviction / TTL policy (S3).** Deliberate simplification S3
   in `docs/girpr/machine-contracts.md`, *Deliberate simplifications*:
   temp sweep and corrupt-unlink only; stale blobs are reclaimed by
   deleting the store manually.
5. **Diagnostics counters have no `SUMMARY` spelling.** Deciding one
   waits until a consumer appears; today the warning log lines are the
   pinned surface.
