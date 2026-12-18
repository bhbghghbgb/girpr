#!/usr/bin/env python3
"""Planner-limit questions for the banded tier (RESULTS-2 §8):

A. Under-cap equivalence: on files with 0 < payload <= 64 MiB,
   banded (one band) vs staged seeks/retained/wire. (The shipped
   Staged download window is a latency overlap, not modelled in
   these event streams; seek counts compare schedule shape only.)
B. Balanced bands: greedy fill-to-cap bands vs balanced bands
   (same band count k = ceil(chargeable/cap), equal charge per
   band). Does balancing cut the planned peak at equal seeks?
C. Sub-chunk caps: banded vs ordered at caps 256 KiB..16 MiB on
   payload > cap files. When the budget cannot hold one median
   chunk (~1.11 MiB), does banded degrade to Ordered, below it,
   or still above it?

Usage: python planner_limits_sim.py [--workdir DIR]
Output: planner-limits-stats.json beside this script. Stdlib only.
"""
import argparse
import json
import math
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE.parent / "max-ram"))
sys.path.insert(0, str(HERE.parent / "max-mem"))
import bounded_tier_sim as B  # noqa: E402
from bounded_tier_sim import SIMS, event_metrics, sz  # noqa: E402
from common import DEFAULT_WORKDIR, dist_stats  # noqa: E402
from max_mem_compare import build_files  # noqa: E402
from max_ram_semantics import PAIRS  # noqa: E402

MIB = 1048576


def balanced_partition(bad, sources, order, pre, cap):
    """Equal-charge bands: same count as greedy fill, charge split
    evenly (monkeypatched over B.partition_bands for experiment B)."""
    total = sum(sz(bad[i]) for i in order
                if sources[i] is not None and i not in pre)
    if total == 0 or cap == 0:
        return [list(order)] if order else []
    k = max(1, math.ceil(total / cap))
    target = math.ceil(total / k)
    bands, cur, used = [], [], 0
    for i in order:
        cur.append(i)
        if sources[i] is not None and i not in pre:
            used += sz(bad[i])
        if used >= target and cur:
            bands.append(cur)
            cur, used = [], 0
    if cur:
        bands.append(cur)
    return bands


def agg_add(a, r, payload):
    seeks, dist, alt = event_metrics(r["events"])
    a["n"] += 1
    a["payload"] += payload
    a["retained"] += r["retained"]
    a["wire"] += r["wire"]
    a["seeks"] += seeks
    a["seek_dist"] += dist
    a["alternations"] += alt
    a["bands"] += r["bands"]
    a["pre_bytes"] += r["pre_bytes"]
    a["peak_max"] = max(a["peak_max"], r["peak"])
    a["peaks"].append(r["peak"])


def blank():
    return dict(n=0, payload=0, retained=0, wire=0, seeks=0, seek_dist=0,
                alternations=0, bands=0, pre_bytes=0, peak_max=0, peaks=[])


def finish(a):
    peaks = a.pop("peaks")
    a["peak_dist"] = dist_stats(peaks) if peaks else {}
    return a


def file_bad_sources(f):
    bad, sources = [], []
    for c in f["chunks"]:
        cid = (c["uncompressed_md5"].lower(), c["uncompressed_size"])
        if f["has_local"] and (c["offset"], cid) in f["dest_idx"]:
            continue
        bad.append(c)
        src = f["occ"].get(cid, [None])[0] if f["has_local"] else None
        sources.append(src[1] if src and src[1] >= 0 else None)
    return bad, sources


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--workdir", default=str(DEFAULT_WORKDIR))
    args = ap.parse_args()
    workdir = Path(args.workdir)
    out = dict(pairs={})
    greedy_partition = B.partition_bands
    for pair in PAIRS:
        files = [f for f in build_files(pair, workdir) if f["worthy_hdiff13"]]
        undercap = {m: blank() for m in ("staged", "banded")}
        balanced = {(cap, m): blank() for cap in (64, 256)
                    for m in ("greedy", "balanced")}
        smallcap = {}
        for capk in (256, 512, 1024, 2048, 4096, 16384):
            smallcap[capk] = {m: blank() for m in ("banded", "ordered")}
        for f in files:
            bad, sources = file_bad_sources(f)
            if not bad:
                continue
            payload = sum(sz(c) for c, s in zip(bad, sources) if s is not None)
            usable = f["local_size"]
            # A. under-cap equivalence at 64 MiB
            if 0 < payload <= 64 * MIB:
                for mode in ("staged", "banded"):
                    agg_add(undercap[mode],
                            SIMS[mode](bad, sources, usable, 64 * MIB), payload)
            # B. balanced vs greedy on demoted files
            for cap in (64, 256):
                if payload <= cap * MIB:
                    continue
                B.partition_bands = greedy_partition
                agg_add(balanced[(cap, "greedy")],
                        B.sim_banded(bad, sources, usable, cap * MIB), payload)
                B.partition_bands = balanced_partition
                agg_add(balanced[(cap, "balanced")],
                        B.sim_banded(bad, sources, usable, cap * MIB), payload)
                B.partition_bands = greedy_partition
            # C. sub-chunk caps
            for capk, modes in smallcap.items():
                if payload <= capk * 1024:
                    continue
                for mode in modes:
                    agg_add(modes[mode],
                            SIMS[mode](bad, sources, usable, capk * 1024), payload)
        caps_out = {}
        for cap in (64, 256):
            caps_out[str(cap)] = {m: finish(balanced[(cap, m)])
                                  for m in ("greedy", "balanced")}
        small_out = {}
        for capk, modes in smallcap.items():
            small_out[str(capk)] = {m: finish(modes[m]) for m in modes}
        out["pairs"][pair["name"]] = dict(
            undercap64={m: finish(undercap[m]) for m in undercap},
            balanced=caps_out, smallcap_kib=small_out)
        print("=" * 78)
        print(pair["name"])
        u = out["pairs"][pair["name"]]["undercap64"]
        for m in ("staged", "banded"):
            a = u[m]
            print(f"  undercap64 {m:8s} n={a['n']} seeks={a['seeks']} "
                  f"retained={a['retained']/2**30:.2f}GiB wire={a['wire']/2**30:.2f}GiB")
        for cap in (64, 256):
            for m in ("greedy", "balanced"):
                a = caps_out[str(cap)][m]
                pd = a["peak_dist"]
                print(f"  cap{cap} {m:8s} seeks={a['seeks']} peakP50={pd.get('p50',0)/MIB:.0f}MiB "
                      f"peakP99={pd.get('p99',0)/MIB:.0f}MiB retained={a['retained']/2**30:.2f}GiB")
        for capk in (256, 512, 1024, 2048, 4096, 16384):
            b = small_out[str(capk)]["banded"]
            o = small_out[str(capk)]["ordered"]
            print(f"  cap{capk}KiB banded seeks={b['seeks']} ordered seeks={o['seeks']} "
                  f"retDiff={(b['retained']-o['retained'])/MIB:.1f}MiB wireDiff={(b['wire']-o['wire'])/MIB:.1f}MiB "
                  f"pre={b['pre_bytes']/MIB:.1f}MiB bands={b['bands']}")
    dest = HERE / "planner-limits-stats.json"
    dest.write_text(json.dumps(out, indent=1))
    print(f"[done] wrote {dest}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
