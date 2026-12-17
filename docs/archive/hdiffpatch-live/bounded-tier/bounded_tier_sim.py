#!/usr/bin/env python3
"""Bounded-memory (banded) chunk tier: candidate policies vs Staged/Ordered.

Companion to ../max-mem/RESULTS.md + DEMOTION.md and to
docs/girpr/TEMP-chunk-banded-tier.md. Same model as max_mem_compare.py
(worthy-HDIFF13 subset, pristine gates, shipped salvage union rule);
nothing is downloaded; inputs are the cached chunk manifests/cases in
the workdir (default E:\\Symlinks\\Temp\\opencode\\hdiffpatch-live).

Question: for files the shipped decide_tier demotes to Ordered
(staged payload > per-job cap), what does a tier that *works within*
the cap buy? Policies per file at cap M (demoted subset only):

  ordered   today's Ordered: shipped direction (max live chunks),
            live sources copied at write time, the rest downloaded.
  staged    today's Staged (reference; violates M): capture every
            source-bearing bad chunk, forward writes.
  ar        Ordered direction + precapture of the at-risk sources
            (payload - live) subset fitting M, held to their write.
  partial   forward writes; capture first-fit in dest order up to M,
            rest asc-live copy or download.
  banded    rolling capture: partition the write order into bands
            whose captured bytes fit M (minus precaptured bytes
            still held); per band, capture the band's intact sources,
            then write the band. Sources clobbered by strictly
            earlier bands are precaptured up front if they fit
            (density-selected subset otherwise). Both directions are
            planned; the pick is (retained bytes desc, event-seeks
            asc, precaptured bytes asc, ascending tie).

Metrics are exact event streams at chunk granularity over one file
handle: seeks = transitions that are neither forward-adjacent
(next == prev end) nor backward-adjacent (next end == prev start);
seek distance sums |next - prev end| over seeks; alternations count
read<->write transitions. This counts destination writes and the
source<->dest bounce the run proxies in ../max-mem omit, so it
overstates absolute numbers vs those proxies but compares policies
on one scale. Wire = sum of declared compressed sizes of downloaded
bad chunks. Retained = uncompressed bytes of bad chunks supplied
from a live/captured/pre-captured source.

Usage: python bounded_tier_sim.py [--workdir DIR]
Output: bounded-tier-stats.json beside this script. Stdlib only.
"""
import argparse
import bisect
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE.parent / "max-ram"))
sys.path.insert(0, str(HERE.parent / "max-mem"))
from common import DEFAULT_WORKDIR, dist_stats  # noqa: E402
from max_mem_compare import build_files  # noqa: E402
from max_ram_semantics import PAIRS, survives  # noqa: E402

MIB = 1048576
CAPS_MIB = (16, 64, 128, 256)
MODES = ("ordered", "staged", "ar", "partial", "banded")


def sz(c):
    return max(0, c["uncompressed_size"])


def csz(c):
    return max(0, c["compressed_size"])


class Written:
    """Merged union of written dest ranges, half-open [start, end)."""

    def __init__(self):
        self.starts = []
        self.ends = []

    def meets(self, start, length):
        if length == 0:
            return False
        end = start + length
        i = bisect.bisect_right(self.starts, start) - 1
        if i >= 0 and self.ends[i] > start:
            return True
        j = bisect.bisect_left(self.starts, start)
        return j < len(self.starts) and self.starts[j] < end

    def add(self, start, end):
        if start >= end:
            return
        i = bisect.bisect_left(self.starts, start)
        if i > 0 and self.ends[i - 1] >= start:
            i -= 1
            start = self.starts[i]
            end = max(end, self.ends[i])
        j = i
        while j < len(self.starts) and self.starts[j] <= end:
            end = max(end, self.ends[j])
            j += 1
        self.starts[i:j] = [start]
        self.ends[i:j] = [end]


def event_metrics(events):
    seeks = dist = alt = 0
    prev = None
    for op, off, length in events:
        if length == 0:
            continue
        if prev is not None:
            pop, poff, plen = prev
            if op != pop:
                alt += 1
            if off != poff + plen and off + length != poff:
                seeks += 1
                dist += abs(off - (poff + plen))
        prev = (op, off, length)
    return seeks, dist, alt


def shipped_direction(bad, sources, usable):
    asc = survives(bad, sources, usable, True)
    desc = survives(bad, sources, usable, False)
    if sum(desc) <= sum(asc):
        return True, asc
    return False, desc


def write_events_for(bad, sources, live, order, pre):
    """(events, retained, wire) for Ordered-shaped execution."""
    ev, retained, wire = [], 0, 0
    for i in order:
        o, s = bad[i]["offset"], sz(bad[i])
        if i in pre:
            ev.append(("W", o, s))
            retained += s
        elif live[i]:
            ev.append(("R", sources[i], s))
            ev.append(("W", o, s))
            retained += s
        else:
            ev.append(("W", o, s))
            wire += csz(bad[i])
    return ev, retained, wire


def sim_ordered(bad, sources, usable, cap):
    ascending, live = shipped_direction(bad, sources, usable)
    order = list(range(len(bad))) if ascending else list(range(len(bad) - 1, -1, -1))
    ev, retained, wire = write_events_for(bad, sources, live, order, set())
    return dict(events=ev, retained=retained, wire=wire, peak=0, bands=0, pre_bytes=0)


def sim_staged(bad, sources, usable, cap):
    ev, retained, wire = [], 0, 0
    for i, c in enumerate(bad):
        if sources[i] is not None:
            ev.append(("R", sources[i], sz(c)))
            retained += sz(c)
    for i, c in enumerate(bad):
        ev.append(("W", c["offset"], sz(c)))
        if sources[i] is None:
            wire += csz(c)
    return dict(events=ev, retained=retained, wire=wire,
                peak=sum(sz(c) for c, s in zip(bad, sources) if s is not None),
                bands=1, pre_bytes=0)


def select_by_density(idxs, bad, cap):
    """Greedy subset fitting cap, best wire-saved per RAM byte first."""
    chosen, used = set(), 0
    for i in sorted(idxs, key=lambda i: (-(csz(bad[i]) / max(1, sz(bad[i]))), i)):
        if used + sz(bad[i]) <= cap:
            chosen.add(i)
            used += sz(bad[i])
    return chosen


def sim_ar(bad, sources, usable, cap):
    ascending, live = shipped_direction(bad, sources, usable)
    order = list(range(len(bad))) if ascending else list(range(len(bad) - 1, -1, -1))
    at_risk = [i for i in range(len(bad)) if sources[i] is not None and not live[i]]
    pre = select_by_density(at_risk, bad, cap)
    ev = [("R", sources[i], sz(bad[i])) for i in sorted(pre, key=lambda i: sources[i])]
    wev, retained, wire = write_events_for(bad, sources, live, order, pre)
    return dict(events=ev + wev, retained=retained, wire=wire,
                peak=sum(sz(bad[i]) for i in pre), bands=0,
                pre_bytes=sum(sz(bad[i]) for i in pre))


def sim_partial(bad, sources, usable, cap):
    asc_live = survives(bad, sources, usable, True)
    chosen, used = set(), 0
    for i in range(len(bad)):
        if sources[i] is not None and used + sz(bad[i]) <= cap:
            chosen.add(i)
            used += sz(bad[i])
    ev = [("R", sources[i], sz(bad[i])) for i in range(len(bad)) if i in chosen]
    wev, retained, wire = write_events_for(bad, sources, asc_live,
                                           list(range(len(bad))), chosen)
    return dict(events=ev + wev, retained=retained, wire=wire, peak=used,
                bands=1, pre_bytes=0)


def partition_bands(bad, sources, order, pre, cap):
    """Greedy bands in write order. Band budget = cap - precaptured
    bytes still held at the band's start (precaptured chunks release
    when their own band writes them)."""
    held_pre = sum(sz(bad[i]) for i in pre)
    bands, cur, used = [], [], 0
    for i in order:
        s = 0 if (sources[i] is None or i in pre) else sz(bad[i])
        budget = max(0, cap - held_pre)
        if s > budget:
            if cur:
                bands.append(cur)
                cur, used = [], 0
                held_pre -= sum(sz(bad[j]) for j in bands[-1] if j in pre)
                budget = max(0, cap - held_pre)
            if s > budget:
                bands.append([i])
                held_pre -= sz(bad[i]) if i in pre else 0
                continue
        if cur and used + s > budget:
            bands.append(cur)
            held_pre -= sum(sz(bad[j]) for j in cur if j in pre)
            cur, used = [], 0
        cur.append(i)
        used += s
    if cur:
        bands.append(cur)
    return bands


def needed_precapture(bad, sources, bands):
    """Sourceful chunks whose source an earlier band already wrote."""
    written = Written()
    need = set()
    for band in bands:
        for i in band:
            if sources[i] is not None and written.meets(sources[i], sz(bad[i])):
                need.add(i)
        for i in band:
            written.add(bad[i]["offset"], bad[i]["offset"] + sz(bad[i]))
    return need


def plan_and_run_banded(bad, sources, usable, cap, ascending):
    n = len(bad)
    order = list(range(n)) if ascending else list(range(n - 1, -1, -1))
    pre = set()
    bands = []
    for _ in range(6):
        bands = partition_bands(bad, sources, order, pre, cap)
        need = needed_precapture(bad, sources, bands)
        new_pre = need if sum(sz(bad[i]) for i in need) <= cap \
            else select_by_density(need, bad, cap)
        if new_pre == pre:
            break
        pre = new_pre
    # Execute the plan.
    ev = [("R", sources[i], sz(bad[i])) for i in sorted(pre, key=lambda i: sources[i])]
    held_pre = set(pre)
    written = Written()
    retained = wire = peak = 0
    for band in bands:
        held_bytes = sum(sz(bad[i]) for i in held_pre)
        budget = max(0, cap - held_bytes)
        captured, used = set(), 0
        for i in band:
            if sources[i] is None or i in pre:
                continue
            if written.meets(sources[i], sz(bad[i])):
                continue
            if used + sz(bad[i]) <= budget:
                captured.add(i)
                used += sz(bad[i])
        peak = max(peak, held_bytes + used)
        for i in sorted(captured, key=lambda i: sources[i]):
            ev.append(("R", sources[i], sz(bad[i])))
        for i in band:
            o, s = bad[i]["offset"], sz(bad[i])
            if i in captured or i in pre:
                ev.append(("W", o, s))
                retained += s
            elif sources[i] is not None and sources[i] + s <= usable \
                    and not written.meets(sources[i], s):
                ev.append(("R", sources[i], s))
                ev.append(("W", o, s))
                retained += s
            else:
                ev.append(("W", o, s))
                wire += csz(bad[i])
            written.add(o, o + s)
            held_pre.discard(i)
    return dict(events=ev, retained=retained, wire=wire, peak=peak,
                bands=len(bands), pre_bytes=sum(sz(bad[i]) for i in pre),
                ascending=ascending)


def sim_banded(bad, sources, usable, cap):
    cands = [plan_and_run_banded(bad, sources, usable, cap, asc)
             for asc in (True, False)]

    def score(r):
        seeks, _dist, _alt = event_metrics(r["events"])
        return (r["retained"], -seeks, -r["pre_bytes"], r["ascending"])

    best = max(cands, key=score)
    assert best["peak"] <= cap, "banded peak over cap"
    return best


SIMS = dict(ordered=sim_ordered, staged=sim_staged, ar=sim_ar,
            partial=sim_partial, banded=sim_banded)


def blank():
    return dict(n=0, payload=0, retained=0, wire=0, seeks=0,
                seek_dist=0, alternations=0, bands=0, pre_bytes=0, peak_max=0)


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--workdir", default=str(DEFAULT_WORKDIR))
    args = ap.parse_args()
    workdir = Path(args.workdir)

    out = dict(
        method_note=(
            "Worthy-HDIFF13 subset, pristine gates (identical to "
            "max_mem_compare). Demoted subset = staged payload > cap. "
            "Event-seek proxy at chunk granularity over one handle "
            "(see module docstring); not timings. Banded direction "
            "pick: (retained desc, seeks asc, precaptured asc, asc)."),
        pairs={})
    for pair in PAIRS:
        files = [f for f in build_files(pair, workdir) if f["worthy_hdiff13"]]
        agg = {(cap, mode): blank() for cap in CAPS_MIB for mode in MODES}
        chunk_sizes = []
        for f in files:
            bad, sources = [], []
            for c in f["chunks"]:
                cid = (c["uncompressed_md5"].lower(), c["uncompressed_size"])
                if f["has_local"] and (c["offset"], cid) in f["dest_idx"]:
                    continue
                bad.append(c)
                src = f["occ"].get(cid, [None])[0] if f["has_local"] else None
                sources.append(src[1] if src and src[1] >= 0 else None)
            if not bad:
                continue
            payload = sum(sz(c) for c, s in zip(bad, sources) if s is not None)
            chunk_sizes += [sz(c) for c, s in zip(bad, sources) if s is not None]
            for cap in CAPS_MIB:
                if payload <= cap * MIB:
                    continue
                for mode in MODES:
                    r = SIMS[mode](bad, sources, f["local_size"], cap * MIB)
                    seeks, dist, alt = event_metrics(r["events"])
                    a = agg[(cap, mode)]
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
        caps = {}
        for cap in CAPS_MIB:
            caps[str(cap)] = {mode: agg[(cap, mode)] for mode in MODES}
            print("=" * 78)
            print(f"{pair['name']} cap {cap} MiB")
            for mode in MODES:
                a = agg[(cap, mode)]
                if not a["n"]:
                    continue
                print(f"  {mode:8s} n={a['n']:4d} payload={a['payload']/2**30:5.2f}GiB "
                      f"retained={a['retained']/2**30:5.2f} wire={a['wire']/2**30:5.2f}GiB "
                      f"seeks={a['seeks']:6d} seekdist={a['seek_dist']/2**30:6.1f}GiB "
                      f"alt={a['alternations']:6d} peakmax={a['peak_max']/MIB:.0f}MiB "
                      f"bands={a['bands']} pre={a['pre_bytes']/MIB:.1f}MiB")
        out["pairs"][pair["name"]] = dict(
            n=len(files),
            sourceful_chunk_bytes=dist_stats(chunk_sizes),
            caps=caps)
    dest = HERE / "bounded-tier-stats.json"
    dest.write_text(json.dumps(out, indent=1))
    print(f"[done] wrote {dest}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
