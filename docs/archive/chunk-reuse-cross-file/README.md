# Cross-file chunk reuse for GI repair/update — live research

> **Frozen research record (experiments recorded 2026-12-14).**
> This file is dated evidence preserved in the research archive, in the voice
> recorded at the time; it is not living guidance. See
> `docs/archive/README.md` for the archive index and its forwarding notes for
> historical mentions in records like this one.

**Headline answer: the old manifests are still served (5.7.0 and newer), so
cross-file reuse *can* be exercised, but it is not worth implementing.** On
top of same-file reuse it adds at most **0.5 percentage points** of bytes, and
**0.0–0.1 pp** for the ordinary user case of updating from one or two versions
back. Same-file reuse is where essentially all of the local-file win lives.

**can implement if network savings are worth.**

Scope: `hk4e_global`, the `game` matching field (category 10016) of the
Sophon chunk manifests, measured 2026-12-14 against `main` tag **7.2.0**
(`diff_tags` = `["7.1.0", "7.0.0"]`, from `getGameBranches`).

---

## 1. Question

`girpr` reuses chunks only from the same file path (S2, `docs/girpr/machine-contracts.md`).
A cross-file reuse index would map a chunk id to *any* local file that holds
it. Is that extra reach worth the implementation cost in `girpr`'s repair
path? The question is measured as the marginal share of bytes that same-file
matching cannot serve but a global index can.

## 2. Methodology

1. `getGameBranches` for launcher `VYTpXlbWo8`, game `gopR6Cufr3` gives the
   current tag and `diff_tags` plus the branch package id/password.
2. `getBuild?branch=main&package_id=…&password=…&tag=<version>` is queried for
   each probed version (`probe_availability.py`). Retcode 0 means the old
   chunk index is still fetchable; -202 means it is gone.
3. For each version pair, both `game` manifests are downloaded
   (`manifest_download.url_prefix/<manifest id>`), zstd-decompressed and
   parsed as the Sophon protobuf (`measure_reuse.py`). The wire layout is the
   one vendored in `crates/proto/proto/Sophon.proto`.
4. Each manifest becomes `chunk id → [(file path, offset, compressed size,
   uncompressed size)]`, and the same index is built keyed by uncompressed MD5
   as a cross-check.
5. For every chunk occurrence of the new build:
   - **hit** — the chunk id exists somewhere in the old build;
   - **same-file** — at least one old occurrence is in the same file path;
   - **cross-only** — it exists, but only in other file paths;
   - **miss** — it does not exist in the old build.
6. Two views are tallied by uncompressed bytes (write) and compressed bytes
   (network):
   - **update model** — only changed/new files (a file with the same path,
     size and MD5 is skipped by the launcher entirely), which is what a
     chunk-diff update actually processes;
   - **repair model** — every new file, an existence upper bound for
     repair-time salvage (not a corruption simulation).

## 3. Availability of old manifests

| tag(s) | result |
|---|---|
| `6.0.0` … `6.7.0`, `5.7.0` | retcode 0, `OK`, 5 manifests each (game + 4 audio), distinct manifest ids per tag |
| `4.0.0`, `3.0.0`, `not-a-real-tag` | retcode -202, `not found` |

So retention is real but bounded: roughly the last two major versions. The
6.x tags have `diff_tags`-free chunk builds available, which is exactly the
condition for the chunk-diff path, and the local version's manifest (the
chunk index source) can still be fetched. Full output: `out/availability.txt`.

## 4. Statistics

Update model (changed files only), match by chunk id. Percentages are of the
bytes that would otherwise be written/downloaded for the changed files:

| old → new | unchanged skipped | changed files | hit | same-file | **cross-only** | net saved | miss |
|---|---|---|---|---|---|---|---|
| 5.7.0 → 6.0.0 | 1075 (53.5 GB) | 1223 | 50.3% | 50.3% | **0.0%** | 51.6% | 49.7% |
| 6.0.0 → 6.1.0 | 1053 (54.6 GB) | 1365 | 56.4% | 56.4% | **0.0%** | 57.5% | 43.6% |
| 6.1.0 → 6.2.0 | 1303 (69.6 GB) | 1155 | 68.4% | 68.4% | **0.0%** | 69.2% | 31.6% |
| 6.5.0 → 6.6.0 | 1199 (75.9 GB) | 1309 | 65.1% | 65.1% | **0.0%** | 65.8% | 34.9% |
| 6.6.0 → 6.7.0 | 1335 (77.0 GB) | 1244 | 62.0% | 61.9% | **0.1%** | 63.1% | 38.0% |
| 6.0.0 → 6.2.0 | 969 (50.7 GB) | 1489 | 53.9% | 53.9% | **0.0%** | 55.1% | 46.1% |
| 6.5.0 → 6.7.0 | 1084 (66.1 GB) | 1495 | 57.1% | 57.1% | **0.1%** | 58.2% | 42.9% |
| 6.7.0 → 7.2.0 | 1285 (73.6 GB) | 1510 | 45.5% | 45.5% | **0.0%** | 46.9% | 54.5% |
| 6.0.0 → 7.2.0 | 631 (36.3 GB) | 2164 | 26.9% | 26.4% | **0.5%** | 27.5% | 73.1% |
| 5.7.0 → 7.2.0 | 603 (32.9 GB) | 2192 | 23.2% | 22.8% | **0.4%** | 23.8% | 76.8% |

Repair model (all new files): hit is 79.3–89.8% for one/two-version gaps and
41.8–46.4% for the distant pairs, but cross-only stays at **0.0%** for the near
pairs and **0.3–0.4%** for the distant ones. Cross-only among the bytes
same-file cannot serve is at most 0.2% for near updates and 0.6% for distant
ones.

Matching by chunk id and by uncompressed MD5 produced identical numbers in
every pair: chunk ids are stable across versions and content-addressed, so
there is no hidden content-level reuse that id matching would miss.

Full output: `out/reuse.txt`.

## 5. Interpretation

- Same-file reuse is the whole win: 50–68% of update bytes for one/two-version
  jumps and 23–45% for distant ones.
- Cross-file reuse is a rounding error on top: ≤0.5 pp anywhere, 0.0–0.1 pp
  for the ordinary user case. Even the theoretical repair upper bound adds
  ≤0.4 pp.
- Availability is not the blocker: 6.x manifests are still served, so a
  global index could be built today. The pay-off is the blocker.
- The cost side in `girpr` is real: donor/donee ordering against the in-place
  repair, per-slice donor verification, and a global map that must handle
  moved and renamed files.

## 6. Verdict

**Not worth implementing.** Cross-file chunk reuse adds at most ~0.5% of
network bytes over the same-file reuse `girpr` already has, and typically
0.0–0.1% for users updating from a recent version.

**can implement if network savings are worth** — the manifests needed are
available (5.7.0+), so the work is possible; it is a deliberate no for now,
not a blocked one.

## 7. Caveats and confidence

- One snapshot: `hk4e_global`, 2026-12-14, `main` 7.2.0. The server may drop
  6.x tags later; the availability probe records the boundary at the time.
- `game` manifest only; the four audio manifests were not measured.
- The old checkout is assumed to match the old manifest. Installs with
  removed cutscenes or unselected audio would shift the numbers slightly.
- The repair model is an existence upper bound, not a corruption simulation:
  which chunks are actually salvageable depends on what is broken.
- The patch path (`diff_tags`) is not measured; the 6.x versions are outside
  it by construction.

## 8. Reproducing

Requires Python 3.14+ (stdlib `compression.zstd`) and network access:

```powershell
python probe_availability.py
python measure_reuse.py
```

Manifests are cached under `$GIRPR_REUSE_CACHE` (default: a temp directory),
so reruns are offline. `out/availability.txt` and `out/reuse.txt` are the
captured outputs of the two scripts.
