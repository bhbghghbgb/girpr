# girpr machine contracts

The single full owner, in the living documents, of `girpr`'s exit-code and `SUMMARY` semantics and the machine-readable contracts around them. Values are owned by the generating code — exit numbers by `RunExit` (the `define_exit_table!` invocation in `src/config.rs`, macro in `crates/cli/src/exit_table.rs`), `SUMMARY` key spelling and tail order by `conditional_extras` in `app/report/src/summary.rs`, flag spellings and defaults by `--help` (`src/cli.rs`, pinned in `tests/cmd/help.trycmd`) — and are quoted here only where the semantics need them. The operator summary is in the [`girpr` manual](../../README.md); other documents point here rather than restating these contracts.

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
  fails fatally prints `FATAL` instead and has no `SUMMARY` (see the action graph in
  [development](development.md)).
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
  not about installs whose contents changed: verification-state files
  (`Persistent/*_versions_persist`, names ending `_revision` plus
  `res_revision_eternal`, `ChannelName`, `ScriptVersion`, `PatchDone`,
  `base_res_version_hash`, `cache_versions*`, `ctable.dat`,
  `ctable_streaming.dat` and the root `pkg_version`) are kept for every
  run, so they never appear in `deleted_extra_bytes`. No flag is involved.
  An **always-on stale-file sweep** runs in the prerequisite phase: it
  deletes the union of the `getGameDeprecatedFileConfigs` names and every
  delete tag in the selected `getPatchBuild` patch manifests, minus any path
  still present in the live chunk manifests. The patch-build fetch is
  best-effort — a failed fetch only warns — and the sweep is skipped by
  `--check-only` and `--print-plan`, listed under `--dry-run`, and also run
  under `--purge-only`. A name the files-cleanup's keep rules protect
  (`config.ini`, `pkg_version`, verification-state files, blacklisted paths)
  survives the sweep too. Its bytes count into `deleted_extra_bytes` and are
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
  no directory created, no `_tmp` opened, no file deleted. They never trim the
  work list; under `--include` they are a *check on* the selection, which is why
  the two flags are not redundant. `--max-files N` with exactly N planned files
  passes (`> N`, not `>= N`). One exception to "nothing is written": a
  **runtime** hard stop, which fires mid-flight by definition. It leaves the work
  it had already done in place — under `--repair-mode temp` that is a `*_tmp`
  file, and resume-by-length makes the next run resume rather than restart; in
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
  calls — `purge::plan_purge` decides, `purge::apply_purge` acts —
  (expected set = live-manifest paths + `config.ini` + the in-install
  `girpr.lock` + the root `pkg_version` + the fast-resume record pair (see
  [fast resume](fast-resume.md)) + the cleaned blacklist +
  the numbered `audio_lang_<n>` scan list and the closed locale set of
  `Audio_<lang>_pkg_version` names + the verification-state markers
  `*_versions_persist`, names ending `_revision` plus `res_revision_eternal`,
  `ChannelName`, `ScriptVersion`, `PatchDone`, `base_res_version_hash`,
  `cache_versions*`, `ctable.dat`, `ctable_streaming.dat`, all kept for every
  run. A plain purge-enabled run (no `--with-persistent`) also keeps both
  placements of every row listed in the on-disk mirrors
  (`<exe>_Data/Persistent/res_versions_persist`, `data_versions_persist`,
  `silence_data_versions_persist`, published by an earlier run or by the
  game), so hotfix files survive a later plain cleanup; a `Persistent/`
  candidate no readable mirror lists still purges, with a warning naming
  `--with-persistent --purge-only`;
  **everything not kept by the rules purges**, incl. temps, exe, logs,
  `ScreenShot/`, `*versions_remote*` and `VideoAssets/*.tmp`). The whole plan is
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
[repair findings](../01-repair-findings-and-verdict.md) and
[Rust implementation plan](../03-repair-rust-implementation-plan.md).

## Deliberate simplifications

**Deliberate simplifications (do NOT "fix" without reading the linked code).**
S1 no manifest cache in `game_dir` (`sophon/`, `src/repair/phases/manifest.rs`) · S2 same-file-only chunk reuse
(`src/repair/file/mod.rs`, `sophon::build_local_chunk_map`). The purge keep-set is
`purge::keep_set` — see the purge bullet above and [fast resume](fast-resume.md) for its entries; the cleaned blacklist is a separate keep input
(`purge::plan_purge`). Version parse is last-match-wins
(`util::read_game_version`, Starward parity).
