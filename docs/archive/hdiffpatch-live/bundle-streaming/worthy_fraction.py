#!/usr/bin/env python3
"""Worthy-fraction measurement (follow-up to simulate_strategies.py).

Question (TEMP-bundle-streaming-evaluation DEC-01 residual): in a real
pristine 7.2.0 -> 7.3.0 update, what fraction of each bundle's slices
passes girpr's patch-worthiness gates? A (whole-bundle) downloads a
bundle when >=1 case passes the pre-filter; B1 (slice Range) would
download only the passing slices. The wire delta between them on
real worthy sets is what simulate_strategies.py could not measure
(it assumed every case attempted).

Method mirrors the executor exactly:
- Planned set: target (7.3.0 predownload) chunk-manifest files whose
  (md5, size) differs from the local (7.2.0) chunk manifest, or that
  are absent locally. (Scenario: pristine 7.2.0 install updating.)
- Gate (a) estimate: est_file_download_bytes (app/repair-plan) with
  the same-file reuse map (app/fetch sophon map): saturating sum of
  nonneg(compressed_size) over target chunks whose identity
  (uncompressed_md5, uncompressed_size) is not in the local same-rel
  reuse set (invalid digests never reusable). Pass iff
  nonneg(slice_length) < est.
- Gate (c) source: resolve_patch_source + open_and_verify_source
  mirrored: original_file_name if nonempty, else the planned path
  when original_file_size > 0, else no source (pass). Verified by
  exact size AND streamed MD5 against the live install
  (--workers parallel hashing; distinct paths hashed once). Only
  gate-(a)-passing cases need the hash to decide worthiness.
- Gate (b) disk figures: assumed present for planned files in a
  writable run (the executor's conservative no-figures case cannot
  arise when candidates were derived against the filtered plan).

Network: only getBuild JSON + the two game chunk-manifest blobs
(cached under <workdir>/chunk-manifests/). Rerun with --offline to
reuse the cache (no network). Downloaded bytes stay in the workdir.

Outputs bundle-streaming/worthy-fraction-stats.json beside this
script (override --out) and prints a summary.
"""
import argparse
import concurrent.futures
import hashlib
import json
import sys
import time
from collections import Counter, defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from common import (DEFAULT_INSTALL, DEFAULT_WORKDIR, REGIONS, _i, _s,
                    dist_stats, get_package, http_get, parse_fields,
                    sophon_url)

MIB = 1048576
U64MAX = (1 << 64) - 1


def clean_rel(p):
    p = p.replace("\\", "/")
    while p.startswith("./"):
        p = p[2:]
    return p


def valid_identity(md5, size):
    return len(md5) == 32 and all(c in "0123456789abcdefABCDEF" for c in md5)


def parse_chunk_manifest(raw):
    """SophonChunkManifest -> {rel: file dict with chunks[]}."""
    files = {}
    folders = 0
    for _wt, fbuf in parse_fields(raw).get(1, []):
        f = parse_fields(fbuf)
        rel = clean_rel(_s(f, 1))
        ftype = _i(f, 3)
        if ftype == 0x40:
            folders += 1
            continue
        chunks = []
        for _w2, cbuf in f.get(2, []):
            c = parse_fields(cbuf)
            chunks.append(dict(
                id=_s(c, 1), uncompressed_md5=_s(c, 2),
                offset=_i(c, 3), compressed_size=_i(c, 4),
                uncompressed_size=_i(c, 5)))
        files[rel] = dict(rel=rel, size=_i(f, 4), md5=_s(f, 5),
                          chunks=chunks)
    return files, folders


def fetch_build_manifest(reg, package_key, tag, want_field, cache, label):
    cache_path = cache / f"{label}.json"
    if cache_path.is_file():
        return json.loads(cache_path.read_text())
    pkg, _doc = get_package(reg, package_key)
    if pkg is None:
        raise RuntimeError(f"no {package_key} package")
    _st, _h, body = http_get(sophon_url(reg["sophon"], "getBuild", pkg, tag))
    doc = json.loads(body)
    data = doc.get("data") or {}
    entry = None
    for m in data.get("manifests") or []:
        if m.get("matching_field") == want_field:
            entry = m
            break
    if entry is None:
        raise RuntimeError(f"{label}: no {want_field} manifest in getBuild: "
                           f"{sorted((data.get('manifests') or [{}])[0].keys())}")
    mf = entry.get("manifest") or {}
    md = entry.get("manifest_download") or {}
    url = (md.get("url_prefix") or "").rstrip("/") + "/" + (mf.get("id") or "")
    _st2, _h2, blob = http_get(url)
    from compression import zstd as py_zstd
    raw = py_zstd.decompress(blob) if blob[:4] == b"\x28\xb5\x2f\xfd" else blob
    checksum = mf.get("checksum") or ""
    digest = hashlib.md5(raw).hexdigest()
    if checksum and digest.lower() != checksum.lower():
        raise RuntimeError(f"{label}: manifest md5 {digest} != declared {checksum}")
    files, folders = parse_chunk_manifest(raw)
    out = dict(label=label, package=package_key, tag=tag,
               build_id=data.get("build_id"), to_tag=data.get("tag"),
               manifest_id=mf.get("id"), checksum_ok=bool(checksum),
               manifest_blob_bytes=len(blob), decompressed_bytes=len(raw),
               file_count=len(files), folder_count=folders,
               files=files)
    cache_path.write_text(json.dumps(out))
    return out


def md5_file(path):
    h = hashlib.md5()
    with open(path, "rb") as f:
        while True:
            chunk = f.read(1 << 20)
            if not chunk:
                break
            h.update(chunk)
    return h.hexdigest()


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--workdir", default=str(DEFAULT_WORKDIR))
    ap.add_argument("--install-dir", default=DEFAULT_INSTALL)
    ap.add_argument("--cases", default="")
    ap.add_argument("--out", default="")
    ap.add_argument("--offline", action="store_true",
                    help="only use cached chunk manifests (fails if absent)")
    ap.add_argument("--workers", type=int, default=8,
                    help="parallel source-hash workers (default 8)")
    ap.add_argument("--skip-source-md5", action="store_true",
                    help="gate C by exact size only (weaker; for quick reruns)")
    args = ap.parse_args()
    work = Path(args.workdir)
    cache = work / "chunk-manifests"
    cache.mkdir(parents=True, exist_ok=True)
    reg = REGIONS["hk4e_global"]

    t0 = time.time()
    if args.offline and not (cache / "target.json").is_file():
        ap.error("--offline but no cached chunk manifests")
    target = fetch_build_manifest(reg, "pre_download", None, "game",
                                  cache, "target")
    local = fetch_build_manifest(reg, "main", "7.2.0", "game",
                                 cache, "local")
    print(f"target build={target['build_id']} tag={target['to_tag']} "
          f"files={target['file_count']} checksum_ok={target['checksum_ok']}")
    print(f"local  build={local['build_id']} tag={local['to_tag']} "
          f"files={local['file_count']} checksum_ok={local['checksum_ok']}")

    cases_path = Path(args.cases) if args.cases else work / "cases.json"
    doc = json.loads(cases_path.read_text())
    cases = doc["cases"]
    tfiles, lfiles = target["files"], local["files"]

    # Same-file reuse map: rel -> {(md5_lower, uncompressed_size)}
    reuse = {}
    for rel, f in lfiles.items():
        s = set()
        for c in f["chunks"]:
            if valid_identity(c["uncompressed_md5"], c["uncompressed_size"]):
                s.add((c["uncompressed_md5"].lower(), c["uncompressed_size"]))
        reuse[rel] = s

    def planned(rel):
        t = tfiles.get(rel)
        if t is None:
            return False
        l = lfiles.get(rel)
        if l is None:
            return True
        return not (l["md5"].lower() == t["md5"].lower() and l["size"] == t["size"])

    def estimate(rel):
        t = tfiles.get(rel)
        if t is None:
            return 0
        r = reuse.get(rel)
        total = 0
        for c in t["chunks"]:
            reusable = (r is not None
                        and valid_identity(c["uncompressed_md5"],
                                           c["uncompressed_size"])
                        and (c["uncompressed_md5"].lower(),
                             c["uncompressed_size"]) in r)
            if not reusable:
                total = min(U64MAX, total + max(0, c["compressed_size"]))
        return total

    install = Path(args.install_dir)

    def source_rel(case):
        if case["original_file_name"]:
            return clean_rel(case["original_file_name"]), case["original_file_size"], case["original_file_md5"]
        if case["original_file_size"] > 0:
            return clean_rel(case["target_file"]), case["original_file_size"], case["original_file_md5"]
        return None, 0, ""

    # Gate A for every case (cheap, manifest-only).
    for c in cases:
        rel = clean_rel(c["target_file"])
        c["_rel"] = rel
        c["_planned"] = planned(rel)
        c["_est"] = estimate(rel) if c["_planned"] else None
        c["_gate_a"] = bool(c["_planned"]
                            and max(0, c["slice_length"]) < c["_est"])

    # Gate C: distinct source paths among planned+gate-A cases, hashed once.
    src_paths = {}
    for c in cases:
        if not c["_gate_a"]:
            continue
        srel, ssize, smd5 = source_rel(c)
        if srel is not None:
            src_paths.setdefault(srel, (ssize, smd5))
    verdict = {}

    def check_source(item):
        srel, (ssize, smd5) = item
        p = install.joinpath(*srel.split("/"))
        try:
            st = p.stat()
        except OSError:
            return srel, "missing"
        if st.st_size != ssize:
            return srel, "size"
        if args.skip_source_md5:
            return srel, "size-only-ok"
        try:
            return srel, ("ok" if md5_file(p).lower() == smd5.lower() else "md5")
        except OSError:
            return srel, "unreadable"

    if src_paths:
        with concurrent.futures.ThreadPoolExecutor(
                max_workers=args.workers) as ex:
            for srel, v in ex.map(check_source, src_paths.items()):
                verdict[srel] = v
    c_counts = Counter(verdict.values())
    print(f"source paths checked: {len(src_paths)} -> {dict(c_counts)}")

    def gate_c(case):
        srel, _ss, _sm = source_rel(case)
        if srel is None:
            return True
        return verdict.get(srel) in ("ok", "size-only-ok")

    for c in cases:
        c["_gate_c"] = gate_c(c) if c["_gate_a"] else None
        c["_worthy"] = bool(c["_gate_a"] and c["_gate_c"])

    bundles = {b["bundle_id"]: b for b in doc["bundles"]}
    per_bundle = defaultdict(list)
    for c in cases:
        per_bundle[c["bundle_id"]].append(c)

    def kind(c):
        return "literal" if c["slice_length"] == c["planned_size"] and not c["original_file_name"] else "hdiff13"

    stats = dict(
        scenario="pristine 7.2.0 install updating to 7.3.0 predownload, game manifest",
        target=dict(build_id=target["build_id"], tag=target["to_tag"],
                    manifest_id=target["manifest_id"],
                    files=target["file_count"]),
        local=dict(build_id=local["build_id"], tag=local["to_tag"],
                   manifest_id=local["manifest_id"], files=local["file_count"]),
        cases_total=len(cases),
        planned=sum(1 for c in cases if c["_planned"]),
        gate_a_pass=sum(1 for c in cases if c["_gate_a"]),
        gate_a_by_kind=dict(Counter(kind(c) for c in cases if c["_gate_a"])),
        planned_by_kind=dict(Counter(kind(c) for c in cases if c["_planned"])),
        source_paths_checked=len(src_paths),
        source_verdicts=dict(c_counts),
        source_md5_verified=not args.skip_source_md5,
        worthy=sum(1 for c in cases if c["_worthy"]),
        worthy_by_kind=dict(Counter(kind(c) for c in cases if c["_worthy"])),
        est_over_slice_ratio_planned=dist_stats(
            [round(c["_est"] / c["slice_length"], 6)
             for c in cases if c["_planned"] and c["slice_length"] > 0]),
    )
    worthy_bundles = [bid for bid, cs in per_bundle.items()
                      if any(c["_worthy"] for c in cs)]
    a_wire = sum(bundles[b]["bundle_size"] for b in worthy_bundles)
    b1_wire = sum(c["slice_length"] for c in cases if c["_worthy"])
    stats["bundles_total"] = len(per_bundle)
    stats["bundles_worthy"] = len(worthy_bundles)
    stats["wire_A_bytes"] = a_wire
    stats["wire_B1_bytes"] = b1_wire
    stats["wire_delta_A_minus_B1"] = a_wire - b1_wire
    stats["wire_delta_frac_of_A"] = round((a_wire - b1_wire) / a_wire, 6) if a_wire else 0.0
    stats["requests_A"] = len(worthy_bundles)
    stats["requests_B1"] = sum(1 for c in cases if c["_worthy"])
    shares_worthy = []
    shares_all = []
    for bid, cs in per_bundle.items():
        w = sum(c["slice_length"] for c in cs if c["_worthy"])
        shares_all.append(round(w / bundles[bid]["bundle_size"], 6))
        if bid in worthy_bundles:
            shares_worthy.append(round(w / bundles[bid]["bundle_size"], 6))
    stats["worthy_share_of_worthy_bundles"] = dist_stats(shares_worthy)
    stats["worthy_share_of_all_bundles"] = dist_stats(shares_all)
    # Strategy simulations on the WORTHY set (gate A + C as measured;
    # in this pristine scenario C passes for every gate-(a) case, so
    # --skip-source-md5 reruns reproduce the same worthy set).
    worthy_cases = [c for c in cases if c["_worthy"]]
    worthy_by_bundle = defaultdict(list)
    for c in worthy_cases:
        worthy_by_bundle[c["bundle_id"]].append(c)
    plan_order = []
    for c in cases:
        if c["bundle_id"] not in plan_order:
            plan_order.append(c["bundle_id"])
    caps = [32, 64, 128, 256, 512]

    def cap_row(cap_mib):
        cap = cap_mib * MIB
        a_bundles = [b for b in worthy_bundles
                     if bundles[b]["bundle_size"] <= cap]
        a_files = sum(len(worthy_by_bundle[b]) for b in a_bundles)
        b1_cases = [c for c in worthy_cases if c["slice_length"] <= cap]
        return dict(
            cap_mib=cap_mib,
            A=dict(bundles=len(a_bundles), worthy_files=a_files,
                   wire_bytes=sum(bundles[b]["bundle_size"] for b in a_bundles)),
            B1=dict(slices=len(b1_cases),
                    wire_bytes=sum(c["slice_length"] for c in b1_cases),
                    planned_bytes=sum(c["planned_size"] for c in b1_cases)))

    def budget_row(budget_mib, slice_cap_mib=None):
        budget = budget_mib * MIB
        cap = (slice_cap_mib * MIB) if slice_cap_mib else None

        def fits(n, left):
            return n <= left

        # A: skip-oversize over worthy bundles in plan order.
        left = budget
        a_ret = []
        for b in plan_order:
            if b not in worthy_by_bundle:
                continue
            s = bundles[b]["bundle_size"]
            if fits(s, left):
                a_ret.append(b)
                left -= s
        # B1: skip-oversize over worthy slices in case order.
        left = budget
        b1_ret = []
        for c in worthy_cases:
            if cap is not None and c["slice_length"] > cap:
                continue
            if fits(c["slice_length"], left):
                b1_ret.append(c)
                left -= c["slice_length"]
        return dict(
            budget_mib=budget_mib, slice_cap_mib=slice_cap_mib,
            A=dict(bundles=len(a_ret),
                   worthy_files=sum(len(worthy_by_bundle[b]) for b in a_ret),
                   wire_bytes=sum(bundles[b]["bundle_size"] for b in a_ret)),
            B1=dict(slices=len(b1_ret),
                    wire_bytes=sum(c["slice_length"] for c in b1_ret),
                    planned_bytes=sum(c["planned_size"] for c in b1_ret)))

    stats["strategy_sims"] = dict(
        worthy_wire_total=b1_wire,
        worthy_planned_bytes=sum(c["planned_size"] for c in worthy_cases),
        caps=[cap_row(c) for c in caps],
        budgets=[budget_row(b) for b in [128, 256, 512, 1024, 2048]],
        budgets_slice_cap_256=[budget_row(b, 256)
                               for b in [512, 1024, 2048]],
        budgets_slice_cap_512=[budget_row(b, 512)
                               for b in [512, 1024, 2048]],
    )
    stats["wall_seconds"] = round(time.time() - t0, 1)

    out = Path(args.out) if args.out else \
        Path(__file__).resolve().parent / "worthy-fraction-stats.json"
    out.write_text(json.dumps(stats, indent=1))
    print(json.dumps({k: stats[k] for k in stats if k != "est_over_slice_ratio_planned"}, indent=1))
    print(f"est/slice (planned): {stats['est_over_slice_ratio_planned']}")
    print(f"[done] {time.time() - t0:.1f}s wrote {out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
