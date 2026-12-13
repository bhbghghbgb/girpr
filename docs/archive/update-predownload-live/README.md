# Update / predownload — live `pre_download` branch record

> **Frozen research record (probe run 2026-12-13T21:56:23.624626+00:00).**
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
