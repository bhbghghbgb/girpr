#!/usr/bin/env python3
"""Byte-level spot check of the gate-(c) manifest-identity proxy
for 7.1.0-origin pairs (no local 7.1 install exists).

For a small subset of cases needing a source (declared original
>0), reconstruct the old file byte-for-byte from the Sophon chunk
system (7.1.0 chunk manifest cached in the workdir:
chunk objects at chunk_download.url_prefix + "/" + id, zstd-decoded
when compression=1, assembled in offset order — the method of
in-place/chunk_verify.py) and MD5-verify the assembled bytes
against BOTH the patch manifest's declared original (md5, size)
and the 7.1 chunk manifest's file entry (the proxy's basis).
Picks: distinct sources, declared old size <=4 MiB, slice >=256 KiB,
smallest slices first, <=10 per pair (--per-pair). Reconstructed
bytes (kilobytes) stay in the workdir; only the small JSON is
committed. Network: chunk object GETs with retry via common.http_get.
"""
import argparse
import hashlib
import json
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import DEFAULT_WORKDIR, http_get
from worthy_fraction import clean_rel, load_chunk_manifest_json

MIB = 1048576


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--workdir", default=str(DEFAULT_WORKDIR))
    ap.add_argument("--per-pair", type=int, default=10)
    ap.add_argument("--max-old-mib", type=float, default=4.0)
    ap.add_argument("--min-slice-kib", type=float, default=256.0)
    ap.add_argument("--out", default="")
    args = ap.parse_args()
    work = Path(args.workdir)
    t0 = time.time()
    meta = load_chunk_manifest_json(
        work / "chunk-cache-7.1.0" / "chunk-manifest-7.1.0.json")
    raw_meta = json.loads(
        (work / "chunk-cache-7.1.0" / "chunk-manifest-7.1.0.json")
        .read_text())
    cd = raw_meta.get("chunk_download") or {}
    prefix = (cd.get("url_prefix") or "").rstrip("/")
    suffix = cd.get("url_suffix") or ""
    compressed = cd.get("compression", 0) == 1
    from compression import zstd as py_zstd
    out_dir = work / "spot-check-proxy"
    out_dir.mkdir(parents=True, exist_ok=True)

    results = []
    for pair in ("7.1-to-7.2", "7.1-to-7.3"):
        doc = json.loads((work / pair / "cases.json").read_text())
        seen = {}
        for c in doc["cases"]:
            if not c["original_file_size"]:
                continue
            if c["slice_length"] < args.min_slice_kib * 1024:
                continue
            if c["original_file_size"] > args.max_old_mib * MIB:
                continue
            srel = clean_rel(c["original_file_name"] or c["target_file"])
            prev = seen.get(srel)
            if prev is None or c["slice_length"] < prev["slice_length"]:
                seen[srel] = c
        picks = sorted(seen.values(),
                       key=lambda c: c["slice_length"])[:args.per_pair]
        for c in picks:
            srel = clean_rel(c["original_file_name"] or c["target_file"])
            entry = meta["files"].get(srel)
            rec = dict(pair=pair, file=c["target_file"], source_rel=srel,
                       declared_size=c["original_file_size"],
                       declared_md5=c["original_file_md5"],
                       slice_length=c["slice_length"])
            if entry is None:
                rec["status"] = "not-in-7.1-chunk-manifest"
                results.append(rec)
                continue
            rec["manifest_size"] = entry["size"]
            rec["manifest_md5"] = entry["md5"]
            rec["proxy_verdict"] = (
                "ok" if entry["size"] == c["original_file_size"]
                and entry["md5"].lower() == c["original_file_md5"].lower()
                else "mismatch")
            parts = []
            chunk_ok = True
            for ch in sorted(entry["chunks"], key=lambda x: x["offset"]):
                _st, _h, blob = http_get(prefix + "/" + ch["id"] + suffix,
                                         retries=3)
                data = py_zstd.decompress(blob) if compressed else blob
                if len(data) != ch["uncompressed_size"] or \
                        hashlib.md5(data).hexdigest().lower() != \
                        ch["uncompressed_md5"].lower():
                    chunk_ok = False
                parts.append(data)
            blob = b"".join(parts)
            dest = out_dir / f"{pair}-{srel.replace('/', '_')}"
            dest.write_bytes(blob)
            digest = hashlib.md5(blob).hexdigest()
            rec.update(
                chunks=len(entry["chunks"]), chunks_md5_ok=chunk_ok,
                assembled_size=len(blob), assembled_md5=digest,
                bytes_match_declared=(
                    len(blob) == c["original_file_size"]
                    and digest.lower() == c["original_file_md5"].lower()),
                bytes_match_manifest=(
                    len(blob) == entry["size"]
                    and digest.lower() == entry["md5"].lower()))
            rec["status"] = ("ok" if rec["bytes_match_declared"]
                             and rec["bytes_match_manifest"] and chunk_ok
                             else "MISMATCH")
            results.append(rec)
            print(f"{pair} {rec['status']} {srel} "
                  f"size={len(blob)} chunks={len(entry['chunks'])}")

    summary = dict(
        method=("reconstruct old files from 7.1.0 Sophon chunks "
                "(zstd, offset order), MD5 per chunk + whole file vs "
                "declared original and vs 7.1 chunk-manifest entry"),
        chunk_download=cd, picks=len(results),
        ok=sum(1 for r in results if r.get("status") == "ok"),
        wall_seconds=round(time.time() - t0, 1),
        results=results)
    out = Path(args.out) if args.out else \
        Path(__file__).resolve().parent / "spot-check-proxy.json"
    out.write_text(json.dumps(summary, indent=1))
    print(f"[done] {summary['ok']}/{summary['picks']} ok "
          f"in {summary['wall_seconds']}s wrote {out}")
    return 0 if summary["ok"] == summary["picks"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
