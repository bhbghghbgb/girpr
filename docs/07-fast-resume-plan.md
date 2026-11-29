# Fast Resume — implementation plan for `girpr`

**Status: plan, not shipped.** This is a new standalone design document, not an
amendment to the repair-spec series (`docs/01`–`03`) or the scope-limitation
tier (`docs/04`). It borrows their vocabulary and their non-breaking discipline:
an unflagged run's `PLAN` / `SUMMARY` lines and exit codes stay byte-identical.

The feature records a *patching session* so a later run can skip files whose
bytes were already verified in that session. Two opt-ins are involved:

- **`--fast-resume`** — record the session; reuse a compatible existing record.
- **`--resume`** — resume from the record alone, without re-supplying the
  output-affecting flags.

Everything else is opt-out: an unflagged run discards the record with a warning.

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
5. **Changed verified files are undefined behavior.** The user opts in knowing
   that a file modified after it was recorded will not be detected or repaired.
   No mtime/size guard is added: a guard would need a read and defeat the point.
6. **A failed/aborted run leaves a usable partial record.** Only files that
   actually passed their gate are recorded; a fatal error leaves the record
   untouched.
7. **No new exit code.** Usage/config problems are exit `1`, state write failure
   is exit `3`, matching `--plan-out` (`src/repair/mod.rs:1090`).

## 2. The three modes

| Invocation | Reads record? | Writes/updates record? | Config source |
|---|---|---|---|
| plain run | no — discards it with a warning | no | CLI flags |
| `--fast-resume` | yes, if compatible | yes | CLI flags; must match the record |
| `--resume` | yes, required | yes | the record; CLI may still set environmental flags |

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
is a plain `bool`, not a path: girpr has no `ArgGroup` precedent, and a plain
flag keeps clap's `ValueSource` semantics out of the decision (the same reason
`tools/sync/src/cli.rs:231` gives for its `Option` flags).

`--fast-resume` and `--resume` conflict with each other.

## 3. The state file

### 3.1 Location

Default: `<game-dir>/girpr_resume_persist` (JSON content, no extension — the
name must end in `_persist`). The `_persist` suffix is already a purge keep
category (`src/repair/purge.rs:560` `is_verification_state_file`), so
`--purge-before`, `--purge-after` and `--purge-only` cannot delete it, and
`--plan-out`'s "written inside the install gets purged" caveat (README line 470)
does not apply. The install path is therefore *implicit* and never needs to be
recorded — which is what makes "game dir is environmental" coherent.

The path is resolved once in the new `src/repair/session.rs` and passed as a
`PathBuf`; no other module spells the name. Writes go through the shared
atomic publisher (`app/util-path::write_atomic`) so a crash cannot leave a
half-JSON record. A record that fails to parse is treated as unusable evidence,
never silently restarted.

### 3.2 Schema

JSON, like `--plan-out`, so the record is inspectable. Top-level shape:

```text
ResumeState {
  schema: { state_version: u32, config_revision: u32, program_version: String },
  fingerprint: Fingerprint,          // §4 — output-affecting config only
  target: TargetSnapshot,            // §5 — API results for the exact target
  verified: [VerifiedFile],          // §6 — successful verdicts
}
VerifiedFile  { rel: String, size: u64, md5: String, build_id: String }
```

`state_version` changes when the on-disk shape changes. `config_revision`
changes when a fingerprint field is added, removed, renamed, or changes
meaning. Both are constants in the new leaf crate; both are checked before any
record is trusted. `program_version` is `env!("CARGO_PKG_VERSION")` — the
binary has no version constant today (unlike `tools/capture/src/lib.rs:91`).

All unknown JSON fields are ignored on read (serde default), so a minor
producer addition does not strand a consumer that understands the old shape.
No game-install paths are stored as absolute paths; every `rel` is the `/`
separated key the plan already uses (`girpr_util_path::path_key` folding on
Windows), so the record is not portable across machines by design.

## 4. Fingerprint — recorded and compared

`Fingerprint` is built from `RunCtx` in one function in the leaf crate. It is a
destructured struct, never a hash string: a rejection must be able to name the
field that differed.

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

## 5. API results and a live-version roll

The record stores two things about the target, because "the live API rolled"
and "resume must still work" are both requirements:

1. **Target identity** — the values a fresh run can compare against:
   `biz`, `branch`, `package_id`, `tag` / `latest`, `ChunkBuild.build_id` and
   `tag`, `diff_tags`, `exe_file_name`, `default_download_mode`, cleaned audio
   dirs, effective audio set, `ignore` / `blacklist` sets, a content hash of the
   deprecated-name list (that response has no version field), the patch-build
   `build_id` / `patch_id` / `tag`, and — under `--with-persistent` — the
   `DispatchInfo` identity (`game_version` compared by minor version as
   `dispatch::check_minor_version` already does, `codename`, the four revision
   and hash fields, and `manifest_digests[].expected_md5` / `expected_size` /
   `mirror_rel`). These are the fields already published in `REPORT`
   (`app/report/src/emit.rs:144` `ReportProvenance`) plus the local reads from
   `metadata::fetch`. There is no single "API version" scalar: `tag_mismatch`
   (`app/fetch/src/hyp.rs:177`) and `check_minor_version` are the two existing
   identity checks this generalizes.
2. **API snapshot** — enough bytes to rebuild the plan without a live call:
   the `GameConfig` / `GameBranchPackage` / `ChunkBuild` values, the fetched
   per-manifest file lists (`Vec<(String, Vec<SophonChunkFile>)>` — the exact
   value `fetch_plan_network` returns at `src/repair/mod.rs:385`), each
   manifest's `url_prefix`, the deprecated list, the patch-build delete list,
   and the dispatcher manifests / `PersistentState` inputs. Those URL prefixes
   live in the response bodies, so a base-URL override cannot supply them later
   (README lines 479–481). A `ScanReport` is never persisted: its
   `plan_fingerprint` uses `DefaultHasher` and is explicitly process-local
   (`src/repair/scan.rs:61`).

**`--fast-resume` calls the live API as usual** and compares the fresh metadata
to the recorded target identity. A difference in any identity field is a
*roll*: the recorded verdicts describe different bytes, so the record is
discarded with a warning and the run proceeds normally against the new target.
The on-disk `config.ini` version is deliberately **not** part of this
comparison — it changes *because* patching progresses.

**`--resume` does not call the live API at all.** It rebuilds `Meta` and the
plan inputs from the API snapshot (`HypClient` is still constructed, but only
as the transport for chunk fetches; `metadata::fetch`, `fetch_latest`,
`local_reuse_map`, `fetch_deprecated` / `fetch_patch_deletes` and the dispatcher
query are skipped).
A live roll is therefore invisible to it and does not invalidate the record:
it resumes patching the recorded target, which is the reason the API results
are persisted.

Only positive evidence invalidates a record. A metadata/network failure, a
ceiling refusal, or an I/O error on the record itself never deletes it.

## 6. Verified-file set and skip semantics

A `VerifiedFile` is added only after a whole-file gate passed in *this*
session:

- a planned file that was already correct and returned `Repaired::Skipped`
  (`src/repair/file/mod.rs:286`; the gate is `inplace.rs:272` / `temp.rs:115`), and
- a planned file that returned `Repaired::Repaired(..)`, whose final MD5 gate
  passed.

Not recorded: `Repaired::DryRun` and `Repaired::Stopped` (a runtime hard stop
leaves `_tmp` prefixes in place, and the file was not proven), any file with a
failed repair attempt, check-only verdicts (read-only runs never write a
record), and hotfix files whose persistent verification did not pass. Persistent
assets whose own `hotfix_is_intact` / `verify_manifest_bytes` check passed are
recorded with their build id, since `--with-persistent` is part of the
fingerprint.

On reuse, the verified `rel` set is applied as a filter to the plan **before**
the scan and the repair loop. The full plan is retained for `SUMMARY total`,
purge keep-sets, and plan publishing; a **new** `RepairPlan::filter` in
`app/repair-plan` produces the view fed to `scan::scan_plan` and
`file::repair_all`, and verified
files are counted as `files_skipped` without being read. No new counter is
needed for the install's bytes: `download_bytes`, `write_bytes` and `scan_bytes`
simply fall, and `files_skipped` rises.

A `VerifiedFile` carries `size`, `md5` and `build_id` as evidence of *what* was
verified. These are recorded for audit and for a future compatibility check;
they are **not** re-checked on resume, per invariant 5.

## 7. Lifecycle — what happens on every later run

| Event | Action |
|---|---|
| Neither flag, record exists | Delete it, warn on stderr that a resume record was discarded; otherwise unchanged. Warning is a `tracing::warn!`, not a `SUMMARY` key, so the unflagged line stays byte-identical. |
| Neither flag, no record | Nothing. |
| `--fast-resume`, no record | Fresh run; write a record before `execute_phase` returns (under the lock). |
| `--fast-resume`, record compatible | Load verified set; skip those files; update the record. |
| `--fast-resume`, config mismatch | Reject with exit `1`, name the differing fields, **keep** the record. |
| `--fast-resume`, `state_version` / `config_revision` mismatch | Delete with a warning; fresh run. |
| `--fast-resume`, program version differs | See decision D2. |
| `--fast-resume`, live target identity rolled | Delete with a warning; fresh run against the new target. |
| `--resume`, valid record | Use recorded config + API snapshot; skip verified files; update the record. |
| `--resume`, missing / corrupt / incompatible record | Exit `1` with the reason; keep a corrupt file for inspection. |
| State write fails | Exit `3`, report the path; the install is already patched, so this is not a metadata error. |
| Fatal `Err(RunFailure)` | Leave the record untouched. |
| Exit `3` from per-file failures, or exit `5` from a limit | Write the partial record (verified subset only), so a later resume can finish the remaining files. |
| `--check-only` / `--dry-run` / `--print-plan` | Never write a record. Unflagged read-only runs still apply the "neither flag" discard rule. |

Deletion and validation happen in `run()` (`src/repair/mod.rs:104`) *after*
argument parsing/validation succeeded and before `plan_phase`, so a bad CLI
invocation cannot destroy evidence. The "warn and discard" path is best-effort:
a failed delete is a warning, never a run failure. The **write** path is the
opposite: it stays inside `execute_phase` so the single-writer lock covers it.

## 8. Module layout and phase integration

The pure rules live in an acyclic leaf, as the repo's other pure decisions do;
the facade owns all I/O.

```text
app/fast-resume/            # new workspace member, pure: serde/serde_json + path-clean only
  src/lib.rs                # ResumeState, Fingerprint, TargetSnapshot, VerifiedFile
  src/fingerprint.rs        # build/compare; field-by-field mismatch reasons
  src/target.rs             # identity comparison (live roll detection)
  src/plan_filter.rs        # pure (rel set, plan) -> kept/dropped indices
  src/version.rs            # STATE_VERSION, CONFIG_REVISION, PROGRAM_VERSION
src/repair/session.rs       # new: state path, load/store/discard, Meta-from-snapshot,
                            # warnings, and a SessionRecorder for successful files
src/cli.rs                  # --fast-resume, --resume, conditional --biz; into_ctx branch
src/config.rs               # RunCtx.fast_resume, RunCtx.resume
src/lib.rs                  # test_support::ctx_default literal (currently 25 fields)
src/repair/mod.rs           # run(): prepare/discard only; execute_phase stores
                            # under the lock; fetch_and_report: snapshot vs live;
                            # fetch_plan_network: snapshot path (four-way
                            # try_join! at line 416)
src/repair/scan.rs          # filtered plan for the scan
src/repair/file/mod.rs      # RepairInputs gains the recorder; fold verified rels
app/repair-plan/src/plan.rs # RepairPlan::filter (keeps the full plan intact)
src/repair/purge.rs         # no change: *_persist already kept by is_verification_state_file
tests/fast_resume.rs        # new [[test]] root in Cargo.toml
README.md                   # flag table, opt-in contract, conditional SUMMARY keys, doc map
```

`RunCtx` gains two booleans and `Args::into_ctx` branches once at the top: when
`resume` is set, load the state, validate schema/fingerprint, and build `RunCtx`
from the recorded fingerprint before any of the normal validation. A resumed
run still goes through `parse_audio_selection`, `PathScope::new`, `Limits` and
`BackoffPolicy::real()` — "nothing downstream re-parses user input"
(`src/config.rs:4`) stays true. A `SessionRecorder` (`Arc<Mutex<..>>`) carried in
`PlanPhase` and `RepairInputs` collects `rel` values from successful file tasks.
**The store must happen inside `execute_phase`, before each of its returns** —
the single-writer lock is a local `_lock` (`src/repair/mod.rs:1130`) dropped when
`execute_phase` returns, so storing from `run()` afterwards would be unprotected
against a concurrent run. Success, exit `3` and exit `5` returns all persist;
only a fatal `Err(RunFailure)` skips the write. `run()` retains only the
prepare/discard half, which must stay before `plan_phase`.

## 9. User-facing contract

New rows in README's flag table:

| Flag | Default | Meaning |
|---|---|---|
| `--fast-resume` | off | Record a session at `<game-dir>/girpr_resume_persist` (JSON, no extension); reuse it if the output-affecting config and target still match. A later unflagged run deletes it with a warning. Changing verified files after a record is undefined behavior. |
| `--resume` | off | Resume from the record alone. Exclusive with all output-affecting flags; environmental flags are allowed and never cause rejection. Missing/incompatible record is a usage error (exit `1`). |

Flag-only `SUMMARY` keys (appended through `apply_run_flags`, `src/repair/mod.rs:1613`,
so unflagged lines do not grow): `resume_state=written|reused|updated|discarded`
and `resume_skipped=<N>`. No key is emitted for the unflagged discard warning;
that warning lives on stderr and in the log.

`REPORT` is unchanged: a `--resume` run emits the provenance from the recorded
snapshot so a parser sees the same field set in the same order.

## 10. Errors and exit codes

| Situation | Class | Site |
|---|---|---|
| `--resume` with an incompatible flag | `Usage` (1) | clap (`conflicts_with_all`) |
| Missing/corrupt/mismatched record under `--resume` | `Usage` (1) | `Args::into_ctx` / `session::load` |
| Config mismatch under `--fast-resume` | `Usage` (1) | `session::prepare` |
| Record write failure | `Write` (3) | `session::store`, `RunFailure::write` |
| Record delete failure | warning only | `session::discard` |

No `RunExit` variant is added: that would touch `config.rs`, the macro list in
`src/main.rs:216`, `README.md` and `docs/04` §5 for no new information.

## 11. Testing

All scratch trees stay under `<temp>/girpr-test/` (README's test rule); the
offline mock and `app/test-fixtures` carry the API replay.

1. **Leaf unit tests** — fingerprint equality field by field (changing each
   output-affecting field changes it; changing each environmental field does
   not); target identity comparison; `state_version` / `config_revision`
   rejection; serde round-trip with an unknown field; plan filter keeps indices
   and counters consistent.
2. **CLI tests** (`src/cli.rs` tests and `tests/cli_contract.rs`) — defaults,
   `--fast-resume` composability, `--resume` exclusivity against *every*
   output-affecting flag, allowance of every environmental flag, `--help` still
   exit `0`, and clap error mapping stays exit `1`.
3. **Offline integration** (`tests/fast_resume.rs`) against the local mock:
   - first run writes a record; second run with the same config skips verified
     files (`resume_skipped>0`, no reads for them, lower `scan_bytes`);
   - unflagged run deletes the record and warns on stderr, with a byte-identical
     `SUMMARY`;
   - config mismatch under `--fast-resume` exits `1` and keeps the record;
   - `state_version` / `config_revision` bump discards and warns;
   - mock changes tag/build between runs → discard + fresh patch;
   - `--resume` after a live roll still completes using recorded API results
     (assert no metadata/manifest requests reached the mock);
   - exit `3` / exit `5` partial runs leave a partial record that a later
     `--resume` finishes;
   - a verified file modified between runs is **not** revalidated (pins the
     documented undefined behavior);
   - read-only modes never write a record;
   - `--with-persistent` record round-trip and skip;
   - a record inside the install survives `--purge-before` / `--purge-after`;
   - a second run started while the first holds the single-writer lock refuses
     to run and does not see a partially written record (pins the store-inside-
     the-lock requirement in §8).
4. **Non-breaking gate** — the existing golden `PLAN` / `SUMMARY` lines and
   exit-code tests pass unchanged for unflagged runs, including artifact-bridge
   cases.

## 12. Non-goals and risks

- No record without an opt-in; no default change.
- No integrity guarantee after a verified file changes (invariant 5).
- No chunk-level or byte-range resume in this layer; no cross-machine state.
- No `--scope-profile` revival (docs/04 §8 stays as written).
- The API snapshot can be large (per-chunk rows for every manifest). It is
  written once per session, atomically, under the opt-in; if that cost proves
  unacceptable, decision D3 is the place to change it.
- A record inside the install is an extra, manifest-unknown file. The existing
  `*_persist` keep rule protects it from girpr's own purge; whether the game
  tolerates it is covered by decision D1.

## 13. Pending maintainer decisions

Only items that cannot be inferred from the brief or the existing code are
listed here. Each has a recommendation so implementation can proceed once it is
confirmed.

| id | decision | recommendation |
|---|---|---|
| D1 | Where the record lives. Inside the install as `girpr_resume_persist` (game dir implicit, already purge-kept) or beside the executable keyed by an install hash (no extra game file, but needs a discovery rule and breaks the "game dir not recorded" simplicity). | Inside the install; the `_persist` keep rule and implicit game dir make it the smaller change. |
| D2 | What "program is updated and has configuration changes" invalidates. Record both `CARGO_PKG_VERSION` and a `config_revision`: invalidate on either mismatch, or only on a `config_revision` change so an unrelated program update keeps the record? | Invalidate on either; a stale record has no value compared with one fresh full verification. |
| D3 | Snapshot breadth. Persist the full decoded manifests and URL prefixes (required for D-free `--resume` across a live roll, at the cost of a large JSON record), or persist target identities only and accept that a roll invalidates even `--resume`? | Full snapshot — the brief asks for API results precisely so a roll does not strand resume. |
