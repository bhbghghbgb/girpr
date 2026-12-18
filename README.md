# girpr — GI low-disk repair patcher

Brings a possibly-corrupt, possibly-any-older-version GI install to the
current live version with minimal extra disk. **Unattended by design:**
args in, exit code + `REPORT`/`SUMMARY` stdout lines out, no UI.

Core = a **Starward-style repair-in-chunk-mode core** (version-agnostic
latest-build repair, per-file verification, a whole-file MD5 gate) **+ Collapse's
extra-file purge** as a pre/post phase. Girpr's default in-place write and its
same-file chunk reuse are girpr's own choices, not current Starward parity: new
Starward repair assembles a `.tmp` and moves it over the target, salvaging nothing
from the installed file. The evidence and verdict behind that pairing live in
[repair findings](docs/girpr/repair-findings-and-verdict.md).

## Quickstart

Build, preview, then run — preview and verify-only runs write nothing, so they
are the safe first step on a real install.

```powershell
cargo build --release
# Preview (writes nothing)
.\target\release\girpr --game-path "D:\Genshin Impact game" --biz hk4e_global --purge-after --dry-run
# Verify only; exit 4 if damaged
.\target\release\girpr --game-path "D:\Genshin Impact game" --biz hk4e_global --check-only
# Repair + purge extras
.\target\release\girpr --game-path "D:\Genshin Impact game" --biz hk4e_global --purge-after --jobs 4
```

Then read the run's last stdout line, `SUMMARY`, and its exit code: the exit
class tells you whether the run finished, was refused before any work, was
stopped part-way by a ceiling, or failed (see [Outputs](#outputs-records-exit-codes-and-summary)).
Progress ticks (`PROGRESS …`) arrive during the run; `SUMMARY` is always last
on success and refusal. Full semantics are in
[machine contracts](docs/girpr/machine-contracts.md).

**Manual verification (operator step, not a repository test).** With a real
install, run `--with-persistent`, copy the game directory to a second machine and
launch it **once** there, then confirm that the game neither re-verifies nor
re-downloads hotfixes (`res_revision == res_revision_eternal`, no
`*versions_remote*` or `VideoAssets/*.tmp` leftovers).

## Documentation

Developer/agent documents are indexed in [`docs/README.md`](docs/README.md).
For `girpr` itself, the contracts behind this manual live in
[machine contracts](docs/girpr/machine-contracts.md) (exit/`SUMMARY` semantics),
[fast resume](docs/girpr/fast-resume.md) (the session-record format) and
[development](docs/girpr/development.md) (entry-point map and testing
mechanics); the derived visual flow is the
[repair-flow atlas](docs/girpr/repair-flow.md).

## Requirements and build

- A **stable Rust toolchain**, pinned to an exact release by `rust-toolchain.toml`
  at the repository root. There is no MSRV floor: edition 2024 is the only
  language requirement. The pinned version can be bumped deliberately whenever a
  newer release is needed, never a cap on newer language features or library
  versions. Network to HYP + Sophon CDNs (production runs only).
- Game dir (read/write); free bytes ≈ `jobs × largest file` **growth**
  beyond the game (0 for a same-size repair — the in-place path writes only
  the wrong bytes). `--repair-mode temp` needs the whole file instead.

`cargo build` and `cargo test` at the workspace root build the product
(`girpr`). The dev tools (`gircap`, `girsync`, `girsync-cache-json`)
are workspace members but not default members, so a root command does not
compile them; check them explicitly when working on them (see
[development](docs/girpr/development.md)). `--workspace` is the
everything command. Compiler checks and the test gates are developer
mechanics, stated in [development](docs/girpr/development.md).

## Flags

`girpr --help` owns every flag's spelling, default and description; the help
text is generated and pinned by `help_output_matches_the_expected_render` in
`tests/cli_contract.rs` (against `tests/fixtures/help_long.txt`), and this
manual does not restate its values. The table below is an index of what each
flag is for; run `--help` for the exact contract of any one flag.

| Flag | Meaning |
|---|---|
| `--game-path <DIR>` | Install dir (`config.ini`, `*_Data`, …). Required. An empty or whitespace-only value is a usage error (exit `1`); spell `.` explicitly to mean the current directory |
| `--biz <BIZ>` | `hk4e_cn` \| `hk4e_global` \| `hk4e_bilibili`. Required unless `--resume`, where it comes from the recorded fingerprint |
| `--fast-resume` | Record this run's verified files so a later flagged run can skip re-reading them; composes with every other flag. See [Fast resume](#fast-resume) |
| `--resume` | Resume from the recorded session; every output-affecting value comes from the record. See [Fast resume](#fast-resume) |
| `--audio <LANG>`… | Repeatable audio languages to keep; omitted keeps the current scan file (`en-us` only when it is absent); `none` = game-only. Case-insensitive, `_` accepted for `-`; display names also work |
| `--jobs <N>` | Concurrent **files**. With `--chunk-window`, peak in-flight writes can reach their product — size that product on HDD, not each flag alone. A value above `MAX_JOBS` (`src/cli.rs`) is a usage error; `--io-threads` is a deprecated alias |
| `--chunk-window <N>` | Concurrent **chunk writes inside one file** for a disjoint staged layout. Bounded; an out-of-range value is a usage error |
| `--purge-after` / `--purge-before` | Run the files-cleanup after / before repairing. Same cleanup, different timing (before frees repair space) |
| `--include <GLOB>` | Repeatable. Only act on paths matching this glob (`/`-separated, relative to `--game-path`, case-insensitive; `*` also crosses `/`). Non-matching paths do not exist to the run: not repaired, **not deleted**, and `config.ini` is not bumped. Empty, trailing-`/` and `..` globs are usage errors |
| `--exclude <GLOB>` | Repeatable. Treat matching paths as nonexistent; beats `--include`. Same spelling rules as `--include`. A content glob such as `mods/*` hides the files under `mods` but not `mods` itself, so an empty `mods` directory is still visible and may be swept |
| `--max-files <N>` | Refuse (exit `5`) if the plan touches more than N files, checked after `--include`. `0` is a valid ceiling |
| `--max-delete-bytes <N>` | Refuse (exit `5`) if the files-cleanup would delete more than N bytes, checked before any work and again on the post-repair pass; the always-on stale sweep is charged the same way on its own total. Out-of-scope paths are never candidates. If a ceiling is set and the purge plan is incomplete (`purge_errors>0`), the run refuses (exit `5`) instead of deleting against a lower bound |
| `--max-download-bytes <N>` | Refuse (exit `5`) if the plan's estimated chunk downloads exceed N — an upper bound without `--scan` — and hard-stop mid-flight if reuse falls back beyond the estimate. Does not bound metadata or manifest traffic |
| `--max-write-bytes <N>` | Hard-stop mid-flight (exit `5`) once N bytes have landed in the install — the live disk cost |
| `--max-verified-download-bytes <N>` | Hard-stop mid-flight (exit `5`) on the *settled* download figure: bytes of files actually repaired, retries uncounted |
| `--max-verified-write-bytes <N>` | Hard-stop mid-flight (exit `5`) on bytes written from sources that passed their gate |
| `--repair-mode <auto\|inplace\|temp\|discard>` | How each file is written. See [Write modes](#write-modes-and-disk-use) |
| `--max-global-mem-budget-bytes <N>` (alias `--max-mem-budget-bytes`) | Cap the RAM all in-flight jobs may hold at once. A job that cannot charge its bytes waits until jobs that finish release enough; the wait never demotes it. `0` admits nothing, so every job takes its zero-RAM path |
| `--max-job-mem-budget-bytes <N>` | Cap the RAM one job may hold while repairing one file: the repair tier is chosen against it, and a file whose preferred tier needs more is repaired in bands within the cap. `0` repairs with no staging (live-copy/download only). Defaults to `--max-global-mem-budget-bytes` when that is given — with only that global cap set, a banded file can charge up to ~the whole pool and banded files serialize, so set this to about the global cap / jobs for banded parallelism |
| `--scan` | Read the whole install once, in the plan phase, so the plan's download/damage figures are exact. Costs a full read of every planned file |
| `--with-persistent` | Opt in to the dispatcher + `Persistent/` tier. See [Persistent tier](#persistent-tier) |
| `--staging-dir <DIR>` | Content-addressed chunk blob store, outside `--game-path` (overlap refused). Consumed during repair/update, populated by `--stage-only` and a pre-stage pass. Never fingerprinted. See [Staging](#staging) |
| `--stage-only` | Stage the distinct missing blobs into `--staging-dir`; touch no game file. Requires `--staging-dir`; one run mode only. See [Staging](#staging) |
| `--predownload` | With `--stage-only`, stage the branch's `pre_download` package instead of live `main`. Refused on every other run. See [Staging](#staging) |
| `--update` | Update operation: trust files whose whole-file identity is unchanged between the old and live manifests and skip them unread. Conflicts with `--check-only`/`--purge-only`. See [Update](#update) |
| `--patch` | Opt in to patch-diff repair. Runs only with explicit `--repair-mode temp` **and** `--staging-dir` (bundles live in the store); missing either, the run falls back to chunk repair (one warning names the missing conjunct when a patch build is on offer for your version). Never fingerprinted — re-supplied under `--resume` like `--staging-dir`. See [Update](#update) |
| `--check-only` | Verify size+MD5 and write nothing; exit `4` if damaged. One run mode only (see below) |
| `--purge-only` | Files-cleanup + post-phase, **no repair**, and `config.ini` is not bumped. The inverse of `--check-only`; one run mode only |
| `--fail-fast` | Cap each file at a single attempt and abort the run on the first failed file |
| `--dry-run` | Log the actions (including the stale sweep, audio move and cleanup); write nothing |
| `--print-plan` | Print the whole plan and exit `0` without repairing, purging or bumping anything — but it still fetches the manifest, and a tripped ceiling still refuses. One run mode only |
| `--plan-out <FILE>` | Write the per-file plan as JSON. Works with or without `--print-plan`; write it outside `--game-path` when combining it with a purge, or the same run's re-plan deletes it |
| `--output <text\|json>` | One human `key=value` line per record, or the same records as NDJSON. Stdout only |
| `--log-level <LVL>`, `--log-file-level <LVL>`, `--log-file <FILE>`, `--no-log-file` | Logging controls. See [Logging](#logging), which is their full statement |
| `--hyp-base <URL>`, `--sophon-base <URL>` | Point the metadata APIs at another base (overrides `GIRPR_HYP_BASE` / `GIRPR_SOPHON_BASE`) |

`--check-only`, `--purge-only` and `--print-plan` are one run mode only:
combining any two is a usage error (exit `1`); `--dry-run` still composes
with each. `--print-plan --dry-run` is just `--print-plan`. `--stage-only`
is likewise a run mode only: it cannot combine with `--check-only`,
`--purge-only`, `--purge-before`/`--purge-after`, `--resume`,
`--fast-resume` or `--with-persistent`, and it requires `--staging-dir`;
`--predownload` in turn requires `--stage-only`. `--update` is not a run
mode: it conflicts only with `--check-only` and `--purge-only` and composes
with `--print-plan`, `--dry-run`, `--scan`, the purge flags and staging.

`--hyp-base` / `--sophon-base` redirect the **metadata calls only**. Manifest
and chunk URLs come from the `url_prefix` inside the response *bodies*, not from
the configured base, so a local mock must return bodies pointing at itself.
The same validation applies to `GIRPR_HYP_BASE` / `GIRPR_SOPHON_BASE`: a
present-but-empty, whitespace-only, non-http(s), or non-UTF-8 env value is a
usage error naming the variable, never a silent fall-back to production; an
explicit flag wins and the env var is then not consulted at all.

### Text values in `--output`

With `--output text`, a value is written bare — never quoted or escaped — so a
value that itself contains one of its record's own `key=` tokens is ambiguous
to a parser. Use `--output json` when a value may contain one, because the JSON
plane always carries each string value as a quoted string.

## Outputs: records, exit codes and `SUMMARY`

Stdout is a **record stream: one record per event**, in a fixed order —
`REPORT …` once after metadata, then `PLAN …` when `--print-plan` asked for
it, then zero or more `PROGRESS …` ticks, then `SUMMARY` last. A run that
fails fatally prints `FATAL` instead and has no `SUMMARY`. `--output json`
emits the same records in the same order as NDJSON objects, each carrying an
`event` name. Diagnostics (`tracing` logs) stay on stderr; the data plane is
stdout.

Exit classes (the numbers are generated by `RunExit` in `src/config.rs`; full
semantics and rationale are in
[machine contracts](docs/girpr/machine-contracts.md)):

| Exit | Class | Meaning |
|---|---|---|
| `0` | ok | The run did what was asked (check-only: intact; `--help` exits here too) |
| `1` | usage/config | Bad flags or configuration; clap's default is remapped here so it cannot collide with metadata failure |
| `2` | metadata/network | Server, manifest or network failure, including a malformed manifest refused at plan time in every mode |
| `3` | write/verify | A file failed to write or verify, a live lock is held by another run, or an environment failure. Per-file failures still emit `SUMMARY`; a fatal failure emits `FATAL` only |
| `4` | check-only | `--check-only` found damage |
| `5` | limit | A manually requested ceiling bound the run. A **refusal** writes nothing; a **runtime hard stop** leaves partial work in place and the next run re-verifies and continues |

`SUMMARY` always carries `total=… skipped=… repaired=… failed=… download_bytes=… deleted_extra_bytes=… exit=…`.
Conditional keys are appended **only** when their flag is active, so an
unflagged run's line is byte-identical to one that never passes them;
`limited=1` marks a ceiling refusal or stop, `scoped=1` a path-scoped run,
`config_bumped=0` says `config.ini` was deliberately not advanced, and
`download_bytes` counts the bytes of files actually repaired (the traffic
figure, when a ceiling is active, is the paired `…_spent` key). The full key
semantics, including which key appears under which flag, are in
[machine contracts](docs/girpr/machine-contracts.md).

Check `local_manifest=unavailable` before comparing byte totals: it means the
local-reuse lookup could not be served, every chunk downloaded, and the run
still exits `0` — correct, just expensive.

## Logging

The shared log policy — where the file goes, how loud each sink is, the
environment seams and the failure mode — is declared once in
[`crates/log/src/plan.rs`](crates/log/src/plan.rs) (crate intro in
[`crates/log/src/lib.rs`](crates/log/src/lib.rs)) and shared by `girpr`,
`gircap` and `girsync`; `girsync-cache-json` reaches it only through
`girpr-cli`'s usage-error shim. This binary's console/file layers and their
worker are in [`src/logging.rs`](src/logging.rs). Module boundaries are not
restated here: the entry-point map in
[development](docs/girpr/development.md) is the module map, and each leaf's
header states what it owns and what stays with its caller. Flag
spellings/defaults are owned by `--help`; this section is the full operator
contract for what they do:

- `--log-level` defaults to `info` (console); `--log-file-level` defaults to
  `debug` in a debug build and `info` in a release build, or
  `GIRPR_LOG_FILE_LEVEL` when the flag is absent.
- A release build writes `<exe-dir>/logs/girpr_<timestamp>.log` by default; a
  debug build writes a file only when `--log-file` / `GIRPR_LOG_FILE` names
  one. `--no-log-file` turns it off in any build; naming both it and
  `--log-file` is a usage error (exit `1`).
- `RUST_LOG` adds directives to the console filter; it cannot change this
  program's own level, which `--log-level` owns.
- A log file that cannot be opened is a warning on stderr, never a failure.
- The file is written by a background worker: `flush_log` drains it on the
  exit paths the binary controls, so an external `tail -f` can lag and an
  exit that skips the flush (such as `kill -9`) can lose the tail.
- Third-party `log`-crate records are not forwarded into this binary's
  tracing file or console in girpr builds.
- The format is this binary's own: human-readable text, read with
  `grep 'path=<file>'`; the dev tools write JSON lines.

## Write modes and disk use

1. **In-place repair.** A repair writes only the bytes that are wrong, at the
   offsets they belong at, into the file itself. The peak extra disk is the file's
   **growth**, not its size — so a same-size repair needs **0** extra bytes.
2. Files-cleanup (`--purge-before`/`--purge-after`): delete everything the purge keep rules do not keep (see [machine contracts](docs/girpr/machine-contracts.md#purge)).
3. Skip intact files (size + full MD5): 0 bytes for healthy files.
4. Chunk-level repair: only missing/corrupt chunks fetched; unchanged chunks kept in place, or
   copied from a verified local slice (hash-gated, network fallback).
5. **Resume by verification**: an interrupted run leaves a file that fails the same check, and
   the next run finds the chunks that are already right and rewrites only the rest. No
   `.tmp` artefact and no zip staging; a staging blob store exists only when
   `--staging-dir` is passed (see [Staging](#staging)).
6. Post-phase: deprecated files, audio cache→res move, optional purge, `config.ini` bump.

**The write modes — and how each spends disk:**

| mode | how the file is written | peak extra disk | the property it gives you |
|---|---|---|---|
| `inplace` | the wrong bytes are written into the file, at the offsets they belong at | the file's **growth** (0 for a same-size repair) | the least disk and the least writing, and a rerun that re-verifies and continues |
| `temp` (`--repair-mode temp`) | the repair is assembled in `{path}.tmp` and swapped over the target with an atomic rename | the whole file | **the target file is never modified** — a repair that fails leaves it exactly as it was, and the swap is atomic |
| `discard` (`--repair-mode discard`) | the target is deleted and written from scratch | the file's **growth** (0 when the target is already full size), never a second copy | a file with nothing reusable in it, written without asking the network twice |

These rows are the operator summary. The default (`auto`) resolves per file to
`inplace`, or to `temp` when the target cannot be written in place; the full
per-mode model (bytes written per file, the peak formula, the interrupted
outcome, and the run peak across concurrent files) is owned by the chunk
spec's disk-usage section
([`docs/girpr/repair-chunk-spec.md`](docs/girpr/repair-chunk-spec.md#3-disk-usage-argument-why-minimal)).

The whole-file MD5 is the gate in every mode, `config.ini` advances only when every planned
file verified, and `--scan` reports the exact figures before any of it starts. The two modes
also resume differently, and each in the way that suits it: the in-place path finds the
chunks that are already right and rewrites only the rest, so it has no artefact to resume
from and cannot inherit a corrupt prefix; the temp mode keeps only MD5-validated slices
of the completed `*.tmp` prefix (a corrupt slice falls through to salvage/download) and
continues from there.

v1 gap: expected set = latest Sophon manifest paths plus the dispatcher
persistent paths (live under `--with-persistent`, mirrored rows on a plain
purge run — see [Persistent tier](#persistent-tier)), with no SDK/WPF/plugin zips
(the game launches without them); the full keep rules are in
[machine contracts](docs/girpr/machine-contracts.md#purge). Chunk-repair only: no hdiff
(patch-diff) update, no 7z legacy path and no speed limiter; `--predownload`
only selects the `pre_download` package as a chunk *stage* target (see
[Staging](#staging)) — girpr never writes or clears the launcher's
`predownload=` config key (an existing one is preserved untouched). Reruns are idempotent
(intact skipped, partial files finished by verification, final MD5 re-verified).

## Persistent tier

`--with-persistent` is one **master flag** for the dispatcher → manifest →
marker chain: it publishes the marker block and the mirrors (their names are
owned by the [Persistent tier](docs/girpr/machine-contracts.md#persistent-tier)
in machine contracts) and hotfix **full-file** downloads over HTTP
(primary URL with alternate fallback, gated by size + hash).

Without the flag an unflagged run makes no dispatcher or persistent request
and stays byte-identical — same plan, same `SUMMARY`, same exit codes.
With it:

- a failed persistent file suppresses the marker block and the `config.ini`
  bump (the version bump is always last), as does `--purge-only`, which puts
  no bytes in place;
- under `--purge-only` the dispatcher is still queried and the manifests are
  still fetched and verified, but only as a purge keep input: no marker,
  mirror or version claim is published;
- `--check-only` means more than intact bytes: "intact" includes the
  persistent files *and* the marker block, so stale or missing markers are
  not clean;
- the existing byte/file ceilings also bound persistent bytes.

The markers and root `pkg_version` are kept by the purge on every run, flag
or no flag. A plain purge-enabled run (no flag, hence no dispatcher query)
also reads the mirrors from disk and keeps both placements of every row
they list, so hotfix files from an earlier run survive a later plain cleanup;
the flag remains the way to protect the *live* hotfix set. Stranded
non-patch `.pck`/`.usm`/`.cuepoint` files under `Persistent/` are moved back
to `StreamingAssets/` before `--purge-before`. Full semantics are in
[machine contracts](docs/girpr/machine-contracts.md); the two delivery paths
and their design are in the developer documents indexed by
[`docs/README.md`](docs/README.md).

## Staging

`--staging-dir <DIR>` names a content-addressed store of compressed chunk
blobs, kept **outside** `--game-path` (either-direction overlap is refused).
Only writable runs create it — read-only runs (`--dry-run`, `--check-only`,
`--print-plan`, `--purge-only`) create no directory, lock file or marker and
simply enumerate what is there. The layout is a `girpr-staging.json` marker
(`{"format":1}`), a `girpr.lock`, and
`blobs/<md5[0..2]>/<uncompressed_md5>_<uncompressed_size>.zst` holding the
compressed bytes exactly as served. A blob's key is its decoded identity, so
a blob staged for one target is just bytes another target may gate against
its own manifest; no chunk id, build or version is recorded. The full
contract (validation/exit matrix, lock order, ceilings) is
[Staging store](docs/girpr/machine-contracts.md#staging-store) in machine
contracts.

- **`--stage-only`** downloads the distinct missing-blob set — chunks neither
  locally reusable nor already in the store at plan time — and touches no
  game file: no writes, no purge, no `config.ini` bump, ever. Units tick like
  files; a failed blob is exit `3` (outranking a ceiling stop, exit `5`).
  `--stage-only --dry-run` logs the blobs it would stage and creates nothing.
- **Consumption.** A repair/`--update` run with `--staging-dir` first runs a
  best-effort pre-stage pass over the same missing set (failures warn and
  never change the exit), then consumes blobs where a download would have
  been needed: already-correct → local reuse → **staged blob** → network.
  Staged bytes are gated by decoded size + MD5 exactly like downloaded ones;
  a corrupt blob is unlinked with a warning and that chunk falls back to the
  network (the fallback does not repopulate the store). A consumed blob
  stays in the store for the next run. `--check-only`/`--purge-only` runs are
  inert under staging (the `SUMMARY` staged keys still report `0`).
- **Patch bundles.** An eligible patch repair (`--patch` + explicit
  `--repair-mode temp` + `--staging-dir`) publishes the patch bundles it
  downloads into this same store — raw bundle bytes under the same
  `blobs/<md5[0..2]>/<md5>_<size>.zst` grammar, keyed by the bundle's
  declared whole-object MD5/size — and reuses them by identity on later
  eligible runs, with no re-download. A bundle is downloaded only after
  the local source file has verified intact (a mode-0 literal needs
  no source). `--stage-only` (and
  `--predownload`) and the pre-stage pass never populate bundles; they
  stay chunk-only. Published bundles persist until you delete the store.
- **Stage target.** The default target is `main`. `--predownload` (valid only
  with `--stage-only`) stages the branch's `pre_download` package instead;
  when the branch publishes no such package the run exits `2`. A behind-live
  local version is allowed with a warning naming all three tags — chunk
  staging is any-version, and patch eligibility stays `diff_tags`-gated.
  Repair/pre-stage consumption always targets `main`.
- **Figures.** `PLAN` carries `staged_chunks=`/`staged_bytes=` (distinct plan
  blobs already in the store at plan time); `SUMMARY` carries `staged_hits=`
  (chunks supplied from the store this run) and `staged_bytes=` (compressed
  bytes read from the store for those hits). A stage-only run emits
  `staged_bytes=` only: actual bytes for fetches, the representative's
  declared compressed size for a blob found already present. The download
  estimate excludes staged bytes, and stage fetches charge the live
  `--max-download-bytes` meter. There is no eviction policy: stale blobs are
  reclaimed by deleting the store (temp sweep and corrupt-unlink aside).

## Update

`--update` is girpr's **Update operation**, not merely a repair
optimization: it trusts files whose whole-file `(md5, size)` is identical in
the old (local) and live manifests and skips them **unread** — the target is
not opened, stat'd or presence-checked. Changed files are repaired exactly
as in a normal repair, through the normal writers. The guarantee changes,
stated plainly:

| | repair (default) | `--update` |
|---|---|---|
| unchanged file (old `(md5,size)` == new `(md5,size)`, both server manifests) | read + whole-file MD5; skip only on match | **trusted unread**; skipped without opening the target |
| changed file | normal writers, per-chunk gates + whole-file MD5 | identical — the normal writers verbatim |
| corrupt-but-version-correct unchanged file | repaired (or `exit 4` under `--check-only`) | **passes silently; `config.ini` bumps** |
| detector for the trusted risk | — | `--check-only` (reads everything, trusts nothing) |

That third row is the risk you are buying with `--update`, explicitly: a
corrupt (or missing) unchanged file passes silently and `config.ini` still
bumps. Internally the operation is a plan filter (trusted files leave the
plan before scan, estimates, staging and the writers), tag-keyed deletes
(first delete entry for the local tag, plus old-only paths — see machine
contracts), degradation to plain repair when no old manifest is served
(`trusted=0`, warned, never a refusal), and the fingerprinted bit
(`update_trusted`, `CONFIG_REVISION = 3`; `--resume` restores it, and trusted
files never earn a fast-resume row). The persistent tier is untouched.
`SUMMARY` carries `trusted=` and `trusted_bytes=` only under `--update`.
Full semantics: [Update operation](docs/girpr/machine-contracts.md#update-operation)
in machine contracts; the record side is in
[fast resume](docs/girpr/fast-resume.md).

Patch diffs are opt-in inside ordinary chunk repairs — with or
without `--update`: pass `--patch` together with explicit
`--repair-mode temp` and `--staging-dir`, and when the server
offers a diff for your installed version, a changed file whose
diff is smaller than downloading its chunks is rebuilt from the
diff instead — nothing in the records above changes. Bundles live
in the staging store and are reused across runs by identity, and a
bundle is downloaded only after the local source file has verified
intact (a mode-0 literal needs no source): a missing or corrupt
source means zero bundle traffic. Without `--patch` — or without
temp mode or a staging dir — no file patches at all (one warning
names the missing conjunct when `--patch` was passed and a patch
build is on offer for your version; an unflagged run says
nothing). If a diff
does not apply (an unsupported slice, a digest refusal), that file
simply downloads as chunks exactly as before; apart from log
lines, failures fall back silently. See
[Patch executor](docs/girpr/machine-contracts.md#patch-executor).

## Fast resume

Fast resume is an **opt-in** layer above the per-mode byte resume in
[Write modes](#write-modes-and-disk-use): it records a patching session so a
later run can skip re-reading and re-hashing whole files that an earlier
session already verified against the same target. The file is the atom; there
is no chunk- or byte-range resume in this layer. The record is
`<game-dir>/girpr_fast_resume.redb` plus its `-lock` sidecar, kept by the
purge for every run.

- `--fast-resume` **composes with every other flag** — it records this run's
  output-affecting configuration and verified files, and reuses compatible
  rows from an earlier session. A later unflagged run discards the record
  with a warning.
- `--resume` **resumes from the record**: `--biz` and every other
  output-affecting value come from the record (which is required), and
  combining it with any output-affecting flag — or with `--fast-resume` — is
  a usage error (exit `1`). Environmental flags (`--game-path`, `--jobs` /
  `--io-threads`, `--chunk-window`, `--hyp-base` / `--sophon-base`,
  `--output` and the log flags) remain settable.
- Both opt-ins still query the live APIs exactly as an unflagged run does:
  the record holds configuration and verified paths, never API responses or
  file bytes. A plain run has neither `resume_state=…` nor
  `resume_skipped=…` on its `SUMMARY`, so its line stays byte-identical; a
  flagged run that committed its record or rolled reports them.
- A record I/O failure at prepare or store is a write-class failure (exit
  `3`) and the record is kept; no exit code was added for fast resume.

The record format, schema gates, fingerprint and lifecycle are specified in
[fast resume](docs/girpr/fast-resume.md); the `SUMMARY` key semantics are in
[machine contracts](docs/girpr/machine-contracts.md).
