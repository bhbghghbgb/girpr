# TEMP: patch gating plan — `--patch` + temp mode + staging-dir, store-backed bundles, validate-before-download

> **TEMP file.** This plan is deleted when the change ships and its contracts
> land in `machine-contracts.md` (Patch executor + Staging store sections).
> It authorizes no code by itself; it is the validated plan the follow-up
> commits implement.
>
> Verified starting point: branch `update-mode`, HEAD
> `cb4cab696de4675650924594498cf59f63b17b9e`, clean tree. All premise
> evidence below was read at that HEAD.

User requirements being planned (intent):

1. Patching becomes opt-in behind an enable flag.
2. Default modes (`auto`, `inplace`) must not pay for a tmp sibling "anyway":
   until in-place patching exists, patching is refused outside the
   tmp-sibling mode (coordinator ruling R1: refusing *patching*, chunk
   fallback, never a run usage error).
3. Patching also requires `--staging-dir` (interim form of a deferred
   in-memory bundle stream), and bundles live in the staging store, reused
   by identity. Stage-only does **not** populate bundles.
4. Validate the source **before** downloading the patch bundle; download
   only when the source is intact, else chunk fallback.

---

## 1. Premise validation (read at HEAD, before planning)

| # | Verdict | Evidence (file + symbol) | Consequence for the plan |
|---|---|---|---|
| P1 always-on, no flag | **PASS** | `src/repair/plan.rs::derive_patch_candidates` gates only on: empty entries, `print_plan`, `check_only`, `stage_only`, `purge_only`, `readonly()`, `repair_mode == Discard`, no local version, local tag ∉ `effective_package(meta).diff_tags`, declared encryption. No flag/config consulted — `src/config.rs::RunCtx` has no patch field and `src/cli.rs::Args` no patch flag. `src/repair/file/mod.rs::repair_one_file` dispatches on candidate presence alone. Threading: `plan.rs::build_and_assert_plan` → `PlanWork.patch_candidates/patch_bundles/patch_disk` → `PlanPhase` → `execute.rs::execute_phase` → `jobs.rs::UnitInputs` → `FileCtx` (`build_unit_ctx`). | Add the flag at the derivation gate (single choke point); threading already exists end-to-end. |
| P2 tmp sibling always, dispatched before mode resolution | **PASS** (substance); **PARTIAL** on the cited path | Dispatch before resolution: `src/repair/file/mod.rs::repair_one_file` calls `patch::attempt_patch` under `!dry_run && repair_mode != Discard && candidates.contains(rel) && !target_already_correct(...)`, and only afterwards `resolve_mode(...)`. `attempt_patch` (`src/repair/file/patch.rs`) always writes `tmp_path` via `attempt_with_slice` + `promote_tmp` (whole-file MD5 gate, then rename; `stats.mode = Mode::Temp`). **Correction:** `src/repair/file/mode.rs` is only the in-place open helpers (`open_inplace`/`open_rw`); `resolve_mode` lives in `app/repair-policy/src/lib.rs` (`resolve_mode`, `resolve_mode_from_target`). Enumeration of auto→temp (below). | "Requires tmp mode" must be defined against `resolve_mode`'s full table; the defensive executor gate replaces `!= Discard` with `== Temp`. |
| P3 run-scoped TempDir bundles, deleted at window end | **PASS** | `src/repair/execute.rs::fetch_patch_bundles`: `tempfile::Builder::new().prefix("girpr-patch-").tempdir()`, files `bundle-{index}.bin`; guard `_patch_temps` held in `execute_phase` scope, dropped (tree deleted) on every return after the window. Stream: `app/fetch/src/sophon/stream.rs::stream_raw_file` into the temp `File`, `max_bytes = nonneg(declared_size)`, reserve/settle via `settle_download_reservation`. | Replace the TempDir home with the store under R3; `stream_raw_file` itself needs no change (seekable file sink, capped, retrying). |
| P4 download before source validation | **PASS** | `execute_phase` runs `fetch_patch_bundles` (after pre-stage, before `jobs::run_units`); source size/MD5 validation lives inside the window in `patch.rs::attempt_patch` → `open_and_verify_source`. Gate map in §1.1. | Pre-filter must move the source gate (shared factoring) ahead of the fetch in `execute_phase`; executor gates stay authoritative. |
| P5 staging store can hold raw bundle blobs | **PARTIAL** — mechanically yes, one bounded caveat | `app/staging/src/lib.rs::StagingStore`: `open` (pure, no I/O), `present(key)` (`try_exists`, errors read absent, negative size absent), `blob_path(key)` = `blobs/<md5[0..2]>/<lowerhex>_<size>.zst`, `publish(ClaimedTemp, key)` (creates shard, `persist` replaces; negative size → `InvalidInput`, temp dropped), `enumerate()` (best-effort grammar walk; missing `blobs/` = empty), `sweep_temps()` (only `girpr-stage-*.part` inside valid shards, called under lock at prepare), `ensure_marker`, `check_foreign_or_marker`, `paths_overlap`. Leaf does **no** verification at publish — caller gates the temp first (precedent `src/repair/staging_exec.rs::stage_one`: flush + `sync_all` + gated decode, then publish). Read-only purity: `open`/`enumerate`/`present` create nothing (pinned by staging tests). Lock discipline (facade): game lock first, then store lock held for the whole `execute_phase` (`prepare_staging`, `_staging_lock`); pre-stage, bundle fetch, window consume are sequential inside it — execute-phase publish cannot race or deadlock the pre-stage pass. Identity: `crates/chunk-identity/src/lib.rs::IdentityKey { digest: Md5, size: i64 }` — no package/build/biz/version recorded anywhere in the store, so identity is package-agnostic by construction. Caveat: see §1.2. | Store bundles under `IdentityKey(Md5::try_parse_hex(diff_file_md5), diff_file_size)` with agreement + negativity rules (§2.4); no leaf change expected. |
| P6 flag + fingerprint precedents | **PASS** | Flags: `src/cli.rs::Args` (clap derive; doc comments **are** the help text). `crates/cli` owns only shared mechanics (global args, exit-table macro, range check) — no per-flag girpr definitions there. Checked form: `Args::into_ctx` → `RunCtx`; fingerprinted/output-affecting fields resolve via `OutputAffecting`/`resolve_output_affecting`, environmental fields (`staging_dir`, `stage_only`, `stage_target`, endpoints, jobs, chunk_window, output, logging) are set straight from `self.*`. Fingerprint: `app/fast-resume/src/schema.rs::Fingerprint` + `CONFIG_REVISION = 2` (bumped 1→2 when `update_trusted` was added, because trust changes which bytes may skip unread — a corrupt-but-version-correct file passes silently); built by `src/repair/session/identity.rs::fingerprint_of`; `--update` joins it, conflicts with `--resume`, and `validate_recorded_consistency` refuses recorded `update_trusted` beside `check_only`/`purge_only`. `repair_mode` (+ `repair_mode_explicit`) **is** fingerprinted. `staging_dir` is explicitly **not** ("never fingerprinted and never restored under `--resume` — a resumed run's own flag supplies it", `src/config.rs`); pinned by `fingerprint_ignores_environmental_fields` (sets `staging_dir`/`stage_only`/`stage_target`, asserts fingerprint unchanged). Help pin: `tests/cli_contract.rs::help_output_matches_the_expected_render` against `tests/fixtures/help_long.txt`. Fingerprint pins: `schema.rs::fingerprint_differences_name_every_changed_field`, `config_revision_is_two_for_the_update_trusted_fingerprint`, `identity.rs::fingerprint_records_every_output_field_and_the_test_seam`, `tests/fast_resume.rs::update_trusted_round_trips_and_resume_restores_it` + revision-1 case. | Fingerprint decision in §2.2; help fixture regeneration is a required mechanical step of the flag commit. |
| P7 stage-only / predownload / read-only gating today | **PASS** (one nuance) | Derivation (`derive_patch_candidates`) returns empty for `print_plan || check_only || stage_only || purge_only || readonly() || Discard`. Bundle fetch (`fetch_patch_bundles`) independently guards `readonly() || check_only || purge_only || stage_only || Discard`, and `execute_phase` returns for stage-only/check-only/purge-only before ever reaching it. Nuance: the patch-**manifest** fetch in `fetch_plan_network` is skipped only for `print_plan || check_only || stage_only`; purge-only and dry-run still fetch it because it also feeds patch deletes for the stale sweep — derivation ignoring it is what keeps those modes patch-free. Predownload: `--predownload` requires `--stage-only` (clap `requires` + `into_ctx` bail); `StageTarget::Predownload` is derived only there, `metadata.rs` sets `target_tag` only for `stage_only && Predownload`, and `effective_package` then selects `pre_download`. Consuming repairs always resolve to `main` (`stage_target == Main` whenever `predownload` is absent, which is every non-stage-only run). `--update` trust filter runs before derivation, so trusted files are never candidates (pinned e2e). | Keep every existing mode gate; add the new conjunction on top. Do **not** gate the manifest fetch on the patch flag — it feeds deletes. A bundle published by a main-package repair is findable by identity in any later eligible run (§2.4); a predownload *stage-only* run simply never looks (R4). |

### 1.1 P2 detail: every case where `auto` resolves to temp

`app/repair-policy/src/lib.rs::resolve_mode` / `resolve_mode_from_target`
(pure table, shared by writer, disk estimate and download estimate):

| Requested | Target fact | Resolved |
|---|---|---|
| `temp` | any (short-circuits, no stat) | **temp** |
| `auto` / `inplace` / `discard` | existing regular file (`symlink_metadata().is_file()`, links **not** followed) | inplace |
| `auto` / `inplace` / `discard` | missing, or stat failed (in-place writer creates it) | inplace |
| `auto` / `inplace` / `discard` | directory, symlink (even to a regular file), or other non-regular | **temp** |

Plus one runtime (non-plan-time) case: an `auto`/`inplace` file whose
in-place open fails even after the read-only clear answers
`Inplace::Unavailable` and the writer switches permanently to temp for that
file (`repair_one_file` retry loop). That case is unknowable at plan time
and irrelevant here: patch dispatch precedes mode resolution, so under the
new rule it simply never patches.

**Plan consequence (R1 literal):** eligibility tests
`ctx.repair_mode == RepairMode::Temp` only. Auto-resolves-to-temp targets
(dir/symlink under `--repair-mode auto`) do **not** qualify; no per-file
`resolve_mode` probing is added at derivation.

### 1.2 P4 detail: executor gate map — what runs where, what is knowable pre-download

`attempt_patch` gates, in order (any failure = chunk fallback, tmp deleted):

1. candidate present — plan data. Knowable pre-download: yes (derivation).
2. manifest gates: declared encryption unsupported → fallback; declared
   compression only debug-logged (per-slice refusal later). Knowable: yes.
3. `patch_mode ∈ {0, 2}` (derivation already excludes others). Yes.
4. slice source present; `slice.length == nonneg(candidate.diff_length)`.
   Length vs *declared* diff_length: yes; vs actual fetched bytes: no.
5. estimate: `nonneg(diff_length) < est_file_download_bytes(file,
   local_map.get(rel), None)` — the **unstaged** estimate, same spelling
   as the executor (`app/repair-plan/src/plan.rs::est_file_download_bytes`).
   Knowable: yes (planned file + local map).
6. temp space: `ctx.disk` (the filtered-plan `DiskPlan`) has a figure for
   this `FileId`; no figures → fallback. Knowable: yes — `patch_disk` is
   computed in the plan half iff candidates exist (second DiskPlan pass).
7. source gate (mode 2 only): `original_file_name` non-empty →
   `clean_rel` + `resolve_rel` + `open_and_verify_source` (regular, exact
   size `nonneg(original_file_size)`, streamed MD5 == `original_file_md5`);
   empty name + nonzero size → planned path itself, same verification;
   empty + zero → empty old stream. Mode 0: spelling validated, never
   opened. Knowable pre-download: yes, at the cost of streamed local reads
   (the reordering this plan implements). TOCTOU is fine: executor
   revalidates.
8. slice file open/stat: regular, `metadata.len() >= offset+length`
   (checked). Knowable pre-download only for a store hit (stat the blob).
9. whole-bundle MD5 over the slice source file when `diff_file_md5`
   declared. Pre-download: only for a store hit.
10. mode/magic: mode-2 slice starts `HDIFF13&` (in `attempt_with_slice`,
    before temp creation). Pre-download: only for a store hit (prefix read).
11. produce through `CeilingWriter` (write-ceiling trip → `CeilingStop`,
    run stop, not fallback); `promote_tmp` whole-file size+MD5 gate, then
    rename. Knowable: no — execution-time, unchanged.

Also before dispatch: `repair_one_file` skips patching a file that is
already correct (`patch::target_already_correct`: reusable scan verdict or
fresh size+MD5 read).

### 1.3 P5 detail: the one namespace caveat (why P5 is PARTIAL, not FAIL)

Chunk blobs and bundle blobs would share the filename grammar
`<md5>_<size>.zst` but with **different content encoding**: chunk blobs
hold the compressed zstd frame as served; bundle blobs hold raw bytes.
`enumerate()` will surface bundle keys in the plan-time staged set.
Consequences, all bounded by existing gates (no wrong bytes possible):

- Intersection with chunk identities happens only on an exact
  `(md5, size)` equality between a bundle identity and a planned chunk's
  decoded identity — i.e. a chunk whose decoded content *is* the whole
  bundle object. Then: `stage_work` may tally it staged and skip its
  stage fetch; the chunk consume seam (`write_downloaded_chunk` in
  `temp/sink.rs`) tries to decode the raw bundle as zstd, fails its
  size/MD5 gate, **unlinks the blob** (`unlink_corrupt`) and falls back to
  the network. Cost: bundle lost, re-downloaded next patch run. Reverse
  direction (chunk blob at a bundle's key): bundle publish replaces it, or
  a store-hit bundle pointing at a chunk frame fails the executor's
  whole-bundle MD5 gate → chunk fallback.
- `PLAN staged_chunks/staged_bytes` figures can only move in that same
  exact-collision case.

A hostile server can already lie about every identity it declares; all
gates above decide on bytes, not names. The plan accepts the shared
namespace (existing publish API, no leaf change) and documents the
collision consequence in the contracts. The separate-subdirectory
alternative is listed as rejected in §5.

### 1.4 Absent vs present-but-invalid `--staging-dir` (must not change)

- Absent: `staging = None`, empty staged set, default `stage_work`, no
  staged SUMMARY keys, `prepare_staging` returns `(None, None)`. Only
  `--stage-only` refuses (usage, pre-existing).
- Present-but-invalid: plan-phase `validate_staging` refuses **before any
  network spend** — overlap either direction → usage (exit 1); foreign dir
  / marker mismatch → usage; I/O underneath → write (exit 3); empty
  spelling → usage in `into_ctx`. Execute half re-checks overlap and takes
  the store lock (held → write refusal).
- The patch path adds **no** new refusal: missing staging makes patching
  ineligible (chunk fallback). Present-but-invalid staging keeps refusing
  the whole run exactly as today, patch flag or not.

---

## 2. Settled decisions

### 2.1 Flag: `--patch` (bool, default off)

- Spelling **`--patch`**; `Args.patch: bool` → `RunCtx.patch_enabled: bool`
  (doc comment in `src/config.rs` mirroring `staging_dir`'s: opt-in,
  environmental-companion, see §2.2).
- Rationale: every boolean opt-in in `Args` is a bare word
  (`--scan`, `--update`, `--fail-fast`, `--dry-run`, `--check-only`,
  `--purge-only`, `--print-plan`, `--stage-only`, `--predownload`,
  `--fast-resume`, `--with-persistent`, `--purge-before/after`); there is
  **no** `--enable-*` precedent anywhere in the flag surface, and internal
  + contract vocabulary is already `patch_*` ("Patch executor",
  `PatchCandidate`, `patch_candidates`). `--patch` matches that vocabulary
  and the single-word boolean style.
- Rejected: `--enable-patch` (no precedent, verbosity buys nothing);
  `--with-patch` (considered — it mirrors `--with-persistent`'s tier
  switch — but patching is an optimization inside an ordinary repair, not
  a tier with its own dispatcher/plan, and `patch_*` is the established
  noun here).
- No clap `requires`/`conflicts_with`: `--patch` composes with every other
  flag, including `--resume`/`--fast-resume` (see §2.2). Requiring
  `--staging-dir` or `--repair-mode temp` at parse time was rejected: it
  would turn "patch ineligible" into a usage refusal, contradicting the
  fallback semantics (R1). Ineligibility is silent chunk repair.

### 2.2 Fingerprint: the flag does **not** join it

`CONFIG_REVISION` stays **2**; no `Fingerprint` field, no postcard layout
change, no restore logic. The flag is set from this run's own argv in
`Args::into_ctx` (beside `staging_dir`, **not** via `OutputAffecting`),
and is allowed beside `--resume` (it is **not** added to `resume`'s
`conflicts_with_all`).

Precedent reasoning, by the codebase's own stated rule ("only flags that
can change the plan, the bytes, the version claim or the exit code";
`update_trusted` joined because "a trust bit changes which bytes a run may
skip — a corrupt-but-version-correct unchanged file passes silently"):

- Patching never changes what a verified row *means*. A patched file is
  promoted only through the same whole-file size+MD5 gate
  (`promote_tmp`) as the temp chunk writer, and the recorder outcome is
  `Repaired` either way. There is no analogue of trust's "skip unread":
  source MD5, whole-bundle MD5 and target MD5 all gate before any byte
  publishes. A record written by a patching run describes exactly the
  bytes a chunk run would have verified.
- The mode half of the conjunction is already fingerprinted:
  `repair_mode` (+ explicit bit) is in the fingerprint, so temp-ness is
  restored under `--resume`; the operator re-supplies `--patch` and
  `--staging-dir` per resumed run — precisely the `staging_dir` precedent
  ("a resumed run's own flag supplies it"), whose presence likewise
  changes download spend (pre-stage reservations, ceiling trips) without
  being fingerprinted.
- Bumping `CONFIG_REVISION` 2→3 would invalidate every existing record
  (discard under `--fast-resume`, refusal under `--resume`) for a
  spend-only difference — the exact cost the `--update` bump paid for a
  *semantic* difference that patching does not have.

Rejected alternative (recorded, not taken): fingerprint `patch_enabled`
+ `CONFIG_REVISION = 3` + `--resume` conflict + `validate_recorded_consistency`
rule. Cost: record invalidation on upgrade, a second resume-conflict
surface to maintain, and semantics (restore-on-resume) the outcome
identity does not justify.

Test consequence: extend `fingerprint_ignores_environmental_fields`
(`src/repair/session/identity.rs`) to set `patch_enabled` and assert the
fingerprint is unchanged — the pin that keeps this decision honest.

### 2.3 Eligibility conjunction and auto treatment

Patching is eligible iff **all** hold (each failure ⇒ ineligible ⇒ today's
chunk path per file, never a run error):

1. `--patch` on.
2. `ctx.repair_mode == RepairMode::Temp` — **explicit temp only**. `auto`
   (including auto-resolves-to-temp dir/symlink targets, §1.1), `inplace`
   and `discard` never qualify. No per-file mode probing at derivation.
3. A staging store is available: `--staging-dir` configured (plan phase:
   `staging.is_some()`; execute: the prepared store). Present-but-invalid
   keeps today's run refusal (§1.4) — that is staging validation, not
   patch eligibility.
4. Plus every pre-existing gate, unchanged: not print-plan / check-only /
   stage-only / purge-only / dry-run; local version known and in
   `diff_tags`; no declared encryption; candidate on a filtered-plan unit;
   `patch_mode ∈ {0,2}`; spellings `clean_rel`-valid.

Placement: one predicate at the top of `derive_patch_candidates`
(`src/repair/plan.rs`). When ineligible: derived map and bundle list are
empty, so the second (filtered) DiskPlan pass never starts (`patch_disk`
already keys off `patch_candidates.is_empty()`), no store lookups, no
downloads — default runs keep byte-identical observable surfaces (the
patch-manifest *fetch* still happens for deletes; only derivation and
everything downstream are skipped). One `warn!` maximum per run, emitted
**only when the flag is on** but conjunct 2 or 3 failed, naming the reason
class (`repair-mode` / `staging-dir`); flag-off is silent. No new
SUMMARY/PLAN/plan-out keys.

Defensive executor gate (R2): `repair_one_file`'s dispatch condition
becomes `ctx.repair_mode == RepairMode::Temp` (replacing `!= Discard`;
`FileCtx` already carries `repair_mode`). `attempt_patch` internals are
otherwise unchanged — a hand-built context with candidates but a
non-temp mode now takes the chunk writers at dispatch, before any temp
sibling exists.

### 2.4 Store-backed bundle flow (R3), placed in `execute_phase`

Bundle identity: `IdentityKey(Md5::try_parse_hex(diff_file_md5),
diff_file_size)` — decided at derivation grouping time (`PatchBundlePlan`
gains the agreed identity). Rules:

- Every candidate referencing one `(url_prefix, diff_id)` bundle must
  agree on `(diff_file_size, diff_file_md5)`. Disagreement ⇒ bundle
  unstageable: no download, no slices, warn once per bundle, chunk
  fallback. (Today the executor's per-candidate MD5 gate would catch a
  mismatching second candidate after a shared download; under store-only
  homes there is no safe single key, so the bundle is simply skipped.)
- Unparseable/empty `diff_file_md5`, or `diff_file_size < 0` ⇒
  unstageable, same handling. (Note: store eligibility therefore implies
  a declared, parseable bundle MD5, so the executor's whole-bundle MD5
  gate always runs for store-sourced slices.) Size 0 is stageable
  (spells `_0.zst`); reserve 0; executor gates decide.
- Identity carries no package/build/biz (§1 P5): a bundle downloaded by a
  main-package repair is a plain `present()` hit for any later eligible
  run declaring the same identity.

Per-bundle flow in the rewritten `fetch_patch_bundles`
(`src/repair/execute.rs`), still after the pre-stage pass and before the
unit window, still under the held store lock:

1. **Pre-filter (validate-before-download).** A bundle is considered only
   if ≥1 referencing candidate passes download-worthiness pre-checks, in
   cheap-to-expensive order:
   a. estimate beats chunk: `nonneg(diff_length) <
      est_file_download_bytes(file, local_map.get(rel), None)` — the
      executor's exact unstaged spelling;
   b. temp space: `patch_disk` has a figure for the file's `FileId`
      (`None` disk plan ⇒ fail, as in the executor);
   c. source intact (mode 2 with a declared source): exists, regular,
      size == `nonneg(original_file_size)`, streamed MD5 ==
      `original_file_md5`, rename spelling `clean_rel`+`resolve_rel` —
      **the executor's exact logic, factored**: extract the source
      resolution + `open_and_verify_source` sharing into `patch.rs`
      helpers (`pub(super)`) used by both `attempt_patch` (needs the
      rewound handle) and the pre-filter (verify-only, drops the handle).
      Mode-0 literal and mode-2 empty-old (empty name, zero size) pass
      with no source read.
   The streamed-MD5 reads run inside one `spawn_blocking_traced` in the
   execute half (never on async workers; sequential short-circuit per
   bundle — first passing rel decides). Executor gates remain
   authoritative; TOCTOU between pre-filter and attempt is accepted
   because `attempt_patch` revalidates everything.
2. **Store hit** (`store.present(key)`, authoritative under the lock —
   the plan-time enumeration snapshot is not consulted for bundles):
   cut `PatchSliceSource { file: store.blob_path(key), offset, length }`
   per rel whose bounds fit the blob's actual metadata length (same
   checked arithmetic as today's fetch cut). No download, no ceiling
   reservation. Slices are produced only for bundles that passed step 1.
3. **Miss:** reserve `nonneg(declared_size)` on the live download meter
   (refusal ⇒ `StoppedBy::Download` run stop, existing wording, stop the
   pass). Stream via `stream_raw_file` into a `ClaimedTemp` claimed in
   the blob's shard dir (`STAGE_TEMP_PREFIX/SUFFIX` shape, so orphaned
   temps are swept by the next writable prepare; `create_dir_all` the
   shard first, as `stage_one` does). Settle the reserve by consumed on
   every outcome. Gate before publish: actual written == declared size,
   flushed + `sync_all`, whole-bundle streamed MD5 == declared
   `diff_file_md5`. Then `store.publish(tmp, key)`. Any failure ⇒ warn
   once per bundle, temp dropped (never published), slices absent ⇒
   chunk fallback for those files.
4. Persistence: published bundles **stay** in the store after the run
   (no window-end deletion; no-eviction/manual-reclaim, like chunk
   blobs — stated in contracts). The `_patch_temps` TempDir guard and
   `PatchBundleFetch.temps` are deleted.

`fetch_patch_bundles` also gains a defensive `store.is_none() ⇒ empty`
exit (hand-built contexts); eligibility already guarantees `Some` on the
production path. Stage-only never reaches this code (it returns earlier
in `execute_phase`) and derivation never produces bundles for it — R4.

### 2.5 Stage-only / predownload (R4, restated for the implementer)

No bundle derivation, fetch, pre-filter or publish in `--stage-only` or
the pre-stage pass. Bundles publish only opportunistically, when a
consuming (main-package, temp-mode, `--patch`) repair downloads them;
reuse thereafter is purely by identity. Pre-stage chunk population is
untouched. Contracts state this explicitly (replacing today's "the store
stays chunk-only" bullet).

---

## 3. Eligibility matrix

Outcome per cell. "Patch" = derivation + bundle work + executor dispatch
may all fire (per-file gates still apply). "Chunk" = run proceeds exactly
as today's unpatched run for patch purposes (chunk writers, staged chunk
consumption unaffected). Derivation-time gates from §2.3.4 apply in every
row.

| `--patch` | repair-mode | `--staging-dir` | Run kind | Outcome |
|---|---|---|---|---|
| off | any | any | any | **Chunk** (silent; no derivation, no 2nd DiskPlan, no bundle fetch) |
| on | `auto` | any | repair / `--update` | **Chunk** (one warn: repair-mode) |
| on | `inplace` | any | repair / `--update` | **Chunk** (one warn: repair-mode; in-place semantics preserved) |
| on | `discard` | any | repair | **Chunk** (one warn: repair-mode; discard already excluded today) |
| on | `temp` | absent | repair / `--update` | **Chunk** (one warn: staging-dir) |
| on | `temp` | present, valid | repair / `--update` | **Patch-eligible** (store-backed flow §2.4) |
| on | `temp` | present, valid | `--stage-only` (incl. `--predownload`) | **Chunk-only staging** (no bundles; stage-only returns before fetch) |
| on | `temp` | any | `--dry-run` | **Chunk** (readonly: derivation empty; no warn required — existing mode gate) |
| on | `temp` | any | `--check-only` | **Chunk** (check window never patches; verified untouched) |
| on | any | any | `--print-plan` | **Chunk** (plan-only exit; derivation empty) |
| on | any | any | `--purge-only` | **Chunk** (cleanup only; manifest fetch still feeds deletes) |
| on | `temp` | present, valid | repair + `--update` | **Patch-eligible** for changed files only (trusted files filtered before derivation, never candidates) |
| on | `temp` | supplied this run | `--resume` (recorded mode temp) | **Patch-eligible** (mode restored from fingerprint; flag + staging supplied per-run, §2.2) |
| off | `temp` (recorded) | supplied | `--resume` | **Chunk** (resumed run simply doesn't opt in) |
| on | any | any | `--fast-resume` repair | follows the repair rows above; recorder outcomes identical either way |
| on | `temp` | present-but-invalid | any | **Run refused** by existing staging validation (exit 1/3, §1.4) — unchanged, not a patch outcome |

Corrupt/absent source under an eligible run: pre-filter blocks the
download (§2.4.1c) ⇒ zero bundle hits, slices absent, file takes chunk
writers (executor fallback counter moves via the no-slice arm — existing
diagnostics surface, no new keys).

---

## 4. Commits (sequential; each keeps the tree green at its own gate)

Repo subject style per recent history (`feat(girpr): …`, `feat(repair): …`,
`test(repair): …`, `docs(girpr): …`). One Rust build at a time; targeted
nextest filters while iterating, clippy `-D warnings` on touched packages
per commit, full workspace gate only at the end.

### Commit 1 — `feat(cli): add --patch flag plumbing (no behaviour change)`

Files:

- `src/cli.rs` — `Args.patch: bool` with doc-comment help (states the
  temp+staging conjunction and the silent-fallback semantics);
  `into_ctx` sets `patch_enabled: self.patch` directly in the `RunCtx`
  literal (environmental, beside `staging_dir`; **not** in
  `OutputAffecting`, **not** added to `--resume` conflicts).
- `src/config.rs` — `RunCtx.patch_enabled: bool` + doc (opt-in;
  fingerprinted: no — supplied per resume run like `staging_dir`).
- `src/lib.rs` — `test_support::ctx_default`: `patch_enabled: false`.
- `src/repair/phases/post.rs` (`purge_ctx`), `src/repair/phases/metadata.rs`
  (test `ctx`): full `RunCtx` literals gain `patch_enabled: false`.
  (Compiler finds any other literal.)
- `tests/fixtures/help_long.txt` — regenerated render (keep `[EXE]`
  placeholder; procedure stated in `help_output_matches_the_expected_render`).

Gate:

```powershell
cargo nextest run -p girpr --test cli_contract -E 'test(help_output_matches_the_expected_render) or test(the_help_comparison_rejects_a_perturbed_expectation)'
cargo nextest run -p girpr --lib -E 'test(fingerprint)'
cargo clippy -p girpr --all-targets -- -D warnings
```

### Commit 2 — `feat(repair): gate patching on --patch, temp mode, staging-dir`

Files:

- `src/repair/plan.rs` — eligibility conjunction at the top of
  `derive_patch_candidates` (§2.3), warn-once rule; `PatchBundlePlan`
  gains the agreed store identity `Option<IdentityKey>` computed in the
  grouping loop (agreement/unparseable/negative ⇒ `None` + warn once per
  bundle — the unstageable decision is taken here, where all candidates
  are visible). Comment updates (derivation now conditional).
- `src/repair/file/mod.rs` — dispatch condition `repair_mode == Temp`;
  comment block rewritten (patch is temp-only by construction now).
- `src/repair/file/patch.rs` — doc-comment gate list gains the temp-mode
  dispatch note (no logic change).
- `tests/repair_offline.rs` — minimal fixture update so the suite stays
  green: a `patch_ctx_for` helper wrapping `ctx_for` that sets
  `patch_enabled = true`, `repair_mode = Temp`,
  `staging_dir = Some(<per-test store>)`, applied to the existing patch
  e2e cases (applied, renamed, mode-0, encryption-gated (still ineligible
  at derivation), update-trusted, read-only set, stage-only, ceiling).
  Assertions that the *new* semantics change (corrupt-source bundle
  hits) are **not** flipped here — that is commit 3's behavior change;
  if the corrupt-source case must go red-to-green inside commit 3, commit
  2 keeps its current assertions untouched except ctx plumbing.

Gate:

```powershell
cargo nextest run -p girpr --test repair -E 'test(repair_offline::patch)'
cargo clippy -p girpr --all-targets -- -D warnings
```

### Commit 3 — `feat(repair): store-backed bundles, validate before download`

Files:

- `src/repair/file/patch.rs` — factor source handling for sharing:
  resolution (`clean_rel` + `resolve_rel`, rename vs planned-path vs
  empty-old) and verification (`open_and_verify_source`) become
  `pub(super)` helpers consumed by both `attempt_patch` (handle kept,
  rewound) and the execute pre-filter (verify-only). `attempt_patch`
  gate order and wording otherwise unchanged.
- `src/repair/execute.rs` — rewrite `fetch_patch_bundles` per §2.4:
  signature gains the prepared store + `game_dir`/`root` + `local_map` +
  `filtered_plan` + `patch_disk`; pre-filter (blocking-pool source
  verifies); `present()` hit path; miss path = reserve → claimed shard
  temp → `stream_raw_file` → settle → size/MD5 gate → flush/sync →
  `publish`. Delete `PatchBundleFetch.temps`, the `_patch_temps` guard,
  the TempDir creation. Call site passes `effective_staging`.
- `tests/repair_offline.rs` — flip the corrupt-source expectation:
  `mock.bundle_hits()` is now **empty** (zero downloads) with chunk
  fallback bytes landing; ceiling-stop case updated to the new gating
  (ctx gains flag/temp/staging via the commit-2 helper; reserve refusal
  still stops before any fetch, store-hit bundles reserve nothing).

Gate:

```powershell
cargo nextest run -p girpr --test repair -E 'test(repair_offline::patch)'
cargo nextest run -p girpr --lib -E 'test(repair::file::patch)'
cargo clippy -p girpr --all-targets -- -D warnings
```

### Commit 4 — `test(repair): pin patch gating matrix and store reuse`

Files:

- `tests/repair_offline.rs` — new pins (each asserting bundle-hit
  accounting via `mock.bundle_hits()`, chunk hits, diagnostics
  `patch_applied`/`patch_fallbacks`, and on-disk bytes):
  1. flag-off ⇒ no patch, zero bundle hits, chunk route repairs;
  2. flag-on + `auto` ⇒ chunk route, zero bundle hits, warn emitted
     (log capture via existing test-support seam) — and `inplace`
     likewise, asserting in-place outcome (no `.tmp` sibling semantics:
     repaired bytes correct, `files_inplace` counted);
  3. flag-on + `temp`, no staging-dir ⇒ chunk route, zero bundle hits;
  4. corrupted source (mode 2, rename source) ⇒ **zero bundle downloads**
     + chunk fallback (the requirement-4 pin; extends commit 3's flip
     with the absent-source variant);
  5. mode-0 literal with absent source ⇒ bundle **is** downloaded and
     applies (no source needed);
  6. store-hit second run: run 1 patches and publishes; run 2 (fresh
     install tree, same store, source restored) patches with **zero**
     bundle downloads (`bundle_hits` empty) and zero chunk hits;
  7. published bundle persists after the run (blob file exists under the
     store's `blobs/<xx>/` grammar after `run` returns — today it would
     be deleted with the TempDir);
  8. read-only/stage-only pins updated to pass `--patch` + temp yet still
     fetch nothing (extends `patch_read_only_runs_…` and
     `patch_stage_only_run_fetches_no_bundle`).
- `src/repair/session/identity.rs` — extend
  `fingerprint_ignores_environmental_fields` with `patch_enabled = true`
  (pins §2.2).
- `src/repair/file/patch.rs` tests — dispatch-mode pin at unit level if
  practical (candidate + `Auto` context ⇒ chunk writers; mirror the
  existing discard-mode test shape), else covered by e2e pin 2.

Gate:

```powershell
cargo nextest run -p girpr --test repair -E 'test(repair_offline::patch)'
cargo nextest run -p girpr --lib -E 'test(fingerprint)'
cargo clippy -p girpr --all-targets -- -D warnings
```

### Commit 5 — `docs(girpr): patch gating contract, store bundles, retire TEMP plan`

Files:

- `docs/girpr/machine-contracts.md` — Patch executor section rewritten:
  eligibility conjunction (§2.3) replacing "Always-on…no flag, no
  fingerprint bit"; validate-before-download ordering; store-backed
  bundles (identity, agreement rule, persistence, no-eviction, shared
  namespace + collision consequence §1.3); executor defensive temp gate;
  reporting unchanged (still no new keys; one warn max when flag-on
  ineligible). Staging store section: bundles share the blob namespace,
  published only by consuming repairs, never by stage-only/pre-stage.
  Deliberate simplifications: **delete** "bundles are never staged" /
  "fetched for every derived candidate" bullets; correct the
  already-correct waste note (pre-filter still doesn't probe the target;
  a rename-source-intact + target-already-new case can still download);
  **add** in-memory streaming deferral (bundles observed 44–71 MB,
  unbounded in principle; revisit on a bounded-memory streaming applier
  input — the seam is `PatchSliceSource` + file-backed `SliceClip`).
- `docs/girpr/panic-audit.md` — update the `fetch_patch_bundles` slice-cut
  row (bounds now also cut against store-blob metadata on hits; identity
  parse/agreement at derivation); `derive_patch_candidates` row gains the
  identity-agreement disposition.
- `README.md` — Flags table row for `--patch`; Staging section (bundles
  in the store, temp+flag requirement, persistence); Update section's
  "Patch diffs also ride along automatically… no flag to set" paragraph
  rewritten to the opt-in contract.
- `docs/girpr/development.md` — only if a symbol/entry-point row moved
  (expected: none; `fetch_patch_bundles` stays in `execute.rs`).
- Delete `docs/girpr/TEMP-patch-gating-plan.md` (`git rm`).

Final gate (whole workspace, once):

```powershell
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
```

---

## 5. Rejected alternatives (with rationale)

- **Hard usage error** when `--patch` is given but mode/staging wrong:
  rejected — patching sits behind fallback machinery by design (every
  refusal today downgrades per file); a usage refusal would make an
  optimization flag a run killer and contradict "default runs unchanged".
- **TempDir fallback when no staging-dir**: rejected — it reintroduces
  exactly the unaccounted temp-space spend the user asked to remove, and
  splits bundle homes. Store is the only home when eligible (R3).
- **Fingerprint `patch_enabled` + `CONFIG_REVISION = 3`**: rejected, §2.2.
- **`auto`-resolves-to-temp eligibility** (probe each target with
  `resolve_mode` at derivation): rejected — the user rule is literal
  (explicit temp); probing adds per-file stats to derivation and makes
  eligibility depend on symlink/dir accidents under the space-conserving
  default mode.
- **Derivation-time source validation in the plan half**: rejected
  placement — `derive_patch_candidates` is pure (manifests + plan only);
  source reads belong to the execute-half pre-filter, keeping the plan
  half's "decide everything, touch nothing (but reads it already does)"
  surface unchanged and letting the scan's reads stay the plan half's
  only whole-file reads.
- **Separate bundle sub-namespace** (e.g. `bundles/` tree or a distinct
  suffix): rejected — forces `girpr-staging` grammar/enumeration/sweep
  divergence for a collision that existing downstream gates already bound
  to re-fetch costs (§1.3). Revisit only on a measured collision.

## 6. Risks and open questions

1. **Pre-filter source reads cost.** Every download-worthy mode-2
   candidate pays a streamed MD5 read of its old file in the execute half
   (then again in `attempt_patch`). Bounded by candidate count and
   short-circuited by the cheap estimate/disk checks first; runs on the
   blocking pool. Acceptable for an opt-in optimization; revisit if
   candidate counts grow (a shared verified-handle hand-off is the
   obvious next step, not taken now).
2. **Identity collision in the shared namespace** (§1.3): bounded to
   lost-reuse costs by gates on both sides. Documented in contracts;
   coordinator may still prefer the sub-namespace — that would be a
   `girpr-staging` leaf change and reopens commit 3's "no leaf change"
   assumption.
3. **Disagreeing bundle identities** (same `diff_id`, different declared
   size/MD5 across manifests): treated as unstageable (§2.4). If live
   manifests are ever observed doing this, the rule can narrow to
   per-candidate keys with multiple publishes — not built now.
4. **Store-hit slices skip pre-download MD5 verification of the blob
   itself** (executor gate covers it, always present for stageable
   identities). A hand-corrupted blob therefore costs one executor
   attempt per file before fallback, never a wrong byte. Accept per R3's
   TOCTOU clause.
5. **Warn-line trigger**: settled here as flag-on-but-ineligible only
   (mode/staging reason classes). If the coordinator wants the warn also
   for flag-off runs that *would* have been eligible, that is a one-line
   change in the predicate — but it would put a warn on every default run,
   against the byte-identical-default goal.
6. **Zero-size / empty-MD5 bundles**: empty MD5 ⇒ unstageable (no key);
   size-0 with the empty-content MD5 stages and reserves 0, executor
   gates dispose. No panic surface (checked arithmetic throughout, per
   `panic-audit.md` rows).

## 7. Explicit non-goals

- In-place patching (the reason temp-only gating exists; revisit when an
  in-place applier path is designed — eligibility then relaxes to
  `auto`/`inplace` by the same predicate shape).
- In-memory bundle streaming / dropping the `--staging-dir` requirement
  (deferred per R5; reopen trigger: a bounded-memory streaming applier
  input. The file-backed `PatchSliceSource` already fits the library, so
  no `girpr-hdiffpatch` change is needed either way).
- Bundle population by `--stage-only`, `--predownload`, or the pre-stage
  pass (R4); per-slice `Range` fetch; bundle eviction/GC beyond today's
  temp sweep + corrupt-unlink + manual store deletion.
- Any `girpr-staging` leaf change (expected: none — `present` /
  `blob_path` / `publish` / claimed-temp shape suffice).
- New SUMMARY/PLAN/plan-out keys, estimate changes (the unstaged-estimate
  simplification stays), compressed/encrypted slice support, `patch_mode` 1.
- Already-correct target probing in the pre-filter (executor dispatch
  already skips such files; the remaining waste case is documented in
  the contracts, §4 commit 5).
