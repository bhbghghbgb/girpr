# Refactor / restructure research — girpr workspace

**Scope:** the whole Cargo workspace at `494ee09e` — the `girpr` product
(`src/` + the girpr-only leaves in `app/`), the cross-program leaves in
`crates/`, and the dev tools `gircap` (`tools/capture/`) and `girsync`
(`tools/sync/`). This is a research report: findings only, no code changes.
Each finding carries its evidence (paths/lines/sizes in this checkout), the
improvement it enables, and its behavior-preservation risk. A finding whose
fix would change observable behavior says so explicitly; it is not presented
as a pure refactor.

**Classification used below**

- **Pure refactor** — move/extract/deduplicate with identical observable
  behavior (byte outputs, exit codes, wire formats, published artifacts,
  commit timing). Mechanical verification: existing suite unchanged.
- **API/type refactor** — internal APIs and types change (allowed: no
  production users, backwards compatibility not required), behavior preserved.
- **Behavior-adjacent** — the fix plausibly changes an observable edge
  (error wording, abort timing, allocation caps, help bytes). Needs an
  explicit decision and contract tests, not just a green suite.

## Baseline measurements (this checkout)

| Measure | Value |
|---|---|
| Tracked `.rs` files / lines | 377 files / 216,807 lines |
| Workspace packages (`cargo metadata --no-deps`) | 54 (24 in `crates/`, 19 in `app/`, rest in `tools/` + root) |
| Targets | 99 (54 lib, 4 bin, 39 test, 1 bench, 1 custom-build) |
| Lockfile packages | 443 (`Cargo.lock`, 104 KB) |
| `#[test]`/`#[tokio::test]` attributes | ~2,720 (2,688 distinct names) |
| Markdown | ~14,600 lines (`README.md` 1,421 · `REPAIR_FLOW.md` 1,351 · `tools/sync/README.md` 1,785 · `tools/capture/docs/` ~3,380) |
| Largest areas | `tools/capture/src` 42,461 · `src` 35,362 · `tools/sync/src` 18,980 · `tests/` 18,164 · `tools/sync/tests` 15,610 · `app/fetch` 10,752 |
| `TODO`/`FIXME`/`XXX`/`HACK` in `.rs` | 0 hits |

Top files by total lines (prod + inline tests): `src/repair/session.rs`
4,347 · `tools/sync/cache/src/open.rs` 3,116 · `app/fetch/src/sophon/stream.rs`
3,087 · `src/repair/file/temp.rs` 2,930 · `src/repair/phases/post.rs` 2,898 ·
`tools/capture/test-support/src/lib.rs` 2,856 · `src/repair/file/inplace.rs`
2,845 · `tools/sync/tests/sync.rs` 2,708 · `tools/capture/src/emit/index.rs`
2,652 · `src/repair/mod.rs` 2,596.

## Assumptions (validate before implementing)

1. **Byte contracts are normative, not implementation detail.** The
   `REPORT`/`PLAN`/`PROGRESS`/`SUMMARY` stdout records and their key order,
   exit codes 0–5, the `--plan-out` JSON document, the fast-resume and
   girsync-cache postcard/redb row bytes, gircap's published artifact bytes,
   and the Sophon/HYP wire spellings are contracts pinned by tests and by
   `README.md` ("Machine contracts"). A refactor must reproduce them
   byte-for-byte unless the finding is marked behavior-adjacent. Internal
   APIs/types may change freely (no backwards-compatibility requirement).
2. **The disk is an HDD (`E:`) and stays one.** No finding may require moving
   the project or `target/` to another disk. Build-time findings are judged
   against that constraint only. The existing profile is already HDD-tuned
   and deliberate (`Cargo.toml:375-415`: `incremental = false` after a
   ~50 GB incremental-cache incident, `codegen-units = 4`, `debug = 0` for
   tests, thin LTO for release; `.cargo/config.toml` selects `rust-lld`).
   Do not churn profiles.
3. **Crate-splitting for cache locality is a real, stated design goal**
   (`Cargo.toml:147-150,260-264,278-282`, `src/lib.rs:43-45`): acyclic leaves
   keep heavy external deps (prost/protoc, chrono, url, winapi-util, serde
   derive, backoff+tokio) compiled across product edits. With
   `incremental = false`, every reverse-dependent rebuilds from metadata on a
   leaf edit, so sinking a heavy leaf into the facade is a measurable HDD
   cost. Sinking/merging verdicts below weigh this per crate.
4. **Test-name paths are load-bearing.** `.config/nextest.toml` pins 11
   overrides by `package + binary + fully-qualified test path` (e.g.
   `repair::file::inplace::tests::…`, :201-205). Moving or renaming a pinned
   test (or its module) silently drops its `success-output` visibility — the
   filter matches nothing and nobody is told. Any module move in F3 must
   update the filters in the same commit. Likewise `docs/06-panic-audit.md`
   names sites by file+symbol; moves must update it.
5. **New libraries only if maintained, popular, and cross-platform.** Every
   hand-rolled area was assessed against the already-vetted workspace
   dependency set first (F8). Only one candidate (prost encoding
   primitives, already a dependency) makes the cut; several tempting swaps
   are explicitly rejected with reasons.
6. **Line counts** are `git ls-files '*.rs'` at `494ee09e`, cross-checked
   against a filesystem walk (identical totals). "Prod lines" = lines before
   the inline `#[cfg(test)] mod tests` where one exists; a few files
   interleave test drivers, noted where material.

---

## Findings

### F1 — Protobuf wire walk duplicated byte-for-byte between girpr and gircap

**Classification: pure refactor (extraction) / behavior-adjacent (prost swap).**

**Evidence.** The hand-rolled varint/field/group walk and the manifest
entry-count caps exist twice, near-verbatim:

- girpr: `app/fetch/src/sophon/stream.rs:287-493` (`read_wire_varint`
  :301-321, `next_wire_field` :342-353, `skip_wire_group` :364-375,
  `read_wire_field` :383-427, `ensure_chunk_manifest_entry_counts_with_caps`
  :437-467, `ensure_chunk_manifest_decoded_counts` :477-493; caps
  `MAX_MANIFEST_FILES/CHUNKS` at :211-227).
- gircap: `tools/capture/src/manifest/mod.rs:404-614` (same items at
  :406-410, :418-438, :459-470, :481-492, :500-544, :554-586, :589-614; same
  caps at :385-402). **119 codeish lines match exactly (difflib ratio 0.88)**;
  doc comments are also verbatim (group-skip rationale `stream.rs:335-341` =
  `mod.rs:452-458`). The only difference is the error type
  (`anyhow::ensure!` vs `Err(format!(…))`).
- Both sides already share the message types (`crates/proto/src/lib.rs:36-40`
  is generated code; gircap re-exports it at
  `tools/capture/src/manifest/proto.rs:19`), so the walk is the odd one out.
- Tests duplicated too: `stream.rs:2481-2782` vs
  `tools/capture/src/manifest/tests.rs:616-884` (same test names at :621,
  :751, :783) — ~120-180 lines. The wire-encoder test helper is copied in
  four more places (`stream.rs:2482`, `app/fetch/src/sophon/patch.rs:833`,
  `src/repair/phases/manifest.rs:1554`, `tools/capture/tests.rs:568`).
- In-workspace precedent: `app/dispatch/src/proto.rs:100-153` already walks
  protobuf with `prost::encoding::{decode_key, decode_varint}`.

**Improvement.** Extract the walk + counters into `crates/proto` (it already
owns the byte layout nobody else may diverge on), generic over the error
type or returning a small typed `WireWalkError` each caller maps to its own
wording. One implementation, one cap table, one test suite; the duplicated
tests collapse with it. The girpr-only patch-manifest walk
(`stream.rs:495-579`) has no capture counterpart and stays.

**Optional follow-up (behavior-adjacent — decide explicitly).** Replace the
hand walk with prost's encoding primitives, as dispatch does. Risk is
**medium**: the hand walk's contract is subtle — stop at first malformed
field and defer the error to the real decoder (`stream.rs:326-333`), skip
groups so post-group entries still count toward caps (:335-353), and mask
the tenth varint byte instead of rejecting overflow (:310-314). Prost's
`decode_varint` rejects overlong/overflow encodings the hand walk masks.
Since the prost decoder runs immediately after and reports malformed bytes
anyway, the decoded output should not change — only *which* inputs abort
the pre-count early (allocation-cap timing) — but the group-skip semantics
must be preserved explicitly (dispatch's walker *rejects* groups,
`proto.rs:144-149`). Do the extraction first; treat the prost swap as a
separate, contract-tested step.

### F2 — Parallel redb/postcard storage layers: fast-resume vs girsync-cache

**Classification: API/type refactor, behavior must be preserved byte-for-byte.**

**Evidence.** `app/fast-resume` and `tools/sync/cache` are two implementations
of the same storage mechanics (fast-resume's own doc says "modelled on
girsync's cache write", `app/fast-resume/src/write.rs:11-12`):

- **Batched writes (~180-220 semantic prod lines):**
  `tools/sync/cache/src/write.rs:24-292` vs `app/fast-resume/src/write.rs:33-451`.
  Identical constants `COMMIT_BATCH=50`, `COMMIT_BYTES=256MiB`,
  `COMMIT_INTERVAL=5s` (sync :26,31,36 = fast :34,39,43); identical
  `CommitLimits`/`Default` (:40-58 = :47-61); `with_policy` fixing
  `Durability::Immediate`; `begin_txn`/`maybe_commit` threshold check
  `dirty>=max_ops || bytes>=max_bytes || elapsed>=max_interval`;
  `flush_txn`/`commit` take-commit-reopen-reset sequence. Only 72 lines match
  textually because of renames (`CacheWrite`→`StateWrite`) and the error
  taxonomy (`anyhow` contexts vs typed `StateError`).
- **Wire codec (~25 lines):** `app/fast-resume/src/wire.rs:30-61`
  (`encode_row`/`decode_row`, `FMT_V2`, trailing-bytes refusal) vs
  `tools/sync/cache/src/wire.rs:47-100` (`encode_rec`/`decode_rec`, same
  skeleton; sync adds legacy bare-meta decode).
- **Sidecar lock (~25-30 lines):** `tools/sync/cache/src/lock.rs:31-73` vs
  `app/fast-resume/src/db.rs:109-194` (same `"-lock"` suffix, open options,
  `WouldBlock→Taken` mapping; fast adds a non-creating probe).
- **Handle/begin_read (~20 lines):** `tools/sync/cache/src/db/handle.rs:15-61`
  vs `app/fast-resume/src/db.rs:49-73`.
- Tests mirror with the same numbers (sync `write.rs:471-529` vs fast
  `write.rs:631-682`) — ~120 test lines of semantic duplication.

The schemas themselves are genuinely different (`VerifiedRec{size,mtime_ns}`
vs `FileRec{kind,size,mtime_ns,hashes}`) and must not be unified.

**Improvement.** A shared leaf (e.g. `crates/redb-batch` or an extension of
an existing leaf) owning: the batched-write state machine parameterized by
table names and limits (`CommitLimits` values stay per-caller data), the
generic postcard row codec skeleton, and the sidecar-lock open/lock mapping.
Each program keeps its schema, row types, error taxonomy (map the leaf's
errors at the boundary), and published bytes.

**Behavior risk: medium, specific.** Commit *timing* is observable:
`COMMIT_BATCH`/`COMMIT_BYTES`/`COMMIT_INTERVAL` and `Durability::Immediate`
placement decide what survives a kill and what the next run re-reads. The
extraction must parameterize, not re-tune, those constants, and row encoding
must stay byte-identical (same `postcard` calls in the same order). Current
tests pin the constants in both crates (`write.rs:333-354`, `:786-801`) —
keep both pins against the shared implementation.

### F3 — Oversized girpr-core files and functions: move-only splits

**Classification: pure refactor if move-only; see assumption 4 for the
nextest-filter hazard.**

Prod sizes (tests excluded): `src/repair/mod.rs` **2,179** ·
`src/repair/session.rs` **1,762** · `src/repair/file/inplace.rs` 1,266 ·
`src/repair/phases/post.rs` 1,201 · `src/repair/file/temp.rs` 1,091 ·
`src/repair/file/mod.rs` ~825 (+ ~308 lines of `#[cfg(test)]` drivers) ·
`src/cli.rs` 812 · `src/repair/jobs.rs` 775 · `src/repair/purge.rs` 676 ·
`src/repair/phases/check.rs` ~550 (+ test-only `verify_plan_with`).

Largest prod functions (excl. test drivers): `jobs.rs:141` `run_units`
~360 lines (prereq barrier, tick budget, ctx build, repair window, check
window, final fold are already branch/comment-delimited) ·
`repair/mod.rs:717` `build_and_assert_plan` ~273 · `cli.rs:417` `into_ctx`
~254 (range checks, endpoints, resume load, fingerprint resolution, ctx
assembly) · `phases/metadata.rs:256` `fetch` ~264 (five comment-delimited
waves) · `session.rs:1511` `store` ~251 and `:1186` `prepare` ~210 ·
`repair/mod.rs:1416` `execute_phase` ~205.

**Improvement (move-only splits, no logic edits):**

- `repair/mod.rs` → keep `run`/`PlanPhase`/`PlanOutcome` (:108-218) in
  `mod.rs`; `plan.rs` = :219-1415 (fetch/build/scan/estimate/publish/
  deprecated-fetch); `execute.rs` = :1416-2179 (execute/finish/store/
  lock/stale-sweep/purge-before/post/flags). The plan/execute seam is
  already a named boundary in the code.
- `repair/session.rs` → `observations.rs` (:48-286), `recorder.rs`
  (:287-407), `gate.rs` (:623-870), `identity.rs` (:871-1185); keep
  `prepare`/`store` (:1186-1762) as the lifecycle core.
- `repair/file/temp.rs` → reuse-slice (:463-756) and sink/write (:757-944)
  as submodules (avoid the name `reuse.rs` — `src/repair/reuse.rs` exists).
- `repair/file/inplace.rs` → window (:718-928), verify/redo (:929-1266).
- `repair/phases/post.rs` → `audio_move.rs` (:744-1201), purge-after spawns
  (:291-743); keep `publish_persistent`/`publish_bytes` (:169-269) in post.
- `jobs.rs::run_units` → extract ctx-build (:215-248) and tick-budget
  (:192-213); `cli.rs::into_ctx` → extract endpoint resolution and
  resume/fingerprint resolution (also F4G); `metadata.rs::fetch` → extract
  the local-reads wave (:354-405) and build wave (:407-480).

**Behavior risk: low, but not zero.** Move-only splits preserve behavior by
construction; the hazards are mechanical — (a) nextest overrides pinning
fully-qualified test paths (assumption 4), (b) `docs/06-panic-audit.md` site
names, (c) `#[cfg(test)]` drivers interleaved in `file/mod.rs:395-737` and
`phases/check.rs:88-255` must move with their cfg, not be "cleaned up" as
prod code (they are labeled test seams with wiring-test rationale at
`file/mod.rs:809-813`).

### F4 — Repeated patterns inside girpr that want one helper

**Classification: pure refactor (A, C, D, E, F, G) / careful (B, H).**

- **A. `settle_reservation` — verbatim duplicate (highest confidence).**
  `src/repair/file/temp.rs:980-999` vs `src/repair/persistent_exec.rs:226-245`:
  identical delta-`cmp` → `adjust_download_bytes` → live-vs-limit check →
  `stop(StoppedBy::Download)` + warn; only the signature (`&FileCtx` vs
  `&Summary`) and one warn word ("a body" / "a persistent body") differ
  (verified by reading both). Extract
  `settle_download_reservation(summary, reserved, consumed, context)` beside
  `note_write`/`reserve_write` in `file/mod.rs`. The reserve+stop+warn pair
  at `temp.rs:867-875` ≈ `persistent_exec.rs:91-95` folds into the same
  helper family. Pure refactor; the warn wording is log text — keep both
  spellings via the context parameter.
- **B. Write-charge pair, two shapes (careful).** `file/mod.rs:1002-1036`
  (`note_write`/`reserve_write`, bail on refusal) vs
  `persistent_exec.rs:179-210` (`write_charge_hooks`, bool hooks,
  verified-refusal refunds both meters). Same invariant — live-reserve
  before bytes land, settle-note after the gate, verified refusal refunds
  live — implemented twice. A `WriteCharge` guard in `file/mod.rs` could
  serve both, but refund-on-refusal semantics are pinned by
  `persistent_exec.rs:638-760` tests (including the recent
  refund-a-committed-charge fixes in git history). Refactor only with those
  tests driving; risk medium.
- **C. Recorder gate sequence ×4.** `jobs.rs:587-606`,
  `jobs.rs:638-659` (twice, identical for Skipped/Repaired),
  `file/mod.rs:509-529` (test driver): snapshot-if-recorder +
  `Repaired→RecorderOutcome` match duplicated. Helper beside the existing
  `session.rs:392` `note_outcome` / `:781` `gate_snapshot_for`. Pure refactor.
- **D. Fail-fast fold idiom ×5.** `tick_outcome(Failed)` + tally +
  `if fail_fast() { abort() }` at `jobs.rs:330-354,727-731`,
  `persistent_exec.rs:160-163`, `file/mod.rs:588-596,715-719`. Helper near
  `note_stopped` (`repair/mod.rs:2101`); keep per-site log lines.
- **E. Root-or-`contained_join` idiom ×8.** `file/mod.rs:825-828`,
  `jobs.rs:518-521`, `phases/check.rs:162-165`, `scan.rs:187-188,410-411`,
  `session.rs:787-788,831-832`, `scope/report.rs:96-99`: one
  `resolve_rel(game_dir, root, rel)` helper (or `FileCtx::join_rel`).
  Pure refactor.
- **F. `session::prepare` discard-fresh ×7 + DB-read matches ×3.**
  `session.rs:1226,1236,1245,1264,1297,1353,1378` repeat
  warn + `discard_strict` + `fresh`; the `read_meta`/`snapshot_files`/
  `snapshot_manifests` matches (:1288-1309,1337-1365,1369-1390) differ only
  in call and label. A local `discard_fresh(session, current, why)` closure
  and a `read_or_discard` helper inside `prepare` remove ~60 lines without
  touching semantics. Pure refactor — but note `prepare`'s branches encode
  the `--fast-resume`/`--resume`/plain discard contract (README "Fast
  resume"); keep each branch's outcome mapping explicit in the helper's
  parameters.
- **G. Symmetric pairs in `cli.rs`/`config.rs`.** Endpoint resolution ×4
  (`cli.rs:478-493` hyp/sophon × flag/env) + ×2 in `api_bases`
  (`config.rs:391-408`) → one `endpoint_pair(flag, env_name, source)`;
  identical-shape range checks (`cli.rs:436-467`) → `bounded(name, value,
  1, max)`. Pure refactor. **Do not** remove the endpoint re-validation in
  `RunCtx::api_bases` (`config.rs:389-410`): it is load-bearing because
  `RunCtx` fields are `pub` and tests mutate them post-construction
  (`config.rs:570+`). See F5 for the type-level fix and its cost.
- **H. Publish skeleton ×3 (partial unify only).** `post.rs:243-269`,
  `persistent_exec.rs:502-517`, `persistent_exec.rs:325-343` share
  check → skip-if-equal → ensure-parent → atomic publish. **Keep separate:**
  `temp.rs:1078` raw rename (pre-verified tmp, delete-on-mismatch) and
  `scope/report.rs:513-518` plan-out write (documented symlink/mode
  semantics :497-512). Risk medium if unified blindly; low for the three
  named sites.

### F5 — Stringly-typed and tuple-soup values; god structs

**Classification: API/type refactor. Behavior preserved except where noted.**

- **`(String, Vec<SophonChunkFile>)` "per-manifest" ×6** —
  `repair/mod.rs:501,679,1017`, `phases/manifest.rs:412`, `session.rs:199`,
  plus `persistent.rs:324` `Vec<(String,String)>`. The `String` is the chunk
  **URL prefix, not a manifest id** — `session.rs:193-195` has to warn about
  exactly this. A named `FetchedManifest { url_prefix, files }` removes a
  documented footgun at every destructure site.
- **`api_bases() -> (Option<String>, Option<String>)`** (`config.rs:389`):
  hyp/sophon order is implicit (destructured at `metadata.rs:67`). Named
  `ApiBases` struct. Same for `parse_audio_selection -> (HashSet<String>,
  bool)` (`cli.rs:769`): its own doc (:767-768) admits the bool "only feeds
  logging" and the sole prod caller discards it (`cli.rs:528`). Drop it or
  name it.
- **Audio codes are plain `String` end-to-end** (`config.rs:147`,
  `metadata.rs:51`, `normalize_audio_lang -> Option<String>` `cli.rs:802`):
  a canonical-code newtype (constructed only via the existing
  normalizer/parser) would make "already canonical" a type fact instead of
  a repeated runtime re-check (`validate_recorded_consistency`,
  `cli.rs:743-754`). API change; behavior preserved if normalization stays
  at the same boundaries.
- **`&'static str` vocabularies:** `PersistentState.status`
  (`persistent.rs:295`, values `published/listed/suppressed/skipped` set at
  `repair/mod.rs:933,1497,1950,1996`), `StoreOutcome.state` (`session.rs:412`),
  `note_stopped(flag: &'static str)` (`repair/mod.rs:2101`). Enums are
  behavior-safe internally. **One exception:** the `stopped=` SUMMARY value
  is a published contract string (flag name) — keep the string at the emit
  boundary (`repair/mod.rs:2080-2084` already maps typed `StoppedBy::flag()`
  to it; do not "simplify" that mapping away).
- `owners: HashMap<String,String>` rel→subsystem-key (`session.rs:88,350,355`;
  format documented :66-71); `(String,String)` `tree_rels`
  (`persistent_exec.rs:355,380`); `Vec<(String,PathBuf,Option<u64>)>` stale
  candidates (`post.rs:604`); `Vec<(String,String,VerifiedRec)>`
  (`session.rs:1553`). Lower priority; name them when touched.
- **God structs:** `RunCtx` = **30 fields** (`config.rs:143-255`); `Args` =
  30 fields (`cli.rs:115-380`) mirroring it 1:1 through `into_ctx`.
  Sub-structs (`EndpointOverrides` for the 4 endpoint strings
  `config.rs:233-244`, `ModeFlags`) are the right shape, **but** `RunCtx`
  fields are `pub` and mutated directly by tests (`config.rs:570+`) — this
  is a breaking test-seam change, not a pure refactor. Do it only as a
  deliberate API pass, or not at all. `Summary` (20 fields,
  `app/report/src/summary.rs:49`) + `SummaryFlags` (24 fields, :298) are
  mutated directly at ~20 sites across `src/repair/**` (`mod.rs:288-289,
  639,919-940,…`, `jobs.rs:183-184`, `post.rs:213,282-287`); typed flag
  setters cross the `app/report` crate boundary — note, don't churn
  blindly. `FileCtx` = 13 fields (`file/mod.rs:746-771`); `PlanPhase`
  (13, `repair/mod.rs:143-190`) vs parallel `PlanWork` (9, :401)
  hand-converted field-by-field (:380-394) — a `From` impl or merged bag
  removes a silent-omission hazard. `RunCtx → UnitInputs → UnitCtx →
  Arc<FileCtx>` (`jobs.rs:90-118`) duplicates `http`/`game_dir`/
  `persistent`/`summary` at each level.
- **Long parameter lists** (8-9 args, several already
  `#[allow(too_many_arguments)]`): `persistent.rs:547`, `repair/mod.rs:1012`,
  `repair/mod.rs:1632` `finish_with_store`, `file/inplace.rs:929`,
  `phases/manifest.rs:402` `fetch_latest`, `phases/manifest.rs:128`.
  The in-tree model exists: `scope/limits.rs:32` `Preflight` struct,
  documented "rather than a three-argument call" (:28-31). API refactor,
  low risk.
- **Re-validation that looks redundant but is deliberate — preserve:**
  endpoints (F4G), fingerprint round-trip in `session::prepare`
  (:1323-1334, documented race guard), chunk ranges at `file/mod.rs:818-824`
  ("build_plan already validated"), scope re-decision over refreshed
  markers (`post.rs:198-209`). Defense-in-depth against `pub`-field
  mutation and record tampering; dedupe by typing (newtypes), never by
  deletion.

### F6 — Crate boundaries: four merges/sink, the rest holds

**Classification: pure refactor (dependency-graph only).**

The workspace is already split into cross-program leaves (`crates/`, 24),
girpr-internal leaves (`app/`, 19), and tool-internal leaves. Per-crate
audit against actual prod consumers (Cargo deps + code usage):

**Sink/merge (small, verified):**

| Crate | Size | Consumers | Action |
|---|---|---|---|
| `app/util-counter` | 315 lines (incl. ~200 test) | **one**: `app/report` (`app/report/Cargo.toml:29`; `ledger.rs:18`, `summary.rs:5`) | **Sink** into `app/report/src/` as a module (3 fns, zero deps; test module moves with it). Only clear sink in the workspace. |
| `crates/exit` | 77 lines, macro only, **no tests** | girpr (`src/config.rs:21,28`), gircap (`tools/capture/src/exit/mod.rs:23,28`) — both already depend on `girpr-cli` | **Merge into `crates/cli`** (optional). Saves one rustc invocation; zero dep cost. |
| `crates/value-ranges` | 254 lines, one generic fn | all 3 programs, all via CLI flag checks; all already depend on `girpr-cli` | **Merge into `crates/cli`** (optional, same reasoning). |
| `crates/retry-driver` | 455 lines | girpr-fetch + gircap-http — retry's exact consumer set; dep is one-directional (`crates/retry-driver/Cargo.toml:18`) | **Merge into `crates/retry`** (eligible, optional). No cycle risk. |

Together: 54 → 50 workspace members, four fewer rustc invocations per
build, no dependency-graph harm. Keeping any of them is also harmless —
these are tidy-ups, not defects. Note the honest justification for the
zero-dep micro-crates is drift prevention (one spelling/code/table), not
build time (assumption 3); merging into their consumers' existing leaf
preserves that property.

**Keep (negative findings — do not churn):**

- `crates/proto` — strongest case in the workspace: vendored-protoc
  codegen (`crates/proto/build.rs`), byte-critical field names (`chuncks`,
  `unknown_field6`, `lib.rs:20-29`), tests deliberately external
  (`lib.rs:42-44`) so test edits don't regen types.
- `crates/chunk-cost` (226 lines) — highest fan-in of any small crate:
  18 files across girpr + gircap; one saturating fold feeds `PLAN` total,
  `SUMMARY plan_download_bytes`, the `--max-download-bytes` ceiling, and
  gircap's ranking. Sinking duplicates a money figure.
- `crates/audio-language` (204) — the 4-entry code/display table is a byte
  contract (girpr scan file has no trailing newline, gircap fixture does;
  `lib.rs:116-132`). Sinking duplicates the table.
- `crates/chunk-identity` (196) — cannot sink into `girpr-digest` (needs
  proto's `SophonChunk` view) nor `girpr-proto` (deliberately logic-free).
- `crates/fs-names` (315) — all 3 programs, policy-parameterized
  (`lib.rs:8-11`); owns `dunce` in one place.
- `crates/time` (250) — all 3 programs; owns chrono so callers don't (F8.6).
- `crates/fs-identity` (445) — owns the platform wrappers that keep the
  workspace `unsafe`-free (`Cargo.toml:124-125` deny); zero-index sentinel
  handling (`lib.rs:77-88`) is correctness-critical and shared.
- `crates/request-url` (310), `crates/path-shape` (378), `crates/hyp-wire`
  (328), `crates/filter` (991) — genuinely multi-program mechanics with
  parameterized policy (F8.3-5). `hyp-wire`'s `terminal_retcode`
  (`lib.rs:177-179`) is girpr-only policy in a shared crate — documented
  (`lib.rs:156-158`), harmless; move it to `app/fetch` only opportunistically.
- `app/line-reader` (104 lines, girpr-only but 4 consumer crates) — already
  the correct pattern: hosting it in `util-ini` would force
  audio/dispatch/persistent-plan onto rust-ini/serde_json/util-path;
  hosting in root `src/` creates a cycle. **Keep.**

**Directory semantics are leaky (optional honesty refactor).** The
`app/` = "girpr-only" vs `crates/` = "shared" convention does not hold for
two crates: `app/util-path` is consumed by girsync, girsync-cache and
girsync-cache-json, and `app/util-ini` by gircap. Either document that
`app/` means "product-adjacent" or move those two to `crates/` for
honesty. Behavior: none (path deps move); cost: churn across ~12 manifests.
Low priority.

**Standalone lockfiles (note, mostly keep).** Four `Cargo.lock` files
exist: root, `tools/capture/manual-tests/`, `tests/scripts/io-profile/iot-bench/`,
`tests/scripts/io-profile/iotime/`. Each standalone tree rebuilds its deps
on the HDD (iot-bench rebuilds redb; manual-tests rebuilds the gircap tree).
All three are deliberately outside the workspace gate (hand-run tools;
`tools/capture/manual-tests/Cargo.toml:5,17-19`). Folding them in would put
hand-run probes into the nextest gate — not recommended. At most, note the
duplication; no action.

### F7 — Oversized tool files; log-init skeleton ×3

**Classification: pure refactor (splits, AppendFile) / API refactor (log skeleton).**

- `tools/capture/test-support/src/lib.rs` — **2,456 prod lines, one file**,
  five concerns: in-process dispatch/`block_on` (:91-197), bundle
  source-keys + stale-bundle sweep (:220-800), `minimal_bundle`/`World`
  builders (:841-1581), axum `Mock` server (:1622-1942), hand JSON builder
  `J` + `build_table` (:1943-2456). Largest prod file in `tools/`. Split
  along those seams (test-only crate; zero shipped-behavior risk).
- `tools/sync/cache/src/open.rs` — 3,115 total = 1,327 prod + 1,788 tests
  (:1328). Prod alone is the #2 prod file in tools: module docs :1-110,
  `open_db` :303-440, published/hold registries :529-1164 (~635 lines),
  retain/meta helpers :1180-1327. Split registries from open/init.
- `tools/capture/src/emit/index.rs` — 2,651 total, interleaved prod
  (:1-941), tests (:943-2296), prod again (:2298-2651). The `Manifest`
  types living *after* the test module is a structural smell; move types +
  readme/A17 (:2298-2651) before tests or into their own module.
- Next tier: `tools/sync/cache/src/db/cachedb.rs` (968 prod),
  `tools/capture/src/select/mod.rs` (1,254 prod),
  `tools/capture/http/src/fetcher.rs` (1,194 prod, tests separate — fine),
  `tools/capture/src/manifest/mod.rs` (1,144 prod),
  `tools/capture/src/run/mod.rs` (1,092 prod),
  `tools/sync/test-support/src/lib.rs` (953, single-file test crate).
- **Log-init skeleton repeated per tool (~25-35 lines ×3).** Policy is
  shared (`crates/log`, `install.rs:146-202`), but
  `env_options` + `emit_env_warnings` + `LogPlan::resolve` + `subscriber_for`
  + `try_init` + `announce_log_file!` is re-assembled in `src/logging.rs:127-184`,
  `tools/capture/src/logging/mod.rs:122-182`, `tools/sync/src/logging.rs:75-125`.
  Legitimate per-tool differences (format Text/Json, `SpanFields`,
  girsync's `redb=warn` directive, girpr's static `WORKER_GUARD` vs tools'
  owned `LogGuard`) become explicit parameters; guard ownership stays
  per-tool. API refactor in `crates/log`; log bytes are contract — pin with
  existing log tests.
- **Gircap `AppendFile` wrapper is redundant (~33 lines).**
  `tools/capture/src/logging/mod.rs:73-102` + opener wrapper :197-200
  re-wrap what `crates/log::open_log_file` already does (append mode,
  `install.rs:37-47`); girpr and girsync pass `File` directly
  (`subscriber_for` accepts `FnMut(&Path) -> Option<FW: Write>`,
  `install.rs:158-159`). Delete the wrapper; gircap's append test
  (`mod.rs:234-254`) tests the shared property and stays. Pure refactor.
- Minor: capture-hash `measure_decoded` uses `Md5::new()` directly
  (`tools/capture/hash/src/lib.rs:562`) — the only direct `Md5::new` in
  `tools/` — instead of the `Sink` the same file uses at :85-92. Consistency
  only (~15 lines); its ceiling counting is local policy, not leaf code.

### F8 — Hand-rolled vs. maintained libraries: almost everything is already right

**Classification: mostly negative findings. No new external dependency is
recommended in this pass** (F1's prost primitives are already in the tree).

| Area | State | Verdict |
|---|---|---|
| Protobuf varint walk | Hand-rolled ×2 (F1) | Extract (pure) → optionally prost encoding (behavior-adjacent). Dispatch precedent at `app/dispatch/src/proto.rs:100-153`. |
| INI (`app/util-ini`, 1,963 lines) | On `rust-ini` (`ini.rs:606`, noescape deliberate — default mode eats backslashes in `C:\games`) | **Keep hand parts.** Pre-pass (`strip_ignored_lines` :549-594), last-match-wins scan (:63-97; gircap takes first-match in `[General]`, `tools/capture/src/emit/gamedir.rs:21,76-77`), last-wins fold (:614-640; rust-ini `get` returns *first*) all exist because rust-ini semantics differ observably. "More rust-ini" = **high** behavior risk. |
| URL query building (`crates/request-url`) | On `url` + `percent-encoding` (`lib.rs:116,151-165`) | **Keep string layer.** `Url`'s serializer would escape literal `game_ids[]` → `game_ids%5B%5D` and space → `+`, changing recorded request bytes (`lib.rs:12-15`). Gircap's second encoder (`tools/capture/src/encoding.rs:22-37`) is a documented divergence on the same crate. |
| Path shape vs `path-clean` | Both used | **Keep both.** `path-clean` (1 user: girsync link resolution, `tools/sync/src/commands/sync/plan/link.rs:27,179-205`) *resolves* `..`; `girpr-path-shape` *refuses* traversal with a first-failure-reason contract (`lib.rs:22-56,254-269`). Substitution = **high** risk in a security-adjacent validator. |
| Glob (`crates/filter`, 991 lines) | On `globset`, pinned once (`lib.rs:20-23,130-138`) | **Keep ~400-line normalization** (drop `./`, refuse `..`/never-matching alternates, preserve `written()` spelling for fingerprints :728-737) — policy globset doesn't have. |
| Time (`crates/time`) | On `chrono`; one hand allocation-free RFC3339-millis writer (`lib.rs:76-120`) | **Keep.** Byte-identity vs chrono is test-pinned (`lib.rs:210-230`); avoids one `String` per request-log row at ~113k requests (`lib.rs:122-126`). No direct chrono formatting outside this crate. |
| Hex | On `hex` crate (`crates/digest`, `Cargo.toml:18`) | **Done.** Hand `:016x` formatting only in test fixtures. |
| Tempdir / atomic publish | On `tempfile` (`crates/tempdir` policy wrapper; `app/util-path/src/atomic.rs` on `persist`/`persist_noclobber` :79-89,206) | **Keep hand policy** (single recognized root, sync/alias refusals) — tempfile has no equivalent API. Prod `tempfile` bypasses in fetch/post/cache-json are different contracts (download temps), not scratch dirs. |
| Ordered JSON (`crates/report-core`) | Hand `serialize_entry` via serde `SerializeMap`; **no serde_json dep in prod path** | **Keep. Do not enable `preserve_order`** — it is a workspace-wide feature-unification hazard (switches every `serde_json::Map` to IndexMap) against byte-order contracts (`lib.rs:132-145`). Test-only byte scanner (`lib.rs:566-640`) exists precisely to avoid it. Switching = **high** risk. |
| Retry/backoff (`crates/retry`) | On `backoff` (`ExponentialBackoffBuilder` `lib.rs:185-196`) | **Keep hand policy:** NaN/jitter sanitizing (:106-127), shared `SleepBudget` (:291-372, no backoff equivalent), delta-seconds `Retry-After` (:65-72). Jitter is caller-passed (girpr ±50%, byte-stable contexts 0.0). |
| Hash streaming | On `md-5`/`sha2`/`xxhash-rust` via `crates/digest::Sink` | **Done.** No hand crypto anywhere in prod. |
| Line reading (`app/line-reader`, 104 lines) | Hand wrapper over `str::lines` | **Keep.** Adds BOM policy + 1-based physical numbering — the two things std doesn't offer, needed by all 4 consumers. |
| CSV / base64 / FNV | `csv` (gircap dump/diff), `base64` (dispatch crypto wrapper), `fnv` (test-support only) | **Done.** No hand comma-splitting or base64 tables in prod. |
| Version parsing | `semver` used by gircap for `.major` only (`tools/capture/src/hyp/types.rs:374-377`); girpr dispatch hand-parses `minor_version` (`app/dispatch/src/dispatch.rs:125-137`) | **Keep divergence.** Dispatch accepts `7.2_live`, `07.02` spellings semver rejects — tested at `app/dispatch/src/tests.rs:830-907` and documented as deliberate (`tools/capture/Cargo.toml:194-198`). Swapping dispatch to semver changes accepted inputs = behavior change. |
| Locking | `fs2` (lock leaf), lockfile-sidecar pattern (F2) | **Done.** No hand flock. |
| Range/tiling in gircap | `Layout::of` (`tools/capture/src/assemble/ranges.rs:58-148`) partially re-implements `crates/chunk-layout::TileCursor` | **Partial (F7-family).** `ByteRange` itself delegates (`ranges.rs:32`); gircap's own `decode_counts` uses the leaf correctly (`tools/capture/src/manifest/mod.rs:982-987`). `Layout::of` adds A11 rules the leaf lacks (zero-length, first-at-0, Σlen overflow; total=Σlen vs leaf `covered`=max-end) — ~45-55 prod lines overlap. Refactor: use `TileCursor` for overflow/gap/short-end, keep A11 extras local. **Risk medium** (A11 refusal bytes are published). Its `ByteRange` tests (:160-219) duplicate leaf tests (`crates/chunk-layout/src/lib.rs:392-460`) — see F12. |

**Candidates considered and rejected:** `serde_json/preserve_order`
(feature-unification hazard, above); `semver` for dispatch (rejects valid
server spellings); `twox-hash` for gircap (already deliberately absent —
the 16-hex manifest-id prefix is not a hash of any observable input,
`tools/capture/Cargo.toml:312-314`); any INI/url/path-clean swaps (byte
contracts). The workspace dep set (`[workspace.dependencies]`,
`Cargo.toml:54-116`) is single-versioned by construction — every external
crate is declared once there and inherited; the only exceptions are the
standalone io-profile scripts (F6). Duplicate lockfile versions
(`base64` 0.22 via wiremock vs 0.23 direct, `rand`, `getrandom`, `syn`)
are transitive and dev-dependency-only; not worth action.

### F9 — `mtime_ns` core fold duplicated (small)

**Classification: pure refactor if only the fold moves.**

`src/repair/session.rs:610-629` and `tools/sync/src/util.rs:476-490` share
the identical core `(unix_seconds() as u128) * 1_000_000_000 + nanoseconds()
as u128` and identical pre-epoch guard (~8-10 semantic lines; acknowledged
at root `Cargo.toml:270-273`). Edge *policy* deliberately differs and is
documented on both sides: girpr returns `None` on unknown/pre-epoch/overflow
(epoch 0 refused later, `session.rs:736-739`); girsync returns `0` and
clamps to `i64::MAX`. Extract only the `FileTime → u128` fold into
`crates/fs-identity` (already the file-identity leaf) or `crates/time`;
keep each caller's edge policy and each side's opposite-expectation tests
(`session.rs:3177-3199` vs `util.rs:499-525`) — or rather, one fold test +
two policy tests. (`path_key` by contrast is *not* duplicated: both sides
are 1-line delegations to `crates/fs-names::fold_ascii_case`,
`app/util-path/src/path.rs:299-305`, `tools/sync/src/util.rs:353-359`.)

### F10 — Error-handling styles are inconsistent across programs

**Classification: API/type refactor; behavior risk medium (error bytes).**

- gircap prod code uses `Result<_, String>` pervasively — 57 hits in
  `tools/capture/src` alone (e.g. `assemble/assembly.rs:173,270,505,554`,
  `manifest/mod.rs:558,589,596,626`, `verify/bundle.rs:74,286,457,541`,
  `verify/list.rs:91,107`), plus `tools/capture/hash` and
  `tools/capture/http` (`transport.rs:257` `SendFuture = … Result<_, String>`).
  Errors lose all structure on the way up; callers re-wrap strings.
- girpr uses `anyhow` (254 mentions in `app/`, 177 in `src/`) plus typed
  enums where boundaries matter (`DispatchError`, `StateError`,
  `StreamError`, `PlanError`, …). girsync is `anyhow`-based.
- The workspace declares `thiserror` but has exactly **one** derive site in
  the tree (`tools/capture/http/src/error.rs` `ApiError`).
- `crates/async-join::join_blocking` also returns `Result<T, String>`
  (`lib.rs:131`) — gircap-http's shim mirrors it (`tasks.rs:64`).

**Improvement.** In gircap, introduce typed error enum(s) (thiserror is
already a dependency) per subsystem (assemble/manifest/verify/blobs),
with `String` demoted to a `Display`-only rendering at the failure-record
boundary (`tools/capture/src/failure/mod.rs`). **Risk: medium** — gircap's
failure wording is pinned by tests and published in bundle artifacts;
`Display` strings must stay byte-identical. Do it subsystem by subsystem,
keeping the rendered text as the contract. Lower priority sibling: unify
`anyhow` vs typed enums inside `app/` only where a boundary already leaks
strings (e.g. `src/repair/persistent.rs:42` dispatch-override
`Result<DispatchInfo, String>`).

### F11 — Documentation: same justification stored two-to-three times

**Classification: pure docs refactor. No behavior risk.**

The workspace's comments are unusually thorough — and unusually repetitive.
The same "leaf owns mechanics, caller keeps policy / published bytes" +
"edit leaves X cached" rationale is restated at every layer:

- **Manifests.** Root `Cargo.toml` is 229 comment lines of 415 (55%);
  `tools/capture/Cargo.toml` is 244 of 314 (78%): the boundary essay at
  :8-96, then a per-dependency restatement at :118-280 (e.g. `girpr-proto`
  justified at :47-49 *and* :200-203, `girpr-retry` at :32-33 *and* :136-139).
  `tools/sync/Cargo.toml` 82/140 (59%), `app/fetch/Cargo.toml` 49/96 (51%).
  **Trim:** one sentence per dependency stating what it owns; keep the
  boundary essay in exactly one place per program (tool README or the
  manifest header, not both); delete the per-dep restatements of the
  caching rationale (it is already stated once per manifest header).
  Preserve the *decisions* (they are load-bearing archaeology — e.g. the
  deliberate absences at `tools/capture/Cargo.toml:312-314`), lose only the
  repetitions.
- **Module-doc essays in `lib.rs` files.** `src/lib.rs` (443 lines, ~44%
  comments): the caching/alias rationale is stated three times (:33-45,
  :62-66, :69-73, :75-79); the public-surface list (:14-27) duplicates the
  `pub use` block (:92-101) 65 lines below; the `test_support` doc
  (:103-144) lists items that are just the re-exports (:149-167) — and
  admits the repetition (:142-144). `tools/capture/src/lib.rs` is 77%
  comments (102/133), `tools/sync/src/lib.rs` 65% (70/107),
  `crates/log/src/lib.rs` 61% (84/138). Keep one canonical statement
  (usually the README module table), shrink the rest to a pointer.
- **Repeated paragraphs in hot files.** `src/repair/file/mod.rs:1-72`
  restates `inplace.rs:36-62` and docs/02 step 6; the conservative-reuse
  enumeration repeats at :188-207 vs :234-312; the `kept_bytes` complement
  paragraph repeats at :362-371 vs :376-383 (20 lines apart); Starward
  parity blocks duplicate between `file/mod.rs:836-849` and
  `temp.rs:1020-1024`. `repair/mod.rs:33-46` phase order repeats at the
  `run`/`plan_phase`/`execute_phase` docs (:101-107, :208-218, :1410-1415).
  State each once, at the owning item.
- **Stale archaeology.** "Moved byte-for-byte from `file.rs`" headers with
  import lists that duplicate the `use` blocks directly below
  (`file/temp.rs:3,13-16`; `file/inplace.rs:3,16-21`); ticket references
  (`config.rs:370` "since R-7…"); "used to / old pass" notes
  (`jobs.rs:560,621,746`); a self-described stale TODO kept to avoid churn
  (`file/mod.rs:334-336` — do the rename or delete the note). Rewrite to
  present-tense invariant statements.
- **`nextest.toml` (254 lines).** The override rationale ("the filter names
  the binary as well as the case…") is re-argued ~8 times (:97-101,
  :116-121, :136-140, :154-155, :175-177, :194-195, :210-214, :236-240).
  State it once in the header; each override keeps one line saying what its
  skip is. (Also see assumption 4: these filters pin test paths.)
- **Markdown restatements.** `README.md` (1,421 lines) is self-declared
  contract authority; `REPAIR_FLOW.md` (1,351) is a "derived index" that
  restates the same contracts as diagrams; `tools/sync/README.md` (1,785)
  and `tools/sync/DESIGN-NOTES.md` (939) overlap similarly; the
  `tools/scripts/*-research/` notes (81 files) are dated launch
  archaeology. **Trim the derived copies** (flow atlas, design notes) to
  links plus genuinely diagram-only content; leave the authority documents
  (`README.md`, `docs/01-06`) as-is. The `reference-projects/` provenance
  comments (~34 `rg` pointers in `.rs` files, e.g.
  `crates/proto/src/lib.rs:31-32`) are specific and useful — keep them,
  optionally indexed once in `docs/01`.
- **Keep, do not trim:** invariant/residual warnings that tests pin (the
  coarse-timestamp and clock-direction residuals `file/mod.rs:251-312`; the
  exit-code contract `config.rs:28-72`; user-visible clap help `cli.rs`
  `Args` docs ~270 lines — tests snapshot help byte-for-byte, F12).

### F12 — Test suite: duplicated coverage to delete, pins that are contracts

**Classification: pure test refactor (delete/reduce only where coverage is
duplicated or the test pins implementation, per the pass rules).**

Counts: `src` 415 · `tests/` 267 · `crates` 219 · `app` 525 ·
`tools/capture/src` 500 · `tools/capture/tests` 109 · `tools/sync/src` 188 ·
`tools/sync/tests` 272 · `tools/sync/cache` 136 · `crates` leaves small.
31 test names occur twice, 1 three times; most are coincidental.

**Delete the copies (leaf/original keeps the coverage):**

- **hyp-wire `IntOrStr` tests in gircap** (~50 lines): four near-verbatim
  copies at `tools/capture/src/hyp/types.rs:701,721,731,740` of
  `crates/hyp-wire/src/lib.rs:266,274,282,290` (difflib 37/40 lines match).
  Gircap tests its own one-line re-export (`types.rs:43`); the leaf tests
  are strictly more thorough (range/padded/envelope, `lib.rs:202-326`).
  Prod is *not* duplicated (capture re-exports only) — this is tests-only.
- **Varint/wire-walk tests** (~120-180 lines): collapse automatically when
  F1's prod extraction lands (`stream.rs:2481-2782` vs
  `tools/capture/src/manifest/tests.rs:616-884`, same names :621/:751/:783).
  Do tests after prod, not before.
- **Chunk-range tests in gircap** (~45 lines): `ranges.rs:161,184` duplicate
  `crates/chunk-layout/src/lib.rs:393,418`. Keep at most a thin wiring check
  that `Layout::of` maps leaf problems to A11 wording.
- **`mtime_ns_of` tests**: one fold test after F9 (see F9).

**Reduce (consumer smoke, keep a reduced form):**

- **async-join panic tests through gircap-http's shim** (~25 lines):
  `tools/capture/http/src/tasks.rs:77,89` re-run the leaf scenarios
  (`crates/async-join/src/lib.rs:348,357`) through the wording wrapper; the
  test file itself frames them as smoke tests (:101-103). Keep one
  wording-passthrough assertion; drop the cancelled/panic pair. Prod is a
  pure shim (`tasks.rs:1-70`) — no prod duplication.
- **Report-rendering tests per plane** (`app/report/src/tests.rs:16,43` ≡
  `tools/sync/src/report/record.rs:285`, `tools/capture/src/report/tests.rs:85`):
  the mechanism is covered in `crates/report-core/src/lib.rs:322-468`; the
  per-plane copies pin each plane's *own* vocabulary and key order, which is
  a legitimate contract. Keep; first trim candidate only if suite time on
  the HDD becomes the binding constraint.

**Keep (negative findings — legitimate per-binary duplication):**

- `the_default_log_file_follows_the_build_it_built_from` ×3
  (`tests/cli_contract.rs:995`, `tools/sync/tests/output.rs:781`,
  `tools/capture/tests/cli_contract.rs:543`): each binary's default flows
  through its own prefix/build env via `crates/log` (mechanism tested once,
  `crates/log/src/plan.rs:426,455,476`). Process-level contract per binary.
- `the_log_file_level_help_names_the_build_dependent_default` ×2 and
  `the_project_prefix_names_the_log_environment_variables` ×2: same rationale.
- **`crates/digest::vectors`** (`crates/digest/src/lib.rs:314-394`): shared
  RFC/XXH64 vectors with per-program assert helpers — exemplary single
  source of truth. The duplications above are the exceptions, not the
  pattern.
- **Fixture layering:** `app/test-fixtures` + `app/test-support` +
  `crates/loopback-mock` + `app/test-http` with thin per-binary shims —
  facade-free fixture crate stays cached across product edits. Keep.
- **Folded-subcase tests** (12 sites, deliberate nextest-spawn reduction
  with labeled subcases preserving failure identity) and the
  `#[path = "common/mod.rs"]` grouping (5 test roots instead of 14+ binaries):
  well-executed; keep.
- **Implementation-pinning assessment:** ordering pins (report-core key
  order, path-shape first-violation, glob `written()`) and the few size
  pins (fixture body lengths `src/repair/phases/manifest.rs:566-578`) are
  observable-output contracts, not internals. The one genuinely brittle pin
  is the **trycmd help snapshot** (`tests/cli_contract.rs:120-126` over
  `tests/cmd/help.trycmd`, 110 lines, byte-for-byte) — deliberate as a
  published-CLI contract (`Cargo.toml:309-313`), but every clap upgrade
  respins it. Accept consciously; do not expand snapshotting to other
  surfaces.
- **Inline `#[cfg(test)]` is house style** (173 files carry inline tests);
  giant files are not a test-placement pathology. F3 splits should move
  test modules with their prod code, not segregate all tests.

### F13 — Four loopback test servers; independence is mostly the point

**Classification: behavior-adjacent if merged; recommend assessment only.**

Loopback HTTP mechanics exist four times: `crates/loopback-mock`
(wiremock-backed `ScriptedServer`, 513 lines, used by girpr fetch/capture
tests), `app/test-fixtures::MockServer` (route-based, own `TcpListener`),
`app/test-http` (axum `serve` + stop/gate, 319 lines), and gircap
test-support's hand-bound axum `Mock` (~320 lines,
`tools/capture/test-support/src/lib.rs:1622-1942`). Plus gircap's hand JSON
value `J` (`:1942-2002`, ~60 lines) reimplementing `serde_json::Value` to
preserve key order without the `preserve_order` feature (test-only).

**Do not merge the capture mock into the repair fixtures:** independence of
the mock from the code under test is stated design
(`tools/capture/test-support/src/lib.rs:3-9,43-44`; `tools/capture/Cargo.toml:63-66`),
and the artifact bridge's value depends on capture and repair not sharing a
mock. The only safe consolidation is bind/stop/gate mechanics
(`app/test-http` already factors those for girpr's route origin). Even that
is low value; the hand JSON `J` is test-only and replacing it means either
accepting unordered rendering or the `preserve_order` feature hazard (F8).
**Verdict: leave as-is** unless test-build time becomes binding; record the
deliberate-ness so a later pass doesn't "fix" it.

---

## Negative findings (already well-structured — do not churn)

- **Phase decomposition in girpr core:** `src/repair/phases/mod.rs` is 21
  lines; `metadata`/`manifest`/`check` are single-concern; `repair/file/`
  is already split `mode.rs` (98) / `temp.rs` / `inplace.rs` over shared
  helpers in `file/mod.rs:1002-1130` delegating piece loops to
  `girpr-util-io`. Typed enums where it matters: `jobs.rs:40-83`
  `Unit`/`Purpose`/`UnitOutcome`, `session.rs:300` `RecorderOutcome`,
  `persistent.rs:278` `Suppression`, `purge.rs:480` `PurgeVerdict` + pure
  `classify_purge_path:493`, `config.rs:28-72` `define_exit_table!`
  single-source exit codes.
- **Pure-core leaves in-tree:** `reuse.rs` salvage order (:106-271);
  `scope/limits.rs` `Preflight` + pure `check_preflight`/`check_delete`
  (:112-174) — the model for F5's parameter lists; `diagnostics.rs`
  (200 lines, one concern); `logging.rs` factored `open_or_warn`/
  `install_guard` (:194-245).
- **Library usage is already pervasive** (F8): prost types, rust-ini,
  globset, url+percent-encoding, chrono, hex, tempfile, backoff, md-5/
  sha2/xxhash-rust, csv, base64, fs2, same-file via leaves. No hand-rolled
  hex/semaphore/`buffer_unordered`/JSON-object writer remains in prod.
  Delegation verified both ways: gircap digest/async-join/hyp-wire/
  report-core/log prod code is thin shims over the leaves (candidate
  duplications refuted by reading both sides); girsync `ascii_lower` is a
  deliberate independent oracle (`tools/sync/src/util.rs:73-122`), with one
  nit — `FoldedKey::hash` uses std `to_ascii_lowercase` (:389) while `eq`
  uses the hand fold.
- **Crate boundaries hold** except F6's four micro-merges: cross-program
  leaves are genuinely shared (fan-in counts in F6), single-program leaves
  keep heavy deps cached (assumption 3). `default-members = ["."]`
  (`Cargo.toml:44-48`) keeps the root build narrow; `autotests = false` +
  five `#[path]` test roots keep test-binary count at 39 instead of 100+.
- **Error/panic hygiene:** workspace `unsafe_code = "deny"` with no prod
  `unsafe`; server-derived panic sites audited in `docs/06-panic-audit.md`;
  zero `TODO`/`FIXME` markers in `.rs`. F10 is about error *structure* in
  gircap, not safety.
- **Comment substance:** the long comments mostly encode real invariants
  (why a rescue is load-bearing, what breaks if removed) that tests pin.
  F11 is about *repetition across layers*, not about comments being waste;
  a trim pass must preserve every unique invariant statement.

## Suggested order (if implemented)

1. **F1 extraction** (wire walk → `crates/proto`) — largest verified
   duplication (~119 prod + ~150 test lines); pure refactor. Prost swap
   only as a separately-decided follow-up.
2. **F4A** (`settle_reservation`) → **F4F** (`prepare`) → **F4E**
   (`contained_join`) → **F4C/D/G** — small, test-pinned, pure.
3. **F6 sink/merges** (`util-counter`, `exit`, `value-ranges`,
   `retry-driver`) — dependency-graph only, no code risk.
4. **F12 deletions** that don't depend on prod changes (hyp-wire tests in
   gircap, chunk-range tests, async-join smoke reduction).
5. **F3 file splits** (move-only; update nextest filters + `docs/06` in the
   same commits).
6. **F5 named types** (`FetchedManifest`, `ApiBases`, audio-code newtype,
   status enums) and **F9** (`mtime_ns` fold) — API refactors against the
   green suite.
7. **F2** (redb layers) and **F7** (tool file splits, log skeleton,
   `AppendFile`) — larger extractions; F2 needs the byte/commit pins kept.
8. **F10** (gircap typed errors) subsystem by subsystem, `Display` bytes
   pinned. **F11** docs trim anytime (no code risk) — do it last so comment
   edits don't conflict with code moves. F13: no action.
