"""Probe which historical GI (hk4e_global) Sophon builds the HYP server still serves.

Queries ``getBuild`` for each tag and prints the retcode plus the manifest
ids it returns. Retcode 0 means the old chunk index can still be fetched
(so a launcher can build a cross-file reuse map for that local version);
-202 ("not found") means the server no longer serves that tag.

No authentication is needed: the launcher id and game id are public
constants and the branch package id/password come from ``getGameBranches``.

Usage:
    python probe_availability.py [tag ...]
"""

import json
import sys
import urllib.request

sys.stdout.reconfigure(encoding="utf-8", errors="replace")

SOPHON = "https://sg-downloader-api.hoyoverse.com/downloader/sophon_chunk/api"
BRANCH = "main"
PACKAGE_ID = "ScSYQBFhu9"
PASSWORD = "bDL4JUHL625x"

DEFAULT_TAGS = [f"6.{i}.0" for i in range(8)] + ["5.7.0", "4.0.0", "3.0.0", "not-a-real-tag"]


def get_build(tag):
    url = f"{SOPHON}/getBuild?branch={BRANCH}&package_id={PACKAGE_ID}&password={PASSWORD}&tag={tag}"
    req = urllib.request.Request(url, headers={"User-Agent": "girpr-probe/0.1"})
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return json.loads(r.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        return json.loads(e.read().decode("utf-8", "replace") or "{}")


def main():
    tags = sys.argv[1:] or DEFAULT_TAGS
    for tag in tags:
        d = get_build(tag)
        data = d.get("data") or {}
        manifests = data.get("manifests") or []
        ids = {m.get("matching_field"): (m.get("manifest") or {}).get("id") for m in manifests}
        print(
            f"tag={tag:13s} retcode={d.get('retcode')!s:5s} msg={d.get('message')!r:12s} "
            f"returned_tag={data.get('tag')!r} manifests={len(manifests)} {json.dumps(ids)[:200]}"
        )


if __name__ == "__main__":
    main()
