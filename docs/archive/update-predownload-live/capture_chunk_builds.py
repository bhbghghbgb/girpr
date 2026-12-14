"""Chunk-build capture companion to capture_pre_download.py (2026-12-14).

Metadata-only: getGameBranches, then GET getBuild (latest) for the main and
pre_download packages and GET getBuild(tag=...) for each diff_tag under the
pre_download package (the local legs a pred02/target-local lookup asks for).
Saves raw JSON beside capture_pre_download.py's out/ dir and prints a
one-line summary per response. Fetches no manifest body, no chunk, no bundle.
"""
import datetime
import json
import urllib.parse
import urllib.request
from pathlib import Path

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


def get(url):
    req = urllib.request.Request(url, headers={
        "User-Agent": UA, "Accept": "application/json, text/plain, */*"})
    with urllib.request.urlopen(req, timeout=60) as resp:
        return resp.status, resp.read()


def sophon_url(base, ep, pkg, tag=None):
    pairs = [("branch", pkg.get("branch", "")),
             ("package_id", pkg.get("package_id", "")),
             ("password", pkg.get("password", ""))]
    if tag:
        pairs.append(("tag", tag))
    return f"{base}/{ep}?" + urllib.parse.urlencode(pairs)


def main():
    print(f"probe_utc={datetime.datetime.now(datetime.timezone.utc).isoformat()}")
    for name, reg in REGIONS.items():
        q = urllib.parse.urlencode(
            {"launcher_id": reg["launcher"], "language": "en-us",
             "game_ids[]": reg["game"]}, safe="[]")
        _st, body = get(f"{reg['hyp']}/getGameBranches?{q}")
        branches = ((json.loads(body).get("data") or {}).get("game_branches") or [])
        for b in branches:
            if not isinstance(b, dict):
                continue
            for key in ("main", "pre_download"):
                pkg = b.get(key)
                if not (isinstance(pkg, dict) and pkg.get("package_id")):
                    print(f"[{name}:{key}] absent")
                    continue
                asks = [(None, "latest")] + (
                    [(t, t) for t in (pkg.get("diff_tags") or [])]
                    if key == "pre_download" else [])
                for tag, label in asks:
                    st, raw = get(sophon_url(reg["sophon"], "getBuild", pkg, tag))
                    fname = f"{name}.chunkbuild.{key}.{label}.json"
                    (OUT / fname).write_bytes(raw)
                    j = json.loads(raw)
                    data = j.get("data") or {}
                    mans = data.get("manifests") or []
                    print(f"[{name}:{key} tag={label}] http={st} retcode={j.get('retcode')} "
                          f"build={data.get('build_id')} tag={data.get('tag')} "
                          f"mode={data.get('default_download_mode')} manifests={len(mans)} "
                          f"bytes={len(raw)} file={fname}")
                    for m in mans:
                        mf = m.get("manifest_download") or {}
                        print(f"    field={m.get('matching_field')} "
                              f"manifest_id={(m.get('manifest') or {}).get('id')} "
                              f"uncompressed_size={(m.get('manifest') or {}).get('uncompressed_size')} "
                              f"chunk_url_prefix={m.get('chunk_download', {}).get('url_prefix')}")


if __name__ == "__main__":
    main()
