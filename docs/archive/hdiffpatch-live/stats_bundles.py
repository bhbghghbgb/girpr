#!/usr/bin/env python3
"""Bundle-streaming statistics from a fetch_cases.py cases.json.

Shared experiment output: bundle/slice size distributions, tiling checks,
per-section sizes (from cached slice heads, where present), and wire/RSS
estimates for the streaming strategies in
docs/girpr/TEMP-bundle-streaming-evaluation.md (whole-bundle vs one
slice-Range per slice vs section-Range), including DEC-15's open question
(bundle count and size distribution for sizing its RSS caps).

Usage: python stats_bundles.py [--workdir ...] [--cases ...] [--out ...]
Heads are read from <workdir>/heads/ when --head-probe was used; pass
--probe-heads to Range-fetch heads for cases that lack them. Probing
runs in parallel (--workers, default 16) with per-request retry/
backoff in common.py (--retries, default 3); a case whose probe still
fails is counted as probe-failed-http<st> and never aborts the run.
"""
import argparse
import concurrent.futures
import json
import sys
from collections import Counter, defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import (DEFAULT_WORKDIR, MAGIC, dist_stats, http_range,
                    parse_header)

HEAD_BYTES = 4096


def load_cases(args):
    path = Path(args.cases) if args.cases else Path(args.workdir) / "cases.json"
    return json.loads(path.read_text()), path


def slice_header(work: Path, case, idx, probe, prefetched=None, retries=3):
    """(header|None, kind) for one case; kind in hdiff13/literal/other.

    `prefetched` optionally maps idx -> (status, data) from a parallel
    probe pass; when present for idx no request is made here.
    """
    head_file = case.get("head_file")
    data = None
    if head_file and (work / head_file).is_file():
        data = (work / head_file).read_bytes()
    elif probe:
        n = min(HEAD_BYTES, case["slice_length"])
        if prefetched is not None and idx in prefetched:
            st, data = prefetched[idx]
        else:
            try:
                st, _h, data = http_range(case["bundle_url"],
                                          case["slice_offset"], n,
                                          retries=retries)
            except Exception:
                return None, "probe-failed-http0"
        if st != 206 or len(data) != n:
            return None, f"probe-failed-http{st}"
    if data is None:
        return None, "no-head"
    if data[:8] != MAGIC:
        return None, "literal" if case["slice_length"] else "empty"
    try:
        return parse_header(data), "hdiff13"
    except Exception as e:
        return None, f"bad-header:{e}"


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--workdir", default=str(DEFAULT_WORKDIR))
    ap.add_argument("--cases", default="")
    ap.add_argument("--out", default="")
    ap.add_argument("--probe-heads", action="store_true",
                    help="Range-fetch heads for cases without a cached head")
    ap.add_argument("--workers", type=int, default=16,
                    help="parallel head-probe workers (default 16)")
    ap.add_argument("--retries", type=int, default=3,
                    help="retries per Range request after the first attempt")
    args = ap.parse_args()
    if args.workers < 1 or args.retries < 0:
        ap.error("--workers must be >= 1 and --retries >= 0")
    work = Path(args.workdir)
    doc, cases_path = load_cases(args)
    cases = doc["cases"]

    # Parallel probe pass for cases lacking a cached head; the
    # statistics loop below stays sequential and in case order.
    prefetched = {}
    if args.probe_heads:
        missing = [i for i, c in enumerate(cases)
                   if not (c.get("head_file")
                           and (work / c["head_file"]).is_file())]
        if missing:
            def probe_one(i):
                c = cases[i]
                n = min(HEAD_BYTES, c["slice_length"])
                try:
                    st, _h, data = http_range(c["bundle_url"],
                                              c["slice_offset"], n,
                                              retries=args.retries)
                    return i, st, data
                except Exception:
                    return i, 0, b""

            done = 0
            with concurrent.futures.ThreadPoolExecutor(
                    max_workers=args.workers) as ex:
                for fut in concurrent.futures.as_completed(
                        [ex.submit(probe_one, i) for i in missing]):
                    i, st, data = fut.result()
                    prefetched[i] = (st, data)
                    done += 1
                    if done % 200 == 0:
                        print(f"  probed {done}/{len(missing)}")

    kinds = Counter()
    section_sizes = [[] for _ in range(4)]
    section_kinds = Counter()
    unsupported = 0
    for i, c in enumerate(cases):
        header, kind = slice_header(work, c, i, args.probe_heads,
                                    prefetched=prefetched,
                                    retries=args.retries)
        kinds[kind] += 1
        c["_kind"] = kind
        if header:
            if header["compress_type"] or any(comp for _u, comp in header["sections"]):
                unsupported += 1
                section_kinds["compressed-or-named"] += 1
            else:
                section_kinds["raw"] += 1
            for s in range(4):
                section_sizes[s].append(header["sections"][s][0])
        if (i + 1) % 200 == 0:
            print(f"  probed {i + 1}/{len(cases)}")

    bundles = {b["bundle_id"]: b for b in doc["bundles"]}
    per_bundle = defaultdict(list)
    for c in cases:
        per_bundle[c["bundle_id"]].append(c)
    tiling_ok = tiling_bad = 0
    for bid, cs in per_bundle.items():
        spans = sorted((c["slice_offset"], c["slice_offset"] + c["slice_length"])
                       for c in cs)
        cur = 0
        ok = True
        for a, b in spans:
            if a != cur:
                ok = False
                break
            cur = b
        if ok and cur == bundles[bid]["bundle_size"]:
            tiling_ok += 1
        else:
            tiling_bad += 1

    per_bundle_files = [len(v) for v in per_bundle.values()]
    whole_wire = sum(bundles[b]["bundle_size"] for b in per_bundle)
    slice_wire = sum(c["slice_length"] for c in cases)
    stats = dict(
        region=doc["region"], from_tag=doc["from_tag"], to_tag=doc["to_tag"],
        cases_path=str(cases_path), case_count=len(cases),
        head_kinds=dict(kinds),
        bundles=dict(
            count=len(per_bundle),
            size_bytes=dist_stats([bundles[b]["bundle_size"] for b in per_bundle]),
            files_per_bundle=dist_stats(per_bundle_files),
            slice_bytes=dist_stats([c["slice_length"] for c in cases]),
            tiling_ok=tiling_ok, tiling_bad=tiling_bad,
            whole_bundle_wire_bytes=whole_wire,
            slice_range_wire_bytes=slice_wire,
            wire_saved_by_slice_range=whole_wire - slice_wire),
        sections=dict(
            names=["covers", "rle_ctrl", "rle_code", "new_data_literals"],
            kinds=dict(section_kinds), unsupported_compressed=unsupported,
            **{f"section_{s}": dist_stats(section_sizes[s]) for s in range(4)}),
        selection=doc.get("selection"))
    for c in cases:
        c.pop("_kind", None)
    out = Path(args.out) if args.out else \
        Path(__file__).resolve().parent / "out" / "bundle-stats.json"
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(stats, indent=1))
    b = stats["bundles"]
    print(f"cases={len(cases)} bundles={b['count']} kinds={dict(kinds)}")
    print(f"bundle size p50={b['size_bytes'].get('p50')} "
          f"max={b['size_bytes'].get('max')} files/bundle p50={b['files_per_bundle'].get('p50')}")
    print(f"tiling ok={tiling_ok} bad={tiling_bad} "
          f"whole={whole_wire} slice-range={slice_wire} saved={whole_wire - slice_wire}")
    print(f"[done] wrote {out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
