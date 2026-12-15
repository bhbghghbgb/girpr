#!/usr/bin/env python3
"""Enumerate from->to patch cases and fetch what the experiments need.

Shared by the bundle-streaming and in-place experiments (see README.md).
Default work is tiny: branch JSON, patch-build JSON, patch manifests, and
per-slice Range *heads* (<=4 KiB). Whole slices/bundles download only on
request.

Examples (run from this directory):
  python fetch_cases.py                      # manifests only -> cases.json
  python fetch_cases.py --head-probe         # + slice heads cached in workdir
  python fetch_cases.py --max-cases 20 --head-probe --download-slices
  python fetch_cases.py --grab-old --install-dir "E:\\...\\Genshin Impact game"
Bundles download (whole-object, MD5-verified) only with --download-bundles;
that is gigabytes for a full 7.2.0->7.3.0 pair — slice Range is the default.
"""
import argparse
import datetime
import json
import shutil
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import (DEFAULT_INSTALL, DEFAULT_WORKDIR, download_range_to_file,
                    fetch_patch_cases, http_range, md5_file)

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
    args = ap.parse_args()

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
    stats = dict(heads_ok=0, heads_http200=0, heads_fail=0,
                 slices_ok=0, slices_fail=0, old_ok=0, old_mismatch=0,
                 old_missing=0, bundles_ok=0, bundles_fail=0)
    old_report = []
    for i, c in enumerate(cases):
        tag = f"{i + 1}/{len(cases)} {c['target_file']}"
        if args.head_probe:
            n = min(HEAD_BYTES, c["slice_length"])
            st, _h, data = http_range(c["bundle_url"], c["slice_offset"], n)
            c["head_http"] = st
            c["head_magic"] = data[:8].hex()
            if st == 206 and len(data) == n:
                heads_dir.mkdir(parents=True, exist_ok=True)
                (heads_dir / f"{i:05d}.head").write_bytes(data)
                c["head_file"] = f"heads/{i:05d}.head"
                stats["heads_ok"] += 1
            elif st == 200:
                stats["heads_http200"] += 1
                print(f"  HEAD-200 (Range ignored): {tag}")
            else:
                stats["heads_fail"] += 1
                print(f"  HEAD FAIL http={st}: {tag}")
        if args.download_slices:
            dest = slices_dir / f"{i:05d}.slice"
            if dest.exists() and dest.stat().st_size == c["slice_length"]:
                stats["slices_ok"] += 1
            else:
                ok, detail = download_range_to_file(
                    c["bundle_url"], c["slice_offset"], c["slice_length"], dest)
                c["slice_file"] = f"slices/{i:05d}.slice" if ok else None
                c["slice_detail"] = detail
                stats["slices_ok" if ok else "slices_fail"] += 1
                if not ok:
                    print(f"  SLICE FAIL {detail}: {tag}")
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
        for b in doc["bundles"]:
            dest = bdir / b["bundle_id"]
            if dest.exists() and dest.stat().st_size == b["bundle_size"] \
                    and md5_file(dest) == b["bundle_md5"].lower():
                stats["bundles_ok"] += 1
                continue
            ok, detail = download_range_to_file(b["bundle_url"], 0,
                                                 b["bundle_size"], dest)
            if ok and md5_file(dest) == b["bundle_md5"].lower():
                stats["bundles_ok"] += 1
                print(f"  BUNDLE ok {b['bundle_id']} ({b['bundle_size']} B)")
            else:
                stats["bundles_fail"] += 1
                print(f"  BUNDLE FAIL {detail} md5check: {b['bundle_id']}")

    doc["fetched_at"] = datetime.datetime.now(datetime.timezone.utc).isoformat()
    doc["selection"] = dict(max_cases=args.max_cases, max_bundles=args.max_bundles,
                            head_probe=args.head_probe,
                            download_slices=args.download_slices,
                            download_bundles=args.download_bundles,
                            grab_old=args.grab_old)
    doc["fetch_stats"] = stats
    doc["old_report"] = old_report
    out = Path(args.out) if args.out else work / "cases.json"
    out.write_text(json.dumps(doc, indent=1, ensure_ascii=False))
    print(f"stats={stats}")
    print(f"[done] wrote {out} (workdir={work})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
