# Fast resume — session record

Fast resume records a *patching session* so a later run can avoid re-reading and
re-hashing whole files that the recorded session already verified against a
specific target. It is an explicitly opt-in layer above the byte-level resume
in the write modes described in the operator manual ([`README.md`](../../README.md), “Write modes and disk use”); the file is the atom
here, and there is no chunk- or byte-range resume in this layer.

**The two opt-ins and the invocation modes.**

| Invocation | Reads record? | Writes/updates record? | Config source | API source |
|---|---|---|---|---|
| plain run | no — discards it with a warning | no | CLI flags | live |
| `--fast-resume` | yes, if compatible | yes | CLI flags; must match the record | live, compared to the recorded identity |
| `--resume` | yes, required | yes | the record | live, compared to the recorded identity |

`--fast-resume` composes with every existing flag — it is a recorder mode.
`--resume` is **exclusive among output-affecting flags**: combining it with any
flag that can change the plan, the bytes, the version claim or the exit code is
a usage error (exit `1`). The environmental flags — `--game-path`, `--jobs` /
`--io-threads`, `--chunk-window`, `--hyp-base` / `--sophon-base`, `--output`
and the four log flags — remain settable with `--resume` and are never a
rejection reason; they are operational inputs, not fingerprint inputs. The two
opt-ins conflict with each other. Both still query the live APIs exactly as an
unflagged run does: the record holds configuration and verified paths, never
API responses or file bytes. `--resume` reuses the *configuration* and the
*verified set*, not bytes fetched earlier.

`--biz` is output-affecting, so under `--resume` it comes from the recorded
fingerprint: `Args::biz` is `Option<Biz>` with
`#[arg(required_unless_present = "resume")]`. `--game-path` stays required
because it locates the install and therefore the record. Recorded values are
still re-parsed through the normal `parse_audio_selection`, `PathScope::new`,
`Limits` and repair-mode validation, so a corrupt record cannot bypass input
validation.

**State file, name and keep rule.** The record is
`<game-dir>/girpr_fast_resume.redb` (`STATE_FILE` in `app/fast-resume/`), an
ordinary root artifact inside the install. It also has an empty sidecar,
`<game-dir>/girpr_fast_resume.redb-lock` (`STATE_LOCK_FILE`), which is tried
non-blockingly before redb is opened so a second writer is refused immediately
instead of waiting on redb's byte-range lock. Both exact root-relative names
are entries in `purge::keep_set()` in `src/repair/purge.rs`, so girpr's
own `--purge-*` passes never delete them. The install
path is implicit in the location and is never recorded. No `*_persist` rule
applies to either file; `is_verification_state_file` is unchanged.

**Schema, storage and version gates.** The record is a `redb` database with
`postcard` values, following `tools/sync/cache/`: the tables created at open
are `meta` (one row per independently updatable field), `files` (one row per
verified path) and `manifests` (one row per subsystem identity). Every value is
`[u8 fmt][postcard row]`, where `fmt` is `FMT_V2`.

```text
meta table:  key &str -> postcard value
  "schema"          u32             # STATE_VERSION, rejects an unknown layout
  "config_revision" u32             # CONFIG_REVISION, rejects stale config semantics
  "fingerprint"     Fingerprint     # the output-affecting configuration
  "target"          TargetIdentity  # the compact whole-record API identity
  "session_end"     i64             # exact-nanosecond end of the recorded session

files table: key &str (/ separated relative path) -> postcard VerifiedRow
  [u8 fmt][VerifiedRow { rec: { size: u64, mtime_ns: i64 }, subsystem: String }]
  # rec is the whole stat guard; subsystem is the manifests key that proved it

manifests table: key "<family>:<subsystem>" -> postcard ManifestIdentity
  [u8 fmt][ManifestIdentity { family, subsystem, digest: String }]
  # a compact digest, never a full API response or a manifest file list
```

`STATE_VERSION` guards the database layout and `CONFIG_REVISION` guards the
meaning of the fingerprint fields; both are checked from one meta snapshot
before any row is trusted, and every `files`/`manifests` row is decoded at
open, so an undecodable row fails there rather than mid-run. An unknown
value of either, a corrupt database, or a file that is not a database at
all, is discarded with a warning and replaced by a fresh run under
`--fast-resume` (a discard that cannot remove the record fails the run in
the write class instead of starting fresh over it); under `--resume` an
unusable record is a usage error and is kept for inspection. An ordinary
program update alone does not invalidate a record. `CONFIG_REVISION` is
currently `3`: revision `1` → `2` added `update_trusted`, because a trust
bit changes which bytes a run may skip unread, so a revision-`1` record
describes different verified bytes than a revision-`2` run with the
opposite bit; revision `2` → `3` removed `max_ram_bytes`, because the RAM
budgets change how a file is repaired, never what the install becomes (see
the fingerprint list below). The fingerprint is a positional `postcard`
row, so the removed field shifts the layout: a revision-`2` record cannot
be decoded as revision `3`. A record of an older revision therefore takes
the mismatch path above: discarded once with a warning and a fresh run
under `--fast-resume`, exit `1` (kept) under `--resume`.
Writes go through one `StateWrite` handle: mutations are batched on a count,
a byte total or a time interval (`COMMIT_BATCH`, `COMMIT_BYTES`,
`COMMIT_INTERVAL`) and committed durably, and read-your-own-writes applies
inside the batch. The session store pins its handle, so its meta rows,
manifest identities, row removals and newly verified rows commit in one
transaction or not at all — a crash cannot leave a new manifest digest
recorded beside the stale rows it invalidated. Reads use one
`ReadTransaction` for a whole stat-validation
pass. `discard_state_record` holds the sidecar lock exclusively across the
delete — database first, sidecar second — so no other run can open the
record in between and have it unlinked under it; probes and read-only
opens never create the sidecar (an absent sidecar is simply free), so a
`--check-only --fast-resume` run writes nothing.

**Fingerprint — recorded versus environmental.** `Fingerprint::differences`
names every field that changed, so a mismatch says which flag to fix rather
than reporting a hash. Recorded and compared: `biz`; `audio` (sorted canonical
codes); `audio_explicit`; `include` / `exclude` (compiled canonical globs);
`max_files`, `max_delete_bytes`, `max_download_bytes`, `max_write_bytes`,
`max_verified_download_bytes`, `max_verified_write_bytes`;
`repair_mode` and `repair_mode_explicit`; `with_persistent`; `check_only`,
`purge_only`, `dry_run`, `print_plan`; `scan`; `purge_before`, `purge_after`;
`fail_fast`; `plan_out_requested` (the artifact's presence, not its path);
`update_trusted` (the `--update` operation's trust bit — see machine
contracts, "Update operation"); and
`persistent_dispatch_override`, a hidden test seam that production never sets
so a test cannot silently reuse a production record. Not recorded and not
compared: `game_dir`, `jobs`, `chunk_window`, `backoff`,
`max_global_mem_budget_bytes` and `max_job_mem_budget_bytes` (they change how a
file is repaired, never what the install becomes), the four `endpoints` override
spellings,
`output`, `plan_out`'s path and all four log settings
(the last four are read in `src/main.rs` before `into_ctx`). Changing any of
those between sessions never rejects a resume or invalidates a record. A
state file is a record of a session, not a second hand-maintained config
surface. On `--resume` the record is also checked for cross-field
consistency before any of it takes effect: a selection recorded with
`audio_explicit=false`, a non-default `repair_mode` recorded with
`repair_mode_explicit=false`, non-canonical recorded audio, an unknown
recorded repair mode and contradictory recorded run modes are usage errors
(exit `1`) naming the fields, and the record is kept. Those pairings are
ones a checked command line never writes — omitting `--audio` records an
empty list with the bit clear, `--audio none` records an empty list with
it set, and only the default `auto` is recorded with its bit clear.
`plan_out_requested` needs no such rule: the bit records only that
`--plan-out` was present, which composes with every other recorded field.
`update_trusted` beside a recorded `check_only` or `purge_only` is the one
trust pairing of that kind: a checked command line never writes it
(`--update` conflicts with both), so resuming such a record is a usage
error (exit `1`) naming `update_trusted` and the run mode, record kept.

**Target identity and a live roll.** Only the first gate discards the whole
record; the second is scoped to one manifest.

*The whole-record gate.* The recorded `Fingerprint` (see above) is compared
field by field, and the `TargetIdentity` in `meta` is compared by
`identity_differences`: `biz`, `branch`, `package_id`, `latest_tag`
(`GameBranchPackage.tag`), `latest_build_tag` (`ChunkBuild.tag`), `diff_tags`,
`exe_file_name` and `default_download_mode`, the cleaned audio directories
(`audio_scan_dir`, `audio_res_dir`, `audio_cache_dir`) and the effective `audio`
set, `ignore` / `blacklist`, and the deprecated-name list content hash
(`deprecated_list_hash`; that response has no version field). Under
`--with-persistent`, `DispatchIdentity` contributes `dispatch.game_version` —
compared as an exact string, so any change rolls the target, even `7.2.0` →
`7.2_live` — and `dispatch.codename`. Every version string here is compared
literally: a change means the verified set describes different bytes. A
configuration difference is a usage error under `--resume` and a rejected reuse
under `--fast-resume`; either way the record is kept. `identity_differences`
counts only positive evidence: a skipped or failed best-effort deprecated-list
fetch is absence of evidence and never a roll. A positive difference makes
`Session::note_target_roll` warn ("live target rolled"), discard the record
under its sidecar lock and run normally against the new target: `--resume`
loses its configuration along with the record and must be re-issued as a
normal flagged run; `--fast-resume` writes a fresh record under the lock
and reports `resume_state=discarded`. If that discard cannot remove the
record (sidecar held, undeletable file), the run still proceeds against
the new target but stays discarded — no fresh record is written over the
surviving one. A metadata/network failure, a ceiling refusal or a
record I/O error never deletes evidence.

*The per-manifest gate.* The latest build id, the patch-build fields and the
dispatcher revisions, hashes and manifest digests are **not** whole-record
identities. They are compact digests in the `manifests` table, keyed
`<family>:<subsystem>`; no full API response and no manifest file list is
folded into them:

| key | folded from | verified rows |
| --- | --- | --- |
| `chunk:<matching_field>` | one per selected chunk manifest (`game` and each selected language, e.g. `en-us`): its checksum, id and declared uncompressed size | the files that manifest proved |
| `persistent:<ManifestKind::as_str()>` | `res`, `data`, `silence_data`: descriptor MD5 and size plus the same response's revision and hash | the assets that descriptor proved |
| `persistent:audio` | the audio revision and hash (no descriptor) | none recorded |
| `patch:patch` | the `getPatchBuild` build id, patch id and tag | none — a no-row identity |
| `chunk:build` | the latest chunk build id | none — a no-row identity |

The last two are no-row identities: a patch-build or build-id-only roll changes
an identity row but cannot invalidate a verified file. A failed best-effort
`getPatchBuild` fetch is absence of evidence: `store` carries the recorded
digest forward, so its absence is neither a disappearance nor a roll.

Both opt-ins query the live APIs and run `manifest_roll_of` after the
plan-phase fetch and before any mutation. A changed digest, or a required-family
key that genuinely disappeared, drops **only that subsystem's** verified rows:
`Session::note_manifest_roll` warns with the subsystem key, and the record, its
`Fingerprint` and its `TargetIdentity` stay intact. A brand-new manifest adds an
identity row and drops nothing. The other subsystems' rows still count as
skips, and under `--resume` the run continues with the same config, so a later
bare `--resume` still works. No new `SUMMARY` key is introduced:
`resume_state=updated` covers an identity-only change, including a no-row roll
with no row changes. Read-only modes (`--check-only`, `--dry-run`,
`--print-plan`) do not queue the row deletions they cannot commit. At store
time the same commit also removes any recorded row whose subsystem is no
longer recorded, or rolled to a new digest, and that the run did not
re-prove, so a row cannot outlive the identity that proved it.

Not stored: full API responses, `GameConfig`, `ChunkBuild` manifest lists,
manifest file lists, URL prefixes, deprecated-file contents, dispatcher
payloads, channel/server names, or the on-disk `config.ini` version (which
changes *because* patching progresses).

**Which repair outcomes earn a row.** `SessionRecorder::note` accepts only
`RecorderOutcome::Skipped` (a planned file already correct) and
`RecorderOutcome::Repaired` (a final whole-file MD5 gate passed), and only
together with a gate snapshot of the file taken when that gate passed (see
**The stat guard**). `DryRun`, `Stopped`, failed attempts, check-only
verdicts (read-only runs never write a record), hotfix files whose
persistent verification did not pass, and gates whose file could not be
snapshotted are not recorded. Persistent assets whose own
`hotfix_is_intact` / `verify_manifest_bytes` check passed are recorded like
base files, since `with_persistent` is part of the fingerprint. Files
skipped unread by `--update`'s trust rule are **not** recorded either:
they never become units, so the recorder never sees them — a corrupt
trusted file earns no row, and a later `--check-only` still catches it.
The set
deduplicates: one path earns one row no matter how many attempts proved it.

**The stat guard.** A row is trusted on a later run only while the followed
file is a regular file whose size **and** exact-nanosecond mtime still
match, and the recorded mtime is a known, nonzero stamp. On resume,
`stat_validated_rels` stats every verified path on the blocking pool,
`jobs` wide, following symlinks — so the target a link names is the file
judged, exactly as the writers' own stats judge it; a missing file, a
failed stat, a non-regular target, an unknown mtime (unreadable,
pre-epoch or past the `i64` nanosecond range: never folded to a number,
never recorded, never matched), a recorded `0`, a size or mtime
difference, or a recorded mtime too close to `session_end` to rule out a
same-tick rewrite (`mtime_predates_session_end`, whose tolerance is
`COARSE_MTIME_TICK_NS` in `src/repair/session/gate.rs`) makes the file
unverified — it goes back into the plan and, in writable modes, its row
is queued for removal in one transaction. No hash is taken just to re-check
a verified row. At the other end, each gate's snapshot (size, mtime and,
where the platform reports one, the followed file's identity) is taken
when the gate passes and re-checked under the install lock at store time:
a file that vanished, was replaced or changed since its gate is not
recorded with its then-current stat, so a row can never describe bytes
this run did not gate. The residual is the one `reusable_verdict` already
documents, narrowed to what neither half can see: a same-size replacement
that also presents the recorded mtime — a store that never advances
mtime, a tick coarser than `COARSE_MTIME_TICK_NS`, a writer that backdates
mtime, a timestamp-preserving copy or restore, or a symlink retargeted at
a file with the same size and stamp (file identity is not recorded across
sessions) — can still hide a content change. Within one run the store-time
snapshot check additionally catches a replacement file, preserved stamp
or not, whenever the platform reports an identity for both reads.

**Filtered plan versus full plan.** The surviving verified rels are applied as
a filter *before* the scan and the unit window: `RepairPlan::filter` produces
the view fed to `scan::scan_plan` and the base-file units of `jobs::run_units`, while the full plan
is kept for `plan_file_count` / `plan_files=`, purge keep-sets and plan publishing.
`SUMMARY total` is the all-in figure assembled in `run_units` from the dispatched
unit list, so it includes persistent work and is no longer read from the full plan.
Verified files are counted in `files_skipped` without being read, so `download_bytes`,
`write_bytes` and `scan_bytes` fall and the separate `resume_skipped` figure
rises. That figure is reported only after a successful record commit.

**Lifecycle on later runs.**

| Event | Action |
|---|---|
| Neither flag, record exists | Delete it, warn on stderr that a resume record was discarded; otherwise unchanged. The warning is a `tracing::warn!`, not a `SUMMARY` key, so the unflagged line stays byte-identical |
| Neither flag, no record | Nothing |
| `--fast-resume`, no record | Fresh run; write a record before `execute_phase` returns (under the lock) |
| `--fast-resume`, record compatible | Load verified rows, apply the stat guard and the per-manifest gate, skip survivors, update rows |
| `--fast-resume`, config mismatch | Exit `1`, name the differing fields, **keep** the record |
| `--fast-resume`, `STATE_VERSION` / `CONFIG_REVISION` mismatch, corrupt database (incl. a non-database file or an undecodable row) | Warn, discard, fresh run; a discard that cannot remove the record is exit `3`, never a fresh start over it |
| `--fast-resume`, whole-record target identity rolled | Warn, discard, then write a fresh record for the new target under the install lock; `SUMMARY` reports `resume_state=discarded`. A failed discard stays discarded and writes nothing |
| `--fast-resume` / `--resume`, manifest identity changed or required manifest disappeared | Warn with the subsystem key, drop only its rows, keep the record and config; `SUMMARY` reports `resume_state=updated` (also when no row changed) |
| `--fast-resume` / `--resume`, new manifest | Add an identity row; invalidate nothing |
| `--resume`, valid record | Use recorded config; still query live APIs; apply both identity gates and the stat guard; skip survivors |
| `--resume`, whole-record target identity rolled | Warn, discard, no record written, `SUMMARY` reports `resume_state=discarded`; CLI flags are required again |
| `--resume`, partial manifest roll | Record and config survive; a later bare `--resume` still works |
| `--resume`, missing / corrupt / incompatible record | Exit `1` with the reason; keep a corrupt file for inspection |
| Verified row's size or mtime changed | Remove that row in a transaction; the file is no longer skipped |
| Record write / commit fails | Exit `3`, report the path; the install is already patched, so this is a write-class failure |
| Fatal `Err(RunFailure)` | Leave the record untouched |
| Exit `3` from per-file failures, or exit `5` from a limit | Keep the partial verified rows, so a later resume can finish the remaining files |
| `--check-only` / `--dry-run` / `--print-plan` | Never write a record; a read-only run still applies the "neither flag" discard rule |

Validation happens in `session::prepare`, called from `run()` after argument
validation and before `plan_phase`, so a bad CLI invocation cannot destroy
evidence. The plain-run delete is deferred to an `Ok` return of `run()` (both
the plan-half exit and the successful execute-half return): a fatal `Err`
leaves the record untouched, and a record whose sidecar is held by another run
is skipped with a warning. A failed delete is a warning, never a run failure.

**Where the store happens.** `session::store` is called by `finish_with_store`
on every normal `execute_phase` return, while the single-writer install lock is
still held; success, the per-file exit `3` and a runtime exit `5` all persist,
while a fatal `Err(RunFailure)` and the early `--check-only` / `--purge-only` /
`--print-plan` returns never write a record. The store re-snapshots each
gated file under that lock and writes its row only when the snapshot still
matches the one taken at the gate. A crash between a file's gate and
the commit loses a row — one extra verification next time — and can never
record a file whose gate did not pass, nor one that changed since it did.
Storing from `run()` afterwards would be unprotected against a concurrent
run, so the lock placement is part of the contract.

**Non-goals and residual.** The record is binary and internal: no human-readable
form, no JSON export, no diagnostic or log fields. There is no byte-range
resume in this layer and no cross-machine state. `--resume` still calls the
live APIs, and a roll invalidates the record — no full API snapshot is stored.
A same-size, same-mtime content change is not detected (the stat-guard
residual above). The `.redb` file and its `-lock` sidecar are extra,
manifest-unknown files inside the install, protected only by their exact
`keep_set()` entries; there are no backups or snapshots of the record — an
unusable database is discarded, not archived. `--scope-profile` stays deferred.
