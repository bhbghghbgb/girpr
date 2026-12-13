# TEMPORARY PLAN — implement Phase 1 (staging) + Phase 2 (`--update`)

> **TEMPORARY FILE — IMPLEMENTATION PLAN. DELETE WHEN PHASES 1–2 LAND**
> (self-deletion protocol in the last section). Written 2026-12-14 on branch
> `update-mode`, from [`TEMP-update-predownload-findings.md`](TEMP-update-predownload-findings.md)
> (hereafter *the findings*), the current code, and a live re-check this
> session: both regions still answer `main.tag=7.2.0`,
> `diff_tags=["7.1.0","7.0.0"]`, `pre_download=null` (read-only
> `getGameBranches` probe, no assets fetched), so the findings' numbers
> (7.1.0 → 7.2.0 chunk 22.77 GB vs patch 8.42 GB wire) still describe the
> live pair. Code below is cited by symbol + owning file, per
> `docs/README.md`, *Citing code*.

**Scope of this plan.** Phase 1 = girpr-native chunk staging
(`--staging-dir` + `--stage-only` + consumption), with an explicit
stage target: `main` by default, the `pre_download` package under
`--predownload` in stage-only runs (D1). Phase 2 = the `--update`
*operation* (§8.0), not merely a repair optimization. Phase 3
(patch/LDIFF executor) is **not** implemented here;
nothing in this plan relaxes the `DOWNLOAD_MODE_LDIFF` refusal in
`metadata::fetch` (`src/repair/phases/metadata.rs`) or writes the
launcher's `predownload=` key. The last section records the Phase-3
revival path against the seams Phases 1–2 leave behind.

---

## 0. Ground rules (apply to every task)

1. **Unflagged runs stay byte-identical.** Every new `SUMMARY`/`PLAN` key
   is conditional-append (owned by `conditional_extras` in
   `app/report/src/summary.rs` and `plan_record` in
   `src/repair/scope/report.rs`); every new behaviour is behind its flag.
   `--staging-dir`'s *path* is environmental and never fingerprinted
   (findings §3); `--update` *is* fingerprinted (decision D3).
2. **No new `Limits` field** (findings §3: avoids `Fingerprint`/
   `CONFIG_REVISION` churn for staging; `--update` bumps the revision
   anyway, D3, but still adds no ceiling). Stage-time network is bounded
   by the existing `--max-download-bytes` (pre-flight + live meter).
3. **Never write `predownload=`** to `config.ini`. `write_config_ini`
   (`crates/util-ini/src/ini.rs`) preserves an existing `predownload`
   key today; Phases 1–2 must keep that behaviour and add a pinning test.
   Staging target is recorded in logs/report only.
4. **Gates over trust, everywhere the findings require it.** Staged blobs
   are gated by decoded size + uncompressed MD5 at stage time *and* at
   consume time; a corrupt blob is unlinked and the chunk falls back to
   network — never trusted by filename. `--update` trust-skip is the one
   deliberate exception (opt-in, D3/D4), and it is documented as such.
5. **Workspace lint policy holds**: `[lints] workspace = true` in every
   touched crate (`unsafe_code = "deny"`, clippy `all`/`unwrap_used`/
   `expect_used` warn; tests may unwrap).
6. **Docs move with code** (§11 lists every document per phase). Help
   text is pinned by `help_output_matches_the_expected_render`
   (`tests/cli_contract.rs`) against `tests/fixtures/help_long.txt` —
   regenerate that fixture in the same commit as any flag change.

## 1. Decisions taken (2026-12-14, user-confirmed)

| # | Question (findings §9) | Decision | Consequence pinned below |
|---|---|---|---|
| D1 | Phase 1 target package | **Explicit stage target; default `main`, `--predownload` selects `pre_download`** (amended 2026-12-14) | Predownload is the same Sophon API under the `branch=predownload` package: chunk builds are any-version, patch builds exist only when `local ∈ diff_tags` — chosen exactly as for `main` (§2.6, §12.1d). `--stage-only` therefore carries a target (`StageTarget`, §3.2): default `main`; `--predownload` (requires `--staging-dir` + `--stage-only`, §3.1) targets the `pre_download` package. The selector is **stage-only-scoped**: repair/pre-stage consumption always targets `main`, and `--predownload` anywhere else is usage (exit 1), never silently ignored. One target per run — the “stage to live or to next?” ambiguity when `local < main < pre_download` is resolved by the explicit flag, never auto-chosen. `pre_download == null` + `--predownload` ⇒ **exit 2** (server state, §2.6). Behind-live (`local ≠ main.tag`, or no local version) is **allowed with a warning** — girpr's any-version ethos; chunk staging works either way and patch eligibility stays `diff_tags`-gated in Phase 3. (Launcher *UI* offers predownload only at live; that gating is not copied. §2.6 pins the warning.) |
| D2 | Staging run shape | **`--stage-only` flag + consumption now** | `--stage-only` is a one-mode-only run mode (like `--check-only`): downloads the missing-blob set into the store, touches no game file. `--staging-dir` without `--stage-only` on a normal repair/update run both *populates* (pre-stage pass, §5.4) and *consumes* (§6). |
| D3 | `--update` × fast-resume | **Fingerprint it** | `Fingerprint.update_trusted: bool` + `CONFIG_REVISION 1 → 2` (`app/fast-resume/src/schema.rs`). `--resume` restores `--update`; trusted files are never recorder rows (§8.4). |
| D4 | `--update` composition | **Modifier, narrow conflicts** | Conflicts only with `--check-only` and `--purge-only` (usage 1). Composes with `--dry-run`, `--print-plan`, `--scan`, purge flags, `--staging-dir`, `--stage-only`, `--with-persistent` (persistent tier untouched, D6). |
| D5 | `--staging-dir` validation | **Usage 1 / write 3 split** | Empty/whitespace, overlap with `--game-path` (either direction), foreign non-empty dir without marker, marker format mismatch → exit 1 naming `--staging-dir`. Held staging lock and store I/O failures → exit 3. Store created only by writable runs; read-only runs create nothing (§3.3, §4). |
| D6 | Persistent tier + update deletes | **Tier untouched; tag-keyed deletes with degradation** | Staging never stages/consumes persistent full-file downloads; `--update` never trust-skips persistent assets. Update deletes key by local tag; patch-fetch failure narrows deletes only; local-build failure degrades the whole run to repair (§8.5–8.6). |
| D7 | Report keys | **Approved spellings** | PLAN (staging only): `staged_chunks=`, `staged_bytes=`. SUMMARY (staging): `staged_hits=`, `staged_bytes=`; stage-only emits `staged_bytes=` only. SUMMARY (`--update` only): `trusted=`, `trusted_bytes=`. Definitions §9. |
| D8 | Stage-only companions | **Print-plan allowed; rest conflict** | `--stage-only` composes with `--dry-run` (list-only), `--print-plan` (prints stage plan, exit 0, creates nothing), `--scan`, `--include`/`--exclude`, ceilings, `--jobs`/`--chunk-window` (chunk-window inert), output/log flags. Conflicts (usage 1): `--check-only`, `--purge-only`, `--purge-before`, `--purge-after`, `--resume`, `--fast-resume`, `--with-persistent` (stage-only fetches no dispatcher state; a repair run's persistent tier is D6-untouched). `--staging-dir` *without* `--stage-only` composes with `--resume`/`--fast-resume` (path environmental, findings §3) and is simply inert under `--purge-only`/`--check-only` (no consumption there; keys report 0, §9). `--predownload` composes only inside `--stage-only` (D1); it conflicts with every non-stage-only run by requiring `stage_only`. |

> D2 note: the first answer picked “`--staging-dir` alone stages only”;
> the follow-up clarified it to `--stage-only` + consume-now. This table
> records the clarified shape. `--staging-dir` *requires* nothing else:
> `--stage-only` without `--staging-dir` is a usage error (exit 1,
> `--stage-only requires --staging-dir`), because the store location is
> the mode's whole point.

## 2. Phase 1 — the staging leaf crate (`app/staging/`)

Mirror `app/fast-resume/`'s shape (acyclic leaf, no repair policy):
storage mechanics only — paths, marker, lock, enumeration, publish,
temp sweep. No CLI, no HTTP, no exit codes (the facade maps its errors).

### 2.1 Package wiring

- New workspace member `app/staging/`:
  - `Cargo.toml`: package `girpr-staging`, lib `girpr_staging`,
    `[lints] workspace = true`, description in the fast-resume style
    (“the chunk-staging store leaf…”). Dependencies: `anyhow` (workspace),
    `girpr-chunk-identity`, `girpr-digest`, `girpr-lock`, `girpr-util-path`
    (for `ClaimedTemp` — the same `crates/util-path` atomic publish the
    findings cite), `serde`/`serde_json` (marker only), `tracing`.
    **No** `reqwest`/`zstd`/`walkdir` here: fetching lives in
    `app/fetch` + the facade executor (§5), decoding in `app/fetch` (§6).
  - Root `Cargo.toml`: add `"app/staging"` to workspace `members`
    (alphabetical position, beside `app/fast-resume`), add
    `girpr-staging = { path = "app/staging" }` to the root `[dependencies]`.
    Default-members unchanged (root `cargo build` still builds only the
    product, which now depends on the leaf).

### 2.2 On-disk layout (findings §3, pinned)

```
<staging-dir>/
  girpr-staging.json     {"format":1}   marker, written once (see §2.4)
  girpr.lock             store lock body (girpr_lock::LOCK_FILE name)
  blobs/
    <md5[0..2]>/
      <uncompressed_md5>_<uncompressed_size>.zst
```

- Blob bytes are the **compressed bytes exactly as served** (one zstd
  frame; the frame the Sophon chunk endpoint returns).
- Key = `IdentityKey (uncompressed_md5, uncompressed_size)`
  (`crates/chunk-identity/src/lib.rs`). No chunk id, compressed md5,
  `url_prefix`, target version, or biz in the store — the findings' §3
  self-validating garbage rule: stale blobs are reclaimed by sweep/manual
  deletion, and the consume gate re-verifies against the current manifest.
- Filename spelling: lowercase hex MD5 (32 chars) + `_` + decimal size +
  `.zst`. Shard = first two hex chars (256 shards). This exact spelling
  is the enumeration grammar (§2.5); anything else in a shard dir is
  foreign and ignored (never deleted except our own temp pattern, §2.4).

### 2.3 Types and functions (symbols to create)

In `app/staging/src/lib.rs` (plus `paths.rs`-style submodules only if the
file outgrows one screen; fast-resume splits `schema`/`wire`/`db`/`write`
— staging needs at most `lib.rs` + `marker` inline):

- `pub const STAGING_MARKER: &str = "girpr-staging.json"`,
  `pub const STAGING_FORMAT: u32 = 1`.
- `pub struct StagingStore { root: PathBuf }` (canonical root, resolved
  once by the facade at prepare time).
  - `fn open(root: PathBuf) -> Self` — pure constructor, no I/O.
  - `fn blob_path(&self, key: IdentityKey) -> PathBuf` — shard + filename.
  - `fn shard_dir(&self, md5: &Md5) -> PathBuf`.
  - `fn present(&self, key: IdentityKey) -> bool` — `try_exists` on the
    final path; any error reads as absent (consume then falls back to
    network; stage then fetches and re-publishes).
  - `fn enumerate(&self) -> HashSet<IdentityKey>` — best-effort walk of
    `blobs/<xx>/<name>.zst` (§2.5). Missing `blobs/` ⇒ empty set.
    IO failures warn (tracing) and yield the partial set — the
    `local_reuse_map` contract (findings §3: “enumerated best-effort at
    plan time, mirroring `local_reuse_map`'s contract”).
  - `fn publish(&self, tmp: ClaimedTemp, key: IdentityKey) -> io::Result<()>`
    — `create_dir_all(shard)`, then `tmp.persist(blob_path)` (the
    `ClaimedTemp::persist` rename-retry in `crates/util-path/src/atomic.rs`
    is the publish; the caller `sync_all`s the temp before calling).
  - `fn unlink_corrupt(&self, key: IdentityKey)` — best-effort
    `remove_file(blob_path)`, warned on failure; called by the consume
    seam on gate failure (§6). Lock-free by design: finals are
    absent-or-complete (atomic rename), so a racing unlink of a blob a
    reader just opened is harmless (the reader's handle keeps the inode;
    the gate decides).
  - `fn sweep_temps(&self) -> u64` — delete only files matching our temp
    pattern (`girpr-stage-*.part`, §2.4) inside shard dirs; returns count
    removed. Called only under the store lock at stage start.
- `pub enum StagingError` (thiserror or hand-rolled `Display` like
  `app/fast-resume/src/lib.rs`'s `StateError`):
  `ForeignDir { path }`, `MarkerMismatch { path, found }`,
  `Io(io::Error)`. The facade maps `ForeignDir|MarkerMismatch → exit 1`,
  `Io → exit 3` (§4). Lock-held is `girpr_lock`'s own error → exit 3
  (the `acquire_lock` precedent in `src/repair/execute.rs`).
- Validation helpers (pure/lexical where possible, for unit tests):
  - `fn check_foreign_or_marker(root: &Path) -> Result<MarkerState, StagingError>`
    where `MarkerState::{Absent, Owned}`: absent dir or empty dir or
    dir containing only `girpr.lock` (a previous run crashed between
    lock and marker) ⇒ `Absent`; marker present and `format == 1` ⇒
    `Owned`; marker present but unparseable or `format != 1` ⇒
    `MarkerMismatch`; non-empty without marker ⇒ `ForeignDir`.
  - `fn paths_overlap(game_dir: &Path, staging_dir: &Path) -> bool`
    (§3.3 resolution, then either-direction prefix test on components,
    case-folded where the host folds — reuse the `path_key` fold from
    `crates/util-path` rather than inventing a second one).

### 2.4 Marker, lock, temps, creation order

Writable staging runs only (`--stage-only` non-dry, or a repair/update
run with `--staging-dir` that is not readonly/check/purge-only/print-plan),
in `execute_phase` immediately after the game lock
(`acquire_lock` in `src/repair/execute.rs`), **game lock always before
store lock** (one global order; no deadlock):

1. `create_dir_all(staging_dir)` — failure is write-class (exit 3,
   naming the path; the `prepare_install` precedent).
2. Canonicalize staging root (now exists); re-run the overlap check
   against the execute-phase canonical game dir (defence in depth; the
   plan-phase check in §4 is the user-facing one).
3. Acquire store lock: `girpr_lock::Lock::acquire_canonical(&staging_root)`
   → `<staging>/girpr.lock`. Held ⇒ exit 3 naming the lock file (same
   wording shape as the game lock refusal). The guard lives in
   `PlanPhase`/execute scope for the whole run (stage pass *and* unit
   window), so a concurrent `--stage-only` cannot publish under a
   consuming repair.
4. Under the lock: re-check marker state; if `Absent`, write the marker
   atomically (`ClaimedTemp::claim(root, "girpr-staging-", ".part")` →
   write `{"format":1}\n` → `sync_all` → `persist_noclobber`; a lost race
   (`AlreadyExists`) re-reads and validates instead of failing — two
   same-content writers are benign, and the lock already serializes
   girpr writers, so this only races a foreign process).
5. `sweep_temps()` (our pattern only, under lock).

Read-only runs (`--dry-run`, `--check-only`, `--print-plan`,
`--purge-only`) **never** execute steps 1–5: no directory, no lock file,
no marker, no sweep. Enumeration over a nonexistent/absent store yields
the empty set. `--resume` runs with `--staging-dir` take the writable
path above with the user-supplied path (environmental, D8).

### 2.5 Enumeration grammar

For each entry `<xx>` in `blobs/` (directory names only): if the name is
not exactly the first two hex chars of a parseable MD5, skip silently
(foreign). For each regular file `<32hex>_<digits>.zst` in it: parse MD5
(`Md5::try_parse_hex`, either case → key stores bytes) and size (`u64`);
skip the entry if shard ≠ md5[0..2], md5 doesn't parse, size doesn't
parse, or the suffix isn't `.zst`. Temp-pattern names
(`girpr-stage-*.part`) never match the blob grammar and are ignored
here (swept only under lock). No sidecar index, no `.verified` files —
the atomic rename *is* the marker (findings §3).

### 2.6 Stage target resolution (metadata phase)

Predownload is not a second API: `getBuild`/`getPatchBuild` against the
`pre_download` `GameBranchPackage` (`branch=predownload`, its own
`package_id`/`password`) offer the same two build kinds as `main` —
chunk builds for any version, patch builds only when the local tag is
in that package's `diff_tags`. Phase 1 stages **chunks only** (the
patch build is Phase 3, §12.1d), but the *target selection* mirrors
main exactly, so Phase 3 inherits it:

- `GameBranch.pre_download` (`app/fetch/src/hyp.rs`, today
  deserialized-and-`#[allow(dead_code)]`) is retained:
  `metadata::fetch` (`src/repair/phases/metadata.rs`) currently keeps
  only `game_branch.main` in `Meta.branch`. Add
  `pub pre_download: Option<GameBranchPackage>` to `Meta` (remove the
  field's dead-code allow once read) and
  `pub target_build: Option<ChunkBuild>` /
  `pub target_local_build: Option<ChunkBuild>` /
  `pub target_tag: Option<String>` — `Some` only when the run selected
  the predownload target (§3.2); `None` ⇒ today's main values, so every
  existing path is byte-identical. Accessors in `plan.rs`:
  `effective_build(meta) = target_build.unwrap_or(latest_build)`,
  `effective_local_build(meta) = target_local_build.unwrap_or(local_build)`,
  `effective_tag(meta) = target_tag.unwrap_or(latest)`.
- Resolution (in `metadata::fetch`, after the branch wave and the
  existing main `fetch_builds` — main latest/local fetches are
  **unchanged for every run**, they feed `REPORT`, reuse and the
  wait-free paths):
  1. Selected iff `ctx.stage_only && ctx.stage_target == Predownload`
     (the flag shape itself is validated earlier, §3.1).
  2. `pre_download.is_none()` ⇒ `RunFailure::metadata` (**exit 2**,
     pinned: the request was well-formed; the *server* publishes no
     such package — the same class as a `-202` build answer, not a
     usage error). Message: “`--predownload: the branch publishes no
     pre_download package (pre_download is null); stage live with
     --stage-only`”.
  3. `target_build = hyp.chunk_build(pre_pkg, None)`; tag mismatch vs
     `pre_pkg.tag` ⇒ exit 2 (the existing `tag_mismatch` discipline).
  4. `target_local_build`: `hyp.chunk_build(pre_pkg, Some(local_version))`
     when a local version is known, settled like the main local leg
     (tag mismatch or error ⇒ `None` + warn; the reuse map then derives
     from no local manifests and the stage set widens — correct, just
     more staging). Chosen under the *target* package exactly as
     Starward's predownload/update preparation chooses its local build
     under the selected package — not under `main`: one serving
     package per target, no cross-package mixing.
  5. Behind-live warning (explicit decision, D1): when
     `local_version.as_deref() != Some(main.tag.as_str())` — including
     `None` (fresh) — warn once: “`--predownload: local version <…> is
     behind live <main.tag>; staging <pre.tag> directly (chunk staging
     is any-version; patch eligibility stays diff_tags-gated)`”.
     The launcher UI gates its predownload button on `local == main`;
     girpr deliberately does not (any-version repair ethos, no
     `config.ini` claim is made by staging, the store is
     content-addressed so blobs staged for `next` remain usable for
     `main`'s update when their identities match).
- Plan-phase consumption of the target: `fetch_latest` builds against
  `effective_build`; `local_reuse_map` + old-file identities (§8.2)
  build against `effective_local_build`; `build_plan`'s tag is
  `effective_tag`; `fetch_and_report`'s `REPORT` provenance
  (`branch`, `package_id`, `build_id`, `diff_tags`, latest version)
  names the *effective* package/build when predownload is selected
  (flagged run — no byte-identity promise is engaged), main's values
  otherwise. `fetch_plan_network`'s stale inputs (deprecated list,
  patch deletes) are **skipped entirely for stage-only runs**
  (extend the existing `!print_plan && !check_only` gates in
  `load_deprecated` and the patch-fetch leg with `&& !ctx.stage_only`):
  stage-only sweeps nothing, and Phase 1 never reads a patch build —
  for either target. Observations stay `None`; stage-only conflicts
  with both resume modes so no record can be written from them.
- `TargetIdentity`/`Fingerprint` are unchanged by the target:
  `StageTarget` is not fingerprinted because the only runs that select
  it (`--stage-only`) conflict with `--resume`/`--fast-resume` (D8) —
  there is no record to restore it into, and a resumed run can never
  silently become a predownload run. Repair/update/pre-stage runs
  always resolve `effective_*` to main (target fields are `None`).

## 3. Phase 1 — CLI and config surface

### 3.1 Flags (`src/cli.rs`, `Args`)

- `--staging-dir <DIR>` (`Option<PathBuf>`, `value_name = "DIR"`): where
  the content-addressed blob store lives. Help text states: outside
  `--game-path` (overlap refused), created by writable runs only,
  consumed during repair/update, populated by `--stage-only` and by the
  pre-stage pass ( §5.4), never fingerprinted (path is environmental),
  never inside the install.
- `--stage-only` (`bool`): one run mode only. Conflicts (clap
  `conflicts_with_all` + `into_ctx` defence for hand-built `Args`):
  `check_only`, `purge_only`, `purge_before`, `purge_after`, `resume`,
  `fast_resume`, `with_persistent`. Composes with `print_plan` (D8),
  `dry_run`, `scan`, `include`/`exclude`, ceilings, `update` (D4:
  stage set is computed from the trusted-filtered plan).
  `--stage-only` without `--staging-dir` ⇒ usage error in `into_ctx`
  (exit 1): “`--stage-only requires --staging-dir`”.
- `--predownload` (`bool`): select the `pre_download` package as the
  stage target (D1, §2.6). Stage-only-scoped selector:
  `#[arg(long, requires = "stage_only")]` plus the same defence in
  `into_ctx` for hand-built `Args` (“`--predownload requires
  --stage-only`”, exit 1) — `--stage-only`'s own `--staging-dir`
  requirement then applies transitively. No effect anywhere else
  exists to ignore: every non-stage-only spelling is refused at parse
  or config time, never silently treated as `main`. Default (absent)
  is `StageTarget::Main`.
- `--resume`'s `conflicts_with_all` does **not** gain `staging_dir`
  (environmental, D8); it gains nothing for `stage_only` either because
  `stage_only` conflicts with `resume` directly. `resolve_output_affecting`
  does not restore a staging path (none is recorded — §3.2).

### 3.2 `RunCtx` (`src/config.rs`)

New fields (all hand-built-ctx sites must be updated — `ctx_default` in
`src/lib.rs`'s `test_support`, `test_ctx()` helpers in
`src/repair/file/mod.rs` tests and `src/repair/file/temp.rs` tests):

- `pub staging_dir: Option<PathBuf>` — the user spelling, validated for
  empty/whitespace in `into_ctx` (like `--game-path`'s check:
  `to_string_lossy().trim().is_empty() ⇒ bail`, exit 1). Not stored in
  `Fingerprint`; not restored under `--resume` (the resumed run's own
  flag supplies it, findings §3).
- `pub stage_only: bool`.
- `pub stage_target: StageTarget` — new `pub enum StageTarget { Main,
  Predownload }` in `src/config.rs`. `into_ctx` derives it from
  `--predownload` (default `Main`); `OutputAffecting` does **not**
  carry it (it is not restored under `--resume` — the combination is
  refused by D8's conflicts, §2.6). Never fingerprinted (§2.6).
- (Phase 2 adds `pub update_trusted: bool`, §8.1 — same edits.)

`RunCtx::readonly()` is unchanged (`dry_run || check_only`); stage-only
dry-run discipline is enforced at its execute branch (§5.3), and
`--print-plan` never reaches execute (existing plan-half return) — both
already create nothing.

### 3.3 Validation order and overlap resolution

In `Args::into_ctx`, after the `--game-path` emptiness check and before
endpoint resolution (cheap, no I/O): staging-dir empty/whitespace ⇒
exit 1 naming `--staging-dir`. Everything filesystem-shaped happens in
`plan_phase` (`src/repair/plan.rs`), **before** `fetch_and_report`
(metadata) so a refusal spends no network:

1. Resolve `game_dir` as today (canonicalize-or-raw).
2. Resolve staging dir likewise: canonicalize if it exists; else
   canonicalize the nearest existing ancestor and append the lexical
   remainder (no symlink following past the ancestor — document the
   residual: a symlink *inside* the remainder is resolved by the
   execute-phase re-check in §2.4 step 2, which runs after
   `create_dir_all` made the full path canonicalizable).
3. `paths_overlap` either direction ⇒ `RunFailure::usage` (exit 1):
   “`--staging-dir <…> overlaps --game-path <…>; the store must live
   outside the install`”. Equality counts as overlap.
4. Foreign/marker check (`check_foreign_or_marker`, read-only): ⇒ exit 1.
   A nonexistent or empty dir passes (creation deferred to execute).

Session interplay: `session::prepare` runs before `plan_phase`; a usage
refusal here is a fatal `Err`, and the plain-run discard is deferred to
`Ok` returns (`finish_pending_discard` in `src/repair/mod.rs::run`), so
the refusal destroys no fast-resume evidence. Pin with a test (§10).

## 4. Phase 1 — plan-phase integration

In `plan_phase` (`src/repair/plan.rs`), after `fetch_and_report` and
inside `fetch_plan_network`'s fan-out window (enumeration is local I/O;
run it on the blocking pool via `spawn_blocking_traced`, overlapping the
manifest fetches exactly as the disk-planning task overlaps the scan):

- Build `Option<Arc<StagingStore>>` + `staged_set: Arc<HashSet<IdentityKey>>`
  when `ctx.staging_dir.is_some()`, else `None`/empty. Enumeration is
  best-effort in all modes (read-only included); it creates nothing.
- Carry both through `PlanWork → PlanPhase` (`src/repair/mod.rs`):
  `staging: Option<Arc<StagingStore>>`, `staged_set: Arc<HashSet<IdentityKey>>`
  (empty when unconfigured). The destructure in `plan_phase` must name
  them explicitly (the existing compile-enforced discipline).

### 4.1 Estimates consume the staged set

- `app/repair-plan/src/plan.rs`: `est_file_download_bytes(file, reuse)`
  and `RepairPlan::est_download_bytes_by_file(local_map)` gain a
  `staged: Option<&HashSet<IdentityKey>>` parameter (only call sites:
  `estimate_download` in `src/repair/plan.rs`, these leaf tests, and
  `src/repair/scan.rs`'s fallback — verified by search at plan time;
  update any other caller the compiler finds). Predicate becomes
  `!local.contains(c) && !staged.contains(parsed(c))`; a chunk whose
  digest doesn't parse is never staged (download). `None` staged ⇒
  today's predicate byte-for-byte.
- `src/repair/scan.rs`: `ScanReport::est_download_bytes_by_file` gains
  the same parameter. Scan-exact rules become: download iff the chunk
  must be fetched *and* no staged blob supplies it —
  temp: `!source_ok && !staged`; inplace: `!order.live && !staged`;
  discard: `!staged` (today: all chunks; refine only when a staged set
  is configured, else unchanged). Unreached files keep today's
  all-downloads figure intersected with `!staged` the same way.
- `estimate_download` (`src/repair/plan.rs`) threads the set through;
  `PLAN`/`--plan-out`/`plan_download_bytes` then automatically exclude
  staged bytes (the ceiling and the report quote one number, as today).

### 4.2 Stage target set (distinct missing blobs)

New pure helper in the facade (`src/repair/plan.rs` or the staging
executor module §5.1): from the **filtered plan of the effective
target** (§2.6 — `main` for every run except `--predownload
--stage-only`, whose manifests come from the `pre_download` package;
representative `url_prefix`es are therefore always the target build's)
(post-scope,
post-blacklist — `build_plan` already applied both; post fast-resume
filter and post `--update` trust filter, §8.3), in plan order, collect
chunks where `!local_map[rel].contains(c) && !staged_set.contains(id(c))`,
deduplicated by `IdentityKey`, first occurrence wins as the
*representative* `SophonChunk` (its `id`, `url_prefix`, `compressed_size`
drive the fetch; `uncompressed_md5`/`uncompressed_size` are the identity
and the gate). Saturating Σ over representatives' `compressed_size`
(clamp negatives via `nonneg`, the `girpr-chunk-cost` fold) is the
stage pre-flight figure. Membership (not scan-exactness) is the v1 rule
for the stage set — same predicate as the unscanned estimate; a chunk
the scan later proves locally salvable may still be staged. Document
that one sentence in `machine-contracts.md`; do not complicate v1 with
a scan-dependent stage set.

Already-staged distinct blobs matching the plan (for PLAN keys, §9):
identities in `staged_set` that appear in the filtered plan's chunks
(any chunk, locally-reusable or not — PLAN reports what the store
already holds for this target; the *estimate* saving is computed by
§4.1's predicate). `staged_chunks` = their count;
`staged_bytes` (PLAN) = saturating Σ of the first occurrence's
`compressed_size` per such identity.

### 4.3 Ceilings

- `--max-files`: unchanged (filtered plan file count + persistent join;
  stage-only has no persistent tier by D8 conflict, join is 0).
- `--max-download-bytes` pre-flight: for stage-only runs the estimate
  fed to `Limits::check_preflight`
  (`src/repair/scope/limits.rs`, via `within_limits` in
  `src/repair/plan.rs`) is the **stage figure** (§4.2 Σ), not the repair
  estimate (which for stage-only would double-count: staged-present
  excluded there too, but stage-only's network spend *is* §4.2).
  Implementation: `estimate_download` returns both figures;
  `build_and_assert_plan` selects by `ctx.stage_only`. Repair/update
  runs keep today's figure (already staged-excluded by §4.1); their
  pre-stage pass (§5.4) spends exactly that figure's blobs, charged to
  the same live meter at runtime.
- Runtime: stage fetches reserve/settle the live download meter
  (§5.2), so a ceiling trips mid-stage exactly like mid-repair
  (`StoppedBy::Download`, exit 5). No other ceiling binds staging
  (`--max-write-bytes` counts install writes; store writes are not
  install writes — pinned in §9 docs).

## 5. Phase 1 — staging executor

New facade module `src/repair/staging_exec.rs` (sibling of
`persistent_exec.rs`; owns fetch-to-store mechanics, called from
`execute.rs`). It consumes `girpr_fetch::sophon` + `girpr_staging` +
`Summary` meter APIs; the leaf crates stay policy-free.

### 5.1 Work list

`struct StageWork { representatives: Vec<SophonChunk-ish> }` — actually
carry `(IdentityKey, RepresentativeChunk)` where the representative keeps
`id`, `url_prefix: Arc<str>`, `compressed_size`, `uncompressed_md5`,
`uncompressed_size` (clone the `SophonChunk` + prefix; plans are
`Arc<RepairPlan>`, clones are small). Built by §4.2's helper; the
executor re-checks `store.present(key)` under the lock per unit
(authoritative over the plan-time enumeration).

### 5.2 One blob fetch (`stage_one`)

Signature sketch (facade-internal):

```text
async fn stage_one(store, http, backoff, decoders, rep, summary)
    -> Result<StageOutcome, anyhow::Error>
enum StageOutcome { Present, Fetched { compressed_bytes: u64 } }
```

Steps, mirroring `write_downloaded_chunk`'s reservation discipline
(`src/repair/file/temp/sink.rs`):

1. `present(key)` ⇒ `Present` (no reservation, no fetch).
2. Reserve `nonneg(rep.compressed_size)` on the live meter
   (`reserve_download_bytes`); refusal ⇒ `summary.stop(StoppedBy::Download)`
   and fail this unit with the ceiling wording sink.rs uses.
3. `create_dir_all(shard_dir)`; claim
   `ClaimedTemp::claim(shard_dir, "girpr-stage-", ".part")`.
4. Fetch with the compressed tap (§5.5): compressed bytes → temp file;
   decoded bytes → hashing sinkhole (`HashingWriter` over `io::sink()`
   with the expected-size limit, the fetch crate's own writer).
   `consumed` accumulates across the fetch crate's internal retries.
5. Settle the reservation with `consumed`
   (`settle_download_reservation` in `src/repair/file/mod.rs` — already
   `pub(super)`, visible to `crate::repair` descendants; reuse, don't
   fork).
6. Gates (same order/wording family as sink.rs): decoded size ==
   `uncompressed_size`, decoded MD5 matches `uncompressed_md5`
   (case-insensitive via `Md5::matches_hex`). Any failure: temp drops
   (deleted), blob fails. **Compressed MD5 is not checked** (girpr
   checks it nowhere today; findings §3: decompressed gate is
   sufficient).
7. `sync_all()` the temp via its `File`, then `store.publish(temp, key)`.
   Publish/IO failure ⇒ blob fails (temp cleanup is `ClaimedTemp`'s).

Blocking-context contract: `stage_one` polls the fetch future on the
executor's blocking-pool file tasks exactly like sink.rs (decode + disk
writes are synchronous on that thread; the module doc must restate the
contract, copying sink.rs's reasoning).

### 5.3 Executor + execute-phase placement

`run_staging(ctx, inputs) -> Result<Summary-tallies, RunFailure>` —
bounded window over the work list (`girpr_async_join::join_iter`,
`jobs` wide, the `jobs.rs` pattern; results folded in input order so
the first error is deterministic):

- **Stage-only mode:** execute branch placed in `execute_phase`
  (`src/repair/execute.rs`) after `prepare_install` + game lock +
  staging prepare (§2.4), **before** `write_explicit_audio` and the
  stale sweep — stage-only touches no install file, so none of those
  may run. It returns through `finish_with_store` with the stage
  tallies (store() is a no-op for stage-only: the recorder gate in
  `session::store` keys on session mode, and stage-only conflicts with
  both resume modes, D8 — but a plain `Session` must still not gain
  keys; `store()` already returns `None` off-opt-in).
  - Units tick like files: Present⇒`Skipped`, Fetched⇒`Repaired`,
    Failed⇒`Failed` (+ `--fail-fast` aborts new units via
    `summary.abort()`, the `note_failed` pattern). `summary.total` is
    seeded from the work-list length before the window; the one ticker
    (`ProgressGuard`) runs as in `jobs::run_units`.
  - Exit: any failed blob ⇒ `RunExit::Write` (3) with `SUMMARY`;
    ceiling stop ⇒ `RunExit::Limit` (5) with `stopped=--max-download-bytes`;
    else `Success` (0). No post-phase, no config bump, ever.
  - Dry-run: units short-circuit to the `DryRun` outcome (log
    “would stage `<md5>_<size>`”), no fetch, no store creation (the
    §2.4 prepare is skipped entirely when `readonly()`), ticks don't
    move (the file dry-run precedent).
  - Network failure of one blob does not abort siblings (bounded
    window drains, first error in input order reported in the log;
    exit 3 stands).
- **Pre-stage pass (repair/update population, D2):** same executor,
  called from `execute_phase` after `--purge-before` and after the
  check-only/purge-only early returns, before `run_units`. Differences
  from stage-only: failures are **best-effort** (warn + diagnostics
  counter `staging_populate_failures`, §10) and never change the exit —
  the unit window's network fallback is the backstop; no ticks move
  (the pass is pre-work, not units); a tripped download ceiling stops
  remaining population (the units then stop on the same meter).
  Skipped entirely when `!ctx.staging_dir.is_some() || readonly() ||
  check_only || purge_only`. Work list = §4.2 set over the *filtered*
  plan (so `--update` trusted files and fast-resume survivors stage
  nothing).

### 5.4 Fetch-crate tap (`app/fetch/src/sophon/stream.rs`)

`stream_chunk_to` cannot capture compressed bytes today (decoded sink
only). Add, without changing its behaviour for existing callers:

- `ChunkFetch` gains a compressed tap typed as the existing
  `ChunkSink` (`RestartableWrite`: `Write` + `restart`) — exactly a
  truncatable file writer. Thread it through
  `try_stream_chunk` → `stream_body_with_context`: each compressed
  piece is written to the tap **before** decode; on retry the tap's
  `restart()` truncates it (the temp `File` wrapper in the facade
  implements `RestartableWrite` via `set_len(0)` + seek 0).
  Tap write error ⇒ `StreamError::Content` (fatal for this fetch; the
  facade's temp-file wrapper surfaces the io error in its context).
  `None` tap ⇒ today's path, byte-identical.
- The decoded sink for staging is `HashingWriter::new(io::sink(), Some(expected))`
  wrapped so `stream_body_with_context`'s `ChunkSink` bound is met
  (`&mut HashingWriter<io::Sink>` implements `Write`; `RestartableWrite`
  is blanket for `Write` — verify against `crates/digest` at
  implementation time; if the blanket impl needs a restart that
  sinkhole writes ignore, a no-op restart wrapper in the facade is the
  fallback). Digest returned by the fetch (`ChunkDigest`) is the gate
  input — no second decode pass (findings' “one decode pass”, satisfied
  by decoding on the way to the temp file).
- Headers/deadlines/retries/ceilings (`MAX_CHUNK_*`,
  `ensure_chunk_sizes_within_ceiling`) are inherited unchanged.
  Existing stream tests must pass unmodified; add tap-specific tests
  (§10).

### 5.5 What staging deliberately does not do

No `Range` requests (whole-blob fetch; waste measured 1.000, findings
Q3), no launcher layout (`chunk/{id}`, `ldiff/`), no `predownload=`,
no game-file writes, no purge interaction (the store lives outside the
game dir by refusal, so `plan_purge` never sees it — and §10 pins that
an in-game staging path is refused *before* any purge could eat it).

## 6. Phase 1 — consumption seam (sink.rs)

One seam, as the findings prescribe: inside `write_downloaded_chunk`
(`src/repair/file/temp/sink.rs`), **before** the download-meter
reservation. Covers all four callers (temp, inplace-ordered,
inplace-window via `window_download_chunks`, verify-redo) with no
writer restructuring.

- `FileCtx` (`src/repair/file/mod.rs`) gains
  `pub(super) staging: Option<Arc<girpr_staging::StagingStore>>`
  (default `None` in every test constructor). `jobs.rs::build_unit_ctx`
  and the `repair_all` test driver thread it from `UnitInputs`
  (new field, beside `local_map`).
- In `write_downloaded_chunk`, before `reserve_download_bytes`:
  1. If `ctx.staging` is `Some` and `ChunkIdentity::of(c).parse()` is
     `Some(key)` and `store.present(key)`:
  2. Seek the sink first (existing `ChunkFileSink::new` — a seek failure
     refunds nothing yet; no reservation exists on this path, so the
     existing `settle_seek_failure` shape is reused with reserved = 0,
     or seek *before* trying staged so the failure precedes any decode).
     Pin order: construct sink (seek) → try staged decode → on staged
     failure, fall through to the untouched network path **with the
     same sink** (its `restart()` repositions; the network attempt
     overwrites partial staged bytes exactly like a failed download
     attempt today).
  3. Decode the staged file with a new fetch helper (§6.1) into the
     sink, capturing `ChunkDigest`. Gates identical to the network
     path's post-stream checks (decoded size == expected, MD5 match),
     plus: file length ≤ `MAX_CHUNK_COMPRESSED` (checked by the helper;
     a larger file is corrupt by definition here). Compressed-size
     equality with `c.compressed_size` is **not** required (identity is
     content-keyed; a cross-build blob may carry a different compressed
     size — findings §3).
  4. Success: flush sink, `note_write(...)` (write meters charged —
     findings §3), `stats.chunks_staged += 1`,
     `stats.staged_bytes += digest.compressed_bytes`, summary atomics
     via new `Summary::add_staged_hit(compressed)` (§9). No download
     reservation, no `stats.download_bytes`, no `chunks_downloaded`.
     Return `Ok(())`.
  5. Any staged failure (open/decode/gate): warn once
     (`staged blob … failed gate -> network`), record diagnostics
     (`staged_corrupt_fallbacks`, §10), `store.unlink_corrupt(key)`
     best-effort, fall through to the network path unchanged. A staged
     failure never fails the file and never consumes download budget.
- Precedence (findings §3): already-correct (scan/skip) → local reuse
  slice → **staged blob** → network. The seam placement guarantees it:
  temp tries reuse before `write_downloaded_chunk`; inplace writes
  captured/ordered sources before downloading; staged is consulted
  only where network is consulted today.

### 6.1 Staged decode helper (`app/fetch/src/sophon/stream.rs`)

`pub fn decode_staged_chunk(path, decoders, expected, max_compressed_cap, sink) -> Result<ChunkDigest>`
— synchronous (callers are already on blocking threads): open file,
stat length (refuse `> MAX_CHUNK_COMPRESSED` before reading), loop-read
compressed pieces through a pooled `DCtx` +
`zstd::stream::write::Decoder` over `HashingWriter(sink, Some(expected))`
— i.e. factor the inner loop of `stream_body_with_context` so both
paths share the decoder/digest discipline (extract a
`decode_pieces` core taking an iterator of pieces; the async path feeds
network pieces, this feeds file pieces; deadlines apply only to the
network path). No retries, no `consumed` (local reads cost no download
budget); `compressed_bytes` = bytes read from the file (reported in
`staged_bytes`). Truncated frame ⇒ error via `Decoder::finish`
(same `UnexpectedEof` discipline as `stream_body_with_context`).

## 7. Phase 1 boundary — what Phase 1 deliberately does not change

- No `getPatchBuild` body fetching, no patch-manifest decode beyond
  today's delete-list path, no `DOWNLOAD_MODE_LDIFF` relaxation
  (`metadata::fetch` in `src/repair/phases/metadata.rs` keeps refusing
  non-chunk modes for every run in Phases 1–2) — for *either* target:
  `--predownload` staging fetches the predownload package's **chunk**
  build only; patch-vs-chunk selection inside a package
  (`local ∈ target.diff_tags`) is Phase 3 (§12.1d).
- No `ManifestUrl.compression`/`encryption` modelling (still dropped in
  `app/fetch/src/hyp.rs`); Phase 3 owns that (§12.1d).
- No rename-by-MD5 copy, no cross-file chunk reuse index (measured ≈ 0,
  findings Q5) — staging is cross-*run*, never cross-file at repair time
  beyond identity-keyed blob reuse through the sink seam.
- No staging of persistent-tier bytes, no staging-bytes ceiling, no
  store eviction policy beyond temp sweep + corrupt unlink (§2.4);
  reclaiming stale blobs stays a manual/TTL follow-up.
- The system `predownload=` config key is neither written nor cleared
  (only the launcher's own update path clears it); `write_config_ini`
  preservation is pinned by test (§10, case 1).

## 8. Phase 2 — `--update` trust-skip (chunk path only)

No new executor (findings §4): update = repair planning + one filter.
Changed files go through the existing inplace/temp writers verbatim.

### 8.0 Operation semantics — `--update` is an operation, not an optimization

`--update` is girpr's **Update operation** (the same operation word the
launchers use), and it changes the run's *output guarantee* — that is
the feature, stated plainly so no later refactor “optimizes” it away
or extends its trust by accident:

| | repair (default) | `--update` |
|---|---|---|
| unchanged file (old `(md5,size)` == new `(md5,size)`, both server manifests) | read + whole-file MD5; skip only on match | **trusted unread**; skipped without opening the target |
| changed file | normal writers, per-chunk gates + whole-file MD5 | identical — the normal writers verbatim |
| corrupt-but-version-correct unchanged file | repaired (or `exit 4` under `--check-only`) | **passes silently; `config.ini` bumps** |
| detector for the trusted risk | — | `--check-only` (reads everything, trusts nothing) |

Internally the operation is exactly three planner decisions plus the
fingerprint, and nothing else:

1. **Plan filter** (§8.3): trusted files leave the filtered plan
   *before* scan, writers, estimates and the stage set — so
   `--scan`, `--staging-dir` pre-stage and the unit window all see
   only changed files, with no per-writer trust plumbing.
2. **Narrowed deletes** (§8.5): the sweep follows the known from-tag
   (+ old-only paths) instead of repair's union-all-tags policy.
3. **Fingerprint bit** (§8.1): the trust is recorded configuration,
   restored by `--resume`, and never recorder-evidence (§8.4).
4. **Degradation** (§8.6): no old manifest available ⇒ the operation
   is unavailable and the run *is* plain repair (same plan, same
   writers, same sweep) — never a refusal.

Everything not listed — persistent tier, purge keep rules, ceilings,
locking, post-phase — behaves exactly as in repair. The help text,
README section and `machine-contracts.md` *Update operation* section
(§11) must state the table's third row verbatim in substance: an
operator who passes `--update` is buying the skipped reads with that
risk, explicitly.

### 8.1 CLI / config

- `--update` (`bool`, help: “Trust unchanged files…”) in `src/cli.rs`:
  `conflicts_with_all = ["check_only", "purge_only"]`. NOT added to the
  three mutually-exclusive run modes (`check_only`/`purge_only`/
  `print_plan` stay one-mode-only; `--update` composes with
  `--print-plan`). Defence in depth in `resolve_output_affecting`
  (recorded combos): a fingerprint with `update_trusted && (check_only
  || purge_only)` ⇒ usage error naming the fields (the
  `validate_recorded_consistency` pattern).
- `RunCtx.update_trusted: bool`. `OutputAffecting` gains the field with
  the `resumed!` macro rule (restored under `--resume`, D3).
- Fingerprint (`app/fast-resume/src/schema.rs`): append
  `pub update_trusted: bool` after `plan_out_requested` (before the
  `persistent_dispatch_override` test seam); `differences` macro gains
  the field; `CONFIG_REVISION 1 → 2` with the doc comment updated
  (why: a trust bit changes which bytes a run may skip unread).
  `fingerprint_of` (`src/repair/session/identity.rs`) records it;
  `ctx_default` and every hand-built `Fingerprint` literal in tests
  (`schema.rs` tests, `identity.rs` tests, `wire.rs` literal-byte
  tests) gain the field. `Fingerprint` is destructured in
  `fingerprint_of` on purpose — the compiler enforces completeness.
- `--resume` conflicts list gains nothing for `update` (it is restored,
  like `check_only`); `--update` on the CLI beside `--resume` is a
  usage error via the existing output-affecting conflicts mechanism
  (add `"update"` to `resume`'s `conflicts_with_all` in `src/cli.rs`).

### 8.2 Old file identities (no extra network)

The local manifests are already fetched for the reuse map
(`local_reuse_map` in `src/repair/phases/manifest.rs` →
`build_local_chunk_map` in `app/fetch/src/sophon/map.rs`, which today
discards each file's whole-file `(md5, size)`). Add beside it:

- `pub struct OldFile { pub md5: Md5, pub size: i64 }` and
  `pub type OldFileMap = HashMap<String, OldFile>` in `map.rs` —
  keyed by cleaned rel (same `clean_rel` boundary + first-occurrence
  rule as the reuse map: folders skipped, uncleanable warned+skipped,
  unparseable md5 warned+skipped, negative size skipped+warned).
- `pub fn file_identities_from_files(files) -> OldFileMap` sharing the
  iteration/cleaning with `reuse_map_from_files` (one walk, two folds —
  factor the per-file key resolution so the two maps can never disagree
  about which rels exist).
- `local_reuse_map` returns `(LocalChunkMap, OldFileMap)`; the
  `current_install` shortcut (`reuse_map_from_latest` in `manifest.rs`)
  returns the identities folded from the already-fetched latest
  manifests (old == latest ⇒ every planned file matches trivially —
  correct: the install claims the latest version).
- `fetch_plan_network` (`src/repair/plan.rs`) carries
  `old_files: Arc<OldFileMap>` through `PlanPhase`
  (empty when degraded, §8.6). Debug-log the count when `--update`.

### 8.3 Trust filter (plan phase)

In `build_and_assert_plan` (`src/repair/plan.rs`), **after** the
fast-resume survivors filter and **before** the disk/scan passes:

```text
trusted = { rel in filtered_plan.files
            | old_files[rel] exists
              && old.md5 == parse(planned.md5)   (case-insensitive via Md5 parse)
              && old.size == planned.size }
```

- Apply as a second `RepairPlan::filter` complement (work = filtered
  minus trusted), exactly mirroring the resume-survivors code shape.
  Full plan still answers `plan_files=`, purge keep-sets, publishing.
- Pre-tick `Outcome::Skipped` per trusted file (the survivors loop's
  shape) and set `summary.flags.trusted/trusted_bytes` (Σ planned
  sizes, saturating) — only when `ctx.update_trusted` (D7).
  `session.resume_skipped` is untouched (separate mechanism, separate
  counter). A file both resume-surviving and trusted was already
  removed by the first filter, so it counts once, as resume-skipped.
- The filter runs **before** `scan_if_requested`, so `--scan` never
  reads trusted files (D4). It runs regardless of `--repair-mode`
  (discard/temp included — discard must not delete a trusted file the
  writer would then have to re-fetch; the trust premise owns the file,
  §0 rule 4's exception).
- Presence of the target file is **not** checked (trust means trust:
  the manifest-to-manifest identity is the whole premise; a missing
  trusted file is the documented risk, caught by `--check-only`).
  Document in help, README, machine-contracts.

### 8.4 Recorder exclusion

Trusted files never become units, so `note_gated_outcome`
(`src/repair/session/recorder.rs`) never sees them — no code change in
the recorder. Pin with a test (§10): an `--update --fast-resume` run
records only gate-passed files; the trusted-corrupt file earns no row,
so a later `--resume` *without* the recorded update bit (impossible —
the bit is fingerprinted) / a later `--check-only` still catches it.
The `Skipped` outcome a writer returns is untouched.

### 8.5 Deletes keyed by from-tag

- `app/fetch/src/sophon/patch.rs`: add
  `fetch_patch_deletes_for_tag_with_identity(hyp, backoff, pkg, tag, audio, ignore, budget)`
  — same fan-out as `fetch_patch_deletes_with_identity`
  (`deletes_from_build`), but the union is only the **first**
  `delete_tags` entry whose `tag == local_version` per manifest
  (Starward-parity `FirstOrDefault` shape already used for the
  from-version in `GamePackageService.PrepareGameInstallContextFilesAsync`;
  girpr keeps its clean-rel/dedup discipline). Factor `deletes_from_build`
  over a tag-selector closure so both variants share fetch/budget/order.
  Identity return unchanged (one `getPatchBuild` request either way).
- In `fetch_plan_network`: when `ctx.update_trusted &&
  meta.local_version.is_some()`, call the tag-keyed variant with
  `tag = local_version`; when the fetch *fails*, patch deletes = `[]`
  (deprecated list + old-only still apply, D6) and identity = `None`
  (carry-forward in `session::store` unchanged). When degraded (§8.6)
  or not updating: today's union-all variant, untouched.
- Stale list: `build_stale_list` (`src/repair/plan.rs`) gains the
  old-only paths as a third input when updating:
  inputs = deprecated ∪ patch-deletes(local tag) ∪ `old_files.keys()`,
  then the existing live-manifest subtraction (old-only ∩ live = ∅ by
  construction, so the subtraction makes “old-only” exact for free).
  Scope still applies at the sweep sink (hidden paths kept) — unchanged.
  When not updating, byte-identical to today.

### 8.6 Degradation (never refuse for trust reasons)

`--update` active-trust requires `old_files` non-empty *in effect*:
fresh install (no `local_version`), local build `-202`/failed
(`meta.local_build.is_none()`), or an old manifest that fetched zero
usable files ⇒ trusted set is empty by construction and the run is
plain repair. Log once at plan time when `update_trusted` and trust
was unavailable (“`--update: no old manifest available; degrading to
repair planning`”) — the `local_manifest=unavailable` SUMMARY key
already covers the `-202` case on the data plane; `trusted=0` still
emits (D7). No new exit class, no refusal (findings §4).

## 9. Report surface (pinned spellings, D7)

`app/report/src/summary.rs`:

- `Summary` gains `staged_hits: AtomicU64`, `staged_bytes: AtomicU64`
  (+ `add_staged_hit(compressed: u64)`, snapshot copies them).
- `SummaryFlags` gains `staged_hits: Option<u64>`,
  `staged_bytes: Option<u64>`, `trusted: Option<u64>`,
  `trusted_bytes: Option<u64>`.
- `conditional_extras` appends, **after** the resume keys (tail order
  is contract): `staged_hits`, `staged_bytes`, `trusted`,
  `trusted_bytes` — each only when its `Option` is `Some`.
- Who sets them:
  - `trusted`/`trusted_bytes`: plan phase (§8.3), iff `update_trusted`.
  - `staged_hits`/`staged_bytes`: `apply_run_flags`
    (`src/repair/execute.rs`) from the atomics, iff
    `ctx.staging_dir.is_some()` and not stage-only (stage-only sets
    `staged_bytes` only, from its executor tallies — same atomics,
    `add_staged_bytes` without hit). Stage-only's early return goes
    through the same helper before `finish_with_store`.
- Definitions (machine-contracts wording source):
  - PLAN `staged_chunks`/`staged_bytes`: distinct plan blobs already
    in the store at plan time (§4.2); bytes = Σ first-occurrence
    `compressed_size`.
  - SUMMARY `staged_hits`: chunks supplied from the store during this
    run's unit window (gate-passed only). `staged_bytes`: Σ actual
    compressed bytes read from the store for those hits. A corrupt
    blob that fell back to network counts in neither.
  - Stage-only SUMMARY `staged_bytes`: Σ over target units ending
    present (fetched: actual bytes written; already-present: the
    representative's declared `compressed_size`).
  - SUMMARY `trusted`: files skipped unread by `--update`;
    `trusted_bytes`: Σ their planned sizes.
- `src/repair/scope/report.rs`: `PlanTotals` gains
  `staged: Option<StagedPlanTotals{chunks, bytes}>`; `plan_record`
  appends `staged_chunks`/`staged_bytes` after the persistent group
  when `Some`. `PlanDocument` gains
  `#[serde(skip_serializing_if = "Option::is_none")] pub staging:
  Option<StagingDocument{chunks, bytes}>` — unflagged documents stay
  byte-identical. No trusted section (SUMMARY-only, D7).
- `ChunkStats` (`src/repair/file/mod.rs`) gains `chunks_staged: u64`,
  `staged_bytes: u64`; both fold sites (`jobs.rs::fold` +
  `file_task` test driver) add them to the summary atomics exactly like
  `download_bytes` settling (but with no ceiling: staged bytes charge
  no download meter at any point).

Byte-identity checklist for unflagged runs: `SUMMARY` tail unchanged,
`PLAN` line unchanged, `--plan-out` JSON unchanged, `--help` gains only
the new flags' text (fixture regen is the one sanctioned diff).

## 10. Test plan

Gate commands (repo root, per `docs/girpr/development.md`): 
`cargo clippy --workspace --all-targets`, 
`cargo check --workspace --lib --bins --all-features`,
`cargo nextest run --workspace`, then
`pwsh -File tests/scripts/clean-target-copies.ps1`. No test touches the
internet (loopback mocks only, per development.md).

### 10.1 Unit tests (beside the code)

- `app/staging`: blob path/shard grammar round-trip; enumerate parses
  valid names, ignores shard-mismatch/foreign/temp names; marker
  absent/owned/mismatch/foreign classification table (incl. lock-only
  dir); `paths_overlap` both directions + equality + sibling-prefix
  non-overlap (`/a/b` vs `/a/bc`); publish refuses to clobber a foreign
  marker; sweep removes only our temp pattern.
- `app/fetch` stream: tap receives exactly the served compressed bytes
  (success); tap restarts on retry (origin drops mid-body once ⇒ temp
  holds only the good attempt); tap IO failure is fatal-class;
  `decode_staged_chunk` gates (truncated frame, over-delivered decoded
  bytes signal, wrong MD5 reported by caller gate, oversized file
  refused before read); existing `stream_chunk_to` tests unchanged.
- `app/fast-resume`: fingerprint differences name `update_trusted`;
  wire literal bytes updated (postcard layout is positional — the
  existing literal test is the tripwire); `CONFIG_REVISION == 2` pinned.
- `app/report`: `conditional_extras` order with all four new keys;
  snapshot carries staged atomics.
- `app/repair-plan`: estimate predicate with/without staged set
  (lower-bound semantics preserved); scan estimate temp/inplace/discard
  × staged table.
- sink.rs: staged hit writes decoded bytes at offset, charges write
  meters, charges no download meter, `chunk_hits` at origin = 0;
  corrupt blob (valid frame, wrong content) ⇒ unlink + network success;
  truncated blob ⇒ same; non-digest chunk ⇒ staged never consulted;
  staged present but seek-refusing sink ⇒ reservation-free failure
  shape (extend the existing `RefusingSeek` test's discipline).

### 10.2 Integration tests (new module in the `repair` test root)

Add `tests/repair/repair_staging.rs` as a `#[path]` module of
`tests/repair.rs` (no `Cargo.toml` test-root change; follow
`repair_scan`/`repair_scope` precedent) driving `repair::run` against
the offline mock (`app/test-fixtures` `MockServer`; extend
`MockOpts`/`FixtureSpec` only if a case needs a shape the mock lacks —
e.g. a local build at an older tag with whole-file identities, which
`FixtureSpec` should already express; assert download sets via
`mock.chunk_hits()`):

Staging:
1. `--stage-only` on a damaged install fetches exactly the distinct
   missing blobs (chunk_hits set equality), writes no game file
   (tree hash unchanged), bumps no config, leaves no `predownload=`,
   exit 0; second run fetches 0 (all `Present`).
2. `--stage-only --dry-run`: store dir not created, 0 chunk hits.
   `--stage-only --print-plan`: PLAN carries staged keys, exit 0,
   store not created.
3. Repair with pre-seeded store (stage run 1, then corrupt file, run 2
   repair with `--staging-dir`): 0 chunk hits for staged chunks,
   network hits only for unstaged; SUMMARY `staged_hits/staged_bytes`
   exact; `download_bytes` excludes staged.
4. Corrupt one stored blob between runs ⇒ run 2 unlinks it, falls back
   to network for that chunk, file verifies, blob re-staged only on a
   later `--stage-only` (consume fallback does not repopulate — §6
   step 5 is explicit; pin it).
5. Pre-stage population: repair run with empty store populates it
   (run 3 then hits 0); a blob whose origin 500s during pre-stage still
   repairs via network fallback… (origin healthy for the unit window:
   scripted reply order) — pin best-effort + exit 0.
6. Ceilings: `--stage-only --max-download-bytes < Σmissing` ⇒ exit 5,
   nothing fetched (pre-flight), store legitimately absent/empty-bound;
   repair estimate with all blobs staged + `--max-download-bytes 0`
   passes pre-flight.
7. Refusals: staging == game-path, staging inside game, game inside
   staging ⇒ exit 1, no network beyond metadata already fetched in plan
   order (assert error text names `--staging-dir`); foreign dir ⇒ 1;
   marker `format:2` ⇒ 1 and marker file untouched; held store lock ⇒
   3; `--stage-only` without `--staging-dir` ⇒ 1.
8. `--check-only --staging-dir` on a nonexistent store path: creates
   nothing, still verifies (exit per damage), SUMMARY staged keys 0.
9. Purge safety: purge-after repair run never deletes the (outside)
   store; pin via tree listing. (In-game store is refused in case 7,
   which is the actual protection.)

Update (same module or `tests/repair/repair_update.rs`):
10. Two-version fixture (old tag manifest ≠ new): unchanged file with
    **corrupt on-disk bytes** passes `--update` exit 0, config bumped,
    0 chunk hits for it, `trusted=1 trusted_bytes=<size>`; same tree
    under `--check-only` ⇒ exit 4; under plain repair ⇒ repaired.
11. Changed file is repaired through the normal writer (inplace and
    temp modes, one case each); trusted file under `--repair-mode discard`
    is not deleted (§8.3).
12. Degradation: local build `-202` (mock omits old tag) ⇒ full repair,
    `trusted=0`, `local_manifest=unavailable`, exit 0.
13. `--scan --update`: scan reads only changed files
    (`scan_bytes` exact), estimates exact.
14. Deletes: file deleted upstream between tags with a local-tag
    delete entry ⇒ removed by `--update`, survives a repair run whose
    union-all sweep… (pin the *difference*: a delete entry under a
    *different* tag is honoured by repair's union-all (§8.5 today) and
    ignored by `--update`); old-only path (in old manifest, absent in
    new, no delete entry) removed by `--update`.
15. `--update --print-plan` exit 0 with trusted SUMMARY keys;
    `--update --check-only` ⇒ exit 1 (clap); hand-built recorded
    fingerprint with both bits ⇒ usage (unit-level in `identity.rs`).

Fast-resume (`tests/fast_resume.rs` additions):
16. `--fast-resume --update` round-trip; dropping `--update` ⇒ exit 1
    naming `update_trusted`, record kept. `--resume` restores update.
17. Pre-bump record (revision 1 fixture writes via test-support seam):
    `--fast-resume` discards + fresh; `--resume` ⇒ exit 1. (Use the
    existing version-mismatch fixture patterns.)
18. Trusted file earns no recorder row: after an `--update
    --fast-resume` run, a `--check-only` (no resume flags) still
    reports the corrupt trusted file damaged.

Contracts (`tests/contracts.rs` / `tests/cli_contract.rs`):
19. Help fixture regen; `--stage-only`+`--check-only`,
    `--update`+`--purge-only`, `--stage-only`+`--resume` clap conflicts
    ⇒ exit 1; `--staging-dir "  "` ⇒ 1; `--predownload` without
    `--stage-only` ⇒ 1, `--predownload --stage-only` without
    `--staging-dir` ⇒ 1.

Predownload target (D1, §2.6 — mock branch with distinct `main` and
`pre_download` packages/builds/chunk-url-prefixes):
20. `--predownload` with `pre_download=null` in the mock branch ⇒
    exit **2**, error names the null package, zero chunk hits, zero
    store creation. (The mock's `getBuild` journal shows no
    predownload-package fetch was attempted past `getGameBranches`.)
21. Behind-live allowed: local tag `< main.tag < pre_download.tag` ⇒
    `--predownload --stage-only` succeeds, staging exactly the
    predownload build's missing blobs (chunk hits only under the
    predownload `url_prefix`; main build's unique blobs untouched),
    warning log line present naming all three tags. At-live
    (`local == main.tag`) ⇒ no such warning. Local reuse follows the
    target package: local manifests served only under
    `getBuild(pre_download_pkg, tag=local)` still shrink the stage set.
22. Default target unchanged: `--stage-only` without `--predownload`
    on the same two-package mock stages the `main` build only, and a
    repair run's pre-stage pass never follows a predownload target
    (selector refused outside stage-only, case 19).

Existing suites must pass unmodified except: help fixture, snapshot/
golden lines that legitimately gain keys *when flagged* (none unflagged),
`Fingerprint`/`ctx_default` literal updates, wire literal bytes.

## 11. Documentation tasks (same commits as code)

- `README.md`: flags table rows for `--staging-dir`, `--stage-only`,
  `--predownload`, `--update` (index only — `--help` owns spellings);
  new short sections or subsections: “Staging” (layout, stage-only vs
  consume, stage target `main` vs `--predownload` incl. the behind-live
  warning, outside-game rule, no `predownload=`) and “Update” framed
  as the operation of §8.0 (reference machine-contracts; state the
  corrupt-trusted-file/config-bump risk in the manual itself, not only
  by pointer). Remove/adjust the v1-gap sentence “no predownload”
  in *Write modes* (chunk-repair only…) to name the new surface.
- `docs/girpr/machine-contracts.md`: new sections — *Staging store*
  (layout, validation/exit matrix D5, lock order, read-only purity,
  ceiling semantics §4.3, key definitions §9, stage-target resolution
  §2.6 incl. exit-2 null package and behind-live warning) and *Update
  operation* (the §8.0 guarantee table, identity rule §8.3,
  degradation §8.6, tag-keyed deletes §8.5). Conditional-keys
  paragraph gains the four keys.
- `docs/girpr/fast-resume.md`: fingerprint field list + `update_trusted`,
  `CONFIG_REVISION = 2` rationale, recorder exclusion (§8.4), lifecycle
  row for revision mismatch already generic — verify wording.
- `docs/girpr/development.md`: entry-point rows for `app/staging/`,
  `src/repair/staging_exec.rs`, `decode_staged_chunk` home, sink seam;
  test-root rows for the new module(s).
- `docs/girpr/repair-flow.md`: stage-only branch in the execute-half
  diagram; pre-stage pass position; update trust filter in the
  plan-half diagram (derived visual flow — keep it an index, not a contract).
- `docs/girpr/scope-limitations.md`: ceiling section gains the stage
  pre-flight figure (§4.3) — check whether it restates estimate rules.
- `docs/girpr/rust-implementation.md` / `repair-chunk-spec.md`: only if
  their algorithm statements change — `--update` is a plan filter, the
  chunk algorithm itself is unchanged; add pointer sentences, do not
  fork the spec. `repair-findings-and-verdict.md` unchanged (evidence).
- Code comments naming this plan/findings: point at the living docs
  above, never at this TEMP file (it will be gone).

Suggested commit sequence (each builds; gates at the end, nextest per
commit where cheap):

1. `staging: add content-addressed blob store leaf` (§2 crate only).
2. `fetch: compressed tap + staged decode helper` (§5.4, §6.1).
3. `cli: --staging-dir/--stage-only/--predownload/--update surface + fingerprint` (§3, §8.1; behaviour inert, help fixture landed) plus stage-target resolution plumbing (§2.6 — `Meta` fields + effective accessors, still inert until commit 4 consumes them).
4. `staging: stage executor, pre-stage pass, consume seam, estimates, keys` (§4–§6, §9, §2.6 consumption) — the bulk.
5. `update: trust filter, old identities, tag-keyed deletes` (§8.2–8.6).
6. `docs+tests: contracts, manual, integration coverage` (§10–§11 leftovers).
7. Final ( §12): findings rewrite + this plan's deletion.

## 12. Completion protocol — findings rewrite, Phase 3 seed, self-deletion

Execute **only after** §10's full gate passes on the finished
implementation. One final commit (docs-only), in this order:

1. **Rewrite `docs/girpr/TEMP-update-predownload-findings.md` in place**
   into the post-implementation record. Keep the path; replace the
   header/status (no longer “FINDINGS ONLY, NOT A PLAN”; no longer
   “DELETE WHEN THE REAL DESIGN DOC LANDS”) with: title
   “Update / predownload — Phases 1–2 implementation record; Phase 3 seed”,
   implemented commit range, and a statement that Phase 3 remains
   deferred. Body, in order:
   a. **What shipped** — flags/exits/keys/layout/trust semantics as
      implemented (pointer-first: `machine-contracts.md` owns the
      contract; this record states history and rationale, not a second
      contract copy — `docs/README.md` one-owner rule).
   b. **Deviations from the findings' recommendations** — explicit
      stage target instead of main-only-or-both undecided (D1:
      `--predownload` selects the `pre_download` package in stage-only
      runs, behind-live allowed with warning; `pre_download` was still
      null at plan time — re-probe at implementation and record the
      date/result; live-shape validation of the predownload plumbing
      stays an open item until the branch appears, e), `--stage-only`
      + pre-stage population instead of tap-population during repair
      downloads (§5.3–5.4), fingerprinted `--update` as an operation
      (§8.0–8.1), key spellings (§9). Anything the implementation
      changed for a reason discovered in code goes here with the reason.
   c. **Measured results carried over** — findings §1 table verbatim
      (one pair, 7.1.0→7.2.0; patch wire 37% of chunk wire), marked as
      pre-implementation measurement.
   d. **Phase 3 revival sketch** (the findings §2/Q2–Q5 + §6 residue,
      updated against shipped seams — write it as “how Phase 3 lands
      *after* Phases 1–2”, concretely):
      - *Executor home*: a patch path beside the sink seam — new
        `src/repair/file/patch.rs` (or executor module) consuming
        `SophonPatchManifest.patches` entries; per-file method selection
        (patch only when it beats chunk-diff for that file **and** the
        source verifies **and** temp space fits the plan estimate;
        chunk fallback on any patch failure, Collapse-style downgrade).
      - *Target choice (already shipped)*: `StageTarget` (§2.6) selects
        the package — `main` for update/repair, either package for a
        stage-only run. Phase 3 inherits it unchanged: within the
        selected package, patch build iff `local ∈ target.diff_tags`,
        else chunk latest + local-under-target (the same choice as
        `main` today, per findings Q2/Q3). `--update` + patch mode
        would target `main` (the predownload selector stays
        stage-only-scoped; a future `--update --predownload` spelling
        is a new decision, not an extension).
      - *Manifest plumbing to add then*: `ManifestUrl` in
        `app/fetch/src/hyp.rs` must learn `compression`/`encryption`
        (dropped today) and the SF20-vs-HDIFF13 gate; a
        `fetch_patch_manifests` sibling of `fetch_patch_deletes`
        returning decoded `SophonPatchManifest`s (entry caps already in
        `sophon::stream`); the `DOWNLOAD_MODE_LDIFF` refusal in
        `metadata::fetch` relaxes **only** for an explicit patch mode.
      - *Applier*: pure-Rust HDIFF13 first (findings Q4 ranking stands:
        raw sections today ⇒ no decompressor required; zstd sections
        are future-proofing; upstream test vectors required), vendored
        C only if a capture shows SF20/non-zstd sections.
      - *Staging interaction*: bundles are staged whole first (staging
        store gains a second blob kind or stays chunk-only — decide
        then; `Range` per slice is a space optimisation, measured waste
        1.000); the consume seam in `sink.rs` is where chunk fallback
        plugs in, not where patching happens.
      - *Ordering*: stage → commit (publish) → delete (server deletes
        for the from-tag + inferred renames minus targets, sequential
        last) — findings Q5; zero renames measured on 7.1→7.2, so
        rename machinery stays out until a second pair shows chains.
      - *Captures still needed*: live `pre_download` validation
        (findings §7 method, ~15 min metadata-only) when the branch
        appears — Phase 1 ships the plumbing against mock packages
        only, so the first real branch is a validation event, not an
        implementation event; gircap patch-body capture extension only
        if Phase 3 proceeds.
   e. **Open items** — carry forward findings §9 items not closed by
      implementation (pre_download capture; second version pair;
      `compression=1`/SF20 sighting procedure).
2. **Index the rewritten file**: add a row to `docs/README.md` (girpr
   developer documents, “—” lookup group) so the now-living record
   resolves from the index; update any inbound anchors this move
   creates (none expected — path unchanged).
3. **Delete this plan**: `git rm docs/girpr/TEMP-update-predownload-plan.md`.
   Verify with a tree-wide search that no document, comment, or manifest
   still references `TEMP-update-predownload-plan` (code must never have
   cited it — §11), and that `TEMP-update-predownload-findings.md`
   references in surviving docs point at headings that still exist
   after the rewrite (retitle carefully or update the anchors in the
   same commit).
4. **Final verification**: full gate (§10 commands) on the tree with
   both files in their final state; `git status` shows only the
   intended docs diff; commit as e.g.
   `docs: rewrite update/predownload findings as implementation record; delete temporary plan`.

After this commit, Phases 1–2 are done. Phase 3 starts from the
rewritten findings §d above — not from this plan.
