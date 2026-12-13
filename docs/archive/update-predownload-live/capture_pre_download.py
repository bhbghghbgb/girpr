"""Minimal read-only live probe: getGameBranches + getPatchBuild + patch manifests.

Adapted copy (2026-12-14) of the temp-dir probe that produced the
2026-12-14 girpr update/predownload measurements, kept here so a future
`pre_download` appearance can be captured with the same metadata-only
bounds. Downloads only: branch JSON, patch-build JSON, patch manifest
blobs (zstd, small), and 16-byte Range samples of patch-bundle slices.
Never downloads a whole patch bundle. Outputs summary JSON + raw saved
artifacts in ./out (beside this script). Frozen tooling, not maintained
living code: expect dated endpoints; re-verify before trusting a rerun.
"""
import datetime
import json, sys, urllib.request, urllib.parse, urllib.error
from collections import defaultdict, Counter
from pathlib import Path
from compression import zstd as py_zstd

OUT = Path(__file__).resolve().parent / "out"
OUT.mkdir(parents=True, exist_ok=True)
UA = ("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 "
      "(KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36")

REGIONS = {
    "hk4e_global": dict(
        hyp="https://sg-hyp-api.hoyoverse.com/hyp/hyp-connect/api",
        sophon="https://sg-downloader-api.hoyoverse.com/downloader/sophon_chunk/api",
        launcher="VYTpXlbWo8", game="gopR6Cufr3"),
    "hk4e_cn": dict(
        hyp="https://hyp-api.mihoyo.com/hyp/hyp-connect/api",
        sophon="https://downloader-api.mihoyo.com/downloader/sophon_chunk/api",
        launcher="jGHBHlcOq1", game="1Z8W5NHUQb"),
}

def req(url, *, method="GET", headers=None, timeout=60):
    h = {"User-Agent": UA, "Accept": "application/json, text/plain, */*"}
    if headers: h.update(headers)
    r = urllib.request.Request(url, method=method, headers=h)
    with urllib.request.urlopen(r, timeout=timeout) as resp:
        return resp.status, dict(resp.headers), resp.read()

def req_range_sample(url, start, length=16):
    """Return (status, headers-subset, first bytes). Stream-safe: reads at most
    length+8 bytes then closes."""
    h = {"User-Agent": UA, "Accept": "*/*", "Range": f"bytes={start}-{start+length-1}"}
    r = urllib.request.Request(url, method="GET", headers=h)
    try:
        resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e:
        return e.code, {}, b""
    with resp:
        data = resp.read(length + 8)
        hdrs = {k: resp.headers.get(k) for k in
                ("Content-Range", "Content-Length", "Accept-Ranges") if resp.headers.get(k)}
        return resp.status, hdrs, data

# --- generic protobuf wire parser (mirrors docs/archive probe common.py) ---
def read_varint(buf, pos):
    result = 0; shift = 0
    while pos < len(buf):
        b = buf[pos]; pos += 1
        result |= (b & 0x7F) << shift
        if b < 0x80: return result, pos
        shift += 7
        if shift > 70: break
    raise ValueError("bad varint")

def parse_fields(buf):
    fields = defaultdict(list); pos = 0
    while pos < len(buf):
        try: tag, pos = read_varint(buf, pos)
        except ValueError: break
        fn, wt = tag >> 3, tag & 7
        if fn == 0: break
        if wt == 0: val, pos = read_varint(buf, pos)
        elif wt == 1: val = buf[pos:pos+8]; pos += 8
        elif wt == 2:
            ln, pos = read_varint(buf, pos)
            if pos + ln > len(buf): break
            val = buf[pos:pos+ln]; pos += ln
        elif wt == 5: val = buf[pos:pos+4]; pos += 4
        else: break
        fields[fn].append((wt, val))
    return dict(fields)

def s(fields, n, default=""):
    v = fields.get(n)
    if not v: return default
    x = v[0][1]
    return x.decode("utf-8", "replace") if isinstance(x, bytes) else str(x)

def i(fields, n, default=0):
    v = fields.get(n)
    return v[0][1] if v and isinstance(v[0][1], int) else default

def parse_patch_manifest(raw):
    root = parse_fields(raw)
    files = []
    for _wt, fbuf in root.get(1, []):
        f = parse_fields(fbuf)
        infos = []
        for _w2, ibuf in f.get(4, []):
            inf = parse_fields(ibuf)
            pbuf = None
            for _w3, b in inf.get(2, []):
                pbuf = parse_fields(b)
            if pbuf is None: continue
            infos.append(dict(
                tag=s(inf, 1), patch_id=s(pbuf, 1), patch_tag=s(pbuf, 2),
                build_id=s(pbuf, 3), patch_file_size=i(pbuf, 4),
                patch_file_md5=s(pbuf, 5), patch_offset=i(pbuf, 6),
                patch_length=i(pbuf, 7), original_file_name=s(pbuf, 8),
                original_file_size=i(pbuf, 9), original_file_md5=s(pbuf, 10)))
        files.append(dict(file=s(f, 1), size=i(f, 2), md5=s(f, 3), infos=infos))
    deletes = []
    for _wt, tbuf in root.get(2, []):
        t = parse_fields(tbuf)
        names = []
        for _w2, cbuf in t.get(2, []):
            c = parse_fields(cbuf)
            for _w3, dbuf in c.get(1, []):
                d = parse_fields(dbuf)
                names.append(dict(file=s(d, 1), size=i(d, 2), md5=s(d, 3)))
        deletes.append(dict(tag=s(t, 1), files=names))
    return dict(files=files, deletes=deletes,
                compress_mode=i(root, 3), files_with_patches=sum(1 for f in files if f["infos"]))

def sophon_url(base, ep, pkg):
    q = urllib.parse.urlencode({"branch": pkg.get("branch",""), "package_id": pkg.get("package_id",""),
                                "password": pkg.get("password","")})
    return f"{base}/{ep}?{q}"

def probe_region(name, reg):
    print(f"\n===== {name} =====")
    result = {"region": name}
    q = urllib.parse.urlencode({"launcher_id": reg["launcher"], "language": "en-us",
                                "game_ids[]": reg["game"]}, safe="[]")
    st, _h, body = req(f"{reg['hyp']}/getGameBranches?{q}")
    branches = json.loads(body)
    (OUT / f"{name}.branches.json").write_bytes(body)
    blist = ((branches.get("data") or {}).get("game_branches") or [])
    result["branches_http"] = st
    result["branch_count"] = len(blist)
    pkgs = {}
    for b in blist:
        if not isinstance(b, dict): continue
        for key in ("main", "pre_download"):
            p = b.get(key)
            if isinstance(p, dict) and p.get("package_id"):
                pkgs[key] = p
                print(f"[{key}] tag={p.get('tag')} diff_tags={p.get('diff_tags')} branch={p.get('branch')}")
    result["packages"] = {k: {"tag": v.get("tag"), "diff_tags": v.get("diff_tags"),
                              "branch": v.get("branch")} for k, v in pkgs.items()}

    for key, pkg in pkgs.items():
        url = sophon_url(reg["sophon"], "getPatchBuild", pkg)
        try:
            st, _h, body = req(url, method="POST")
        except urllib.error.HTTPError as e:
            result[f"patchbuild_{key}"] = {"http": e.code}
            print(f"[getPatchBuild:{key}] HTTP {e.code}")
            continue
        (OUT / f"{name}.patchbuild.{key}.json").write_bytes(body)
        try:
            pb = json.loads(body)
        except Exception as e:
            result[f"patchbuild_{key}"] = {"http": st, "parse_error": str(e), "bytes": len(body)}
            continue
        data = pb.get("data") or {}
        mans = data.get("manifests") or []
        info = {"http": st, "retcode": pb.get("retcode"), "build_id": data.get("build_id"),
                "patch_id": data.get("patch_id"), "tag": data.get("tag"),
                "manifest_count": len(mans), "manifests": []}
        print(f"[getPatchBuild:{key}] retcode={pb.get('retcode')} build={data.get('build_id')} "
              f"patch={data.get('patch_id')} tag={data.get('tag')} manifests={len(mans)} bytes={len(body)}")
        samples = []  # (kind, bundle_url, offset, length, file)
        for m in mans:
            mf = m.get("manifest") or {}
            dd = m.get("diff_download") or {}
            md = m.get("manifest_download") or {}
            minfo = {"matching_field": m.get("matching_field"), "category_id": m.get("category_id"),
                     "diff_download": dd, "stats_keys": (list((m.get("stats") or {}).keys())
                     if isinstance(m.get("stats"), dict) else m.get("stats")),
                     "manifest_id": mf.get("id")}
            info["manifests"].append(minfo)
            print(f"  field={m.get('matching_field')} diff_compression={dd.get('compression')} "
                  f"enc={dd.get('encryption')} stats={str(m.get('stats'))[:160]}")
            # fetch patch manifest blob (small)
            murl = (md.get("url_prefix") or "").rstrip("/") + "/" + (mf.get("id") or "")
            try:
                st2, _h2, blob = req(murl)
            except Exception as e:
                minfo["fetch_error"] = str(e); continue
            (OUT / f"{name}.patchmanifest.{key}.{m.get('matching_field')}.zst").write_bytes(blob)
            try:
                raw = py_zstd.decompress(blob) if blob[:4] == b"\x28\xb5\x2f\xfd" else blob
            except Exception as e:
                minfo["zstd_error"] = str(e); continue
            pm = parse_patch_manifest(raw)
            minfo["blob_bytes"] = len(blob); minfo["raw_bytes"] = len(raw)
            minfo["file_count"] = len(pm["files"])
            minfo["files_with_patches"] = pm["files_with_patches"]
            minfo["compress_mode"] = pm["compress_mode"]
            bundles = {}
            tag_counter = Counter(); kind_counter = Counter()
            slice_len_by_kind = Counter(); slice_len_by_tag = Counter()
            renames = []
            for f in pm["files"]:
                for inf in f["infos"]:
                    tag_counter[inf["tag"]] += 1
                    kind = "Patch" if inf["original_file_name"] else "CopyOver"
                    kind_counter[kind] += 1
                    slice_len_by_kind[kind] += inf["patch_length"]
                    slice_len_by_tag[inf["tag"]] += inf["patch_length"]
                    b = bundles.setdefault(inf["patch_id"], dict(
                        patch_file_size=inf["patch_file_size"], patch_file_md5=inf["patch_file_md5"],
                        slices=0, slice_bytes=0, min_off=None, max_end=0))
                    b["slices"] += 1; b["slice_bytes"] += inf["patch_length"]
                    b["min_off"] = inf["patch_offset"] if b["min_off"] is None else min(b["min_off"], inf["patch_offset"])
                    b["max_end"] = max(b["max_end"], inf["patch_offset"] + inf["patch_length"])
                    if inf["original_file_name"] and inf["original_file_name"] != f["file"]:
                        renames.append((inf["original_file_name"], f["file"], inf["tag"]))
                    if len(samples) < 4000:
                        samples.append((kind, inf["tag"], (dd.get("url_prefix") or "").rstrip("/") + "/" + inf["patch_id"],
                                        inf["patch_offset"], inf["patch_length"], f["file"]))
            bundle_list = [dict(id=k, **v) for k, v in bundles.items()]
            minfo["bundles"] = bundle_list
            minfo["bundle_count"] = len(bundle_list)
            minfo["bundle_total_file_size"] = sum(b["patch_file_size"] for b in bundle_list)
            minfo["bundle_slice_bytes_total"] = sum(b["slice_bytes"] for b in bundle_list)
            minfo["tags"] = dict(tag_counter)
            minfo["kinds"] = dict(kind_counter)
            minfo["slice_len_by_kind"] = dict(slice_len_by_kind)
            minfo["slice_len_by_tag"] = dict(slice_len_by_tag)
            minfo["rename_count"] = len(renames)
            minfo["renames_sample"] = renames[:10]
            minfo["delete_tags"] = {d["tag"]: len(d["files"]) for d in pm["deletes"]}
            print(f"    files={len(pm['files'])} with_patch={pm['files_with_patches']} "
                  f"compress_mode={pm['compress_mode']} bundles={len(bundle_list)} "
                  f"bundle_bytes={minfo['bundle_total_file_size']} slice_bytes={minfo['bundle_slice_bytes_total']} "
                  f"kinds={dict(kind_counter)} tags={dict(tag_counter)} deletes={minfo['delete_tags']}")
            # ---- tiny Range header samples: first Patch + first CopyOver per tag ----
            seen = set(); range_results = []
            for kind, tag, burl, off, ln, fname in samples:
                rk = (kind, tag)
                if rk in seen: continue
                seen.add(rk)
                st3, hdrs, head = req_range_sample(burl, off, 16)
                magic = head[:8].hex()
                named = ("zstd-frame" if head[:4] == b"\x28\xb5\x2f\xfd" else
                         "HDIFF" if head[:5] == b"HDIFF" else
                         "gzip" if head[:2] == b"\x1f\x8b" else "other")
                entry = dict(kind=kind, tag=tag, http=st3, headers=hdrs,
                             slice_offset=off, slice_length=ln, file=fname,
                             head_hex=magic, magic=named)
                range_results.append(entry)
                print(f"    RANGE {kind} tag={tag} off={off} len={ln} -> HTTP {st3} {hdrs} magic={named} head={magic}")
            minfo["range_samples"] = range_results
        result[f"patchbuild_{key}"] = info
    return result

def main():
    print(f"probe_utc={datetime.datetime.now(datetime.timezone.utc).isoformat()}")
    names = sys.argv[1:] or ["hk4e_global", "hk4e_cn"]
    out = {}
    for n in names:
        out[n] = probe_region(n, REGIONS[n])
    p = OUT / "probe_summary.json"
    p.write_text(json.dumps(out, indent=2, ensure_ascii=False, default=str))
    print(f"\n[done] wrote {p}")

if __name__ == "__main__":
    main()
