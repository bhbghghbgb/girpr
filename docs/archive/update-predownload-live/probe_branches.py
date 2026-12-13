#!/usr/bin/env python3
"""Read-only getGameBranches checker for the update/predownload live record.

Stdlib only. For each region it prints the utc timestamp, then the
`main` and `pre_download` package tags and diff_tags reported by
getGameBranches. It fetches no builds, manifests, bundles or assets:
one GET per region, nothing else.

Usage: python probe_branches.py
Exit code is 0 when both requests succeed (whatever the tags are);
non-zero on a transport/HTTP/parse failure.
"""
import datetime
import json
import sys
import urllib.parse
import urllib.request

UA = ("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 "
      "(KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36")

REGIONS = {
    "hk4e_global": dict(
        hyp="https://sg-hyp-api.hoyoverse.com/hyp/hyp-connect/api",
        launcher="VYTpXlbWo8", game="gopR6Cufr3"),
    "hk4e_cn": dict(
        hyp="https://hyp-api.mihoyo.com/hyp/hyp-connect/api",
        launcher="jGHBHlcOq1", game="1Z8W5NHUQb"),
}


def get_branches(reg):
    q = urllib.parse.urlencode(
        {"launcher_id": reg["launcher"], "language": "en-us",
         "game_ids[]": reg["game"]}, safe="[]")
    url = f"{reg['hyp']}/getGameBranches?{q}"
    req = urllib.request.Request(
        url, headers={"User-Agent": UA,
                      "Accept": "application/json, text/plain, */*"})
    with urllib.request.urlopen(req, timeout=60) as resp:
        return resp.status, json.loads(resp.read())


def report_region(name, reg):
    status, doc = get_branches(reg)
    branches = ((doc.get("data") or {}).get("game_branches") or [])
    print(f"[{name}] http={status} branch_count={len(branches)}")
    for key in ("main", "pre_download"):
        pkg = None
        for branch in branches:
            if isinstance(branch, dict) and isinstance(branch.get(key), dict):
                pkg = branch[key]
                break
        if pkg is None:
            print(f"[{name}] {key}: null")
        else:
            print(f"[{name}] {key}: tag={pkg.get('tag')} "
                  f"diff_tags={pkg.get('diff_tags')} "
                  f"branch={pkg.get('branch')}")


def main():
    stamp = datetime.datetime.now(datetime.timezone.utc).isoformat()
    print(f"probe_utc={stamp}")
    failures = 0
    for name, reg in REGIONS.items():
        try:
            report_region(name, reg)
        except Exception as exc:  # keep going: one region must not hide the other
            failures += 1
            print(f"[{name}] ERROR {type(exc).__name__}: {exc}", file=sys.stderr)
    return 1 if failures else 0


if __name__ == "__main__":
    raise SystemExit(main())
