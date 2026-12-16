#!/usr/bin/env python3
"""--max-ram-bytes semantics: joint per-file charge measurement.

Question (docs/girpr/TEMP-max-ram-bytes-semantics.md): if patch repair
also charges the --max-ram-bytes pool (today only the chunk in-place
"Staged" tier does), what should a refused/async reservation demote
to? Candidates per file, all measured on the same pristine-update
population:

  * chunk Staged payload   -- sum of uncompressed sizes of bad chunks
    with an intact same-file reuse source (inplace.rs staged_payload).
  * chunk Ordered download -- compressed wire when no source is staged
    and the salvage order (reuse.rs salvage_order_refs, ported here)
    keeps only the live subset.
  * BST slice charge       -- slice_length (B1) / bundle size (A).
  * INP journal charge     -- threatened_bytes (in-place/RESULTS).

Inputs (committed): in-place/inplace-per-slice*.json (slice, planned,
threatened, safe, bundle_id per case, plan order = index).
Inputs (workdir cache, never committed): the parsed chunk manifests
the worthy-fraction runs used, under DEFAULT_WORKDIR:
  7.2->7.3: chunk-manifests/target.json + chunk-manifests/local.json
  7.1->7.2: chunk-manifests/local.json (7.2.0 main) + 7.1.0 cache
  7.1->7.3: chunk-manifests/target.json (same 7.3.0 build) + 7.1.0 cache

Pristine model (identical to worthy_fraction.py): the local install
is exactly the local chunk manifest's tiles, so dest_ok = a local
chunk at the same offset with the same (uncompressed_md5,
uncompressed_size) identity, and every same-file source present in
the local tiles is intact. Gate (a) is recomputed executor-exactly
(est = saturating sum of compressed sizes of chunks whose identity
is absent from the same-file reuse set; worthy iff slice < est);
gate (c) is the manifest-identity proxy validated 100% in
bundle-streaming/RESULTS.md SS11.1. Cross-checks asserted in the
output: recomputed gate-(a) counts and est sums vs the committed
worthy JSONs.

Usage:
  python max_ram_semantics.py            # build per-file + stats
  python max_ram_semantics.py --stats-only   # stats from committed
                                             # per-file JSONs only
Outputs beside this script: max-ram-per-file-<pair>.json (per pair)
and max-ram-stats.json. Python >= 3.11, stdlib only.
"""
import argparse
import bisect
import json
import sys
from collections import Counter, defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
LIVE = HERE.parent
sys.path.insert(0, str(LIVE))
from common import DEFAULT_WORKDIR, dist_stats  # noqa: E402

MIB = 1048576
CAPS_MIB = [0, 1, 8, 16, 64, 128, 256, 512, 1024]

PAIRS = [
    dict(name="7.2-to-7.3", suffix="",
         per_slice=LIVE / "in-place" / "inplace-per-slice.json",
         stats=LIVE / "in-place" / "inplace-stats.json",
         worthy=LIVE / "bundle-streaming" / "worthy-fraction-stats.json",
         target="chunk-manifests/target.json",
         local="chunk-manifests/local.json",
         cases="cases.json"),
    dict(name="7.1-to-7.2", suffix="-7.1-to-7.2",
         per_slice=LIVE / "in-place" / "inplace-per-slice-7.1-to-7.2.json",
         stats=LIVE / "in-place" / "inplace-stats-7.1-to-7.2.json",
         worthy=LIVE / "bundle-streaming" / "worthy-7.1-to-7.2.json",
         target="chunk-manifests/local.json",
         local="chunk-cache-7.1.0/chunk-manifest-7.1.0.json",
         cases="7.1-to-7.2/cases.json"),
    dict(name="7.1-to-7.3", suffix="-7.1-to-7.3",
         per_slice=LIVE / "in-place" / "inplace-per-slice-7.1-to-7.3.json",
         stats=LIVE / "in-place" / "inplace-stats-7.1-to-7.3.json",
         worthy=LIVE / "bundle-streaming" / "worthy-7.1-to-7.3.json",
         target="chunk-manifests/target.json",
         local="chunk-cache-7.1.0/chunk-manifest-7.1.0.json",
         cases="7.1-to-7.3/cases.json"),
]


def clean_rel(p):
    p = p.replace("\\", "/")
    while p.startswith("./"):
        p = p[2:]
    return p


def valid_identity(md5):
    return len(md5) == 32 and all(
        c in "0123456789abcdefABCDEF" for c in md5)


def load_manifest(path):
    d = json.loads(Path(path).read_text())
    files = d["files"]
    if isinstance(files, list):
        files = {clean_rel(f["rel"]): f for f in files}
    else:
        files = {clean_rel(k): v for k, v in files.items()}
    return files, d


def ident(c):
    return (c["uncompressed_md5"].lower(), c["uncompressed_size"])


# --- salvage_order_refs port (src/repair/reuse.rs) -------------------
def _meets(written_starts, written, start, length):
    if length == 0:
        return False
    end = start + length
    i = bisect.bisect_right(written_starts, start) - 1
    if i >= 0 and written[i][1] > start:
        return True
    j = bisect.bisect_left(written_starts, start)
    return j < len(written) and written[j][0] < end


def _insert(written_starts, written, start, end):
    if start >= end:
        return
    lo, hi = start, end
    i = bisect.bisect_right(written_starts, start) - 1
    if i >= 0 and written[i][1] >= start:
        lo = written[i][0]
        hi = max(hi, written[i][1])
        del written[i]
        del written_starts[i]
    j = bisect.bisect_left(written_starts, lo)
    while j < len(written) and written[j][0] <= hi:
        hi = max(hi, written[j][1])
        del written[j]
        del written_starts[j]
    k = bisect.bisect_left(written_starts, lo)
    written.insert(k, [lo, hi])
    written_starts.insert(k, lo)


def survives(chunks, sources, usable, ascending):
    live = [False] * len(chunks)
    starts, written = [], []
    order = range(len(chunks)) if ascending else \
        range(len(chunks) - 1, -1, -1)
    for i in order:
        c = chunks[i]
        o = max(0, c["offset"])
        s = max(0, c["uncompressed_size"])
        r = sources[i]
        if r is not None:
            live[i] = (r + s <= usable
                       and (r >= o if ascending else r <= o)
                       and not _meets(starts, written, r, s))
        _insert(starts, written, o, o + s)
    return live


def salvage(chunks, sources, usable):
    asc = survives(chunks, sources, usable, True)
    desc = survives(chunks, sources, usable, False)
    if sum(desc) <= sum(asc):
        return True, asc
    return False, desc


# --- per-file build ----------------------------------------------------
def build_pair(pair, workdir):
    per_slice = json.loads(Path(pair["per_slice"]).read_text())
    # cases.json (workdir cache) carries original_file_md5, which the
    # committed per-slice JSONs trim; joined by index, asserted equal
    # on (target_file, slice_length, bundle_id).
    cases_doc = json.loads((workdir / pair["cases"]).read_text())
    cases = cases_doc["cases"] if isinstance(cases_doc, dict) else cases_doc
    assert len(cases) == len(per_slice), (len(cases), len(per_slice))
    for c, r in zip(cases, per_slice):
        assert c["target_file"] == r["target_file"] \
            and c["slice_length"] == r["slice_length"] \
            and c["bundle_id"] == r["bundle_id"], r["index"]
        r = {**r, "original_file_md5": c.get("original_file_md5", "")}
        per_slice[r["index"]] = r
    tfiles, tmeta = load_manifest(workdir / pair["target"])
    lfiles, lmeta = load_manifest(workdir / pair["local"])

    bundle_size = Counter()
    for r in per_slice:
        bundle_size[r["bundle_id"]] += r["slice_length"]

    local_by_rel = {}
    for rel, f in lfiles.items():
        first_src = {}
        at_offset = {}
        for c in f["chunks"]:
            if valid_identity(c["uncompressed_md5"]):
                first_src.setdefault(ident(c), c["offset"])
                at_offset[(c["offset"], ident(c))] = True
        local_by_rel[rel] = dict(first_src=first_src, at_offset=at_offset,
                                 size=f["size"], md5=f["md5"])

    checks = dict(cases=len(per_slice), target_missing=0,
                  planned_size_mismatch=0, gate_a=0, worthy=0)
    records = []
    for r in per_slice:
        rel = clean_rel(r["target_file"])
        t = tfiles.get(rel)
        if t is None:
            checks["target_missing"] += 1
            continue
        if t["size"] != r["planned_size"]:
            checks["planned_size_mismatch"] += 1
        loc = local_by_rel.get(rel)
        chunks = t["chunks"]
        bad_idx, bad_chunks, bad_sources = [], [], []
        payload = 0
        est_staged = 0
        for i, c in enumerate(chunks):
            if loc and (c["offset"], ident(c)) in loc["at_offset"] \
                    and valid_identity(c["uncompressed_md5"]):
                continue  # dest_ok
            bad_idx.append(i)
            src = None
            if loc and valid_identity(c["uncompressed_md5"]):
                src = loc["first_src"].get(ident(c))
            if src is not None and src >= 0:
                payload += max(0, c["uncompressed_size"])
            else:
                src = None
                est_staged += max(0, c["compressed_size"])
            bad_chunks.append(c)
            bad_sources.append(src)
        usable = loc["size"] if loc else 0
        _asc, live = salvage(bad_chunks, bad_sources, usable) \
            if bad_chunks else (True, [])
        est_ordered = sum(max(0, c["compressed_size"])
                          for c, lv in zip(bad_chunks, live) if not lv)
        ordered_live_uncomp = sum(max(0, c["uncompressed_size"])
                                  for c, lv in zip(bad_chunks, live) if lv)
        gate_a = max(0, r["slice_length"]) < est_staged
        # gate (c) proxy: local entry at source rel matches declared.
        if r.get("original_file_name"):
            srel, ssize, smd5 = clean_rel(r["original_file_name"]), \
                r["original_file_size"], r.get("original_file_md5", "")
        elif r["original_file_size"] > 0:
            srel, ssize, smd5 = rel, r["original_file_size"], \
                r.get("original_file_md5", "")
        else:
            srel = None
        gate_c = True
        if srel is not None:
            e = lfiles.get(srel)
            gate_c = bool(e and e["size"] == ssize
                          and e["md5"].lower() == (smd5 or "").lower())
        worthy = bool(gate_a and gate_c)
        checks["gate_a"] += gate_a
        checks["worthy"] += worthy
        threatened = r.get("threatened_bytes", 0) or 0
        records.append(dict(
            index=r["index"], rel=rel, kind=r["kind"],
            safe=bool(r.get("safe")), slice_bytes=r["slice_length"],
            planned_bytes=r["planned_size"],
            threatened_bytes=threatened,
            threatened_intervals=r.get("threatened_intervals", 0) or 0,
            bundle_id=r["bundle_id"],
            bundle_bytes=bundle_size[r["bundle_id"]],
            worthy=worthy, gate_a=gate_a, gate_c=gate_c,
            staged_payload_bytes=payload,
            est_chunk_staged_bytes=est_staged,
            est_chunk_ordered_bytes=est_ordered,
            ordered_live_uncomp_bytes=ordered_live_uncomp,
            ordered_live_chunks=sum(live),
            bad_chunks=len(bad_idx), chunks_total=len(chunks),
        ))
    return records, checks, (tmeta, lmeta)


# --- stats ---------------------------------------------------------------
def frac(num, den):
    return round(num / den, 6) if den else 0.0


def coverage(recs, key):
    """Per-file charge <= cap rows (the lazy/transient model)."""
    tot_slice = sum(r["slice_bytes"] for r in recs)
    tot_planned = sum(r["planned_bytes"] for r in recs)
    rows = []
    for cap_mib in CAPS_MIB:
        cap = cap_mib * MIB
        kept = [r for r in recs if r[key] <= cap]
        lost = [r for r in recs if r[key] > cap]
        rows.append(dict(
            cap_mib=cap_mib, key=key,
            files=len(kept), files_frac=frac(len(kept), len(recs)),
            slice_bytes=sum(r["slice_bytes"] for r in kept),
            slice_frac=frac(sum(r["slice_bytes"] for r in kept), tot_slice),
            planned_bytes=sum(r["planned_bytes"] for r in kept),
            planned_frac=frac(sum(r["planned_bytes"] for r in kept),
                              tot_planned),
            lost_est_if_chunk_staged=sum(
                r["est_chunk_staged_bytes"] for r in lost),
            lost_est_if_chunk_ordered=sum(
                r["est_chunk_ordered_bytes"] for r in lost),
        ))
    return rows


def sliding(recs, keys, jobs_list=(1, 4, 8)):
    out = {}
    for key in keys:
        vals = [r[key] for r in recs]
        for j in jobs_list:
            if len(vals) < j:
                continue
            sums = [sum(vals[i:i + j]) for i in range(len(vals) - j + 1)]
            out[f"{key}|win{j}"] = dist_stats(sums)
    return out


def pair_stats(records):
    worthy = [r for r in records if r["worthy"]]
    worthy_h = [r for r in worthy if r["kind"] == "hdiff13"]
    worthy_l = [r for r in worthy if r["kind"] == "literal"]
    sets = dict(all_planned_chunk=records, worthy=worthy,
                worthy_hdiff13=worthy_h, worthy_literal=worthy_l)
    dists = {}
    for sname, recs in sets.items():
        d = {}
        for key in ("slice_bytes", "planned_bytes", "threatened_bytes",
                    "staged_payload_bytes", "est_chunk_staged_bytes",
                    "est_chunk_ordered_bytes", "ordered_live_uncomp_bytes",
                    "bundle_bytes"):
            d[key] = dist_stats([r[key] for r in recs])
        d["slice_plus_threatened"] = dist_stats(
            [r["slice_bytes"] + r["threatened_bytes"] for r in recs])
        d["interval_table_bytes_x16"] = dist_stats(
            [16 * r["threatened_intervals"] for r in recs])
        d["staged_zero_frac"] = frac(
            sum(1 for r in recs if r["staged_payload_bytes"] == 0),
            len(recs))
        d["threatened_zero_frac"] = frac(
            sum(1 for r in recs if r["threatened_bytes"] == 0), len(recs))
        dists[sname] = d

    compare = {}
    for sname in ("worthy", "worthy_hdiff13", "all_planned_chunk"):
        recs = sets[sname]
        n = len(recs)
        def cnt(pred):
            return sum(1 for r in recs if pred(r))
        compare[sname] = dict(
            n=n,
            staged_gt_slice=frac(cnt(lambda r: r["staged_payload_bytes"]
                                     > r["slice_bytes"]), n),
            staged_gt_slice_plus_thr=frac(
                cnt(lambda r: r["staged_payload_bytes"]
                    > r["slice_bytes"] + r["threatened_bytes"]), n),
            staged_gt_threatened=frac(
                cnt(lambda r: r["staged_payload_bytes"]
                    > r["threatened_bytes"]), n),
            slice_gt_staged=frac(cnt(lambda r: r["slice_bytes"]
                                     > r["staged_payload_bytes"]), n),
            staged_eq_zero=frac(cnt(lambda r: r["staged_payload_bytes"] == 0), n),
            staged_gt_slice_given_payload_positive=frac(
                cnt(lambda r: r["staged_payload_bytes"] > r["slice_bytes"]),
                cnt(lambda r: r["staged_payload_bytes"] > 0)),
            staged_payload_positive_only=dist_stats(
                [r["staged_payload_bytes"] for r in recs
                 if r["staged_payload_bytes"] > 0]),
            ratio_staged_over_slice_given_payload_positive=dist_stats(
                [round(r["staged_payload_bytes"] / r["slice_bytes"], 6)
                 for r in recs if r["staged_payload_bytes"] > 0
                 and r["slice_bytes"] > 0]),
            ratio_staged_over_slice=dist_stats(
                [round(r["staged_payload_bytes"] / r["slice_bytes"], 6)
                 for r in recs if r["slice_bytes"] > 0]),
            ratio_staged_over_slice_plus_thr=dist_stats(
                [round(r["staged_payload_bytes"]
                       / (r["slice_bytes"] + r["threatened_bytes"]), 6)
                 for r in recs
                 if r["slice_bytes"] + r["threatened_bytes"] > 0]),
        )

    # Patch-RAM-failure demotion cross-tab, per cap (worthy set).
    demote = {}
    for cap_mib in (16, 64, 128, 256, 512, 1024):
        cap = cap_mib * MIB
        fails = [r for r in worthy
                 if r["slice_bytes"] + r["threatened_bytes"] > cap]
        tipping_slice = [r for r in fails if r["slice_bytes"] > cap]
        tipping_journal = [r for r in fails if r["slice_bytes"] <= cap]
        staged_fits = [r for r in fails
                       if r["staged_payload_bytes"] <= cap]
        staged_cheaper = [r for r in fails
                          if r["staged_payload_bytes"]
                          <= r["slice_bytes"] + r["threatened_bytes"]]
        patch_cheaper_than_staged = [
            r for r in worthy
            if r["slice_bytes"] + r["threatened_bytes"] <= cap
            and r["staged_payload_bytes"] > cap]
        demote[str(cap_mib)] = dict(
            cap_mib=cap_mib,
            patch_ram_fails=dict(
                files=len(fails), files_frac=frac(len(fails), len(worthy)),
                planned_bytes=sum(r["planned_bytes"] for r in fails),
                tipping_slice_only=len(tipping_slice),
                tipping_journal=len(tipping_journal)),
            fallback_chunk_staged_fits=dict(
                files=len(staged_fits),
                files_frac_of_fails=frac(len(staged_fits), len(fails)),
                planned_bytes=sum(r["planned_bytes"] for r in staged_fits),
                planned_frac_of_fails=frac(
                    sum(r["planned_bytes"] for r in staged_fits),
                    sum(r["planned_bytes"] for r in fails)),
                network_saved_vs_ordered=sum(
                    r["est_chunk_ordered_bytes"]
                    - r["est_chunk_staged_bytes"] for r in staged_fits)),
            fallback_staged_not_more_than_patch_charge=dict(
                files=len(staged_cheaper),
                files_frac_of_fails=frac(len(staged_cheaper), len(fails))),
            converse_patch_fits_but_staged_over_cap=dict(
                files=len(patch_cheaper_than_staged)),
            fails_est_if_staged=sum(r["est_chunk_staged_bytes"]
                                    for r in fails),
            fails_est_if_ordered=sum(r["est_chunk_ordered_bytes"]
                                     for r in fails),
        )

    cov = {}
    cov["worthy_slice_only"] = coverage(worthy, "slice_bytes")
    for r in worthy:  # transient patch charge key, computed on the fly
        r["_slice_plus_thr"] = r["slice_bytes"] + r["threatened_bytes"]
    cov["worthy_slice_plus_threatened"] = coverage(worthy, "_slice_plus_thr")
    cov["worthy_threatened_only_journal_ram"] = coverage(
        worthy, "threatened_bytes")
    cov["worthy_staged_payload"] = coverage(worthy, "staged_payload_bytes")
    cov["all_staged_payload"] = coverage(records, "staged_payload_bytes")
    for r in worthy:
        del r["_slice_plus_thr"]

    slid = dict(
        worthy_order=sliding(worthy, ["slice_bytes", "threatened_bytes",
                                      "staged_payload_bytes"]),
        all_order_staged=sliding(records, ["staged_payload_bytes"]),
        worthy_hdiff13_order=sliding(worthy_h, ["slice_bytes",
                                                "threatened_bytes",
                                                "staged_payload_bytes"]),
    )
    for r in worthy_h:
        r["_slice_plus_thr"] = r["slice_bytes"] + r["threatened_bytes"]
    slid["worthy_hdiff13_order"]["slice_plus_threatened_bytes|win1"] = \
        dist_stats([r["_slice_plus_thr"] for r in worthy_h])
    for key_j in (4, 8):
        vals = [r["_slice_plus_thr"] for r in worthy_h]
        if len(vals) >= key_j:
            slid["worthy_hdiff13_order"][
                f"slice_plus_threatened_bytes|win{key_j}"] = dist_stats(
                [sum(vals[i:i + key_j]) for i in range(len(vals) - key_j + 1)])
    for r in worthy_h:
        del r["_slice_plus_thr"]

    # Ordered-tier salvage value over the whole worthy/planned sets.
    salvage_value = {}
    for sname, recs in sets.items():
        salvage_value[sname] = dict(
            n=len(recs),
            est_ordered_sum=sum(r["est_chunk_ordered_bytes"] for r in recs),
            est_staged_sum=sum(r["est_chunk_staged_bytes"] for r in recs),
            ordered_live_uncomp_sum=sum(
                r["ordered_live_uncomp_bytes"] for r in recs),
            staged_payload_sum=sum(r["staged_payload_bytes"] for r in recs),
            files_ordered_saves_anything=frac(sum(
                1 for r in recs
                if r["est_chunk_ordered_bytes"]
                > r["est_chunk_staged_bytes"]), len(recs)),
            files_staged_payload_zero=frac(sum(
                1 for r in recs if r["staged_payload_bytes"] == 0),
                len(recs)),
            ordered_extra_download_sum=sum(
                r["est_chunk_ordered_bytes"] - r["est_chunk_staged_bytes"]
                for r in recs),
            ordered_extra_download_max=max(
                (r["est_chunk_ordered_bytes"] - r["est_chunk_staged_bytes"]
                 for r in recs), default=0),
        )
    # Payload-positive vs zero subpopulations (worthy HDIFF13): the
    # unconditional staged median is 0; the conditional slices show
    # what a nonzero payload pairs with.
    wh = sets["worthy_hdiff13"]
    payload_split = {}
    for label, recs in (
            ("payload_positive",
             [r for r in wh if r["staged_payload_bytes"] > 0]),
            ("payload_zero",
             [r for r in wh if r["staged_payload_bytes"] == 0])):
        payload_split[label] = dict(
            n=len(recs),
            slice_bytes=dist_stats([r["slice_bytes"] for r in recs]),
            threatened_bytes=dist_stats(
                [r["threatened_bytes"] for r in recs]),
            planned_bytes=dist_stats(
                [r["planned_bytes"] for r in recs]),
            safe_frac=frac(sum(1 for r in recs if r["safe"]), len(recs)),
            staged_gt_slice_plus_thr=frac(sum(
                1 for r in recs
                if r["staged_payload_bytes"]
                > r["slice_bytes"] + r["threatened_bytes"]), len(recs)),
        )
    # Fraction of plan-order concurrency windows whose summed charge
    # fits a global pool cap (worthy HDIFF13 order, jobs=4 proxy).
    window_fit = {}
    for key in ("slice_bytes", "threatened_bytes",
                "staged_payload_bytes"):
        vals = [r[key] for r in wh]
        for j in (4,):
            if len(vals) < j:
                continue
            sums = [sum(vals[i:i + j]) for i in range(len(vals) - j + 1)]
            window_fit[f"{key}|win{j}"] = {
                str(cap): frac(sum(1 for s in sums if s <= cap * MIB),
                               len(sums))
                for cap in (64, 128, 256, 512, 1024)}
    vals = [r["slice_bytes"] + r["threatened_bytes"] for r in wh]
    if len(vals) >= 4:
        sums = [sum(vals[i:i + 4]) for i in range(len(vals) - 3)]
        window_fit["slice_plus_threatened|win4"] = {
            str(cap): frac(sum(1 for s in sums if s <= cap * MIB),
                           len(sums))
            for cap in (64, 128, 256, 512, 1024)}

    kinds = Counter(r["kind"] for r in worthy)
    return dict(dists=dists, compare=compare, demote=demote,
                coverage=cov, sliding=slid, salvage_value=salvage_value,
                payload_split=payload_split, window_fit=window_fit,
                counts=dict(worthy_by_kind=dict(kinds),
                            worthy_total=len(worthy),
                            worthy_slice_sum=sum(r["slice_bytes"]
                                                 for r in worthy),
                            worthy_planned_sum=sum(r["planned_bytes"]
                                                   for r in worthy)))


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--workdir", default=str(DEFAULT_WORKDIR))
    ap.add_argument("--stats-only", action="store_true",
                    help="load committed per-file JSONs; no manifests")
    args = ap.parse_args()
    workdir = Path(args.workdir)

    all_records = {}
    out = dict(method_note=(
        "pristine-install model; dest_ok/source_ok from chunk-manifest "
        "tiles; salvage ported from reuse.rs; gate (a) executor-exact, "
        "gate (c) manifest-identity proxy; sliding windows are "
        "plan-order sequence windows (proxy, not timed concurrency)"),
        pairs={})
    pooled = []
    for pair in PAIRS:
        if args.stats_only:
            records = json.loads(
                (HERE / f"max-ram-per-file{pair['suffix']}.json")
                .read_text())
            checks = dict(source="committed per-file JSON")
        else:
            records, checks, _meta = build_pair(pair, workdir)
            (HERE / f"max-ram-per-file{pair['suffix']}.json").write_text(
                json.dumps(records))
            # cross-checks vs committed worthy aggregates
            w = json.loads(Path(pair["worthy"]).read_text())
            checks["committed_gate_a"] = w.get("gate_a_pass")
            checks["committed_worthy"] = w.get("worthy")
            checks["gate_a_agrees"] = \
                checks["gate_a"] == w.get("gate_a_pass")
            checks["worthy_agrees"] = \
                checks["worthy"] == w.get("worthy")
            checks["est_staged_sum"] = sum(
                r["est_chunk_staged_bytes"] for r in records)
            checks["committed_wire_B1"] = w.get("wire_B1_bytes")
            checks["worthiest_slice_sum"] = sum(
                r["slice_bytes"] for r in records if r["worthy"])
            checks["B1_wire_agrees"] = \
                checks["worthiest_slice_sum"] == w.get("wire_B1_bytes")
        all_records[pair["name"]] = records
        pooled.extend(records)
        out["pairs"][pair["name"]] = dict(checks=checks,
                                          **pair_stats(records))
        print(pair["name"], {k: checks.get(k) for k in
                             ("cases", "gate_a", "worthy",
                              "gate_a_agrees", "worthy_agrees",
                              "B1_wire_agrees")})
    out["pooled_all_pairs_note"] = (
        "pairs overlap (two share the 7.3.0 patch build); pooled rows "
        "are scale references, per-pair rows are the evidence")
    out["pooled"] = pair_stats(pooled)
    dest = HERE / "max-ram-stats.json"
    dest.write_text(json.dumps(out, indent=1))
    print(f"[done] wrote {dest}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
