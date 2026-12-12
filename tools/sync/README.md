# girsync — dev-only one-way folder mirror with hash cache

**Audience: developers and AI agents working on `girpr`. Not for end users.**
**Direction is always `src` (old-version reference) → `dst` (working dir). Never the reverse.**

## What it is

Workspace member (`tools/sync`, binary `girsync`) for testing version upgrades/downgrades:
snapshot a game folder's state, diff two folders/records, and restore `dst` to `src` content.
Separate from the `girpr` binary; shares no flags, no exit-code contract and no program logic. It consumes the same logic-free shared leaves as the other binaries — log policy, report mechanics, filters, path-name and canonical-path mechanics, CLI error mapping and the rest. The workspace-wide ownership rule for those crates is the authority in the [girpr development entry-point map](../../docs/girpr/development.md): no shared crate carries a program's flags, exit codes, report key order or policy, and each caller passes its own rules. girsync's own concerns live in the crates it depends on directly: its redb cache and hash vocabulary in `girsync-cache` (`tools/sync/cache/`, direct `redb` plus the `girpr-redb-batch` leaf that owns the `postcard` codec), its acyclic leaves — the rw limiter, include/exclude filter, link classifier, hardlink facts and progress heartbeat — in `girsync-leaves` (`tools/sync/leaves/`), and the `girpr-cache*` name reservation in `girsync-cache-names` (`tools/sync/cache-names/`). All are consumed directly so a high-level edit here leaves them cached, and their own integration tests reach them without this facade; the cache crate also owns the raw bytes and verbatim foreign algorithm names the wire format pins. What girsync deliberately does not share — its own exit literals, and the audio, proto, model and device-name policies that belong to the repair binary and `gircap` — follows from that boundary; the development map is the authority for the shared half.

## Source layout

`src/lib.rs` holds the module tree; `src/main.rs` is just
parse -> init tracing -> `run` -> exit. Tests are integration tests in `tests/`
and drive the public API. Modules that carry more than one idea are split into
directories (`mod.rs` is the facade re-exporting the same items, so no public
path moves; the leaf files each own one concern, and their inline `#[cfg(test)]`
tests travel with the code they exercise). A path in the table is relative to
`tools/sync/src/`, except that a workspace crate (`tools/sync/cache/`,
`tools/sync/leaves/`) is named from the repository root and its modules are
named as Rust paths under that crate's `src/`. A row spells the whole path —
`src/…` — in some cases: a path relative to `src/` that is a bare name another
file in the tree shares
(`link.rs`, which the plan directory's own `link.rs` shares), and a file the
module tree holds only in a test build (`#[cfg(test)]`).

| File | Responsibility |
| --- | --- |
| `cli.rs` | clap surface: `Cli`, `Cmd`, `CommonArgs` (flattened into all subcommands), plus `RwArgs` and `TrustArgs` |
| `config/mod.rs` | the per-command input structs: `TrustOpts`, `Update/Compare/CompareSelf/SyncOpts` |
| `config/common.rs` | settings every subcommand shares: `CommonOpts`, `LogCtx`, `ScanMode`, `BackupPolicy`, `TestHooks`, and the `TryFrom` impls that validate raw flags into them |
| `report/mod.rs` | the stdout data plane: `OutputFormat`, `Report`, `verdict`, `update_summary` |
| `report/record.rs` | `Record`: the event name, its fields, and the text layouts |
| `commands/mod.rs` | `run` dispatch; converts raw CLI strings into `CommonOpts` (where they are validated); the diff reporter/exit code shared by `compare` and `compare-self` |
| `commands/update.rs` | refresh one folder's cache |
| `commands/compare.rs` | diff two sides, print, exit 4 on any difference |
| `commands/compare_self.rs` | diff a folder against its own cache, folder side scanned with no cache |
| `commands/sync/mod.rs` | the mirror run; its phases are named in the module doc, which says what each one's order protects |
| `commands/sync/rename.rs` | case-fixing rename pass, so the diff can be case-sensitive |
| `commands/sync/plan/` | `mod.rs` (the facade), `build.rs` (`Plan` + `build_plan`, pure), `link.rs` (link storage and the on-disk spellings), `safety.rs` (the plan-time guards), `records.rs` (the summary and the dry-run records); `open_folder_cache` (in `effective/side.rs`) is what makes `--dry-run` mean the same thing in every command |
| `src/commands/sync/plan/tests.rs` | the plan module's own cases: the plan-time guards, the link storage they spare, and the on-disk spellings they name |
| `commands/sync/apply/` | `mod.rs` (`Applier`: the ordered apply phases), `phases.rs` (the phases themselves), `copy.rs` (`copy_one`: the stream copy, the digest and the verify) |
| `tools/sync/cache/` | the redb cache, its wire codec and the digest vocabulary the codec stores: `schema` (`Meta`/`FileRec`), `wire` (the marked `postcard` row framing, via the `girpr-redb-batch` leaf), `db/` (`CacheDb`, `Handle`, backend), `write` (`CacheWrite`, `CommitLimits`), `open` (`open_db`, backups/snapshots, retention), `backup` (the partial-write/link/claim publish mechanics), `hash`, `helpers` (the `ts_now` timestamp shim and the file-identity helpers). There is no `lock` module: the sidecar-lock mechanics live in the `girpr-redb-batch` leaf. `src/lib.rs` aliases the crate as `cache`, so no public path moves. `CacheDb::visit_entries` and `CacheDb::meta` are the streaming reads the NDJSON converter uses. |
| `tools/sync/cache-names/` | the std-only `girsync-cache-names` leaf: the one `girpr-cache*` reservation (`CACHE_PREFIX`, `has_cache_prefix`, `is_cache_name`), shared by production code and the test fixtures so the name has one spelling. |
| `tools/sync/cache-json/` | the standalone `cache-json` converter: NDJSON export/import of a current-schema cache, reading and writing through `girsync-cache` without opening redb itself. It has no dependency on girsync's lib facade, so a command edit leaves it cached. |
| `tools/sync/leaves/` | the acyclic leaves this lib depends on directly: `rw/` (`mod.rs` = `RwRuntime`, `limits.rs` = the flag shape, `gate.rs` = the counters and src-then-dst ordering, `fixtures.rs` = test limiters), `filter.rs` (include/exclude rules over `girpr-filter`'s globset mechanics), `heartbeat.rs` (the progress clock and reset shared by the walk and the two effective phases; each caller injects its own trigger predicate), `link.rs` (link classification and removal) and `hardlink.rs` (link count and identity from `girpr-fs-identity`). `src/lib.rs` re-exports them under their old module names, so no public path moves; `heartbeat` is reached as `girsync_leaves::heartbeat` by its three callers. |
| `tools/sync/test-support/` | the girsync-coupled test fixtures (option/cache/planner builders and the in-process CLI runner glue) shared by the integration tests; a dev-dependency only, so `girpr-tempdir` stays girsync-free. |
| `scan.rs` | `walk_live` (the on-disk walk) and `check_mixed_case` |
| `effective/mod.rs` | the two-phase facade for one side of a comparison |
| `effective/entry.rs` | the entries (`EffRec`, `SideEntry`, `SideScan`, `ScanStats`, `SideCapability`) and the cache write rule (`merge_row`) |
| `effective/side.rs` | `Side`/`OpenSide`, `open_side`/`open_folder_cache`, `classify`, `ensure_distinct_sides`, `resolve_sides_concurrently`, and `Repopulate`/`side_folder`: where a side's cache lives, and so where a repopulation of it would run |
| `effective/phase_a.rs` | phase A: `scan_stat_only` — walk + cache, never hashes |
| `effective/phase_c.rs` | phase C: `resolve_folder`/`resolve_record`/`resolve_side` — hash what the plan asked for |
| `effective/record.rs` | phase A for a record side: `load_record_side_from` |
| `planner/mod.rs` | the "what must be computed" facade, `HashMode`, and the submodule map |
| `planner/stat_trust.rs` | `StatTrust` + `StatField`/`DifferingFields`: which stat fields may settle a pair |
| `planner/plan.rs` | `HashPlan` + `Required`: what a run must compute, and what settles each pair |
| `planner/pairs.rs` | `plan_pairs`: the two-sided decision, pairing, and the coverage bookkeeping |
| `planner/coverage.rs` | `Coverage`: the error (and its message) when a side cannot answer |
| `src/planner/fixtures.rs` | `#[cfg(test)]` entry fixtures shared by the planner's own test modules |
| `diff/mod.rs` | `Diff` buckets, `diff_maps`, `pair_verdict` and `hashes_differ`: the set of per-pair classifications |
| `diff/verdict.rs` | `Verdict`: the per-pair classification and its reason tag — the one place a `why=` tag is assembled |
| `hash.rs` | facade re-exporting the hash vocabulary from `tools/sync/cache/` (`HashAlg`, `AlgoSet`, `DigestSet`, `parse_hash_list`, `Digests`, `hash_file`); the vocabulary and `DigestSet`'s serde impl live in the cache crate whose wire format pins them |
| `util.rs`, `logging.rs` | path/FS helpers, tracing setup over the shared log policy (`crates/log/`); the cache crate's `helpers` holds the `ts_now` timestamp shim (delegating to `girpr-time`) and the file-identity helpers, and the backup copy mechanics live in `tools/sync/cache/`'s `backup/` module |

Adding a flag: declare it in `cli.rs` (or `CommonArgs` if shared), read it from
`CommonArgs` in `config/common.rs`'s `TryFrom`, then use
`common.<field>` in the command.

**Two channels, and nothing is printed raw.** **stdout** is the answer —
differences, plan actions, summaries — and it is made of `report::Record`s
rendered by `--output` (see "Output" below). **stderr** is the narration:
`tracing` events with named fields, filtered by `--log-level`, and mirrored to
a JSON log file. `logging.rs` owns stderr and `report/` owns stdout; neither
writes to the other's, which is what lets `--output json` hand a caller a clean
stream of JSON records with no log chatter mixed in. The only `println!` in the
program is `Report::emit`; the benchmark under `benches/` is a separate binary
and prints its own numbers. The raw stderr writes are the few that are not
diagnostics at all — the `WARN` lines the log policy raises before a subscriber
exists, and the log file's path when the caller named one.

`build_plan` reads only the two effective maps, which is what makes `--dry-run`
exact. The apply phases are ordered inside `Applier::apply` because the order is
a correctness invariant: cache entries for every path a run will touch are
dropped *before* the filesystem change, so a crash re-copies rather than
trusting a half-written file.

## Commands

```
girsync update        --dir <DIR>                                  [shared flags]
girsync compare       --src <DIR|RECORD> --dst <DIR|RECORD>        [shared flags] [--no-trust-cached-hashes src|dst]
girsync compare-self  --dir <DIR>                                  [shared flags] [--no-trust-cached-hashes]
girsync sync          --src <DIR> --dst <DIR> [--missing-only] [--keep-extra]  [shared flags] [--no-trust-cached-hashes src|dst]
```

**Shared flags** — every subcommand flattens the same `CommonArgs`, so one
line serves all four (each command above also takes the global flags below):

`[--hash-all-of <ALGO>... | --hash-any-of <ALGO>...] [--no-trust-size]
[--no-trust-mtime] [--why] [--show-identical] [--include <GLOB>]...
[--exclude <GLOB>]... [--case-sensitive] [--max-depth <N>] [--ignore-cache]
[--no-backup] [--backup-retain <N>] [--dry-run] [--rw-threads <N> |
--rw-threads-src <N> | --rw-threads-dst <N> | --rw-dual-drive]`

`--help` prints the command's help and exits `0`. The command-specific
extras are only `--missing-only`/`--keep-extra` on `sync` and the
side-taking `--no-trust-cached-hashes src|dst` on `compare` and `sync`;
`compare-self`'s `--no-trust-cached-hashes` is a bare switch with no side
value, and `update` has no such flag at all (it never trusts a cached
digest). `--no-backup` and `--backup-retain <N>` are part of the shared
line — see [Backups and failures](#backups-and-failures).

Because the shared line is flattened into every subcommand, a flag can be
*accepted* by a command it does nothing for. The ones that exist:

| command | accepted, but… |
| --- | --- |
| `update` | `--no-trust-size` / `--no-trust-mtime` — warns and rehashes every file regardless; there is no short circuit to switch off. `--hash-any-of` — warns and stores **every** algorithm named: with no other side to choose between, `update` treats an any-of request as all-of, so the cache ends up holding the whole named set. `--why` / `--show-identical` — accepted with no effect and no warning; `update` reports no diff records for them to annotate. |
| `compare-self` | `--dry-run` — warns that it is redundant; the command already writes nothing. `--no-trust-cached-hashes` — warns that it is redundant; the folder side is scanned with no cache to consult. (`--ignore-cache` is different again: accepted by the parser, then refused with exit `3` — see [compare-self](#compare-self).) |
| `compare`, `sync` | nothing in the shared line is ignored. |

**Each occurrence of a hash flag names one algorithm**, and the flag is
repeatable, so a request for several is spelled the way the parser takes it:
`--hash-all-of md5 --hash-all-of sha256`. `--hash-all-of md5 sha256` —
two values in one occurrence — is refused before the run starts. The default is
`--hash-all-of md5` alone; `--max-depth` defaults to `10`.

Global flags: `--log-level trace|debug|info|warn|error`, `--log-file-level
trace|debug|info|warn|error`, `--log-file <PATH>`, `--no-log-file`, `--output
text|json`.

### NDJSON cache export/import

A second standalone tool, `cache-json` in `tools/sync/cache-json`, converts a
current-schema redb cache to newline-delimited JSON and back:
`cache-json to-json <CACHE> [NDJSON]` (default `-` is stdout) and
`cache-json from-json <NDJSON|-> <CACHE> [--force]`. The stream is a meta line
followed by one line per row, so it can be parsed incrementally; digests are
hex under their verbatim algorithm names. Import publishes the new cache in one
rename and refuses a foreign schema version. Build and test it with
`cargo build -p girsync-cache-json` and
`cargo nextest run -p girsync-cache-json`; the format and failure rules are in
[`tools/sync/cache-json/README.md`](cache-json/README.md).

### Logging

The log policy is the workspace's and lives in `crates/log/`, shared with the
repair binary and with `gircap` — one set of rules, so a script that learned
`--log-file` for one of them knows it for all of them.

- **A release build always writes a log file; a debug build writes one only
  when it is asked to.** A release build's default is
  `<exe-dir>/logs/girsync_<timestamp>.log`. A debug build writes no file by
  default: it is the build a developer and a test suite run, and a log file per
  run in a directory nobody reads is a directory that grows with every run,
  forever. `--no-log-file` turns the file off in any build.
- **Where it goes.** `--no-log-file` and `--log-file` are mutually exclusive at
  the CLI: they say opposite things about the same file, so naming both is a
  usage error (exit `2`) rather than one silently winning. When a file is wanted,
  it comes from `--log-file`, else `GIRSYNC_LOG_FILE`, else the default; the flag
  beats the environment because the flag was typed by the person running the
  tool and an environment variable is whatever the shell happened to export.
  `--no-log-file` means no file at all in any build. The underlying shared log
  plan in `crates/log/` owns this precedence for callers that are not the CLI.
- **A level for each destination.** `--log-level` is the console's (`info` by default);
  `--log-file-level` is the file's (`debug` in a debug build, `info` in a release
  build, or `GIRSYNC_LOG_FILE_LEVEL`). The console is read while the run happens; the
  file is read afterwards.
- **`RUST_LOG` adds to the console; it does not replace it.** The console's
  spec is this program's own directive (`girsync=info`, plus `redb=warn`) with
  `RUST_LOG`'s directives in front of it, so `RUST_LOG=redb=debug` turns up
  the cache beside the program's own events, and cannot silence the program —
  and cannot change *its* level either, because `--log-level` is what the
  person running the tool typed.
- **A log file that cannot be opened is a warning, never a failure.**
- **The log events name what produced them.** The walk reports itself in
  `scan start`, `scan progress: walk` and `scan done`. A **folder** side's
  effective map is built in phases — one that walks the tree and consults
  the cache, one that hashes what the plan asked for — and each phase reports a
  start, a progress and a done, all named for the map and for the phase they
  came from: `effective start: phase a`, `effective progress: phase a` and
  `effective done: phase a`, and the same events for phase C. Every event of a
  phase names the phase by its letter, so a reader — or a parser — never has
  to know which fields an event carries to say where it came from, and a grep
  for `effective done` finds both phases' done events.
- **A record side reports neither the walk nor the phases.** It has no
  filesystem to walk and no bytes to hash, so it runs neither phase: it logs
  `record side loaded` — carrying the number of rows it kept — and no `scan`
  event and no `effective` event at all. (`compare` also names the load
  itself, with `load record side`; `compare-self` opens the record read-only
  instead, with `cache opened read-only`.) So a grep for `effective done`
  finds a folder side's done events and a record side's none.

The `--rw-threads*` family is on **every** subcommand, not just `sync` — see
[Concurrency](#concurrency).

### `--no-trust-size` / `--no-trust-mtime`

The stat short circuit is an optimisation, so it is switchable. These name the stat
fields it consults rather than adding a switch for the optimisation itself — **both
together is "disable it"**, expressed as the reason:

| | a pair is settled for free when |
| --- | --- |
| default | sizes differ, **or** mtimes differ |
| `--no-trust-size` | mtimes differ (size alone does not settle it) |
| `--no-trust-mtime` | sizes differ (mtime alone does not settle it) |
| both | never — every file-on-both-sides pair needs a digest |

Only *file on both sides* pairs are affected. Dirs are compared by presence, a kind
conflict by kind, and a one-sided path is `MISSING`/`EXTRA` — none of which any flag
here touches.

The flags are **not** interchangeable, and the difference is worth knowing:

- **`--no-trust-mtime` can change a verdict.** A file whose mtime moved but whose
  bytes did not — a `touch`, an extractor rewriting identical bytes — is currently
  `CHANGED`. Distrusting mtime is how you ask whether that is really so, and it may
  come back equal.
- **`--no-trust-size` cannot.** Different lengths are different content, so the digest
  comparison will always disagree and the verdict is unchanged. What the flag buys is
  the *read* — and that repairs the cache: a size-changed row arrives in phase A with
  its digests dropped (a stale row's are all suspect), so under the short circuit it
  stays stat-only forever and can never become comparable again. This is what puts the
  digest back.

Neither is `--no-trust-cached-hashes`, which distrusts a **digest** rather than a
**stat field**: it only ever affects pairs that were going to be read anyway, and it
re-reads them even when the cache holds a matching one.

#### They need something to fall back on

Both flags are a request to decide a pair *some other way*, and the "some other way" is
a digest. So neither can be combined with a run that requests none:

| | |
| --- | --- |
| `--hash-all-of none` | **refused** — there is nothing for the difference to fall back on |
| `--hash-all-of md5 --no-trust-size` | fine — the digest decides |

Refused rather than warned, and that is a deliberate break from how `update` treats the
other flag it cannot honour. The distinction is whether the verdict stays right: ignoring
a flag that does not apply still produces a correct answer, whereas ignoring *this* one
would produce a wrong one, so a warning would be describing a choice the user
believes protects them. Concretely, `--hash-all-of none --no-trust-size` would have
nothing to fall back on, so a size-differing pair could only be reported as **equal** —
and `sync` under it would leave `dst` stale while reporting success.

There are guards here, on purpose. The flag layer refuses the combination, so the user gets a
message instead of a run — and it refuses it in one place, so every subcommand including
`update` behaves the same way, since the combination is a property of the *request* and
not of the command receiving it. Behind it, `diff::pair_verdict` refuses to report a pair
equal when it consulted **no digest at all** and there was a difference it was told to
ignore; that covers what the flag layer cannot reach, which is a caller assembling
`CommonOpts` directly. While a digest *is* available it stays a real verdict, so a
touched file whose bytes agree is still cleared.

`update` accepts both otherwise and ignores them, with a warning — it rehashes every
file regardless, so there is no short circuit for them to switch off, and obeying them
by doing *less* would be wrong.

### `--hash-all-of` / `--hash-any-of`

Both are repeatable (`md5`, `sha256`, `xxhash64`; default `md5`) and mutually exclusive, and
**each occurrence names one algorithm** — `--hash-all-of md5 --hash-all-of sha256`
asks for both, and `--hash-all-of md5 sha256` is refused before the run starts.
They answer one question — *how many of the named algorithms must a comparison be able
to use?* — and the difference is what happens when a side cannot supply them:

| | requirement on an undecided pair | a folder side short of one | a **record** side short of one |
| --- | --- | --- | --- |
| `--hash-all-of` (default) | **every** algorithm named | backfills it by hashing | **exit 3**, naming the remedy |
| `--hash-any-of` | **one**, chosen per pair | hashes the chosen one | **exit 3**, if *none* qualify |

A pair is undecided when it is a file on both sides with equal size+mtime — the
only state where a digest is consulted at all. Anything else is already decided by
stat or presence, so no algorithm is required and no coverage is checked.

`--hash-any-of` picks cheapest-first — an algorithm both sides already hold costs
no read, one costs a read, and more cost a read each — and within a tier it takes the **order you
wrote the flags in**, so `--hash-any-of sha256 --hash-any-of md5` prefers sha256.
The choice is **per pair**: one run can settle path X by md5 and path Y by sha256.

That makes it strictly weaker than all-of, and never weaker than the pick: every
algorithm it chooses is obtainable on *both* sides, so a pair settled this way is
settled by a digest both sides hold. That is what separates it from simply skipping
whatever digest is missing and reporting the pair equal on size+mtime alone.

Reach for it when a side holds only some of what you would otherwise demand — a
record written by an older run, typically. An `--hash-all-of md5` history compared
with `--hash-any-of md5 --hash-any-of sha256` succeeds wherever the record has
md5, reading one digest instead of refusing and without repopulating the tree. On
two *folders* it is mostly free money: both can always backfill, so the saving is
whatever the caches already cover.

`--hash-all-of none` is the stat-only audit — no hashing at all, decisions by
size+mtime only (verify-after-copy also size+mtime). `none` is **not** accepted by
`--hash-any-of`: with nothing requested there is no "any of" to choose.

`--no-trust-cached-hashes` is repeatable and takes a side: pass `src`, `dst`, or
both. On a named side, a cached digest is never reused — every file is rehashed
even when size+mtime match the cache. Off by default, and it only concerns
*digest* reuse, not the stat data (which is always re-read from disk). Combining
it with `--hash-all-of none` is harmless but pointless: there are no digests to
distrust. `update` has no such flag — it is defined as a full repopulate, so it
never trusts cached digests in the first place.

## Concurrency

How many file **reads and writes** may be in flight at once. Several flags, on every
subcommand:

| | |
| --- | --- |
| `--rw-threads N` | one counter for the whole run — src and dst together, as if they share a disk. **Default 1.** |
| `--rw-threads-src S` | one counter for reads from src. The other side defaults to **1**, not to `S`. |
| `--rw-threads-dst D` | one counter for writes to dst. Not mutually exclusive with `--rw-threads-src`. |
| `--rw-dual-drive` | shorthand for `--rw-threads-src 1 --rw-threads-dst 1`. |

| flags given | resolves to |
| --- | --- |
| *(none)* | one shared counter of 1 |
| `--rw-threads N` | one shared counter of N |
| `--rw-dual-drive` | one per side: 1 and 1 |
| `--rw-threads-src S` | one per side: S and 1 |
| `--rw-threads-dst D` | one per side: 1 and D |
| `--rw-threads-src S --rw-threads-dst D` | one per side: S and D |

`--rw-threads` conflicts with the per-side flags and `--rw-dual-drive` (exit `2`). Giving both per-side flags
is legal and is the explicit form of the point. `0` is refused per flag, naming it,
with exit `3` — a runtime usage mistake, not a typo.

### `--rw-dual-drive` is not `--rw-threads 1`

Worth stating because it is the whole feature:

| | concurrent rw operations in the whole run |
| --- | --- |
| `--rw-threads 1` | **one**, ever |
| `--rw-dual-drive` | **one per side** |

Under one shared counter, src being hashed waits for dst to finish being hashed.
Under per-side counters they proceed at once — which is worth exactly what separate
drives can do. **A copy still runs one at a time under `--rw-dual-drive`**, because
a copy is simultaneously reading src and writing dst and needs a permit for each.

> **`--rw-dual-drive` asserts something about your hardware that this tool cannot
> check.** On a single spinning disk it turns a sequential read/write pattern into a
> seek storm, and `--rw-threads 1` will be faster. Use it when src and dst are
> genuinely separate physical drives.

### What an "rw operation" is

The counter governs file **content** reads and writes. That is why the flags are
called *rw* and not *io*:

| gated | not gated |
| --- | --- |
| hashing a file in phase C | `stat` — `metadata()`, `is_file()`, `is_dir()` |
| a copy: the stream, and the re-hash of what it wrote | `mkdir` / `delete` / `rmdir` |
| | the redb cache's own reads, writes and commits |

`stat` is excluded deliberately: it is orders of magnitude cheaper than a read, and
including it would let the counter be spent entirely on `stat` calls over a tree of
many small files. The cache is excluded because it is not tree I/O the limiter is
about; the cache copies (`girpr-cache-backup-*` beside src's cache,
`girpr-cache-old-*` beside dst's) *are* whole-file copies on the same physical
disk, but they run once, serially, before any parallel phase exists, so gating
them would be a no-op.

### What a copy costs

A copy is **one operation**: under one shared counter it takes one permit; under
per-side counters it takes **one src permit and one dst permit**, held for the whole
copy including the verify. So `Split{s,d}` admits `min(s,d)` concurrent copies.
Releasing around the halves would buy nothing — the file is not finished until it
verifies.

A copy is read from src once (the stream), written, `sync_all`'d, and then
**re-read from dst and hashed again** — that re-read is the verify; src's own
digest comes from the copy's read rather than a second pass over src. Why two
independent reads are required, and why they must not be folded into one pass,
is in `DESIGN-NOTES.md` under "The verify needs two independent reads".

**A failed flush is a failed copy.** A `sync_all` error aborts the copy, so the
run exits `3` and writes no cache row for that file. Ignoring it would let the
verify re-read the same page cache the flush never wrote through, cache the
digest, and report success without the durability the flush was there to obtain.

The re-read is not a belt-and-braces extra and must not be "optimised" away into
a single pass. Hashing both sides from the same chunks going out would compare a
value with itself: equal by construction, so a mismatch could never be reported
and the verify would read as a guarantee while checking nothing. Two independent
reads are what make the log's `verify hash mismatch` event mean anything, and
because the second one happens after `sync_all()`, it hashes the bytes that
actually reached the disk — the only way a copy catches silent corruption on
the way down.

What the src-side digest does **not** cover: a src file rewritten *during* the
copy. dst is then a faithful copy of a src that no longer exists, and the pair
compares clean. That race is unwinnable by construction; phase A's stat sees the
new mtime on the next run and re-copies.

**A failed verify names its algorithm, in a fixed order.** A copy whose two
reads disagree fails the run (exit `3`) with the error text
`verify hash(<algo>) <path>` — the algorithm whose digest differed, and the file
it was read back from. **That is the error text, not the log's message:** the
same disagreement is logged as an event whose message is
`verify hash mismatch`, with the algorithm and the path as fields beside it.
The two are different strings and answer different questions — a parser reads
the event's fields, and the error text is what the run says as it fails. The
algorithm named is the **first in canonical order** among those that disagreed
(`md5`, then `sha256`, then `xxhash64`), never the order the flags were typed in: the copy
computes and judges a *set* of algorithms, and a set carries no order, so
`--hash-all-of sha256 --hash-all-of md5` still names `md5` first. It is the same
fixed order the `digest-differs` tag uses, so a parser can switch on the algorithm
named in either place.

Under `--hash-all-of none` there is no digest to fold into the loop, so the copy
is left to `std::io::copy` and whatever fast path that has between two files.

### What this never changes

Only scheduling. Every setting resolves the same trees to the same effective maps —
digests included — and reports the same `ScanStats`. Two runs can print identical
`CHANGED` lines while having hashed different files, so the tests compare the maps,
not the output: `tests/rw_threads/`.

These properties hold inside `resolve_folder`:

- **Each worker writes its row as its hash lands, so rows are in completion
  order.** Completion order is not a promise, and it cannot change a decision: the
  effective map is keyed by path and the cache is a keyed table, so a later lookup
  sees the same rows whatever order they went in. It does drop byte-for-byte
  reproducibility of `girpr-cache` across runs, because redb's physical layout can
  depend on insertion order. The byte-identity promises elsewhere are about dry runs
  not writing at all.
- **Durability is per-digest.** Each completed hash goes through the batched handle
  immediately, and `COMMIT_INTERVAL` bounds how much work an interruption can lose.
  In-flight digests are bounded by the pool, so the buffer between hash and write
  is bounded by the pool instead of by the tree — the map the phase returns is
  necessarily tree-sized.

### update, compare and compare-self

They take the flags too. `update` rehashes every file and so does real parallelism
on it. One caveat — on `compare-self` the record side has **no filesystem**, so
`--rw-threads-src` is a no-op there and the startup log says so rather than leaving
you to work out why.

### update

Refreshes `<DIR>/girpr-cache` to current disk state: stats every file, records
empty dirs (presence-only), prunes rows for deleted/excluded paths. Backs up
the old DB first (see below). Reports one record: the directory, the file and
dir counts, and the algorithms it computed.

It recomputes every algorithm named by `--hash-all-of` on every run
(`--hash-any-of` stores every algorithm named too — there is no other side
to choose between, and the run warns; see [Commands](#commands)), but that
does **not** mean every stored digest is replaced:

- **stat unchanged** — algorithms this run did not ask for are kept, so
  `--hash-all-of none` records stat data without touching stored digests at all,
  and `--hash-all-of md5` leaves an existing `sha256` alone. To refresh an
  algorithm, ask for it by name.
- **stat changed** — *all* stored digests are dropped, including algorithms
  this run did not request, since the content is assumed to have changed with
  them. Only the requested set is written back.

So the cache is a superset of what you last asked for, pruned to the current
stat. `girpr-cache-backup-*` (written before the run) is the manual way back
from a bad prune; it is a recovery aid, not a correctness mechanism, and
`--no-backup` skips writing it — see
[Backups and failures](#backups-and-failures).

The prune keeps rows for what the run *created* — new directories, copied files,
directories that replaced a file — as well as what it found, and drops rows for
what it *destroyed*, including the whole subtree under a directory a copy had to
clear out of the way and the followed descendants of a link it removed. One case
reaches neither: with `--case-sensitive` on a
case-insensitive filesystem, a directory the run creates can be the same
directory a later step removes, and its row then survives until the next run
prunes it.

It runs the same phases as every other command — stat-only scan, plan,
resolve — via `HashPlan::plan_one_side`, which is the one-sided predicate: there
is no other side to be lazy *relative to*, so every file is a candidate and every
requested algorithm is asked for. That is also why `update` needs no exemption from
the coverage check that stops a `compare` against an incomplete record: it asks a
folder for digests of files the folder has, which a folder can always compute.
The `hashed` counter in the run's log line is the answer to "how much would this
read?", which is the question `--dry-run` exists to ask.

The scan asks the cache different questions, and they are worth telling
apart because only one kind needs the records. The alternate-case index
reads the whole `entries` table's *keys*, to find a stale alternate-cased row
for a path — the names are all it needs, and the row itself is read only when
one is actually adopted, which is normally never. The index is built when a
path misses exactly, so a scan in which every path is found in the cache
under the spelling the disk uses never reads the keys for it at all. **That
price is the insensitive mode's alone**: with `--case-sensitive` there is no
alternate spelling to look for, so no index is built at all and a path that
misses exactly costs nothing. The prune that follows asks the same question
of the keys — "which rows exist?" —
and gets them one at a time, without decoding a single `FileRec` and without
collecting them either: the only keys it keeps are the stale ones, and a scan
that finds nothing stale keeps none. In the default insensitive mode that is a
full pass over the table's keys in one phase, and the scan makes that pass
**once**: the index keeps the keys it read, and the prune works from the same
set. The distinction worth telling apart is the
difference between rebuilding a hash map of rows per file and not.

The set of paths the scan treats as live is built once, borrowed from the walk
rather than copied out of it. It exists so the prune can ask "is this row still
live?" in O(1) instead of re-running every include/exclude glob per row — and
holding those paths as owned `String`s would have been a second full copy of the
tree's path set, alive for the whole phase, to answer a question the walk already
had. That is why the scan loop walks `&live` rather than consuming it: the
borrow is the point.

### compare

Each side is classified by basename: path whose final component starts with
`girpr-cache` is a **record** (DB used as-is, no FS access, no writes);
otherwise it is a **folder** (embedded `<root>/girpr-cache` loaded/created, live
stat + lazy hash, **cache created and updated as a side effect**). All combinations
work, subject to the one-cache-per-run rule below. What gets read is decided per
pair, not per side: a file on both sides with equal size and mtime is the only
thing that needs a digest (see "Cache is a cache, not truth"). Output classes, one
record each: `MISSING` (src-only), `EXTRA` (dst-only), `CHANGED`
(size/mtime/hash differ), `TYPE-CONFLICT` (file vs dir), `CASE-MISMATCH a <=> A`
(insensitive mode only), then a `SUMMARY` — text lines by default, JSON objects
under `--output json` (see "Output"). Exit `4` if any diff, `0` if
equal. `sync` accepts folders only.

`compare` never touches the two trees, but it *does* write the caches — so it
takes `--dry-run` like every other subcommand, and without it there is no way to
audit two folders and leave both caches exactly as they were. Under `--dry-run`
the caches come out byte-identical (an existing one is opened read-only, a
missing one is served from memory so none is left behind), and the report is
identical.

**A record side must be able to answer every pair it is asked about, and exits `3`
if it cannot.** Coverage is checked *before* either side reads a byte, over the
undecided set only. A folder can always go and compute a missing digest; a record
cannot, so a digest it does not hold is a question this run cannot answer — and
the only alternative would be to fall back to size+mtime and report a confident
answer about content nobody compared. `--no-trust-cached-hashes` on a record side
is *not* a shortfall: it asks the record to re-read, and a record has nothing to
re-read. `sync` runs the same check and cannot trip it, because both its sides are
folders. Details, and the message shape, in `src/planner/pairs.rs` and
`src/planner/coverage.rs`.

### compare-self

`compare` with one argument: the record side is `--dir`'s own `girpr-cache`, so
this reports what the cache has drifted from without repairing it in the
process. That repair is the reason it is not simply
`compare --src <DIR>/girpr-cache --dst <DIR>` — that spelling is rejected by the
one-cache-per-run rule, because a folder side rewrites its cache while scanning,
so the audit would fix the drift it was reporting and a rerun would come back
clean.

Output and exit codes are `compare`'s, with the **record as `src`**:
`MISSING` = a row the cache still holds for a path that is gone, `EXTRA` = a
path on disk the cache never recorded, `CHANGED` = stat or digest disagreement.
Exits `4` on drift, `0` when in step, `3` if there is no cache to compare
against (it never creates one — that would make the first run vacuously clean)
or if `--ignore-cache` was passed (it would delete the record under audit).

**The folder side is scanned with no cache to consult**, which is what makes this
an audit. A folder side's only cache-derived input is digests — so if it shared the
record's cache, every file whose size+mtime still matched would have its "content
comparison" be the record's digest compared with itself, and content that changed
while preserving both would be invisible. `--no-trust-cached-hashes` would be the
only thing that could surface it. Instead the folder is hashed against nothing, so
it must be read to be compared, and a `CHANGED` means the bytes disagree.
Nothing is written for independent reasons: the record is opened read-only (the handle
has no write path at all), and the folder side is resolved against an in-memory
handle that is not the same file.

**It reads the undecided pairs, so the cost runs opposite to what you'd guess.**
A file whose size or mtime disagrees with the record is settled without a read,
which makes an audit of a drifted tree cheap. A folder that is *in step* has
every pair stat-equal, so every file is read — there is nothing else that could
settle them. `--hash-all-of none` is the stat-only audit and costs nothing, if that is
what you want. `--no-trust-cached-hashes` and `--dry-run` are both accepted and
do nothing here; the command warns rather than erroring, so a script passing them
to every subcommand keeps working.

**A record that cannot answer a pair it is asked about is an error, not a pass.**
Exits `3`, naming the record, how many undecided paths are uncovered, a
few of them, the per-algorithm coverage, and the remedy. This is the commonest way
to hit it and it is worth knowing:

```
girsync update --dir D:\game-old      # cache warm
# a file appears in D:\game-old
girsync sync --src D:\game-old --dst D:\game-live    # ...and leaves a stat-only row for it in D:\game-old's cache
girsync compare-self --dir D:\game-old   # exit 3: an undecided path is uncovered
```

The `sync` is not at fault. It decided that pair by presence, so it needed no
digest, so phase A recorded the file's stat and nothing else — and that row is
*fresh*, so nothing will ever fill it in on its own. The audit then finds a
stat-equal pair the record cannot digest, and without this rule it would have
exited **0**: `hashes_differ` skips an algorithm either side lacks, so the pair
quietly falls back to the size+mtime that had already agreed and the audit reports
the newcomer as in step. Several ways out, all named in the error: one command
(`girsync update --dir D:\game-old` — with the **folder spelled out**, so the
line is one you can paste as it stands), a narrower request
(`--hash-all-of md5` if the record holds only md5), or
`--hash-all-of none` for a stat-only audit.

**A record that is not a folder's cache has no such command.** A
`girpr-cache-backup-*` copy is a record as far as the tool is concerned — a
comparison may be pointed at one — but no folder's `girpr-cache` is it, so
nothing the tool can run would rebuild it, and the error does not offer a
repopulation that would rebuild a *different* file. It says so in the message
— the record is not a folder's own cache, so nothing would rebuild it — rather
than leaving the remedy list quietly one line shorter. The other ways out
are still named.

**`--hash-any-of` is another way out, and the one that needs no new work on the tree.**
Where the record holds *some* of what you asked for, it reads one algorithm instead
of refusing:

```
girsync compare-self --dir D:\game-old --hash-any-of md5 --hash-any-of sha256
```

An audit of an `--hash-all-of md5` record then succeeds wherever the record has md5,
without repopulating. It reads one digest per undecided pair and cannot read zero —
this command's disk side has no cache by design, so there is no cheapest "already
have it" tier to hit — which makes `any-of` here a way to *narrow the request to one
algorithm*, not a way to skip the work.

The same caveat as everywhere else applies to `--max-depth` and
`--include`/`--exclude`: a run whose filters differ from the ones the cache was
built with reports drift that is not there.

### `--output text|json`

Every subcommand reports through one writer (`report::Report`). `--output text`
(the default) prints a human line per record; `--output json` prints the *same
records* as JSON. The two are renderings of one value, not two implementations,
so they cannot drift.

JSON is **newline-delimited**: one object per line, no enclosing array, so it
streams and the record order is the report order. Every object has an `event`
key; the rest of the keys are the record's fields. Within an object, keys are
names — read them by name, never by position.

| event | emitted by | fields |
| --- | --- | --- |
| `missing` / `extra` / `changed` / `type-conflict` | compare, compare-self | `path` (plus `why` on `changed`, with `--why`) |
| `identical` | compare, compare-self | `path` — only with `--show-identical` |
| `case-mismatch` | compare, compare-self | `src`, `dst` |
| `summary` (diff) | compare, compare-self | `missing`, `extra`, `changed`, `type_conflict`, `case_mismatch`, `total_diff` (plus `identical` with `--show-identical`) |
| `update` | update | `dir`, `files`, `dirs`, `algos` |
| `rename` | sync | `from`, `to` |
| `mkdir` / `fix-dir` / `delete` / `rmdir` | sync | `path` |
| `copy` | sync | `path`, `because` (`missing` \| `changed` \| `type-conflict`) |
| `summary` (sync) | sync | `renamed`, `mkdir`, `copied`, `deleted`, `rmdir`, `missing_only`, `keep_extra`, `dry_run` |

Exactly one `summary` is emitted per run, and it is last. The event name is the
text label lowercased — `FIX-DIR` prints as `FIX-DIR` and is `"fix-dir"` — so
there is no parallel vocabulary to keep in step.

```powershell
# text
.\target\debug\girsync compare --src D:\game-old --dst D:\game-live
CHANGED a.txt
SUMMARY missing=0 extra=1 changed=1 type_conflict=0 case_mismatch=0 total_diff=2

# json, same run
.\target\debug\girsync compare --src D:\game-old --dst D:\game-live --output json
{"event":"changed","path":"a.txt"}
{"changed":1,"event":"summary","extra":1,"missing":0,"total_diff":2,"type_conflict":0,"case_mismatch":0}
```

### `--show-identical`

The complement of the diff report: report the pairs that came out **equal**, one
`IDENTICAL` record each, with its own `why=` tag.

```
.\target\debug\girsync compare --src D:\game-old --dst D:\game-live --show-identical --why
MISSING a.txt
IDENTICAL b.txt why=digest-matches:md5
IDENTICAL c_dir why=dir-present
SUMMARY missing=1 extra=0 changed=0 type_conflict=0 case_mismatch=0 identical=2 total_diff=1
```

A `CHANGED` list cannot answer *"is this file in step, or did the tool simply not
look at it"* — that is the question this flag is for. It reports what the diff
already concluded and changes none of it:

- **A pair that came out equal is not a difference.** `total_diff` and the exit
  code are unaffected, so a clean tree still exits `0` with the flag on. This is
  the property to check first if you touch `Diff::total()`: counting the equal set
  would turn "these trees are identical" into exit `4`, the exact inverse of the
  truth.
- **`SUMMARY` gains `identical=N` only with the flag**, so an unflagged run is
  byte-identical to a run that never passes it. A consumer must treat the
  field as optional.
- **Directories are included** (`IDENTICAL ... why=dir-present`). Dirs compare by
  presence, so "in step" is a real answer for them; leaving them out would make
  the flag's output look arbitrarily partial.

**Default off**, and for a real reason rather than tidiness: this is one record per
file on both sides, so on a matching tree it is the *entire* file list. It is
independent of `--why` — either alone is legal, together is legal.

### `--why`

`CHANGED` says *that* the two sides disagree; `--why` says **which check decided
it**. The tag is appended to the `CHANGED` record and to nothing else:

```
.\target\debug\girsync compare --src D:\game-old --dst D:\game-live --why
CHANGED a.txt why=stat-size
CHANGED b.txt why=digest-differs:md5
SUMMARY missing=0 extra=0 changed=2 type_conflict=0 case_mismatch=0 total_diff=2
```

| tag | meaning |
| --- | --- |
| `stat-size` / `stat-mtime` | a stat field **this run trusts** differs, so no digest was read |
| `stat-size+stat-mtime` | both differ — still one stat decision |
| `digest-differs:<algos>` | the digests disagree; `<algos>` are the ones that **disagreed**, not the ones requested, in a fixed order |
| `digest-matches:<algos>` | digests agree (identical pairs; see `--show-identical`) |
| `stat-match` | every trusted stat field agrees and no digest was consulted |
| `unverifiable:<fields>` | no digest was available and a difference this run distrusts is unresolved |
| `dir-present` | a directory on both sides — compared by presence |

Worth knowing:

- **One tag per *decision*, never per check.** The diff is a short circuit, so the
  tag names whatever settled the pair. A stat difference needs no digest at all, and
  mentioning the digest that was *skipped* would be reporting an effort, not a reason.
- **Only `CHANGED` gets one.** `MISSING`, `EXTRA`, `TYPE-CONFLICT` and `CASE-MISMATCH`
  are self-explanatory — the bucket name is the reason. (`IDENTICAL` records get one
  too, when both flags are passed.)
- **`unverifiable` means "cannot tell", not "differs."** It is reported as `CHANGED`
  because a pair whose only evidence of difference was ignored cannot be called equal,
  and folding it into a stat tag would claim a difference the run was told not to trust.

`digest-differs` names the algorithms that **actually disagreed**, which under
`--hash-any-of` is not the list you asked for — the planner settles a pair with one
digest, and the tag says which. The list is always in a **fixed order** (`md5`,
then `sha256`, then `xxhash64`), not the order the flags were typed, so
`--hash-all-of sha256 --hash-all-of md5` reports `digest-differs:md5+sha256`. That
makes the tag a function of the disagreement rather than of how two flags were
ordered, which is what lets a parser switch on it. A failed copy's verify message
names its algorithm in the same fixed order, and its shape is spelled out in
[What a copy costs](#what-a-copy-costs). A parser splits on the first
`:`; the JSON form is a flat string
(`{"event":"changed","path":"a.txt","why":"stat-size"}`), not an object.

**Default off, and it changes nothing but the text** — not the exit code, not the
counts, not the work done. An unflagged run is byte-identical to one without the flag.

`--output` affects **stdout only**. Diagnostics stay on stderr at every
`--log-level`, so `--output json` is pipeable into a parser with no filtering:
```powershell
.\target\debug\girsync sync --src D:\game-old --dst D:\game-live --dry-run --output json |
    ConvertFrom-Json | Where-Object event -eq copy | % path
```

Each record is *also* logged, as a `debug` `tracing` event carrying the same
`event` name and fields — its run's terminal record excepted, as below — so the
log file contains the same data plane without being asked for it twice in two
shapes.

Whether that event is written is decided by what the run has a subscriber for,
not by `--log-level`: the console layer is filtered by that flag, but the file
layer is filtered by `--log-file-level`, which defaults to `debug` in a debug
build and `info` in a release build. So a debug-build file log captures more than
the default `info` console; a release build needs a higher file level for that.
The exception is the terminal record — a run's `SUMMARY`, or `update`'s sole
record — which is logged at `info` under the same `report` message, so a release
build's default file level still keeps it (the default `info` console shows that
one event too; `--log-level warn` hides the console copy and keeps the file's).

### sync

Mirrors `src` → `dst`. It prints its **plan** first — the diff, exactly as
`compare` reports it — and then the actions, as it takes them.

#### The plan print, and why there is only one summary

```
.\target\debug\girsync sync --src D:\game-old --dst D:\game-live --dry-run --why
MISSING only_src.txt
CHANGED changed.txt why=stat-size
COPY only_src.txt because=missing
COPY changed.txt because=changed
SUMMARY renamed=0 mkdir=0 copied=2 ... dry_run=true
```

`because` is the **bucket**, not the reason: `missing`, `changed` or `type-conflict`.
It is coarser than `why=` on purpose — the reason a path is `CHANGED` lives on that
path's plan line, and repeating it on the action would put one fact in two places
with two vocabularies. The hard rule is that **an action line carries `because=` and
never `why=`**; anyone wanting the join has both records for the same path.

The stream is segmented, in this order:

| segment | what it is | when |
| --- | --- | --- |
| `RENAME` | dst's casing aligned to src's | before the diff — it has to be, or the diff has no exact keys to compare |
| the **plan** | the diff, through the same `report::verdict` `compare` uses | up-front, once the diff exists |
| the **actions** | what the apply phases do, in apply order | as they happen — so with more than one rw operation permitted the `COPY` lines come out in **completion** order, not plan order |

Several things follow from that split, and they are the point:

- **The plan line answers *"why did it decide that"*, the action line answers *"what
  is this tool doing"*.** A `COPY` names the bucket that caused it and never repeats
  the reason, which lives on that path's plan line. A consumer wanting every
  `CHANGED` with its cause reads the plan; one wanting what the run did reads the
  actions. Neither has to join streams.
- **A `MISSING` file appears twice** — once in the plan, once as a `COPY`. That is
  deliberate: it is what makes the plan independently parseable without correlating
  it against what followed.

**The exit code stays `0`.** Printing a plan makes `sync` *look* like `compare`, and
`compare` exits `4` on a difference. `sync` must not: its exit code reports whether
the run *succeeded*, not whether it had anything to do, and returning `4` would break
every script that syncs a partly-different tree — the normal case. The diff never
reaches `report_diff`, so `Diff::total()` is not an exit code on this path.

There is exactly one `SUMMARY`, and it is `sync`'s own — counting actions. The diff's
own summary is dropped: two differently-shaped summaries in one stream would make
"the last line is the summary" true only by luck.

Mirrors `src` → `dst`. The internal phases, in the order they run, are named in
`commands/sync/mod.rs`, which also says what each one's order protects:
**validate the roots, then back up and snapshot**; **open both caches, then
phase A on each side**; **pair plan**; **resolve both sides**; **mkdir
preflight**; **rename dst paths to src casing**; **diff, plan and the guards**;
**the dry-run records, or the apply**. The steps below are what a run reports,
not that internal order.

1. Abort if `--src`/`--dst` resolve to the same cache, if either side is a record
   path, if one root contains the other (a mirror may not contain its own source;
   compared by canonical path and component-wise, so `A`/`AB` is not nesting and
   `ROOT`/`root` is one tree on Windows), if a link inside `src` resolves to `dst`,
   to something inside it, or to a directory that contains it, if a link inside
   `dst` resolves to `src`, to something inside it, or to a directory that
   contains it (each checked after its side's walk and before any mirror change; a
   link pointing anywhere else is ordinary content), or on any IO error (dangling
   symlink, walk loop, locked file — first error aborts the run).
2. Backup `src`'s DB to `girpr-cache-backup-<ts>`, and snapshot dst's pre-sync
   state to `girpr-cache-old-<ts>` — before any write. The live
   `<root>/girpr-cache` is authoritative; `old-*`/`backup-*` are never
   auto-read. dst gets the snapshot only: it is a copy of the same bytes taken
   at the same moment, so another name for it would just be another copy of
   the same file. `--no-backup` skips both copies and `--backup-retain N` bounds how
   many are kept — see [Backups and failures](#backups-and-failures).
3. Stat both trees, then plan **across the pair** (see "Cache is a cache, not
   truth"): a file is read only if it is on both sides with equal size+mtime.
   Insensitive mode: rename dst paths to src casing (`RENAME`, two-step for
   Windows) - after the pair plan and the mkdir preflight, before the diff, so
   both sides are on exact keys. The two-step's temporary is a unique sibling
   (`.girsync_case_tmp.` plus a random suffix, a fixed short name so a source near
   `NAME_MAX` stays renameable) claimed before use, so a user file that happens
   to look like tool residue is never replaced.
4. `FIX-DIR` type-conflicts toward src kind, then `MKDIR` missing dirs, then
   `DELETE` extra files (skipped when `--keep-extra`, which spares directories as
   well as files), then `COPY` missing + changed files (skipped when
   `--missing-only`), then remove dst-only dirs deepest-first (also skipped when
   `--keep-extra`).
   **`FIX-DIR` precedes `MKDIR`** because a src directory can be nested under a
   path where dst holds a file: the fix replaces the blocker, and only then can the
   nested directory be created. The dry run reports the same order.
   A `MKDIR` path that already exists on disk as a file is refused **before the
   rename and before the plan is printed**, even when `--include`/`--exclude` hid
   that dst entry from the map. The dry run and the real run exit 3 with the same
   message naming the blocker, instead of the real run failing in
   `create_dir_all` after an earlier action had already landed.
5. Copy = truncate + write in place, preserve mtime, verify-after-copy by rehash
   (size+mtime under `--hash-all-of none`); the dst record entry is deleted *before* each
   file change. The `COPY` line is printed **as each copy completes**, so with more
   than one rw operation permitted those lines come out in completion order.
   **A destination with more than one hard link is refused before truncation.**
   The other name is the same inode, so writing through it would change that file
   too — and the verify would read the changed inode back and agree with itself.
   This is what stops a `dst` hard link to a src file from destroying the source.
   The decision is made at plan time in **both** modes: a dry run refuses the same
   tree instead of reporting a `COPY` the real run will not perform. A same-inode
   name the plan removes first reduces the count and is allowed — the default
   run's delete of an extra, or a file `fix_dirs` replaces — so this is not a
   blanket refusal of every shared inode. `copy_one` keeps its own runtime check.
   **No resume**, in the following senses: a failed mtime restore aborts the run although the
   bytes are already correct (a rerun recopies that file), and cache rows written
   since the last periodic commit are discarded when a run aborts (copies that
   completed stay on disk, but a rerun re-stats, and may re-hash, that tail before
   converging). Neither ever resumes mid-file.

**The plan in (3) runs before the rename in (3), and that ordering is
load-bearing.** The planner pairs the two sides as they are *on disk* — by the
ASCII-case fold in insensitive mode — and the rename then collapses exactly
those pairs onto the exact keys the diff compares. Why the two pairings must
differ, and what silently breaks if they do not, is in `DESIGN-NOTES.md` under
"The plan must precede the rename"; the case-only fixtures that pin it are
named there too.

**Laziness moves work between runs rather than only removing it, so the honest
summary is a trade.** With cold caches:

| run | before | after |
| --- | --- | --- |
| `sync` #1, dst has drifted | the files stat cannot settle | **none** |
| `sync` #2, nothing changed | none | the stat-equal files on src |

Run #1 is the common case and the large win: the pairs size settled are never
opened. Run #2 is the cost — a lazy scan records stat without a digest, and the
only thing that writes a digest during a sync is `copy_one`, which records into
**dst's** cache, so a second run finds stat-equal pairs whose src side has no
digest and must rehash src. In the documented workflow (`update` src → `compare`
→ `sync`) the caches are already populated before `sync` runs and both versions
cost nothing, so the cost only appears when `sync` is run repeatedly with nothing
in between — which is when there is nothing to copy.

The pre-drop in (5) is belt-and-braces, not the safety mechanism — every way a
copy can die is already caught by size (truncation makes a partial file
strictly smaller), by mtime (stamped only after a complete write), or by the
pre-copy digest no longer matching. It stays because it costs one batched write
and depends on none of those. Do not treat a *missing* row as a crash signal,
though: a scan may legitimately record stat without a digest, so absence proves
nothing.

`--dry-run` reports the `RENAME` steps it would perform, then
`FIX-DIR`/`MKDIR`/`DELETE`/`COPY`/`RMDIR` + `SUMMARY` in apply order, and writes
nothing (no backups, no cache updates, no FS changes). Its records are the same
ones a real run reports, with `dry_run=true` on the `SUMMARY`; see the
`--dry-run` section below.

### Backups and failures

A backup is a **recovery aid, not a correctness mechanism**. The live
`<root>/girpr-cache` is authoritative, and a `girpr-cache-backup-*` copy or a
`girpr-cache-old-*` snapshot is never read back automatically: no run's answer
depends on one, and no run restores from one for you.

What a run leaves behind is therefore a **policy**, not a fixed step:

| | a `sync` copies aside |
| --- | --- |
| default | src: `girpr-cache-backup-<ts>`; dst: `girpr-cache-old-<ts>` (dst's pre-sync state) |
| `--no-backup` | nothing — no copy, no snapshot |
| `--backup-retain N` | the same, but the folder is bounded to `N` copies of each prefix — the oldest are removed, and a copy a live run is still using is left alone |

`update` and `compare` copy the cache they open — `girpr-cache-backup-<ts>`
beside that folder's cache — and `sync` adds dst's `old-*` snapshot on top.
`--no-backup` skips every one of them, and a record side is never copied at
all: it is opened read-only.

`--backup-retain N` counts **per prefix and per directory**: the
`girpr-cache-backup-…` copies beside src's cache and the `girpr-cache-old-…`
snapshots beside dst's cache are separate lists, each bounded to its own
N. The bound covers both lists in every folder the run touches, so a
folder used as a source and as a destination is bounded on its copies and on
its snapshots alike. `N` must be at least 1 — `--backup-retain 0` is refused
with exit `3`, and `--no-backup` is how you ask for no copies at all. Without
the flag the copies accumulate and are cleaned by hand.

The bound holds a folder to `N` copies while no copy in it is spoken for by a
live run. It removes the **oldest** copies it is allowed to remove, and a
copy that is spoken for is left alone and does not spend the removal budget —
the bound walks on to the next copy in age order instead. That next copy may
be one of the newest ones, so the bound can take a copy that is among the
newest `N` and leave an older copy in its place: the copies a folder keeps
are not necessarily its newest. A folder holds more than `N` for as long as
there are not enough copies the bound may remove to make the count up.

The bound is about the **folder**, not about the run: it is applied whether or
not this run copied anything aside. A folder whose cache is absent, and a
`--no-backup` run, are bounded just the same — the copies already sitting
beside a folder are the ones the bound is about, and a bound that only took
effect when a new copy was made would leave them there forever. A dry run
still writes nothing at all, so it bounds nothing.

The bound is applied when a folder's cache is **opened for writing**, so it
runs under that cache's own lock. While one run holds it, no other run is in
its run phase for that folder's cache.

A cache that does **not** open is bounded as well, because the bound is about
the folder and not about the open: a corrupt cache that the open refuses would
otherwise leave the copies beside it to accumulate until `--ignore-cache`
rebuilt the cache. The bound runs under the
cache's own lock there too, taken for the bound; a lock another run holds
means that run is in its run phase for the folder and bounds it itself, so
that run's copies are left alone. The lock is taken on the cache file
whatever the file can be opened for, so a cache that is not writable is still
locked; only a cache that cannot be opened at all — not even for reading —
has no lock to take, and is bounded without one.

**A copy appears whole, or not at all.** It is written under a working name
(`girpr-cache-partial-` with a start stamp and a unique suffix) and published
under `girpr-cache-backup-<ts>` (or `girpr-cache-old-<ts>`) once it is complete,
so a name in a copy list never
holds half a backup. A file copy is published by linking it into place, so the
name is created with the copy's bytes in it — there is no moment at which the
name is there and empty — and the link fails if the name is taken, so two runs
cannot publish onto one name. A filesystem that cannot link a file has no such
publish: the copy is renamed onto a name it claims first, and the name is
briefly empty until the rename lands. The rename has to be able to replace
the claim for the copy to land at all; where it cannot, the publish fails
loudly and the run reports the failure rather than a backup that is not
there.

**A name of that shape that is taken is stepped over, not reused.** The copy
is published under the next name of the family instead: `girpr-cache-backup-<ts>`
and then its numbered spellings, and the same
family of names for the `girpr-cache-old-…` snapshots and for the working
`girpr-cache-partial-…` name. **That family of names is bounded** — the plain
name and its numbered variants up to a generous limit — so a
claim cannot spin forever over a pathological folder: a publish that finds
every one of them taken fails loudly, and the run reports the failure rather
than a backup that is not on disk.

The claim is what keeps two runs off one name, and a bound that meets one
cannot tell it from a published copy, so on a filesystem that cannot lock a
file the claim can be taken away; a publish that finds its claim gone fails the
run loudly rather than landing the copy on a name it no longer holds. The claim
has to be **this run's** for that check to mean anything, so the publish asks
whether the name still holds the object it created, and not merely whether
something is at the name: if the claim was taken away and another run took the
name and published there, the copy is not landed on it either, and that run's
copy is left alone.

Dropping a claim retries a removal that fails transiently a few times; a
removal that still will not go **renames the claim aside** under the working
prefix `girpr-cache-partial-<ts>`, so the empty leftover is not a name the
bound reads as a published copy: it never counts towards the bound and is
never the one the bound keeps in place of a whole copy. Only a claim that
can neither be removed nor renamed aside is left behind — an empty file
under `girpr-cache-backup-<ts>`, which the bound does read as a published
copy — and that leftover is **warned** about rather than failing silently.

That check and the rename that follows it are two calls, and there is no
portable rename that is conditional on the name holding this run's claim, so
a claim taken away between the two is still landed on: the gap is narrow
and it cannot be closed. It is only reachable on a filesystem
that can neither link nor lock a file — with a link the publish is atomic,
and with a lock the record below keeps a bound off the claim until the run
opens the folder's cache.

The ask and the removal are two calls: no portable call removes a claim by
what it is rather than by what it is called, so a claim taken away in between
is still removed. The same goes for the claim a file copy drops when its
rename does not land — the name is asked about again first, so another run's
published copy is left alone, and the gap between the ask and the removal
cannot be closed. Renaming a claim aside after its removal retries fail is
two calls the same way — the name is asked about again immediately before
the rename, onto a working name claimed exclusively first, so the rename
can only ever replace that claimed name — and its gap cannot be closed
either. These gaps are only reachable on a filesystem that cannot
lock a file, because the record below keeps a bound — and another publisher —
off the name until the run opens the folder's cache.

A copy that is still being written is not one of the copies the bound ranges
over: a run that merely opens a folder cannot remove the copy another run is
making there, however often the bound is applied. The bound never removes the
copy the run itself made either — the run that reports a backup is the run
that has to keep it — and the count is made up from the next copy in age
order instead, so the folder ends within its bound as long as there are
enough copies the bound may remove to make the count up.

**The copy a bound spares is the one the run applying it made.** A copy
another run published is an ordinary copy again, so the bound takes it like
any other and keeps the newer copies in its place. A run that published a copy
and never opened the folder's cache is the exception: the copy waits for the
next run that opens that folder, which adopts it and spares it too — an older
copy kept in place of a newer one, for one bound cycle. The command line runs
one command per process and the copies waiting live in the process, so this
needs two runs in one process to happen.

A run whose open **failed** is not that next run: the open is the boundary,
and an open that failed did not cross it, so the copies keep waiting for the
run that opens the folder. The bound that failed run makes — a cache that
does not open is bounded as well — still spares them: it cannot tell which
of the waiting copies are its own from the ones an earlier run in the same
process published, so it spares them all, and the folder can hold more
copies than its bound for a cycle.

**A copy another run has published is spared while that run is still using
it.** A copy is published before the run opens the folder's cache, so there is
a short window in which the cache's own lock does not yet speak for it, and a
bound running in that window could take the copy away from the run that is
about to report it. So a published copy carries a **record** of its own —
`girpr-cache-hold-backup-<ts>` beside `girpr-cache-backup-<ts>`, and
`girpr-cache-hold-old-<ts>` beside `girpr-cache-old-<ts>` — and the run that
published it holds a lock on that record until it opens the cache. A bound
that finds the record locked leaves the copy alone; a bound that finds it
unlocked takes the copy like any other, because the lock is released when the
run ends and when the run is killed, and a record that nothing holds says
nothing. A record that cannot be read, or whose lock the filesystem cannot
test, says nothing either: nobody can be holding a lock on a file that cannot
be locked, so it does not spare the copy for good. A spared copy does not
spend the removal budget either, so a folder can hold more than `N` copies
while one of them is spoken for. The name a copy is
published under still says when that copy became whole, so a bound takes the
oldest copies first — a copy that took a while to make is not treated as an
old one the moment it lands.

A record is tool state: it is never mirrored as content, it is not one of the
copies the bound counts, and one left behind by a killed run is reclaimed by
the next bound.

A filesystem that cannot lock a file cannot say any of this: there is no
record to take, so the copy is published as it was before records existed —
spared by the run that published it, but not by another run's bound — and the
run does not fail over a mark it cannot make.

**What a failure leaves behind.** The copies are made *before* the caches are
removed, so a run that fails while removing them never loses the copy:

- src: `girpr-cache-backup-<ts>`, plus the live `girpr-cache` if src's own
  removal is the one that failed;
- dst: `girpr-cache-old-<ts>`, plus the live `girpr-cache` if dst's own
  removal is the one that failed.

The removals run src first, so a failure on dst's side leaves src with its
copy and **no** live cache — that one is rebuilt from disk on the next run.

That is not a bug — the copy is what the removal was for — but it is the state
a failed `--ignore-cache` leaves, and it is worth knowing before you go
looking for "the missing cache". The next run with `--ignore-cache` removes
what is left again; the copies are there to look at, and the tool will not
look at them for you.

With `--no-backup` there is no copy at all, so `--no-backup --ignore-cache`
removes the cache and keeps nothing: the cache is rebuilt from disk on the next
run. That is the one combination where the removal has no safety net.

A copy that fails is not left behind — the working file is removed rather than
sitting there looking like a backup — and the run fails rather than report a
backup it does not have. A sibling's name is *claimed* — the link that publishes a file copy — so two
runs against one root cannot end up writing the same file.

A run that is killed mid-copy can leave the working file behind — under the
`girpr-cache-partial-` prefix — because the process died before the copy was
published. A run that was *not* killed can leave it behind too: once the copy
is published the working file is scratch and is removed, and that removal can
fail, which the run warns about. The copy itself is published and whole
either way, so the run does not fail over the leftover. It is tool state and
is never mirrored as content, and **the bound never ranges over a working
name**: the bound ranges over the published copies — the `girpr-cache-backup-*`
copies and the `girpr-cache-old-*` snapshots — and a working name is a copy
that is still being made, so a bound that could select it could take away the
copy another run is making there. Nothing reclaims a working name, so remove
it by hand. That is the same answer a converter's temporary gets, and for the
same reason: a name a live run is writing is not the tool's to sweep away —
see [Commands](#commands).

A run killed between publishing a copy and opening the folder's cache can also
leave that copy's record behind — `girpr-cache-hold-backup-<ts>` or
`girpr-cache-hold-old-<ts>`. Unlike the working file, a record nothing holds
says nothing: the next bound takes the copy like any other copy and reclaims
the record with it.

A publish that could not land its copy can leave the **claim** behind,
because the claim's removal can fail even after its retries. The claim is
then renamed aside under the working prefix `girpr-cache-partial-<ts>`:
it is tool state and is never mirrored as content, and no bound ranges
over a working name, so the bound never counts it. Only a claim that can
neither be removed nor renamed aside stays where it was — an empty file
under `girpr-cache-backup-<ts>` — and that leftover is warned about. The
bound reads that name as a published copy, so it counts towards the bound
and the bound reclaims it like any other copy once the folder is over its
bound.

### `--dry-run`

Every subcommand takes it, and it means one thing everywhere: **write nothing at
all** — no file tree change, no cache created, no cache updated, no backup.

The flag is on `CommonArgs`, not on one command, because that is the only way it
stays one flag. `sync` additionally threads it into the rename and apply phases,
which are the only filesystem writes in the crate; the cache half reaches every
command through `ScanMode::dry_run`. `compare-self` accepts it and warns, since it
opens the record read-only and resolves the folder side against an in-memory
handle — a script passing `--dry-run` everywhere should not break on the one
command that is already safe.

**A dry run must answer the same question, not a smaller one.** This is the part
that is easy to get wrong: a dry run still stats the tree, still reads cached
digests, and still hashes whatever stat alone cannot settle. It does the same work
and takes the same decisions; only the writes are gone. Skipping the hashing would
make it cheaper and *wrong* — it would report the answer to a different question.
That is also why `SideCapability`'s `can_hash_from_disk` stays true under a dry run.

The testable form of that is **`ScanStats` is identical in both modes**, and it
is asserted as a whole struct rather than field by field, so a counter added
later cannot quietly start reporting a write's outcome instead of a decision.
The ways to get that wrong are instances of one mistake — gating a *decision*
or a *count* behind the write handle instead of gating only the write:

- Computing the prune set inside `if let Some(w) = batch` makes a dry run report
  `pruned = 0` over a tree a real run prunes. How many rows *would* be dropped is
  an answer; only the `remove` calls are writes.
- Falling back to an in-memory cache for a corrupt one under `--dry-run` makes a
  dry run report a confident verdict over a cache neither mode could read — worse
  than crashing, because it looks like an answer. A corrupt cache is a hard error
  in both modes, and a dry run refuses exactly as a real run does.

Enforcement is structural rather than per-command: `effective::open_folder_cache`
is the single place a folder's cache is opened, so no command can honour the flag
incorrectly by opening the wrong kind of handle. Under `--dry-run` it opens an
existing cache read-only, and serves a missing one — or one `--ignore-cache` would
have discarded anyway — from an in-memory DB; each of those still yields the same
effective map a real run would. `--dry-run --ignore-cache` is thus the one
combination that asks for something a dry run may not do, so the cache is treated
as *absent* rather than rebuilt; the folder is scanned from disk alone, which is
what a real `--ignore-cache` run does too. A **corrupt** cache is deliberately not
in that list: it is the one state where the cache is neither absent nor discarded,
and it is a hard error in both modes.

`sync`'s dry-run and real-run outputs are the same document. The `SUMMARY` uses identical field
names — `renamed`, `mkdir`, `copied`, `deleted`, `rmdir`, `missing_only`,
`keep_extra` — and the action records share one vocabulary and one order
(`FIX-DIR`, `MKDIR`, `DELETE`, `COPY`, `RMDIR`, which is apply order). The dry
run's only addition is `dry_run=true`, so a caller reading either does not have to
know which it got.

The two modes are compared as a **segmented** comparison. The plan and the renames are decided
before anything is written, so they are compared **ordered, field for field**. The
actions are reported as they complete, and completion order is a function of I/O
timing rather than of the plan, so they are compared as a **multiset** — with the
count asserted separately, so a duplicate cannot hide in a set. That weakening is
unavoidable rather than something to engineer around: the alternative is to keep
emitting after the pool joins, which would serialise the reporting behind the work
it reports on.

**A dry run and a real run are not comparable as one ordered document.**
`COPY` lines are emitted inside the copy worker, so a run with
`--rw-threads 4` prints them in whatever order the files finish — a fixture of
equal-length names comes out shuffled on every run. The *set* and the *count*
are what the tests assert; the order is not, and no test may depend on it.

The emit is serialised by a leaf mutex rather than left to each thread's
`println!`. `Report::emit` prints a line and logs a matching event as one unit, and
without it two workers could interleave between the two, putting a log event about
one file between the line and the event for another. The lock is held for exactly one
emit and never across the copy, so it does not serialise the work it protects.

`rmdir` is exact rather than omitted, which is why it is *planned*:
`build_plan` decides the set (see `Plan::rmdir`), so the same count is available
before anything is written as after.

That plan step is also where the one genuinely tricky case lives. `copy_one`
clears a dst *directory* out of the way when a planned copy lands on one, and it
does so recursively — so that directory's whole subtree is gone before the rmdir
pass could look at it. Those directories are excluded from the plan; counting
them would promise removals that cannot happen. `--keep-extra` spares the set
entirely, directories as well as files.

Tests pin the whole thing: both caches come out byte-identical and the verdict
matches; the two runs produce *equal effective maps*, which is stronger than
agreeing on printed verdicts — two runs can print the same `CHANGED` lines while
having hashed different files and reached the same conclusion by luck, whereas
the maps hold the digests themselves. `ScanStats` is compared as well, and the
fixture is guarded so neither equality can pass vacuously by hashing nothing.

## Core semantics (must-know for AI edits)

- **One writer per channel.** stdout records go through `report::Report` and
  nowhere else — there is no second `println!` a report can escape from.
  Diagnostics go through `tracing` with named fields and are never formatted into
  a message string: a value belongs in a field, not in prose. Per-command spans
  carry the whole run's config (including `output`), so every event inside is
  correlatable. `Report::emit` is where a record becomes both a stdout line and a
  `debug` log event, so those cannot disagree.
- **Cache = redb file** at `<root>/girpr-cache`. Key = `/`-separated
  relative path (UTF-8; case preserved as stored). Value in the `entries` table
  = a format-marker byte followed by a positional `postcard` `FileRec`: `kind`,
  `size`, `mtime_ns` (ns since epoch), then `hashes` as a list of inline
  `(algorithm name, raw-digest bytes)` pairs — not a map and not hex. The
  `meta` table holds one row, under one key, containing the same marker byte
  followed by a positional `postcard` `Meta` of `version` and `case_sensitive`.
  A `meta` row written before the marker existed (the bare pair, under either
  of the two versions that carried it) still decodes; encoding always writes
  the marked shape. The marker constant, the field order
  and the pair layout belong to `tools/sync/cache` (`wire.rs`, `schema.rs`) and
  are pinned by that crate's literal-byte tests; this paragraph is a reader's summary, not a
  second wire spec.
  `girpr-cache*` (DB file, backups, olds, and the records that say a copy is in
  use) is always excluded from scans — at **any depth**, since a nested root or
  a followed link can bring its own cache into the walk, and it is tool state
  rather than content. The prefix match
  folds case on Windows only, where a case-only rename of the cache is the same
  file; POSIX spellings stay exact. A converter's temporary is one of them
  (`girpr-cache-json-<random>.redb`); its exact name, its single-rename publish
  and its drop-cleanup are owned by the
  [`cache-json` README](cache-json/README.md). A conversion that was killed
  leaves the tool's own residue behind rather than a file that looks like
  content.
  Unsupported cache versions are rejected; rebuild with `--ignore-cache`.
  The one readable older version is the previous schema, whose only change
  since is a typed digest slot the inline-pairs wire shape makes transparent:
  a read/write open migrates its `meta` row to the current version and a
  read-only open reads it as it stands.
  Algorithm names are stored **inline, as text** — deliberately, so a cache written
  by a newer build with an algorithm this one has never heard of stays readable: the
  unknown digest is carried through scans and written back rather than dropped.
- **Cache memory.** Every redb handle gets a **bounded page cache** — the budget
  redb may spend on pages it has cached. The default is modest on purpose:
  `cargo nextest` runs one process per test, so parallel tests each get their
  own. `GIRSYNC_CACHE_SIZE_MIB` raises or lowers it, in MiB, and applies to
  **each handle** a run opens — so a `sync` that opens src's and dst's caches
  gets that budget twice. It is read once per process, so every handle in a run
  gets the same size. A value that is not a positive whole number of MiB is
  ignored and the default is used, with a warning; a value too large for the
  platform to address is capped at the largest count whose bytes still fit.
- **Read-only vs read/write opens.** `open_db` takes a `CacheOpen`:
  `ReadWrite` may create the file, back it up, and reconcile `meta`;
  `ReadOnly` requires an existing, readable-version cache and never opens it for
  writing, so the file comes out byte-identical and every write method on the
  handle fails. A read-only open cannot rewrite `meta` when the recorded
  `case_sensitive` flag disagrees with the run's mode; since that flag is
  informational, it warns and continues rather than refusing the cache. Any
  other schema version is still fatal in both modes — the previous readable
  version is the one exception: a read/write open migrates it (see above) and
  a read-only open reads it without rewriting. Record sides and `sync --dry-run`
  both use read-only opens.
- **One cache per run.** A read/write open locks its file exclusively, so a run
  must never name the same cache twice. `compare` and `sync` both reject a
  `--src`/`--dst` pair that resolves to one cache file — the same folder twice,
  the same record twice, or a folder paired with the record inside it.
  Resolution is by *canonical* path, so two spellings of one target (`F/sub/..`
  vs `F`, or `ROOT` vs `root` on a case-insensitive filesystem) collide too, even
  on a fresh tree where the cache file does not exist yet. Exit `3`.
- **Cache is a cache, not truth.** Disk governs. `update` always populates the
  requested algos. `compare` and `sync` decide **per pair**, by
  `planner::plan_pairs`: a path needs a digest only when it is a file on both
  sides with equal size and equal mtime. A `MISSING`, `EXTRA`, `TYPE-CONFLICT` or
  already-`CHANGED` path costs no read at all, and neither does a stat-differing
  pair under `--no-trust-cached-hashes` — distrusting the cache does not make an
  unequal size uncertain. A `MISSING` file is still copied, because `copy_one`
  digests src as it copies and re-hashes what it wrote to verify, returning the
  record it caches; that pair of hashes is the only hashing such a file needs.
  Both commands therefore leave **stat-only
  rows** for paths they did not hash, which is a valid state for a *folder* side:
  the next run sees a fresh row with nothing cached and asks for a digest, which
  it is able to do. It is **not** a valid state for a *record* side, which is why
  the planner's coverage check exists — see below.

  The stat short circuit is `planner::StatTrust::settles`, **one predicate read by
  both the planner and the diff**. `--no-trust-size` and `--no-trust-mtime` switch
  parts of it off, and both together switch all of it off. They have to be the
  same rule in both places, and the mutation that matters is a disagreement:
  a digest the planner computes that the diff never consults, or — worse, and
  silently — a pair the planner called settled that needed a digest nobody
  computed. The planner's decision travels out in `PairPlan::stat` rather than
  being read from the flags a second time, so the two cannot drift. Both
  directions of that mutation are caught by `stat_trust.rs`.

  One consequence is load-bearing enough to state separately: the diff may only call a
  pair equal when it actually compared something. That holds for every run with a
  digest requested, and **stops holding when none is** — which is why the flags cannot
  be combined with `--hash-all-of none`. See the refusal, above.

  The same `plan_pairs` call that decides what to read also decides whether the run
  *can* be answered, and it does so over the undecided set only, before any read.
  A side's availability is `cached ∪ hashable`, with deliberately **no trust term**:
  `--no-trust-cached-hashes` asks a side to re-read rather than reuse, and a record
  has no filesystem to re-read, so the flag changes nothing a record owes. A
  non-hashable side short of a requested algorithm on an undecided pair is fatal
  (exit `3`). `resolve_record` therefore never has to check anything — the planner
  does not plan work for a side that cannot hash, so there is nothing it could have
  failed to deliver. That is what closes the last false clean: `hashes_differ` skips
  an algorithm either side lacks, so an uncovered pair would otherwise fall back to
  the size+mtime that had already agreed and the run would report `CHANGED = 0`
  about content nobody read.

  `--hash-all-of` / `--hash-any-of` (above) is the *which* half of the same
  decision, and the planner's answer to it is also per pair:
  `PairPlan::required` maps each src path to the algorithms that settle it, and
  `diff_maps` consults that rather than a run-wide list — under `all-of` every entry
  *is* the whole requested list, so a uniform run is described just as well by a
  run-wide list, but the per-path form is what lets one run settle different pairs
  by different algorithms. Availability bookkeeping is identical in both modes
  ("can this side obtain algorithm `a`" does not depend on the mode); only the
  requirement differs. Under `any-of` a side with a filesystem can therefore never
  be the short one, which is why an `any-of` coverage failure always names a
  record — by construction, not by a guess at which side it was.

  The two modes are not equally strict about *which* algorithms fail, and conflating
  that is a real trap: under `all-of` every algorithm a side cannot obtain is a
  failure, but under `any-of` a record short of `sha256` is perfectly answerable by
  `md5`. Recording every shortfall in both modes makes `any-of` fatal for exactly
  the records it exists to rescue. So `all-of` accumulates the shortfall and
  `any-of` defers entirely to `pick_one`, the one place that knows whether *nothing*
  is obtainable.

  Separately, and needing no knowledge of the other side, a folder side
  **corrects its own cache** as it walks: a stale row (stat no longer matches
  disk) loses its digests, and an orphan (file gone) is dropped. That is phase A
  work, so it finishes before the planner runs and the entries the planner reads
  are already self-consistent — a stat-differing pair can never be judged against
  a pre-change digest. `--no-trust-cached-hashes` cannot suppress it: distrusting
  a cache means do not *reuse* it, never keep the rows that are wrong. Both
  corrections go out through `merge_row`, which keys on the stat alone —
  unchanged stat merges over whatever the row had, changed stat drops every
  stored digest. Both corrections are decided unconditionally — a dry run reaches
  the same prune set and the same row contents — and only the *writes* are
  suppressed, so `ScanStats` is identical in both modes. Missing cache is created;
  corrupt cache errors (exit 3,
  `--ignore-cache` backs up + rebuilds).
- **Case rules.** Stored names keep their casing. `--case-sensitive` (default
  **false**): within one side, two live/record paths differing only by ASCII
  case is a fatal conflict; across sides it is `CASE-MISMATCH` (compare) or
  rename-dst-first (sync). If disk casing differs from the cached key, the key
  is fixed to the disk name first with hashes reused. Mode mixing never errors
  by itself — the meta flag is informational; the same record works in both
  modes.

  **The fold is ASCII case only.** The path key folds ASCII case and nothing
  else, so two spellings that differ only in ASCII case are one path **across**
  the two sides — `Readme.TXT` and `readme.txt` are the same path in the
  default mode — and a fatal conflict when they sit on **one** side, as the
  rule above says. `Ärger` and `ärger` are **two**: a Unicode fold would merge
  spellings that some filesystems keep apart, and there is no portable case
  table to consult instead. So a case-only difference that is not ASCII is not
  a `CASE-MISMATCH` at all, but two different paths: one `MISSING` and one
  `EXTRA`.

  **Neither fold is the filesystem's own case table.** Windows treats `Ärger`
  and `ärger` as one file and the Kelvin sign and `k` as two, so the
  ASCII-only key keeps apart a pair the disk has merged, while the containment
  and link-overlap checks — which compare names the way Windows does, with a
  Unicode fold — merge a pair the disk keeps apart; there is no portable exact
  NTFS fold, so the approximation is kept rather than guessed at.

  **The fatal conflict is what makes the rename pass an index rather than a scan.**
  Both sides are keyed by that fold, so every src key is a hash lookup; that is
  equivalent to scanning dst only because a folded key maps to one path *per
  side*, which the mixed-case guard makes fatal. The rule, its two questions and
  its enforcement are in `DESIGN-NOTES.md` under "The fold sites"; the cost of
  the index is in "Cost model" below.
- **Filters.** globset patterns (compiled through `girpr-filter`, reached via the leaves crate's `filter.rs`) on relpaths; `--include` narrows, `--exclude`
  wins over include. Excluded paths are treated as nonexistent on **both** sides
  (skipped in walks, filtered from records, pruned from DBs, kept untouched in
  dst during sync). An excluded directory excludes its whole subtree, so
  `--exclude link` covers `link/x.txt` as well as `link`. An include that matches
  only a descendant keeps the ancestor directories in the map, which is what
  keeps a link above an included path visible to the plan. Glob case-sensitivity
  follows the case mode.
- **Symlinks** are followed (`--max-depth`, default 10, applies to the whole walk —
  raise for deep trees; a directory at the cap is not descended, and the walk
  warns when one stood there). Dangling links abort. Link targets outside the root are
  followed and materialized as plain files/dirs. On Windows only the redirecting
  reparse tags (symbolic link, junction) are links; other reparse points (cloud
  placeholders, dedup, AppExecLink) are ordinary entries and are copied and
  removed as such. A `dst` link to a **file** is
  followed and written through: the copy lands on the target, unless the target
  resolves into `src`. When that target is inside `dst` and `src` does not have
  the target's path, the target is the link's content, not an extra: the plan
  keeps it (and the directories above it) instead of deleting them, and it keeps
  every link component on the way to it in both the walk's spelling and the
  canonical one, with their ancestor directories. The target is matched as the
  entry the walk reported (case-insensitively on Windows), so a link text with
  different casing obeys the same rules. If `src` does have the target too, the
  link and the target are one file, so a plan that would copy either path is
  refused before any change; two or more kept links that resolve to one terminal
  are judged as a set, refused if any of them would be copied and left alone
  when none is. A **dst** link that
  reaches `src` (its target is `src`,
  inside it, or is a directory containing it) is refused before any mirror change
  with the same `disjoint` rule as a src link into dst, because a file link at a
  copy path would otherwise truncate a source file. A `dst` directory link where
  `src` has a file is unlinked, and the file is written in its place, when the
  link points outside `src`.
  Deleting an extra directory link removes **the link**, never its target: a path
  under a `dst` link is never deleted through it, and the link is removed when
  `src` does not have that path. A **src** link that reaches `dst` (its target is
  `dst`, inside it, or is a directory containing it) makes the trees overlap
  through the walk and is refused before any mirror change; a src link pointing
  anywhere else is ordinary content and is materialized. Independently of the
  plan, no removal may target a path whose directory resolves inside `src`, so a
  mirror cannot delete the files it is copying. A link `src` **also** has is not a write-through
  path: a run that would create, fix, copy or rename through it fails before
  touching the filesystem, naming the link (remove it, or `--exclude` it). Its
  extra descendants are left in place, so a default run fails rather than exit 0
  on a tree it did not converge; `--keep-extra` and `--missing-only` accept that
  non-convergence. **Hard links are not symlinks** and are not reported by
  `try_is_link`. A destination with more than one hard link is refused before
  truncation (see `copy`), in both `--dry-run` and a real run because the
  decision is a plan-time preflight; a same-inode name the plan deletes first (or
  a file `fix_dirs` replaces) is accounted for, so a default run that removes the
  extra succeeds. Otherwise a hard link is compared and copied as an ordinary
  file. Unix reads the count and identity from `nlink`/`dev`/`ino`, Windows from
  `GetFileInformationByHandle` (volume serial + file index).
  Dirs compare by presence only.
- **Exit codes:** `0` ok/equal · `2` CLI parse error (clap) · `3` fatal at runtime
  (bad flag values, both sides naming one cache, IO/verify/corrupt — message on
  stderr;
  note runtime usage mistakes also exit `3`, unlike `girpr`'s `1`)
  · `4` compare found diff. `--rw-threads 0` is a runtime error → exit `3`;
  conflicting `--rw-threads*` combinations are a parse error → exit `2`.

## Typical dev workflow

```powershell
cargo build -p girsync
.\target\debug\girsync update --dir D:\game-old          # record the reference
.\target\debug\girsync compare --src D:\game-old --dst D:\game-live   # exit 4 + diff list
.\target\debug\girsync sync --src D:\game-old --dst D:\game-live --dry-run
.\target\debug\girsync sync --src D:\game-old --dst D:\game-live --rw-threads 4
.\target\debug\girsync compare --src D:\game-old --dst D:\game-live   # exit 0
```

### Build

girsync declares no optional features; its one native storage dependency is
redb, reached through `girsync-cache`:

```powershell
cargo build -p girsync
```

Same, machine-readable — `--output json` on stdout, logs still on stderr:

```powershell
.\target\debug\girsync compare --src D:\game-old --dst D:\game-live --output json |
    ConvertFrom-Json | Where-Object event -eq changed | % path
```

Record-vs-folder without touching the folder's cache:

```powershell
.\target\debug\girsync compare --src D:\game-old\girpr-cache --dst D:\game-live
```

Is a folder's own cache still in step with it? (`compare-self` never writes, so
this can be run at any time; it rehashes whatever size+mtime cannot settle):

```powershell
.\target\debug\girsync compare-self --dir D:\game-live              # exit 0 = in step
```

### The suite

The runner is **`cargo nextest`** — `cargo install cargo-nextest --locked`, or
the prebuilt release for the platform. The shared defaults are in
[`../../.config/nextest.toml`](../../.config/nextest.toml).

```powershell
cargo nextest run -p girsync
```

The number of cases is not written down here, because it moves every time one
is added. `cargo nextest list -p girsync` prints them all, one per line, and
`cargo nextest list -p girsync --run-ignored only` prints the `#[ignore]`d ones
on their own.

**A green run is not full link coverage.** Some end-to-end cases need
primitives a regular user cannot always create: Windows without developer mode
refuses `symlink_file`/`symlink_dir`, while a directory junction (`mklink /J`)
and a hard link are both created without elevation. `tests/symlink.rs` and
`tests/sync.rs` self-skip the cases whose primitive the host refused, printing a
`skip:` line that says why, so a locked-down host runs the junction- and
unit-level halves while the file-symlink bodies do not. The gap is closed on a
host that can create the links, not by weakening or removing the cases, and the
skip reason sits beside each case — there is no separate document to keep in
step with them.

Nextest runs **each test in its own process**; plain `cargo test` runs a
binary's tests as concurrent threads in one. The suite is deliberately safe
under both: scratch trees get random names, in-memory caches are path-keyed,
spawned binaries start from a cleared environment with explicit pins
forwarded, and in-process runs carry their log and test settings as data
(hooks and log options) rather than pinning process-global environment
variables; log capture is scoped to the run. Do not rely on process
isolation when adding a case.

**Doctests are not run**: nextest has no doctest support at all. This crate has
none, so nothing is lost.

The suite has a handful of test-only hooks of its own, carried as data on
the `TestHooks` value an in-process caller injects, and **every one of
them is off by default**: the shipped binary runs with the all-off
default, and no environment variable reaches any of them — a shell export
or a runner setting named like one of the old switches changes nothing in
a shipped run (pinned in `tests/output.rs`). A case opts in by building
the hook value it wants.

| hook (`TestHooks` field) | what it does |
| --- | --- |
| `test_cache: Memory` | a folder's cache opens against redb's shared in-memory backend instead of the `girpr-cache` file, so a case that asserts a verdict rather than the cache file pays no cache-file create + fsync per command |
| `fail_copy: <rel>` | the copy of `<rel>` fails before it opens its destination, so nothing is written |
| `fail_flush: <rel>` | the flush after that copy's write fails, so the copy fails at the flush rather than at the write |
| `no_fsync: true` | the per-file `sync_all` after a copy is skipped — the in-process test harness sets it explicitly for speed; the bytes, checks and cache records are unchanged |
| `fail_rename_before_claim: <rel>` | the case-fixing rename of `<rel>` fails before the temporary is claimed |
| `fail_rename_step1: <rel>` | the same rename fails after the claim, so the file placeholder exists |
| `fail_rename_step2: <rel>` | the same rename fails after step 1, so the entry is in the temporary |
| `gate_copy: <wait>:<on>` | the copy of `<wait>` does not begin until the copy of `<on>` has **failed** |
| `gate_release: Arc<GateRelease>` | a caller-held latch the same gate also waits on; releasing it lets the waiting copy proceed without `<on>` failing, for a run a test keeps in flight while work outside it completes |
| `heartbeat_entries: <n>` | lowers the walk's heartbeat period so a small fixture can trip the `scan progress: walk` event; unset leaves the production period of 2,000 in place |
| `commit: CommitLimits { max_ops, max_bytes, max_interval }` | the copy phase's cache commits at the injected thresholds instead of the production constants; a test that needs a commit policy elsewhere passes its limits to `begin_write_with` directly |

There is no durability hook: every cache commit is
`Durability::Immediate`, in production and in tests alike.

`<rel>` is the path **inside the mirror**: `/`-separated, relative to the root,
never absolute. The copy and flush hooks name the path the plan copies — with
src's casing — and the rename hooks name the **dst** path as it is on disk
before the rename, since that is the path the pass moves.

**One hook per failure point, and the hook names what fails.** The copy
path has its own failure points, each with a hook: `fail_copy` (the copy
itself) and `fail_flush` (the flush after the write). The case-fixing rename has
one hook per stage: `fail_rename_before_claim` (before the temporary is claimed),
`fail_rename_step1` (after the claim) and `fail_rename_step2` (after step 1).
Each stage leaves a different thing behind — nothing, a file placeholder to
remove, an entry to roll back — so they are armed separately. Only the rename
fails there, so its hooks share that name and carry the point in the suffix;
the stage is in the **hook's name** and never in its value, so every failure
hook's value stays a plain relative path.

**The gate's value is split on the first colon**, and the two halves are paths
inside the mirror — the `<rel>` shape above, spelled the way the plan spells a
path: relative to the mirror's root, `/`-separated, and made of ordinary
names — each of them non-empty, neither a dot nor a parent component, and
holding no separator but `/`. A colon is the drive separator's character and
is illegal in a name on Windows, so a path inside the mirror holds none there;
and the rule is checked where the value is read on every host, so a half that
carries one anyway is not a path. A value that is not two such paths asks for
no gate at all, and **the log says so**: the value and the fact that it names
no copy are in a warning, so a typo in a gated test is visible rather than
silent.

Each hook is resolved where it belongs, and the answer cannot change under a
run. The cache backend is resolved **once, at command start**, and the
run's options carry the answer from there: the CLI path always resolves
the real file, while an in-process caller carries its choice on its
`TestHooks` value (or builds its options by hand) and gets exactly what it
asked for. The failure and gate hooks ride the same injected value, and
the **commit policy** is fixed **once, when a cache write starts**: a
batched write handle resolves its thresholds when it is opened — the
production constants, or the caller's explicit limits — and keeps them,
so every transaction it commits commits the same way, and the open's own
one-off `meta` write resolves a policy of its own when it runs. The
durability half of that policy is always `Durability::Immediate`.

The all-off default means the production behaviour: the real cache file,
a durable commit, the default commit thresholds, and no injected
failure. A copy gate that names no copy is the one value reported in the
log and ignored — so a typo is visible rather than silent.

The in-process test harness (`run_cli` and its siblings in the test
support crate) injects the flush skip explicitly for speed, so both test
runners run those cases the same way and no runner-exported variable is
inherited. A case that wants the **flush** hook turns that skip off
(`with_no_fsync(false)`): the flush only happens when the skip is off.
Spawned-binary cases run the real binary on a cleared environment; the
binary reads no hook variable, so they open the real cache file.

### Benchmarks

A small harness walks several tree shapes — **many tiny files**, **few large
files**, **deep nesting** — and prints the elapsed time and a throughput
number for each:

```text
cargo bench --manifest-path tools/sync/bench/Cargo.toml --bench tree_shapes
GIRSYNC_BENCH_SCALE=4 cargo bench --manifest-path tools/sync/bench/Cargo.toml --bench tree_shapes
```

On PowerShell the scale is an environment variable:

```powershell
$env:GIRSYNC_BENCH_SCALE = 4
cargo bench --manifest-path tools/sync/bench/Cargo.toml --bench tree_shapes
```

It is a **local measurement aid, not a gate**: it prints numbers and asserts
nothing about them, so a slow disk is not a failure, nothing in CI runs it,
and no timing threshold exists anywhere in it. `GIRSYNC_BENCH_SCALE`
multiplies the fixture size (default `1`, and a value that is not a positive
whole number is read as `1`); the tree is built in a scratch directory and
removed when the run ends, so nothing is left behind.

Each shape's line carries the walk's own counts beside the fixture's:
`files` and `bytes` are what the walk saw — the files' sizes, not the
directory's size on disk — while `fixture_files` and `fixture_bytes` are what
the tree holds. The two differ for the deep shape, whose chain is deeper
than the walk's depth cap.

## Cost model

Where a run's time goes, so a slow run can be read rather than guessed at. On a
large tree the walk and the `stat` calls dominate; everything else is bounded
by what the planner asked for.

| | cost |
| --- | --- |
| every live path | one `stat`, one cache lookup. No content read. |
| a file on both sides, size+mtime equal | one read per side per requested algorithm |
| a stat-differing, one-sided, or conflicting path | nothing — already decided |
| a copied file | **a stream, a write and an independent re-read** to verify (see "What a copy costs") |
| a cold cache | the whole tree, once, on the first run that needs a digest |
| a backup copy | one whole-file copy of the cache — src's `backup-*`, dst's `old-*`; `--no-backup` skips both |
| a backup copy's record | one small file beside it, held until the run opens the folder's cache |

Some places are index-shaped rather than nested-loop-shaped, which is the
property worth preserving:

- **The rename pass** is `O(src + dst)` hash lookups, not `|src| × |dst|`
  comparisons. It is on the default path — insensitive mode is the default — and
  the scan form grew disproportionately as the tree grew.
- **`diff_maps`' insensitive branch** walks the case-folded indices once each, not
  multiple collections plus a lookup per key.

A `compare` that writes both caches costs the same read count as one that reads
them; `--dry-run` costs the same again.

## Gotchas

- Deletes extras **by default**; in-place truncate means a killed run leaves
  truncated files (entries were pre-dropped, so rerun re-copies — verify with `compare`).
- Backups/olds accumulate by default; `--backup-retain N` bounds them, or clean
  them by hand. They are `girpr-cache*` names, so a scan never treats them as
  content — see "Backups and failures" and "Core semantics".
- `--max-depth 10` skips deeper files and the run still exits `0` — the walk
  warns (`scan truncated at max depth`, on the log channel) when a directory
  stood at the cap, but nothing on stdout says a file was skipped; set the
  cap higher for real game trees.
- **A record that cannot digest an undecided pair exits `3`.** The easiest way to
  hit this: a lazy `sync` (or any run that decided a pair by presence) leaves a
  stat-only row in a folder's cache, and the next `compare`/`compare-self` against
  it cannot compare content for that path. `girsync update --dir D:\game-old` is
  the fix, or `--hash-any-of` if the record holds *some* of what you asked for; the
  error names the record (its path says which folder), the count, the paths and the
  mode that failed. **It names the folder to run that fix on only when the record
  is a folder's own `girpr-cache`** — spelled out, so the command can be pasted as
  it stands. A record that is not a folder's own cache (a `girpr-cache-backup-*`
  copy, say) has nothing that would rebuild it, so the error says so and offers no
  repopulation; the ways out that need no rebuild are still named — `--hash-all-of
  none` always, and the other request the error offers where there is one.
- **A stat-only row can get stuck.** A row whose stat changed arrives with its
  digests dropped, and a stat difference settles the pair for free, so no
  comparison rehashes it. The repairs are `--no-trust-size` / `--no-trust-mtime`
  (when the distrusted field is the only difference) and `girsync update --dir
  D:\game-old`, which rehashes every file and writes the digest back. The full
  reasoning is in `DESIGN-NOTES.md` under "Known limits".
- **`hashes_differ` is silent, and silence is not the same claim as "equal".** An
  empty result means *no difference detected*, which is safe only while every
  pair reaching it has a digest — which `Required` guarantees for an undecided
  pair. A run that requested no algorithm has nothing to compare, so a changed
  pair could come back clean; `pair_verdict` closes that gap by reporting a
  distrusted, unconfirmed difference as `CHANGED` (`unverifiable:<fields>`).
  The invariant and why it is the worst failure this tool can produce are in
  `DESIGN-NOTES.md` under "Not on the table" ("Do not weaken `plan_pairs`' coverage
  check").
- **Concurrency defaults to one rw operation.** `--rw-threads` defaults to `1`, so an
  unflagged `sync` runs one copy at a time. That is the right default for a single
  disk and a slowdown for anyone who never passed the flag. Pass `--rw-threads 4` to
  lift it; on two drives, `--rw-dual-drive`.
- **`--rw-dual-drive` on one physical disk is slower than doing nothing special.**
  It asserts a fact about your hardware that the tool cannot check. See
  [Concurrency](#concurrency).
- **Integration tests** live in `tests/` under four declared `[[test]]` roots
  (`autotests = false` in `Cargo.toml`, so nothing is auto-discovered): each
  root pulls its case files in as modules under one crate-root `common` shim
  (`tests/common/mod.rs`, reached by explicit `#[path]`), so the lib tree
  links once per group instead of once per file. Shared girsync-coupled
  fixtures live in `girsync-test-support` (`tools/sync/test-support/`), so
  the girsync-free scratch-directory leaf stays out of it. The tests run
  against the public API, so anything they touch must stay `pub`.

  | root (`[[test]]`) | modules it pulls in |
  | --- | --- |
  | `planner` (`tests/planner.rs`) | `hash_mode/` (`planner` — the pick, `reaching_diff` — the diff consults it per path, `end_to_end`, `read_count` — the tiers, measured), `helpers.rs` (primitives), `lazy/` (`compare_self` — the audit, `compare` — verdict *and* read count per case, `sync` — its scan and the folder side's own cache), `stat_trust/` (`counters`, `verdict`, `cache_repair`, `other_commands`, `flag_surface`, `no_fallback`, `refusal`) |
  | `commands` (`tests/commands.rs`) | `cli_dispatch.rs`, `compare.rs`, `compare_self.rs`, `migration_lock.rs` (a behaviour lock for the cache layer), `public_surface.rs` (what a caller reaches without a dependency of its own), `rw_threads/` (`flag_surface` — what the family parses into, `limiter` — the gate, contended, `through_the_binary`), `update.rs` |
  | `apply` (`tests/apply.rs`) | `symlink.rs` (links in the walk, in the copy and in the deletion plan), `sync.rs` |
  | `reporting` (`tests/reporting.rs`) | `output.rs` (the stdout contract: `--output json` is the library's `verdict`, and stdout stays a clean NDJSON stream while the run narrates on stderr), `sync_plan/` (the table itself, `dry_run` — same document, no writes, `plan_print` — first segment, `as_done` — second segment), `why/` (`table` — the pair-state table, `identical` — the second bucket, `flags` — both flags through the reporter and the binary, `disagreement` — what disagreed vs what was asked for) |

  Directory groups keep their `main.rs` + sibling-module shape inside the
  root that pulls them in; `main.rs` rather than `mod.rs` because Cargo only
  auto-discovers a test target from a top-level `.rs` file, and the shared
  fixtures are one level up, declared with an explicit `#[path]`.
- **No goldens.** A whole-run transcript is a change detector wearing the costume
  of a specification: once no eager implementation exists to compare against, the
  only way to update one is to paste the actual output, which requires no
  understanding of whether that output is right. `sync_plan/` states a **table
  keyed by path** instead — each row says what a path is on each side and what the
  plan must therefore do about it — which survives a change of implementation, fails
  naming the path, and makes new behaviour a new row rather than an edited vector.
  Several things follow: the summary counts are **derived** from the plan rather than
  transcribed, so they cannot disagree with it; the `--case-sensitive` expectation
  is **derived** from the same rows by a rule, since that mode is the same fixture
  without the rename pass; and record **order** is asserted as a property (event
  kinds in apply order, each kind contiguous) rather than as a transcript — which is
  the check that can ask a new record kind where it applies. The
  whole-document comparison that remains is dry-run against real-run, and it earns that:
  both are the same code path with only the write gate differing, so a divergence
  means the dry run took a different branch. It cannot catch a *systematic* error
  though — a summary wrong in both modes passes it — which is what the derived
  summary is for.
- **Tests read records, not lines.** Anything that asserts *what was reported*
  asserts `report::Record`s — as JSON objects via `json!`, or parsed from
  `--output json` when the binary has to run (the `RENAME`/`FIX-DIR` records only
  exist there). The text rendering has its own cases in `report/record.rs`. A test whose
  point is *what was reported* should not also restate *how it is spelled*.
