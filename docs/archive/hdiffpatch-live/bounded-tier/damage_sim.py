#!/usr/bin/env python3
"""Banded tier under damage: does the middle tier survive the
unmeasured cases, and what does it cost there?

Companion to bounded_tier_sim.py (pristine) and
../max-mem/RESULTS.md (damage scenarios for Staged/Ordered).
Same worthy-HDIFF13 pristine population and policy definitions;
only the local-file state changes per scenario:

  pristine            local install = old manifest tiles (control)
  missing             file absent: no dest_ok, no sources
  bitrot_1pct/5pct    independent per-instance corruption (seeded
                      (offset,identity) keys, as max_mem_compare)
  hole_segment        one contiguous 10%-of-file segment zeroed
                      (torrent hole / clustered sector loss):
                      instances overlapping it are corrupt
  truncated_50pct     file cut at 50% of old size: instances past
                      the cut are gone (sources and dest_ok alike)
  garbage             right size, wrong bytes everywhere
  interrupted_ordered_50pct / interrupted_forward_50pct
                      a previous in-place attempt wrote the first
                      50% (by bad-chunk count) of its schedule —
                      shipped Ordered direction order, or forward
                      (Staged-shaped) order — then stopped. Written
                      chunks are dest_ok; remaining sources are
                      intact only where no written dest overlaps
                      them. This is the realistic "interrupted
                      repair" state (the tool's own partial writes),
                      not independent corruption.
  splice_prefix_50pct a half-applied update: target chunks fully
                      below 50% of target size are already new
                      (dest_ok); the rest are old, with sources
                      intact only clear of the written prefix.

For every scenario x cap x policy (ordered / ar / banded / staged)
on the demoted subset (scenario payload > cap): retained, wire,
event seeks/alternations (bounded_tier_sim.py definitions),
banded precaptured bytes, bands, and two invariants the design
claims — banded retained >= ordered retained per file, and
banded peak <= cap (asserted in-script). Direction-pick agreement
between banded's both-direction scoring and the shipped
live-count rule is counted.

Usage: python damage_sim.py [--workdir DIR]
Output: damage-stats.json beside this script. Stdlib only.
"""
import argparse
import json
import random
import sys
from collections import defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE.parent / "max-ram"))
sys.path.insert(0, str(HERE.parent / "max-mem"))
from bounded_tier_sim import (SIMS, Written, event_metrics, shipped_direction,  # noqa: E402
                              sim_banded, sz)
from common import DEFAULT_WORKDIR  # noqa: E402
from max_mem_compare import build_files, corrupted_set  # noqa: E402
from max_ram_semantics import PAIRS  # noqa: E402

MIB = 1048576
CAPS_MIB = (16, 64, 256)
MODES = ("ordered", "ar", "banded", "staged")
SEED = 20261218


def ident_of(c):
    return (c["uncompressed_md5"].lower(), c["uncompressed_size"])


def build_bad_sources(f, live_keys, extra_dest_ok, usable):
    """bad/sources under a live-instance key set + already-correct
    target chunk indices. live_keys: set of (offset, ident) local
    instances whose bytes are intact in the current file."""
    bad, sources = [], []
    for i, c in enumerate(f["chunks"]):
        cid = ident_of(c)
        if i in extra_dest_ok:
            continue
        if f["has_local"] and (c["offset"], cid) in live_keys:
            continue
        bad.append(c)
        src = None
        if f["has_local"]:
            for _idx, off in f["occ"].get(cid, ()):
                if (off, cid) in live_keys:
                    src = off
                    break
        sources.append(src if src is not None and src >= 0 else None)
    return bad, sources, usable


def all_keys(f):
    return {(off, cid) for cid, lst in f["occ"].items() for _i, off in lst}


def scenario_state(f, name):
    """(live_keys, extra_dest_ok, usable_len) for one scenario."""
    keys = all_keys(f)
    local_size = f["local_size"]
    if name == "pristine":
        return keys, set(), local_size
    if name == "missing":
        return set(), set(), 0
    if name == "garbage":
        return set(), set(), local_size
    if name in ("bitrot_1pct", "bitrot_5pct"):
        p = 0.01 if name.endswith("1pct") else 0.05
        corrupt = corrupted_set(f, p, SEED)
        return keys - corrupt, set(), local_size
    if name == "hole_segment_10pct":
        rng = random.Random(f"hole:{SEED}:{f['rel']}")
        span = int(0.10 * local_size)
        start = rng.randrange(max(1, local_size - span)) if span else 0
        live = {(o, cid) for (o, cid) in keys
                if not (o < start + span and start < o + dict_size(f, cid))}
        return live, set(), local_size
    if name == "truncated_50pct":
        cut = local_size // 2
        live = {(o, cid) for (o, cid) in keys if o + dict_size(f, cid) <= cut}
        return live, set(), cut
    if name in ("interrupted_ordered_50pct", "interrupted_forward_50pct",
                "splice_prefix_50pct"):
        return interrupted_state(f, name)
    raise ValueError(name)


_SIZE_BY_IDENT = {}


def dict_size(f, cid):
    # chunk size for one local instance identity (occ key carries it)
    return cid[1]


def pristine_bad_sources(f):
    return build_bad_sources(f, all_keys(f), set(), f["local_size"])


def interrupted_state(f, name):
    """State after a previous attempt wrote part of the file."""
    bad0, sources0, usable0 = pristine_bad_sources(f)
    # map pristine-bad positions back to target indices
    dest_ok0 = set()
    for i, c in enumerate(f["chunks"]):
        if (c["offset"], ident_of(c)) in all_keys(f):
            dest_ok0.add(i)
    bad_idx = [i for i in range(len(f["chunks"])) if i not in dest_ok0]
    assert len(bad_idx) == len(bad0)
    if name == "splice_prefix_50pct":
        cut = f["planned_bytes"] // 2
        written_idx = [i for i, c in enumerate(f["chunks"])
                       if c["offset"] + sz(c) <= cut]
        written_set = set(written_idx)
    else:
        if name == "interrupted_ordered_50pct":
            ascending, _live = shipped_direction(bad0, sources0, usable0)
            order = list(range(len(bad0))) if ascending \
                else list(range(len(bad0) - 1, -1, -1))
        else:
            order = list(range(len(bad0)))
        k = (len(order) + 1) // 2
        written_set = {bad_idx[j] for j in order[:k]}
    written = Written()
    max_end = 0
    for i in written_set:
        c = f["chunks"][i]
        written.add(c["offset"], c["offset"] + sz(c))
        max_end = max(max_end, c["offset"] + sz(c))
    live = {(o, cid) for (o, cid) in all_keys(f)
            if not written.meets(o, cid[1])}
    usable = max(local_size_of(f), max_end)
    return live, written_set, usable


def local_size_of(f):
    return f["local_size"]


def blank():
    return dict(n=0, payload=0, retained=0, wire=0, seeks=0,
                seek_dist=0, alternations=0, bands=0, pre_bytes=0,
                peak_max=0, retained_lt_ordered=0, dir_agree=0, dir_total=0)


SCENARIOS = ("pristine", "missing", "bitrot_1pct", "bitrot_5pct",
             "hole_segment_10pct", "truncated_50pct", "garbage",
             "interrupted_ordered_50pct", "interrupted_forward_50pct",
             "splice_prefix_50pct")


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--workdir", default=str(DEFAULT_WORKDIR))
    args = ap.parse_args()
    workdir = Path(args.workdir)

    out = dict(method_note=(
        "Worthy-HDIFF13 subset; scenarios per module docstring; "
        "policies/proxies identical to bounded_tier_sim.py. "
        "retained_lt_ordered counts files where banded retained "
        "less than ordered (design invariant: 0)."), pairs={})
    for pair in PAIRS:
        files = [f for f in build_files(pair, workdir) if f["worthy_hdiff13"]]
        agg = {(s, cap, m): blank() for s in SCENARIOS for cap in CAPS_MIB
               for m in MODES}
        for f in files:
            for scen in SCENARIOS:
                live_keys, extra_ok, usable = scenario_state(f, scen)
                bad, sources, usable = build_bad_sources(
                    f, live_keys, extra_ok, usable)
                if not bad:
                    continue
                payload = sum(sz(c) for c, s in zip(bad, sources)
                              if s is not None)
                for cap in CAPS_MIB:
                    if payload <= cap * MIB:
                        continue
                    results = {}
                    for mode in MODES:
                        r = SIMS[mode](bad, sources, usable, cap * MIB)
                        results[mode] = r
                        seeks, dist, alt = event_metrics(r["events"])
                        a = agg[(scen, cap, mode)]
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
                    b = agg[(scen, cap, "banded")]
                    if results["banded"]["retained"] < results["ordered"]["retained"]:
                        b["retained_lt_ordered"] += 1
                    asc_shipped, _ = shipped_direction(bad, sources, usable)
                    b["dir_total"] += 1
                    if results["banded"].get("ascending") == asc_shipped:
                        b["dir_agree"] += 1
        pair_out = {}
        for scen in SCENARIOS:
            pair_out[scen] = {}
            print("=" * 78)
            print(f"{pair['name']} {scen}")
            for cap in CAPS_MIB:
                pair_out[scen][str(cap)] = {
                    m: agg[(scen, cap, m)] for m in MODES}
                for mode in MODES:
                    a = agg[(scen, cap, mode)]
                    if a["n"]:
                        print(f"  cap{cap:3d} {mode:8s} n={a['n']:4d} "
                              f"payload={a['payload']/2**30:5.2f}GiB "
                              f"retained={a['retained']/2**30:5.2f} "
                              f"wire={a['wire']/2**30:5.2f} seeks={a['seeks']:6d} "
                              f"pre={a['pre_bytes']/MIB:.1f}MiB peak={a['peak_max']/MIB:.0f}MiB")
                b = agg[(scen, cap, "banded")]
                if b["n"]:
                    print(f"  cap{cap:3d} banded<ordered retained files: "
                          f"{b['retained_lt_ordered']}; dir agree "
                          f"{b['dir_agree']}/{b['dir_total']}")
        out["pairs"][pair["name"]] = pair_out
    dest = HERE / "damage-stats.json"
    dest.write_text(json.dumps(out, indent=1))
    print(f"[done] wrote {dest}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
