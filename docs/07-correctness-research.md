# Correctness research — findings and assumptions

**Checkout:** `0d3090f0` (branch `main`) · **Date:** 2026-12-10 ·
**Method:** six parallel read-only audits (CLI/config/limits, repair writers,
fetch/proto/network, purge/post/persistent, lock/fast-resume/report,
tests/tools/docs), then independent re-verification of the load-bearing claims
in this checkout. No code was changed for this report; every finding below
needs validation at implementation time. Line numbers are to this checkout.

This document contains **only assumptions and findings**. It is not a plan.

---

## Assumptions

- **A1 — Threat model is mixed.** Most server-derived values are treated as
  hostile-testable (the panic audit in `docs/06` already assumes this), but a
  fully compromised CDN/master-key is out of scope: several findings
  (C-03, N-15, N-16) are only worth fixing if malformed-but-plausible server
  data must fail cleanly rather than abort. Validate this per finding.
- **A2 — Windows is the primary target; NTFS semantics hold.** Case-insensitive
  path identity, 8.3/reserved names, and `FILE_SHARE_DELETE` defaults are
  assumed. Findings that only bite on Unix (FIFO blocking, lock-file unlink)
  are marked as such.
- **A3 — The disk is a slow HDD on `E:` and cannot be changed.** Timing and
  mtime findings must be fixed in code/tests, not by moving temp/target.
- **A4 — `cargo nextest` is the supported runner** (one process per test);
  `cargo test` threaded behaviour is a secondary contract. Several findings
  (T-02…T-05) only bite under `cargo test`.
- **A5 — README "Machine contracts" is the authority** for flags, exit codes
  and `SUMMARY` keys (README:174-176). Where code and README disagree, the
  finding records both sides; which side is *correct* must be decided when
  implementing.
- **A6 — Existing tests may pin buggy behaviour.** A test citation in a finding
  means "this behaviour is pinned", not "this behaviour is right".
- **A7 — No fuzzing was done.** "Reachable" means reachable by constructing the
  input by hand from the code path, not observed in the wild.

---

## Findings

Severity is a suggestion for triage, not a verdict: **H** = can corrupt data,
delete wanted files, or abort the process on plausible input; **M** = wrong
result/exit code or hang on plausible input; **L** = waste, misleading
diagnostics, latent API hazard, or malformed-input-only.

### Network, fetch, dispatcher (`app/fetch`, `app/dispatch`, `crates/hyp-wire`, `crates/retry*`)

- **N-01 (H) Brotli unwrap trusts the unauthenticated header size.**
  `app/dispatch/src/metadata.rs:76-85,121-124,133-139`. `decompressed_size`
  is converted to `usize` with no upper bound, then
  `Vec::with_capacity(decompressed_size)` + unbounded `read_to_end`; the size
  check runs only afterwards. The header is plaintext and not covered by the
  master-key pin (`metadata.rs:173-186`, pin is on the master blob only) nor
  by RSA (payload only, `:109`). A tampered header claiming `i64::MAX` panics
  on capacity overflow / aborts on allocation failure instead of returning a
  `DispatchError`; a brotli bomb OOMs before the post-check can reject it.
  Reachable via preset fields unwrapped before any content pin
  (`metadata.rs:394-407`). Tests (`metadata.rs:450-467`) cover only small
  happy-path sizes.
- **N-02 (H) Buffered JSON/manifest reads have a time bound but no byte bound.**
  `app/fetch/src/hyp.rs:437,543` — `timeout(30s, resp.bytes())` with no size
  cap; a fast origin streams gigabytes inside 30 s. Same shape at
  `app/fetch/src/persistent.rs:148-167` (`MAX_MANIFEST_BYTES` 16 MiB at `:52`
  checked only after full buffering, then `body.to_vec()` at `:167` doubles
  peak) and `src/repair/persistent.rs:111-141` (dispatcher/meta fetch).
  Contrast the sophon blob path, which caps as bytes arrive (see Negatives).
- **N-03 (M) Protobuf entry-count amplification inside the 64 MiB byte caps.**
  `app/fetch/src/sophon/stream.rs:44-59,146-153`; `patch.rs:118-120`. Caps
  bound decompressed *bytes*, not entries: an empty chunk entry is 2 wire
  bytes but an ~88-byte struct, so a 64 MiB decompressed manifest decodes
  toward ~3 GiB retained heap before any count/range validation;
  `fetch_manifest` returns `m.chuncks` unvalidated (`:58`).
- **N-04 (M) No idle/total timeout on streamed bodies — trickle stall hangs.**
  `app/fetch/src/sophon/stream.rs:179-217,587-627`;
  `app/fetch/src/persistent.rs:418-442`. Only a 10 s *connect* timeout exists
  (`hyp.rs:350`). A server dripping bytes below the caps stalls the attempt,
  its budget slot and its file worker indefinitely.
- **N-05 (M) Hotfix mid-body transport failure is `Fatal` — no retry, no alternate.**
  `app/fetch/src/persistent.rs:399-410,430-431,591-605`. Every
  `stream_hotfix` error (transport piece, write, over-size — folded into one
  `anyhow` error) becomes `Retry::Fatal`, and since it is not `NotFound` the
  alternate URL is never tried. Connect errors and retryable statuses do
  retry (`:376-391`); a connection dropped mid-body — classified retryable
  for chunks at `stream.rs:638-641` — aborts here.
- **N-06 (M) `FuturesOrdered` retention defeats the manifest budget bound.**
  `app/fetch/src/sophon/patch.rs:99-125`; `src/repair/phases/manifest.rs:118-132,163-168`.
  A future holds its permit only until it *completes*; its parsed result is
  then retained in `FuturesOrdered` until all earlier selections settle. With
  a slow first manifest, siblings complete and accumulate resident decoded
  bodies, contradicting `manifest.rs:116-117`. The persistent path solved
  this with `Budgeted` byte charges (`persistent.rs:205-216`); chunk/patch
  fan-outs do not use it.
- **N-07 (M) Dispatcher URL: values substituted unencoded; validation is any-match.**
  `app/dispatch/src/url.rs:133-136,155-185`. (a) Sequential
  `replacen("{0}").replacen("{1}").replacen("{2}")` lets a substituted value
  containing a later placeholder steal it (probe: `version="X{2}Y"` →
  `version=XSEEDVALY…&dispatchSeed={2}`); the server-supplied version tag
  (`query_version`, `:108-110`) is spliced raw, so `7.2.0&key_id=99` injects
  parameters. (b) `validate_dispatcher_url` passes if *any* pair matches
  (`:175-177`): duplicates, extra params, wrong `version`/`dispatchSeed`,
  `http://` scheme, wrong path and fragment-moved version all pass probes,
  contradicting the module claim (`url.rs:6-8`) that a template change is "a
  loud error". Host/userinfo/port forcing (`:143-148`) is correct. Tests
  (`tests.rs:248-337`) are happy-path only.
- **N-08 (M) `pinned_seed` accepts malformed versions, rejects equivalent ones.**
  `app/dispatch/src/metadata.rs:304-326`. `.take(3)` before filtering empties
  accepts `"7..2"`, `".7.2"`, `"7.2.0&evil=1"`, `"7.2.0{2}"` (probes) while
  `"07.02"` fails closed even though `minor_version` (`dispatch.rs:109-119`)
  parses leading zeros; the patch component is ignored, feeding N-07's raw
  version string.
- **N-09 (M) Stamp resolution: order-dependent dedup, dropped rows, unvalidated path.**
  `app/dispatch/src/metadata.rs:209-226,380`. `Vec::dedup()` (`:219`) removes
  only *consecutive* duplicates: the same `MetadataPath` separated by another
  wanted row gives a spurious "preset entries" refusal, separated by an
  other-region row is accepted. `filter_map` (`:216`) silently drops rows
  with missing/non-string `MetadataPath`. The returned path is concatenated
  unvalidated (`{METADATA_BASE}/{config_file}`), so `../../x.json` escapes
  the `metadata/v3/stable/` prefix (same host; downstream pinning limits
  blast radius). Tests cover single happy rows only (`tests.rs:365-375`).
- **N-10 (M) Derived CDN URLs allow `..` climbing via unchecked hash/`remote_name`.**
  `app/dispatch/src/dispatch.rs:276-278,303-314`; `app/dispatch/src/proto.rs:219-223,230-247`.
  Only non-emptiness is checked (no hex charset; any-length hash accepted).
  Probe (shared `append_path_segments`/`url` push): segment `"../evil"`
  climbs a level, `".."` pops `client`, escaping the intended
  `output_<rev>_<hash>/client…` prefix on the CDN host. Mitigation: responses
  are still version/codename checked and MD5-gated from the same descriptor
  (not independent authenticity). Related: `exe_stem` (`metadata.rs:427-432`)
  strips only `.exe`/`.EXE`; `".exe"` alone yields an empty stem.
- **N-11 (M) `stream_chunk_to` has no absolute chunk-size ceiling.**
  `app/fetch/src/sophon/stream.rs:463-466,620-626`. `expected`/`max_compressed`
  come verbatim from caller-declared sizes (production clamps negatives to 0
  but a huge declared size passes; plan validation bounds ranges only by the
  also-declared `file.size`). A colluding manifest+CDN expands a chunk to
  disk-fill scale under a formally "capped" limit. Manifest fetches (hard
  64 MiB) do not have this problem.
- **N-12 (L/M) Retcode classification coupled to payload shape.**
  `app/fetch/src/hyp.rs:567-602`. The full `Wrapper<T>` must deserialize
  before the retcode branch; a non-zero retcode whose `data` is not
  `T`-shaped becomes a generic fatal, losing retry classification and the
  `-202 → SophonNotFound` mapping (`:584-588`). The `get_node` path correctly
  parses retcode from a generic `Value` first (`:460-497`).
- **N-13 (M) Latest-manifest content not validated at fetch/manifest phase.**
  `app/fetch/src/sophon/stream.rs:44-59`; `src/repair/phases/manifest.rs:181-212`.
  Overlaps/gaps, duplicate chunk ids, zero-size chunks, negative
  `compressed_size` and invalid `uncompressed_md5` pass this layer;
  downstream `validate_chunk_ranges` rejects only negative/overflow/past-end.
  Shape problems surface later as whole-file MD5 failures *after* in-place
  writes, rather than a metadata error (exit 2).
- **N-14 (L) Retry/classification waste and inconsistency.**
  (a) All `send()` errors retry, including deterministic invalid-URL /
  redirect-loop errors (5 attempts; redirect loop multiplies), stringified
  as `"http {e}"` losing the reqwest chain (`hyp.rs:499-502,604-607`;
  `persistent.rs:132-135,376-379`; `stream.rs:179-184,587-590`).
  (b) 3xx without `Location` is treated as success on JSON/blob paths
  (`hyp.rs:424,534`; `stream.rs:190-192` gate on `error_for_status_ref`),
  while the persistent manifest fetch uses strict `is_success()`
  (`persistent.rs:138`). (c) Empty/garbage manifest checksums mismatch
  forever (`stream.rs:224-231`; `digest_matches` is `eq_ignore_ascii_case`,
  `app/chunk-verify/src/lib.rs:184-186`) and burn 5 re-downloads, unlike the
  persistent descriptor mismatch which is `Fatal` (`persistent.rs:170-172`).
  (d) Deterministically over-cap manifest bodies are retried 5×
  (`stream.rs:213-215` maps `Content` to `Retry` for manifests; the chunk
  path correctly makes it fatal, `:640`).
- **N-15 (L) Dispatcher/protobuf small print.**
  `sign` key required but value never verified (`dispatch.rs:203-222`);
  CDN bases from protobuf may be `http://` or carry userinfo/port/query/
  fragment (`dispatch.rs:162-183`), no hygiene comparable to
  `build_dispatcher_url`; `parse_descriptor` is first-row-only with
  `BomPolicy::Keep` so a BOM'd descriptor fails closed (documented).
- **N-16 (L) Prefetch edges.** `app/dispatch/src/prefetch.rs:53-99` —
  stamp-before-master spawns a wasted second stamp fetch; drop-join waits
  unboundedly for a hung fetcher (trait carries no deadline); poisoned mutex
  in `take_pending` (`:30-32`) silently detaches the thread.
- **N-17 (L) Budget accounting is wrap-prone and hint-based.**
  `app/fetch/src/budget.rs:92-97,141-147` — `fetch_add` charge vs saturating
  peak; `Drop` uses `fetch_sub`. Unreachable with product callers' clamped
  hints; peak bytes are only as honest as server size hints.
- **N-18 (L) Retry-leaf latent APIs.**
  `crates/retry/src/lib.rs:93-101` — `Schedule::exponential` accepts
  NaN/negative factor/jitter unvalidated (backoff behaviour ranges panic →
  zero-wait hot loop; product constants sane at `app/fetch/src/retry.rs:44-49`).
  `retry_after_delay` (`:60-70`) compares whole seconds (sub-second `max`
  would only honour `"0"`; product max is 30 s).
  `crates/retry-driver/src/lib.rs:126-129` — a custom schedule returning
  `None` delay retries immediately with no wait.
- **N-19 (L) Number-string trim inconsistency.**
  `crates/hyp-wire/src/lib.rs:108-120` — `deserialize_number_from_string`
  parses the string form *untrimmed* (`" 42 "` rejected; fatal for
  `ManifestFile` sizes, `hyp.rs:277-280`) while `IntOrStr::as_u64/as_i64`
  (`:47-60`) trim and accept. `+42` accepted by both.
- **N-20 (L) Sophon fetch small print.**
  (a) `select_manifests` can push a duplicate manifest when it both passes
  `keep_manifest` and appears in `audio_langs`
  (`app/fetch/src/sophon/filter.rs:41-54`); unreachable with canonical audio
  sets, but the heuristic uses byte length not chars (`:28`) and server-array
  duplicates are never deduped. (b) Reuse map validates ranges against
  *declared* `f.size` and drops invalid-MD5 chunks silently
  (`app/fetch/src/sophon/map.rs:192-194,202-203`) — wasted work only; the
  slice is re-hashed downstream (`src/repair/file/temp.rs:518-556`).
  (c) Blob-id check (`stream.rs:814-850`) rejects literals but percent-encoded
  separators (`%2f`) survive the same-origin/prefix assertion (MD5 gate is
  the backstop) and a lone `"."` id resolves to the prefix URL itself.
  (d) First-element selection `launch_configs[0]`/`game_branches[0]`
  (`hyp.rs:624-636`); `game.biz` checked only when present/non-empty
  (`metadata.rs:288-294` in `src/repair/phases/metadata.rs`) — documented
  tolerance, test-pinned. (e) `production_bases` maps any non-`"mihoyo"` host
  key to overseas (`hyp.rs:722-731`); unreachable today
  (`crates/model/src/region.rs:92-98`). (f) Mode-refusal path skips draining
  the version read (`src/repair/phases/metadata.rs:309-314`).
- **N-21 (L) `crates/request-url` latent shapes.**
  `crates/request-url/src/lib.rs:32-51` — `push_pair` picks `?`/`&` by
  searching the whole string (fragment-bearing bases misbehave),
  `build_query_url` double-slashes a leading-`/` path,
  `replace_query_value` (`:57-71`) matches literal keys only. In-tree callers
  pass clean bases. `crates/digest/src/stream.rs:178,280` — plain `+=`
  counters overflow only past 2⁶⁴ bytes (completeness only).

### Repair writers, reuse, scan, check (`src/repair/file*`, `reuse`, `scan`, `app/util-io`, `app/chunk-verify`)

- **R-01 (H) Multi-piece upward in-file copies corrupt their own source.**
  `app/util-io/src/lib.rs:59-88,100-122`; `src/repair/reuse.rs:145-149`;
  `src/repair/file/mod.rs:1018-1040` (`PIECE` = 512 KiB);
  `src/repair/file/inplace.rs:572-586`. `copy_bounded`/`Positioned` always
  copy forward piece-by-piece. For `src < dst < src+len` and `len > PIECE`,
  the first write overwrites unread source bytes (scaled-down probe,
  piece=4, src=0, dst=2, len=12 → `0,1,2,3,2,3,6,7,6,7,10,11` instead of
  `0..11`). The final whole-file MD5 (`inplace.rs:846-904`) normally catches
  it and the redo path downloads, so it wastes reuse rather than silently
  promoting — but bytes are copied and counted settled from a corrupted
  source. Existing util-io tests (`app/util-io/src/lib.rs:261-315`) cover
  single-piece upward and multi-piece downward/exact overlap, **not**
  multi-piece upward.
- **R-02 (M) Temp mode never fills coverage gaps; tail gaps fail permanently.**
  `src/repair/file/temp.rs:226-286,946-959` vs in-place gap-fill + `set_len`
  at `inplace.rs:603-610`. Temp iterates chunks only, never zero-fills layout
  gaps, and sets final length only for oversize truncation (`:202-205`).
  Interior holes read as sparse zeros on a fresh temp but a tail gap (or a
  positive-size file with no chunks) leaves `_tmp` short; promotion bails on
  `LengthMismatch` **without deleting the temp**, so retries resume the same
  chunks and fail the same way forever. Final gates prevent wrong promotion.
- **R-03 (M) Salvage rule unsound for overlapping chunk layouts.**
  `src/repair/reuse.rs:25-33,134-150`; `app/repair-plan/src/plan.rs:376-401,488-496`;
  `src/repair/file/inplace.rs:504-530,572-586`; `src/repair/scan.rs:261`.
  The rule assumes disjoint destinations "validated at plan time", but
  validation only bounds each range within the file (overlaps allowed, warned
  at `:488`). Counterexample ascending `A[0,100) B[50,60) C[60,70)`,
  C-source at 90: rule calls C live (`90 >= 60`) but A already overwrote
  `[90,100)`. Wrong bytes copied/counted reused; MD5/redo usually saves the
  file, but estimates undercount and accounting overstates settled writes.
- **R-04 (M/L) Malformed-manifest skips ignore declared size.**
  `src/repair/file/inplace.rs:272-275`; `src/repair/file/temp.rs:85-92`;
  `src/repair/file/mod.rs:278-286` (length checked against the *scan's*
  `file_len`, not `file.size`); contrast fresh gates at
  `app/chunk-verify/src/lib.rs:235-248`. In-place also opens with
  `create(true)` (`app/repair-policy` mode resolution;
  `src/repair/file/mode.rs:71-78`), materialising a 0-byte file before scan.
  Harmless for consistent manifests (MD5 preimage fixes length); for
  `size=100, md5=empty-file-MD5` a missing/empty file reports `Skipped`.
  Modes diverge on this malformed pair.
- **R-05 (M) `--check-only --scan` trusts stale digests (documented, MD5-gate bypass).**
  `src/repair/phases/check.rs:9-16,568-571`; `src/repair/jobs.rs:502-510`.
  Any available scan verdict is selected with only a fresh length check — no
  `reusable_verdict` mtime guard (the repair writer has one,
  `src/repair/file/mod.rs:203-288`). A same-length change after the plan scan
  reports clean/exit 0; a stale absent verdict reports damage for a since-fixed
  file. Pinned by the unit test at `check.rs:1374-1395`. README's
  `--check-only`/`--scan` rows carry no caveat (only `REPAIR_FLOW.md:1062-1064`
  notes it). Also see T-11.
- **R-06 (L) Scan sweep unchecked `offset + len`.**
  `app/util-hash/src/md5.rs:266,280`; `src/repair/reuse.rs:186-198`
  (`entry.offset as u64` — a negative hand-built offset becomes huge, comment
  acknowledges); `app/chunk-verify/src/lib.rs:82-92`. Production local-map
  rejects negatives; reachable via hand-built maps/plans incl. dry-run paths
  that skip validation (`src/repair/file/mod.rs:767-769`). Debug panic /
  release wrap; task panic handling counts failure, never promotes.
- **R-07 (L) Leaf/hand-built inconsistencies (production validation rejects first).**
  (a) Tile verdict: `crates/chunk-layout/src/lib.rs:275-313,334-336` records
  `Negative` without clearing `gapless`; `tile([(0,-5)],0)` reports tiled.
  `app/repair-plan/src/plan.rs:65-80,110-125` filters negative chunks before
  tiling. (b) Negative `file.size as u64` casts at `src/repair/file/temp.rs:115,202-205,946`
  and `src/repair/phases/check.rs:569,572` (in-place uses `nonneg`).
  (c) `compressed_size` never range-validated (`plan.rs:376-401` checks
  file size/offset/uncompressed only): negatives clamp to 0 in
  estimate/reservation (`crates/chunk-cost/src/lib.rs:47-49,113-124`;
  `temp.rs:784-819`) and fail later at stream time instead of plan-time
  exit 2. All fail safe, deferred.
- **R-08 (L) Staging read/seek/allocation errors abort instead of downloading.**
  `src/repair/file/inplace.rs:448-462` — only a staged hash mismatch falls
  through to download; `read_range(...)?` propagates. Contrast temp reuse
  fallback at `src/repair/file/temp.rs:518-556`. A persistent capture
  allocation failure can fail a file the streaming download path could repair.
- **R-09 (L, Unix) FIFO/special-file targets block opens.**
  `app/repair-policy/src/lib.rs:109-118` resolves non-regular targets to temp
  (rename intended), but `src/repair/scan.rs:433-443`,
  `src/repair/file/temp.rs:41-54` and `src/repair/phases/check.rs:518-523`
  `File::open` first — opening a FIFO read-only blocks until a writer appears,
  occupying the slot. Requires an externally replaced special file.
- **R-10 (L) Silent/latent writer paths.**
  `src/repair/jobs.rs:698` repair fold catch-all `_ => {}` (tick budget counted,
  no counter moves — unreachable with current dispatch);
  `src/repair/file/inplace.rs:220-231` root-open error detail shown only at
  DEBUG level, user fallback warning generic (`file/mod.rs:865-869`).
- **R-11 (documented limitation) No power-loss durability sync.**
  Temp `flush()` + rename (`temp.rs:276,980`); in-place `flush()`
  (`inplace.rs:610`); no `sync_all`/parent-dir sync under `src/repair`.
  Rename is process-atomic; post-crash durability is not guaranteed.
  Coarse/backdated-mtime residual for the reusable-verdict guard is likewise
  documented at `src/repair/file/mod.rs:177-184,203-288` (see also S-04).

### Purge, stale sweep, post-phase, persistent (`src/repair/purge.rs`, `phases/post.rs`, `persistent*`, `app/util-path`, `app/util-ini`)

- **P-01 (H) Dangling symlink/junction escape in `contained_join`.**
  `app/util-path/src/path.rs:462-485,558-577`. `PathRoot::join_clean` treats
  `canonicalize` `NotFound` on the leaf as "missing leaf" and checks only the
  resolved parent; a dangling link leaf pointing outside passes.
  `resolve_existing_prefix` likewise treats a dangling parent component as a
  missing lexical tail. The returned unresolved path is then used for
  `create_dir_all`/writes (`src/repair/phases/post.rs:242-246`;
  `app/util-path/src/atomic.rs:181-183`), so a dangling dir link can
  create/write outside the install. Existing-target links are refused;
  dangling ones are the hole. Related cache issue: resolved parents are
  cached for the root lifetime (`path.rs:356-363,435-451`) — a cached dir
  replaced by a link mid-run widens the TOCTOU window (writes go through the
  live returned path).
- **P-02 (H) Stale sweep: case-sensitive live exemption; no purge keep-set.**
  `src/repair/mod.rs:1128-1154` (`build_stale_list` — verified in this
  checkout: exact-string `HashSet` and `live.contains(path)`); sink at
  `src/repair/phases/post.rs:447-471`. On Windows a deprecated/patch entry
  `GAME/FOO.DAT` is not exempted by live `game/foo.dat` — same file, deleted.
  Dedup is also exact, so case-variant duplicates are both attempted. Purge
  correctly folds via `path_key` (`app/repair-plan/src/purge_values.rs:74-87`);
  the stale sweep does not. The sink has no keep-set beyond the live
  exemption + scope/containment (`post.rs:454-471`): a server path naming
  `config.ini`, `pkg_version`, a verification marker or a blacklisted file
  absent from live manifests would be deleted, bypassing purge rules 2–5
  (`src/repair/purge.rs:495-537`).
- **P-03 (M) Persistent AV relocation: exact-case check, lossy destination.**
  `src/repair/persistent_exec.rs:331-349,370-385,407-411`. Genuine hotfix
  protection is exact `r == &rel`; a case-variant on-disk hotfix can be
  misclassified as stranded and moved over its `StreamingAssets` counterpart.
  `rel_from` is lossy UTF-8 (`to_string_lossy` + slash rewrite + `clean_rel`);
  a non-UTF-8 AV name is copied to a different U+FFFD-named destination and
  the byte-exact source removed.
- **P-04 (M) Audio cache move checks source scope, not destination scope.**
  `src/repair/phases/post.rs:731-796`. Only cache/res *directory* rels are
  checked up front (`:731`), then each file's cache-side rel (`:787`); the
  destination `res.join(rel_path)` is never scope-checked. With
  `--exclude "Audio/res/sub/*"` a file can move into the excluded subtree.
- **P-05 (M) Refreshed `base_res_version_hash` marker can bypass scope.**
  Plan guard `src/repair/persistent.rs:415-447`; refreshed marker
  `:333-362`; publish `src/repair/phases/post.rs:182-215`. If the hash source
  is absent at plan time no marker exists for `scope_decision` to reject; if
  repair creates the source and scope excludes only
  `.../base_res_version_hash`, post still inserts/publishes it
  (`publish_bytes` checks containment/atomic-target only, not scope).
- **P-06 (M, documented v1 gap) Plain purge deletes prior hotfix assets.**
  `src/repair/purge.rs:35-48`; `src/repair/mod.rs:745-748,1038-1040`.
  Persistent expected rels join `PurgeKeys` only when the current run built
  persistent state. A later plain `--purge-after`/`--purge-only` keeps
  markers/mirrors by name patterns but arbitrary hotfix assets under
  `Persistent/`/`StreamingAssets/` are purge candidates.
- **P-07 (M) Audio move overwrites an existing `res` file without comparing bytes.**
  `src/repair/phases/post.rs:796-846`. Rename first; on failure the copy
  fallback temp+replaces and removes the source. A stale same-rel cache file
  overwrites the verified `res` file after the repair window; the later
  `config.ini` bump can still advance.
- **P-08 (L/M) `clean_rel` accepts control characters; exe-stem validation gap.**
  `crates/path-shape/src/lib.rs:99-114` (`Control` rejected only for
  `Strict`); `app/util-path/src/path.rs:140-148`. Girpr uses
  `Normalization::Normalizing`, so `\t`/`\n`/`\0` in server rels pass
  `clean_rel` and fail only at sink time instead of as bad metadata.
  `app/persistent-plan/src/placement.rs:143` exe-stem validation rejects
  `' '` but not tab/newline.
- **P-09 (L) Stale-sweep bytes bypass `--max-delete-bytes` (documented in code).**
  `src/repair/mod.rs:1673-1689`; `delete_stale` has no limit parameter. A
  large server stale list deletes more than the operator's ceiling while
  purge itself is checked. (README:210-211 states this exclusion.)
- **P-10 (L) Purge/stale do not clear read-only before unlink.**
  `src/repair/purge.rs:313-337` calls `remove_file` directly. On Windows a
  read-only orphan commonly fails, warns "left in place", and is not counted
  freed (safe), but planned totals/ceilings overstate what will be deleted.
  Persistent prerequisites do clear per path (`persistent_exec.rs:393-401`).
- **P-11 (L) Purge keep patterns over-keep (deliberate parity, space leak).**
  `src/repair/purge.rs:548-591` — basename-anywhere rules keep any
  `audio_lang_*`, `*_persist` (except `.tmp`/`versions_remote`), any name
  containing `_revision`, `ctable*`, `cache_versions*`, exact
  `ChannelName`/`ScriptVersion`/`PatchDone` in any dir. Orphans like
  `notes_revision.txt` survive forever.
- **P-12 (L/M) `config.ini` whitespace-only version shadows a real one.**
  `app/util-ini/src/ini.rs:108-117,64-68`. `game_version=` is rejected, but
  `game_version=   ` returns `Some("")` (rest non-empty before trim); with
  last-match-wins a trailing whitespace line overrides an earlier valid
  version, yielding empty local version (loses local-build reuse / bogus
  lookup).
- **P-13 (L/M) `config.ini` writer drops/migrates sections for BOM or commented headers.**
  `app/util-ini/src/ini.rs:51-58` (reader `BomPolicy::Keep`), `:513-537`
  (writer recognises a header only if trimmed line starts `[` and ends `]`).
  `\u{FEFF}[Launcher]` does not start with `[` after trim (FEFF is not
  whitespace); `[General] ; comment` does not end with `]`. Both are dropped
  as no-`=` lines; following keys land in the previous section on rewrite.
  The version reader also misses a BOM-prefixed first `game_version=` line.
- **P-14 (L) Persistent nondeterminism for case-colliding rels.**
  `app/persistent-plan/src/placement.rs:91-102`; `src/repair/persistent.rs:282-296` —
  `BaseIndex::new` folds a `HashMap`, first folded entry in hash order wins;
  case-variant rels with different MD5s can flip Omit-vs-ForcePersistent
  between runs. `app/persistent-plan/src/plan.rs:113-120` +
  `value.rs:95` — assets sorted by exact rel before folded-key `retain`, so
  for case-only duplicates the uppercase spelling sorts first regardless of
  manifest order, contradicting the "first row wins" comment (exact
  duplicates are stable first-wins).
- **P-15 (L) `clear_readonly` follows symlinks.**
  `app/util-path/src/readonly.rs:77-95` — `fs::metadata` + `set_permissions`
  both follow links; a symlink argument clears the *target's* bit. Contained
  existing-target callers mostly gate this; the leaf itself has no refusal.
- **P-16 (L) Persistent NDJSON BOM fails the whole manifest.**
  `app/persistent-plan/src/manifest.rs:56-62` (`BomPolicy::Keep`): one
  leading U+FEFF invalidates the first JSON row and aborts
  fetch/plan, unlike audio/config-list readers that strip BOM.
- **P-17 (L, acknowledged in code) Lossy/non-ASCII path keys.**
  `app/util-path/src/path.rs:181-227,247-286` — non-UTF-8 names collapse
  lossily (distinct invalid-byte names can collide); `path_key` folds ASCII
  only on Windows, so non-ASCII case variants (`Ä`/`ä`) stay distinct where
  NTFS may treat them as one file. Residual wrong-keep/wrong-delete edges.

### CLI, config, limits, logging, time (`src/cli.rs`, `src/config.rs`, `src/main.rs`, `src/logging.rs`, scope tier)

- **C-01 (M) Contradictory mode flags precedence-resolve instead of conflicting.**
  `src/cli.rs:287-317` (verified: `--check-only`, `--purge-only`, `--dry-run`,
  `--print-plan` declared with no `conflicts_with`). Pipeline:
  `--print-plan` returns before execution (`src/repair/mod.rs:363-365`), so
  `print-plan+check-only` exits 0 without checking and `print-plan+purge-only`
  never purges; check-only is tested before purge-only (`mod.rs:1399` vs
  `:1422`), so `check-only+purge-only` quietly becomes check-only (delete
  ceiling filtered out under check-only, `mod.rs:1238`). No combination tests
  exist. (`--dry-run` genuinely composes; the other three are mutually
  exclusive operations in the flow.)
- **C-02 (M) Empty `--game-path ""` means current directory.**
  `src/cli.rs:107-109` (any `PathBuf`), stored unchecked at `into_ctx`
  (`:492`). `Path::new("").join(x) == x`, so an unset script variable aims
  reads/purge/repair at the CWD instead of a usage error. Tests use `"."` or
  real temp dirs only.
- **C-03 (M) Endpoint overrides unvalidated; env fallback silent.**
  `src/cli.rs:331-343,518-519` (plain strings through);
  `src/config.rs:253-262` — `Some("")` wins over env, only *empty* (not
  whitespace) env values filtered, non-UTF-8 `GIRPR_*_BASE` silently dropped
  (`var().ok()`) to production endpoints. A garbage/relative base surfaces
  only downstream as a reqwest builder error inside the retry loop
  (`app/fetch/src/hyp.rs:388-395,405-408`) → misleading exit 2 after backoff,
  instead of usage exit 1 at parse. Tests use only valid loopback bases;
  `env_options` reading itself is untested because tests inject structs
  (`crates/log/src/plan.rs:354-386` vs tests `:406-828`).
- **C-04 (M/L) Empty/`./`-prefixed/trailing-slash globs compile but match nothing.**
  `crates/filter/src/lib.rs:79-112`; `app/repair-plan/src/path_scope.rs:57-62`
  (neither checks for empty patterns). Probes: `""` matches only `""`;
  `"game/"` matches neither `game` nor `game/x`; `"./game/*.dat"`,
  `"/game/*.dat"`, `"game//*.dat"` match nothing against canonical rels.
  Includes are mitigated by the matched-nothing usage error; `--exclude`
  forms fail open silently. No tests for these shapes (`filter` tests
  `:142-182`, `path_scope` tests `:156-251`).
- **C-05 (L) Audio tokens are not trimmed.**
  `src/cli.rs:579-581` (`eq_ignore_ascii_case`, no trim); normalization
  (`:588-596`, `crates/audio-language/src/lib.rs:38-44`) also doesn't trim,
  though that crate documents trimming as the caller's job (`:33-37`) — the
  girpr caller doesn't. `" en-us"`/`"none "` → "unknown audio lang"
  (fail-closed). Contrast `Level::parse` trims (`crates/log/src/level.rs:62`).
  No whitespace tests (`src/cli.rs:618-662`).
- **C-06 (L) `--resume` record cross-field consistency not validated.**
  Per-field parsing exists (`src/cli.rs:404-431,452-460`), but
  `audio_explicit` (`:422-425`), `repair_mode_explicit` (`:466-469`) and
  `plan_out_requested` (`:486-489`) are trusted. A hand-built record with
  `audio=[] , audio_explicit=false` (typed `--audio none` always sets true)
  silently becomes autodetect; `repair_mode="temp"` with `explicit=false`
  applies the mode but suppresses the SUMMARY key. Product-written records
  are consistent; tests (`:1173-1223`) cover bad biz/audio/glob/env, not
  inconsistent explicit bits or bad recorded mode.
- **C-07 (L) `value-ranges` generic edges.**
  `crates/value-ranges/src/lib.rs:70-88` requires only `PartialOrd`: `f64::NAN`
  yields `InRange`; incoherent `min > max` reports `Minimum` for mid values
  (min-first documented for coherent ranges, `:50-53`). Current callers pass
  coherent unsigned ranges (`src/cli.rs:354,375`); tests (`:94-163`) cover
  coherent unsigned bounds only. Chunk-window exact-max `16` untested
  (0/17/default/8 tested, `tests/cli_contract.rs:387-428`).
- **C-08 (L) Latent panic/fallback surfaces in library APIs.**
  (a) `crates/log/src/filter.rs:38-40` — `filter()` falls back to
  `EnvFilter::new(fallback)`, which *panics* on an invalid fallback after
  warning; workspace callers pass valid names (`install.rs:68`).
  (b) `src/repair/scope/report.rs:455-457` — `PlanDocument::new` `expect`s
  disk-plan coverage; handed pub `DiskPlan::default()` (`:60-68`) with a
  non-empty plan it panics in release (the `debug_assert` at `:440-444`
  doesn't help). Binary publisher always builds via `DiskPlan::new`.
  (c) `app/dispatch/src/url.rs:187-192` — `template_for` silently returns the
  Global template for a future missing `Region` variant.
  (d) `crates/cli/src/shims.rs:19-24` — `DisplayHelpOnMissingArgumentOrSubcommand`
  maps to usage code not 0; no current caller sets `arg_required_else_help`.
- **C-09 (L) Help/log text disagrees with code.**
  (a) `--jobs` help + `src/config.rs:152-153` claim chunks inside a file are
  sequential (`src/cli.rs:42`); default window is 4
  (`CHUNK_FETCH_WINDOW=4`, `src/repair/file/mod.rs:130`), so peak in-flight
  writes are `jobs × chunk_window` (up to 1024×16) — the HDD rationale ignores
  the multiplier.
  (b) `src/cli.rs:531-533` (test comment `:705-706`) claims the runtime is
  sized `max(parallelism, jobs+1)`; actual is host-only
  `available.max(2).saturating_add(1)` (`src/main.rs:48-55,98-100`).
  (c) `src/logging.rs:11-12` says console is "optionally replaced by
  `RUST_LOG`" — implementation appends it, flag wins ties
  (`crates/log/src/filter.rs:57-69`, pinned `:148-179`).
  (d) `src/cli.rs:91` ("cannot change this program's own level") is overbroad:
  `girpr::<module>=trace` directives do apply (`crates/log/src/plan.rs:87-89`).
  (e) `src/cli.rs:92` says file level is "`debug` by default" — true only for
  debug builds; release defaults to `info` (`plan.rs:321-327`, correctly in
  `src/logging.rs:13-15`).
  (f) Named log-file announcement fires even when open failed
  (`src/logging.rs:142-154,181-193,93-95`; `src/main.rs:32-34` unconditionally
  echoes `log file: <path>`; pinned `logging.rs:291-305`).
  (g) `--max-files`/`--max-download-bytes` help (`src/cli.rs:203-221`) omits
  that persistent files/bytes join under `--with-persistent`
  (`src/repair/scope/limits.rs:104-126`) — a base plan that "fits" can refuse.
  (h) `--print-plan` help (`src/cli.rs:312-315`) promises exit 0
  unconditionally; ceilings still trip first (`src/repair/mod.rs:355-365`).
  (i) `--plan-out` shape (`src/cli.rs:319-326`) omits the optional `persistent`
  object (`src/repair/scope/report.rs:368-372`).
  (j) `--output` help (`src/cli.rs:95`): the log file does not carry
  byte-identical lines — the rendered line is embedded as a tracing message
  (`app/report/src/emit.rs:42-50`) inside the text formatter's prefix
  (`crates/log/src/install.rs:177-182`).
  (k) `--audio none` "overwrites the scan file" (`src/cli.rs:158-161`) is
  gated `!readonly` (`src/repair/mod.rs:1651`): dry/check/print don't write;
  `--purge-only` (non-readonly) *does* overwrite before the purge branch
  (`mod.rs:1371,1422`).
- **C-10 (L) Runtime-build failure mapped to usage exit 1.**
  `src/main.rs:62-74` — tokio runtime construction failure (resource
  exhaustion) is an environment failure, but exit 1 is reserved for
  usage/config (README:307-321). (CLI audit classifies this as handled-but-
  misclassified; see also S-14.)

### Lock, fast-resume, report, concurrency leaves

- **S-01 (H) Fast-resume commit not atomic across manifest updates and row drops.**
  `app/fast-resume/src/write.rs:390-399` auto-flushes every 50 ops / 256 MiB /
  5 s (`flush()` `:407-428` commits and opens a new txn — verified);
  `src/repair/session.rs:1244-1288` writes meta, new manifest identities,
  removed identities, *then* dropped-row removals, then recorder rows through
  one `StateWrite`. If an auto-flush lands after new digests but before all
  drops (easy: ~16 ops precede drops), a crash leaves the DB with the new
  digest and stale rolled-manifest rows. Next run's `manifest_roll_of`
  (`session.rs:892-927`) sees equal digests, drops nothing, and untouched
  files pass the stat guard against a manifest that actually rolled. Orphan
  rows (subsystem no longer recorded) are never dropped by a later roll.
- **S-02 (M) Corrupt `files`/`manifests` row not discarded under `--fast-resume`.**
  README:500-503,634 promises warn+discard+fresh. `app/fast-resume/src/db.rs:233-242`
  `validate()` checks only tables + meta decode, never file/manifest rows;
  `src/repair/session.rs:1048-1071` maps snapshot errors straight to
  `RunFailure::usage` (exit 1), bypassing the discard arms (`:994-1002`,
  `open_existing` errors only). One truncated row makes every `--fast-resume`
  run exit 1 with the record kept. (`--resume` correctly errors.)
- **S-03 (H/M) Failed discard + `open_create` merges stale rows into a "fresh" record.**
  `src/repair/session.rs:1116-1128` discard only warns on failure;
  `:974-1002,481-492,534-540` proceed to `Fresh` regardless;
  `app/fast-resume/src/db.rs:278-316` `open_create` creates missing tables,
  never validates or clears existing rows; `session.rs:1189,1236-1288` for
  `Fresh` never clears the `files` table. If the old DB can't be deleted
  (locked/permissions) or is swapped between prepare and store, the "fresh"
  record inherits verified rows from the old target/version that can pass
  the next stat guard. `note_target_roll` (`session.rs:486`) doesn't even do
  the `sidecar_is_free` check the deferred discard does.
- **S-04 (M, documented residual) Stat guard collapses and skips re-reads.**
  `src/repair/session.rs:557-565` (missing/unreadable/pre-epoch mtime → `0`),
  `:570-573` (far-future → `i64::MAX`), `:606-618` `row_survives_stat` checks
  only len + exact `mtime_ns` + age rule (`:595-597`, >2 s tick); `:661-663`
  follows symlinks via `fs::metadata`; `src/repair/mod.rs:796-824` filters the
  plan in the plan phase, nothing re-stats at execute time. A same-size
  replacement with preserved/coarse mtime (timestamp-preserving copy, editor,
  restore, symlink-target swap, backdating — README:610-613 residual) is
  skipped unread. Unknown mtimes share sentinel `0` with a recorded `0`.
  `store()` re-stats long after the gate (`session.rs:1272-1284`), recording
  whatever the file then is — a between-gate-and-store change gets a row for
  bytes never gated. No `is_file`/identity check.
- **S-05 (M) Lock split-brain/false-refusal surfaces.**
  `app/lock/src/lib.rs:128-130,101-103` — lock file under
  `{env::temp_dir()}/girpr-{key:016x}.lock`: differing `TMP`/`TEMP`/`TMPDIR`
  (shells, service vs user session, sandboxes) ⇒ different lock files,
  concurrent writers. `:115-119` — canonicalization failure hashes the raw
  spelling (pipeline mitigates by create+canonicalize first,
  `src/repair/mod.rs:1583-1632`; public API + delete-between race remain).
  `:140-205` — 64-bit FNV-1a, predictable path in shared temp: a local process
  can pre-hold the victim's lock (exit 3 DoS) or craft a collision (~2³²).
  Unix temp cleaners unlinking the held file let a second process lock a
  fresh inode concurrently.
- **S-06 (M) Lock-body guard TOCTOU + unbounded refusal read.**
  `app/lock/src/lib.rs:271-321,85-94` — identity checks and truncate/write are
  separate steps; a hard link added between check and truncate in shared temp
  makes the body write reachable under another name. `:392-416` — `held()`
  does unbounded `read_to_string(path)` following symlinks; a pre-planted
  locked symlink to a huge file forces a full read before refusing, and the
  parsed `pid=`/`started=` text is attacker-controlled.
- **S-07 (M) Async-join: panic payload lost in check/scan arms; leaf hazards.**
  `crates/async-join/src/lib.rs:78-86` provides `join_failure` to recover the
  payload (`JoinError: Display` excludes it), and the repair arm uses it
  (`src/repair/jobs.rs:326-334`), but `jobs.rs:402-405`,
  `src/repair/phases/check.rs:184-198` and `src/repair/scan.rs:342-350` format
  `{e}` — fatal check errors become generic "task panicked".
  Leaf: `f(i)` called in the `map` closure *outside* `catch_unwind`
  (`lib.rs:154-170`) — a panic constructing the future propagates;
  `:159-166,227-234` slot restoration trusts the returned index unchecked
  (wrong/duplicate index overwrites a slot, out-of-range panics; latent —
  in-tree callers return the captured index); `:55-65` non-`&str`/`String`
  payloads (`panic_any`) collapse to the fallback string.
- **S-08 (M) Fast-resume sidecar: read probes create files; discard races.**
  `app/fast-resume/src/db.rs:127-146` `try_lock_sidecar` always opens
  `create(true)`, incl. shared/read probes and `sidecar_is_free` (`:117-122`).
  A `--check-only --fast-resume` run can thus create
  `girpr_fast_resume.redb-lock` (a write in a writes-nothing mode).
  `src/repair/session.rs:1137-1149` `finish_pending_discard` checks
  `sidecar_is_free` then deletes holding nothing — another run can open in
  between and have its DB unlinked under it. `note_target_roll` (`:481-492`)
  discards with no sidecar check at all.
- **S-09 (M) Counter/reporting errors.**
  (a) `src/repair/persistent_exec.rs:86-90` reserves `asset.size`; the generic
  error arm (`:151-162`) never refunds — pre-body failures overstate
  `download_bytes_spent` and can trip later ceilings; partial failures are
  accounted by reservation not consumption (base chunks settle by consumed,
  `temp.rs:898-917`). (b) `persistent_exec.rs:99-114` charges settled write
  bytes in `before_publish`; if the verified-write ceiling then trips, publish
  aborts but settled already includes the bytes — pinned by the test at
  `:531-554` (`settled=64`, nothing published), contradicting
  `app/report/src/summary.rs:91-96` and README:776-777 ("bytes that landed
  from a gated source"). (c) `tick_outcome` uses raw `fetch_add`
  (`summary.rs:194-201`), `done()` plain `+` (`:184-188`); same bypass at
  `jobs.rs:668-676`, `file/mod.rs:510-528` for `files_inplace`/`files_temp`/
  `kept_bytes` — practically unreachable, but it is the wrapping the saturating
  leaf exists to prevent. (d) `app/report/src/emit.rs:65-77` —
  `progress_record` loads three counters then `done()` reloads them; under
  concurrent ticks `done` need not equal the sum on the same line.
- **S-10 (M) SUMMARY persistent/purge flag inconsistencies (key order itself correct).**
  `src/repair/mod.rs:1925-1927` — any `files_failed > 0` (incl. base-only)
  sets `persistent=failed` even when `persistent_failed=0`.
  Check-only persistent failures aren't folded into flags: plan sets
  `persistent_failed=Some(0)` (`mod.rs:896-897`), check bad count
  (`jobs.rs:445-455`) reaches only `files_failed` — SUMMARY can show
  `persistent_files=N persistent_failed=0` for damaged persistent assets.
  `purge_errors`/`purge_hidden` set only from the initial plan
  (`mod.rs:1055-1060`); the post-repair re-plan (`phases/post.rs:278-296`)
  never updates them — after-pass-only walk failures go unreported (and may
  delete against a lower-bound list when no delete ceiling is set).
- **S-11 (M) Test-only env seams live in production fast-resume writes.**
  `app/fast-resume/src/write.rs:62-74` — `GIRPR_FAST_RESUME_TEST_COMMIT_*`
  overrides batch thresholds in the shipped binary (`db.rs:378-387`, used at
  `session.rs:1245`); `:109-115` — `GIRPR_FAST_RESUME_TEST_DURABILITY=none`
  silently switches to `Durability::None`, voiding the "production commits
  are durable" contract (`lib.rs:20-25`) with no warning. A stray CI env var
  can also set `max_ops=0` (commit-per-row) or huge intervals (never-commit)
  on an HDD run.
- **S-12 (M/L) `TempDir` hazards.**
  `crates/tempdir/src/lib.rs:112-125` — `absent` names come from a probe file
  in the *system* temp dir, deleted, name reused under `<temp>/girpr-test/`;
  nothing reserves the name there (unlike `new()`'s `tempfile` create-new,
  `:154-166`), so a leftover/concurrent creator means "absent" exists.
  `:193-203` `at()` ignores both removal errors while promising "the path is
  clear". `:233-246` `Drop` removal is best-effort silent (Windows open/
  read-only files leak); no sweeper for the shared root — killed runs
  accumulate on the (HDD) temp volume; synchronous `remove_dir_all` in `Drop`
  is part of test latency for large trees.
- **S-13 (L) Store outcome computed before the facts it reports.**
  `src/repair/session.rs:1205-1229` — `added` is computed from recorder rels
  vs the pre-store snapshot, before the stat loop (`:1269-1284`) skips
  vanished files; a vanished "new" rel still yields `resume_state=updated`,
  a re-proved rel with changed subsystem/stat yields `reused`. SUMMARY can
  misdescribe what was written.
- **S-14 (L) Exit-class edges.**
  `src/repair/session.rs:1007-1012,1015-1071` — generic open/read-meta/
  snapshot failures in `prepare` (incl. permission/disk I/O after successful
  open) classify as usage exit 1, while the same failure at store time is
  write exit 3 (`session.rs:1186-1188`). Corrupt-under-`--resume` as 1 is
  documented; plain I/O misclassification is the finding. See also C-10.
- **S-15 (L) FS-identity platform edges.**
  `crates/fs-identity/src/lib.rs:154-161,208-220` — Windows `(volume_serial,
  file_index)`; filesystems reporting zero file index (some FAT/network)
  share an identity across distinct files, weakening the lock's swap check
  (`app/lock/src/lib.rs:310-318`; link-count/regular checks still apply).
  `:37-40,85-89,247-257` — platforms without primitives compare all-equal and
  `link_count_at` returns `Ok(1)` (fail-open for callers treating `Some(1)` as
  measured; the lock guard is protected by also requiring path identity).
- **S-16 (L, test-only) Diagnostics seam merges stale records.**
  `src/repair/diagnostics.rs:62-88,107-112,154-156` — keyed by `ThreadId` in
  a never-swept map; `take()` removes only the caller's owner (second
  in-process run on the same thread merges, acknowledged `:17-20`);
  `reuse_io_fallbacks` accumulates; `ADOPTED.with` in `Drop` (`:101-105`) can
  panic during thread-local teardown. No production effect.

### Tests, HDD timing, tools (`tests/`, `tools/sync`, `tools/capture`, fixtures)

- **T-01 (M, HDD) Wall-clock assertions on whole runs.**
  `tests/repair_limits.rs:638,696-699` (404 case < 5 s), `:729-732`
  (manifest-404 < 5 s), `:604-607,647` (< 30 s). The 5 s budgets prove "no
  backoff spent", but parallel nextest load on a spinning disk can exceed
  5 s of pure I/O/scheduling latency — a host that's merely slow fails.
- **T-02 (M/L, HDD) Deadline/spin-gated tests.**
  `tests/repair_machinery.rs:1732,1741-1745,1784-1785,1810-1815` — overlap
  test's mock hook *breaks its hold* at a 20 s deadline and the waiter then
  asserts; the `jobs>=2` arm busy-spins `yield_now()` and can starve the
  hotfix server thread. Comment `:1717-1720` claims no wall-clock decides the
  outcome, but under load the deadline still can.
  `tools/sync/leaves/src/heartbeat.rs:108-114` — `tick(2)` must be `None`
  (< 30 ms), then real `sleep(40ms)` must fire `tick(3)`; a > 30 ms scheduling
  pause flakes it. `tools/sync/cache/src/open.rs:1567-1585` — 100 × 10 ms = 1 s
  poll budget for a backup name. `tools/capture/src/blobs/tests.rs:111-119`
  (+ `:748,871,1002`) — raw-socket servers with 5 s deadlines fail as broken
  pipe `unwrap()`, not a clean timeout. `crates/loopback-mock/src/lib.rs:426-431`
  — dropping 8 wiremock servers must take < 2 s wall clock (thread-shutdown
  latency under load). `tools/capture/http/src/tests.rs:188-193,1028-1032` —
  in-memory timer bounds (100 ms / 200 ms) are safer but still preemptable.
- **T-03 (M, `cargo test` only) Env-var isolation windows.**
  `tools/sync/test-support/src/lib.rs:584-587,631-638,655-658` —
  `run_cli_with_hooks{,_mem}` pin `GIRSYNC_TEST_CACHE` via
  `unsafe { set_var }` *without* `TEST_ENV_LOCK` (deliberately, for the
  overlap test), restoring only on return. Under threaded `cargo test` a
  sibling can flip the backend between pin and open; concurrent
  `set_var`/`var` is UB-adjacent in edition 2024. Comments admit the window
  ("no race has been reproduced"). Nextest per-process isolation hides it.
  Related: `tools/sync/tests/output.rs:646-714` — the named concurrency test
  actually serializes on `TEST_ENV_LOCK` (`test-support:884`; comment
  `:640-645` concedes), so claim overstates what passes;
  `tools/sync/tests/sync.rs:1524-1533,1599-1601` — `set_global_default(...).expect(...)`
  panics if any sibling test in the binary installs a subscriber first (doc
  comment admits); its capture buffer is process-global (`:1456,1567`);
  `tools/sync/cache/src/open.rs:640-648` published-copy registry is
  process-wide (unique temp paths save it today).
- **T-04 (M) No binary test clears ambient env.**
  Grep: only additive `cmd.env(k,v)` (`tests/common/mod.rs:91-93`); no
  `env_clear` anywhere in `tests/`, `tools/capture/tests/`, `tools/sync/`.
  A shell exporting `GIRPR_HYP_BASE`, `GIRPR_LOG_FILE(_LEVEL)`,
  `GIRCAP_LOG_FILE`, `RUST_LOG` changes spawned-binary behaviour in
  `cli_contract`/`process`/capture CLI tests. Nextest setup
  (`.config/nextest-test-env:1-3`) only *adds* three vars. (Main README's
  "deliberately safe under both runners" claim is contradicted — see D-01.)
- **T-05 (L) Mock fixture lifecycle.**
  `MockServer` has no `Drop` (`app/test-fixtures/src/lib.rs:962-976`;
  `stop()` aborts only the accept loop); `Rig` (`tests/repair_machinery.rs:157-188`)
  never calls `stop()`. Harmless under nextest; under threaded `cargo test`
  a panicked test leaves listeners to runtime teardown.
- **T-06 (L) Never-reclaimed shared caches accumulate.**
  Capture bundles `<temp>/girpr-test/gircap-shared-<key>` forever, one tree
  per source-key revision (`tools/capture/test-support/src/lib.rs:317-319,343-399`);
  artifact manifests `<target>/tmp/girpr-artifact-manifests/` keyed per bundle
  revision, never evicted (`app/test-fixtures/src/artifact_server.rs:852-858,942-945`).
  On an HDD temp/target volume this is unbounded growth. `TempDir::at`
  (`crates/tempdir/src/lib.rs:193-203`) deletes whatever is at the
  caller-chosen path — correct for its one capture use, dangerous if a
  path computation ever collides.
- **T-07 (M) Sync cache wire pin is not literal bytes; meta has no format marker.**
  `tools/sync/cache/src/wire.rs:124-140,154-170` builds expected bytes with
  `postcard::to_extend` of a hand-written tuple — the codec under test. A
  postcard encoding change alters producer and expectation together and
  silently reinterprets on-disk rows; no test fails. Contrast fast-resume's
  literal pins (`app/fast-resume/src/wire.rs:211-257`). The `Meta` row has no
  format marker at all (`wire.rs:52-66`), unlike entries (`FMT_V2`).
  README:968-969 claims the cache format "is pinned by literal-byte tests" —
  true for fast-resume, not girsync-cache (see D-06).
- **T-08 (L/M) Sync cache: no migration; `cache-json` accepts impossible paths.**
  `CACHE_VERSION = 4` (`tools/sync/cache/src/schema.rs:27`); both gates reject
  anything else (`cachedb.rs:114-117`, `open.rs:1281-1284`) — every upgrade
  costs a full rehash rebuild (documented, `tools/sync/README.md:1258`).
  V3 rows are in principle readable by the V4 decoder but the gate refuses
  first. `cache-json` import (`ndjson.rs:116-132`, `convert.rs:252-260`)
  validates only `kind`; empty/`../`/absolute/backslash paths and duplicate
  algorithm names import cleanly (duplicates silently shadow via
  `insert_named`, `ndjson.rs:121-124`). No `roundtrip.rs` test covers either.
- **T-09 (M/L) Sync behaviours pinned as-is that surprise.**
  `--max-depth` (default 10) silently truncates the mirror and exits 0
  (`tools/sync/tests/sync.rs:1661-1686`; acknowledged
  `tools/sync/README.md:1670`) — green incomplete sync, nothing on stdout.
  Backup retention can delete the newest copy and keep an older one when the
  oldest are spoken-for (`tools/sync/cache/src/open.rs:79-90`;
  `tools/sync/src/cli.rs:184-190` — deliberate, documented).
  Wrong-length known-name digests carry as foreign and surface as `CHANGED`,
  never corruption hard-fail (`hash/digestset.rs:78-81,298-334` — deliberate
  compat, wire-pinned).
- **T-10 (M) Capture: gzip unbounded where zstd is bounded.**
  `tools/capture/src/emit/index.rs:246-250` streams `GzDecoder` into the
  digest with no ceiling; `gircap-hash::gunzip` (`hash/src/lib.rs:328-333`)
  is a bare `read_to_end`. A hostile `.gz` (zip bomb) makes `verify`'s
  re-hash burn CPU/memory unbounded, while every zstd path enforces
  `--max-decompressed-bytes` (`hash/src/lib.rs:368-392,415-446`). No
  oversized-gzip refusal test. (`gunzip()` itself is test-only in production
  code; the streaming form in `digest_file` is live.)
- **T-11 (pinned questionable) `--check-only --scan` false-clean.**
  Cross-reference R-05: `check.rs:436-441` documents, `:569-571` reuses the
  scan MD5 with presence/length only, unit test `:1374-1395` pins `ok` for
  bytes that don't hash to the expected digest. No lock in check-only, no
  mtime guard on this path.
- **T-12 (L) Capture cache keys omit inputs.**
  `bundle_source_key` (`tools/capture/test-support/src/lib.rs:255-302`)
  hashes test-support `lib.rs` + `tools/capture/src/**` + its `Cargo.toml`,
  but not `tools/capture/http/src/**`, `tools/capture/hash/src/**` or shared
  leaves (`girpr-log`, `report-core`) whose bytes flow into the bundle;
  completeness is "two files exist" (`:367-368`). A change there reuses a
  stale self-consistent bundle and tests pass against old capture.
  Artifact manifest cache key is path+size+mtime only
  (`artifact_server.rs:894-913`), published-copy check length-only
  (`:957-964`): same-size replacement inside mtime granularity serves stale
  manifest bytes.
- **T-13 (L) Capture fetcher edges untested.**
  Redirect recording: reqwest default follow (`transport.rs:285-295`),
  `redirected` is a case-insensitive whole-URL compare (`fetcher.rs:655`) so
  host-case-only redirects record `false`; all test assertions are `false`;
  no loopback 302 case. Mid-body read failure records `bytes_in = seen` with
  empty body (`fetcher.rs:674-682` — deliberate per comment, log prices bytes
  the artifact doesn't contain). `get_json` accepts only integer retcode
  (`fetcher.rs:886-888`), unlike girpr's tolerant `IntOrStr`.
- **T-14 (L) Uncovered surfaces.**
  `ScriptedServer::start_routed` (`crates/loopback-mock/src/lib.rs:234`) has
  no unit test in its own crate (routed-miss 404 fallthrough / duplicate
  targets unpinned at the leaf; exercised only indirectly).
  `app/test-http` `Server` signal-first `Drop` (`lib.rs:141-148`) untested in
  its own crate (no drop with a gated handler in flight).
  `tools/capture/tools/*.py` (except gated `case_coverage.py`) have no
  automated test; `mutation_control.py` is hand-run only
  (`tools/capture/tools/README.md:32-33`); `case_coverage` gate *passes
  without checking* when no `python`/`python3` is on PATH
  (`tools/capture/tests/case_coverage.rs:30-32,49-65`).
  `tools/capture/manual-tests` is `#[ignore]`d, non-workspace, and hardcodes
  `<repo>/target/debug/gircap[.exe]` (`bundle_shapes.rs:46-54`; relative
  `$CARGO_TARGET_DIR` not absolutized) — can bit-rot silently (acknowledged
  `tools/capture/README.md:70-78`); its H4 `--no-chunk-blobs` shape is pinned
  as-is (`verify` exits 3 on its own capture, `:24-29`).
  `tests/scripts/io-profile/*` standalone crates and
  `tools/sync/benches/tree_shapes.rs` are never exercised by the gate.
  Host-dependent skip-with-pass cases (non-UTF-8 names `tests/repair_post.rs:447-508`,
  pre-epoch stamps `repair_machinery.rs:669-675` etc., junction/symlink cases)
  are visible only via nextest `success-output` overrides
  (`.config/nextest.toml:102-244`); invisible under plain `cargo test`
  (README:1134-1136 admits the asymmetry).
- **T-15 (L, product semantics pinned by tests) Sync cache publish race.**
  `tools/sync/cache/src/open.rs:27-43` — on filesystems that can neither link
  nor lock, check-then-rename is two calls; the claim name briefly holds an
  empty file and a failed claim-drop leaves it counted as published
  (`:35-39`). Tests inject the fault via thread-locals; the real path is only
  exercisable on such a filesystem (host-dependent coverage). Same-microsecond
  naming *is* handled (`backup/publish.rs:180,588,626`).

### Documentation drift (docs vs code; README is the contract authority per A5)

- **D-01** README:1119-1125 + `tools/sync/README.md:1521-1525` claim the suite
  is "deliberately safe under both" runners with env pins "locked or restored
  on return" — contradicted by T-03/T-04 windows.
- **D-02** README:1201-1209 says `tests/repair_machinery.rs` cases "run the real
  binary"; only one case does (`run_at_level`, `:1663`), the rest use `run_lib`
  with hand-mapped `RunCtx` flags (`:273-321`) and a synthesized stdout line
  (`:130-131`) — those spellings bypass clap validation in that suite.
- **D-03** README:1113-1117 names a single deliberate `unsafe` env-set test;
  there are many (`tools/sync/test-support/src/lib.rs:588,605,624,634,654,878`;
  `tools/sync/tests/sync.rs:1538,1566`; `stat_trust/main.rs:83,151`).
- **D-04** `app/report/src/summary.rs:374-376` doc lists `resume_state` values
  as `written|reused|updated`, omitting `discarded` (emitted at
  `src/repair/mod.rs:288,1560`; README:323 documents it).
- **D-05** `docs/03:60-63,149-163` describes `tests/repair_offline.rs` /
  `tests/cli_contract.rs` as integration roots; actual `[[test]]` roots are
  `repair`/`contracts`/`fast_resume`/`repair_post`/`artifact_repair_bridge`
  (`Cargo.toml:24-42`) with those files as `#[path]` modules
  (`tests/repair.rs:13-30`, `tests/contracts.rs:12-19`). `docs/03:66` "No
  build.rs (prost derive only, no protoc)" vs `crates/proto/build.rs` +
  `protoc-bin-vendored` (`Cargo.toml:89`).
- **D-06** README:968-969 claims the (sync) cache wire format "is pinned by
  literal-byte tests" — see T-07. `docs/02:422` names transient
  `config.ini.girpr_tmp`; production uses `tempfile` random names via
  `write_atomic` (`app/util-ini/src/ini.rs:636`), the named file survives
  only as a test fixture (`app/util-path/src/path.rs:507-514`).
  `docs/02:378` names nonexistent `repair::purge::purge_extra` (actual
  `remove_emptied_dirs`, `purge.rs:340,350`). `docs/02:186` locates
  `CHUNK_FETCH_WINDOW` in `inplace.rs`; defined in `file/mod.rs:130`.
- **D-07** `docs/04:157` example ``plan_files=0 limit=<N>`` reads like a
  SUMMARY fragment; there is no `limit=` key (`summary.rs:432-523`) — that
  spelling is the log diagnostic (`limits.rs:219`).
- **D-08** `tests/artifact_repair_bridge.rs:54-59` header claims per-case
  listeners/no lock, contradicting shared `Suite` + `RUN_LOCK`
  (`:334-351,383-426`) and `docs/05 §6.2`.
- **D-09** `REPAIR_FLOW.md:117` lookup sends
  `fetch_all_manifests`/`parse_manifest` to `src/repair/persistent.rs`; they
  live in `app/fetch/src/persistent.rs` (repair file has only
  `query`/`build`, `:163,387`).
- **D-10** `tools/sync/DESIGN-NOTES.md:812-813` claims a case-sensitive
  mkdir/rmdir stale-row case is "pinned as an `#[ignore]`d test in
  `tests/sync.rs`" — no `#[ignore]` test exists anywhere under `tools/sync/`
  (grep finds only the two prose mentions, incl. `tools/sync/README.md:1507`).
- **D-11** `tools/capture/src/cli/mod.rs:80-85` published `--log-file-level`
  help says "Defaults to `debug`", which the adjacent NOTE admits is wrong
  for release; inaccuracy pinned as help-output contract. `docs/01:183-193`
  purge keep-set list omits the fast-resume record files later added to
  `keep_set()` (README:464-473).

---

## Negative findings (checked correct — do not re-break)

### Fetch / network

- Sophon streaming caps enforced *as bytes arrive*: compressed cap before
  decode (`stream.rs:733-746`), decompressed cap before forwarding in
  `HashingWriter` (`:319-338`), truncated zstd frames error at `finish()`
  (`:754-767`), sink restart before each retry (`:195-197,610-612`), pooled
  `DCtx` reset on reuse (incl. torn-frame test).
- Verify-before-parse everywhere it matters: manifest checksum before
  protobuf decode (`stream.rs:220-240`); persistent size→MD5 gate before
  NDJSON parse (`persistent.rs:168-176,228-231`); `verify_whole_file` checks
  length before digest (`app/chunk-verify/src/lib.rs:229-258`).
- Negative/huge API sizes clamped at every fetch use: `manifest_size_hint`
  to `[0, 64 KiB]` (`stream.rs:160-162`); budget hints to `[0, 64 MiB]`
  (`manifest.rs:125`, `patch.rs:104`, `persistent.rs:205-207`).
- Local reuse range safety: `check_range` rejects negative/overflow
  (`crates/chunk-layout/src/lib.rs:133-141`); the `(end as i64)` cast in
  `map.rs:203` is safe because `checked_end` guarantees `end ≤ i64::MAX`
  (`crates/chunk-cost/src/lib.rs:92-94`); invalid/empty MD5 never a reuse
  identity; folders/non-contained skipped.
- Patch-delete sink: paths cleaned, escapes warned-and-dropped, dedup after
  cleaning, first-seen order preserved under concurrent fetch
  (`patch.rs:127-164`); only `manifest_download` used as a blob source.
- Status/retcode gates on JSON routes: non-2xx refused before parsing,
  transient statuses retried in the fixed 5-attempt budget, terminal
  retcodes (`-201/-202/-1001`, `crates/hyp-wire/src/lib.rs:172-174`) and
  malformed JSON stop immediately (`hyp.rs:424-497,534-602`); `retcode:0` +
  null data maps to `SophonNotFound` (`:597-602`).
- Shared retry rule exact: `408/429/500..=599` only
  (`crates/retry/src/lib.rs:41-43`); `Retry-After` digits-only, capped 30 s,
  unparseable/excessive → local backoff; a server wait still flows through
  the budgeted sleeper (`crates/retry-driver/src/lib.rs:131-142`); nested
  loops share one sleep budget; no wait after the last attempt.
- Digest strictness: MD5/XXH64 hex width-enforced, case-insensitive
  (`crates/digest/src/lib.rs:208-215,229-231`); chunk identity likewise.
  Persistent NDJSON validates MD5 (32 hex), hash (16 hex), `fileSize > 0`
  (`app/persistent-plan/src/manifest.rs:76-97`) and rejects invalid UTF-8.
  Uppercase digests match at every gate.
- Integer sums saturate on all hot paths (compressed counters, `consumed`,
  hotfix total `persistent.rs:433`, download projections).
- Sophon query encoding correct via `QUERY_VALUE_SET` (unreserved-only,
  uppercase `%XX`, space `%20`) through `build_query_url`
  (`crates/request-url/src/lib.rs:25-51`, `crates/model/src/query.rs:16-20`).
  Contrast N-07 (dispatcher raw substitution) and the static-only `hyp_url`
  interpolation (`hyp.rs:388-403`, compile-time constants).
- `append_path_segments` cannot be escaped by `..` *as a segment-list API*
  (url 2.5.9 silently ignores `.`/`..` and percent-encodes `%`) — contrast
  N-10, where segments are split on `/` *before* the appender, so `"../evil"`
  becomes two segments and climbs. Server-controlled names are remapped
  under the base, then MD5-gated.
- Magic-blob/RSA plumbing apart from N-01: signature/header length checked,
  negatives rejected, decrypted length checked against `compressed_size`
  before decompression (`metadata.rs:60-117`); RSA block alignment/key size
  enforced, misaligned ciphertext is an error never partial plaintext
  (`app/dispatch/src/crypto.rs:29-56`); base64 accepts padded/unpadded/
  whitespace-wrapped forms.
- Protobuf walker: truncated fixed/length-delimited fields, bad keys/varints
  and group wire types are errors (`app/dispatch/src/proto.rs:100-153`);
  prost validates UTF-8 string fields, so invalid-UTF8 manifests fail decode
  rather than converting lossily on the data path (lossy only in trace logs,
  `hyp.rs:458,562`).
- Budget pools: required vs best-effort slots truly reserved
  (`app/fetch/src/budget.rs:43-103`); permits release byte charge on drop
  incl. cancellation (`:141-147`); `with_permits(0,0)` floors at 1.
- Hotfix integrity apart from N-05: over-size refused *before* writing the
  crossing piece (`persistent.rs:433-436`), digest gate before publish,
  mandatory re-read after publish (`:532-537`), alternate URL on 404 only —
  never on digest failure.
- Phase identity checks: wrong-biz config and wrong-tag latest build are
  metadata errors before trusting mode/paths
  (`src/repair/phases/metadata.rs:280-423`); local-build mismatch degrades
  to full download; `settle_primary` never cancels the authoritative call.
- `crates/proto` policy-free by design (`crates/proto/src/lib.rs:36-40`):
  tags/`chuncks`/`unknown_field6` pinned by tests; validation correctly
  lives in consumers. Wire-level negative `int64` sizes are handled
  (clamped/rejected) at each consumer above.

### Repair writers / reuse / scan

- Range/overflow validation in production paths: `validate_chunk_ranges`
  via `check_range_within` (`crates/chunk-layout/src/lib.rs:133-153`),
  exact-end allowed, past-end rejected; temp `chunk_end` `try_from` +
  `checked_add` (`temp.rs:297-313`); `fits` checked (`chunk-layout:155-158`);
  staged payload saturates (`inplace.rs:1116-1127`); estimates saturate
  (`chunk-cost:67-124`); idle cap saturates (`file/mod.rs:140-144`).
- Empty/boundary/duplicate handling: zero-size chunks validated before
  being dropped (`plan.rs:468-480`), so negatives aren't silently dropped;
  files deduped by `path_key`, chunks sorted by offset (`plan.rs:441-455,501`),
  preventing production duplicate-target concurrent units; identical
  duplicate chunks can pass, conflicting duplicates caught by final MD5
  rather than promoted.
- Length-before-digest fresh gates: `verify_whole_file` refuses absent/
  wrong-length without calling the digest source
  (`chunk-verify:229-248`), preventing absent-empty-MD5 false matches in
  fresh temp/check. Unknown/malformed chunk MD5s get no range state, never
  `dest_ok` (`util-hash/md5.rs:149-160,324-347`).
- Short reads/writes/seeks: scan reads to EOF, short ranges incorrect
  (`md5.rs:255-313`); `read_range` exact length (`md5.rs:355-372`);
  `capture_bounded` complete/short/failed (`util-io:213-248`); `copy_bounded`
  uses `write_all` (partial writers drained), subject to R-01 directionality;
  download-seek failure refunds reservation (`temp.rs:799-802,871-879`).
- Reuse identity: digest+length, case-insensitive by parsed bytes
  (`crates/chunk-identity/src/lib.rs:91-102`); no-source chunks contribute
  no source range rather than offset 0 (`chunk-verify:57-94`); missing
  per-range verdicts false (`chunk-verify:108-118`).
- Staged/temp reuse gating: staged bytes re-hashed before writing
  (`inplace.rs:435-463`); temp reuse reads once, hashes, then copies, with
  short/read/open failures falling back to download (`temp.rs:469-586`).
- Concurrent window: disjoint-download window only for staged non-overlapping
  layouts (`inplace.rs:504`); captures before window overwrites
  (`:538-547`); per-slot handle/cursor (`:651-723`); all window tasks drained
  before first error returned (`:789-805`).
- Ordering: bad chunks ascending (`inplace.rs:330-338`); zero-fill after
  writes so ordered-tier hole sources survive (`:600-605`); eager trim
  deferred when a planned source reaches past target end (`:348-375`);
  check warnings in plan order after completion-order counting
  (`jobs.rs:420-435`); scan results stored by index (`scan.rs:339-366`).
- MD5 gates: downloaded chunks size+MD5 checked after streaming, before
  settled counting (`temp.rs:847-861`); temp promotion hashes the same
  handle whose length was statted, deletes temp on digest mismatch
  (`temp.rs:940-980,961-976`); in-place whole-file first, then per-chunk redo
  (`inplace.rs:846-904`).
- Temp resume rollback: downloaded-chunk failures truncate `_tmp` to the
  chunk offset before returning (`temp.rs:258-270,336-397`); oversize temps
  truncated at open (`:197-210`). Caveat: process death before rollback is
  covered only by the final promotion MD5 — and R-02's length path is not.
- Partial-failure visibility: scan failures recorded/warned with
  conservative estimates (`scan.rs:340-386,215-268`); repair panics/lost
  tasks count as failed files (`jobs.rs:326-349`); check verifier panics are
  run failures not damage verdicts (`jobs.rs:402-415`); discard delete
  failures named and fatal (`inplace.rs:1136-1142`).
- Process atomicity: temp same-dir `{path}_tmp`, reuse handle dropped,
  temp hashed, then renamed (`temp.rs:276-285,940-980`); in-place writes
  only scan-bad regions behind the whole-file gate; discard deletes only
  after the intact-skip check (`inplace.rs:283-308`).

### Purge / post / persistent / paths

- Lexical traversal/devices: `clean_rel` via `crates/path-shape` rejects
  `..`, absolute/UNC, drives, ADS colons, trailing separators, reserved
  devices (`CON`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`, `CLOCK$` in girpr's
  set) and trailing dot/space on every host (`app/util-path/src/path.rs:124-166`,
  `crates/path-shape/src/lib.rs:99-183`, `crates/fs-names/src/lib.rs:70-105`).
- Existing-target symlink/junction escape: nearest-existing-prefix plus leaf
  canonicalization refuses existing outside targets for parents and leaves
  (`app/util-path/src/path.rs:462-485`; tests `:1212-1224` Unix leaf,
  `:1302-1327` Windows junction). Contrast P-01 (dangling only).
- Purge walk containment: `follow_links(false)` (`src/repair/purge.rs:99`);
  only regular files are candidates (`:144-146`); symlink files/dirs not
  followed or counted kept; dir sweep `remove_dir` only (`:350-364`);
  kept ancestors/hidden dirs protected (`:137-141,262-281,225-233`).
- Purge scope: rule 0 (out-of-scope → Keep) before manifest/server-keep/
  blacklist checks (`purge.rs:502-526`); root keeps exact whole-rel +
  `path_key` (`:411-434`, `app/repair-plan/src/purge_values.rs:74-87`).
- Ordering/dedup (except P-14): purge files sorted, dirs deepest-first,
  totals saturating (`purge.rs:223-234`); patch-delete union first-seen
  order via `FuturesOrdered` (`app/fetch/src/sophon/patch.rs:127-164`);
  persistent mirrors sorted, markers pinned order, mirrors before markers
  (`app/persistent-plan/src/plan.rs:122-127`, `marker.rs:37-79`,
  `src/repair/phases/post.rs:210-215`).
- Audio scan parsing: absent vs empty vs unreadable vs all-unrecognized
  distinguished; BOM-only refused (not read as game-only); BOM before first
  language stripped; mixed unknown lines warn (`app/audio/src/lib.rs:85-151`).
  Writes via contained join + atomic publish (`:160-166`).
- Config lists: BOM stripped, mixed bad lines warn and keep good entries,
  all-bad refused instead of empty selection (`app/util-ini/src/ini.rs:221-262`).
  Duplicate keys/sections last-wins with first-seen spellings, sections
  first-seen, keys sorted (`:458-484,558-629`). CRLF via `str::lines()`
  (`app/line-reader/src/lib.rs:43-62`).
- Atomic writes: no-filename and Windows trailing dot/space targets refused
  before parent/temp creation (`app/util-path/src/atomic.rs:107-126,168-188`);
  write/flush/sync/persist failures drop temp, preserve old target
  (`:190-207`). Config publishing durable unless test-only no-fsync hook
  (`app/util-ini/src/ini.rs:285-302,635-637`).
- Read-only leaf: only named path touched, other bits preserved; stat-failed/
  not-readonly/cleared/set-failed distinct (`app/util-path/src/readonly.rs:58-95`).
  (Contrast P-15 symlink-following.)
- Post ordering: audio → purge-after → persistent publish → `config.ini`
  bump, dry/scope/`--purge-only` suppressing bump (`post.rs:96-154`).
  Persistent manifest rows validate MD5 hex, non-zero size, XXH64 width,
  skip blanks with 1-based numbering, ignore extra keys
  (`app/persistent-plan/src/manifest.rs:56-97`).

### CLI / config / limits / logging / time

- Duplicate flags: clap rejects all scalar/bool repeats incl.
  `--jobs`+`--io-threads` alias mixing (binary probe);
  `--audio/--include/--exclude` repeatable by design (`src/cli.rs:163,196,201`).
- Numeric parsing: `-1` and `>u64::MAX` rejected at parse (probe);
  `--jobs=+4`/`04` accepted (harmless Rust leniency). Bounds tested:
  jobs 0/MAX/MAX+1/`usize::MAX` (`src/cli.rs:665-696`), chunk-window 0/17
  (`tests/cli_contract.rs:404-421`).
- Limits: boundary is `>` not `>=`; sums saturate (`limits.rs:112,126`);
  persistent join and incomplete-purge fail-closed refusal pinned
  (`limits.rs:141-171`, tests `:295-622`).
- Report disk math: saturating add/mul, `jobs.max(1)` (`report.rs:173,178,189`);
  escaping rel keeps its slot, charges 0 with warning (`:95-107,147-153`,
  test `:843-860`); unreadable stat warns + charges absent (`:221-235`,
  test `:902-936`); `i64::MAX` saturates (`:994-1021`).
- Glob case folding ASCII-only as documented (`path_scope.rs:27-34`; globset
  `(?-u)(?i)`; probes `Ä`≠`ä`, Kelvin≠`k`). Backslash→`/` normalization works
  (`filter` test `:151-159`, `path_scope` test `:236-241`). Scope semantics
  (empty=open, exclude-only active, exclude beats include, `*` crosses `/`,
  comma globs one fingerprint row): `path_scope.rs:64-122`, tests `:156-251`.
- Time crate: leap-second correct (probe `23:59:59` + 1.5 s nanos renders
  `…T23:59:60.500Z`, matching chrono); year extremes −262143…10000 incl.
  padding match `to_rfc3339_opts(Millis)` (`crates/time/src/lib.rs:99-116`;
  tests `:209-230`); 32-byte buffer sufficient for all constructible years.
- Log plan: flag>env>default precedence, build-dependent defaults, `RUST_LOG`
  append-last + tie/specificity pinned (`plan.rs:518-813`,
  `filter.rs:118-179`); guard flush idempotent, poison-tolerant
  (`src/logging.rs:203-222`, tests `:373-526`); bare-filename parent skip,
  lossless sink (`install.rs:37-47,63-70`, tests `:429-463`).
- Dispatch fail-closed crypto/proto apart from N-01/N-07/N-10: block
  alignment/key-size/empty (`crypto.rs:34-48`); descriptor md5/remote/size
  gate, base-revision two-token parse (`proto.rs:213-247`); wire walker
  rejects groups/truncation (`proto.rs:100-153`, test `:254-270`);
  minor-version + codename authority incl. Bilibili-cn (`dispatch.rs:109-160`,
  tests `:572-593`); master-blob pin (`metadata.rs:173-186`).
- Model values: query byte table (`crates/model/src/query.rs:16-20`, test
  `:27-39`); region ids/hosts/channel tuples pinned (`region.rs:161-234`);
  preset `(1,0)` vs query `(1,1,1)` channel-tuple distinction deliberate
  (`url.rs:95-104`).
- Audio ordering: selection dedupes (`src/cli.rs:557-576`); fingerprint sorts
  (`src/repair/session.rs:699-700`); REPORT sorts; scan-file render
  canonical-order — HashSet order never reaches bytes.
- Main/exit mapping: clap errors → usage 1 (not clap's 2), help/version → 0
  (`src/main.rs:153-157`, `crates/cli/src/shims.rs:19-24`, tests `:68-92`);
  worker arithmetic saturates (`src/main.rs:98-100`, tests `:165-188`).
- Resume matrix: output-affecting vs environmental split, both-orders
  `--resume`/`--fast-resume` conflict, recorded revalidation, `plan_out`
  path-not-restored implemented and tested (`src/cli.rs:128-155,941-1223`).
- Case-sensitivity split deliberate: `--biz/--output/--repair-mode`
  exact-lowercase (probe-verified; ids must match flag spelling,
  `region.rs:54-56`), while `--audio` and log levels accept any case.

### Lock / fast-resume / report / leaves

- Lock staleness design: no wall-clock/PID rule to go wrong — OS handle lock,
  released on death (`app/lock/src/lib.rs:14-22,207-217`); file deliberately
  never unlinked by `Drop`. Body guard refuses foreign/hard-linked/swapped
  files (`:271-342`, with tests). Contrast S-05/S-06 surfaces.
- Fingerprint/Target completeness: `Fingerprint::differences` enumerates all
  25 fields (`schema.rs:188-221` vs struct `:154-184`);
  `target_identity_of`/`fingerprint_of` cover every output-affecting
  `RunCtx` field (`session.rs:698-728` vs `config.rs:124-221`); exclusions
  are the documented environmental set. `TargetIdentity::differences` covers
  all fields + nested dispatch (`schema.rs:277-307`). Remaining risk is the
  *manual* `CONFIG_REVISION` (`schema.rs:28-38`): a semantics-changing update
  without bumping it can reuse old rows; no build hash recorded.
- Version/corrupt gates for meta: distinct schema vs config-revision errors
  (`db.rs:198-227`); missing table/meta fail-closed (`:171-190`); wire codec
  refuses bad marker/truncation/trailing bytes (`wire.rs:42-61`). Deprecated-
  hash sentinel sound: rolls require two present different hashes
  (`session.rs:805-827`); failed fetches carry recorded hash/patch forward
  (`:837-870`). Contrast S-02 (file/manifest rows not covered).
- Recorder/store gating: only `Skipped`/`Repaired` with known owner recorded
  (`session.rs:347-358`); `store` no-op for plain/read-only/purge-only/
  discarded (`:1176-1183`); vanished files skipped not bogus-rowed
  (`:1269-1274`). Contrast S-13 outcome wording.
- SUMMARY key order: `conditional_extras` (`app/report/src/summary.rs:432-522`)
  emits exactly README's fixed order (README:239-246), pinned
  (`app/report/src/tests.rs:357-385`). Unflagged runs gain no keys.
- Meter/counter core: `try_charge` CAS all-or-nothing, no overshoot under
  contention (`app/util-counter/src/counter.rs:54-74`); `try_refund`
  saturates at zero with report (`:96-111`); `Meter::settle` charges before
  reporting verdict from committed value (`ledger.rs:272-286`);
  `deleted_extra_bytes` saturates (`summary.rs:240-242`). Refund-by-adjust
  re-checked against live ceiling (`temp.rs:906-916`). Contrast S-09 bypasses.
- Exit table: macro pin forces contiguous codes from 0 in `ALL` order
  (`crates/exit/src/lib.rs:60-74`); girpr 0–5 (`src/config.rs:28-69`) matches
  README; `main.rs:87-88` converts via `#[repr(u8)]`; clap remapped off 2
  (`main.rs:153-157`); failed file outranks runtime ceiling for exit 3
  (`mod.rs:1874-1880`); panicked check tasks fatal exit 3 not damage 4 where
  the payload path is used (`jobs.rs:407-415`). Contrast S-07 arms that lose
  the payload text (not the exit class).
- Async-join happy path: bounded window, input-order restoration, zero-jobs
  clamp, panic recovery for `String`/`&str` covered
  (`crates/async-join/src/lib.rs:300-443`); dropping the stream cancels
  buffered futures; blocking setup guard outlives work (`:108-119`).
  Repair/scan callers fold `Lost`/`Failed` into counted failures rather than
  dropping slots (`jobs.rs:339-350`, `scan.rs:352-358`).
- `TempDir::new`: random `tempfile` names under one root prevent
  cross-process/cross-test collisions, remove-on-drop for created trees
  (`crates/tempdir/src/lib.rs:154-166,235-241`). Contrast S-12 `absent`/`at`.
- Report rendering: one `Record` renders text and JSON
  (`app/report/src/record.rs:138-171`); `u64::MAX` estimates unsigned on both
  planes (`record.rs:46-56,82-96`); broken-pipe propagated to `emit` policy
  instead of panicking (`emit.rs:48-56`).

### Tests / tools / docs

- Exit codes: girpr 0–5 match `src/config.rs:28-51`, README contracts and
  `REPAIR_FLOW.md` diagram 2. Gircap 0–4 match
  `tools/capture/src/exit/mod.rs:28-42` + pinning test (`:115-128`). Sync
  2 (usage) / 3 (runtime) / 4 (diff) matches README and `run_error_text`
  (`test-support:710-722`). Clap errors remap to usage in all three tools.
- SUMMARY conditional tail order in README (`:240-246`) matches
  `conditional_extras` exactly (`app/report/src/summary.rs:432-523`), incl.
  `resume_state`/`resume_skipped` last.
- Flag defaults: `--jobs 4` / `--chunk-window 4` (`cli.rs:26,63,371`;
  `CHUNK_FETCH_WINDOW=4` at `file/mod.rs:130`); `--resume` conflict list
  (`cli.rs:128-156`) vs README table and `OUTPUT_AFFECTING_FLAGS` test
  (`cli.rs:828-851`) consistent. Help snapshot (`tests/cmd/help.trycmd`)
  width-insensitive (no `wrap_help`; piped stdout).
- Fast-resume codec/gates are the strong example: literal-byte pins
  (`wire.rs:211-257`), one-read-transaction meta validation with both version
  gates (`app/fast-resume/src/db.rs:198-242`), sidecar-before-redb open.
  Contrast T-07 (sync cache).
- Ports: every focused-area server binds `127.0.0.1:0` ephemeral
  (`app/test-fixtures/src/lib.rs:979`, `artifact_server.rs:317-333`,
  `app/test-http/src/lib.rs:161`, wiremock). No fixed-port collisions;
  `127.0.0.1:1` in `tests/process.rs:345` is an intentional dead endpoint.
- Scratch isolation: `TempDir::new` random names + `Drop` removal under one
  `<temp>/girpr-test/` root (`crates/tempdir/src/lib.rs:154-166,233-246`)
  addresses nextest parallel collisions; no fixed-name scratch dirs in the
  focused trees.
- Timing tests mostly avoid wall sleeps: injected sleepers
  (`RecordingSleep`/`ZeroSleep`), condvar gates
  (`repair_machinery.rs:1731-1749`), commit-interval backdating
  (`tools/sync/cache/src/write.rs:345-352`). T-01/T-02 are the exceptions.
- Capture schema version docs/code agree (= 3); bundle path containment has
  explicit escape tests (`verify/bundle.rs:151-156,273+`); `rebuild` rechecks
  index arithmetic rather than trusting it (`verify/materialize.rs:214-220`).
  Sync cache positives: same-microsecond backup naming (atomic claim + `_n`
  suffix, `backup/publish.rs:180,588,626`; suffix parsing
  `open.rs:562-575`); truncation/trailing/closed-kind refusals pinned
  (`wire.rs:272-319`); `init_meta` write-free fast path re-reads inside the
  write txn (`cachedb.rs:374-467`).
- Sync mtime helpers in tests are safe: 60 s `age()` steps
  (`tools/sync/test-support/src/lib.rs:416-423`), fast-resume `stamp_ago(10s)`
  (`tests/fast_resume.rs:56-58`) vs the 2 s coarse-tick guard, machinery ages
  by 24 h (`tests/repair_machinery.rs:633-639`); most tests pin/restore mtimes
  explicitly (`sync_mtime`) — no concrete natural-mtime flake found. Residual
  risk sits in the product semantics pinned (S-04), incl. FAT 2 s granularity
  (round-trip still works since the read-back stamp is already truncated).

---

## Cross-cutting observations (no separate findings)

- The same three shapes recur: **check-after-allocate** (N-01, N-02, S-06),
  **exact-string identity where the filesystem folds case** (P-02, P-03,
  P-14, R-03-adjacent), and **documented-but-unpinned dialects** (R-05/T-11,
  S-04, P-06, P-09). A later pass should grep for those shapes rather than
  re-auditing area by area; the negatives above mark where each shape is
  currently handled correctly.
- Several "correct" behaviours depend on a *second* gate downstream (final
  whole-file MD5 for R-01/R-03, slice re-hash for N-20b, descriptors for
  N-10). Those backstops are real but convert wrong results into wasted
  work and misleading counters; findings above record which layer currently
  pays for the failure.
