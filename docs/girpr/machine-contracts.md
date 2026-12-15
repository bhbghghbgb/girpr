# girpr machine contracts

The single full owner, in the living documents, of `girpr`'s exit-code and `SUMMARY` semantics and the machine-readable contracts around them. Values are owned by the generating code — exit numbers by `RunExit` (the `define_exit_table!` invocation in `src/config.rs`, macro in `crates/cli/src/exit_table.rs`), `SUMMARY` key spelling and tail order by `conditional_extras` in `app/report/src/summary.rs`, flag spellings and defaults by `--help` (`src/cli.rs`, pinned by `help_output_matches_the_expected_render` in `tests/cli_contract.rs`) — and are quoted here only where the semantics need them. The operator summary is in the [`girpr` manual](../../README.md); other documents point here rather than restating these contracts.

**Do not break without updating tests + this document.** This document is the authority for
exit-code and `SUMMARY` semantics and operator gates; flag spellings and defaults are owned by
`--help`, and the numeric/key values by the generating code named above. Other documents point
here rather than restate the semantics.

## Record stream

- stdout is a **record stream: one record per event**, and the order is fixed —
  `REPORT …` once after metadata, then `PLAN …` when `--print-plan` asked for it,
  then zero or more `PROGRESS …` ticks (a single periodic ticker), then
  `SUMMARY total=… skipped=… repaired=… failed=… download_bytes=… deleted_extra_bytes=… exit=…`
  last. No phase emits `SUMMARY`; only the caller does, once, and a run that
  fails fatally prints `FATAL` instead and has no `SUMMARY` (see the whole-run
  diagram in the [repair-flow atlas](repair-flow.md)).
  `--output json` emits the same records in the same order as NDJSON objects,
  each carrying an `event` name.
  `PROGRESS total=` and `SUMMARY total=` are the **same public `total`**: every unit the
  run may complete — the base plan's dispatched work plus the persistent work when
  `--with-persistent` is active (assets for repair; assets, mirrors and markers for
  check-only, plus one tick if prerequisites fail). The unit window derives it from its
  dispatch list; the plan phase seeds it with the base plan so `--print-plan` and ceiling
  exits still report a number. Persistent units move the same `skipped` / `repaired` /
  `failed` counters as base files, so `done <= total` always holds — an unflagged run's
  `total` is exactly the base plan and both lines are byte-identical. `plan_files=` alone
  stays **base-plan-only**, and no emitted key is added, removed or reordered.
  A **scoped or limited** run appends conditional keys to that line
  (`scoped=1`, `config_bumped=0`, `plan_files=…`, `limited=1`, …). Every one is
  emitted **only** when its flag is active, so an unflagged run's `SUMMARY` is
  byte-identical to one that never passes them. That promise is about **flags**,
  not about installs whose contents changed: the verification-state
  files the purge keep rules protect (see [Purge](#purge) below) are
  kept for every run, so they never appear in `deleted_extra_bytes`.
  No flag is involved.
  An **always-on stale-file sweep** runs in the prerequisite phase: it
  deletes the union of the `getGameDeprecatedFileConfigs` names and every
  delete tag in the selected `getPatchBuild` patch manifests, minus any path
  still present in the live chunk manifests (under `--update` the patch
  input narrows to the first local-tag entry and the old-only paths join —
  see [Update operation](#update-operation); the sweep never runs under
  `--stage-only`). The patch-build fetch is
  best-effort — a failed fetch only warns — and the sweep is skipped by
  `--check-only` and `--print-plan`, listed under `--dry-run`, and also run
  under `--purge-only`. A name the files-cleanup's keep rules protect
  (see [Purge](#purge) below) survives the sweep too. Its bytes count into `deleted_extra_bytes` and are
  charged to `--max-delete-bytes` on the sweep's own total: over the ceiling
  the sweep deletes nothing and the run refuses (exit `5`,
  `stopped=--max-delete-bytes`) before any repair. No new flag or version key is
  involved: the artifact bridge captures deliberately serve an empty patch
  build, so their `SUMMARY`, `PLAN` and `PLAN` JSON contracts are unchanged.
  The byte counts come in **pairs** when their ceiling is active:
  `download_bytes` (the bytes of the files that were actually repaired) beside
  `download_bytes_spent` (the bytes that crossed the wire), and `write_bytes`
  (the bytes written from sources that passed their gate) beside
  `write_bytes_spent` (the bytes that landed in the install). The first of each
  pair is a function of the *install*, the second of the *transport*; in a
  clean run the two are the same number, and a difference is the waste.
  The two **verified** ceilings (`--max-verified-download-bytes`,
  `--max-verified-write-bytes`) bound the settled figures — the bytes the
  repair was *allowed* to spend — where the other two bound the live ones,
  the traffic and the disk the run actually took.
  `local_manifest=ok|unavailable` is the one exception to "flag-driven": it is
  emitted when a local `config.ini` version was known and `getBuild(local)` was
  attempted, because that lookup is the one thing that moves the download byte
  count while still exiting `0` — see below. Absent on a fresh install.
  The repair-mode group (`repair_mode=`, `inplace=`, `temp=`, `kept_bytes=`) is
  emitted only when `--repair-mode` was passed; `ram_bytes=` (the peak staged
  payload) only when `--max-ram-bytes` was; `damaged_chunks=` only when
  `--scan` was. `purge_errors=` (walk/stat failures that make the delete total
  a lower bound) and `purge_hidden=` (paths the scope hid from the purge) are
  purge-walk facts that appear only when non-zero, independent of any ceiling.
  The staging pair (`staged_hits=`, `staged_bytes=`) appears only when
  `--staging-dir` was configured, and the trust pair (`trusted=`,
  `trusted_bytes=`) only under `--update` — definitions in
  [Staging store](#staging-store) and [Update operation](#update-operation)
  below, mirroring the doc comments on `SummaryFlags` in
  `app/report/src/summary.rs`. The staged keys are seeded at `0` in the plan
  half (stage-only: `staged_bytes` only), so a `--print-plan` or ceiling
  refusal reports them exactly as it reports the trusted pair; the execute
  half overwrites them from the run's atomics.
  `kept_bytes` is the disk claim in one number: the bytes that
  were already correct and did not have to be written — the complement of the
  **settled** writes, which are the file's, accumulated across its attempts
  (a chunk an abandoned attempt wrote is in the install, so it was not kept).
  The conditional tail's spelling and fixed order are owned by `conditional_extras`
  (`app/report/src/summary.rs`) and are not restated here.

## Unit execution

**One window for both kinds of work.** The executor dispatches persistent-asset and
base-file units inside a single `--jobs`-bounded window with one progress ticker and
one run-limit install, so the two kinds overlap rather than running as separate
passes. `persistent_repaired` and `persistent_failed` are folded from the persistent
unit outcomes per kind, not read from a mid-run snapshot of the global counters.
Check-only is the same executor in verify-only mode: base files plus per-item
persistent checks in one window, warnings folded in plan order after the base
pass, with no writes and no lock. The unit window derives one public
`total` from the units it actually dispatches — the base plan's work plus persistent
work — and feeds it to **both** `PROGRESS total` and `SUMMARY total`; `plan_files=`
alone stays base-plan-only and no emitted key changes. The one ticker reads that same
`total`, so the shared counters never push `done` past it.

- Plan and ceiling refusals write nothing, and the single-writer lock precedes
  every unit write. A failed file outranks a ceiling (exit `3`) and skips post, so
  the `config.ini` bump is last and is withheld on failure, ceiling, path scope,
  dry run and `--purge-only`. Conditional `SUMMARY` keys appear only under their
  flags, in the order owned by `conditional_extras`.

## Chunk requests are not reported

- **The binary cannot report which chunks were requested.** `SUMMARY` is
  byte-level by design. Per-chunk request detail exists only as `trace` lines in
  the log file (`--log-file <path> --log-file-level trace`), so asserting "this
  chunk id was never fetched" needs a request log, not the data plane.

## Logging boundary

Diagnostics stay on stderr as structured `tracing` logs; stdout is the record stream above. Levels, the log-file path, the environment seams and the unopenable-file degradation are stated once, in full, in the manual's Logging section ([`README.md`](../../README.md)) — this document does not restate them.

## Path scope

- path scope: a path outside `--include`/`--exclude` **does not exist** — it is
  dropped from the plan *and* kept by the files-cleanup, so `--purge-*` cannot
  eat it. A scoped run does not bump `config.ini` (the bytes are deliberately
  not in place); `SUMMARY config_bumped=0` says so. An explicit `--audio` under a
  scope is exit `1` only when the scan file it would write
  (`getGameConfigs.audio_pkg_scan_dir`) is outside the scope — include that path
  (a `./`-spelled include matches the same file) and the run proceeds;
  `--dry-run`, `--check-only` and `--print-plan` write nothing and are exempt.
  An `--include` that selected **nothing at all** is also exit `1` — but an empty
  *repair* plan on its own is not a typo: a path on disk that the new manifest
  dropped is in no repair plan by construction, so `--purge-only --include
  <that path>` deletes it rather than erroring, which is what `--purge-only`
  exists for.

## Resource ceilings

- resource ceilings are **enforcement bounds, not selectors**: a run that would
  exceed one refuses (exit `5`) *before doing any work* — nothing is written,
  no directory created, no `.tmp` opened, no file deleted. They never trim the
  work list; under `--include` they are a *check on* the selection, which is why
  the two flags are not redundant. `--max-files N` with exactly N planned files
  passes (`> N`, not `>= N`). One exception to "nothing is written": a
  **runtime** hard stop, which fires mid-flight by definition. It leaves the work
  it had already done in place — under `--repair-mode temp` that is a `*.tmp`
  file, and MD5-validated resume makes the next run resume (per chunk) rather than restart; in
  place, the chunks that were already correct stay correct and the next run
  re-verifies and continues — and `SUMMARY stopped=` says which ceiling bound and
  that it happened at all: the value is the **flag** that bound (for example
  `stopped=--max-download-bytes`; a cleanup pass refused is
  `stopped=--max-delete-bytes`). That key is
  what distinguishes "nothing was written because the plan was too big" from
  "something was written and then we ran out".

- `SUMMARY download_bytes` means **the bytes of files that were actually
  repaired**. An attempt that fails and is retried settles nothing, so a run
  that had to retry does not report what the network cost the retries. The
  counter is nevertheless live during the repair, which is what
  `--max-download-bytes` needs to stop mid-flight — and the live figure is the
  traffic the run caused, the abandoned attempts' bytes included.
- chunk reuse is **best-effort and the degradation is reported**:
  `SUMMARY local_manifest=unavailable` means `getBuild(local)` could not be
  served, so the reuse map was empty and *every* chunk downloaded. The run is
  still correct (more bytes, never a wrong result) and still exits `0` — but
  `download_bytes` will be far above what a run with reuse available costs, and
  a `--max-download-bytes` ceiling is measured against the same empty map, so it
  moves. Check this key before comparing byte totals.

## Exit codes

- exit codes (numbers generated by `RunExit`; quoted here once, as the documents'
  single statement of the mapping): `0` ok (check-only: intact) · `1` usage/config · `2` metadata/network
  (including a malformed manifest path or chunk range, refused at plan time
  before any mode runs) ·
  `3` write/verify (per-file `Ok(summary,3)` with `SUMMARY`, or fatal `Err` with `FATAL` only —
  including a live lock held by another run and a failed game-dir creation; a failure to
  start the async runtime is also `3`, as an environment failure rather than a usage error) ·
  `4` check-only found damage · `5` a manually requested enforcement limit was
  exceeded. A **refusal** writes nothing at all; a **runtime hard stop** writes
  part of the work, and the next run re-verifies and continues (`SUMMARY
  stopped=…`). Either way
  `SUMMARY` is still emitted, with `limited=1`.  `5` is deliberately not `1`: the API has to be fetched first, so whether a
  limit trips depends on the server's answer — `--max-files 0` is not an error
  against an empty plan and is on a large one. Every argument-level failure
  (unknown flag, bad enum value, `--jobs 0`, bad `--audio`, bad
  `--include` glob, non-numeric `--max-files`) is `1` — clap's default `2` is
  remapped so it cannot collide with "metadata/network". `--help` is `0`.

## Fast-resume keys

- fast resume is an opt-in layer — the canonical record contract is
  [fast resume](fast-resume.md). `resume_state=written|reused|updated|discarded` and
  `resume_skipped=<N>` are appended to `SUMMARY` only for a
  `--fast-resume`/`--resume` run that committed its record or rolled
  (whole-record `discarded` with `resume_skipped=0`; manifest-only
  `updated`); a plain run has neither key and its `SUMMARY` stays
  byte-identical. A record I/O failure at prepare or store is write class
  `3` and the record is kept. No exit code was added — the exit-code section
  above is exhaustive.

## Server-mode gates

- `getGameConfigs.default_download_mode` must be `DOWNLOAD_MODE_CHUNK`; anything
  else (including `DOWNLOAD_MODE_FILE` / `DOWNLOAD_MODE_LDIFF`, which need the
  7z/hdiff paths v1 lacks) exits `1` instead of failing later at `getBuild`.
- `getGameDeprecatedFileConfigs` is the one API that needs `channel`/`sub_channel`,
  and it uses the per-launcher pair (cn `1/1`, global `1/0`, bili `14/0`) — the
  deprecated list is filtered by them, so cn/bilibili would get the wrong set.

## Read-only modes

- read-only modes: `--dry-run` and `--check-only` write nothing (no purge, no scan-file,
  no `config.ini`, byte counters stay 0). `--dry-run` also runs the stale sweep in
  list-only mode and exercises the post-phase's read-only paths: it lists the stale
  deletes, the audio cache move and the cleanup, and stops before the `config.ini` bump.
  With both purge flags it lists
  each candidate once — the after pass names only candidates the before pass did
  not. The `purge dry-run: N bytes would be freed` line is per pass: it is
  emitted once for each pass that reaches the delete step, including a pass with
  no candidates (a `0`-byte line), but when the before pass already named every
  candidate the after pass returns before it and adds no second byte line. The
  zero line is meaningful: it says the pass reached the delete step and found
  nothing, which a missing line does not (the pass may have been skipped or
  deduplicated instead). A tripped
  ceiling still stops a dry run, including the post-repair delete
  re-check (exit `5`, `SUMMARY stopped=--max-delete-bytes`), and a post-repair
  purge that cannot be planned is the same write-class failure (exit `3`) as in a
  real run. `--check-only` and `--print-plan` do not reach the execute-half stale
  sweep, so they also skip the deprecated-file request; `--print-plan --dry-run` is just
  `--print-plan`.
  A malformed manifest chunk range is a **plan** error (exit `2`) in every
  mode, including these read-only ones, so `--check-only` cannot report such a
  file intact and `--print-plan` cannot print a plan that cannot run.
  `--purge-only` is read-only *in the repair sense* — it does the cleanup half
  and skips the unit window. It does **not** bump `config.ini`: a cleanup puts no
  bytes in place, so claiming the newer version would desync the launcher
  (same rule as a scoped run), and on an already-current install it is a no-op
  anyway. `SUMMARY config_bumped=0` says so.
  `--print-plan` is read-only with respect to the install (it returns before
  `create_dir_all`; `--plan-out` writes only the plan document) but is **not**
  the same thing as `--check-only`: it answers
  "what would you do", not "what is wrong". It also short-circuits `--dry-run` —
  the run returns at the plan either way, so the combination is just
  `--print-plan`. A ceiling still trips a `--print-plan` run.

  Under `--check-only --scan`, a file is answered from its scan verdict only
  while a fresh stat still matches that verdict (regular file, same length and
  exact mtime, aged past one coarse tick from the scan start); anything else
  is hashed as it stands. The residual is a same-length change hidden behind
  a matching stat — a store that does not advance mtime, a coarser tick, a
  backdating writer or a backwards clock jump; omit `--scan` to hash every
  file with no such residual. See `src/repair/phases/check.rs`.

## Purge

- purge: `--purge-before` and `--purge-after` run the **same** cleanup, in two
  calls — `purge::plan_purge` decides, `purge::apply_purge` acts. The keep
  rules are stated once, in order, by `classify_purge_path_visible` in
  `src/repair/purge.rs` (its rule-2 root keeps are `purge::keep_set` in the
  same file): expected set (live-manifest paths, widened by the persistent
  expected set under `--with-persistent`) plus those keeps; **everything not
  kept by the rules purges**. A plain purge-enabled run (no
  `--with-persistent`) also keeps both placements of every row listed in the
  on-disk mirrors published by an earlier run or by the game, so hotfix files
  survive a later plain cleanup; a `Persistent/` candidate no readable mirror
  lists still purges, with a warning naming `--with-persistent --purge-only`.
  The whole plan is
  built before the first delete.
  The `--plan-out` document is an ordinary unexpected file if it is written
  inside the install: the `--purge-after`/`--purge-only` re-plan runs after the
  document is written and deletes it. (`--purge-before` acts on the plan built
  before the document exists, so it leaves it in place.) Point `--plan-out`
  outside `--game-path` to keep it.

## Single-writer lock

- single-writer lock: every run that mutates the install takes an OS advisory
  lock on `{game_dir}/girpr.lock` at the root of the canonical game dir. The
  location is derived from the install itself, so processes that inherited
  different temp directories (shells, services, sandboxes) still contend for
  the same file, and there is no path hash for two installs to collide on. If
  the game dir cannot be canonicalized the run fails closed instead of
  keying a lock file by the spelling it was given. The open handle is the
  exclusion, so a **scoped** run takes the same lock as an unscoped one and
  the OS releases a killed run's lock immediately — there is no wall-clock
  staleness rule. A live holder refuses the second run with **exit `3`** (a
  write-path failure, not a bad invocation), naming the lock file and the
  holder from the body when it can be read (an exclusive lock can hide the
  body on Windows, and the refusal says so). The file is left in place on
  exit, so a run that opens it while the lock is being released cannot end up
  holding a file that is no longer at the path; the files-cleanup keeps the
  name, so a run never deletes the file it holds. An unlocked leftover does
  not block the next run. A read-only run (`--check-only`, `--dry-run`,
  `--print-plan`) never takes it. Builds that locked a hashed temp file do
  not contend with this one, so exclusion holds between builds sharing this
  location rule.

## Audio selection

- audio: omitted flag = keep scan file (default `en-us` only when the file is **absent**; an unreadable scan file fails the run rather than silently replacing the selection). An empty scan file is the game-only choice, not absence. A non-empty scan file that names no known language is a config error (exit `1`, naming the file and the offending line) rather than an empty selection `--purge-after` would act on. Explicit list/`none` overwrites the scan file atomically, in the execution phase after every plan-half refusal. `none` never mixes with langs.

## Per-file spans

- per-file spans: `file{seq,total,task,path}` — `grep 'path=<file>'` groups a file's lifecycle.

## Persistent tier

**`--with-persistent` — opt-in contract.** One **master flag** enables the whole
dispatcher → manifest → marker chain: the marker block (`base_res_version_hash`,
the `*_revision` files, `ChannelName`, `ScriptVersion`, `PatchDone`), the
mirrors (`res_versions_persist`, `data_versions_persist`,
`silence_data_versions_persist`) and hotfix **full-file** downloads over HTTP
(primary URL with alternate fallback, gated by size + hash). An unflagged run
stays byte-identical — same plan, same `SUMMARY`, same exit codes — and makes no
dispatcher or persistent request. A failed persistent file suppresses the marker
block and the `config.ini` bump (the version bump is always last), as does
`--purge-only`, which puts no bytes in place. With `--purge-only` the dispatcher
is still queried and the manifests are still fetched and verified, but
only as a keep input: a hotfix row under `Persistent/` is not deleted by the
cleanup, while no marker, mirror or version claim is published. Under the flag, `--check-only` has a
**narrower meaning**: "intact" includes the persistent files *and* the marker
block, so a byte-intact install with stale or missing markers is not clean.
The existing byte/file ceilings also bound persistent bytes — they cannot be
bypassed by that download path. The markers and root `pkg_version` are kept by
the purge on every run, flag or no flag. A plain purge-enabled run (no flag, hence
no dispatcher request) also reads the mirrors above from disk and keeps both
placements of every row they list, so hotfix files from an earlier run survive a
later plain cleanup; the flag remains the way to protect the *live* hotfix set.
The two delivery paths and their design are stated in
[repair findings](repair-findings-and-verdict.md) and
[Rust implementation](rust-implementation.md).

## Staging store

**`--staging-dir` — opt-in contract.** The store is the content-addressed
blob store of the `girpr_staging` leaf (`app/staging/src/lib.rs`): a marker
`girpr-staging.json` (`{"format":1}`), the store lock body `girpr.lock`
(`girpr_lock::LOCK_FILE`), and
`blobs/<md5[0..2]>/<uncompressed_md5>_<uncompressed_size>.zst`. Chunk
blob bytes are the compressed bytes exactly as served (one zstd frame).
Patch bundle blobs share the same `<md5>_<size>.zst` grammar and hold
the raw bundle bytes instead (see [Patch executor](#patch-executor)):
an exact `(md5, size)` collision between a bundle identity and a
chunk identity costs lost reuse only, never a wrong byte — every
consumer decides on bytes, not names (a chunk consume of a raw
bundle fails its decode gate, unlinks the blob and falls back to
the network; a bundle pointing at a chunk frame fails the fetch
half's hit verification, is unlinked as corrupt and re-downloaded
in the same pass). The key is the decoded identity
`IdentityKey (md5, size)` — for chunks the decoded content, for
bundles the declared whole-object digest/size — and no chunk id,
compressed digest, `url_prefix`, target version or biz is recorded,
so a blob staged for one target is gate-checked against any later
target's manifest. The filename is the index: there is no sidecar. A key
with a negative size names no blob (no filename can spell it):
`present` reads it absent, `publish` refuses it, and enumeration skips every
spelling a negative (or over-`i64`) size would need. Finals are
absent-or-complete by construction (a gated temp renamed into place), so
readers need no lock.

- **Validation / exit matrix.** Empty or whitespace `--staging-dir` is exit
  `1` naming `--staging-dir` (checked in `Args::into_ctx`, `src/cli.rs`).
  Overlap with `--game-path` in either direction (equality included) is exit
  `1`. A foreign non-empty directory without a marker is exit `1`; a marker
  that names another format or does not parse is exit `1` (marker bytes are
  never clobbered). A held store lock is exit `3` naming the lock file, and
  store I/O failures (creating/canonicalising the root, reading it or its
  marker underneath the classification) are exit `3`. Plan-phase validation
  (`validate_staging` in `src/repair/plan.rs`, before any network spend)
  resolves each path by canonicalising the nearest existing ancestor and
  appending the lexical remainder; the execute half re-checks overlap after
  `create_dir_all` made the full path canonicalisable, because a symlink
  inside the not-yet-created remainder is only resolved then. The marker
  write races a writer outside the lock by no-clobber publish: losing the
  race re-reads and validates the winner (`ensure_marker` in the leaf)
  instead of failing when the winner is a current-format marker.
- **Lock order and read-only purity.** The game lock is always taken before
  the store lock (one global order), and the store guard is held for the
  whole run, so a concurrent `--stage-only` cannot publish under a consuming
  repair. Writable runs only: create the root, canonicalise, take the lock,
  ensure the marker, sweep temps (only `girpr-stage-*.part` inside valid
  shard dirs, under the lock). Read-only runs (`--dry-run`, `--check-only`,
  `--print-plan`, `--purge-only`) execute none of that — no directory, no
  lock file, no marker, no sweep — and thread the plan phase's read-only
  store instead. Enumeration is best-effort in every mode (a missing
  `blobs/` is the empty set; an I/O failure warns and yields the partial
  set, mirroring the local-reuse map), and the per-key `present` re-check
  under the lock is authoritative over the plan-time enumeration.
- **Stage target.** The default target is `main`. `--predownload` is
  stage-only-scoped (it requires `--stage-only`, and through it
  `--staging-dir`; every other spelling is exit `1`, never silently `main`):
  the run stages the `pre_download` package's chunk build instead. When the
  branch publishes `pre_download = null` the run is exit `2` (server state),
  naming the null package. When the local version differs from `main.tag`
  — including no local version — the run warns once that it is behind live
  and stages the predownload tag directly (chunk staging is any-version;
  patch eligibility stays `diff_tags`-gated). The target's local build is
  chosen under the target package exactly as main's is under `main`; a
  selected-but-unserved local leg resolves to no local manifests (the set
  widens) and never borrows main's build
  (`effective_local_build` in `src/repair/plan.rs` is selection-aware, not a
  cross-package fallback). `REPORT` provenance (`branch`, `package_id`,
  `build_id`, `diff_tags`, latest version) names the *effective*
  package/build when a target was selected, main's otherwise. Repair and
  pre-stage runs always resolve to `main`. The deprecated-list and
  patch-delete legs are skipped entirely for stage-only runs (they sweep
  nothing, for either target). The stage target is recorded in logs/report
  only: the launcher's `predownload=` key is never written or cleared —
  `write_config_ini` preserves an existing key untouched (pinned by
  `config_bump_preserves_sections_and_merges_duplicates` in
  `crates/util-ini/src/ini.rs`).
- **Stage-only** (`--stage-only`, requires `--staging-dir`). The work list
  is walked in the plan half (`stage_work` in `src/repair/plan.rs`) from the
  *filtered* plan of the effective target — post scope/blacklist,
  post fast-resume survivors, post `--update` trust filter — collecting, in
  plan order and deduplicated by identity (first occurrence is the
  representative), the chunks the local map cannot reuse **and** the
  plan-time staged set does not hold. Already-present blobs are therefore
  not units: a second stage-only run over a populated store stages nothing
  and reports `staged_bytes=0`. Membership, not scan-exactness, is the v1
  rule (a chunk a later `--scan` proves locally salvable may still be
  staged). Units tick like files — present ⇒ `Skipped`, fetched ⇒
  `Repaired`, failed ⇒ `Failed` (with `--fail-fast` aborting new units) —
  under the one ticker, with `total` seeded from the work list. Exits: any
  failed blob is exit `3` and outranks a ceiling stop (exit `5`,
  `stopped=--max-download-bytes` still recorded); otherwise `0`. No
  post-phase and no `config.ini` bump, ever, and `session::store` records
  nothing (stage-only conflicts with both resume modes, and a plain
  session's store is a no-op besides). A dry run logs `would stage
  <md5>_<size>` per unit, fetches nothing, moves no tick and creates no
  store.
- **Pre-stage pass.** A repair/`--update` run with `--staging-dir` (not
  read-only, not check-/purge-only) populates the store from the same work
  list after `--purge-before` and before the unit window, then consumes
  from it. The pass is best-effort: a failure warns ("prestage failed; the
  unit window falls back to the network") and increments the internal
  diagnostics counter `staging_populate_failures` — there is no `SUMMARY`
  key for it — and never changes the exit; the unit window's network
  fallback is the backstop. No ticks move. Its fetches reserve and settle on
  the **live** download meter (so `--max-download-bytes` bounds them and can
  stop the remaining population) but never settle into `download_bytes`,
  which remains the repaired-files figure. A blob fetched by the unit
  window's own network path is not published to the store. The
  pre-stage pass populates **chunk blobs only**: it never derives,
  fetches or publishes patch bundles — bundles publish only
  opportunistically, when a consuming (main-package, temp-mode,
  `--patch`) repair downloads them, and are reused thereafter
  purely by identity.
- **Consume seam.** Inside `write_downloaded_chunk`
  (`src/repair/file/temp/sink.rs`), before the download reservation and
  after the sink seek, a present blob under the chunk's parsed identity is
  decoded (`decode_staged_chunk` in `app/fetch/src/sophon/stream.rs`) into
  the positioned sink. Precedence is: already-correct (scan/skip) → local
  reuse slice → **staged blob** → network — staging is consulted only where
  network is consulted today, in every writer. Gates are the decoded size
  and the uncompressed MD5, at stage time and again at consume time;
  compressed MD5 is checked nowhere, and compressed-size equality with the
  planned chunk is not required (the identity is content-keyed). A hit
  charges the write meters exactly like a downloaded chunk and spends no
  download budget; the blob is **kept** after a hit. Any staged failure
  (open, decode, gate) warns ("staged blob failed gate -> network"), counts
  the internal `staged_corrupt_fallbacks` diagnostics counter, unlinks the
  blob best-effort, and falls through to the untouched network path with
  the same sink — it never fails the file and counts in neither staged
  figure. The persistent tier is never staged or consumed: staging covers
  base-plan chunks only.
- **Ceilings.** The estimate predicate becomes "not locally reusable **and**
  not staged" (a chunk whose digest does not parse is never staged), and
  the `--scan` figures intersect the staged set the same way on every path
  (temp, inplace, discard, unreached). The stage set's saturating Σ over
  representatives' `compressed_size` is the stage-only pre-flight figure
  for `--max-download-bytes` (the repair estimate would price blobs the
  store already holds); at runtime stage and pre-stage fetches reserve on
  the live meter, so a ceiling trips mid-stage exactly like mid-repair.
  No other ceiling binds staging: `--max-write-bytes` counts install
  writes, and store writes are not install writes; `--max-files` still
  bounds the filtered plan.
- **Report keys.** `PLAN` (staging only, after the persistent group):
  `staged_chunks=` is the count of distinct plan blobs already in the store
  at plan time, and `staged_bytes=` their saturating Σ of first-occurrence
  `compressed_size` (the `--plan-out` document carries the same pair as its
  `staging` section). `SUMMARY staged_hits=` is the chunks supplied from
  the store during this run's unit window, gate-passed only;
  `staged_bytes=` is the Σ of actual compressed bytes read from the store
  for those hits. A stage-only `SUMMARY` carries `staged_bytes=` only: Σ
  over units ending present — for a fetched blob the actual bytes written,
  for one found already present the representative's declared
  `compressed_size` (unreachable in practice under the lock and the
  plan-time exclusion, stated so the definition is total). The staged keys
  are seeded at `0` in the plan half, so `--print-plan` and ceiling
  refusals report them; `--check-only`/`--purge-only` runs under staging
  likewise report `0` without consuming. There is no `predownload=` key,
  figure or claim anywhere in the report surface.

## Update operation

**`--update` — opt-in contract.** `--update` is the Update operation, and
it changes the run's output guarantee. It conflicts only with
`--check-only` and `--purge-only` (exit `1`); it composes with `--dry-run`,
`--print-plan`, `--scan`, the purge flags, staging (`--staging-dir`,
`--stage-only`) and `--with-persistent`. The persistent tier is untouched:
trust never skips a persistent asset.

| | repair (default) | `--update` |
|---|---|---|
| unchanged file (old `(md5,size)` == new `(md5,size)`, both server manifests) | read + whole-file MD5; skip only on match | **trusted unread**; skipped without opening the target |
| changed file | normal writers, per-chunk gates + whole-file MD5 | identical — the normal writers verbatim |
| corrupt-but-version-correct unchanged file | repaired (or `exit 4` under `--check-only`) | **passes silently; `config.ini` bumps** |
| detector for the trusted risk | — | `--check-only` (reads everything, trusts nothing) |

Internally the operation is three planner decisions plus the fingerprint,
and nothing else:

- **Identity rule / plan filter** (`trusted_rels` in `src/repair/plan.rs`):
  a planned file is trusted iff the old-file map (the local build's
  whole-file identities, folded beside the reuse map; on a current install,
  folded from the fetched latest manifests) carries the same cleaned rel
  with `old.md5 == parse(planned.md5)` (case-insensitive; an unparseable
  planned spelling never matches) and `old.size == planned.size` exactly.
  Presence of the target is **not** checked — trust means trust; a missing
  or corrupt trusted file is the documented risk above. The filter runs
  after the fast-resume survivors and before the disk pass, scan, stage
  walk, estimates and the unit window, so `--scan`, pre-stage and staging
  never read a trusted file, and `--repair-mode discard` never deletes one.
  The full plan still answers `plan_files=`, purge keep-sets and
  publishing. Trusted files are pre-ticked `Skipped` (a file both
  resume-surviving and trusted counts once, as resume-skipped) and reported
  in their own keys.
- **Narrowed deletes.** Tag-keyed patch deletes apply iff trust is actually
  available: `--update` passed, a local version is known to key on, **and**
  an effective local build was served. Then the sweep's patch input is only
  the *first* `delete_tags` entry whose tag equals the local version, per
  manifest; a failed tag-keyed fetch narrows the patch deletes to nothing
  (deprecated list and old-only paths still apply, no identity is carried).
  Otherwise — including a `-202`/failed local build, where the run *is*
  plain repair — today's union-all-tags repair sweep applies unchanged.
  Under `--update` the stale list also gains the old-only paths (in the old
  manifest, absent from the live manifests) as a third input; the existing
  live-manifest subtraction makes that exact. Path scope still applies at
  the sweep sink.
- **Degradation, never refusal.** With no old manifest available in effect
  (fresh install, local build `-202`/failed, or zero usable old files) the
  trusted set is empty by construction and the run is plain repair — same
  plan, writers and sweep. It warns once ("--update: no old manifest
  available; degrading to repair planning"), still emits `trusted=0` /
  `trusted_bytes=0`, and `local_manifest=unavailable` already covers the
  `-202` case on the data plane. No new exit class.
- **Fingerprint bit.** `update_trusted` is fingerprinted
  (`CONFIG_REVISION = 2` — see [fast resume](fast-resume.md)): `--resume`
  restores it, a differing bit is a named `differences` mismatch, and
  trusted files never become recorder rows (recorder exclusion in
  [fast resume](fast-resume.md)), so a later `--check-only` still catches a
  corrupt trusted file.

`SUMMARY trusted=` is the files skipped unread by this rule;
`trusted_bytes=` is the Σ of their planned sizes (saturating). Both appear
only under `--update` — including on `--print-plan` and degraded runs, at
their computed (`0`) values.

## Patch executor

**Opt-in (`--patch`), explicit temp mode only, staging-backed; no
fingerprint bit, no new `SUMMARY`/`PLAN`/plan-out key.** When the
server offers patch diffs for the installed version, a planned file
may be rewritten from a diff slice instead of downloading its
chunks; every refusal downgrades that file to the chunk writers
exactly as an unpatched run. These are the shipped gates, stated
once here: candidate derivation is `derive_patch_candidates` in
`src/repair/plan.rs`, the bundle resolution is `fetch_patch_bundles`
in `src/repair/execute.rs`, and the per-file gates are
`attempt_patch` in `src/repair/file/patch.rs`. The applier itself is
the internal `app/hdiffpatch` crate
(`girpr_hdiffpatch::apply`): girpr-internal slice machinery with no
girpr policy types, so its hostile-input surface is vector-tested
without the repair pipeline. Ownership is split that way round: the
executor owns eligibility, gates, ceilings and publish; the crate
owns only the slice mechanics (crate `lib.rs` header). Its existing
internals — header parse, shared-stream section readers and factory,
RLE decoder, varint readers — are exposed `pub` as workspace-internal
API with unchanged signatures and semantics and no stability promise;
`apply`'s three-stream contract is otherwise exactly as before. No
multi-section source, streaming stepper, or in-place planner ships:
per-section fetching, in-memory bundles, and in-place patching are
deferred future optimizations (see simplifications below), to be
evaluated and possibly designed-for with a redesigned internal API
at that time.

- **Eligibility (a conjunction).** Patching is eligible iff **all**
  hold: `--patch` is passed; `--repair-mode temp` was requested
  explicitly (`auto` — including targets it would resolve to temp
  per file — `inplace` and `discard` never patch; no per-file mode
  probing at derivation); and a staging store is available
  (`--staging-dir` configured — a present-but-invalid store keeps
  refusing the whole run under the
  [Staging store](#staging-store) validation, unchanged). Plus, as
  before: a local version is known and belongs to
  `effective_package(meta).diff_tags` — the launchers' gate (Starward
  [`ChunkUpdateStep.cs`](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Step/ChunkUpdateStep.cs#L48)
  in `reference-projects/Starward` @
  `ae5fcf9759289d86950ec486cf0daeb9a73616cc`) — in a mode that
  dispatches repair units at all (read-only, `--print-plan`,
  `--purge-only` and `--stage-only` derive nothing). Any failed
  conjunct derives nothing: no candidates, no bundle plans, no
  second disk-plan pass, no store lookups or downloads — the run
  takes the chunk path exactly as an unpatched run and it is never
  a run error. Exactly one warning per run, only when `--patch` is
  on, a patch build is on offer for this install (a fetched build,
  a unit-dispatching mode, a known local version in `diff_tags`),
  and the mode/staging conjuncts fail, naming the failed conjunct
  (`repair-mode` / `staging-dir`); a flag-off run is completely
  silent, and a read-only/`--stage-only`/`--print-plan`/
  `--purge-only` run, a run with no build on offer, and an
  unknown-version run derive nothing silently for those earlier
  reasons. `--patch` is environmental like `--staging-dir`: never
  fingerprinted (`CONFIG_REVISION` stays `2`) and never restored
  under `--resume` — a resumed run re-supplies the flag and the
  store, while temp-ness itself is restored from the fingerprinted
  `repair_mode`. Patching never changes what a verified row means
  (every published byte passes the same whole-file gate), so no
  fingerprint bit is owed. The executor dispatch re-checks
  `repair_mode == Temp` defensively, before any temp sibling
  exists. The manifests still ride the one `getPatchBuild` fetch
  the deletes already needed — that fetch is **not** gated on the
  flag (it feeds patch deletes in every mode that fetched it, and
  none in the modes that never did: `--print-plan`, `--check-only`,
  `--stage-only`). Derivation runs against the **filtered** plan,
  after the fast-resume survivors and the `--update` trust filter,
  so a trusted file — never a unit — is never a candidate.
- **Build and candidate gates.** A declared `diff_download.encryption`
  other than `""`/`"0"`/`"none"` makes the whole patch build ineligible
  (warned once). A declared compression other than `""`/`"0"` is warned
  once and not gated: slices are then expected compressed and the raw
  applier refuses them per file, which is the fallback. Per candidate,
  the first diff entry carrying the local tag decides (first candidate
  per path wins across manifests); `patch_mode` outside `{0, 2}` is
  excluded, mode 1 included. Target and rename-source spellings are
  `clean_rel`-validated at derivation — an escaping spelling drops the
  candidate with a warning and is never handed to a filesystem open.
- **Bundle addressing and fetch.** `diff_download.url_prefix` + a diff
  file's `id` names one bundle object; `diff_offset`/`diff_length`
  slice into it, and `diff_file_size`/`diff_file_md5` declare the whole
  object (Starward's whole-object download in
  [`ChunkStepBase.cs`](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Step/ChunkStepBase.cs#L167)
  and its slice-or-range read in
  [`ChunkUpdateStep.cs`](https://github.com/Scighost/Starward/blob/ae5fcf9759289d86950ec486cf0daeb9a73616cc/src/Starward.GameInstall/Step/ChunkUpdateStep.cs#L168)
  L168-L183, both @ `ae5fcf9759289d86950ec486cf0daeb9a73616cc`; Collapse
  reads the same fields as whole-`PatchName`-file size/MD5 plus
  offset/length
  ([`SophonPatchAsset.Download.cs`](https://github.com/CollapseLauncher/Collapse/blob/15fdeb1c64f03d9b8994d8660cbf68fd627f15e4/Hi3Helper.Sophon/SophonPatchAsset.Download.cs#L114)
  L114, @ `15fdeb1c64f03d9b8994d8660cbf68fd627f15e4`); a metadata-only
  live `hk4e_global` probe on 2026-12-15 sampled 150 diff entries and
  found 145 with `diff_file_size > diff_length`, the declared slices
  tiling each sampled bundle exactly to its declared size). The
  bundle's staging identity is `IdentityKey(Md5::try_parse_hex(diff_file_md5), diff_file_size)`,
  decided at derivation grouping time: every candidate referencing
  one `(url_prefix, diff_id)` bundle must agree on
  `(diff_file_size, diff_file_md5)` (parsed, so hex case does not
  matter). Disagreement, an unparseable/empty MD5, or a negative
  size makes the bundle **unstageable**: warned once per bundle at
  derivation, never downloaded, no slices — its files fall back to
  chunk writing. (Store eligibility therefore always implies a
  declared, parseable bundle MD5.) The identity carries no
  package/build/biz: a bundle downloaded by one eligible run is a
  plain `present()` hit for any later eligible run declaring the
  same identity. Each needed bundle is resolved once, in the
  execute half after the pre-stage pass and before the unit window,
  still under the held store lock:

  1. **Pre-filter (validate before download).** The bundle is
     touched only if at least one referencing candidate passes, in
     cheap-to-expensive order: (a) its slice beats the unstaged
     chunk-download estimate (`nonneg(diff_length) <
     est_file_download_bytes(file, local_map.get(rel), None)` — the
     executor's exact spelling); (b) the filtered-plan disk figures
     (`patch_disk`) have a figure for its file (no figures, no
     patch — as in the executor); (c) its mode-2 source is intact:
     named sources `clean_rel`+`resolve_rel`-resolved, regular,
     exact declared size, streamed MD5 equal — the executor's exact
     logic through the shared `resolve_patch_source` /
     `open_and_verify_source` helpers in `patch.rs`. Mode-0 literals
     and mode-2 empty-old diffs pass with no source read. The
     streamed reads run inside one `spawn_blocking_traced` task
     (never on async runtime threads), sequential per bundle — the
     first passing rel decides it. Executor gates stay
     authoritative: `attempt_patch` re-resolves and re-verifies, so
     a source swapped between pre-filter and attempt is refused
     there.
  2. **Store hit** (`store.present(key)`, authoritative under the
     lock — the plan-time enumeration snapshot is not consulted
     for bundles): the blob is verified before slicing — metadata
     length exactly the declared size, then one streamed MD5
     against the identity (always declared for a stageable bundle;
     the executor re-digests the whole bundle per candidate file
     anyway, so one pass here is not a new cost class). A mismatch
     (rot, a chunk frame at this key, a hand edit — a torn publish
     cannot plant one: publish is a rename of a gated temp) unlinks
     the blob as corrupt (`unlink_corrupt`, the chunk consume
     seam's self-heal) and falls through to the miss path in the
     same pass; an unverifiable blob (stat/open/digest I/O, a
     non-regular file) instead warns once and cuts no slices.
     Verified slices are cut at `store.blob_path(key)` per rel
     whose bounds fit the verified length (same checked arithmetic
     as a fetched bundle). No download, no ceiling reservation.
  3. **Miss:** reserve `nonneg(declared_size)` on the live download
     meter — refusal trips `StoppedBy::Download` and stops the run
     (exit `5`, `SUMMARY stopped=--max-download-bytes`, existing
     wording), never a fallback. Stream via `stream_raw_file` into
     a `ClaimedTemp` claimed in the blob's shard directory (the
     stage-temp shape, so orphans are swept by the next writable
     prepare). Settle the reservation by consumed bytes on every
     outcome. Gate before publish: written bytes exactly the
     declared size, flushed + `sync_all`, whole-bundle streamed
     MD5 equal to the declared digest. Then `store.publish(...)`.
     Any failure warns once per bundle, drops the temp unpublished,
     and leaves its files sliceless for chunk writing — it never
     fails the run.

  Published bundles **stay** in the store after the run (no
  window-end deletion; no eviction beyond manual store deletion,
  like chunk blobs). There is no run-scoped bundle temp anymore.
- **Per-file gates, in order** (any refusal is a chunk fallback with the
  temp sibling deleted and the target untouched): a fetched slice whose
  length equals the candidate's `diff_length`; the slice wire smaller
  than the file's unstaged chunk-download estimate; a filtered-plan
  disk figure existing for the file (no figures, no patch); the source
  gate for mode 2 — `original_file_name` when declared, else the planned
  path itself when a nonzero original size is declared, else an empty
  old stream — verified regular, exact size, streamed MD5 (the same
  shared helpers the pre-filter ran; this revalidation is
  authoritative); the diff-file MD5 over the whole slice source file
  when declared — for store-sourced slices always declared, and the
  authority over a store blob's bytes per file, behind the fetch
  half's hit verification above (a blob swapped between hit
  verification and attempt is refused here, never a wrong byte);
  and mode/magic
  agreement (below). A file already correct is left to the writers'
  skip gate without an attempt.
- **CopyOver table.** Mode 0: the slice *is* the file, copied verbatim
  (the promote gate still applies). Mode 2 with the `HDIFF13&` magic:
  the raw-section applier against the verified source (empty when none
  is declared). Mode 2 without the magic and compressed sections (the
  applier is raw-only) fall back. Mode 1 and any other mode never
  reach this table — derivation excludes them (above), so they take
  the chunk writers with no attempt and no fallback counter.
- **Ceilings.** A tripped write ceiling mid-apply is a run stop, not a
  fallback (the temp is deleted; chunk writing would only spend more
  against the tripped meter), and the verified-write settle fires at
  promote exactly as for chunk writers. A tripped download ceiling at
  bundle fetch stops the run likewise (above).
- **Publish, renames, deletes.** Output lands through the temp sibling
  beside the *target*, whole-file-gated at promote and renamed over it;
  the source is read-only throughout. A renamed-away old path is
  **not** deleted by the executor: patch publish happens inside the
  unit window, and server deletes plus the stale sweep run after,
  exactly as today — the sweep owns the old path if it names it. Delete
  lists derive from the same single fetch, unchanged.
- **Staging.** Bundles share the store's blob namespace (below):
  published only by a consuming, patch-eligible repair that
  downloaded them, gated before publish. `--stage-only` /
  `--predownload` runs and the pre-stage pass never derive,
  fetch or publish bundles — stage-only stays chunk-only.
- **Reporting.** No new keys anywhere: plan figures remain the chunk
  estimates `--plan-out` has always published, and savings surface only
  in the actual `download_bytes`. The observable surface is the internal
  diagnostics counters `patch_applied` / `patch_fallbacks`, the
  per-refusal warn line, and the single derivation warn when
  `--patch` is on, a build is on offer, and the mode/staging
  conjuncts fail. With
  patching ineligible for any reason, every pre-existing
  `SUMMARY`/`PLAN`/plan-out surface is byte-identical.

## Deliberate simplifications

**Deliberate simplifications (do NOT "fix" without reading the linked code).**
S1 no manifest cache in `game_dir` (`sophon/`, `src/repair/phases/manifest.rs`) · S2 same-file-only chunk reuse
(`src/repair/file/mod.rs`, `sophon::build_local_chunk_map`) · S3 no staging-store eviction policy —
temp sweep under the lock and corrupt-unlink only; stale blobs are reclaimed by deleting the
store manually (`app/staging/`; see [Staging store](#staging-store)). The purge keep
rules are stated once by `classify_purge_path_visible` in `src/repair/purge.rs`
(rule-2 entries: `purge::keep_set` there, the fast-resume record pair among
them — see [fast resume](fast-resume.md); the cleaned blacklist is a separate
keep input (`purge::plan_purge`)). Version parse is last-match-wins
(`util::read_game_version`; the Starward parse is evidenced in
[repair findings §1](repair-findings-and-verdict.md#1-how-each-launcher-discovers-the-file-list)).

**Patch executor simplifications** (see [Patch executor](#patch-executor);
every item below falls back to chunk writing per file, never a run
failure). Live-shape evidence behind the triggers (metadata-only probes,
2026-12-14/15): GI serves raw-section HDIFF13 (`compression=0`, literal
CopyOver) with `encryption=0` on every probed game; HSR and ZZZ already
serve `patch_mode=2` with per-section zstd; HI3 has no patch path;
`patch_mode=1` and SF20 are unobserved anywhere.

- zstd-compressed sections — the crate is raw-only by design (its
  internal section factory refuses every non-raw shape); revisit when
  girpr gains a second game or GI flips `compression` to `1`, as a
  future optimization needing its own evaluation.
- Other compressTypes (zlib/lzma/bzip2/lz4…), SF20 (`HDIFFSF20`), W26
  window and HDIFF19 directory diffs, bsdiff4/VCDIFF — unsighted in this
  service (single-file Sophon slices only); revisit on a captured slice
  header or magic naming one, or a service shape change.
- Diff creation — nobody: the crate is an applier only. In-diff
  checksums — HDIFF13 has none; the source/target MD5 gates are the story.
- Multi-threaded patching — revisit on measured need only. In-place
  patching — nobody: the temp sibling + rename stands.
- `patch_mode=1` semantics — unobserved; excluded at derivation
  (chunk writing, no attempt); revisit on a live capture.
- Encrypted diffs (`encryption=1`) — a declared encryption makes the
  whole patch build ineligible (chunk writing); revisit on a live
  capture plus a known scheme.
- Whole-bundle objects only: bundles live in the staging store and
  slices are never fetched per-slice by `Range`; revisit on a
  measured disk/wire need. The validate-before-download pre-filter
  still does not probe the target file, so the rename-source-intact
  + target-already-new case can still download a bundle the
  executor then never applies (dispatch skips already-correct
  targets); revisit if wasted bundle bytes measure meaningful.
- Validate-before-download reads each download-worthy mode-2
  source twice on the happy path (the pre-filter's streamed MD5,
  then the executor's authoritative revalidation), and a store-hit
  bundle pays the pre-filter read too (`present()` is checked
  after source pre-filtering, the plan's step order). The reads
  run sequentially in one blocking-pool task before the unit
  window — the first passing rel decides its bundle, but a bundle
  no rel passes hashes every candidate source, serially, before
  the window starts. Accepted cost for an opt-in optimization;
  revisit on a measured window delay or candidate-count growth
  (a shared verified-handle hand-off, or checking `present()`
  first, are the obvious next steps).
- In-memory bundle streaming is deferred: bundles observed live
  were 44–71 MB and are unbounded in principle, so until the
  staging-dir requirement can go away, bundles are file-backed in
  the store (payloads far larger than RAM are the reason the store,
  not memory, is the home). Revisit only on a measured disk/wire
  need, as a future optimization needing its own evaluation —
  today the executor's seam is the file-backed `PatchSliceSource`
  plus `SliceClip`, and the internal applier API may be redesigned
  at that time. Nothing here ships per-section fetching, lazy
  section opening/dropping, or an in-memory section source.
- No upstream sliding cache windows in the applier: upstream
  `TStreamCacheClip` sections each carry a fixed sliding cache
  window refilled in chunks, but the crate's `SectionReader`
  seeks the shared diff stream on every read (per byte for
  varints) with no input cache (`app/hdiffpatch/src/apply.rs`).
  Semantically equivalent — the cost is only seek/read syscall
  churn over a file-backed slice (free over an in-RAM cursor).
  Revisit on a measured seek/read cost over file-backed slices,
  as an optimization needing its own evaluation; upstream source
  is vendored at `reference-projects/HDiffPatch`
  (`libHDiffPatch/HPatch/patch.c`).
- The whole-bundle MD5 is re-digested per candidate file sharing a
  bundle (local streaming cost, accepted for v1); revisit on a measured
  digest cost — a verify-once cache would need shared per-run state.
- The estimate gate uses the unstaged chunk estimate (staged exclusion
  is not threaded into the patch attempt); revisit if a staging run
  measures the choice wrong.
- Rename chains beyond the read-only `original_file_name` source plus
  the post-window sweep (GI measured 0 renames on both measured pairs);
  revisit on a second measured pair showing chains. Selection is
  tag-membership only, with no single-`diff_tags` assumptions; revisit
  second-from-tag behaviour on captured evidence.
- Generalising girpr past GI (`Region` → game descriptor) — prerequisite
  owned by a future second-game plan, not by the applier.
- `SUMMARY`/`PLAN` patch keys — revisit when a consumer appears; today
  the internal `patch_applied`/`patch_fallbacks` diagnostics counters
  and the per-refusal warn line are the surface.
