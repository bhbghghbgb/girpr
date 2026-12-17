#!/usr/bin/env python3
"""Demotion frequency and seek cost of the chunk Staged -> Ordered fallback.

Companion to max_mem_compare.py / RESULTS.md, answering the cap-sweep side
of the same question the parent study raised: a file is demoted to Ordered
when its staged payload exceeds the per-job RAM cap. The parent RESULTS
reports 16/64/128/256 MiB on the worthy-HDIFF13 subset; this script adds

  * the 512 MiB (and 1 GiB) rows, and the all-planned-population twins of
    every cap row (committed max-ram per-file JSONs, no manifests needed),
  * the demoted subset's byte weights (planned and payload), not just its
    file count,
  * the seek proxy restricted to the demoted files (capture vs ordered
    source runs), per-file ordered-run percentiles, and the demoted share
    of the cohort's ordered runs,
  * the per-file payload/file-size ratio distribution.

Model: identical to max_mem_compare.py (worthy-HDIFF13 subset, pristine
gates, shipped salvage order, chunk-granularity source-run proxy). Inputs:
the same workdir cache (chunk manifests + cases.json, default
E:\\Symlinks\\Temp\\opencode\\hdiffpatch-live) and the committed
../max-ram/max-ram-per-file*.json. Nothing is downloaded.

Usage: python demotion_cost.py
Output: demotion-stats.json beside this script. Stdlib only.
"""
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE.parent / "max-ram"))
from common import DEFAULT_WORKDIR, dist_stats  # noqa: E402
from max_ram_semantics import PAIRS  # noqa: E402
import max_mem_compare as M  # noqa: E402

MIB = 1024 * 1024
CAPS_MIB = (16, 64, 128, 256, 512, 1024)


def frac(num, den):
    return round(num / den, 6) if den else 0.0


def pct(x):
    return f"{100 * x:.2f}%"


def cap_rows(rows):
    """Demotion rows for one pair's worthy-HDIFF13 (file, eval) list."""
    n = len(rows)
    planned = sum(f["planned_bytes"] for f, _e in rows)
    payload_tot = sum(e["payload"] for _f, e in rows)
    live_tot = sum(e["live_uncomp"] for _f, e in rows)
    ordered_cohort = sum(e["ordered_runs"] for _f, e in rows)
    caps = {}
    for cap_mib in CAPS_MIB:
        cap = cap_mib * MIB
        dem = [(f, e) for f, e in rows if e["payload"] > cap]
        dem_payload = sum(e["payload"] for _f, e in dem)
        dem_live = sum(e["live_uncomp"] for _f, e in dem)
        cap_runs = sum(e["capture_runs"] for _f, e in dem)
        ord_runs = sum(e["ordered_runs"] for _f, e in dem)
        ord_dist = dist_stats([e["ordered_runs"] for _f, e in dem])
        caps[str(cap_mib)] = dict(
            cap_bytes=cap,
            demoted_files=len(dem),
            demoted_files_frac=frac(len(dem), n),
            demoted_planned_bytes=sum(f["planned_bytes"] for f, _e in dem),
            demoted_planned_frac=frac(
                sum(f["planned_bytes"] for f, _e in dem), planned),
            demoted_payload_bytes=dem_payload,
            demoted_payload_frac=frac(dem_payload, payload_tot),
            capture_runs=cap_runs,
            ordered_runs=ord_runs,
            extra_runs=ord_runs - cap_runs,
            ordered_over_capture=frac(ord_runs, cap_runs),
            capture_runs_per_gib_payload=round(
                cap_runs / (dem_payload / (1024 * MIB)), 3)
            if dem_payload else 0.0,
            ordered_runs_per_gib_live=round(
                ord_runs / (dem_live / (1024 * MIB)), 3) if dem_live else 0.0,
            live_copy_chunks=sum(e["live_chunks"] for _f, e in dem),
            bad_chunks=sum(e["bad_chunks"] for _f, e in dem),
            share_of_cohort_ordered_runs=frac(ord_runs, ordered_cohort),
            ordered_runs_dist=ord_dist,
        )
    return dict(n=n, planned_bytes=planned, payload_bytes=payload_tot,
                live_bytes=live_tot, ordered_runs_cohort=ordered_cohort,
                caps=caps)


def all_planned_cap_rows(pair):
    """Cap rows over every planned file, from the committed max-ram JSONs.

    No seek proxy here: runs are not stored per file in that record; this
    half only answers the file/byte frequency of demotion.
    """
    recs = json.loads(
        (M.LIVE / "max-ram" / f"max-ram-per-file{pair['suffix']}.json").read_text())
    n = len(recs)
    planned = sum(r["planned_bytes"] for r in recs)
    payload = sum(r["staged_payload_bytes"] for r in recs)
    caps = {}
    for cap_mib in CAPS_MIB:
        cap = cap_mib * MIB
        dem = [r for r in recs if r["staged_payload_bytes"] > cap]
        caps[str(cap_mib)] = dict(
            demoted_files=len(dem),
            demoted_files_frac=frac(len(dem), n),
            demoted_planned_frac=frac(
                sum(r["planned_bytes"] for r in dem), planned),
            demoted_payload_frac=frac(
                sum(r["staged_payload_bytes"] for r in dem), payload),
        )
    return dict(n=n, planned_bytes=planned, payload_bytes=payload, caps=caps)


def main():
    out = dict(
        method_note=(
            "Demotion = staged payload > per-job cap (decide_tier). Worthy-"
            "HDIFF13 subset from the max_mem_compare model (pristine gates, "
            "shipped salvage order); seek proxy = chunk-granularity source "
            "runs, not timings; all-planned rows from the committed max-ram "
            "per-file JSONs (frequency only, no runs). Byte weights are "
            "planned_bytes unless named payload."),
        pairs={})
    for pair in PAIRS:
        files = M.build_files(pair, DEFAULT_WORKDIR)
        subset = [f for f in files if f["worthy_hdiff13"]]
        rows = [(f, M.eval_file_keyed(f, None)) for f in subset]
        stats = cap_rows(rows)
        pos = [(f, e) for f, e in rows if e["payload"] > 0]
        ratios = sorted(e["payload"] / f["planned_bytes"] for f, e in pos)
        stats["payload_positive_files"] = len(pos)
        stats["payload_positive_frac"] = frac(len(pos), len(rows))
        stats["payload_over_planned_given_positive"] = dict(
            p50=ratios[int(0.50 * (len(ratios) - 1))],
            p90=ratios[int(0.90 * (len(ratios) - 1))],
            p99=ratios[int(0.99 * (len(ratios) - 1))],
        ) if ratios else {}
        stats["payload_dist"] = dist_stats([e["payload"] for _f, e in rows])
        stats["all_planned"] = all_planned_cap_rows(pair)
        out["pairs"][pair["name"]] = stats

        print("=" * 78)
        print(f"{pair['name']}  worthy HDIFF13 n={stats['n']}  "
              f"planned={stats['planned_bytes']/2**30:.2f} GiB  "
              f"payload={stats['payload_bytes']/2**30:.2f} GiB "
              f"({pct(stats['payload_bytes']/stats['planned_bytes'])} of planned)")
        print(f"  payload>0: {len(pos)} files ({pct(len(pos)/len(rows))}); "
              f"payload/planned given >0 p50/p90/p99="
              f"{pct(stats['payload_over_planned_given_positive']['p50'])}/"
              f"{pct(stats['payload_over_planned_given_positive']['p90'])}/"
              f"{pct(stats['payload_over_planned_given_positive']['p99'])}")
        for cap_mib, c in stats["caps"].items():
            d = c["ordered_runs_dist"]
            print(f"  cap {int(cap_mib):4d} MiB: demoted {c['demoted_files']:4d} files "
                  f"({pct(c['demoted_files_frac'])}), "
                  f"{pct(c['demoted_planned_frac'])} planned, "
                  f"{pct(c['demoted_payload_frac'])} payload; "
                  f"runs ordered/capture={c['ordered_runs']}/{c['capture_runs']} "
                  f"(x{c['ordered_over_capture']:.2f}, "
                  f"{pct(c['share_of_cohort_ordered_runs'])} of cohort ordered); "
                  f"per-file ordered p50/p90/p99/max="
                  f"{d.get('p50', 0)}/{d.get('p90', 0)}/{d.get('p99', 0)}/{d.get('max', 0)}")
        ap = stats["all_planned"]
        print(f"  all planned n={ap['n']}:")
        for cap_mib, c in ap["caps"].items():
            print(f"    cap {int(cap_mib):4d} MiB: {pct(c['demoted_files_frac'])} files, "
                  f"{pct(c['demoted_planned_frac'])} planned, "
                  f"{pct(c['demoted_payload_frac'])} payload")

    dest = HERE / "demotion-stats.json"
    dest.write_text(json.dumps(out, indent=1))
    print(f"[done] wrote {dest}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
