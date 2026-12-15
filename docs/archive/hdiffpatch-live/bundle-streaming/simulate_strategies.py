#!/usr/bin/env python3
"""Offline bundle-streaming strategy calculator (see RESULTS.md).

Reads a fetch_cases.py cases.json plus its cached slice heads from the
workdir (default E:\\Symlinks\\Temp\\opencode\\hdiffpatch-live) and emits
bundle-streaming-stats.json. No network access.

Population: every case/bundle in cases.json (primary run:
hk4e_global, game manifest, from_tag 7.2.0 -> pre_download to_tag).
Wire/request simulations assume the happy path with *every* case
attempted (all bundles worthy under A, all slices under B1) — an
upper-bound population simulation; the real girpr worthy subset is
smaller and depends on chunk estimates not in the manifest.

Models (assumptions are stated, not hidden):
- A: 1 whole-bundle GET per bundle, wire = sum bundle_size.
- B1: 1 slice Range per case, wire = sum slice_length.
- B2 (HDIFF13 slices only; literal/mode-0 slices are whole-slice):
  1 header probe + 1 Range per nonzero section, whole section fetched
  at first demand and held. Three probe accountings:
  (i) actual-header probe (bytes=header_len; unattainable lower bound,
  nobody knows header_len before probing), (ii) 256B probe, tail
  discarded and sections refetched (double-counts overlap), and
  (iii) 256B probe with tail cached/reused (wire = slice_length when
  all sections are fetched; slices <=256B need only the probe).
  Bytes-before-first-output uses the apply pull order: covers first,
  then literals if the first cover has copy_len>0 (RLE is demanded
  after the first literal write in the "min" variant), else RLE
  ctrl+code if the first cover is cover-only, else tail literals.
  The "all-open" variant additionally fetches every nonzero section
  before the apply loop (today's factory opens all sections upfront).
  First-cover fields are parsed from the cached head bytes.
- C (demux spool): section-granularity scheduler — the producer
  delivers wire-order sections atomically (covers, rle_ctrl,
  rle_code, literals); after each delivery the consumer first-demands
  delivered sections in apply demand order and a demanded section
  leaves the spool at once. Peak spool is recorded after each delivery,
  before the drain. Also reported: the wire prefix (covers+rle_ctrl+
  rle_code) that must arrive before any literal byte is available.
- Caps/budgets: plan order = first-appearance order of each bundle in
  cases.json (manifest order proxy). "greedy_stop" stops at the first
  cap-eligible bundle that exceeds the remaining budget; over-cap
  bundles are skipped in both orderings (cap refusal is per-bundle).
  "skip_oversize" skips a bundle that does not fit and continues.
- Lazy retention (DEC-06b): PROXY model, not a measurement. Cases are
  attempted sequentially in plan order; at step i the in-flight window
  is cases [i, i+jobs). A bundle is retained once its first case is in
  the window and until its last case index passes. Variants: manifest
  order and bundle-grouped order (cases sorted by bundle first
  appearance), with no cap and with 256/512 MiB per-bundle caps.
"""
import argparse
import json
import sys
from collections import Counter, defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from common import (DEFAULT_WORKDIR, MAGIC, Reader, dist_stats,
                    parse_header)

MIB = 1048576
SECTION_NAMES = ["covers", "rle_ctrl", "rle_code", "new_data_literals"]
CAPS_MIB = [32, 64, 128, 256, 512]
BUDGETS_MIB = [128, 256, 512, 1024, 2048]


def frac(num, den):
    return (num / den) if den else 0.0


def ratio_dist(vals):
    return dist_stats([round(v, 6) for v in vals]) if vals else dict(count=0)


def union_len(ranges):
    ranges = sorted(ranges)
    total = 0
    cur_s = cur_e = None
    for s, e in ranges:
        if cur_s is None or s > cur_e:
            if cur_s is not None:
                total += cur_e - cur_s
            cur_s, cur_e = s, e
        else:
            cur_e = max(cur_e, e)
    if cur_s is not None:
        total += cur_e - cur_s
    return total


def first_cover(head, header):
    """(category, record_len) from head bytes; category in
    copy_first / cover_first / no_covers / unknown."""
    if header["cover_count"] == 0 or header["sections"][0][0] == 0:
        return "no_covers", 0
    try:
        r = Reader(head[header["header_len"]:])
        r.signed()
        copy_len = r.plain()
        cover_len = r.plain()
        return ("copy_first" if copy_len > 0 else "cover_first"), r.pos
    except Exception:
        return "unknown", 0


def c_peak(sizes, demand_order):
    """Section-demand scheduler peak spool (see module docstring)."""
    delivered = set()
    buf = 0
    peak = 0
    ptr = 0
    for wire_idx in range(4):
        delivered.add(wire_idx)
        buf += sizes[wire_idx]
        peak = max(peak, buf)
        while ptr < len(demand_order) and demand_order[ptr] in delivered:
            buf -= sizes[demand_order[ptr]]
            ptr += 1
    return peak


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--workdir", default=str(DEFAULT_WORKDIR))
    ap.add_argument("--cases", default="")
    ap.add_argument("--sensitivity-cases", default="",
                    help="optional all-manifests cases.json (manifests-only "
                         "enumeration); default <workdir>/cases-allmanifests.json "
                         "if it exists, pass 'none' to skip")
    ap.add_argument("--out", default="")
    args = ap.parse_args()

    work = Path(args.workdir)
    cases_path = Path(args.cases) if args.cases else work / "cases.json"
    doc = json.loads(cases_path.read_text())
    cases = doc["cases"]
    bundles_list = {b["bundle_id"]: b for b in doc["bundles"]}

    # ---- per-case head classification (offline, cached heads) ----
    kinds = Counter()
    header_lens, cover_counts = [], []
    section_sizes = [[] for _ in range(4)]
    zero_sections = [0, 0, 0, 0]
    raw_count = unsupported_count = 0
    compress_types = Counter()
    sum_ok = 0
    first_categories = Counter()
    per_case = []  # enriched records for strategy sims
    for i, c in enumerate(cases):
        head_path = work / c["head_file"] if c.get("head_file") else None
        data = head_path.read_bytes() if head_path and head_path.is_file() else b""
        rec = dict(index=i, bundle_id=c["bundle_id"],
                   slice_length=c["slice_length"],
                   planned_size=c["planned_size"], kind=None,
                   header=None, first_cat=None, first_rec_len=0,
                   header_len=0, sections=[0, 0, 0, 0])
        if not data:
            kinds["no-head"] += 1
            rec["kind"] = "no-head"
        elif data[:8] != MAGIC:
            kinds["literal"] += 1
            rec["kind"] = "literal"
        else:
            try:
                h = parse_header(data)
            except Exception as e:
                kinds[f"bad-header:{e}"] += 1
                rec["kind"] = "bad-header"
            else:
                kinds["hdiff13"] += 1
                rec["kind"] = "hdiff13"
                rec["header"] = h
                rec["header_len"] = h["header_len"]
                secs = []
                for s in range(4):
                    unc, comp = h["sections"][s]
                    secs.append(unc)
                    section_sizes[s].append(unc)
                    if unc == 0:
                        zero_sections[s] += 1
                rec["sections"] = secs
                header_lens.append(h["header_len"])
                cover_counts.append(h["cover_count"])
                compress_types[h["compress_type"]] += 1
                if not h["compress_type"] and all(cp == 0 for _u, cp in h["sections"]):
                    raw_count += 1
                else:
                    unsupported_count += 1
                if h["header_len"] + sum(secs) == c["slice_length"]:
                    sum_ok += 1
                cat, rec_len = first_cover(data, h)
                rec["first_cat"] = cat
                rec["first_rec_len"] = rec_len
                first_categories[cat] += 1
        per_case.append(rec)

    hdiff = [r for r in per_case if r["kind"] == "hdiff13"]
    literals = [r for r in per_case if r["kind"] == "literal"]
    total_slice = sum(c["slice_length"] for c in cases)
    total_planned = sum(c["planned_size"] for c in cases)
    total_bundle = sum(b["bundle_size"] for b in per_bundle_values(doc, cases))

    # ---- distributions ----
    def d_hdiff(pred):
        return dist_stats([r["slice_length"] for r in hdiff if pred(r)])

    distributions = dict(
        bundle_size=dist_stats([b["bundle_size"] for b in per_bundle_values(doc, cases)]),
        files_per_bundle=dist_stats(
            [len(v) for v in group_cases(cases).values()]),
        slice_length_all=dist_stats([c["slice_length"] for c in cases]),
        slice_length_hdiff13=dist_stats([r["slice_length"] for r in hdiff]),
        slice_length_literal_mode0=dist_stats([r["slice_length"] for r in literals]),
        planned_size_all=dist_stats([c["planned_size"] for c in cases]),
        planned_size_hdiff13=dist_stats(
            [cases[r["index"]]["planned_size"] for r in hdiff]),
        planned_size_literal_mode0=dist_stats(
            [cases[r["index"]]["planned_size"] for r in literals]),
        header_len_hdiff13=dist_stats(header_lens),
        cover_count_hdiff13=dist_stats(cover_counts),
        slice_le_256B_count=sum(1 for c in cases if c["slice_length"] <= 256),
        slice_le_4096B_count=sum(1 for c in cases if c["slice_length"] <= 4096),
        **{f"section_{s}_{SECTION_NAMES[s]}_hdiff13": dist_stats(section_sizes[s])
           for s in range(4)},
    )

    # ---- tiling + bundle identity (DEC-11 poison rate) ----
    by_bundle = group_cases(cases)
    tiling_exact = 0
    gap_bundles = overlap_bundles = trailing_bad = 0
    identity_agree = 0
    url_disagree = 0
    for bid, cs in by_bundle.items():
        spans = sorted((x["slice_offset"], x["slice_offset"] + x["slice_length"])
                       for x in cs)
        cur = 0
        gap = over = 0
        for a, b in spans:
            if a > cur:
                gap += a - cur
            if a < cur:
                over += cur - a
            cur = max(cur, b)
        declared = bundles_list[bid]["bundle_size"]
        if gap == 0 and over == 0 and cur == declared and spans[0][0] == 0:
            tiling_exact += 1
        if gap:
            gap_bundles += 1
        if over:
            overlap_bundles += 1
        if cur != declared:
            trailing_bad += 1
        if len({x["bundle_size"] for x in cs}) == 1 and \
                len({x["bundle_md5"].lower() for x in cs}) == 1:
            identity_agree += 1
        if len({x["bundle_url"] for x in cs}) > 1:
            url_disagree += 1
    n_bundles = len(by_bundle)

    # ---- wire + requests: A / B1 / B2 / C ----
    n_hdiff, n_lit = len(hdiff), len(literals)
    # B2 per-hdiff computation
    b2 = dict(req_probe_actual=0, bytes_probe_actual=0,
              req_probe_256=0, bytes_probe_256=0,
              req_sections=0, bytes_sections=0,
              duplicate_probe_bytes=0,
              ttfb_min_discard_256=[], ttfb_min_cache_256=[],
              ttfb_min_actual=[], ttfb_allopen_discard_256=[],
              ttfb_req_before_first_min=[],
              c_peak=[], c_prefix_before_literals=[],
              c_peak_eq_slice_minus_header=0,
              by_first_cat=defaultdict(
                  lambda: dict(ttfb_actual=[], slices=[], peaks=[])))
    for r in hdiff:
        secs = r["sections"]
        hl = r["header_len"]
        sl = r["slice_length"]
        starts = []
        pos = hl
        for s in secs:
            starts.append(pos)
            pos += s
        probe256 = min(256, sl)
        nz = [s for s in range(4) if secs[s] > 0]
        b2["req_probe_actual"] += 1
        b2["bytes_probe_actual"] += hl
        b2["req_probe_256"] += 1
        b2["bytes_probe_256"] += probe256
        b2["req_sections"] += len(nz)
        b2["bytes_sections"] += sum(secs)
        b2["duplicate_probe_bytes"] += max(0, probe256 - hl)
        # first-output needed sections (min variant)
        if r["first_cat"] == "copy_first":
            needed_min = [0, 3]
            demand = [0, 3, 1, 2]
        elif r["first_cat"] == "cover_first":
            needed_min = [0, 1, 2]
            demand = [0, 1, 2, 3]
        elif r["first_cat"] == "no_covers":
            needed_min = [3]
            demand = [3, 1, 2, 0]
        else:
            needed_min = [0, 1, 2, 3]
            demand = [0, 1, 2, 3]
        needed_min = [s for s in needed_min if secs[s] > 0]
        needed_all = list(nz)
        rng_min = [(starts[s], starts[s] + secs[s]) for s in needed_min]
        rng_all = [(starts[s], starts[s] + secs[s]) for s in needed_all]
        sum_min = sum(secs[s] for s in needed_min)
        sum_all = sum(secs[s] for s in needed_all)
        b2["ttfb_min_discard_256"].append(probe256 + sum_min)
        b2["ttfb_min_cache_256"].append(
            union_len([(0, probe256)] + rng_min))
        b2["ttfb_min_actual"].append(hl + sum_min)
        b2["ttfb_allopen_discard_256"].append(probe256 + sum_all)
        b2["ttfb_req_before_first_min"].append(
            1 + len(needed_min))
        peak = c_peak(secs, demand)
        b2["c_peak"].append(peak)
        cat_rec = b2["by_first_cat"][r["first_cat"] or "unknown"]
        cat_rec["ttfb_actual"].append(hl + sum_min)
        cat_rec["slices"].append(sl)
        cat_rec["peaks"].append(peak)
        b2["c_prefix_before_literals"].append(secs[0] + secs[1] + secs[2])
        if peak == sl - hl:
            b2["c_peak_eq_slice_minus_header"] += 1

    def ttfb_block(vals):
        ratios = []
        for r, v in zip(hdiff, vals):
            ratios.append(v / r["slice_length"] if r["slice_length"] else 0.0)
        return dict(bytes_before_first_output=dist_stats(vals),
                    share_of_slice=ratio_dist(ratios))

    b2_hdiff_requests_std = b2["req_probe_256"] + b2["req_sections"]
    b2_hdiff_wire_discard256 = b2["bytes_probe_256"] + b2["bytes_sections"]
    b2_hdiff_wire_actualprobe = b2["bytes_probe_actual"] + b2["bytes_sections"]
    # cache-tail: each hdiff slice fetched exactly once = slice_length,
    # except slices <=256B are fully covered by the single probe.
    b2_hdiff_wire_cache256 = sum(r["slice_length"] for r in hdiff)
    b2_hdiff_req_cache256 = sum(
        1 if r["slice_length"] <= 256
        else 1 + sum(1 for s in r["sections"] if s > 0) for r in hdiff)
    lit_bytes = sum(r["slice_length"] for r in literals)

    strategies = dict(
        happy_path_assumption=("every case attempted; A fetches every "
                               "bundle, B1/B2/C fetch every slice"),
        A_whole_bundle=dict(
            requests=n_bundles,
            wire_bytes=total_bundle,
            requests_per_bundle=1),
        B1_slice_range=dict(
            requests=len(cases),
            wire_bytes=total_slice,
            wire_delta_vs_A_bytes=total_slice - total_bundle,
            request_delta_vs_A=n_bundles and len(cases) - n_bundles),
        B2_section_range=dict(
            applies_to="hdiff13 only; mode-0 literals are whole-slice",
            hdiff13_count=n_hdiff,
            literal_count=n_lit,
            probe_actual_header=dict(
                requests_hdiff13=n_hdiff + b2["req_sections"],
                wire_bytes_hdiff13=b2_hdiff_wire_actualprobe,
                probe_bytes_total=b2["bytes_probe_actual"],
                note="lower bound: header_len unknown before probing"),
            probe_256_discard_tail=dict(
                requests_hdiff13=b2_hdiff_requests_std,
                wire_bytes_hdiff13=b2_hdiff_wire_discard256,
                probe_bytes_total=b2["bytes_probe_256"],
                duplicate_probe_bytes_total=b2["duplicate_probe_bytes"],
                note="probe bytes beyond header discarded; sections refetched"),
            probe_256_cache_tail=dict(
                requests_hdiff13=b2_hdiff_req_cache256,
                wire_bytes_hdiff13=b2_hdiff_wire_cache256,
                note="probe tail reused as section prefix; slices <=256B "
                     "need the probe only"),
            section_requests_hdiff13=b2["req_sections"],
            section_bytes_hdiff13=b2["bytes_sections"],
            requests_per_hdiff13_file=dist_stats(
                [1 + sum(1 for s in r["sections"] if s > 0) for r in hdiff]),
            total_all_cases=dict(
                requests_probe256_discard=b2_hdiff_requests_std + n_lit,
                wire_probe256_discard=b2_hdiff_wire_discard256 + lit_bytes,
                requests_actual_header=n_hdiff + b2["req_sections"] + n_lit,
                wire_actual_header=b2_hdiff_wire_actualprobe + lit_bytes,
                requests_probe256_cache=b2_hdiff_req_cache256 + n_lit,
                wire_probe256_cache=b2_hdiff_wire_cache256 + lit_bytes),
            first_cover_categories=dict(first_categories),
            first_cover_category_breakdown={
                cat: dict(
                    count=len(rec["slices"]),
                    bytes_before_first_actual_probe=dist_stats(
                        rec["ttfb_actual"]),
                    share_of_slice=ratio_dist(
                        [t / s if s else 0.0
                         for t, s in zip(rec["ttfb_actual"],
                                         rec["slices"])]),
                    slice_bytes_sum=sum(rec["slices"]),
                    c_peak_sum=sum(rec["peaks"]))
                for cat, rec in sorted(b2["by_first_cat"].items())},
            bytes_before_first_output=dict(
                min_actual_header_probe=ttfb_block(b2["ttfb_min_actual"]),
                min_256_discard=ttfb_block(b2["ttfb_min_discard_256"]),
                min_256_cache_tail=ttfb_block(b2["ttfb_min_cache_256"]),
                all_sections_open_256_discard=ttfb_block(
                    b2["ttfb_allopen_discard_256"]),
                requests_before_first_min_demand=dist_stats(
                    b2["ttfb_req_before_first_min"]),
                model=("probe, then whole sections at first demand in "
                       "apply order (covers first; literals before RLE iff "
                       "first cover copy_len>0; tail literals if no covers); "
                       "all-open variant fetches every nonzero section first"))),
        C_demux_spool=dict(
            applies_to="hdiff13 only; mode-0 literals bypass sections",
            model=("producer delivers wire-order sections atomically; "
                   "consumer first-demands sections in apply demand order, "
                   "a demanded section leaves the spool at once; peak is "
                   "recorded after each delivery before the drain. "
                   "Byte-wise consumption would peak between this value and "
                   "slice_length-header_len."),
            peak_spool_bytes=dist_stats(b2["c_peak"]),
            peak_share_of_slice=ratio_dist(
                [p / r["slice_length"] if r["slice_length"] else 0.0
                 for p, r in zip(b2["c_peak"], hdiff)]),
            peak_is_slice_minus_header_count=b2["c_peak_eq_slice_minus_header"],
            wire_prefix_before_literals_bytes=dist_stats(
                b2["c_prefix_before_literals"]),
            wire_prefix_model=("covers+rle_ctrl+rle_code bytes that must "
                               "arrive before the first literal byte is "
                               "available (wire order)")))

    # ---- caps / budgets ----
    bundle_order = []
    seen = set()
    for c in cases:
        if c["bundle_id"] not in seen:
            seen.add(c["bundle_id"])
            bundle_order.append(c["bundle_id"])
    bundle_rec = {}
    for bid in bundle_order:
        cs = by_bundle[bid]
        bundle_rec[bid] = dict(
            bundle_id=bid, size=bundles_list[bid]["bundle_size"],
            files=len(cs), planned=sum(x["planned_size"] for x in cs),
            slice_bytes=sum(x["slice_length"] for x in cs))

    def cover_A(cap_bytes, budget_bytes, ordering):
        covered, retained = [], 0
        for bid in bundle_order:
            b = bundle_rec[bid]
            if cap_bytes is not None and b["size"] > cap_bytes:
                continue
            if budget_bytes is not None and b["size"] > budget_bytes - retained:
                if ordering == "greedy_stop":
                    break
                continue
            covered.append(bid)
            retained += b["size"]
        return dict(
            bundles=len(covered),
            bundle_fraction=frac(len(covered), n_bundles),
            files=sum(bundle_rec[x]["files"] for x in covered),
            file_fraction=frac(sum(bundle_rec[x]["files"] for x in covered),
                               len(cases)),
            wire_bytes=sum(bundle_rec[x]["size"] for x in covered),
            wire_fraction=frac(sum(bundle_rec[x]["size"] for x in covered),
                               total_bundle),
            planned_bytes=sum(bundle_rec[x]["planned"] for x in covered),
            planned_fraction=frac(
                sum(bundle_rec[x]["planned"] for x in covered), total_planned),
            retained_bytes=retained)

    cap_entries = [(f"{m}MiB", m * MIB) for m in CAPS_MIB]
    cap_entries.append(("none", None))
    bdist = distributions["bundle_size"]
    for q in ("p50", "p90", "p99"):
        cap_entries.append((f"quantile_{q}", bdist[q]))
    budget_entries = [(f"{m}MiB", m * MIB) for m in BUDGETS_MIB]
    budget_entries.append(("none", None))

    a_cap_only = {}
    for label, cap in cap_entries:
        a_cap_only[label] = dict(cap_bytes=cap, **cover_A(cap, None, "skip_oversize"))

    a_matrix = {}
    for ordering in ("skip_oversize", "greedy_stop"):
        a_matrix[ordering] = {}
        for clabel, cap in cap_entries:
            row = {}
            for blabel, budget in budget_entries:
                row[blabel] = cover_A(cap, budget, ordering)
            a_matrix[ordering][clabel] = row

    # B1 slice caps + budgets (plan order = case order)
    def cover_B1_fast(slice_cap, budget, ordering):
        covered_idx = []
        retained = 0
        for i, c in enumerate(cases):
            if slice_cap is not None and c["slice_length"] > slice_cap:
                continue
            if budget is not None and c["slice_length"] > budget - retained:
                if ordering == "greedy_stop":
                    break
                continue
            covered_idx.append(i)
            retained += c["slice_length"]
        cov = set(covered_idx)
        bids = {cases[i]["bundle_id"] for i in covered_idx}
        full = 0
        for bid, cs in by_bundle.items():
            idxs = [x["_idx"] for x in cs]
            if all(i in cov for i in idxs):
                full += 1
        sel = [cases[i] for i in covered_idx]
        return dict(
            slices=len(sel), slice_fraction=frac(len(sel), len(cases)),
            planned_bytes=sum(x["planned_size"] for x in sel),
            planned_fraction=frac(sum(x["planned_size"] for x in sel),
                                   total_planned),
            wire_bytes=sum(x["slice_length"] for x in sel),
            wire_fraction=frac(sum(x["slice_length"] for x in sel),
                               total_slice),
            bundles_with_covered_slice=len(bids),
            bundles_fully_covered=full, retained_bytes=retained)

    for i, c in enumerate(cases):
        c["_idx"] = i
    b1_cap_only = {}
    for mib in CAPS_MIB:
        b1_cap_only[f"{mib}MiB"] = dict(
            cap_bytes=mib * MIB,
            **cover_B1_fast(mib * MIB, None, "skip_oversize"))
    b1_cap_only["none"] = dict(cap_bytes=None, **cover_B1_fast(None, None, "skip_oversize"))
    b1_budget = {}
    for ordering in ("skip_oversize", "greedy_stop"):
        b1_budget[ordering] = {}
        for mib in BUDGETS_MIB:
            b1_budget[ordering][f"{mib}MiB_no_slice_cap"] = cover_B1_fast(
                None, mib * MIB, ordering)
            b1_budget[ordering][f"{mib}MiB_with_256MiB_slice_cap"] = cover_B1_fast(
                256 * MIB, mib * MIB, ordering)

    # DEC-08 salvage: bundles over the A cap, slices under a slice cap
    salvage = {}
    bundle_sizes_sorted = sorted(
        (b["size"] for b in bundle_rec.values()), reverse=True)
    for cap_mib in (256, 128):
        over = [bid for bid in bundle_order
                if bundle_rec[bid]["size"] > cap_mib * MIB]
        entry = dict(over_cap_bundles=len(over),
                     over_cap_wire_bytes=sum(bundle_rec[x]["size"] for x in over))
        for scap_mib in CAPS_MIB:
            sel = [x for bid in over for x in by_bundle[bid]
                   if x["slice_length"] <= scap_mib * MIB]
            entry[f"slice_cap_{scap_mib}MiB"] = dict(
                slices=len(sel),
                planned_bytes=sum(x["planned_size"] for x in sel),
                wire_bytes=sum(x["slice_length"] for x in sel),
                bundles_with_any_salvageable_slice=len(
                    {x["bundle_id"] for x in sel}))
        salvage[f"A_cap_{cap_mib}MiB"] = entry

    # ---- lazy-retention proxy (DEC-06b) ----
    def lazy_sim(order_bundle_ids, cap_bytes, jobs):
        first, last = {}, {}
        for i, bid in enumerate(order_bundle_ids):
            first.setdefault(bid, i)
            last[bid] = i
        eligible = {bid for bid in order_bundle_ids
                    if cap_bytes is None or bundle_rec[bid]["size"] <= cap_bytes}
        steps = []
        for i in range(len(order_bundle_ids)):
            window_end = min(len(order_bundle_ids), i + jobs)
            retained = sum(bundle_rec[bid]["size"] for bid in eligible
                           if first[bid] < window_end and last[bid] >= i)
            nret = sum(1 for bid in eligible
                       if first[bid] < window_end and last[bid] >= i)
            steps.append((retained, nret))
        vals = [s[0] for s in steps]
        out = dict(peak_bytes=max(vals) if vals else 0,
                   peak_bundles=max((s[1] for s in steps), default=0),
                   retained_bytes_dist=dist_stats(vals),
                   mean_retained_bytes=(sum(vals) / len(vals)) if vals else 0)
        for mib in BUDGETS_MIB:
            out[f"steps_over_{mib}MiB"] = sum(
                1 for v in vals if v > mib * MIB)
        return out

    manifest_seq = [c["bundle_id"] for c in cases]
    grouped_seq = [c["bundle_id"] for c in sorted(
        cases, key=lambda c: (bundle_order.index(c["bundle_id"]), c["_idx"]))]
    lazy = {}
    for order_name, seq in (("manifest_order", manifest_seq),
                            ("bundle_grouped_order", grouped_seq)):
        lazy[order_name] = {}
        for cap_label, cap in (("none", None), ("256MiB", 256 * MIB),
                               ("512MiB", 512 * MIB)):
            lazy[order_name][cap_label] = {
                f"jobs_{j}": lazy_sim(seq, cap, j) for j in (1, 4, 8)}

    caps_out = dict(
        plan_order_note=("bundles in first-appearance (manifest) order; "
                         "greedy_stop halts at the first cap-eligible bundle "
                         "exceeding the remaining budget"),
        A_prefetch_all=dict(
            cap_only_no_budget=a_cap_only,
            matrix={o: a_matrix[o] for o in a_matrix}),
        B1_slice_range=dict(
            slice_cap_only_no_budget=b1_cap_only,
            budget_sims=b1_budget),
        DEC08_salvage_for_over_cap_bundles=salvage,
        lazy_retention_proxy=dict(
            model=("PROXY not measurement: sequential attempts in the stated "
                   "order; at step i cases [i,i+jobs) are in flight; a bundle "
                   "is retained from its first in-flight case until its last "
                   "case passes; over-cap bundles (256MiB variant) are never "
                   "retained. All bundles assumed fetched."),
            results=lazy),
        largest_bundles_bytes=bundle_sizes_sorted[:10],
        bundle_size_quantiles=bdist)

    # ---- sensitivity: other manifestations (manifests only) ----
    sens_path = None
    if args.sensitivity_cases == "none":
        sensitivity = dict(status="disabled")
    else:
        p = Path(args.sensitivity_cases) if args.sensitivity_cases else \
            work / "cases-allmanifests.json"
        if p.is_file():
            sens_path = str(p)
            sdoc = json.loads(p.read_text())
            sbundles = {b["bundle_id"]: b for b in sdoc["bundles"]}
            by_field = defaultdict(list)
            for c in sdoc["cases"]:
                by_field[c["manifest_field"]].append(c)
            fields = {}
            for f, cs in sorted(by_field.items()):
                bids = {x["bundle_id"] for x in cs}
                fields[f] = dict(
                    cases=len(cs), bundles=len(bids),
                    bundle_bytes=sum(sbundles[b]["bundle_size"] for b in bids),
                    slice_bytes=sum(x["slice_length"] for x in cs),
                    planned_bytes=sum(x["planned_size"] for x in cs),
                    bundle_size=dist_stats(
                        [sbundles[b]["bundle_size"] for b in bids]))
            others = [f for f in fields if f != "game"]
            sensitivity = dict(
                status="enumerated_manifests_only_no_head_probe",
                path=sens_path, to_tag=sdoc.get("to_tag"),
                build_id=sdoc.get("build_id"),
                manifests_meta=sdoc.get("manifests"),
                total_cases=len(sdoc["cases"]),
                total_bundles=len(sdoc["bundles"]),
                total_bundle_bytes=sum(b["bundle_size"]
                                        for b in sdoc["bundles"]),
                by_field=fields,
                non_game_combined=dict(
                    cases=sum(fields[f]["cases"] for f in others),
                    bundles=sum(fields[f]["bundles"] for f in others),
                    bundle_bytes=sum(fields[f]["bundle_bytes"] for f in others)))
        else:
            sensitivity = dict(status="absent", expected_path=str(p))

    out = dict(
        meta=dict(
            population=("all from_tag==7.2.0 cases in the game manifest of "
                        "the 7.3.0 predownload build; build_id/to_tag from "
                        "cases.json"),
            region=doc.get("region"), from_tag=doc.get("from_tag"),
            to_tag=doc.get("to_tag"), build_id=doc.get("build_id"),
            patch_id=doc.get("patch_id"), diff_tags=doc.get("diff_tags"),
            manifests=doc.get("manifests"),
            cases_path=str(cases_path), workdir=str(work),
            case_count=len(cases), bundle_count=n_bundles,
            percentile_definition=("common.dist_stats floor index "
                                   "int(q*n) capped"),
            head_http_recorded=dict(Counter(
                str(c.get("head_http")) for c in cases)),
            fetch_stats_recorded=doc.get("fetch_stats"),
            selection_recorded=doc.get("selection"),
            fetched_at_recorded=doc.get("fetched_at")),
        distributions=distributions,
        kinds=dict(
            counts=dict(kinds),
            hdiff13=dict(
                count=n_hdiff,
                slice_bytes=sum(r["slice_length"] for r in hdiff),
                slice_byte_share=frac(
                    sum(r["slice_length"] for r in hdiff), total_slice),
                planned_bytes=sum(cases[r["index"]]["planned_size"]
                                  for r in hdiff)),
            literal_mode0=dict(
                count=n_lit,
                slice_bytes=lit_bytes,
                slice_byte_share=frac(lit_bytes, total_slice),
                planned_bytes=sum(cases[r["index"]]["planned_size"]
                                  for r in literals),
                slice_eq_planned_count=sum(
                    1 for r in literals
                    if r["slice_length"] ==
                    cases[r["index"]]["planned_size"])),
            raw_count=raw_count, unsupported_count=unsupported_count,
            compress_type_values=dict(compress_types),
            header_plus_sections_eq_slice_count=sum_ok,
            first_cover_categories=dict(first_categories),
            zero_length_section_counts={
                SECTION_NAMES[s]: zero_sections[s] for s in range(4)}),
        tiling_and_identity=dict(
            bundles=n_bundles, tiling_exact=tiling_exact,
            bundles_with_gaps=gap_bundles,
            bundles_with_overlaps=overlap_bundles,
            bundles_with_trailing_mismatch=trailing_bad,
            identity_agree_size_and_md5=identity_agree,
            identity_disagree=n_bundles - identity_agree,
            poison_rate_DEC11=frac(n_bundles - identity_agree, n_bundles),
            bundles_with_multiple_urls=url_disagree),
        range_evidence=dict(
            source=("cases.json head_http/fetch_stats as recorded by the "
                    "fetch run that wrote cases.json (see meta); cached "
                    "heads are recorded as 206 by fetch_cases.py, so a "
                    "refresh run is the empirical measurement"),
            head_http_counts=dict(Counter(
                str(c.get("head_http")) for c in cases)),
            fetch_stats=doc.get("fetch_stats"),
            selection=doc.get("selection")),
        strategies=strategies,
        caps=caps_out,
        sensitivity_other_manifestations=sensitivity)

    out.setdefault("meta", {})["head_http_recorded"] = dict(
        Counter(str(c.get("head_http")) for c in cases))
    for c in cases:
        c.pop("_idx", None)

    out_path = Path(args.out) if args.out else \
        Path(__file__).resolve().parent / "bundle-streaming-stats.json"
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(out, indent=1))
    print(f"cases={len(cases)} bundles={n_bundles} kinds={dict(kinds)}")
    print(f"tiling_exact={tiling_exact}/{n_bundles} "
          f"identity_agree={identity_agree}/{n_bundles}")
    print(f"A wire={total_bundle} req={n_bundles} | "
          f"B1 wire={total_slice} req={len(cases)}")
    print(f"[done] wrote {out_path}")
    return 0


def per_bundle_values(doc, cases):
    seen = {}
    bundles = {b["bundle_id"]: b for b in doc["bundles"]}
    for c in cases:
        seen.setdefault(c["bundle_id"], bundles[c["bundle_id"]])
    return list(seen.values())


def group_cases(cases):
    out = defaultdict(list)
    for c in cases:
        out[c["bundle_id"]].append(c)
    return dict(out)


if __name__ == "__main__":
    raise SystemExit(main())
