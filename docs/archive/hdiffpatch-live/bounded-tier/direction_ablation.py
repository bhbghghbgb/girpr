#!/usr/bin/env python3
"""Ablations for the banded planner decisions (TEMP B1/B2):

  * banded_both     current sim pick: both directions planned,
                    (retained desc, seeks asc, precaptured asc)
  * banded_shipped  banded plan forced to the shipped direction
                    (max live chunks, tie ascending)
  * banded_bytes    forced to max live *bytes* direction

On pristine demoted files (caps 16/64) this prices B1: does
both-direction scoring buy seeks or retention over the shipped
rule? Also reports the chosen-direction precaptured-bytes
distribution per file (max, p99, count > cap/2) — how close the
precapture need ever comes to binding the budget, pristine here;
damage_sim.py carries the scenario rows.

Usage: python direction_ablation.py [--workdir DIR]
Output: direction-ablation-stats.json beside this script.
"""
import argparse
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE.parent / "max-ram"))
sys.path.insert(0, str(HERE.parent / "max-mem"))
from bounded_tier_sim import event_metrics, plan_and_run_banded, sz  # noqa: E402
from common import DEFAULT_WORKDIR, dist_stats  # noqa: E402
from max_mem_compare import build_files  # noqa: E402
from max_ram_semantics import PAIRS, survives  # noqa: E402

MIB = 1048576
CAPS_MIB = (16, 64)


def live_bytes(bad, live):
    return sum(sz(c) for c, l in zip(bad, live) if l)


def run_variant(bad, sources, usable, cap, variant):
    if variant == "banded_both":
        cands = [plan_and_run_banded(bad, sources, usable, cap, a)
                 for a in (True, False)]

        def score(r):
            seeks, _d, _a = event_metrics(r["events"])
            return (r["retained"], -seeks, -r["pre_bytes"], r["ascending"])

        return max(cands, key=score)
    asc_c = survives(bad, sources, usable, True)
    desc_c = survives(bad, sources, usable, False)
    if variant == "banded_shipped":
        ascending = sum(desc_c) <= sum(asc_c)
    else:  # banded_bytes
        ascending = live_bytes(bad, desc_c) <= live_bytes(bad, asc_c)
    return plan_and_run_banded(bad, sources, usable, cap, ascending)


def blank():
    return dict(n=0, retained=0, wire=0, seeks=0, pre_bytes=0, pre_dist=[])


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--workdir", default=str(DEFAULT_WORKDIR))
    args = ap.parse_args()
    workdir = Path(args.workdir)
    out = dict(pairs={})
    for pair in PAIRS:
        files = [f for f in build_files(pair, workdir) if f["worthy_hdiff13"]]
        agg = {(cap, v): blank() for cap in CAPS_MIB
               for v in ("banded_both", "banded_shipped", "banded_bytes")}
        for f in files:
            bad, sources = [], []
            for c in f["chunks"]:
                cid = (c["uncompressed_md5"].lower(), c["uncompressed_size"])
                if f["has_local"] and (c["offset"], cid) in f["dest_idx"]:
                    continue
                bad.append(c)
                src = f["occ"].get(cid, [None])[0] if f["has_local"] else None
                sources.append(src[1] if src and src[1] >= 0 else None)
            payload = sum(sz(c) for c, s in zip(bad, sources) if s is not None)
            for cap in CAPS_MIB:
                if payload <= cap * MIB:
                    continue
                for variant in ("banded_both", "banded_shipped", "banded_bytes"):
                    r = run_variant(bad, sources, f["local_size"], cap * MIB, variant)
                    seeks, _d, _a = event_metrics(r["events"])
                    a = agg[(cap, variant)]
                    a["n"] += 1
                    a["retained"] += r["retained"]
                    a["wire"] += r["wire"]
                    a["seeks"] += seeks
                    a["pre_bytes"] += r["pre_bytes"]
                    if variant == "banded_both":
                        a["pre_dist"].append(r["pre_bytes"])
        caps = {}
        for cap in CAPS_MIB:
            caps[str(cap)] = {}
            print("=" * 78)
            print(f"{pair['name']} cap {cap}")
            for variant in ("banded_both", "banded_shipped", "banded_bytes"):
                a = agg[(cap, variant)]
                pre = a.pop("pre_dist")
                dist = dist_stats(pre) if pre else {}
                caps[str(cap)][variant] = dict(a, pre_dist=dist,
                                               pre_over_half_cap=sum(
                                                   1 for x in pre if x > cap * MIB // 2))
                print(f"  {variant:15s} n={a['n']:4d} seeks={a['seeks']:6d} "
                      f"retained={a['retained']/2**30:5.2f}GiB wire={a['wire']/2**30:4.2f}GiB "
                      f"preTot={a['pre_bytes']/MIB:.1f}MiB preMax={dist.get('max',0)/MIB:.1f}MiB "
                      f"pre>cap/2={caps[str(cap)][variant]['pre_over_half_cap']}")
        out["pairs"][pair["name"]] = caps
    dest = HERE / "direction-ablation-stats.json"
    dest.write_text(json.dumps(out, indent=1))
    print(f"[done] wrote {dest}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
