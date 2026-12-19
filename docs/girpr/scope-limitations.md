# Scope-of-work limitations for `girpr`

This document specifies the shipped scope-of-work tier: the path scope and the
resource ceilings that bound what one `girpr` run may touch. Flag spellings
and defaults are owned by `--help`; exit-code and `SUMMARY` semantics are
owned by [machine contracts](machine-contracts.md). This document states
the rationale for the tier and the rules the tier contributes; it does not
restate those contracts.

**Scope:** the `girpr` crate. `gircap` is named because it is the consumer that
motivated the work, not because anything here changes it. `tools/sync`
(`girsync`) is named because some of the rules below are specified to match its
behaviour, and because glob matching is shared with it through the
`girpr-filter` crate.

---

## 1. Why the tier exists

`gircap` writes a self-contained artifact bundle per version pair: a real
`game/` fixture holding real files for the test-matrix variants, the API
responses and manifests behind them, every chunk blob, `expected/` ground truth,
and a `patchmaps/<id>.json` per capture. The bundle can be inspected from
metadata alone, rebuilt old/new offline (`gircap materialize`), and checked for
its own integrity (`gircap verify`). A consumer check against such a bundle
runs **`girpr --game-path <artifact>/game` and asserts it patches to the new
version`** — against a fixture that is a small slice of a whole install.

Pointed at such a fixture without a scope, `girpr` does exactly what it is
specified to do:

- `girpr_repair_plan::build_plan` builds the work list from the **whole live `game` manifest**
  — every common path in the live pair, and many more across the audio fields;
- `repair::jobs::run_units` runs one base-file unit per planned file (and one
  persistent-asset unit per hotfix under `--with-persistent`) in one `--jobs`
  window and downloads whatever is not intact — a large volume of game data;
- `--purge-after` / `--purge-before` delete **everything the live manifest does
  not contain**, which for a fixture that small is most of it.

None of that is a bug. It is the correct behaviour of a whole-install patcher
given a whole-install input, and `gircap` must not shim around it — the scope
belongs in `girpr`, where the whole-install behaviour can be narrowed for one
run without changing what an unscoped run does.

### 1.1 Path scope and resource scope

| | job | failure if wrong |
|---|---|---|
| **path scope** | *which paths exist* | repairs a whole live install instead of a small fixture |
| **resource scope** | *how much work* | a filter typo, or a glob that misses one path, still lets a full run or a full delete through |

The first is a **selector**. The second is a **backstop**: it exists precisely
*because* selectors are fallible. A design that ships only globs has no answer
to "what if the glob is wrong". They are separate tiers here because they answer
different questions and fail differently, and because the backstop tier is
worthless without the selector tier being right most of the time.

### 1.2 What a consumer must be able to assert

An end-to-end check against a bundle makes the following per-capture assertions:

1. `SUMMARY download_bytes` equals `patchmaps/<id>.json → totals.download_bytes`;
2. the patched file's MD5 equals `expectations.result_md5`;
3. **no chunk id in `expectations.must_not_fetch` was requested** — the
   assertion that is invisible in a byte count, and the one that actually catches
   a broken reuse path.

**The fetch-set assertion cannot be made from the data plane at all.**
[machine contracts](machine-contracts.md) ("Chunk requests are not
reported") owns that statement in full: `SUMMARY` is byte-level by design, and
per-chunk request detail exists only as `trace` lines in the log file. Asserting
the fetch set therefore needs a **request log** — the log file's level set by
`--log-file-level trace` (the console `--log-level` is a separate filter), then
grepped for the ids — or requests made observable another way, such as a server
under test recording them itself. (The manual's Logging section owns where the
log file goes.)

The key-adjacent fact that *is* on the data plane is `local_manifest` (§6):
[machine contracts](machine-contracts.md) owns its semantics;
`unavailable` means `getBuild(local)` could not be served, so the reuse map was
empty and **no chunk could have been reused at all**. That makes the fetch-set
assertion vacuously true and explains a `download_bytes` far above the capture's
`totals`. It is a summary of the situation, not a substitute for a request log:
it cannot name an id.

---

## 2. Design rules

### 2.1 A filtered-out path does not exist

`girsync`'s filter module header states the rule this tool adopts: *"Filtered-out
paths are treated as **nonexistent on both sides**"* — skipped in walks, dropped
from records, left untouched in the destination. For `girpr` "both sides" is
**the repair plan and the purge keep-set**, and the second is the one that is
easy to forget.

That is stronger than "skip it in the unit window", and the difference is where
the bugs are. `plan.expected_rels()` is the *only* manifest-derived input to the
keep set, so narrowing the plan alone leaves the purge with a **narrower**
keep-set than an unfiltered run — the worst possible outcome. Every site that
touches a path by name has to participate:

| site | under a path scope |
|---|---|
| `girpr_repair_plan::build_plan` | drop non-matching `rel` **before** the plan exists, so the base plan length reported as `plan_file_count` / `plan_files=` and `expected_rels()` both see the narrowed world |
| `repair::jobs::run_units` (base-file and persistent-asset units) | already narrowed; nothing to do |
| `repair::jobs::run_units` (`Purpose::Check`) | already narrowed |
| `repair::purge::plan_purge` / `apply_purge` | hidden paths must be invisible **here too**, or `--purge-*` deletes the fixture |
| `repair::purge::remove_emptied_dirs` | a directory whose only contents were filtered away must not be swept |
| `repair::phases::post::spawn_delete_stale` (execute-half stale sweep) | skip any hidden path |
| `repair::phases::post::audio_move::move_audio_cache` | gate; a scoped dev run should not relocate audio |
| `util::write_config_ini` (from `repair::phases::post::run`) | **not bumped** — see below |
| `repair::write_explicit_audio` → `audio::write_scan_file` (execute phase) | refused under a scope — see §3 A1 guard 2 |

A content glob such as `mods/*` hides the files under `mods` but not `mods`
itself, so an empty `mods` directory is still visible and may be swept; a
directory is hidden only when the glob matches the directory path itself.

A path is made invisible to the purge by filtering inside the purge walk: the
classifier takes the scope verdict and returns `Keep` *before* the manifest
check — the test-facing `classify_purge_path` computes the verdict itself,
while the walk passes it to `classify_purge_path_visible`. The alternative,
pushing every hidden path into `server_keep`, is not how the shipped purge
works, and would fit worse: the classifier is a pure function with exhaustive
unit tests, and a scope input keeps it one; widening `server_keep` grows a
`HashSet<String>` to hold a large part of the install, turns a pure classifier
into one that needs an answer computed elsewhere first, and gets the
emptied-dir sweep wrong for free — an emptied directory has no files left to
classify.

#### `config.ini` under a scoped run

`post::run` bumps `game_version` last, "so the on-disk version only advances
once the bytes are in place". Under a scoped run that premise is false by
construction: the bytes are deliberately **not** in place.

A scoped run therefore leaves an install whose `config.ini` claims the newer
version while the tree is still the old one in every excluded path — precisely
the launcher desync the ordering exists to prevent, and strictly worse than a normal partial
failure, which exits `3` and skips the post-phase entirely.

**A run in which any path scope is active does not bump `config.ini`**, and says
so at `warn`. `SUMMARY config_bumped=0` lets a test assert it rather than reading
the file. Without this, every scoped run corrupts the bookkeeping of whatever it
is pointed at.

### 2.2 A ceiling is a backstop, so it refuses rather than admits

Every ceiling is an **enforcement bound**. A run whose plan exceeds a manually
requested ceiling **fails before doing the work**, exit `5`. It never truncates
the work list. The reasons:

**1. These flags are for testing, and testing wants a failure, not a subset.**
A ceiling exists to stop a whole-install run from happening. Admission stops the
*downloads* — but the run has already paid for the part that costs most on a
real install: the metadata calls, the manifest fetches, and a plan of many
paths. What it returns is an install that reports success and is still mostly
broken. Refusal returns promptly, writes nothing, and says by how much it was
over.

**2. A refusal is a better assertion than an admission.** Same flags, only the
ceiling's semantics differ:

| `--include "<the paths you meant>" --max-files <N>` | admission | refusal |
|---|---|---|
| glob correct | repairs the intended files, exit `0` | repairs the intended files, exit `0` |
| glob is a typo | repairs the **wrong** files, exit `0` | exit `5` before any write, with `limited=1` and `plan_files=0` on the SUMMARY (the `limit=<N>` spelling is the stderr/log diagnostic, not a SUMMARY key) |
| what the ceiling checked | "did I stay under the ceiling" | "did the scope select what you meant" |

Under refusal the two flags stop being redundant. `--include` **selects**;
`--max-files` **verifies the selection**. That is the whole answer to "use it in
case the globs could miss something" — the backstop is not a weaker selector, it
is a *check on* the selector, and it can only be a check if it fails rather than
adjusts.

**3. Admission wants a different verb.** "Take the first N" / "take the cheapest
N" is a *selection*, not an *enforcement*. It should be `--first <N>` or
`--limit <N>`, and a name that says "limit" for a flag that quietly truncates is
its own hazard. Admission is not shipped; it is listed in §8.

Enforcement points are not interchangeable:

| shape | when | suits |
|---|---|---|
| **pre-flight refusal** | after the plan exists, before any mutation | anything predictable from the plan: file count, download bytes, delete bytes |
| **runtime hard stop** | mid-flight, when a counter crosses the line | anything not predictable from the plan: bytes written into the install, and the **verified** figures — the bytes the repair was allowed to spend, which are only known as the run goes |

Both produce exit `5`.

**What refusal costs.** A limited run produces no partially-scoped install at
all. That is the desired outcome, not a regression: every option here
produces an install that is not a working install, and the sooner the tool says
so, the better.

**What refusal does not bound.** Metadata and manifest traffic. Those fetches
happen before the plan exists, and nothing here changes them (a small, fixed
amount per run). A ceiling bounds chunk downloads,
writes and deletes. It is not a bandwidth cap and must not be described as one.

---

## 3. The flags

Grouped by mechanism: path scope (A), resource ceilings (B), observability
(C), endpoint overrides (D) and run-shape flags (E). `--help` is the single
authority for flag spellings and defaults, and
[machine contracts](machine-contracts.md) for exit codes and `SUMMARY`
semantics; this section is the rationale for why each flag exists and how the
scope tier uses it, not a second flag table. Flags that are not shipped are
listed once, in §8.

### A1 · `--include <GLOB>` / `--exclude <GLOB>` (repeatable) — path scope

`globset` globs matched against the `/`-separated, game-dir-rooted rel path —
the same string `girpr_repair_plan::build_plan` stores; `util::path::contained_rel` validates it
at the filesystem boundary. Empty `--include` admits everything; `--exclude` beats
`--include`. The matching rules live in the shared `girpr-filter` crate so they
cannot drift from `girsync`'s: compiled with `literal_separator(false)` and
globset's default leading dot unspecial, in case-insensitive mode.

Some spec details worth stating rather than re-deriving:

- **`*` crosses `/`.** With `literal_separator(false)`, `--include
  "*.blk"` matches a path such as `GenshinImpact_Data/StreamingAssets/.../00/<name>.blk`. A
  user expecting `*.blk` to mean "in the current directory" will be surprised;
  the flag help says so, because every `*.blk`-shaped include in a shell is
  at risk of it.
- **Case-insensitive**, as in `girsync` (`--case-sensitive` default *false*).
  Game paths are Windows and the live manifests are lowercase anyway, so `girpr`
  hardcodes insensitive rather than growing a second spelling of that decision.
- **A bad pattern is exit `1`**, naming the offending glob.

**Guards against misuse.** A filter that matches nothing is refused rather
than producing an empty successful run, which is the single most likely way
this feature is misused:

1. **A run that selected nothing at all → exit `1`**, naming the globs. The test
   spans *both* plans: a repair plan and a purge-candidate list that are both
   empty is a typo. An empty repair plan alone is **not** — a path on disk that
   the new manifest dropped is in no repair plan by construction, and
   `--purge-only --include <that path>` is precisely the request that deletes it.
   (`--exclude` matching zero is fine and unremarkable.)
2. **Explicit `--audio` under an active path scope → exit `1`,** unless the audio
   scan file is itself in scope. The run writes `audio_pkg_scan_dir` on any
   explicit `--audio` — in the execution phase, after every plan-half refusal,
   so a refused run leaves the install untouched. Under a scope that write is a
   mutation of a path the scope may not have admitted, so the combination is
   refused outright. Flags asking for opposite scopes are a contradiction,
   not a merge. The escape hatch
   is to include the scan file's own rel path (`<scan-parent>/<audio-scan-dir>`
   for a global install) — it comes from `getGameConfigs`, so it is never
   hardcoded.
3. **Any active scope plus a purge that would touch a hidden path → `warn` at plan
   time**, listing the count. Silent agreement is correct, but silence should be
   visible once.

`glob` resolves offline through the shared `girpr-filter` crate (the same rules
`girsync` uses), not through a second, locally spelled glob dependency.

### B1 · `--max-files <N>` — pre-flight refusal

Refuse when `plan.files.len() > N`: before any file task spawns, before any
directory is created, before any `.tmp` is opened. Checked on the **filtered**
plan, so `--max-files` always means "the files the scope selected". `N == len`
does not refuse; the boundary is the point. `0` is a valid ceiling.

### B2 · `--max-download-bytes <N>` — pre-flight refusal **plus** runtime hard stop

This is the ceiling the `gircap` byte assertion is written against, so its
accuracy matters.

**The plan estimate is computable up front.** `manifest::local_reuse_map` has
already built `local_map: path -> [(uncompressed_md5, size, offset)]` by the time
the plan exists, and per planned file:

```
est_download_bytes(rel) = Σ c.compressed_size
                           for c in plan[rel].chunks
                           where (c.uncompressed_md5, c.uncompressed_size)
                                 ∉ local_map[rel]
                                 and (no staging store configured, or the
                                      parsed identity ∉ the staged set)
```

With no store configured that is character-for-character the capture's
`patch_fetch` definition and therefore its `totals.download_bytes`; with
`--staging-dir` the figure is deliberately lower, because a staged blob is
not a download (a chunk whose digest does not parse is never staged). Because capture invariant **A6** asserts
`len(raw blob) == compressed_size` while the streaming writer (`src/repair/file/temp/sink.rs`)
counts `stats.download_bytes += digest.compressed_bytes`, the estimate and the
runner's counter are the same quantity by construction. This is the figure
without `--scan`: an over-approximation of what a working reuse path needs (the map describes the
local *old* build, so a chunk already correct in a partially updated target is
counted even though the in-place path keeps it) — and not a floor on traffic,
because a reuse slice that fails its MD5 turns into a download.

**`--scan` replaces that formula with the path the run will really take.** Per
file it resolves the mode at plan time — temp when requested or the target is
not a regular file, discard (delete first, so every chunk downloads), in place
otherwise — and models the no-staging (B=0) salvage figure with the writer's
own `salvage_order_refs` liveness. A chunk whose source the chosen direction
overwrites is counted even if the scan found the source intact. In place
uses that (larger) figure, which is also the staged tier's and the banded
tier's over-approximation — a budget-blind upper bound the banded tier
realizes at or below — because the RAM budget that chooses between the
tiers is a runtime decision.
The scan cannot predict an in-place open that fails and falls back to temp; that
file fetches its correct chunks too, and only the runtime hard stop bounds it.
With a staging store configured the scan-exact figures additionally
intersect the staged set on every path — temp (not source-ok and not
staged), inplace (not live in the salvage order and not staged), discard
(not staged) and unreached files (all chunks, intersected with not-staged)
— so a chunk the store supplies never counts as a download. Stage-set
*membership* stays the unscanned predicate of the paragraph above, not
scan-exactness.

**Both mechanisms are needed, and the second is the one that actually enforces.**

- **Refusal (deterministic, pre-flight).** `Σ est_download_bytes over the
  filtered plan > N` → exit `5`, nothing written, no `.tmp` created. Its value is
  that it fails *before* the expensive part.
- **Hard stop (the enforcement).** The estimate is **not a promise**:
  `try_reuse_slice` falls back to a download whenever the local slice fails its
  MD5, so a file estimated at 0 bytes can still download its whole body. Even
  under `--scan`, an in-place open that falls back to temp, or a source that
  changes after the scan, downloads more than predicted. Refusing on the
  estimate alone would therefore not bound anything. A
  live reservation on `Summary` trips at the real ceiling; in-flight and
  remaining files are dropped, their `*.tmp` left in place — the temp path
  resumes an MD5-validated prefix, so an aborted run is a smaller run rather than a corrupt
  one — and the run exits `5`.

The reservation is a compare-and-swap taken **before** each fetch, not a
check-then-add: under `--jobs N` a check overshoots by up to N−1 chunks,
and a ceiling is not a guideline. Once the fetch ends, the reservation is
reconciled with the bytes the attempt really delivered — a failed attempt's
partial body is charged, not refunded — and a settle that carries the live
figure past the limit trips the hard stop right there, including on the run's
last chunk. The overrun is therefore bounded by the body already in flight (the
piece that crossed the line), not by a whole reservation. `SUMMARY
download_bytes` counts the bytes of the files that were actually **promoted**,
so a failed-and-retried attempt does not inflate the reported total; the bytes
that attempt did fetch are still counted against the ceiling, because they
crossed the wire.

**Staging spends through the same meter.** A stage-only run's pre-flight
figure is not the repair estimate: it is the stage figure — the saturating
Σ of `compressed_size` over the distinct missing blobs (first occurrence
per identity, neither locally reusable nor already staged) — because that
Σ is exactly what the run crosses the wire for. Every other run keeps the
figure above (already staged-excluded). At runtime, stage fetches and the
repair run's best-effort pre-stage pass reserve/settle on the **live**
download meter, so the ceiling trips mid-stage exactly like mid-repair;
pre-stage bytes charge the live meter but never the settled
`download_bytes`, and a staged hit at consume time charges no download
meter at all. Store writes are not install writes, so
`--max-write-bytes` never bounds them. The full staging contract is
[machine contracts](machine-contracts.md#staging-store).

### B3 · `--max-write-bytes <N>` — runtime hard stop

The only ceiling that *cannot* be a refusal, and the reason it exists:
**`download_bytes` does not count most of the disk the run touches.** Every
reuse-copy (`copy_reuse_pieces`, called by `try_reuse_slice`) and every
downloaded-chunk write lands in the install — the target itself on the
in-place path, `{path}.tmp` on the temp path — and none of it appears in
`SUMMARY.download_bytes`. A zero-reuse run writes its entire payload to disk
while reporting a network cost only.

Bytes written are also not knowable from the plan — reuse success is decided per
chunk at runtime, against bytes that may not be there. So this is a mid-flight
stop and nothing else.

The number that matters for capacity is *peak* disk (`jobs × largest
file`). This bounds the cumulative counterpart, which is what a runaway actually
blows.

### B4 · `--max-delete-bytes <N>` — pre-flight refusal

Deletion is the one irreversible act in the tool, and a partial purge is worse
than no purge: it leaves a tree that is neither the old install nor the new one.
Refusal is therefore the only acceptable shape. It is answerable because the purge
plan is built before anything is deleted.

Once planned: if `Σ candidate sizes > N`, delete nothing, exit `5`. A walk or
stat failure makes the candidate list incomplete, so `total_bytes` is only a
lower bound; with a delete ceiling set that also refuses (naming
`purge_errors`), rather than comparing an untrustworthy figure. The
post-repair purge pass re-checks against its own re-planned candidates (and
applies the same incomplete-plan rule) before deleting, so the bound does not
rest on the pipeline's current promise that a successful repair promotes every
`*.tmp` it creates.

**Interaction with `--purge-before`.** `--purge-before` exists to free room for
the repair, so refusing it because the ceiling is low would defeat its purpose.
The **pre-flight** comparison therefore prices the union of both passes' up-front
candidates in one figure, not each pass on its own: checking the before-pass in
isolation would refuse the very pass whose job is to make room, and checking only
the after-pass would miss the bytes the before pass was meant to free. That
verdict is not the whole contract: as described above, the ceiling is checked a
**second time** against the post-repair pass's own re-planned candidates before
that pass deletes anything (`check_delete` in `src/repair/scope/limits.rs`, called
from `post::run`). The two checks are complementary — one over what exists when
the run starts, one over what the repair created since — not a single evaluation.
`--help` and [machine contracts](machine-contracts.md) own the flag's
exact contract; this paragraph is the rationale.

**Interaction with path scope.** A hidden path is not a purge candidate, so it
never counts toward the total. That is the reason the scope and the ceiling are
complementary rather than redundant: the glob narrows what is *counted*, the
ceiling bounds what is *done*.

`post::delete_deprecated` is a handful of files and needs no ceiling.

### B5 · `--max-verified-download-bytes <N>` / `--max-verified-write-bytes <N>` — runtime hard stop

The ceilings the **live/settled** split makes possible.

**The problem they solve.** `--max-download-bytes` and `--max-write-bytes` bound
the **live** figures: the traffic the run caused, and the disk it took. Neither
bounds **the repair** — how much of the install the run actually had to
rewrite. So a run against a flaky origin gets stopped early (the budget was
eaten by retries that produced nothing), while a run that legitimately rewrote
a large part of the install is not bounded by anything except the disk.

These two bound the **settled** figures instead: the bytes of the files that
were actually repaired, and the bytes the repair actually wrote into the
install. A budget on the *outcome*, not on the *cost*.

**Both are runtime hard stops**, never pre-flight refusals: the split between
the two figures is only known at runtime, so there is nothing to refuse
against. Both count towards `limited=1`, and both answer with exit `5` and a
`stopped=` value that names the flag that bound.

**The line is checked when the bytes are settled**, so it can be crossed by the
write that settled them: one chunk for the disk, one file for the network. The
bytes are counted either way — the write happened, and a figure that stopped
counting would be a lie — and the run stops with the work it had done left in
place, which is what every other hard stop does.

**Why separate flags.** A user who wants "do not rewrite more than N
bytes of my install" wants the write one; a user who wants "do not fetch more
than N bytes that actually land in files" wants the download one. Collapsing
them into a single `--max-repair-bytes` would have to pick one of the two
quantities, and the other would stay unbounded.

**They compose with the existing ceilings, and the order matters.** The live
ceilings are checked first — they bound the disk and the network — and the
verified ones are checked when a resource is settled. A run with both
`--max-write-bytes` and `--max-verified-write-bytes` stops on whichever is
reached first, and `stopped=` says which.

**A flag that never fires is not a failure.** A run that never settles that
many bytes is simply not limited by it; there is nothing to report and
nothing to refuse.

**The same family includes the two RAM budgets.** `--max-global-mem-budget-bytes
<N>` (alias `--max-mem-budget-bytes`) is the global pool every in-flight job
charges: a job that cannot charge its bytes waits until enough is released —
by jobs that finish, or by a running job giving back bytes it no longer holds
mid-attempt (staged payload released per chunk as writes land; banded charges
released to planner floors; the permit is dropped before verify) — and the
wait never demotes it; `0` admits nothing, so every job takes its
zero-RAM path. Peak semantics and the caps/tier choice are
unchanged: release shrinks how long bytes are held, not the admission charge
or the simultaneous peak. `--max-job-mem-budget-bytes <N>` is the per-job
budget that picks the repair tier: a file whose preferred tier needs more is
repaired in bands within the cap instead of failing, and `0` repairs with
no staging (live-copy/download only); when only the pool is given, the
per-job cap defaults to it, so a banded file can charge up to ~the whole
pool and banded files serialize — set the per-job cap to about global/jobs
for banded parallelism.
Neither refuses a run or a file, so they are runtime budgets rather than
refusals. Being manually requested ceilings they still set `limited=1`, and the
peak held at once is reported as the conditional `SUMMARY peak_mem_budget_bytes=`
key (emitted when either was passed). `--help` owns the flags' spellings and
defaults.

### C1 · `--print-plan` + `--plan-out <FILE>` — observability

**`--dry-run` does not cover this,** for concrete reasons:

1. **Cost.** `--dry-run` is not cheap. The in-place writer runs a whole-file
   scan (`util::scan_reader`, length plus full-file MD5) and checks the MD5
   *before* it reaches `if ctx.dry_run { … }`, so a `--dry-run` on a real install
   **full-file MD5s every planned file** — on a full-size install, exactly the cost
   the limitation is meant to avoid.
   `--print-plan` stops before the unit window entirely, so it pays none of it.
2. **Plane.** `--dry-run` answers on **stderr / the log file**, via `tracing`.
   Asserting on it means scraping a log with `--log-level debug` turned up. The
   stdout data plane (`REPORT` / `PROGRESS` / `PLAN` / `SUMMARY`) exists
   precisely so a caller can parse it; the plan belongs there.
3. **Totals.** `--dry-run` emits no aggregate. There is no way to ask "how many
   files would this touch, and how many bytes would it download?" without reading
   per-file `tracing` lines and summing them by hand.

**What it does.** Run the phases up to and including the plans, emit the `PLAN`
line, and stop. Nothing after the plan is executed: no purge, no repair, no
post-phase. It returns before `create_dir_all`, so it is read-only **with
respect to the install** — the one thing the plan half writes is the requested
`--plan-out` artifact — and it short-circuits `--dry-run` for the same reason.

```
PLAN files=<N> est_download_bytes=<bytes> est_write_bytes=… est_extra_bytes=… purge_files=0 purge_bytes=0 \
     max_chunk_bytes=<bytes> scoped=1
```

Under `--scan` a `scan_bytes=` key appears between the estimates and the purge
figures. Under `--with-persistent` the flag-only `persistent_files=`,
`persistent_bytes=` and `scan_excludes_persistent=` keys follow `scoped`; the
example above is for an unflagged-persistent run. The emitter
(`plan_record` in `src/repair/scope/report.rs`) owns the exact key order.

`--plan-out <FILE>` writes the per-file detail as **JSON** —
`{"repair": [{rel, size, chunks_total, est_download_bytes, mode, extra_bytes}], "purge": [{rel,
size}]}` — for the `--per-class`-sized cases where diffing one structured dump
beats a pile of `--include` flags. It works with or without `--print-plan`: on
its own it writes the plan of the run that then does the work, before the first mutation,
so a write failure is exit `3` with nothing changed. If the file is inside the
install, the `--purge-after`/`--purge-only` re-plan in the same run treats it
as an unexpected file and deletes it (`--purge-before` acts on the plan built
before the document exists, which keeps the cleanup's candidates exactly the
set the pre-flight ceilings were asserted against); point it outside
`--game-path` when combining the two. JSON because
`girsync --output json` and the whole artifact side of this repo (`gircap`'s
bundle, `patchmaps/<id>.json`) are JSON, and a parser that has to read
`SUMMARY` *and* the plan wants one reader, not two vocabularies. The
`key=value` plane stays single-purpose: one line per fact, greppable, no
nesting.

The purge half needs the purge plan built unconditionally whenever a purge
flag, `--print-plan` or `--purge-only` asks for it — which is why
`PLAN purge_files=… purge_bytes=…` is available without passing a purge flag that
would delete things.

**Not an offline mode and it does not pretend to be.** Fetching the manifests is
not part of what `--print-plan` does differently; every run does it, exactly as
it calls the API first. The plan *is* the manifest — there is no plan without it.
So `--print-plan` fetches, logs at the usual level like any other run, and the
help text says so, because "print the plan" invites the assumption that it is a
local, free operation.

**It is not `--check-only`:** it answers "what would you do", not "what is
wrong". A ceiling still trips it — narrowing what is verified is not a licence to
skip the assertion.

### D1 · `--hyp-base <URL>` / `--sophon-base <URL>` — endpoint override

The seam already exists end to end: `RunCtx` has `endpoints.hyp_base_override` /
`endpoints.sophon_base_override`, `RunCtx::api_bases` resolves explicit > env > production,
and `HypClient::new_with_bases` takes them. The flag spelling matches `gircap`'s
so that one invocation works against either tool.

**The caveat is the important part.** `--hyp-base` redirects the HYP metadata
calls (`getGameConfigs`, `getGameBranches`, `getGameDeprecatedFileConfigs`);
`--sophon-base` redirects the Sophon metadata calls — `getBuild` and the
best-effort `getPatchBuild` the stale sweep uses (`--help` is the authority
for the spellings and defaults). Neither flag reaches the manifest or
chunk fetches, which are not built from the configured base at all —
`sophon::fetch_manifest` and `sophon::stream_chunk_to` both resolve a base from
a `url_prefix` read out of the **response body**
(`manifest_download.url_prefix`, `chunk_download.url_prefix`) and append the id.
Pointing a flag at a mock therefore redirects the metadata call and leaves every
manifest and chunk fetch wherever the mock's own body says.

Consequently a consumer needs a thin **artifact-serving shim**: serve
`api/*.json`, `manifests/*` and `chunks/blobs/*` with each body's `url_prefix`
rewritten to the shim's own origin. That shim is consumer-side work;
[`docs/girpr/artifact-bridge.md`](artifact-bridge.md) specifies it.

### E1 · `--fail-fast`

For a mock-server test this is the flag that keeps a failing run short.

`repair_one_file` retries a file several times with jittered exponential
backoff, **and** each attempt's chunk fetches retry internally with their own
schedules. A shared per-file budget bounds the total of those sleeps, but an
unflagged plan still pays that bound for every failing file — hours of wall
clock across a large plan — and every failure reports the same thing.

`--fail-fast` caps every file at **one** attempt from the outset and, once one
file fails, stops starting new file tasks and aborts the in-flight retries.
Mechanism 1 alone cannot help the *first* file, hence the one-attempt cap: the
flag is an explicit "tell me fast", and a user who wants the full retry budget
does not pass it. Counter semantics are unchanged, `files_failed` stays honest,
and the run reaches its `SUMMARY` promptly.

Worth setting when retries are likely: `girpr` retries `408`, `429` and
`5xx` only, so an ordinary 4xx such as a 404 already fails on its own; the two
retried 4xx codes are the exception.

### E2 · `--purge-only`

`--check-only` answers "is it intact"; this answers "make it match the manifest".
Together they cover the read and write halves of the cleanup contract — and
`removed`-class behavior is reachable *only* through the cleanup path.

It runs the phases up to and including the post-phase, skipping the unit window.
It **implies** the cleanup, so no purge flag is needed: a flag that cleaned up
nothing would be a lie. It does **not** bump `config.ini`, for the same reason a
scoped run does not — a cleanup puts no bytes in place, so claiming the newer
version would be the launcher desync the ordering exists to prevent, and on an
already-current install it is a no-op anyway. `SUMMARY config_bumped=0` says
so.

Three further flags considered for this tier are not shipped —
`--max-chunk-bytes`, `--no-skip-intact` and `--manifest-field`. They are listed
once, with their reasons, in §8.

---

## 4. Pipeline order

```
metadata -> manifests -> build_plan (scope filter A1) -> purge plan
                                                           |
                                                           v
                                               assert ceilings (B1 B2 B4)
                                                    /                  \
                                       exit 5 on violation         exit 0-or-execute
                                                                          |
                                                                          v
                                                     purge-before -> one unit window -> post
```

**Filter before assert.** The ceilings are checked on the *filtered* plan, so
`--max-files` always means "the files the scope selected", never "the files the
scope happened to keep from a bigger number". Checking before filtering would
make every ceiling unusable — they would always refuse on a real install.
Without a filter, a ceiling is a refusal on any real install, which is the
correct answer rather than a limitation of the design.

**Assert before everything mutates.** The purge plan is built here too, so a
`--max-delete-bytes` refusal happens before a single byte is deleted.

**A refusal has no partial state, except for work already done.** For B1, B2's
pre-flight half and B4's up-front check: nothing has been written when the run
exits `5` — no directory created, no `.tmp` opened, no file deleted, no
`config.ini` touched. The cases differ. A runtime hard stop (B2, B3, B5) fires
mid-flight and leaves `*.tmp` behind; the post-repair `--max-delete-bytes`
re-check refuses only that cleanup pass, after the repair and any earlier pass
have already run. That is safe, but it is state, and `SUMMARY stopped=` must say
so rather than leaving it to be discovered.

### 4.1 Read-only modes

`RunCtx::readonly()` unifies `--dry-run` and `--check-only`; the post-phase has
its own `ctx.dry_run` discipline for the steps it owns, and `--print-plan` is
read-only by construction (it returns before the execution phase, though it
does write its `--plan-out` artifact in the plan half). Ceilings apply in
read-only modes too — that is where they are most useful, since a read-only run
is the natural first probe, and a ceiling there costs nothing and refuses for
free.

| | `--dry-run` | `--check-only` | `--print-plan` |
|---|---|---|---|
| `--include` | predicts exactly the narrowed work | verifies exactly the narrowed set | reports exactly the narrowed set |
| `--max-files N` | refuses before the hash storm | refuses before verifying | refuses before the `PLAN` line; `plan_files=` is on `SUMMARY` |
| exit on a tripped ceiling | `5` | `5` | `5` |

`--check-only` keeps its `0`/`4` semantics — a ceiling narrows *what is
verified*, and `4` must not be masked by narrowing — but a ceiling that trips
during `--check-only` is still `5`, because that is a different fact from
"damage found".

The post-repair delete re-check follows the same rule: a dry run stops with `5`
when it trips, rather than logging the ceiling and finishing clean. A dry run
that cannot re-plan the purge is a write-class failure (`3`), exactly as in a
real run, even though the dry run itself wrote nothing. With both purge flags a
dry run lists each candidate once; the after pass names only candidates the
before pass did not.

---

## 5. Exit codes

[machine contracts](machine-contracts.md) is the **sole authority** for
the exit codes, which failure maps to which code, and the rule that a refusal
still emits `SUMMARY`; the numbers themselves are generated by `RunExit` (the
`define_exit_table!` invocation in `src/config.rs`). This section records only
*why* the scope work uses the code it does; it does not restate the table. In
particular the fast-resume opt-ins add **no new exit code** — their record
contract is owned by [fast resume](fast-resume.md) and their key
semantics by machine contracts.

**Why `5` and not `1`.** The instinct is that a flag check is a usage error. It
is not: **the API has to be fetched first**, and whether a limit is exceeded is
only knowable from the server's answer. `--max-files 0` against an empty plan is
not an error; the identical flag against a large plan is. A code that means
"the run was misconfigured" cannot mean both, so `5` means "the run failed", and
it is deliberately paired with the `SUMMARY` line and exit `0` on success.

`exit 5` whenever a limit actually bound, **even when the work that *was* meant
to happen would have succeeded**. `exit 0` means "this run did everything it was
scoped to do"; if it also meant "and the scope covered everything", a limited run
and a full run would be indistinguishable and the first thing a test script would
do is assert `0`. A script that wants the weaker guarantee tests `$? -ne 5`.

A **refusal emits `SUMMARY`** and is *returned*, not raised as a failure: it is a
reported outcome and needs the same uniform tail as `0`/`3`/`4`. The diagnosis
itself goes to stderr and the log file (`ERROR limit exceeded: --max-files
exceeded: plan_files=<count> limit=<N> …`), because `SUMMARY` carries counters and
flags, not prose. The one thing a refusal has and a normal run does not is that
every value in it is `0` except the plan-derived ones, which is itself the proof
that nothing was written.

**`stopped=` names the flag.** The value is the flag that bound, not a
vocabulary word: `stopped=--max-write-bytes` is self-describing and scales with
the number of ceilings. [machine contracts](machine-contracts.md) owns
the exact set of values, their position in the conditional tail, and which
pass emits each one, so they are not enumerated again here.

---

## 6. `SUMMARY` additions

[machine contracts](machine-contracts.md) is the **sole authority** for
the complete key list, each key's spelling and condition, and the fixed order
of the conditional tail (`conditional_extras` in
`app/report/src/summary.rs` owns that order, and machine contracts points at
it rather than restating the values). This section explains only the *rationale* the scope work contributes;
it does not restate the table. The shared discipline is that every key the scope
work adds is flag-driven, so an unflagged run's line stays byte-identical; the
purge-walk counters are fact keys that appear only when non-zero.

### 6.1 Live and settled figures for every byte count

A byte count answers different questions: *what did
the run **spend*** and *what did the run **achieve***.

- The **live** figure is the spend. It is charged *before* the resource is
  consumed, so it is what a runtime hard stop reads and what a budget is
  about: the bytes are spent whether they turn out to be good or not.
- The **settled** figure is the achievement. It is charged *after* the resource
  validated, so it is a function of the *install* rather than of the transport.

The two are equal in a clean run and differ exactly when something failed, and
the difference is the waste: the bytes that were spent and did not become part
of the install. Both are on the data plane, because a reader who has only one
of them cannot tell a clean run from a lucky one.

**What the byte counts are worth.** A byte count is worth exactly what its
question is worth: the settled figures answer *what did the repair achieve*,
so they must not move because the network was flaky — the same install against
a clean origin and against one that serves a corrupt chunk has to report the
same number — and the live figures answer *what did it cost*, which is the
question a budget asks.

### 6.2 What the keys mean here

- **The limit keys report the plan, not the outcome.** `limited` and `scoped`
  say which enforcement was active; `plan_files` and the active plan estimate
  say what the ceiling was checked against. The live/settled pairs (§6.1) are
  the figures the ceilings read and the figures the repair achieved: the
  `download_bytes` pair tells the wire cost from the repaired bytes, and the
  `write_bytes` pair tells bytes that landed from bytes written from sources
  that passed their gate — a chunk's MD5, a reuse slice's MD5, a staged chunk's
  MD5, the scan's source verdict or the structural zero-fill. The settled
  figure is a function of the *install* (a corrupt chunk contributes nothing,
  and a retry does not move it); the live figure is a function of the
  *transport*, and is what the ceiling bounds.
- **`config_bumped=0` is a fact, not a verdict.** A scoped or `--purge-only` run
  deliberately leaves the old version in `config.ini`, so a test can assert
  that no version claim was made without reading the file (§2.1, E2).
- **`stopped=` distinguishes the two kinds of exit `5`.** It says whether
  nothing was written because the plan was too big, or work was written and
  then ran out; the first ceiling to bind keeps the value (§5).
- **`local_manifest` is a fact about trust, not a limit.** `unavailable` means
  the local `getBuild` could not be served, so the reuse map was empty and
  every chunk downloaded — the degradation that moves `download_bytes` and the
  plan estimate while still exiting `0`. It is absent on a fresh install and is
  not a substitute for a request log (§1.2).
- **`purge_errors` and `purge_hidden` are purge-walk facts**, independent of
  any ceiling: the first makes the delete total only a lower bound and is read
  from the finished plan on the caller thread, never a rayon worker; the
  second counts paths the scope hid from the walk (paths, not bytes). Both are
  emitted only when non-zero. When the post-repair pass re-plans, its walk
  raises the recorded counts, so a failure only that walk meets is reported
  too — and with no delete ceiling set, an incomplete or enlarged re-plan
  deletes only with a warning naming the lower bound.
- **`download_bytes` is not a scope addition.** It is a fixed key and the
  settled download figure, on every `SUMMARY` line because it is the run's
  headline number (§1.2).
- **Fast resume adds no new kind of key.** Its state and skip-count keys follow
  the same flag-driven discipline: [fast resume](fast-resume.md) owns the
  record contract and machine contracts the key semantics; an unflagged discard
  is a stderr warning only, leaving a byte-identical line.

---

## 7. Module layout

```
app/repair-plan/src/plan.rs
                RepairPlan, PlannedFile, est_download_bytes, build_plan
app/repair-plan/src/purge_values.rs
                PurgePlan, PurgeCandidate
app/repair-plan/src/path_scope.rs
                PathScope, is_visible, compile_patterns   (pure)
src/repair/purge.rs
                plan_purge, apply_purge
src/repair/scope/
  mod.rs      re-exports (Limits, Preflight), no policy of its own
  limits.rs   Limits (files / download / write / verified / delete / ram)
              + the pre-flight assertion that turns a plan into pass/refuse (pure)
  ledger.rs   thin alias re-exporting Meter and StoppedBy from girpr-report;
              no policy or type is defined here
  report.rs   PLAN line + --plan-out JSON
app/report/src/ledger.rs
                Meter, StoppedBy, and the runtime reservations the hard stops read
```

The plan is **complete before the install mutates** (the only earlier write is
the requested `--plan-out` artifact): the repair work list *and* the purge
candidate list are both built up front, so "how much would this delete?" is
answerable and "how much would this run download?" is known before the first
install write. The layout mirrors `tools/sync/leaves/src/rw/` (`mod.rs` wiring,
`limits.rs` pure config, `gate.rs` counting) and `girsync`'s `planner/` →
`commands/sync/apply/` split.

`plan_purge` also derives the emptied-directory set during the same walk (the
ancestors of kept files as a set, then the remaining directories sorted
deepest-first with `game_dir` excluded), so `remove_emptied_dirs` does not
re-walk. Equivalent to "try `remove_dir` on every
directory" — a dir with kept content fails `remove_dir` harmlessly — but decided
up front, which is the property the scope work needs. A directory the active
scope hides is not added to the sweep set at all (it has no file to mark its
ancestors), and is counted in `PurgePlan::hidden` so the scope warning names it.
A content glob such as `mods/*` hides the files under `mods` but not `mods`
itself, so an empty `mods` directory is still visible and may be swept; a
directory is hidden only when the glob matches the directory path itself.

The pure modules unit-test without a filesystem, exactly like
`purge::classify_purge_path_visible` (and the test-facing `classify_purge_path`)
and `girpr_repair_plan::build_plan` do. The impure part is the ledger in the report
crate and the gate calls in `file/mod.rs`.

Touch points outside the scope directory:

| file | scope-tier role |
|---|---|
| `src/cli.rs` | flags + `into_ctx` |
| `src/config.rs` | `PathScope` + `Limits` on `RunCtx`; `readonly()` and `api_bases()` |
| `src/repair/mod.rs` | `plan_phase` / `execute_phase` split with `PlanOutcome`; build both plans → filter → assert → execute; `PLAN` emit; gate `config.ini` and the audio scan-file write |
| `src/repair/phases/post.rs` | scope gate on deprecated deletes and audio move; post-repair delete-ceiling re-check |
| `src/repair/file/mod.rs` | download/write reservation calls and their hard stops + fail-fast |
| `app/report/src/ledger.rs` | `Meter`, `StoppedBy` and the runtime reservation methods |
| `app/report/src/summary.rs` | the conditional `SUMMARY` keys |
| [`README.md`](../../README.md) (operator manual) + [machine contracts](machine-contracts.md) | flag index by purpose; exit/`SUMMARY` semantics owned by machine contracts, values by the generating code |

---

## 8. Deliberately not shipped

This is the single list of scope-tier features that are not shipped; no flag
named below exists in `--help`.

- **Admission** — `--first <N>` / `--limit <N>`, "take the cheapest N". It is a
  selection, not an enforcement, and it wants its own name (§2.2 reason 3).
- **`--max-chunk-bytes <N>`.** A chunk-size ceiling would be a way to
  *deliberately* exercise the largest-chunk branch without depending on which
  file a capture happens to carry; the same effect comes from
  `--include`-ing the file that carries the largest chunk in the plan. It would
  bound nothing about RAM: the chunk path is **streamed**, decoded as it
  arrives and written into the target as produced, so peak per active chunk is
  one read window, not the chunk. `PLAN max_chunk_bytes=` already reports the
  largest compressed chunk in the plan unconditionally (the emitter is
  `plan_record` in `src/repair/scope/report.rs`) — printed because printing it
  costs one line, without enforcing a ceiling.
- **`--no-skip-intact`.** The skip check is `size + full-file MD5`; on a
  full-size install that is a full-size read before a single byte is
  downloaded — the largest fixed cost in the tool. Under a path scope it is
  paid only for the files the scope selected, which is already a large
  improvement. Such a flag would skip the check and force every selected file
  down the download path, so a test could exercise reuse and downloading
  *without* paying for the hash. Deliberately not a production flag: it
  forfeits the skip, which is the main reason the tool is low-disk.
- **`--manifest-field <NAME>` (repeatable).** `sophon::select_manifests`
  returns the category-matched manifests — the game/resource manifests plus one
  per selected audio language, each carrying many further file entries (heuristic
  fallback only when the branch package carries no categories (absent, `null`,
  or `[]` — all collapse to empty); a present-but-faulty category set is a
  hard error instead); languages are chosen with `--audio`.
  Capping to the game manifests would cut fetch and parse cost when the audio manifests cannot hold
  the file under test. Low value — `--audio none` plus `--audio en-us` already
  spans it — and it would add another way to say "which manifests", so it
  stays cut unless the surface needs it.
- **A `--scope-profile` file.** Readable, but the flags compose fine and a
  profile is a second surface to document, test and keep in sync.
- **Rate limiting / bandwidth caps.** Nothing here needs a throttle, and
  ceilings do not bound metadata traffic (§2.2).
- **Sharing program logic with `gircap` or `girsync`.** Independence between
  the tools is a design constraint for each tool's own policy. Logic-free
  mechanics are the shipped exception (§A1): glob matching lives in the
  shared `girpr-filter` crate both `girpr` and `girsync` use, each keeping
  only its own policy on top, and `girpr`'s ledger `Meter` lives in
  `girpr-report` (§7) where `girsync`'s rw budget is its own `RwLimits`
  because the semantics differ. Smallness is not a reason to write shared
  mechanics twice.
- **Making any of this default.** Every option here produces an install that is
  not a working install. Defaults stay as they are.

---

## 9. Persistent tier

The shipped `--with-persistent` tier
([`docs/girpr/rust-implementation.md`](rust-implementation.md#7-persistent-directory-update---with-persistent) §7) adds persistent assets to
the same pipeline; the rules above apply to them unchanged.

- **Path scope (§2.1, A1).** A filtered-out persistent path is treated as
  nonexistent on both sides: it is dropped from `PersistentPlan` and from the
  purge keep-set, so `--purge-*` cannot delete it. Dispatcher hotfix paths join
  the expected set alongside the base plan's `expected_rels()`. A marker file
  outside an active scope is a usage error (exit `1`); a hotfix path outside the
  scope still repairs the in-scope files, but the whole marker block and all
  mirrors are suppressed and the run reports `persistent=suppressed` — a
  partial revision must not claim a complete one. Neither guard applies without
  the flag. A scoped or `--purge-only` run still leaves `config.ini` unbumped
  (`config_bumped=0`, §2.1 / E2).
- **Ceilings (§2.2, B1/B2/B3/B5).** Persistent bytes join the pre-flight totals
  and the live/verified counters, so `--max-files`, `--max-download-bytes`,
  `--max-write-bytes` and the `--max-verified-*` flags refuse or hard-stop
  on persistent work exactly as they do on base work. `--scan` still reads only
  base files: each persistent file is already read in full by its own digest
  gate and its size comes from the manifest row.
- **Read-only modes (§4.1, C1).** `--dry-run`, `--check-only` and `--print-plan`
  list persistent work but publish no mirror or marker. `PLAN` gains flag-only
  `persistent_files=` / `persistent_bytes=` / `scan_excludes_persistent=` and
  `--plan-out` gains a `persistent` section (§C1 points at the emitter for the
  order).

The `SUMMARY` additions follow §6's discipline: `persistent=` (published /
suppressed / listed / skipped / failed), `persistent_files=`,
`persistent_repaired=`, `persistent_failed=` and `persistent_base_hash=omitted`
are emitted **only** under the flag, so an unflagged line stays byte-identical.
The run-wide exception is the keep-set: verification-state files are kept by the
purge on every run, so they never contribute to `deleted_extra_bytes`, flag or
no flag.
