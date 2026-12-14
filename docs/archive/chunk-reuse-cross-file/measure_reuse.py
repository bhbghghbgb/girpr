"""Measure local-file chunk reuse for Genshin Impact (hk4e_global) Sophon builds.

For each (old, new) version pair this downloads both versions' chunk
manifests for one matching field (the `game` resource by default), parses
them, and reports which chunks of the new build can be served from the old
build's local files:

  hit         chunk id present somewhere in the old build
  same-file   ... with at least one occurrence in the same file path
  cross-only  ... only in other file paths
  miss        ... not present at all

The update model counts only changed/new files (a file whose size and MD5
are unchanged is skipped by the launcher entirely), which is what the
chunk-diff update path actually processes. The repair model counts every
new file and is an upper bound for repair-time salvage, not a simulation
of corruption.

Requires Python 3.14+ (stdlib ``compression.zstd``) and network access.
Downloaded manifests are cached under ``$GIRPR_REUSE_CACHE`` (default: a
directory in the system temp dir), so reruns are offline.

Usage:
    python measure_reuse.py                  # the PAIRS below
    python measure_reuse.py 6.0.0:6.1.0 ...   # explicit old:new pairs
"""

import json
import os
import sys
import tempfile
import urllib.request
from compression import zstd

sys.stdout.reconfigure(encoding="utf-8", errors="replace")

CACHE = os.environ.get("GIRPR_REUSE_CACHE") or os.path.join(
    tempfile.gettempdir(), "girpr-cross-file-reuse"
)

SOPHON = "https://sg-downloader-api.hoyoverse.com/downloader/sophon_chunk/api"
BRANCH = "main"
PACKAGE_ID = "ScSYQBFhu9"
PASSWORD = "bDL4JUHL625x"
MATCHING_FIELD = "game"

# (old, new): the local version and the target version. None = current main tag.
# The 6.x pairs are the ordinary user case (one or two versions behind) and were
# deliberately NOT in diff_tags when measured (diff_tags was [7.1.0, 7.0.0]), so
# they take the chunk-diff path rather than the patch path.
PAIRS = [
    ("5.7.0", "6.0.0"),
    ("6.0.0", "6.1.0"),
    ("6.1.0", "6.2.0"),
    ("6.5.0", "6.6.0"),
    ("6.6.0", "6.7.0"),
    ("6.0.0", "6.2.0"),
    ("6.5.0", "6.7.0"),
    ("6.7.0", None),
    ("6.0.0", None),
    ("5.7.0", None),
]


def http_get(url):
    req = urllib.request.Request(url, headers={"User-Agent": "girpr-probe/0.1"})
    with urllib.request.urlopen(req, timeout=120) as r:
        return r.read()


def get_build(tag):
    url = f"{SOPHON}/getBuild?branch={BRANCH}&package_id={PACKAGE_ID}&password={PASSWORD}"
    if tag:
        url += f"&tag={tag}"
    return json.loads(http_get(url))["data"]


def fetch_manifest(entry):
    mid = entry["manifest"]["id"]
    path = os.path.join(CACHE, mid)
    if not os.path.exists(path):
        prefix = entry["manifest_download"]["url_prefix"].rstrip("/")
        raw = http_get(f"{prefix}/{mid}")
        if entry["manifest_download"]["compression"] != 0:
            raw = zstd.decompress(raw)
        os.makedirs(CACHE, exist_ok=True)
        with open(path, "wb") as f:
            f.write(raw)
    with open(path, "rb") as f:
        return f.read()


def varint(buf, pos):
    shift = v = 0
    while True:
        b = buf[pos]
        pos += 1
        v |= (b & 0x7F) << shift
        if not b & 0x80:
            return v, pos
        shift += 7


def fields(buf):
    pos = 0
    while pos < len(buf):
        key, pos = varint(buf, pos)
        fn, wt = key >> 3, key & 7
        if wt == 0:
            v, pos = varint(buf, pos)
            yield fn, wt, v
        elif wt == 2:
            ln, pos = varint(buf, pos)
            yield fn, wt, buf[pos:pos + ln]
            pos += ln
        elif wt == 1:
            pos += 8
        elif wt == 5:
            pos += 4
        else:
            raise ValueError(f"wire type {wt}")


def parse_chunk(buf):
    c = {"id": "", "umd5": "", "offset": 0, "csize": 0, "usize": 0}
    for fn, wt, v in fields(buf):
        if fn == 1 and wt == 2:
            c["id"] = v.decode()
        elif fn == 2 and wt == 2:
            c["umd5"] = v.decode()
        elif fn == 3 and wt == 0:
            c["offset"] = v
        elif fn == 4 and wt == 0:
            c["csize"] = v
        elif fn == 5 and wt == 0:
            c["usize"] = v
    return c


def parse_file(buf):
    f = {"path": "", "type": 0, "size": 0, "md5": "", "chunks": []}
    for fn, wt, v in fields(buf):
        if fn == 1 and wt == 2:
            f["path"] = v.decode()
        elif fn == 2 and wt == 2:
            f["chunks"].append(parse_chunk(v))
        elif fn == 3 and wt == 0:
            f["type"] = v
        elif fn == 4 and wt == 0:
            f["size"] = v
        elif fn == 5 and wt == 2:
            f["md5"] = v.decode()
    return f


def load_files(tag):
    data = get_build(tag)
    for entry in data["manifests"]:
        if entry["matching_field"] == MATCHING_FIELD:
            raw = fetch_manifest(entry)
            files = [parse_file(fb) for fn, wt, fb in fields(raw) if fn == 1 and wt == 2]
            return data["tag"], [f for f in files if f["type"] == 0]
    raise SystemExit(f"no {MATCHING_FIELD} manifest for {tag}")


def index_by(files, key):
    idx = {}
    for f in files:
        for c in f["chunks"]:
            idx.setdefault(c[key], []).append((f["path"], c))
    return idx


def pct(a, b):
    return 100.0 * a / b if b else 0.0


def tally(files, idx, key):
    agg = {k: [0, 0, 0] for k in ("total", "hit_any", "hit_same", "cross_only", "miss")}
    for f in files:
        for c in f["chunks"]:
            agg["total"][0] += 1
            agg["total"][1] += c["usize"]
            agg["total"][2] += c["csize"]
            occ = idx.get(c[key])
            if not occ:
                agg["miss"][0] += 1
                agg["miss"][1] += c["usize"]
                agg["miss"][2] += c["csize"]
                continue
            agg["hit_any"][0] += 1
            agg["hit_any"][1] += c["usize"]
            agg["hit_any"][2] += c["csize"]
            bucket = "hit_same" if any(p == f["path"] for p, _ in occ) else "cross_only"
            agg[bucket][0] += 1
            agg[bucket][1] += c["usize"]
            agg[bucket][2] += c["csize"]
    return agg


def row(label, agg):
    t, h, s, x, m = agg["total"], agg["hit_any"], agg["hit_same"], agg["cross_only"], agg["miss"]
    non_same = t[1] - s[1]
    print(
        f"  {label:10s} chunks={t[0]:7d} write={t[1] / 1e9:7.2f}GB net={t[2] / 1e9:7.2f}GB | "
        f"hit={pct(h[1], t[1]):5.1f}% (same {pct(s[1], t[1]):5.1f}%, cross-only {pct(x[1], t[1]):4.1f}%) "
        f"net-saved={pct(h[2], t[2]):5.1f}% miss={pct(m[1], t[1]):5.1f}% | "
        f"cross-only among non-same={pct(x[1], non_same):4.1f}%"
    )


def analyze(old_tag, new_tag, old_files, new_files):
    old_by_path = {f["path"]: f for f in old_files}
    id_idx = index_by(old_files, "id")
    md5_idx = index_by(old_files, "umd5")
    unchanged = [
        f for f in new_files
        if f["path"] in old_by_path
        and old_by_path[f["path"]]["md5"] == f["md5"]
        and old_by_path[f["path"]]["size"] == f["size"]
    ]
    unchanged_set = {id(f) for f in unchanged}
    changed = [f for f in new_files if id(f) not in unchanged_set]
    unchanged_bytes = sum(f["size"] for f in unchanged)

    print(f"\n=== {old_tag} -> {new_tag} ===")
    print(
        f"  files: old={len(old_files)} new={len(new_files)} "
        f"unchanged(skipped)={len(unchanged)} ({unchanged_bytes / 1e9:.1f}GB) "
        f"changed/new={len(changed)}"
    )
    print("  UPDATE model (changed files only), match by chunk id:")
    row("all", tally(changed, id_idx, "id"))
    print("  UPDATE model, match by uncompressed md5:")
    row("all", tally(changed, md5_idx, "umd5"))
    print("  REPAIR model (all new files), match by chunk id:")
    row("all", tally(new_files, id_idx, "id"))


def main():
    pairs = PAIRS
    if len(sys.argv) > 1:
        pairs = [tuple(a.split(":", 1)) for a in sys.argv[1:]]
        pairs = [(o, (n or None)) for o, n in pairs]
    loaded = {}

    def files(tag):
        key = tag or "<latest>"
        if key not in loaded:
            loaded[key] = load_files(tag)
        return loaded[key]

    for old, new in pairs:
        old_tag, old_files = files(old)
        new_tag, new_files = files(new)
        analyze(old_tag, new_tag, old_files, new_files)


if __name__ == "__main__":
    main()
