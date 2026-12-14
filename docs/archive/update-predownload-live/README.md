# Update / predownload — live `pre_download` branch record

> **Frozen research record (probe run 2026-12-13T21:56:23.624626+00:00;
> capture section appended 2026-12-14T03:08:33+00:00).**
> This file is dated evidence preserved in the research archive, in the
> voice recorded at the time; it is not living guidance. See
> `docs/archive/README.md` for the archive index. The living implementation
> record for the shipped staging/update work is
> `docs/girpr/TEMP-update-predownload-findings.md`; the contracts it points
> at live in `docs/girpr/machine-contracts.md`.

## Probe run of 2026-12-13T21:56:23.624626+00:00

**Method.** Read-only `getGameBranches` only, via the stdlib-only
`probe_branches.py` kept beside this record (urllib, browser-like
User-Agent, one GET per region, no builds/manifests/assets fetched):

- `hk4e_global`: launcher `VYTpXlbWo8`, game `gopR6Cufr3`, at
  `sg-hyp-api.hoyoverse.com`.
- `hk4e_cn`: launcher `jGHBHlcOq1`, game `1Z8W5NHUQb`, at
  `hyp-api.mihoyo.com`.

**Result.**

| Region | `main.tag` | `main.diff_tags` | `pre_download` |
|---|---|---|---|
| hk4e_global | 7.2.0 | [7.1.0, 7.0.0] | null |
| hk4e_cn | 7.2.0 | [7.1.0, 7.0.0] | null |

Both requests returned HTTP 200 with one branch each. As of this probe
neither region publishes a `pre_download` package, so there was nothing
to capture: the shipped `--predownload --stage-only` plumbing (exit 2 on
a null package) has only been exercised against mock packages, and the
first real branch is a validation event, not an implementation event.

## Capturing when the branch appears

Run `capture_pre_download.py` (both regions by default; name a region on
the command line to run just that one). It is an adapted copy of the
temp-dir probe that produced the earlier patch/chunk measurements, kept
with this record. For each region and each package present (`main`, and
`pre_download` when it appears) it saves under `out/` beside the script:

- the raw `getGameBranches` JSON (`<region>.branches.json`);
- the raw `getPatchBuild` JSON (`<region>.patchbuild.<package>.json`);
- the patch-manifest blobs (`<region>.patchmanifest.<package>.<field>.zst`);
- `probe_summary.json` with per-field slice statistics (bundle counts,
  slice bytes by kind/tag, delete tags, rename sightings) and the
  16-byte Range-sample magic per `(kind, tag)` cell.

Bounds are metadata-only, as in the original probe: branch and
patch-build JSON, the small patch-manifest blobs, and 16-byte Range
samples of bundle slices. **Never** download a whole patch bundle or any
game asset. If a run errors partway, keep the partial `out/` and record
what failed here rather than silently discarding it.

After a successful capture, append a dated section to this README with
the probe timestamp (the script prints `probe_utc=…`), the
`pre_download` tag/`diff_tags`/`branch`, the patch-build ids, the slice
totals, and the compression flags observed (`diff_download.compression`
/ `encryption` per field, and the manifest `compress_mode`).

## Capture run of 2026-12-14T03:08:33+00:00 (branch appeared)

The branch appeared later the same day. Two metadata-only runs, bounds
exactly as above (branch/build JSON, small patch-manifest blobs, 16-byte
Range samples; no whole bundle, no chunk body, no game asset):

- `capture_pre_download.py hk4e_global hk4e_cn` at
  `2026-12-14T03:08:33.259308+00:00` — patch side, outputs in `out/`.
- `capture_chunk_builds.py` at `2026-12-14T03:09:25.789115+00:00` —
  chunk-build JSON side, outputs in `out/` beside the patch files.

**Branch state (both regions, identical shape).**

| Region | `main.tag` | `main.diff_tags` | `pre_download.tag` | `pre_download.diff_tags` | `pre_download.branch` |
|---|---|---|---|---|---|
| hk4e_global | 7.2.0 | [7.1.0, 7.0.0] | 7.3.0 | [7.2.0, 7.1.0] | predownload |
| hk4e_cn | 7.2.0 | [7.1.0, 7.0.0] | 7.3.0 | [7.2.0, 7.1.0] | predownload |

**Patch builds (`getPatchBuild`, retcode 0, 5 manifests each).**

| Region | package | build_id | patch_id | tag |
|---|---|---|---|---|
| hk4e_global | main | msj5r4DqSLOw | ZUfqimmnrF7f | 7.2.0 |
| hk4e_global | pre_download | BtRWXiaLg4hN | wnEd03ggr5W5 | 7.3.0 |
| hk4e_cn | main | asDgc67wRUeO | meL6zdfp3oJS | 7.2.0 |
| hk4e_cn | pre_download | hsre7Zh6GkS5 | ukAf06wA16vM | 7.3.0 |

The main ids are unchanged from the earlier same-day probe in the
implementation record, so the main side cross-checks byte-for-byte at
the id level. Per-tag slice totals for the `pre_download` package
(slice bytes summed over decoded patch manifests, Patch + CopyOver,
from `out/probe_summary.json`):

| field | from-tag 7.2.0 (global) | from-tag 7.2.0 (cn) | from-tag 7.1.0 (global) |
|---|---:|---:|---:|
| game | 10,508,574,100 | 10,502,123,443 | 15,494,760,431 |
| en-us | 582,347,295 | 582,347,295 | 1,112,887,203 |
| ja-jp | 610,894,223 | 610,894,223 | 1,234,493,304 |
| ko-kr | 522,148,743 | 522,148,743 | 1,019,144,988 |
| zh-cn | 490,895,192 | 490,895,192 | 930,327,332 |

Game `pre_download` manifest (global): 2,388 Patch + 264 CopyOver
slices over both from-tags, 224 bundles, delete tags
`{7.2.0: 28 files, 7.1.0: 33 files}`, zero renames
(`original_file_name` always equals the target file). Audio fields
carry no deletes.

**Encoding flags and slice magic.** Every field of both packages in
both regions reports `diff_download.compression=0`,
`diff_download.encryption=0`, and manifest `compress_mode=0` — the
current build shape holds for the `pre_download` patch build too;
no `compression=1` / SF20 sighting. Every 16-byte Range sample of a
Patch slice starts `4844494646313326` (`HDIFF13&`); every CopyOver
sample starts with literal file magic (`AKPK…`): raw-section HDIFF13
Patch slices and literal CopyOver, exactly the main-package shape.

**Chunk builds (`getBuild`, retcode 0, 5 manifests each, raw JSON in
`out/<region>.chunkbuild.<package>.<label>.json`).** The
`pre_download` latest build id equals its patch build id in global
(`BtRWXiaLg4hN`); in cn the chunk build id is `hsre7Zh6GkS5` while the
chunk `url_prefix` terminal segment reads `RQ7qoakgEnmP` — the raw
JSON is authoritative for either spelling. The local legs under the
`pre_download` package both answer retcode 0: `tag=7.2.0` returns the
identical build and the identical five manifest ids as main's latest
(global `msj5r4DqSLOw`, cn `asDgc67wRUeO`), and `tag=7.1.0` returns
global `sMXGW2ll3Fuu`. So the shipped target-local resolution (local
build chosen under the selected package) matches the live shapes at
the at-live position (`local == main.tag == 7.2.0`); the behind-live
warning path remains mock-validated only. Chunk-manifest bodies were
not fetched, so no 7.2.0 → 7.3.0 chunk-diff wire figure exists in
this capture.

**Files.** `out/` holds 35 files (≈1.5 MB): per-region branches JSON,
patchbuild JSON per package, chunkbuild JSON per package/tag ask,
patch-manifest `.zst` blobs per package/field, and
`probe_summary.json`. The three scripts beside this record
(`probe_branches.py`, `capture_pre_download.py`,
`capture_chunk_builds.py`) reproduce the run.
