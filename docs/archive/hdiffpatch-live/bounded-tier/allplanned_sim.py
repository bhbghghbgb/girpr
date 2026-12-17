#!/usr/bin/env python3
"""All-planned population twins of bounded-tier/RESULTS.md.

The committed bounded-tier sim measures the worthy-HDIFF13 subset
(patch-gated). This script drops the patch gates: every file in the
game chunk manifest (and, fetched live, the en-us audio manifest)
for the cached 7.1/7.2/7.3 builds, pristine local = local manifest
tiles. It answers whether the worthy subset biases the banded-tier
conclusions, and collects the geometry the timing bench needs:

  * chunk-size distribution over ALL target chunks (oversized-chunk
    fallback frequency at swept caps),
  * signed shift (dest - source offset) distribution on demoted
    files' sourceful bad chunks,
  * demoted fractions (files / planned / payload) per cap,
  * ordered vs banded vs staged on the all-planned demoted subset,
  * uncapped Staged hold exposure: plan-order rolling windows of
    staged payload at jobs 1/2/4/8, from the committed
    ../max-ram/max-ram-per-file*.json (no cap = no pool = every
    in-flight job may hold its whole payload).

Inputs (workdir cache, never committed): chunk manifests for
7.1.0/7.2.0/7.3.0 as in ../max-ram/max_ram_semantics.py PAIRS.
The en-us pair (7.2.0 -> 7.3.0) is fetched live via
bundle-streaming/worthy_fraction.fetch_build_manifest into
<workdir>/chunk-manifests-enus/ (manifest blobs only, a few MiB);
pass --skip-audio to refuse network. Usage:

  python allplanned_sim.py [--workdir DIR] [--skip-audio]
Output: allplanned-stats.json beside this script. Stdlib only
(+ the sibling scripts' imports).
"""
import argparse
import json
import sys
from collections import defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
LIVE = HERE.parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(LIVE))
sys.path.insert(0, str(LIVE / "max-ram"))
sys.path.insert(0, str(LIVE / "bundle-streaming"))
from bounded_tier_sim import SIMS, event_metrics, sz  # noqa: E402
from common import DEFAULT_WORKDIR, REGIONS, dist_stats  # noqa: E402
from max_ram_semantics import PAIRS, ident, load_manifest, valid_identity  # noqa: E402

MIB = 1048576
CAPS_MIB = (16, 64, 256)


def bad_sources(tf, lf):
    occ = defaultdict(list)
    dest_idx = {}
    if lf:
        for idx, c in enumerate(lf["chunks"]):
            if not valid_identity(c["uncompressed_md5"]):
                continue
            cid = ident(c)
            occ[cid].append((idx, c["offset"]))
            dest_idx[(c["offset"], cid)] = idx
    bad, sources = [], []
    for c in tf["chunks"]:
        cid = ident(c)
        ok_id = valid_identity(c["uncompressed_md5"])
        if lf and ok_id and (c["offset"], cid) in dest_idx:
            continue
        bad.append(c)
        src = None
        if lf and ok_id:
            for _idx, off in occ.get(cid, ()):
                src = off
                break
        sources.append(src if src is not None and src >= 0 else None)
    return bad, sources, (lf["size"] if lf else 0)


def blank():
    return dict(n=0, payload=0, retained=0, wire=0, seeks=0,
                seek_dist=0, alternations=0, bands=0, pre_bytes=0, peak_max=0)


def eval_population(name, target_files, local_files):
    agg = {(cap, mode): blank() for cap in CAPS_MIB
           for mode in ("ordered", "banded", "staged")}
    chunk_sizes = []
    shifts64 = []
    n_files = payload_pos = 0
    planned_tot = payload_tot = 0
    demoted = {cap: dict(files=0, planned=0, payload=0) for cap in CAPS_MIB}
    for rel, tf in target_files.items():
        chunk_sizes += [sz(c) for c in tf["chunks"]]
        lf = local_files.get(rel)
        bad, sources, usable = bad_sources(tf, lf)
        payload = sum(sz(c) for c, s in zip(bad, sources) if s is not None)
        n_files += 1
        planned_tot += max(0, tf["size"])
        payload_tot += payload
        payload_pos += 1 if payload > 0 else 0
        for cap in CAPS_MIB:
            if payload > cap * MIB:
                d = demoted[cap]
                d["files"] += 1
                d["planned"] += max(0, tf["size"])
                d["payload"] += payload
                if cap == 64:
                    shifts64 += [c["offset"] - s
                                 for c, s in zip(bad, sources) if s is not None]
                for mode in ("ordered", "banded", "staged"):
                    r = SIMS[mode](bad, sources, usable, cap * MIB)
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
    out = dict(
        n_files=n_files, planned_bytes=planned_tot, payload_bytes=payload_tot,
        payload_positive_files=payload_pos,
        chunk_bytes=dist_stats(chunk_sizes),
        chunks_over_16mib=sum(1 for s in chunk_sizes if s > 16 * MIB),
        chunks_over_64mib=sum(1 for s in chunk_sizes if s > 64 * MIB),
        shift_dest_minus_source_demoted64=dist_stats(shifts64),
        demoted={str(cap): demoted[cap] for cap in CAPS_MIB},
        caps={str(cap): {m: agg[(cap, m)] for m in ("ordered", "banded", "staged")}
              for cap in CAPS_MIB})
    print("=" * 78)
    print(f"{name}: {n_files} files planned={planned_tot/2**30:.2f}GiB "
          f"payload={payload_tot/2**30:.2f}GiB pos={payload_pos}")
    for cap in CAPS_MIB:
        for mode in ("ordered", "banded", "staged"):
            a = agg[(cap, mode)]
            if a["n"]:
                print(f"  cap{cap:3d} {mode:8s} n={a['n']:4d} seeks={a['seeks']:6d} "
                      f"retained={a['retained']/2**30:5.2f}GiB wire={a['wire']/2**30:5.2f}GiB "
                      f"peakmax={a['peak_max']/MIB:.0f}MiB pre={a['pre_bytes']/MIB:.1f}MiB")
    return out


def uncapped_windows():
    """Rolling plan-order payload sums from committed per-file JSONs."""
    out = {}
    for pair in PAIRS:
        path = LIVE / "max-ram" / f"max-ram-per-file{pair['suffix']}.json"
        recs = json.loads(path.read_text())
        payloads = [r["staged_payload_bytes"] for r in recs]
        wins = {}
        for jobs in (1, 2, 4, 8):
            if jobs == 1:
                sums = payloads
            else:
                sums = [sum(payloads[i:i + jobs])
                        for i in range(len(payloads) - jobs + 1)]
            wins[str(jobs)] = dist_stats(sums)
        out[pair["name"]] = wins
        print(f"uncapped windows {pair['name']}: " + "; ".join(
            f"jobs{j} p50={wins[str(j)]['p50']/MIB:.0f}/p99={wins[str(j)]['p99']/MIB:.0f}/"
            f"max={wins[str(j)]['max']/MIB:.0f}MiB" for j in (1, 2, 4, 8)))
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--workdir", default=str(DEFAULT_WORKDIR))
    ap.add_argument("--skip-audio", action="store_true")
    args = ap.parse_args()
    workdir = Path(args.workdir)

    out = dict(method_note=(
        "All planned files of the matching field (no patch gates), "
        "pristine local tiles; same policies/proxies as "
        "bounded_tier_sim.py. Uncapped windows read the committed "
        "max-ram per-file JSONs in plan order."), populations={})

    for pair in PAIRS:
        target_files, _ = load_manifest(workdir / pair["target"])
        local_files, _ = load_manifest(workdir / pair["local"])
        # load_manifest keys entries by rel but values may lack 'rel'
        # normalization for spikes: ensure size/chunks access only.
        out["populations"][f"game {pair['name']}"] = eval_population(
            f"game {pair['name']}", target_files, local_files)

    if not args.skip_audio:
        try:
            from worthy_fraction import fetch_build_manifest
            reg = REGIONS["hk4e_global"]
            cache = workdir / "chunk-manifests-enus"
            cache.mkdir(parents=True, exist_ok=True)
            t73 = fetch_build_manifest(reg, "main", "7.3.0", "en-us",
                                       cache, "enus-7.3.0")
            t72 = fetch_build_manifest(reg, "main", "7.2.0", "en-us",
                                       cache, "enus-7.2.0")
            files73 = t73["files"] if isinstance(t73["files"], dict) \
                else {f["rel"]: f for f in t73["files"]}
            files72 = t72["files"] if isinstance(t72["files"], dict) \
                else {f["rel"]: f for f in t72["files"]}
            out["populations"]["en-us 7.2-to-7.3"] = eval_population(
                "en-us 7.2-to-7.3", files73, files72)
        except Exception as e:  # network is optional corroboration
            out["audio_fetch_error"] = f"{type(e).__name__}: {e}"
            print(f"audio field skipped: {e}")

    out["uncapped_windows"] = uncapped_windows()
    dest = HERE / "allplanned-stats.json"
    dest.write_text(json.dumps(out, indent=1))
    print(f"[done] wrote {dest}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
