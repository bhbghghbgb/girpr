#!/usr/bin/env python3
"""Per-pair derived cuts over inplace-per-slice JSON (+ cases.json).

Companion to analyze_covers.py / extra_cuts.py for version pairs other
than 7.2.0->7.3.0 (and equally usable on it): journal-cap fit curves
(incl. 128/256 MiB and %-of-planned caps), deficit/threatened buckets,
first-unsafe-cover buckets, safe fraction by planned-size / slice-size
/ extension buckets, structural totals, above-cap cohorts, and an
optional target-file kind-transition comparison against another
pair's per-slice JSON. Offline; no network.

Usage:
  python pair_cuts.py --per-slice inplace-per-slice-<pair>.json \
      --cases <workdir>/cases.json --out pair-cuts-<pair>.json \
      [--compare <other-pair-per-slice.json>]
"""
import argparse
import json
import sys
from collections import Counter
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from common import dist_stats

MiB = 1024 * 1024


def ext_of(name):
    base = name.rsplit("/", 1)[-1]
    return base.rsplit(".", 1)[-1] if "." in base else "(none)"


def bucket_stats(subsets):
    """subsets: list of (label, [rows]); rows are planner-set rows."""
    out = []
    for label, sub in subsets:
        s = [r for r in sub if r["safe"]]
        out.append(dict(
            bucket=label, files=len(sub), safe_files=len(s),
            safe_file_fraction=len(s) / len(sub) if sub else None,
            planned_bytes=sum(r["planned_size"] for r in sub),
            safe_planned_fraction=(
                sum(r["planned_size"] for r in s)
                / sum(r["planned_size"] for r in sub)
                if sub and sum(r["planned_size"] for r in sub) else None),
            slice_bytes=sum(r["slice_length"] for r in sub),
            safe_slice_fraction=(
                sum(r["slice_length"] for r in s)
                / sum(r["slice_length"] for r in sub)
                if sub and sum(r["slice_length"] for r in sub) else None)))
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--per-slice", required=True)
    ap.add_argument("--cases", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--compare", default="",
                    help="other pair's per-slice JSON for kind transitions")
    args = ap.parse_args()

    rows = json.loads(Path(args.per_slice).read_text())
    cases = json.loads(Path(args.cases).read_text())["cases"]
    hd = [r for r in rows if r.get("kind") == "hdiff13" and "safe" in r]
    safe = [r for r in hd if r["safe"]]
    unsafe = [r for r in hd if not r["safe"]]
    lit = [r for r in rows if r.get("kind") == "literal"]
    tot_plan = sum(r["planned_size"] for r in hd)
    tot_slice = sum(r["slice_length"] for r in hd)
    all_plan = sum(c["planned_size"] for c in cases)

    def retained(cond):
        sub = [r for r in hd if cond(r)]
        return dict(
            files=len(sub),
            file_fraction=len(sub) / len(hd) if hd else None,
            planned_bytes=sum(r["planned_size"] for r in sub),
            planned_fraction=(sum(r["planned_size"] for r in sub) / tot_plan
                              if tot_plan else None),
            slice_bytes=sum(r["slice_length"] for r in sub),
            slice_fraction=(sum(r["slice_length"] for r in sub) / tot_slice
                            if tot_slice else None),
            journal_cohort_bytes=sum(r["threatened_bytes"] for r in sub))

    journal_fit = {}
    for label, cond in [
            ("eq0", lambda r: r["threatened_bytes"] == 0),
            ("le_1mib", lambda r: r["threatened_bytes"] <= MiB),
            ("le_8mib", lambda r: r["threatened_bytes"] <= 8 * MiB),
            ("le_64mib", lambda r: r["threatened_bytes"] <= 64 * MiB),
            ("le_128mib", lambda r: r["threatened_bytes"] <= 128 * MiB),
            ("le_256mib", lambda r: r["threatened_bytes"] <= 256 * MiB),
            ("le_1pct", lambda r: r["threatened_bytes"] <= 0.01 * r["planned_size"]),
            ("le_5pct", lambda r: r["threatened_bytes"] <= 0.05 * r["planned_size"])]:
        journal_fit[label] = retained(cond)

    caps = {}
    for cap in (0, MiB, 8 * MiB, 64 * MiB, 128 * MiB, 256 * MiB):
        caps[f"{cap // MiB}MiB" if cap else "0"] = retained(
            lambda r, c=cap: r["threatened_bytes"] <= c)
    caps["uncapped"] = retained(lambda r: True)

    def buckets(vals, edges):
        out = []
        for lo, hi, label in edges:
            n = sum(1 for v in vals if lo <= v <= hi)
            out.append(dict(bucket=label, files=n,
                            fraction=n / len(vals) if vals else None))
        return out

    tb_edges = [(1, 1023, "1B-1KiB"), (1024, MiB - 1, "1KiB-1MiB"),
                (MiB, 8 * MiB - 1, "1-8MiB"), (8 * MiB, 64 * MiB - 1, "8-64MiB"),
                (64 * MiB, 128 * MiB - 1, "64-128MiB"),
                (128 * MiB, 256 * MiB - 1, "128-256MiB"),
                (256 * MiB, 1 << 62, ">=256MiB")]
    fu = Counter(r["first_unsafe"] for r in unsafe)
    first_unsafe_buckets = [
        dict(bucket=label,
             files=sum(v for k, v in fu.items() if lo <= k <= hi),
             fraction=sum(v for k, v in fu.items() if lo <= k <= hi) / len(unsafe)
             if unsafe else None)
        for lo, hi, label in [(0, 0, "0"), (1, 1, "1"), (2, 5, "2-5"),
                              (6, 10, "6-10"), (11, 20, "11-20"),
                              (21, 100, "21-100"), (101, 1 << 30, ">100")]]

    exts = sorted({ext_of(r["target_file"]) for r in hd},
                  key=lambda e: -sum(1 for r in hd if ext_of(r["target_file"]) == e))
    by_planned = bucket_stats([
        (f"{lo // MiB}-{hi // MiB}MiB" if hi < (1 << 60) else f">={lo // MiB}MiB",
         [r for r in hd if lo <= r["planned_size"] < hi])
        for lo, hi in [(0, MiB), (MiB, 10 * MiB), (10 * MiB, 50 * MiB),
                       (50 * MiB, 1 << 62)]])
    by_slice = bucket_stats([
        (label, [r for r in hd if lo <= r["slice_length"] < hi])
        for lo, hi, label in [(0, 1024, "<1KiB"), (1024, 100 * 1024, "1KiB-100KiB"),
                              (100 * 1024, MiB, "100KiB-1MiB"),
                              (MiB, 10 * MiB, "1-10MiB"),
                              (10 * MiB, 1 << 62, ">=10MiB")]])
    by_ext = bucket_stats([
        (e, [r for r in hd if ext_of(r["target_file"]) == e]) for e in exts])

    def cohort(cap):
        sub = [r for r in hd if r["threatened_bytes"] > cap]
        return dict(
            files=len(sub),
            planned_bytes=sum(r["planned_size"] for r in sub),
            slice_bytes=sum(r["slice_length"] for r in sub),
            max_threatened_bytes=max((r["threatened_bytes"] for r in sub), default=0),
            max_planned_bytes=max((r["planned_size"] for r in sub), default=0),
            extensions=dict(Counter(ext_of(r["target_file"]) for r in sub)))

    result = dict(
        per_slice=str(args.per_slice), cases=str(args.cases),
        case_count=len(rows),
        kinds=dict(Counter(r.get("kind") for r in rows)),
        verdicts=dict(Counter(str(r.get("verdict")) for r in rows)),
        hdiff13=dict(
            total=len(hd), safe_files=len(safe), unsafe_files=len(unsafe),
            safe_file_fraction=len(safe) / len(hd) if hd else None,
            planned_bytes=tot_plan,
            safe_planned_bytes=sum(r["planned_size"] for r in safe),
            safe_planned_fraction=(sum(r["planned_size"] for r in safe) / tot_plan
                                   if tot_plan else None),
            slice_bytes=tot_slice,
            safe_slice_bytes=sum(r["slice_length"] for r in safe),
            safe_slice_fraction=(sum(r["slice_length"] for r in safe) / tot_slice
                                 if tot_slice else None),
            same_file_source_total=sum(1 for r in hd if r["same_file_source"]),
            same_file_source_safe=sum(1 for r in safe if r["same_file_source"]),
            rename_source_cases=sum(
                1 for c in cases
                if c["original_file_name"] and c["original_file_name"] != c["target_file"])),
        literals=dict(
            files=len(lit),
            planned_bytes=sum(r["planned_size"] for r in lit),
            slice_bytes=sum(r["slice_length"] for r in lit),
            slice_eq_planned_all=all(r["slice_length"] == r["planned_size"] for r in lit),
            planned_fraction_of_all=(sum(r["planned_size"] for r in lit) / all_plan
                                     if all_plan else None)),
        all_cases_planned_bytes=all_plan,
        compress_types=dict(Counter(str(r.get("compress_type"))
                                     for r in rows if r.get("kind") == "hdiff13")),
        sections_compressed_any=sum(
            1 for r in rows if r.get("sections") and any(c for _u, c in r["sections"])),
        header_size_mismatches=dict(
            old_vs_manifest=sum(1 for r in hd if r.get("old_size") != r["original_file_size"]),
            new_vs_planned=sum(1 for r in hd if r.get("new_size") != r["planned_size"])),
        structural_totals=dict(
            zero_covers=sum(r.get("zero_covers", 0) for r in hd),
            backward_deltas=sum(r.get("backward_deltas", 0) for r in hd),
            copy_length_traps=sum(r.get("copy_length_traps", 0) for r in hd),
            covers_at_old_end=sum(r.get("covers_at_old_end", 0) for r in hd),
            literals_disagree=sum(1 for r in hd if not r.get("literals_agree", True)),
            tail_literals_bytes=sum(r.get("tail_literals", 0) for r in hd),
            unsafe_covers=sum(r.get("unsafe_covers", 0) for r in unsafe),
            cover_count_total=sum(r.get("cover_count", 0) for r in hd)),
        deficit_unsafe=dist_stats([r["max_deficit"] for r in unsafe]),
        threatened_unsafe=dist_stats([r["threatened_bytes"] for r in unsafe]),
        threatened_fraction_unsafe=dist_stats(
            [r["threatened_bytes"] / r["planned_size"] for r in unsafe if r["planned_size"]]),
        journal_all=dist_stats([r["threatened_bytes"] for r in hd]),
        deficit_buckets=buckets([r["max_deficit"] for r in unsafe], tb_edges),
        threatened_buckets=buckets([r["threatened_bytes"] for r in unsafe], tb_edges),
        first_unsafe=dist_stats(
            [r["first_unsafe"] for r in unsafe if r["first_unsafe"] is not None]),
        first_unsafe_buckets=first_unsafe_buckets,
        cover_count=dist_stats([r["cover_count"] for r in hd]),
        journal_fit=journal_fit,
        caps=caps,
        above64=cohort(64 * MiB),
        above128=cohort(128 * MiB),
        by_planned_size=by_planned,
        by_slice_size=by_slice,
        by_extension=by_ext,
        top_threatened=[
            dict(index=r["index"], target_file=r["target_file"],
                 slice_bytes=r["slice_length"], planned_bytes=r["planned_size"],
                 threatened_bytes=r["threatened_bytes"],
                 threatened_fraction=(r["threatened_bytes"] / r["planned_size"]
                                      if r["planned_size"] else None),
                 max_deficit=r["max_deficit"], cover_count=r["cover_count"],
                 first_unsafe=r["first_unsafe"])
            for r in sorted(unsafe, key=lambda r: -r["threatened_bytes"])[:8]])

    if args.compare:
        other = json.loads(Path(args.compare).read_text())
        def kind_of(r):
            if r.get("kind") == "literal":
                return "literal"
            return "safe" if r.get("safe") else "unsafe"
        mine = {r["target_file"]: r for r in rows}
        theirs = {r["target_file"]: r for r in other}
        both = sorted(set(mine) & set(theirs))
        trans = Counter((kind_of(theirs[t]), kind_of(mine[t])) for t in both)
        result["compare"] = dict(
            other_per_slice=str(args.compare),
            overlap_files=len(both),
            only_in_this=len(mine) - len(both),
            only_in_other=len(theirs) - len(both),
            transitions={f"{a}->{b}": n for (a, b), n in sorted(trans.items())})

    out = Path(args.out)
    out.write_text(json.dumps(result, indent=1))
    h = result["hdiff13"]
    print(f"hd={h['total']} safe={h['safe_files']} ({h['safe_file_fraction']:.4%}) "
          f"safe_slice_frac={h['safe_slice_fraction']:.4%} lit={len(lit)}")
    for label in ("le_64mib", "le_128mib", "le_256mib"):
        jf = journal_fit[label]
        print(f"journal {label}: files {jf['file_fraction']:.4%} "
              f"slice retained {jf['slice_fraction']:.4%}")
    print(f"above64: {result['above64']['files']} files "
          f"ext={result['above64']['extensions']}")
    print(f"[done] wrote {out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
