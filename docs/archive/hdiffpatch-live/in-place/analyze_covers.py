#!/usr/bin/env python3
"""In-place patching statistics: planner geometry over real 7.2.0->7.3.0 slices.

For every selected case: Range-fetch the slice HEAD (<=4 KiB, cached by
fetch_cases.py --head-probe, refetched here if missing), parse the HDIFF13
header, then Range-fetch exactly the covers section and evaluate the
streaming in-place planner from docs/girpr/TEMP-hdiffpatch-inplace-evaluation.md:

  cover i is safe  <=>  cover_len == 0 or old_pos_i >= Q_i,
  Q_i = out_before_i + copy_len_i        (output cursor when the cover starts)

Per slice it records: safe/unsafe verdict, first unsafe cover, max deficit
(Q_i - old_pos_i over unsafe covers), threatened bytes (union of
[old_pos_i, min(old_pos_i+cover_len_i, Q_i)) over unsafe covers — path C's
journal size), cover stats (count, zero-length, backward deltas, copyLength
traps, covers at old end), and full structural-validation flags (output
tiling, literals-size agreement) computable from covers+header alone.
RLE tiling is validated only in --verify-apply slices (needs RLE sections).

With --verify-apply N: for the N smallest slices per verdict class whose
old file verifies against the live install, run the Python reference apply
(common.apply_slice) disjoint vs same-file (chunk 4096 and 65536) and check
all three against the planned MD5. This validates planner verdicts against
actual same-file semantics on real data.

Usage (from docs/archive/hdiffpatch-live/in-place/):
  python analyze_covers.py [--workdir ...] [--max-cases N] [--verify-apply 3]
Covers fetches are cached under <workdir>/covers/ so reruns are offline.
Head/covers Range fetches run in parallel across cases (--workers,
default 16) with per-request retry/backoff (--retries, default 3);
results are always written back in case-index order. A case whose
fetch still fails after retries is recorded as head-failed/invalid in
its own record — it never aborts the other cases.
"""
import argparse
import concurrent.futures
import hashlib
import json
import sys
from collections import Counter
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from common import (DEFAULT_INSTALL, DEFAULT_WORKDIR, MAGIC, apply_slice,
                    dist_stats, download_range_to_file, http_range,
                    parse_covers, parse_header)

HEAD_BYTES = 4096


def md5_hex(data: bytes):
    return hashlib.md5(data).hexdigest()


def threatened_union(intervals):
    if not intervals:
        return 0, []
    iv = sorted(intervals)
    merged = [list(iv[0])]
    for a, b in iv[1:]:
        if a <= merged[-1][1]:
            merged[-1][1] = max(merged[-1][1], b)
        else:
            merged.append([a, b])
    return sum(b - a for a, b in merged), merged


def plan_slice(header, covers, tail):
    """Evaluate the sketch-3.4 planner over parsed covers."""
    unsafe = []
    threatened = []
    zero_covers = 0
    backward = 0
    traps = 0
    at_old_end = 0
    for i, cov in enumerate(covers):
        if cov["cover_len"] == 0:
            zero_covers += 1
        if cov["delta"] < 0:
            backward += 1
        if cov["old_pos"] >= cov["out_before"] and cov["old_pos"] < cov["q"] \
                and cov["copy_len"] > 0:
            traps += 1
        if cov["old_pos"] == header["old_size"]:
            at_old_end += 1
        if cov["cover_len"] > 0 and cov["old_pos"] < cov["q"]:
            unsafe.append(dict(index=i, deficit=cov["q"] - cov["old_pos"],
                               old_pos=cov["old_pos"], q=cov["q"],
                               cover_len=cov["cover_len"],
                               copy_len=cov["copy_len"]))
            threatened.append((cov["old_pos"],
                                 min(cov["old_pos"] + cov["cover_len"], cov["q"])))
    tbytes, merged = threatened_union(threatened)
    literals_declared = header["sections"][3][0]
    literals_needed = sum(c["copy_len"] for c in covers) + tail
    return dict(
        safe=not unsafe,
        cover_count=len(covers),
        first_unsafe=unsafe[0]["index"] if unsafe else None,
        unsafe_covers=len(unsafe),
        max_deficit=max((u["deficit"] for u in unsafe), default=0),
        threatened_bytes=tbytes,
        threatened_intervals=len(merged),
        zero_covers=zero_covers, backward_deltas=backward,
        copy_length_traps=traps, covers_at_old_end=at_old_end,
        tail_literals=tail,
        literals_declared=literals_declared,
        literals_agree=literals_declared == literals_needed,
        new_size=header["new_size"], old_size=header["old_size"])


def get_head(work: Path, case, idx, retries=3):
    hf = case.get("head_file")
    if hf and (work / hf).is_file():
        return (work / hf).read_bytes()
    n = min(HEAD_BYTES, case["slice_length"])
    st, _h, data = http_range(case["bundle_url"], case["slice_offset"], n,
                              retries=retries)
    if st != 206 or len(data) != n:
        raise RuntimeError(f"head HTTP {st} len {len(data)}")
    heads = work / "heads"
    heads.mkdir(parents=True, exist_ok=True)
    (heads / f"{idx:05d}.head").write_bytes(data)
    case["head_file"] = f"heads/{idx:05d}.head"
    return data


def get_covers(work: Path, case, idx, header, retries=3):
    """Covers-section bytes, cached under <workdir>/covers/."""
    covers_len = header["sections"][0][0]
    cache = work / "covers" / f"{idx:05d}.covers"
    if covers_len == 0:
        # No covers bytes exist; a Range request for them would be
        # bytes=start-(start-1), which servers answer with HTTP 200.
        cache.parent.mkdir(parents=True, exist_ok=True)
        if not cache.is_file() or cache.stat().st_size != 0:
            cache.write_bytes(b"")
        return b""
    if cache.is_file() and cache.stat().st_size == covers_len:
        return cache.read_bytes()
    start = case["slice_offset"] + header["header_len"]
    st, _h, data = http_range(case["bundle_url"], start, covers_len,
                              retries=retries)
    if st != 206 or len(data) != covers_len:
        raise RuntimeError(f"covers HTTP {st} len {len(data)}")
    cache.parent.mkdir(parents=True, exist_ok=True)
    cache.write_bytes(data)
    return data


def analyze_one(work: Path, c, i, retries=3):
    """Planner analysis for one case. Returns (record, kind_key).

    Thread-safe: reads/writes only its own case dict and its own
    index-keyed cache files (heads/<i>.head, covers/<i>.covers).
    """
    rec = dict(index=i, target_file=c["target_file"],
               bundle_id=c["bundle_id"], slice_length=c["slice_length"],
               planned_size=c["planned_size"], planned_md5=c["planned_md5"],
               original_file_name=c["original_file_name"],
               original_file_size=c["original_file_size"],
               same_file_source=bool(
                   c["original_file_size"]
                   and (not c["original_file_name"]
                        or c["original_file_name"] == c["target_file"])))
    try:
        head = get_head(work, c, i, retries=retries)
    except Exception as e:
        rec.update(kind="head-failed", error=str(e))
        return rec, "head-failed"
    if head[:8] != MAGIC:
        # Literal CopyOver (or non-HDIFF13): no old reads at all.
        rec.update(kind="literal", safe=True, cover_count=0,
                   threatened_bytes=0, max_deficit=0)
        return rec, "literal"
    try:
        header = parse_header(head)
    except Exception as e:
        rec.update(kind="bad-header", error=str(e))
        return rec, "bad-header"
    rec.update(kind="hdiff13", compress_type=header["compress_type"],
               sections=[list(s) for s in header["sections"]],
               header_len=header["header_len"])
    if header["compress_type"] or any(comp for _u, comp in header["sections"]):
        rec.update(safe=None, verdict="unsupported-compression")
        return rec, "hdiff13-unsupported"
    try:
        cov_bytes = get_covers(work, c, i, header, retries=retries)
        covers, tail = parse_covers(cov_bytes, header)
    except Exception as e:
        rec.update(verdict=f"invalid:{e}")
        return rec, "hdiff13-invalid"
    plan = plan_slice(header, covers, tail)
    rec.update(plan)
    rec["verdict"] = "safe" if plan["safe"] else "unsafe"
    return rec, f"hdiff13-{'safe' if plan['safe'] else 'unsafe'}"


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--workdir", default=str(DEFAULT_WORKDIR))
    ap.add_argument("--install-dir", default=DEFAULT_INSTALL)
    ap.add_argument("--cases", default="")
    ap.add_argument("--out", default="")
    ap.add_argument("--max-cases", type=int, default=0)
    ap.add_argument("--verify-apply", type=int, default=0,
                    help="per verdict class: disjoint vs same-file apply checks")
    ap.add_argument("--verify-max-old-bytes", type=int, default=64 << 20)
    ap.add_argument("--verify-max-slice-bytes", type=int, default=64 << 20)
    ap.add_argument("--workers", type=int, default=16,
                    help="parallel head/covers fetch workers (default 16)")
    ap.add_argument("--retries", type=int, default=3,
                    help="retries per Range request after the first attempt")
    args = ap.parse_args()
    if args.workers < 1 or args.retries < 0:
        ap.error("--workers must be >= 1 and --retries >= 0")
    work = Path(args.workdir)
    cases_path = Path(args.cases) if args.cases else work / "cases.json"
    doc = json.loads(cases_path.read_text())
    cases = doc["cases"]
    if args.max_cases:
        cases = cases[:args.max_cases]
    print(f"{doc['region']} {doc['from_tag']}->{doc['to_tag']}: "
          f"analyzing {len(cases)} cases (workdir={work})")

    # Parallel per-case analysis (network fetch bound); records are
    # reassembled in case-index order regardless of completion order.
    results = [None] * len(cases)
    kinds = Counter()
    if cases:
        done = 0
        with concurrent.futures.ThreadPoolExecutor(
                max_workers=args.workers) as ex:
            futs = {ex.submit(analyze_one, work, c, i, args.retries): i
                    for i, c in enumerate(cases)}
            for fut in concurrent.futures.as_completed(futs):
                rec, kind_key = fut.result()
                results[rec["index"]] = rec
                kinds[kind_key] += 1
                done += 1
                if done % 200 == 0:
                    print(f"  {done}/{len(cases)} kinds={dict(kinds)}")

    # ---- aggregates over hdiff13 slices ----
    hd = [r for r in results if r.get("kind") == "hdiff13" and "safe" in r]
    safe = [r for r in hd if r["safe"]]
    unsafe = [r for r in hd if not r["safe"]]

    def frac(sub):
        return dict(files=len(sub),
                    planned_bytes=sum(r["planned_size"] for r in sub),
                    slice_bytes=sum(r["slice_length"] for r in sub))

    agg = dict(
        kinds=dict(kinds),
        hdiff13=dict(total=len(hd),
                     safe=frac(safe), unsafe=frac(unsafe),
                     safe_file_fraction=(len(safe) / len(hd) if hd else None),
                     safe_byte_fraction=(
                         sum(r["planned_size"] for r in safe)
                         / sum(r["planned_size"] for r in hd)) if hd else None),
        same_file_source=dict(
            total=sum(1 for r in hd if r["same_file_source"]),
            safe=sum(1 for r in safe if r["same_file_source"])),
        max_deficit=dist_stats([r["max_deficit"] for r in unsafe]),
        threatened_bytes=dist_stats([r["threatened_bytes"] for r in unsafe]),
        threatened_fraction=dist_stats(
            [r["threatened_bytes"] / r["planned_size"]
             for r in unsafe if r["planned_size"]]),
        cover_count=dist_stats([r["cover_count"] for r in hd]),
        first_unsafe_index=dist_stats(
            [r["first_unsafe"] for r in unsafe if r["first_unsafe"] is not None]),
        zero_covers_total=sum(r["zero_covers"] for r in hd),
        backward_deltas_total=sum(r["backward_deltas"] for r in hd),
        copy_length_traps_total=sum(r["copy_length_traps"] for r in hd),
        covers_at_old_end_total=sum(r["covers_at_old_end"] for r in hd),
        literals_disagree=sum(1 for r in hd if not r["literals_agree"]),
        tail_literals_total=sum(r["tail_literals"] for r in hd),
        # Path-C journal sizing over ALL hdiff13 slices (safe slices journal 0):
        journal_bytes_all=dist_stats([r["threatened_bytes"] for r in hd]),
        journal_fraction_all=dist_stats(
            [r["threatened_bytes"] / r["planned_size"]
             for r in hd if r["planned_size"]]),
        temp_bytes_saved_if_safe=sum(r["planned_size"] for r in safe),
    )

    verify = []
    if args.verify_apply:
        def eligible(r):
            return (r.get("kind") == "hdiff13" and r.get("safe") is not None
                    and r["original_file_size"] <= args.verify_max_old_bytes
                    and r["slice_length"] <= args.verify_max_slice_bytes
                    and r["old_size"] == r["original_file_size"])
        picks = (sorted([r for r in safe if eligible(r)],
                        key=lambda r: r["slice_length"])[:args.verify_apply]
                 + sorted([r for r in unsafe if eligible(r)],
                          key=lambda r: r["slice_length"])[:args.verify_apply])
        for r in picks:
            c = cases[r["index"]]
            rel = c["original_file_name"] or c["target_file"]
            old_path = Path(args.install_dir) / rel.replace("/", "\\")
            entry = dict(index=r["index"], target_file=r["target_file"],
                         verdict=r["verdict"], old_rel=rel)
            if not old_path.is_file():
                entry["status"] = "old-missing"
                verify.append(entry)
                continue
            old = old_path.read_bytes()
            if len(old) != c["original_file_size"] or \
                    md5_hex(old) != c["original_file_md5"].lower():
                entry["status"] = "old-mismatch-vs-live-install"
                verify.append(entry)
                continue
            dest = work / "slices" / f"{r['index']:05d}.slice"
            if not dest.is_file():
                ok, detail = download_range_to_file(
                    c["bundle_url"], c["slice_offset"], c["slice_length"], dest,
                    retries=args.retries)
                if not ok:
                    entry["status"] = f"slice-download-failed:{detail}"
                    verify.append(entry)
                    continue
            sl = dest.read_bytes()
            entry["old_bytes"] = len(old)
            entry["slice_bytes"] = len(sl)
            try:
                disjoint = apply_slice(old, sl)
                entry["disjoint_md5_ok"] = md5_hex(disjoint) == c["planned_md5"].lower()
            except Exception as e:
                entry["disjoint_error"] = str(e)
            for chunk in (4096, 65536):
                try:
                    inplace = apply_slice(old, sl, inplace=True, chunk=chunk)
                    entry[f"inplace_md5_ok_chunk{chunk}"] = \
                        md5_hex(inplace) == c["planned_md5"].lower()
                except Exception as e:
                    entry[f"inplace_error_chunk{chunk}"] = str(e)
            entry["status"] = "checked"
            verify.append(entry)
            print(f"  VERIFY {entry}")

    report = dict(region=doc["region"], from_tag=doc["from_tag"],
                  to_tag=doc["to_tag"], cases_path=str(cases_path),
                  case_count=len(cases), aggregates=agg,
                  verify_apply=verify)
    out = Path(args.out) if args.out else \
        Path(__file__).resolve().parent / "inplace-stats.json"
    out.write_text(json.dumps(report, indent=1))
    # Per-slice detail name derives from the stats name, so a per-pair
    # run (--out inplace-stats-<pair>.json) writes
    # inplace-per-slice-<pair>.json beside it and can never overwrite
    # another pair's detail file (default: inplace-per-slice.json).
    detail_stem = out.stem.replace("stats", "per-slice", 1) \
        if "stats" in out.stem else "inplace-per-slice"
    detail_out = out.with_name(detail_stem + (out.suffix or ".json"))
    detail_out.write_text(json.dumps(results, indent=1))
    h = agg["hdiff13"]
    print(f"kinds={dict(kinds)}")
    print(f"hdiff13 total={h['total']} safe_files={len(safe)} "
          f"safe_fraction={agg['hdiff13']['safe_file_fraction']}")
    print(f"unsafe max_deficit p50={agg['max_deficit'].get('p50')} "
          f"threatened p50={agg['threatened_bytes'].get('p50')} "
          f"journal_fraction_all p50={agg['journal_fraction_all'].get('p50')}")
    print(f"[done] wrote {out} and {detail_out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
