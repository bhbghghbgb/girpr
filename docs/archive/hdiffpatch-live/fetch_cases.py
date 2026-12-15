#!/usr/bin/env python3
"""Enumerate from->to patch cases and fetch what the experiments need.

Shared by the bundle-streaming and in-place experiments (see README.md).
Default work is tiny: branch JSON, patch-build JSON, patch manifests, and
per-slice Range *heads* (<=4 KiB). Whole slices/bundles download only on
request.

Network fetches (heads, whole slices, whole bundles) run in parallel
(--workers, default 16) with per-request retry/backoff in common.py
(--retries, default 3 retries after the first attempt). One case's
failure is recorded in the stats, never fatal to the run; cached heads
whose parsed header matches the case (new/old sizes vs the manifest)
are reused on reruns (--refresh-heads forces a refetch) — the size
match alone is not trusted, so a changed case selection cannot reuse
a shifted index's head. --grab-old stays sequential: it is local
disk hashing/copying,
not network.

Examples (run from this directory):
  python fetch_cases.py                      # manifests only -> cases.json
  python fetch_cases.py --head-probe         # + slice heads cached in workdir
  python fetch_cases.py --max-cases 20 --head-probe --download-slices
  python fetch_cases.py --grab-old --install-dir "E:\\...\\Genshin Impact game"
Bundles download (whole-object, MD5-verified) only with --download-bundles;
that is gigabytes for a full 7.2.0->7.3.0 pair — slice Range is the default.
"""
import argparse
import concurrent.futures
import datetime
import json
import shutil
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import (DEFAULT_INSTALL, DEFAULT_WORKDIR, MAGIC,
                    download_range_to_file, fetch_patch_cases, http_range,
                    md5_file, parse_header)

HEAD_BYTES = 4096


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--region", default="hk4e_global")
    ap.add_argument("--from-tag", default="7.2.0")
    ap.add_argument("--package", default="pre_download",
                    help="pre_download (to-tag is the predownload tag) or main")
    ap.add_argument("--manifests", default="game",
                    help="comma list: game, en-us, ja-jp, ko-kr, zh-cn, all")
    ap.add_argument("--workdir", default=str(DEFAULT_WORKDIR))
    ap.add_argument("--install-dir", default=DEFAULT_INSTALL)
    ap.add_argument("--max-cases", type=int, default=0,
                    help="0 = all cases for the from-tag")
    ap.add_argument("--max-bundles", type=int, default=0,
                    help="only cases in the first N distinct bundles (plan order)")
    ap.add_argument("--head-probe", action="store_true",
                    help="Range-fetch and cache the head of every selected slice")
    ap.add_argument("--download-slices", action="store_true",
                    help="Range-download whole slices for selected cases")
    ap.add_argument("--download-bundles", action="store_true",
                    help="download whole bundle objects (MD5-verified); big!")
    ap.add_argument("--grab-old", action="store_true",
                    help="verify+copy old files for selected cases from install")
    ap.add_argument("--out", default="",
                    help="cases.json path (default <workdir>/cases.json)")
    ap.add_argument("--workers", type=int, default=16,
                    help="parallel network fetch workers (default 16)")
    ap.add_argument("--retries", type=int, default=3,
                    help="retries per Range request after the first attempt")
    ap.add_argument("--refresh-heads", action="store_true",
                    help="refetch slice heads even when a cached head exists")
    args = ap.parse_args()
    if args.workers < 1 or args.retries < 0:
        ap.error("--workers must be >= 1 and --retries >= 0")

    fields = (None,) if args.manifests == "all" else \
        tuple(x.strip() for x in args.manifests.split(",") if x.strip())
    work = Path(args.workdir)
    work.mkdir(parents=True, exist_ok=True)

    doc = fetch_patch_cases(args.region, args.from_tag, args.package, fields)
    print(f"{args.region} {args.from_tag} -> {doc['to_tag']} "
          f"build={doc['build_id']} manifests={doc['manifests']}")
    print(f"cases={len(doc['cases'])} bundles={len(doc['bundles'])} "
          f"bundle_bytes={sum(b['bundle_size'] for b in doc['bundles'])}")

    cases = doc["cases"]
    if args.max_bundles:
        keep = []
        seen = []
        for c in cases:
            if c["bundle_id"] not in seen:
                seen.append(c["bundle_id"])
            if c["bundle_id"] in seen[:args.max_bundles]:
                keep.append(c)
        cases = keep
    if args.max_cases:
        cases = cases[:args.max_cases]
    doc["cases"] = cases
    keep_bundles = {c["bundle_id"] for c in cases}
    doc["bundles"] = [b for b in doc["bundles"] if b["bundle_id"] in keep_bundles]
    print(f"selected cases={len(cases)} bundles={len(doc['bundles'])}")

    heads_dir = work / "heads"
    slices_dir = work / "slices"
    stats = dict(heads_ok=0, heads_cached=0, heads_http200=0, heads_fail=0,
                 slices_ok=0, slices_fail=0, old_ok=0, old_mismatch=0,
                 old_missing=0, bundles_ok=0, bundles_fail=0)
    old_report = []

    def tag_of(i):
        return f"{i + 1}/{len(cases)} {cases[i]['target_file']}"

    # --- slice heads: parallel Range fetches, cached heads reused ---
    if args.head_probe:
        def fetch_head(i_c):
            i, c = i_c
            n = min(HEAD_BYTES, c["slice_length"])
            hf = heads_dir / f"{i:05d}.head"
            if not args.refresh_heads and hf.is_file() \
                    and hf.stat().st_size == n:
                try:
                    data = hf.read_bytes()
                except OSError as e:
                    return i, 0, b"", str(e)
                # Validate content, not just length: a changed case
                # selection shifts indices, and another case's head
                # of the same length must not be reused for this one.
                # HDIFF13 heads must parse with manifest-matching
                # sizes; literal heads (no magic) are accepted only
                # for no-old-declared cases (their exact bytes do not
                # affect any downstream statistic).
                if data[:8] == MAGIC:
                    try:
                        h = parse_header(data)
                        valid = (h["new_size"] == c["planned_size"]
                                 and h["old_size"] == c["original_file_size"])
                    except Exception:
                        valid = False
                else:
                    valid = not c["original_file_size"]
                if valid:
                    return i, 206, data, "cached"
            try:
                st, _h, data = http_range(c["bundle_url"], c["slice_offset"],
                                          n, retries=args.retries)
                return i, st, data, ""
            except Exception as e:  # network down after retries: record, don't die
                return i, 0, b"", str(e)

        heads_dir.mkdir(parents=True, exist_ok=True)
        done = 0
        with concurrent.futures.ThreadPoolExecutor(
                max_workers=args.workers) as ex:
            for fut in concurrent.futures.as_completed(
                    [ex.submit(fetch_head, ic) for ic in enumerate(cases)]):
                i, st, data, detail = fut.result()
                c = cases[i]
                n = min(HEAD_BYTES, c["slice_length"])
                c["head_http"] = st
                c["head_magic"] = data[:8].hex()
                if detail == "cached":
                    c["head_file"] = f"heads/{i:05d}.head"
                    stats["heads_cached"] += 1
                    stats["heads_ok"] += 1
                elif st == 206 and len(data) == n:
                    (heads_dir / f"{i:05d}.head").write_bytes(data)
                    c["head_file"] = f"heads/{i:05d}.head"
                    stats["heads_ok"] += 1
                elif st == 200:
                    stats["heads_http200"] += 1
                    print(f"  HEAD-200 (Range ignored): {tag_of(i)}")
                else:
                    stats["heads_fail"] += 1
                    suffix = f" ({detail})" if detail else ""
                    print(f"  HEAD FAIL http={st}{suffix}: {tag_of(i)}")
                done += 1
                if done % 200 == 0:
                    print(f"  heads {done}/{len(cases)}")

    # --- whole slices: parallel Range downloads, cached slices reused ---
    if args.download_slices:
        def fetch_slice(i_c):
            i, c = i_c
            dest = slices_dir / f"{i:05d}.slice"
            if dest.is_file() and dest.stat().st_size == c["slice_length"]:
                return i, True, "cached"
            ok, detail = download_range_to_file(
                c["bundle_url"], c["slice_offset"], c["slice_length"], dest,
                retries=args.retries)
            return i, ok, detail

        done = 0
        with concurrent.futures.ThreadPoolExecutor(
                max_workers=args.workers) as ex:
            for fut in concurrent.futures.as_completed(
                    [ex.submit(fetch_slice, ic) for ic in enumerate(cases)]):
                i, ok, detail = fut.result()
                c = cases[i]
                c["slice_file"] = f"slices/{i:05d}.slice" if ok else None
                c["slice_detail"] = detail
                stats["slices_ok" if ok else "slices_fail"] += 1
                if not ok:
                    print(f"  SLICE FAIL {detail}: {tag_of(i)}")
                done += 1
                if done % 200 == 0:
                    print(f"  slices {done}/{len(cases)}")

    # --- old files: local hashing/copying, stays sequential ---
    for i, c in enumerate(cases):
        tag = tag_of(i)
        if args.grab_old:
            rel = c["original_file_name"] or c["target_file"]
            src = Path(args.install_dir) / rel.replace("/", "\\")
            entry = dict(index=i, target_file=c["target_file"], old_rel=rel)
            if not c["original_file_size"]:
                entry["status"] = "no-old-declared"
            elif not src.is_file():
                entry["status"] = "missing"
                stats["old_missing"] += 1
            else:
                size_ok = src.stat().st_size == c["original_file_size"]
                md5_ok = size_ok and md5_file(src) == c["original_file_md5"].lower()
                entry["status"] = "ok" if md5_ok else "mismatch"
                entry["size_ok"] = size_ok
                entry["md5_ok"] = md5_ok
                if md5_ok:
                    stats["old_ok"] += 1
                    dest = work / "old" / rel.replace("/", "\\")
                    dest.parent.mkdir(parents=True, exist_ok=True)
                    if not dest.exists() or dest.stat().st_size != src.stat().st_size:
                        shutil.copyfile(src, dest)
                    entry["copied_to"] = f"old/{rel}"
                else:
                    stats["old_mismatch"] += 1
            old_report.append(entry)
            if entry["status"] != "ok":
                print(f"  OLD {entry['status']}: {tag} (old={rel})")

    if args.download_bundles:
        bdir = work / "bundles"
        bdir.mkdir(parents=True, exist_ok=True)

        def fetch_bundle(b):
            dest = bdir / b["bundle_id"]
            if dest.exists() and dest.stat().st_size == b["bundle_size"] \
                    and md5_file(dest) == b["bundle_md5"].lower():
                return b, True, "cached"
            ok, detail = download_range_to_file(
                b["bundle_url"], 0, b["bundle_size"], dest,
                retries=args.retries)
            if ok and md5_file(dest) == b["bundle_md5"].lower():
                return b, True, detail
            return b, False, detail

        with concurrent.futures.ThreadPoolExecutor(
                max_workers=args.workers) as ex:
            for fut in concurrent.futures.as_completed(
                    [ex.submit(fetch_bundle, b) for b in doc["bundles"]]):
                b, ok, detail = fut.result()
                if ok:
                    stats["bundles_ok"] += 1
                    if detail != "cached":
                        print(f"  BUNDLE ok {b['bundle_id']} ({b['bundle_size']} B)")
                else:
                    stats["bundles_fail"] += 1
                    print(f"  BUNDLE FAIL {detail} md5check: {b['bundle_id']}")

    doc["fetched_at"] = datetime.datetime.now(datetime.timezone.utc).isoformat()
    doc["selection"] = dict(max_cases=args.max_cases, max_bundles=args.max_bundles,
                            head_probe=args.head_probe,
                            download_slices=args.download_slices,
                            download_bundles=args.download_bundles,
                            grab_old=args.grab_old,
                            workers=args.workers, retries=args.retries,
                            refresh_heads=args.refresh_heads)
    doc["fetch_stats"] = stats
    doc["old_report"] = old_report
    out = Path(args.out) if args.out else work / "cases.json"
    out.write_text(json.dumps(doc, indent=1, ensure_ascii=False))
    print(f"stats={stats}")
    print(f"[done] wrote {out} (workdir={work})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
