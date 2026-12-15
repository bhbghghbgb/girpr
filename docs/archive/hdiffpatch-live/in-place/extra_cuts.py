#!/usr/bin/env python3
"""Decision-relevant cuts over inplace-per-slice.json (offline, no network).

Supplementary to analyze_covers.py / RESULTS.md: the numbers that feed the
cap and accounting decisions in docs/girpr/TEMP-hdiffpatch-inplace-evaluation.md
(D1 policy, D7 disk gate, D8 PLAN honesty, D9 journal cap, D11 literals,
D18 pre-scan cost):

- journal-cap sensitivity curve (files / slice bytes retained, fallback
  planned bytes, cohort journal volume) across nine caps;
- concurrency peaks at the 64 MiB cap (top-k simultaneous journal sums as
  upper bounds, plan-order sliding-4 peak as the dispatch-order proxy);
- threatened interval counts (journal copy/read fragmentation);
- covers/RLE/literals section volumes (planner pre-scan IO cost);
- the above-64 MiB cohort composition.

Usage: python extra_cuts.py [--input inplace-per-slice.json] [--out extra-cuts.json]
Defaults resolve beside this script. Writes JSON + prints a summary.
"""
import argparse
import json
import sys
from collections import Counter
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from common import dist_stats

CAPS = [0, 256 << 10, 1 << 20, 4 << 20, 8 << 20, 16 << 20, 32 << 20,
        64 << 20, 128 << 20]
CAP64 = 64 << 20


def main():
    here = Path(__file__).resolve().parent
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--input", default=str(here / "inplace-per-slice.json"))
    ap.add_argument("--out", default=str(here / "extra-cuts.json"))
    args = ap.parse_args()

    rows = json.loads(Path(args.input).read_text())
    hd = [r for r in rows if r.get("kind") == "hdiff13" and r.get("safe") is not None]
    lit = [r for r in rows if r.get("kind") == "literal"]
    tot_slice = sum(r["slice_length"] for r in hd)

    cap_curve = []
    for cap in CAPS:
        keep = [r for r in hd if r["threatened_bytes"] <= cap]
        fb = [r for r in hd if r["threatened_bytes"] > cap]
        cap_curve.append(dict(
            cap_bytes=cap,
            kept_files=len(keep),
            kept_file_fraction=len(keep) / len(hd) if hd else None,
            slice_bytes_retained=sum(r["slice_length"] for r in keep),
            slice_bytes_retained_fraction=(
                sum(r["slice_length"] for r in keep) / tot_slice if tot_slice else None),
            fallback_files=len(fb),
            fallback_planned_bytes=sum(r["planned_size"] for r in fb),
            journal_cohort_bytes=sum(r["threatened_bytes"] for r in keep)))

    kept64 = sorted((r["threatened_bytes"] for r in hd
                     if r["threatened_bytes"] <= CAP64), reverse=True)
    all_th = sorted((r["threatened_bytes"] for r in hd), reverse=True)
    # Plan-order sliding-4 peak journal (cap64; above-cap files journal 0
    # because they fall back before journaling). Dispatch-order proxy only.
    th = [r["threatened_bytes"] if r["threatened_bytes"] <= CAP64 else 0 for r in hd]
    sliding4_peak = max((sum(th[i:i + 4]) for i in range(len(th))), default=0)

    above = [r for r in hd if r["threatened_bytes"] > CAP64]
    unsafe = [r for r in hd if not r["safe"]]
    results = dict(
        input=str(args.input),
        hdiff13_count=len(hd),
        literal_count=len(lit),
        literal_planned_bytes=sum(r["planned_size"] for r in lit),
        cap_curve=cap_curve,
        concurrency=dict(
            at_cap64=dict(
                top1_bytes=sum(kept64[:1]), top2_bytes=sum(kept64[:2]),
                top4_bytes=sum(kept64[:4]), top8_bytes=sum(kept64[:8]),
                plan_order_sliding4_peak_bytes=sliding4_peak),
            top4_uncapped_bytes=sum(all_th[:4])),
        threatened_intervals=dist_stats(
            [r.get("threatened_intervals", 0) for r in hd]),
        section_volumes=dict(
            covers_bytes=sum(r["sections"][0][0] for r in hd),
            rle_ctrl_bytes=sum(r["sections"][1][0] for r in hd),
            rle_code_bytes=sum(r["sections"][2][0] for r in hd),
            literals_bytes=sum(r["sections"][3][0] for r in hd)),
        above_cap64=dict(
            files=len(above),
            planned_bytes=sum(r["planned_size"] for r in above),
            max_planned_bytes=max((r["planned_size"] for r in above), default=0),
            extensions=dict(Counter(
                r["target_file"].rsplit(".", 1)[-1] for r in above))),
        unsafe_threatened_le_1mib=dict(
            files=sum(1 for r in unsafe if r["threatened_bytes"] <= (1 << 20)),
            slice_bytes=sum(r["slice_length"] for r in unsafe
                            if r["threatened_bytes"] <= (1 << 20)),
            unsafe_slice_bytes_total=sum(r["slice_length"] for r in unsafe)))

    out = Path(args.out)
    out.write_text(json.dumps(results, indent=1))
    print(f"hd={len(hd)} lit={len(lit)} "
          f"lit_planned_gib={results['literal_planned_bytes'] / 2**30:.3f}")
    for row in cap_curve:
        mib = row["cap_bytes"] >> 20 if row["cap_bytes"] >= (1 << 20) else row["cap_bytes"]
        unit = "MiB" if row["cap_bytes"] >= (1 << 20) else "B"
        print(f"cap {mib}{unit}: keep {row['kept_files']} "
              f"({row['kept_file_fraction']:.2%}) "
              f"slice_ret {row['slice_bytes_retained'] / 1e9:.3f}GB "
              f"({row['slice_bytes_retained_fraction']:.2%}) "
              f"fb_planned {row['fallback_planned_bytes'] / 1e9:.3f}GB "
              f"journal_sum_MiB {row['journal_cohort_bytes'] / 1048576:.1f}")
    c = results["concurrency"]["at_cap64"]
    print(f"top4 journal sum (cap64 kept): {c['top4_bytes'] / 1048576:.1f} MiB; "
          f"plan-order sliding-4 peak: {c['plan_order_sliding4_peak_bytes'] / 1048576:.1f} MiB")
    iv = results["threatened_intervals"]
    print(f"threatened_intervals p50={iv['p50']} p90={iv['p90']} "
          f"p99={iv['p99']} max={iv['max']} sum={iv['sum']}")
    print(f"covers section total MiB "
          f"{results['section_volumes']['covers_bytes'] / 1048576:.1f}")
    print(f"above64 files={len(above)} extensions={results['above_cap64']['extensions']}")
    print(f"[done] wrote {out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
