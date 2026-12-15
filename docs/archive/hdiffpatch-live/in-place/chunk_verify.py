#!/usr/bin/env python3
"""Verify-apply for pairs whose old version is not installed locally.

For 7.1.0-origin pairs there is no 7.1.0 install on this machine, so
the old bytes for a few small picks are fetched from the Sophon chunk
system instead: getBuild(tag=7.1.0) -> game chunk manifest (zstd,
MD5-checksummed, parsed here; cached under the workdir) -> per-file
chunk list -> chunk objects at chunk_download.url_prefix + "/" + id
(zstd-decoded when compression=1) -> concatenated -> MD5-gated
against both the chunk manifest and the patch manifest's
original_file_md5. Then the whole patch slice is Range-downloaded
and the Python reference apply (common.apply_slice) runs disjoint
vs same-file (chunk 4096 and 65536) against the planned MD5 — the
same checks as analyze_covers --verify-apply, with the old file
sourced from chunks instead of a local install.

Picks: per verdict class, the smallest slices >= --min-slice-bytes
(default 256 KiB, so picks are substantive, not 43-byte trivia)
whose declared old file is <= --max-old-bytes (default 4 MiB, i.e.
a handful of chunks). Downloads stay in the workdir; only the small
results JSON belongs in the tree.

Usage:
  python chunk_verify.py --per-slice inplace-per-slice-<pair>.json \
      --cases <workdir>/cases.json --workdir <pair-workdir> \
      --out chunk-verify-<pair>.json
"""
import argparse
import hashlib
import json
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from common import (DEFAULT_WORKDIR, REGIONS, _i, _s, apply_slice,
                    download_range_to_file, get_package, http_get,
                    parse_fields, sophon_url)


def md5_hex(data: bytes):
    return hashlib.md5(data).hexdigest()


def clean_rel(p):
    p = p.replace("\\", "/")
    while p.startswith("./"):
        p = p[2:]
    return p


def parse_chunk_manifest(raw):
    """SophonChunkManifest -> {rel: file dict with chunks[]}."""
    files = {}
    for _wt, fbuf in parse_fields(raw).get(1, []):
        f = parse_fields(fbuf)
        if _i(f, 3) == 0x40:  # folder entry
            continue
        chunks = []
        for _w2, cbuf in f.get(2, []):
            c = parse_fields(cbuf)
            chunks.append(dict(
                id=_s(c, 1), uncompressed_md5=_s(c, 2),
                offset=_i(c, 3), compressed_size=_i(c, 4),
                uncompressed_size=_i(c, 5)))
        files[clean_rel(_s(f, 1))] = dict(
            rel=clean_rel(_s(f, 1)), size=_i(f, 4), md5=_s(f, 5),
            chunks=chunks)
    return files


def load_chunk_manifest(tag, package, cache_dir: Path):
    """7.1.0 game chunk manifest (+ chunk_download info), cached."""
    cache_dir.mkdir(parents=True, exist_ok=True)
    path = cache_dir / f"chunk-manifest-{tag}.json"
    if path.is_file():
        return json.loads(path.read_text())
    reg = REGIONS["hk4e_global"]
    pkg, _doc = get_package(reg, package)
    if pkg is None:
        raise RuntimeError(f"no {package} package")
    _st, _h, body = http_get(sophon_url(reg["sophon"], "getBuild", pkg, tag))
    data = json.loads(body).get("data") or {}
    entry = next(m for m in data.get("manifests") or []
                 if m.get("matching_field") == "game")
    mf = entry["manifest"]
    md = entry["manifest_download"]
    url = (md.get("url_prefix") or "").rstrip("/") + "/" + mf["id"]
    _st2, _h2, blob = http_get(url)
    from compression import zstd as py_zstd
    raw = py_zstd.decompress(blob) if blob[:4] == b"\x28\xb5\x2f\xfd" else blob
    checksum = mf.get("checksum") or ""
    if checksum and md5_hex(raw).lower() != checksum.lower():
        raise RuntimeError(f"chunk manifest md5 mismatch for tag {tag}")
    files = parse_chunk_manifest(raw)
    meta = dict(tag=tag, package=package, build_id=data.get("build_id"),
                manifest_id=mf["id"], checksum_ok=bool(checksum),
                chunk_download=entry.get("chunk_download") or {},
                file_count=len(files), files=files)
    path.write_text(json.dumps(meta))
    return meta


def fetch_old_via_chunks(meta, rel, expect_size, expect_md5):
    """Concatenated old bytes for one file, MD5-gated. (bytes, entry)"""
    f = meta["files"].get(clean_rel(rel))
    if f is None:
        return None, dict(status="not-in-chunk-manifest")
    if f["size"] != expect_size or f["md5"].lower() != expect_md5.lower():
        return None, dict(status="chunk-manifest-vs-patch-manifest-mismatch",
                          chunk_manifest_size=f["size"],
                          chunk_manifest_md5=f["md5"])
    cd = meta["chunk_download"]
    prefix = (cd.get("url_prefix") or "").rstrip("/")
    suffix = cd.get("url_suffix") or ""
    compressed = cd.get("compression", 0) == 1
    parts = []
    total_compressed = 0
    for ch in sorted(f["chunks"], key=lambda c: c["offset"]):
        _st, _h, blob = http_get(prefix + "/" + ch["id"] + suffix)
        total_compressed += len(blob)
        if compressed:
            from compression import zstd as py_zstd
            dec = py_zstd.decompress(blob) if blob[:4] == b"\x28\xb5\x2f\xfd" else blob
        else:
            dec = blob
        if len(dec) != ch["uncompressed_size"] \
                or md5_hex(dec).lower() != ch["uncompressed_md5"].lower():
            return None, dict(status=f"chunk-decode-mismatch:{ch['id']}")
        parts.append(dec)
    old = b"".join(parts)
    if len(old) != expect_size or md5_hex(old).lower() != expect_md5.lower():
        return None, dict(status="old-md5-mismatch-after-concat")
    return old, dict(status="fetched", chunks=len(f["chunks"]),
                     chunk_bytes_compressed=total_compressed)


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--per-slice", required=True)
    ap.add_argument("--cases", required=True)
    ap.add_argument("--workdir", default=str(DEFAULT_WORKDIR),
                    help="pair workdir (slice cache lives here)")
    ap.add_argument("--out", required=True)
    ap.add_argument("--count", type=int, default=2,
                    help="picks per verdict class (default 2)")
    ap.add_argument("--min-slice-bytes", type=int, default=256 << 10)
    ap.add_argument("--max-old-bytes", type=int, default=4 << 20)
    ap.add_argument("--tag", default="7.1.0")
    ap.add_argument("--package", default="pre_download",
                    help="package used for the getBuild tag probe")
    ap.add_argument("--cache-dir", default="",
                    help="chunk-manifest cache dir (default "
                         "<DEFAULT_WORKDIR>/chunk-cache-<tag>)")
    args = ap.parse_args()
    work = Path(args.workdir)
    cache_dir = Path(args.cache_dir) if args.cache_dir else \
        DEFAULT_WORKDIR / f"chunk-cache-{args.tag}"

    rows = json.loads(Path(args.per_slice).read_text())
    cases = json.loads(Path(args.cases).read_text())["cases"]
    meta = load_chunk_manifest(args.tag, args.package, cache_dir)
    print(f"chunk manifest tag={meta['tag']} build={meta['build_id']} "
          f"manifest={meta['manifest_id']} files={meta['file_count']} "
          f"chunk_prefix={meta['chunk_download'].get('url_prefix')}")

    hd = [r for r in rows if r.get("kind") == "hdiff13" and "safe" in r]

    def eligible(r):
        return (r["slice_length"] >= args.min_slice_bytes
                and 0 < r["original_file_size"] <= args.max_old_bytes
                and r.get("old_size") == r["original_file_size"])

    picks = (sorted([r for r in hd if r["safe"] and eligible(r)],
                    key=lambda r: r["slice_length"])[:args.count]
             + sorted([r for r in hd if not r["safe"] and eligible(r)],
                      key=lambda r: r["slice_length"])[:args.count])

    out = []
    for r in picks:
        c = cases[r["index"]]
        rel = c["original_file_name"] or c["target_file"]
        entry = dict(index=r["index"], target_file=r["target_file"],
                     verdict=r["verdict"], old_rel=rel,
                     slice_bytes=r["slice_length"],
                     planned_bytes=r["planned_size"],
                     cover_count=r["cover_count"],
                     threatened_bytes=r["threatened_bytes"],
                     max_deficit=r["max_deficit"],
                     first_unsafe=r["first_unsafe"])
        t0 = time.time()
        old, info = fetch_old_via_chunks(meta, rel, c["original_file_size"],
                                         c["original_file_md5"])
        entry.update(info)
        if old is None:
            out.append(entry)
            print(entry, flush=True)
            continue
        dest = work / "slices" / f"{r['index']:05d}.slice"
        if not (dest.is_file() and dest.stat().st_size == c["slice_length"]):
            ok, detail = download_range_to_file(
                c["bundle_url"], c["slice_offset"], c["slice_length"], dest)
            if not ok:
                entry["status"] = f"slice-download-failed:{detail}"
                out.append(entry)
                print(entry, flush=True)
                continue
        sl = dest.read_bytes()
        entry["old_bytes"] = len(old)
        try:
            entry["disjoint_md5_ok"] = md5_hex(apply_slice(old, sl)) == \
                c["planned_md5"].lower()
        except Exception as e:
            entry["disjoint_error"] = str(e)
        for chunk in (4096, 65536):
            try:
                entry[f"inplace_md5_ok_chunk{chunk}"] = md5_hex(
                    apply_slice(old, sl, inplace=True, chunk=chunk)) == \
                    c["planned_md5"].lower()
            except Exception as e:
                entry[f"inplace_error_chunk{chunk}"] = str(e)
        entry["status"] = "checked"
        entry["seconds"] = round(time.time() - t0, 2)
        out.append(entry)
        print(entry, flush=True)

    Path(args.out).write_text(json.dumps(out, indent=1))
    print(f"[done] wrote {args.out} ({len(out)} picks)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
