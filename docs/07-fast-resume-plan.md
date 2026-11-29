# Fast Resume — implementation plan for `girpr`

**Status: plan, not shipped. Revision 1 — the three earlier open decisions
(D1–D3) are now settled in §13.** This is a standalone design document, not an
amendment to the repair-spec series (`docs/01`–`03`) or the scope-limitation
tier (`docs/04`). It borrows their vocabulary and their non-breaking discipline:
an unflagged run's `PLAN` / `SUMMARY` lines and exit codes stay byte-identical.

The feature records a *patching session* so a later run can skip files whose
bytes were already verified in that session. Two opt-ins are involved:

- **`--fast-resume`** — record the session; reuse a compatible existing record.
- **`--resume`** — resume from the record alone, without re-supplying the
  output-affecting flags.

Everything else is opt-out: an unflagged run discards the record with a warning.
The record is a small **redb database** (the format `girsync` already uses for
its cache), not a human-readable artifact: it holds only the fields needed to
decide reuse, and nothing for diagnosis.

The reference projects have no plan-level checkpoint to copy. Collapse's
`Hi3Helper.Http/Metadata.cs` (`.collapseMeta` sidecar) and Starward's
`GameInstallHelper.cs:511` (`_tmp` + HTTP Range) resume *one download*; the
game's own `config.ini` / `*_persist` markers claim verification to the launcher
but carry no per-file verdict for this tool. `docs/02` §"How the two modes
resume" stays as it is: fast resume is a new, explicitly opt-in layer above
those byte-level mechanisms, not a replacement.

---

## 1. Goal and invariants

A session record must let a later run avoid **re-reading and re-hashing** files
that the recorded session proved correct against a specific target.

1. **Opt-in only.** No record is written or read unless `--fast-resume` or
   `--resume` was given.
2. **Unflagged runs are self-cleaning.** A successful invocation with neither
   flag deletes an existing record and warns on stderr. The run is otherwise
   unchanged.
3. **Fingerprint, not guessing.** A record is reused only when the current
   output-affecting configuration matches it *exactly*. Environmental settings
   are neither recorded nor compared.
4. **A file is the atom.** There is no chunk-level resume here; the existing
   `_tmp`-length resume (`docs/02`) and in-place re-scan remain the byte-level
   story.
5. **A cheap stat guards every skip.** A verified row is trusted on resume only
   while its size **and** mtime still match. A same-size, same-mtime content
   change is not detected; that residual is documented and mirrors the
   repository's existing stat cache (`tools/sync`) and reuse guard
   (`src/repair/file/mod.rs:177`). It is no longer blanket undefined behavior.
6. **A failed/aborted run leaves a usable partial record.** Only files that
   actually passed their gate are recorded; a fatal error leaves the record
   untouched.
7. **No new exit code.** Usage/config problems are exit `1`, record write
   failure is exit `3`, matching `--plan-out` (`src/repair/mod.rs:1090`).

## 2. The three modes

| Invocation | Reads record? | Writes/updates record? | Config source | API source |
|---|---|---|---|---|
| plain run | no — discards it with a warning | no | CLI flags | live |
| `--fast-resume` | yes, if compatible | yes | CLI flags; must match the record | live, compared to recorded identity |
| `--resume` | yes, required | yes | the record | live, compared to recorded identity |

`--fast-resume` composes with every existing flag (it is a *recorder* mode).
`--resume` is **exclusive among output-affecting flags**: combining it with any
flag that can change the plan, bytes, version claim, or exit code is a usage
error (exit `1`). Environmental flags — `--game-path`, `--jobs` /
`--io-threads`, `--chunk-window`, `--hyp-base` / `--sophon-base`, `--output`,
and the four log flags — remain settable with `--resume` and are never a
rejection reason. They are operational inputs, not fingerprint inputs.

`--biz` is output-affecting, so under `--resume` it must come from the record:
`Args::biz` becomes `Option<Biz>` with `#[arg(required_unless_present = "resume")]`,
exactly the pattern the shared CLI layer already supports. `--game-path` stays
required (it locates the install and therefore the record). `--resume` itself
is a plain `bool`: girpr has no `ArgGroup` precedent, and a plain flag keeps
clap's `ValueSource` semantics out of the decision (the same reason
`tools/sync/src/cli.rs:231` gives for its `Option` flags).

`--fast-resume` and `--resume` conflict with each other.

Both opt-ins still query the live APIs exactly as an unflagged run does. The
record does **not** contain API responses (§5); it contains only the identity
values needed to notice that the target changed. `--resume` reuses the
*configuration* and the *verified set*, not bytes fetched earlier.

## 3. The state database

### 3.1 Location and name

`<game-dir>/girpr_fast_resume.redb` — inside the install, with an ordinary file
extension. The name is not shaped to match any existing game keep pattern: the
`*_persist` rule has no meaning for this file. Instead, the exact root-relative
name is added to `keep_set()` in `src/repair/purge.rs:410`, alongside
`config.ini`, `girpr.lock` and `pkg_version`, which are already the tool's own
root artifacts. That is a dedicated, explicit keep rule for a tool-owned file;
nothing in `is_verification_state_file` changes.

The name lives in one constant (`STATE_FILE`) in the new `app/fast-resume`
leaf, re-exported for the purge keep set, so the writer and the keep rule cannot
drift. The install path is implicit in the location and is never recorded.

### 3.2 Format

`redb` (`redb = "=5.0.0"` in the workspace) with `postcard` values, following
`tools/sync/cache/` closely: that crate already owns a redb cache, its wire
codec, a schema-version gate and a transaction-based write handle
(`girsync-cache`: `schema.rs`, `wire.rs`, `db/`, `write.rs`, `open.rs`).

The record is binary and is **not** intended to be read or edited by a person.
It carries no diagnostic output, no log text, and no fields that exist only to
explain a previous run. The database schema definition, not a JSON document,
is the source of truth for what is stored.

```text
meta table:  key &str -> postcard value          # one row per independently updatable field
  "schema"          u32                          # STATE_VERSION, rejects an unknown layout
  "config_revision" u32                          # CONFIG_REVISION (D2)
  "fingerprint"     Fingerprint                  # §4
  "target"          TargetIdentity               # §5
  "session_end"     i64                          # coarse-tick mtime guard (§6), not a log

files table: key &str (/ separated rel) -> postcard VerifiedRec
  [u8 fmt][VerifiedRec { size: u64, mtime_ns: i64 }]   # nothing else
```

Two tables are created at open so a fresh database has a predictable shape,
the same way girsync creates both `entries` and `meta` (`tools/sync/cache/src/lib.rs:65`).
There are two independent gates, also as in girsync: `STATE_VERSION` for the
database (`CACHE_VERSION`, `tools/sync/cache/src/schema.rs:17`) and a leading
per-row `fmt` byte (`FMT_V2`, `tools/sync/cache/src/wire.rs:28`) for the
positional `postcard` layout. Either one unknown is refused cleanly rather than
decoded under the wrong shape; the wire codec rejects truncation and trailing
bytes and pins one literal-byte golden test.

### 3.3 Updates

Every field is its own row, so a change to one field never rewrites the whole
record and there is no partial-JSON risk. Writes go through one batched
`StateWrite` handle modelled on girsync's `CacheWrite`
(`tools/sync/cache/src/write.rs:178`): ops/bytes/interval thresholds
(`:26–36`), `Durability::Immediate` for production (`:71`), read-your-own-writes
inside the batch, and a flush before `execute_phase` returns while the install
lock is held. A crash between a file's gate and the commit loses a row — one
extra verification next time — and can never record an unverified file. Reads
use one short `ReadTransaction` for the whole stat-validation pass, as girsync's
`EntriesSnapshot` does (`cachedb.rs:173`). Discard closes the database handle
and then removes the file (`session::discard`), so no handle outlives the file.

`run()` opens/validates the database *before* the install lock is taken, so
those opens use a fail-fast `<state>-lock` sidecar like girsync's `TryLock`
(`tools/sync/cache/src/lock.rs:29–73`), not a lock on the database file itself —
redb 4.3+ takes a blocking byte-range lock on Windows. The sidecar gets its own
exact `keep_set()` entry alongside the database. girpr's single-writer lock
still guards the install and the batched commit (§8).

## 4. Fingerprint — recorded and compared

`Fingerprint` is built from `RunCtx` in one function in the leaf crate. It is a
destructured struct encoded as one `meta` row, never a hash string: a rejection
must be able to name the field that differed.

**Recorded and compared (output-affecting):**

| Field | Why it changes output |
|---|---|
| `biz` | selects endpoints and manifests |
| `audio`, `audio_explicit` | selects manifests, writes the scan file, changes the scope guard |
| `path_scope` (`include` / `exclude`, compiled canonical form) | decides which paths exist at all |
| `limits` (`max_files`, `max_delete_bytes`, `max_download_bytes`, `max_write_bytes`, `max_verified_download_bytes`, `max_verified_write_bytes`) | changes refusals, stops, and which files get repaired |
| `repair_mode`, `repair_mode_explicit` | changes write direction and conditional `SUMMARY` keys |
| `max_ram_bytes` | changes the in-place staging direction (same file bytes, different extra disk and `SUMMARY ram_bytes=`) |
| `with_persistent` | adds the dispatcher/persistent plan, markers and a version claim |
| `check_only`, `purge_only`, `dry_run`, `print_plan` | mutually exclusive run shapes with different exits and mutation sets |
| `scan` | changes the verification source under `--check-only` and the reported figures |
| `purge_before`, `purge_after` | changes the mutation set |
| `fail_fast` | changes which files are attempted when one fails |
| `plan_out_requested` | presence of the artifact, not its path |

`persistent_dispatch_override` is a hidden test seam (`src/config.rs:167`).
Production never sets it; if it is set, the fingerprint records a sentinel so a
test cannot silently reuse a production record.

**Not recorded, not compared (environmental):**

`game_dir` (implicit in the record's location), `jobs`, `chunk_window`,
`backoff`, `hyp_base_override`, `sophon_base_override`, `output`,
`plan_out`'s path, and all four log settings (the last four are not even in
`RunCtx` — `src/main.rs:20` reads them before `into_ctx`). Changing any of these
between sessions never rejects a resume or invalidates a record.

This is the rule docs/04 §8's deferred `--scope-profile` file did not have: a
state file is a *record of a session*, not a hand-maintained second config
surface. The profile idea stays deferred.

## 5. Target identity and a live-version roll

**Only the API-derived values that can invalidate the verified set are
recorded** (D3). No `GameConfig`, `ChunkBuild`, manifest file lists, URL
prefixes, deprecated-file contents or dispatcher payloads are stored. The
`target` row is a compact identity tuple:

`biz`, `branch`, `package_id`, `tag` / `latest`, `ChunkBuild.build_id` and
`tag`, `diff_tags`, `exe_file_name`, `default_download_mode`, cleaned audio
dirs, effective audio set, `ignore` / `blacklist` sets, a content hash of the
deprecated-name list (that response has no version field), the patch-build
`build_id` / `patch_id` / `tag`, and — under `--with-persistent` — the
`DispatchInfo` identity (`game_version` compared by minor version as
`dispatch::check_minor_version` already does, `codename`, the four revision and
hash fields, and `manifest_digests[].expected_md5` / `expected_size` /
`mirror_rel`).

There is no single "API version" scalar: `tag_mismatch`
(`app/fetch/src/hyp.rs:177`) and `check_minor_version` are the two existing
identity checks this generalizes. The on-disk `config.ini` version is
deliberately excluded — it changes *because* patching progresses.

Both `--fast-resume` and `--resume` query the live APIs as usual and compare
the fresh metadata to the recorded target identity. A difference in any
identity field is a *roll*: the recorded verdicts describe different bytes, so
the record is discarded with a warning and the run proceeds normally against
the new target. `--resume` therefore loses its config along with the record on
a roll and must be re-issued as a normal flagged run; that is the cost of not
storing full API responses, and it is accepted by D3.

Only positive evidence invalidates a record. A metadata/network failure, a
ceiling refusal, or an I/O error on the record itself never deletes it.

## 6. Verified records and the stat guard

A `VerifiedRec` is stored only after a whole-file gate passed in *this* session:

- a planned file that was already correct and returned `Repaired::Skipped`
  (`src/repair/file/mod.rs:286`; the gate is `inplace.rs:272` / `temp.rs:115`), and
- a planned file that returned `Repaired::Repaired(..)`, whose final MD5 gate
  passed.

Not recorded: `Repaired::DryRun` and `Repaired::Stopped`, any file with a failed
repair attempt, check-only verdicts (read-only runs never write a record), and
hotfix files whose persistent verification did not pass. Persistent assets
whose own `hotfix_is_intact` / `verify_manifest_bytes` check passed are recorded
like base files, since `--with-persistent` is part of the fingerprint.

Each row holds exactly `size` and `mtime_ns`. girsync uses the same pair as its
one definition of row freshness (`stat_matches` in
`tools/sync/src/effective/entry.rs:161`) and stores nanoseconds via
`mtime_ns_of` (`tools/sync/src/util.rs:476`): `filetime` owns the seconds/nanos
split, including the Windows epoch; the stamp is exact nanoseconds with no
rounding, `0` for unavailable or pre-epoch, saturated at `i64::MAX`. girsync
even exposes a trust configuration for those two fields
(`StatTrust` / `--no-trust-size` / `--no-trust-mtime`,
`tools/sync/src/planner/stat_trust.rs:25`); fast resume deliberately trusts
both and adds no such flag. girpr's reuse guard already reasons about the same fields
(`src/repair/file/mod.rs:177–234`); fast resume follows it:

- On resume, stat every verified rel (blocking pool, `jobs` wide). A missing
  file, a size difference or an mtime difference drops the row in one
  transaction and treats the file as unverified — it is scanned/repaired
  normally.
- A row whose recorded mtime is too close to the recorded `session_end` to
  rule out a same-tick rewrite gets the same conservative treatment as
  `mtime_predates_scan` (`src/repair/file/mod.rs:168`, `COARSE_MTIME_TICK`
  at `:155`): re-read it. This closes the intact-verdict gap on FAT/exFAT and
  similar coarse stores.
- The residual remains what `reusable_verdict` documents (`:194–234`): a store
  that never advances mtime, a tick coarser than two seconds, or a writer that
  backdates mtime can still hide a same-size change. No hash is taken just to
  re-check a verified row; that would defeat the feature.

On reuse, the surviving `rel` set is applied as a filter to the plan **before**
the scan and the repair loop. The full plan is retained for `SUMMARY total`,
purge keep-sets, and plan publishing; a **new** `RepairPlan::filter` in
`app/repair-plan` produces the view fed to `scan::scan_plan` and
`file::repair_all`, and verified files are counted as `files_skipped` without
being read. `download_bytes`, `write_bytes` and `scan_bytes` simply fall, and
`files_skipped` rises.

## 7. Lifecycle — what happens on every later run

| Event | Action |
|---|---|
| Neither flag, record exists | Delete it, warn on stderr that a resume record was discarded; otherwise unchanged. Warning is a `tracing::warn!`, not a `SUMMARY` key, so the unflagged line stays byte-identical. |
| Neither flag, no record | Nothing. |
| `--fast-resume`, no record | Fresh run; write a record before `execute_phase` returns (under the lock). |
| `--fast-resume`, record compatible | Load verified set, apply the stat guard, skip survivors, update rows. |
| `--fast-resume`, config mismatch | Reject with exit `1`, name the differing fields, **keep** the record. |
| `--fast-resume`, `STATE_VERSION` / `CONFIG_REVISION` mismatch | Delete with a warning; fresh run. |
| `--fast-resume`, live target identity rolled | Delete with a warning; fresh run against the new target. |
| `--resume`, valid record | Use recorded config; still query live APIs; apply the target comparison and stat guard; skip survivors. |
| `--resume`, live target identity rolled | Delete with a warning; fresh run with CLI flags now required. |
| `--resume`, missing / corrupt / incompatible record | Exit `1` with the reason; keep a corrupt file for inspection. |
| Verified row's size or mtime changed | Remove that row in a transaction; file is no longer skipped. |
| Record write / commit fails | Exit `3`, report the path; the install is already patched, so this is not a metadata error. |
| Fatal `Err(RunFailure)` | Leave the record untouched. |
| Exit `3` from per-file failures, or exit `5` from a limit | Keep the partial verified rows, so a later resume can finish the remaining files. |
| `--check-only` / `--dry-run` / `--print-plan` | Never write a record. Unflagged read-only runs still apply the "neither flag" discard rule. |

Deletion and validation happen in `run()` (`src/repair/mod.rs:104`) *after*
argument parsing/validation succeeded and before `plan_phase`, so a bad CLI
invocation cannot destroy evidence. The "warn and discard" path is best-effort:
a failed delete is a warning, never a run failure. The **write** path stays
inside `execute_phase` so the single-writer lock covers it.

## 8. Module layout and phase integration

The pure rules and the storage codec live in an acyclic leaf, as the repo's
other pure decisions do; the facade owns the phase hooks.

```text
app/fast-resume/            # new workspace member: redb, postcard, path-clean only
  src/lib.rs                # STATE_FILE, StateDb API, public types
  src/schema.rs             # STATE_VERSION, CONFIG_REVISION, Fingerprint,
                            # TargetIdentity, VerifiedRec
  src/wire.rs               # postcard row codec + version marker (girsync-cache shape)
  src/db.rs                 # META_TBL / FILES_TBL definitions, open/create, read txn
  src/write.rs              # per-field write transactions and commit policy
src/repair/session.rs       # new: state path, load/validate/discard, stat guard,
                            # warnings, and a SessionRecorder for successful files
src/cli.rs                  # --fast-resume, --resume, conditional --biz; into_ctx branch
src/config.rs               # RunCtx.fast_resume, RunCtx.resume
src/lib.rs                  # test_support::ctx_default literal (currently 25 fields)
src/repair/mod.rs           # run(): prepare/discard only; execute_phase stores
                            # under the lock; fetch_and_report: identity comparison
src/repair/scan.rs          # filtered plan for the scan
src/repair/file/mod.rs      # RepairInputs gains the recorder; fold verified rels
app/repair-plan/src/plan.rs # RepairPlan::filter (keeps the full plan intact)
src/repair/purge.rs         # add STATE_FILE + lock sidecar to keep_set();
                            # no *_persist change
tests/fast_resume.rs        # new [[test]] root in Cargo.toml
README.md                   # flag table, opt-in contract, conditional SUMMARY keys, doc map
```

`RunCtx` gains two booleans and `Args::into_ctx` branches once at the top: when
`resume` is set, open the database, load the `fingerprint` / `config_revision`
rows, validate, and build `RunCtx` from the recorded fingerprint before any of
the normal validation. A resumed run still goes through `parse_audio_selection`,
`PathScope::new`, `Limits` and `BackoffPolicy::real()` — "nothing downstream
re-parses user input" (`src/config.rs:4`) stays true. A `SessionRecorder`
(`Arc<Mutex<..>>`) carried in `PlanPhase` and `RepairInputs` collects `rel`
values from successful file tasks. **The store must happen inside
`execute_phase`, before each of its returns** — the single-writer lock is a
local `_lock` (`src/repair/mod.rs:1130`) dropped when `execute_phase` returns,
so storing from `run()` afterwards would be unprotected against a concurrent
run. Success, exit `3` and exit `5` returns all persist; only a fatal
`Err(RunFailure)` skips the write. `run()` retains only the prepare/discard
half, which must stay before `plan_phase`.

## 9. User-facing contract

New rows in README's flag table:

| Flag | Default | Meaning |
|---|---|---|
| `--fast-resume` | off | Record a session in `<game-dir>/girpr_fast_resume.redb`; reuse it if the output-affecting config and target identity still match, and if each verified file's size and mtime are unchanged. A later unflagged run deletes the record with a warning. |
| `--resume` | off | Resume from the recorded config. Exclusive with all output-affecting flags; environmental flags are allowed and never cause rejection. A live API roll still discards the record. Missing/incompatible record is a usage error (exit `1`). |

Flag-only `SUMMARY` keys (appended through `apply_run_flags`, `src/repair/mod.rs:1613`,
so unflagged lines do not grow): `resume_state=written|reused|updated|discarded`
and `resume_skipped=<N>`. No key is emitted for the unflagged discard warning;
that warning lives on stderr and in the log.

`REPORT` is unchanged: both opt-ins query the live APIs and emit the same
provenance fields in the same order (`app/report/src/emit.rs:175`).

## 10. Errors and exit codes

| Situation | Class | Site |
|---|---|---|
| `--resume` with an incompatible flag | `Usage` (1) | clap (`conflicts_with_all`) |
| Missing/corrupt/unsupported-schema record under `--resume` | `Usage` (1) | `Args::into_ctx` / `session::load` |
| Config mismatch under `--fast-resume` | `Usage` (1) | `session::prepare` |
| Record write / commit failure | `Write` (3) | `session::store`, `RunFailure::write` |
| Record delete failure | warning only | `session::discard` |

No `RunExit` variant is added: that would touch `config.rs`, the macro list in
`src/main.rs:216`, `README.md` and `docs/04` §5 for no new information.

## 11. Testing

All scratch trees stay under `<temp>/girpr-test/` (README's test rule); the
offline mock and `app/test-fixtures` carry the API replay.

1. **Leaf unit tests** — `STATE_VERSION` gate rejects an unknown value;
   `CONFIG_REVISION` mismatch is reported separately; a postcard round-trip of
   every row type, including the version marker; writing one `meta` field leaves
   the others intact; `VerifiedRec` round-trip with exact nanoseconds.
2. **Stat-guard tests** — same size + same mtime → skip; changed size → row
   dropped; changed mtime → row dropped; missing file → row dropped; a recorded
   mtime within `COARSE_MTIME_TICK` of `session_end` → re-read; pre-epoch mtime
   maps to `0` as in girsync.
3. **CLI tests** (`src/cli.rs` tests and `tests/cli_contract.rs`) — defaults,
   `--fast-resume` composability, `--resume` exclusivity against *every*
   output-affecting flag, allowance of every environmental flag, `--help` still
   exit `0`, and clap error mapping stays exit `1`.
4. **Offline integration** (`tests/fast_resume.rs`) against the local mock:
   - first run writes a database; second run with the same config skips verified
     files (`resume_skipped>0`, no reads for them, lower `scan_bytes`);
   - unflagged run deletes the database and warns on stderr, with a byte-identical
     `SUMMARY`;
   - config mismatch under `--fast-resume` exits `1` and keeps the database;
   - `STATE_VERSION` / `CONFIG_REVISION` bump discards and warns;
   - mock changes tag/build between runs → discard + fresh patch under both
     `--fast-resume` and `--resume`;
   - `--resume` needs no config flags but still reaches the live APIs (assert the
     metadata requests happened);
   - exit `3` / exit `5` partial runs leave partial rows that a later `--resume`
     finishes;
   - `--with-persistent` record round-trip and skip;
   - the `.redb` file and its `-lock` sidecar survive `--purge-before` /
     `--purge-after` / `--purge-only`;
   - a second run started while the first holds the single-writer lock refuses
     to run and does not see a partially written record (pins the store-inside-
     the-lock requirement in §8).
5. **Non-breaking gate** — the existing golden `PLAN` / `SUMMARY` lines and
   exit-code tests pass unchanged for unflagged runs, including artifact-bridge
   cases.

## 12. Non-goals and risks

- No record without an opt-in; no default change.
- The database is binary and internal: no human-readable form, no JSON export,
  no diagnostic or log fields.
- No integrity guarantee for a same-size, same-mtime content change (§6's
  residual); no per-file hash re-check on resume.
- No full API snapshot: `--resume` still calls the live APIs, and a roll
  invalidates it.
- No chunk-level or byte-range resume in this layer; no cross-machine state.
- No `--scope-profile` revival (docs/04 §8 stays as written).
- The `.redb` file and its `-lock` sidecar are extra, manifest-unknown files
  inside the install; exact `keep_set()` entries protect them from girpr's own
  purge. There are no backups or snapshots of the record: an unusable database
  is discarded, not archived.

## 13. Decisions settled

The three earlier open decisions are now resolved; no pending maintainer
decision remains.

| id | decision | settled value and consequence |
|---|---|---|
| D1 | Record location and name | **Inside the install, as `girpr_fast_resume.redb`.** It does not resemble any game keep pattern: the `_persist` suffix had no functional meaning here and is dropped. It has a real extension, and a dedicated exact-root entry in `keep_set()` protects it from purge. |
| D2 | Program update vs config revision | **Record a `CONFIG_REVISION`** in the `meta` table. Bump it when a fingerprint field or its meaning changes; a mismatch invalidates the record. An ordinary program update alone does not invalidate it, and no program-version field is stored (the record carries no diagnostic metadata). |
| D3 | API data breadth | **Store only the API-derived identity needed to detect invalidation** (§5), not full responses. The record is a redb database via postcard, not JSON: the schema definition owns the shape, each field is an independently updatable row, and neither user-friendliness nor diagnosis is a goal. `STATE_VERSION` guards the layout; `CONFIG_REVISION` guards the config semantics. |
