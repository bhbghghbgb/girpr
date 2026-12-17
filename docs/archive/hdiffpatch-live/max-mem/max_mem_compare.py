#!/usr/bin/env python3
"""Chunk-tier vs patch-tier RAM charges, pristine and damaged.

Questions (settling P9 rung availability; docs/girpr/TEMP-bundle-
streaming-evaluation.md SS7, TEMP-hdiffpatch-inplace-evaluation.md D9):

1. Chunk Staged payload use, and what demotion to Ordered costs
   (download wire = chunk retention, seek pattern), under
     * pristine update (the ../max-ram model, reproduced + checked),
     * a missing local file (no sources at all),
     * bitrot: each local chunk instance independently corrupted
       with probability p in {0.1%, 1%, 5%} (seeded); a target chunk
       is dest_ok only if its at-offset instance survived, its
       source is the first surviving same-identity local instance.
   Seek proxies (no timing): source *runs* = maximal contiguous
   source segments read in tier order (one run ~ one sequential
   pass segment; runs-1 ~ source seeks at chunk granularity).
   Staged capture reads sources in dest order, then writes forward
   with sources already in RAM. Ordered interleaves source reads
   with dest writes per chunk in the chosen direction.
2. Patch RAM charge (slice + threatened journal, lazy/transient
   model) vs staged payload on the same files: who is larger, how
   often, at which per-job caps does whom fit. Plus, under bitrot,
   patch *eligibility* survival: patch needs the whole old file
   intact (gate (c) MD5), so a file survives patch iff zero of its
   local chunks are corrupted -- chunk salvage degrades per chunk.
3. Directional mix under pristine updates: ascending-live vs
   descending-live bytes per file (how mixed is the shift, hence
   how much the one-direction Ordered order can keep).

Inputs (committed): ../max-ram/max-ram-per-file*.json (cross-check +
stats-only comparisons), ../in-place/inplace-per-slice*.json.
Inputs (workdir cache, never committed): chunk manifests and
cases.json exactly as ../max-ram/max_ram_semantics.py. Damaged
scenarios are synthetic models over those manifests, not measured
installs; see RESULTS.md limitations.

Usage:
  python max_mem_compare.py [--skip-damage]
Outputs beside this script: max-mem-stats.json. Stdlib only.
"""
import argparse
import json
import random
import sys
from collections import Counter, defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
LIVE = HERE.parent
sys.path.insert(0, str(LIVE))
sys.path.insert(0, str(LIVE / "max-ram"))
from common import DEFAULT_WORKDIR, dist_stats  # noqa: E402
from max_ram_semantics import (PAIRS, clean_rel, ident, load_manifest,  # noqa: E402
                               salvage, survives, valid_identity)

MIB = 1048576
BITROT_PS = (0.001, 0.01, 0.05)
SEED = 20261217


def frac(num, den):
    return round(num / den, 6) if den else 0.0


# --- per-file data (target chunks + local instances), pristine gates --
def build_files(pair, workdir):
    per_slice = json.loads(Path(pair["per_slice"]).read_text())
    cases_doc = json.loads((workdir / pair["cases"]).read_text())
    cases = cases_doc["cases"] if isinstance(cases_doc, dict) else cases_doc
    assert len(cases) == len(per_slice)
    for c, r in zip(cases, per_slice):
        assert c["target_file"] == r["target_file"] \
            and c["slice_length"] == r["slice_length"] \
            and c["bundle_id"] == r["bundle_id"], r["index"]
        r["original_file_md5"] = c.get("original_file_md5", "")
    tfiles, _ = load_manifest(workdir / pair["target"])
    lfiles, _ = load_manifest(workdir / pair["local"])

    files = []
    for r in per_slice:
        rel = clean_rel(r["target_file"])
        t = tfiles.get(rel)
        if t is None:
            continue
        loc = lfiles.get(rel)
        occ = defaultdict(list)      # ident -> [(local_idx, offset)]
        dest_idx = {}                # (offset, ident) -> local_idx
        local_chunks = []
        if loc:
            for idx, c in enumerate(loc["chunks"]):
                if not valid_identity(c["uncompressed_md5"]):
                    continue
                local_chunks.append((c["offset"], ident(c)))
                occ[ident(c)].append((idx, c["offset"]))
                dest_idx[(c["offset"], ident(c))] = idx
        # pristine gates (identical to max_ram_semantics.build_pair)
        est_staged = 0
        for c in t["chunks"]:
            if loc and (c["offset"], ident(c)) in dest_idx \
                    and valid_identity(c["uncompressed_md5"]):
                continue
            src = occ.get(ident(c), [None])[0] \
                if loc and valid_identity(c["uncompressed_md5"]) else None
            if src is None or src[1] < 0:
                est_staged += max(0, c["compressed_size"])
        gate_a = max(0, r["slice_length"]) < est_staged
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
            # lfiles is the pairs old/local manifest on every pair
            # (7.2.0 for 7.2->7.3, the 7.1.0 cache for the 7.1 pairs):
            # identical proxy to max_ram_semantics.build_pair.
            e = lfiles.get(srel)
            gate_c = bool(e and e["size"] == ssize
                          and e["md5"].lower() == (smd5 or "").lower())
        files.append(dict(
            rel=rel, kind=r["kind"], safe=bool(r.get("safe")),
            slice_bytes=r["slice_length"],
            threatened_bytes=r.get("threatened_bytes", 0) or 0,
            planned_bytes=r["planned_size"],
            chunks=t["chunks"], local_chunks=local_chunks, occ=dict(occ),
            dest_idx=dest_idx,
            local_size=loc["size"] if loc else 0,
            has_local=loc is not None,
            worthy_hdiff13=bool(gate_a and gate_c and r["kind"] == "hdiff13"),
            worthy=bool(gate_a and gate_c),
        ))
    return files


def count_runs(offsets_in_read_order):
    runs, prev_end = 0, None
    for off, size in offsets_in_read_order:
        if prev_end is None or off != prev_end:
            runs += 1
        prev_end = off + size
    return runs


def corrupted_set(f, p, seed):
    # Corrupt by (offset, identity) instance key: duplicate keys do
    # not occur in a tiling manifest (same offset+identity twice
    # would overlap), so keyed corruption == instance corruption.
    rng = random.Random(f"{seed}:{p}:{f['rel']}")
    keys = [(off, cid) for off, cid in f["local_chunks"]]
    return {k for k in keys if rng.random() < p}


def eval_file_keyed(f, corrupt_keys):
    """Evaluate one file under a (offset, ident)-keyed corrupt set.

    A local instance is corrupt iff its (offset, ident) key was
    drawn. Duplicate instances of the same key do not occur in a
    tiling manifest (same offset+identity twice would overlap), so
    keyed corruption == instance corruption."""
    missing = corrupt_keys == "missing"
    bad, sources = [], []
    for c in f["chunks"]:
        cid = ident(c)
        ok_id = valid_identity(c["uncompressed_md5"])
        if not missing and f["has_local"] and ok_id:
            if (c["offset"], cid) in f["dest_idx"] \
                    and (corrupt_keys is None
                         or (c["offset"], cid) not in corrupt_keys):
                continue
        bad.append(c)
        src = None
        if not missing and f["has_local"] and ok_id:
            for _idx, off in f["occ"].get(cid, ()):
                if corrupt_keys is None or (off, cid) not in corrupt_keys:
                    src = off
                    break
        sources.append(src if src is not None and src >= 0 else None)
    usable = 0 if missing else f["local_size"]
    asc_live = survives(bad, sources, usable, True) if bad else []
    desc_live = survives(bad, sources, usable, False) if bad else []
    ascending, live = (True, asc_live) if sum(desc_live) <= sum(asc_live) \
        else (False, desc_live)
    live_uncomp = lambda lv: sum(max(0, c["uncompressed_size"])
                                 for c, l in zip(bad, lv) if l)
    payload = sum(max(0, c["uncompressed_size"])
                  for c, s in zip(bad, sources) if s is not None)
    cap_reads = [(s, max(0, c["uncompressed_size"]))
                 for c, s in zip(bad, sources) if s is not None]
    write_order = range(len(bad)) if ascending else range(len(bad) - 1, -1, -1)
    ord_reads = [(sources[i], max(0, bad[i]["uncompressed_size"]))
                 for i in write_order if live[i]]
    # At-risk capture size: sources the chosen write direction would
    # clobber, i.e. what a bounded capture must hold to keep every
    # source alive (payload - live). `_opt` picks the direction per
    # file by live *bytes* instead of the shipped live-chunk count.
    at_risk = payload - live_uncomp(live)
    at_risk_opt = payload - max(live_uncomp(asc_live),
                               live_uncomp(desc_live))
    return dict(
        payload=payload,
        at_risk_current=at_risk, at_risk_opt=at_risk_opt,
        at_risk_forward_only=payload - live_uncomp(asc_live),
        est_staged=sum(max(0, c["compressed_size"])
                       for c, s in zip(bad, sources) if s is None),
        est_ordered=sum(max(0, c["compressed_size"])
                        for c, l in zip(bad, live) if not l),
        live_uncomp=live_uncomp(live), asc_uncomp=live_uncomp(asc_live),
        desc_uncomp=live_uncomp(desc_live), ascending=ascending,
        bad_chunks=len(bad), live_chunks=sum(live),
        capture_runs=count_runs(cap_reads),
        ordered_runs=count_runs(ord_reads),
        patch_survives=(not missing and not corrupt_keys),
    )


def scenario_stats(rows):
    """rows: list of (file, eval) over the worthy-HDIFF13 subset.

    File-count fractions are paired with byte-weighted ones
    (planned_bytes weights unless named *_slice_*): a file-count
    claim and a bytes claim can differ when small files dominate
    the count, so both are reported."""
    n = len(rows)
    patch = lambda f: f["slice_bytes"] + f["threatened_bytes"]
    ev = [e for _f, e in rows]
    planned_tot = sum(f["planned_bytes"] for f, _e in rows)
    slice_tot = sum(f["slice_bytes"] for f, _e in rows)
    payload_tot = sum(e["payload"] for e in ev)
    live_tot = sum(e["live_uncomp"] for e in ev)
    wfrac = lambda pred, wk: frac(
        sum(f[wk] for f, e in rows if pred(f, e)),
        sum(f[wk] for f, _e in rows))
    cap64 = 64 * MIB
    return dict(
        n=n,
        planned_bytes_sum=planned_tot,
        slice_bytes_sum=slice_tot,
        patch_charge_sum=sum(patch(f) for f, _e in rows),
        payload_sum=payload_tot,
        live_uncomp_sum=live_tot,
        asc_uncomp_sum=sum(e["asc_uncomp"] for e in ev),
        desc_uncomp_sum=sum(e["desc_uncomp"] for e in ev),
        payload_zero_planned_frac=wfrac(
            lambda f, e: e["payload"] == 0, "planned_bytes"),
        payload_gt_patch_planned_frac=wfrac(
            lambda f, e: e["payload"] > patch(f), "planned_bytes"),
        payload_gt_patch_given_positive_planned_frac=frac(
            sum(f["planned_bytes"] for f, e in rows
                if e["payload"] > 0 and e["payload"] > patch(f)),
            sum(f["planned_bytes"] for f, e in rows if e["payload"] > 0)),
        patch_survival_planned_frac=wfrac(
            lambda f, e: e["patch_survives"], "planned_bytes"),
        patch_survival_slice_frac=wfrac(
            lambda f, e: e["patch_survives"], "slice_bytes"),
        patch_eligible_fits64_planned_frac=wfrac(
            lambda f, e: e["patch_survives"] and patch(f) <= cap64,
            "planned_bytes"),
        payload_fits64_planned_frac=wfrac(
            lambda f, e: e["payload"] <= cap64, "planned_bytes"),
        ordered_loses_planned_bytes=sum(
            f["planned_bytes"] for f, e in rows
            if e["est_ordered"] > e["est_staged"]),
        capture_runs_per_gib_payload=round(
            sum(e["capture_runs"] for e in ev) / (payload_tot / (1024 * MIB)), 3)
        if payload_tot else 0.0,
        ordered_runs_per_gib_live=round(
            sum(e["ordered_runs"] for e in ev) / (live_tot / (1024 * MIB)), 3)
        if live_tot else 0.0,
        at_risk=at_risk_stats(rows),
        payload=dist_stats([e["payload"] for e in ev]),
        payload_zero_frac=frac(sum(1 for e in ev if e["payload"] == 0), n),
        payload_gt_patch_frac=frac(sum(
            1 for f, e in rows if e["payload"] > patch(f)), n),
        payload_gt_patch_given_positive=frac(sum(
            1 for f, e in rows
            if e["payload"] > 0 and e["payload"] > patch(f)),
            sum(1 for _f, e in rows if e["payload"] > 0)),
        est_staged_sum=sum(e["est_staged"] for e in ev),
        est_ordered_sum=sum(e["est_ordered"] for e in ev),
        ordered_extra=fr_delta(sum(e["est_ordered"] for e in ev),
                               sum(e["est_staged"] for e in ev)),
        files_ordered_loses_anything=sum(
            1 for e in ev if e["est_ordered"] > e["est_staged"]),
        capture_runs=dist_stats([e["capture_runs"] for e in ev]),
        capture_runs_sum=sum(e["capture_runs"] for e in ev),
        ordered_runs=dist_stats([e["ordered_runs"] for e in ev]),
        ordered_runs_sum=sum(e["ordered_runs"] for e in ev),
        ascending_frac=frac(sum(1 for e in ev if e["ascending"]), n),
        patch_survival_frac=frac(sum(1 for e in ev if e["patch_survives"]), n),
        mixed_direction_frac=frac(sum(
            1 for e in ev
            if min(e["asc_uncomp"], e["desc_uncomp"])
            > 0.1 * max(e["asc_uncomp"], e["desc_uncomp"], 1)
            and max(e["asc_uncomp"], e["desc_uncomp"]) > 0), n),
        bad_chunks=dist_stats([e["bad_chunks"] for e in ev]),
        live_chunks=dist_stats([e["live_chunks"] for e in ev]),
    )


def at_risk_stats(rows):
    """Bounded-capture sizing: sources the write direction clobbers.

    `current` = the shipped direction rule (max live chunk count);
    `opt` = per-file direction by live bytes; `forward_only` = always
    write ascending (the strictly sequential Staged-like pattern).
    A capture of the at-risk set before any write keeps every source
    alive, so this is the RAM a bounded Staged needs for full
    retention. Cap rows report files and payload bytes whose at-risk
    set fits 1 KiB / 64 KiB / 1 MiB."""
    out = {}
    for key in ("current", "opt", "forward_only"):
        vals = [e[f"at_risk_{key}"] for _f, e in rows]
        tot = sum(vals)
        row = dict(total=tot, dist=dist_stats(vals),
                   files_positive=sum(1 for v in vals if v > 0),
                   frac_of_payload=frac(
                       tot, sum(e["payload"] for _f, e in rows)))
        for cap in (1024, 64 * 1024, MIB):
            fit = [e for _f, e in rows if e[f"at_risk_{key}"] <= cap]
            row[f"cap_{cap}_files_frac"] = frac(len(fit), len(rows))
            row[f"cap_{cap}_payload_frac"] = frac(
                sum(e["payload"] for e in fit),
                sum(e["payload"] for _f, e in rows))
        out[key] = row
    return out


def fr_delta(ordered, staged):
    return round((ordered - staged) / staged, 6) if staged else 0.0


def stats_only_compare():
    """Q2 proportions from committed per-file JSONs (no manifests)."""
    out = {}
    for pair in PAIRS:
        path = LIVE / "max-ram" / f"max-ram-per-file{pair['suffix']}.json"
        recs = json.loads(path.read_text())
        recs = [r for r in recs if r["worthy"] and r["kind"] == "hdiff13"]
        pch = lambda r: r["slice_bytes"] + r["threatened_bytes"]
        pos = [r for r in recs if r["staged_payload_bytes"] > 0]
        planned_tot = sum(r["planned_bytes"] for r in recs)
        slice_tot = sum(r["slice_bytes"] for r in recs)
        payload_tot = sum(r["staged_payload_bytes"] for r in recs)
        wfrac = lambda pred, wk, subset=None: frac(
            sum(r[wk] for r in (subset or recs) if pred(r)),
            sum(r[wk] for r in (subset or recs)))
        caps = {}
        for cap_mib in (16, 64, 128, 256):
            cap = cap_mib * MIB
            caps[str(cap_mib)] = dict(
                patch_fits_frac=frac(sum(1 for r in recs if pch(r) <= cap),
                                     len(recs)),
                payload_fits_frac=frac(sum(
                    1 for r in recs if r["staged_payload_bytes"] <= cap),
                    len(recs)),
                slice_fits_frac=frac(sum(
                    1 for r in recs if r["slice_bytes"] <= cap), len(recs)),
                journal_fits_frac=frac(sum(
                    1 for r in recs if r["threatened_bytes"] <= cap),
                    len(recs)),
                spill64_covers_payload_positive=frac(sum(
                    1 for r in pos if r["staged_payload_bytes"] <= 64 * MIB),
                    len(pos)),
                patch_fits_planned_frac=wfrac(
                    lambda r: pch(r) <= cap, "planned_bytes"),
                patch_fits_slice_frac=wfrac(
                    lambda r: pch(r) <= cap, "slice_bytes"),
                payload_fits_planned_frac=wfrac(
                    lambda r: r["staged_payload_bytes"] <= cap,
                    "planned_bytes"),
                slice_fits_planned_frac=wfrac(
                    lambda r: r["slice_bytes"] <= cap, "planned_bytes"),
                journal_fits_planned_frac=wfrac(
                    lambda r: r["threatened_bytes"] <= cap, "planned_bytes"),
                spill64_payload_bytes_frac=frac(sum(
                    r["staged_payload_bytes"] for r in pos
                    if r["staged_payload_bytes"] <= 64 * MIB),
                    sum(r["staged_payload_bytes"] for r in pos)),
            )
        out[pair["name"]] = dict(
            n=len(recs),
            staged_gt_slice=frac(sum(
                1 for r in recs
                if r["staged_payload_bytes"] > r["slice_bytes"]), len(recs)),
            staged_gt_patch=frac(sum(
                1 for r in recs if r["staged_payload_bytes"] > pch(r)),
                len(recs)),
            staged_gt_patch_given_positive=frac(sum(
                1 for r in pos if r["staged_payload_bytes"] > pch(r)),
                len(pos)),
            staged_gt_slice_given_positive=frac(sum(
                1 for r in pos
                if r["staged_payload_bytes"] > r["slice_bytes"]), len(pos)),
            totals=dict(
                planned_bytes=planned_tot, slice_bytes=slice_tot,
                patch_charge_bytes=sum(pch(r) for r in recs),
                payload_bytes=payload_tot,
                payload_over_patch_cohort=frac(payload_tot, sum(
                    pch(r) for r in recs)),
                payload_positive_planned_frac=wfrac(
                    lambda r: r["staged_payload_bytes"] > 0, "planned_bytes"),
                payload_positive_files=frac(len(pos), len(recs))),
            staged_gt_patch_planned_frac=wfrac(
                lambda r: r["staged_payload_bytes"] > pch(r),
                "planned_bytes"),
            staged_gt_patch_slice_bytes_frac=wfrac(
                lambda r: r["staged_payload_bytes"] > pch(r), "slice_bytes"),
            staged_gt_patch_given_positive_planned_frac=frac(
                sum(r["planned_bytes"] for r in pos
                    if r["staged_payload_bytes"] > pch(r)),
                sum(r["planned_bytes"] for r in pos)),
            patch_charge=dist_stats([pch(r) for r in recs]),
            payload_positive=dist_stats(
                [r["staged_payload_bytes"] for r in pos]),
            payload_positive_n=len(pos),
            ratio_payload_over_patch_given_positive=dist_stats(
                [round(r["staged_payload_bytes"] / pch(r), 6)
                 for r in pos if pch(r) > 0]),
            caps=caps,
        )
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--workdir", default=str(DEFAULT_WORKDIR))
    ap.add_argument("--skip-damage", action="store_true")
    args = ap.parse_args()
    workdir = Path(args.workdir)

    out = dict(method_note=(
        "worthy-HDIFF13 subset per pair (pristine gates); bitrot = "
        "seeded independent per-local-instance corruption keyed by "
        "(offset, identity); source = first surviving same-identity "
        "local instance; est = compressed download wire; runs = "
        "chunk-granularity source contiguity proxies, not timings; "
        "file-count fractions carry planned-byte-weighted twins"),
        seed=SEED, pairs={}, stats_only_compare=stats_only_compare())

    for pair in PAIRS:
        files = build_files(pair, workdir)
        subset = [f for f in files if f["worthy_hdiff13"]]
        scenarios = {}
        rows = [(f, eval_file_keyed(f, None)) for f in subset]
        scenarios["pristine"] = scenario_stats(rows)
        # cross-check vs committed max-ram per-file est sums (worthy HDIFF13)
        ref = json.loads((LIVE / "max-ram"
                          / f"max-ram-per-file{pair['suffix']}.json")
                         .read_text())
        ref_h = [r for r in ref if r["worthy"] and r["kind"] == "hdiff13"]
        scenarios["pristine"]["committed_ref"] = dict(
            est_staged_sum=sum(r["est_chunk_staged_bytes"] for r in ref_h),
            est_ordered_sum=sum(r["est_chunk_ordered_bytes"] for r in ref_h),
            n=len(ref_h))
        print(pair["name"], "worthy_hdiff13", len(subset),
              "pristine est", scenarios["pristine"]["est_staged_sum"],
              scenarios["pristine"]["est_ordered_sum"],
              "ref n", len(ref_h))
        if not args.skip_damage:
            scenarios["missing_file"] = scenario_stats(
                [(f, eval_file_keyed(f, "missing")) for f in subset])
            for p in BITROT_PS:
                rows = []
                for f in subset:
                    rows.append((f, eval_file_keyed(
                        f, corrupted_set(f, p, SEED))))
                scenarios[f"bitrot_{p}"] = scenario_stats(rows)
        out["pairs"][pair["name"]] = dict(
            worthy_hdiff13_n=len(subset), scenarios=scenarios)
        print(" ", {k: (v["payload_zero_frac"], v["ordered_extra"])
                    for k, v in scenarios.items()})

    dest = HERE / "max-mem-stats.json"
    dest.write_text(json.dumps(out, indent=1))
    print(f"[done] wrote {dest}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
