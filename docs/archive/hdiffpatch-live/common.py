"""Shared live-probe machinery for the hdiffpatch bundle experiments.

Used by BOTH parallel experiments rooted at docs/archive/hdiffpatch-live/:
- bundle streaming (whole-bundle vs slice-Range vs section-Range costs), and
- in-place patching (planner/covers geometry statistics, see in-place/).

Adapted from docs/archive/update-predownload-live/capture_pre_download.py
(2026-12-14): same hyp/sophon endpoints, generic protobuf wire parser and
patch-manifest parser. Frozen research tooling, not living code: expect
dated endpoints; re-verify before trusting a rerun.

Stdlib only, plus Python 3.14's compression.zstd for manifest blobs.
Downloads go to a workdir OUTSIDE the tree (default
E:\\Symlinks\\Temp\\opencode\\hdiffpatch-live, override GIRPR_LIVE_WORKDIR);
only small JSON/Markdown statistics belong in out/ beside the scripts.
"""
import hashlib
import http.client
import json
import os
import random
import time
import urllib.error
import urllib.parse
import urllib.request
from collections import defaultdict
from pathlib import Path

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

DEFAULT_INSTALL = r"E:\Volume 1\gem\power\Genshin Impact game"
DEFAULT_WORKDIR = Path(os.environ.get(
    "GIRPR_LIVE_WORKDIR", r"E:\Symlinks\Temp\opencode\hdiffpatch-live"))


# Transient failures (connection resets/aborts seen in the wild, timeouts,
# HTTP 408/425/429/5xx) are retried with exponential backoff + jitter.
# Range GETs are idempotent, so re-issuing the identical request is safe.
# `retries` counts retries *after* the first attempt (default: 4 attempts).
_TRANSIENT_HTTP = {408, 425, 429}
_NETWORK_ERRORS = (urllib.error.URLError, OSError, http.client.HTTPException)


def _is_transient_http(code):
    return code in _TRANSIENT_HTTP or code >= 500


def _backoff_sleep(attempt, backoff):
    delay = min(backoff * (2 ** attempt), 8.0)
    time.sleep(delay + random.uniform(0, 0.25 * delay))


def http_get(url, *, method="GET", headers=None, timeout=120,
             retries=3, backoff=0.5):
    h = {"User-Agent": UA, "Accept": "application/json, text/plain, */*"}
    if headers:
        h.update(headers)
    last_exc = None
    for attempt in range(retries + 1):
        try:
            req = urllib.request.Request(url, method=method, headers=h)
            with urllib.request.urlopen(req, timeout=timeout) as resp:
                return resp.status, dict(resp.headers), resp.read()
        except urllib.error.HTTPError as e:
            if _is_transient_http(e.code) and attempt < retries:
                _backoff_sleep(attempt, backoff)
                continue
            raise
        except _NETWORK_ERRORS as e:
            last_exc = e
            if attempt < retries:
                _backoff_sleep(attempt, backoff)
                continue
            raise
    raise last_exc  # pragma: no cover - loop always returns/raises


def http_range(url, start, length, timeout=120, retries=3, backoff=0.5):
    """Fetch exactly `length` bytes at `start` via one Range request.

    Returns (status, headers, data). A 200 reply (server ignored Range)
    is returned as-is with whatever prefix could be read — callers must
    check status == 206 before trusting `data` at offset `start`.
    Transient network/HTTP failures and short bodies are retried
    (identical idempotent Range GETs); after retries are exhausted a
    network exception propagates (HTTP error codes are returned).
    `length == 0` returns (206, {}, b"") without any request — a Range
    of `bytes=start-(start-1)` is malformed.
    """
    if length == 0:
        return 206, {}, b""
    h = {"User-Agent": UA, "Accept": "*/*",
         "Range": f"bytes={start}-{start + length - 1}"}
    for attempt in range(retries + 1):
        try:
            req = urllib.request.Request(url, method="GET", headers=h)
            with urllib.request.urlopen(req, timeout=timeout) as resp:
                data = resp.read(length)
                hdrs = {k: resp.headers.get(k) for k in
                        ("Content-Range", "Content-Length", "Accept-Ranges")
                        if resp.headers.get(k)}
                if resp.status == 206 and len(data) < length \
                        and attempt < retries:
                    _backoff_sleep(attempt, backoff)
                    continue
                return resp.status, hdrs, data
        except urllib.error.HTTPError as e:
            if _is_transient_http(e.code) and attempt < retries:
                _backoff_sleep(attempt, backoff)
                continue
            return e.code, {}, b""
        except _NETWORK_ERRORS:
            if attempt < retries:
                _backoff_sleep(attempt, backoff)
                continue
            raise


def download_range_to_file(url, start, length, dest: Path, timeout=600,
                           retries=3, backoff=0.5):
    """Stream one Range window to `dest`.

    Returns (ok, detail). `ok` requires HTTP 206 and exactly `length`
    bytes; on 200 the body is discarded (not written at an offset).
    Transient failures/short bodies are retried; on final failure any
    partial `dest` is removed so a later cache check cannot mistake it
    for a complete download.
    """
    h = {"User-Agent": UA, "Accept": "*/*",
         "Range": f"bytes={start}-{start + length - 1}"}
    dest.parent.mkdir(parents=True, exist_ok=True)
    for attempt in range(retries + 1):
        try:
            req = urllib.request.Request(url, method="GET", headers=h)
            with urllib.request.urlopen(req, timeout=timeout) as resp:
                if resp.status != 206:
                    return False, f"HTTP {resp.status} (Range ignored?)"
                written = 0
                with open(dest, "wb") as f:
                    while True:
                        chunk = resp.read(1 << 20)
                        if not chunk:
                            break
                        f.write(chunk)
                        written += len(chunk)
        except urllib.error.HTTPError as e:
            if _is_transient_http(e.code) and attempt < retries:
                _backoff_sleep(attempt, backoff)
                continue
            return False, f"HTTP {e.code}"
        except _NETWORK_ERRORS as e:
            if attempt < retries:
                _backoff_sleep(attempt, backoff)
                continue
            dest.unlink(missing_ok=True)
            return False, f"network error after {retries + 1} attempts: {e}"
        if written != length:
            if attempt < retries:
                _backoff_sleep(attempt, backoff)
                continue
            dest.unlink(missing_ok=True)
            return False, f"short body: {written} != {length}"
        return True, "206 exact"
    return False, "unreachable"  # pragma: no cover


def md5_file(path: Path):
    h = hashlib.md5()
    with open(path, "rb") as f:
        while True:
            chunk = f.read(1 << 20)
            if not chunk:
                break
            h.update(chunk)
    return h.hexdigest()


# --- generic protobuf wire parser (from update-predownload-live probe) ---
def _read_varint(buf, pos):
    result = 0
    shift = 0
    while pos < len(buf):
        b = buf[pos]
        pos += 1
        result |= (b & 0x7F) << shift
        if b < 0x80:
            return result, pos
        shift += 7
        if shift > 70:
            break
    raise ValueError("bad varint")


def parse_fields(buf):
    fields = defaultdict(list)
    pos = 0
    while pos < len(buf):
        try:
            tag, pos = _read_varint(buf, pos)
        except ValueError:
            break
        fn, wt = tag >> 3, tag & 7
        if fn == 0:
            break
        if wt == 0:
            val, pos = _read_varint(buf, pos)
        elif wt == 1:
            val = buf[pos:pos + 8]
            pos += 8
        elif wt == 2:
            ln, pos = _read_varint(buf, pos)
            if pos + ln > len(buf):
                break
            val = buf[pos:pos + ln]
            pos += ln
        elif wt == 5:
            val = buf[pos:pos + 4]
            pos += 4
        else:
            break
        fields[fn].append((wt, val))
    return dict(fields)


def _s(fields, n, default=""):
    v = fields.get(n)
    if not v:
        return default
    x = v[0][1]
    return x.decode("utf-8", "replace") if isinstance(x, bytes) else str(x)


def _i(fields, n, default=0):
    v = fields.get(n)
    return v[0][1] if v and isinstance(v[0][1], int) else default


def parse_patch_manifest(raw):
    """Parse a (decompressed) Sophon patch manifest protobuf.

    Same field map as update-predownload-live/capture_pre_download.py.
    Returns files[] with per-tag patch infos, plus deletes[].
    """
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
            if pbuf is None:
                continue
            infos.append(dict(
                tag=_s(inf, 1), patch_id=_s(pbuf, 1), patch_tag=_s(pbuf, 2),
                build_id=_s(pbuf, 3), patch_file_size=_i(pbuf, 4),
                patch_file_md5=_s(pbuf, 5), patch_offset=_i(pbuf, 6),
                patch_length=_i(pbuf, 7), original_file_name=_s(pbuf, 8),
                original_file_size=_i(pbuf, 9), original_file_md5=_s(pbuf, 10)))
        files.append(dict(file=_s(f, 1), size=_i(f, 2), md5=_s(f, 3), infos=infos))
    deletes = []
    for _wt, tbuf in root.get(2, []):
        t = parse_fields(tbuf)
        names = []
        for _w2, cbuf in t.get(2, []):
            c = parse_fields(cbuf)
            for _w3, dbuf in c.get(1, []):
                d = parse_fields(dbuf)
                names.append(dict(file=_s(d, 1), size=_i(d, 2), md5=_s(d, 3)))
        deletes.append(dict(tag=_s(t, 1), files=names))
    return dict(files=files, deletes=deletes,
                compress_mode=_i(root, 3),
                files_with_patches=sum(1 for f in files if f["infos"]))


def sophon_url(base, ep, pkg, tag=None):
    pairs = [("branch", pkg.get("branch", "")),
             ("package_id", pkg.get("package_id", "")),
             ("password", pkg.get("password", ""))]
    if tag:
        pairs.append(("tag", tag))
    return f"{base}/{ep}?" + urllib.parse.urlencode(pairs)


def get_package(reg, key):
    """Return the main/pre_download package dict from getGameBranches."""
    q = urllib.parse.urlencode({"launcher_id": reg["launcher"],
                                "language": "en-us",
                                "game_ids[]": reg["game"]}, safe="[]")
    _st, _h, body = http_get(f"{reg['hyp']}/getGameBranches?{q}")
    branches = ((json.loads(body).get("data") or {}).get("game_branches") or [])
    for b in branches:
        if isinstance(b, dict) and isinstance(b.get(key), dict):
            return b[key], json.loads(body)
    return None, json.loads(body)


def fetch_patch_cases(region="hk4e_global", from_tag="7.2.0",
                      package_key="pre_download", manifest_fields=("game",)):
    """Enumerate patch cases for one from->to pair. No bundle bytes fetched.

    Returns dict with cases[] (one per patch info with tag == from_tag in
    the selected manifests) and bundles[] (distinct bundle objects).
    """
    from compression import zstd as py_zstd  # Python 3.14 stdlib

    reg = REGIONS[region]
    pkg, branches_doc = get_package(reg, package_key)
    if pkg is None:
        raise RuntimeError(f"no {package_key} package for {region}")
    to_tag = pkg.get("tag")
    _st, _h, body = http_get(sophon_url(reg["sophon"], "getPatchBuild", pkg),
                             method="POST")
    pb = json.loads(body)
    data = pb.get("data") or {}
    cases = []
    bundles = {}
    manifests_meta = []
    for m in data.get("manifests") or []:
        field = m.get("matching_field")
        if manifest_fields and field not in manifest_fields:
            continue
        mf = m.get("manifest") or {}
        md = m.get("manifest_download") or {}
        dd = m.get("diff_download") or {}
        murl = (md.get("url_prefix") or "").rstrip("/") + "/" + (mf.get("id") or "")
        _st2, _h2, blob = http_get(murl)
        raw = py_zstd.decompress(blob) if blob[:4] == b"\x28\xb5\x2f\xfd" else blob
        pm = parse_patch_manifest(raw)
        manifests_meta.append(dict(matching_field=field, manifest_id=mf.get("id"),
                                   files=len(pm["files"]),
                                   files_with_patches=pm["files_with_patches"],
                                   compress_mode=pm["compress_mode"],
                                   diff_compression=dd.get("compression"),
                                   diff_encryption=dd.get("encryption")))
        for f in pm["files"]:
            for inf in f["infos"]:
                if inf["tag"] != from_tag:
                    continue
                bundle_url = (dd.get("url_prefix") or "").rstrip("/") + "/" + inf["patch_id"]
                case = dict(
                    target_file=f["file"], planned_size=f["size"], planned_md5=f["md5"],
                    tag=inf["tag"], patch_tag=inf["patch_tag"],
                    bundle_id=inf["patch_id"], bundle_url=bundle_url,
                    bundle_size=inf["patch_file_size"], bundle_md5=inf["patch_file_md5"],
                    slice_offset=inf["patch_offset"], slice_length=inf["patch_length"],
                    original_file_name=inf["original_file_name"],
                    original_file_size=inf["original_file_size"],
                    original_file_md5=inf["original_file_md5"],
                    manifest_field=field,
                    diff_compression_declared=dd.get("compression"),
                    diff_encryption_declared=dd.get("encryption"))
                cases.append(case)
                b = bundles.setdefault(inf["patch_id"], dict(
                    bundle_id=inf["patch_id"], bundle_url=bundle_url,
                    bundle_size=inf["patch_file_size"], bundle_md5=inf["patch_file_md5"],
                    slices=0, slice_bytes=0))
                b["slices"] += 1
                b["slice_bytes"] += inf["patch_length"]
    return dict(region=region, package_key=package_key, from_tag=from_tag,
                to_tag=to_tag, build_id=data.get("build_id"),
                patch_id=data.get("patch_id"),
                diff_tags=pkg.get("diff_tags"),
                manifests=manifests_meta,
                cases=cases, bundles=sorted(bundles.values(),
                                             key=lambda b: b["bundle_id"]))


# --- HDIFF13 wire primitives (mirror app/hdiffpatch/src/varint.rs) ---
class Reader:
    """Bounded sequential reader with the crate's refusal vocabulary."""

    def __init__(self, buf: bytes):
        self.buf = buf
        self.pos = 0

    def byte(self):
        if self.pos >= len(self.buf):
            raise ValueError("Truncated")
        b = self.buf[self.pos]
        self.pos += 1
        return b

    def read_exact(self, n):
        if self.pos + n > len(self.buf):
            raise ValueError("Truncated")
        out = self.buf[self.pos:self.pos + n]
        self.pos += n
        return out

    def read_with_tag(self, tag_bits):
        first = self.byte()
        value_bits = 7 - tag_bits
        continuation = 1 << value_bits
        tag = first >> (8 - tag_bits) if tag_bits else 0
        value = first & (continuation - 1)
        more = bool(first & continuation)
        read = 1
        while more:
            if read >= 10:
                raise ValueError("VarintOverflow")
            byte = self.byte()
            read += 1
            value = value * 128 + (byte & 0x7F)
            if value > 0xFFFFFFFFFFFFFFFF:
                raise ValueError("VarintOverflow")
            more = bool(byte & 0x80)
        return tag, value

    def plain(self):
        return self.read_with_tag(0)[1]

    def signed(self):
        tag, mag = self.read_with_tag(1)
        return -mag if tag else mag

    def rle_run(self):
        tag, value = self.read_with_tag(2)
        length = value + 1
        if length > 0xFFFFFFFFFFFFFFFF:
            raise ValueError("VarintOverflow")
        return ("fill0", "fill255", "fillbyte", "copycode")[tag], length

    def remaining(self):
        return len(self.buf) - self.pos


SECTION_COVERS, SECTION_RLE_CTRL, SECTION_RLE_CODE, SECTION_NEW_DATA = 0, 1, 2, 3
MAGIC = b"HDIFF13&"


def parse_header(buf: bytes):
    """Parse an HDIFF13 header from the slice head. Returns dict with
    header_len (bytes consumed), sizes and per-section (uncompressed,
    compressed) pairs in wire order. Raises ValueError on refusal."""
    r = Reader(buf)
    magic = r.read_exact(8)
    if magic != MAGIC:
        raise ValueError("BadMagic")
    name = bytearray()
    while True:
        b = r.byte()
        if b == 0:
            break
        name.append(b)
        if len(name) > 64:
            raise ValueError("BadCompressType")
    new_size = r.plain()
    old_size = r.plain()
    cover_count = r.plain()
    sections = [(r.plain(), r.plain()) for _ in range(4)]
    return dict(compress_type=name.decode("utf-8", "replace"),
                new_size=new_size, old_size=old_size,
                cover_count=cover_count, sections=sections,
                header_len=r.pos)


def parse_covers(section: bytes, header):
    """Yield (delta, copy_len, cover_len) per cover; mirrors apply.rs loop
    bookkeeping. Raises ValueError with the crate's refusal names."""
    r = Reader(section)
    out_before = 0
    old_pos_back = 0
    covers = []
    for _ in range(header["cover_count"]):
        delta = r.signed()
        copy_len = r.plain()
        cover_len = r.plain()
        old_pos = old_pos_back + delta
        if old_pos < 0 or old_pos > header["old_size"]:
            raise ValueError("CoverOutOfBounds")
        if cover_len > header["old_size"] - old_pos:
            raise ValueError("CoverOutOfBounds")
        remaining = header["new_size"] - out_before
        if copy_len > remaining or cover_len > remaining - copy_len:
            raise ValueError("OutputOverrun")
        covers.append(dict(delta=delta, copy_len=copy_len, cover_len=cover_len,
                           old_pos=old_pos, out_before=out_before,
                           q=out_before + copy_len))
        out_before += copy_len + cover_len
        old_pos_back = old_pos + cover_len
    if r.remaining() != 0:
        raise ValueError("SectionSizeMismatch(covers)")
    return covers, header["new_size"] - out_before


class RleDecoder:
    """Positional RLE delta decoder (mirror of RleDecoder in apply.rs)."""

    def __init__(self, ctrl: bytes, code: bytes):
        self.ctrl = Reader(ctrl)
        self.code = Reader(code)
        self.pending = None  # ("fill", value, remaining) | ("copy", remaining)

    def _load(self):
        kind, length = self.ctrl.rle_run()
        if kind == "fill0":
            self.pending = ("fill", 0, length)
        elif kind == "fill255":
            self.pending = ("fill", 0xFF, length)
        elif kind == "fillbyte":
            self.pending = ("fill", self.code.byte(), length)
        else:
            self.pending = ("copy", length)

    def skip(self, count):
        left = count
        while left > 0:
            if self.pending is None:
                self._load()
            if self.pending[0] == "fill":
                _k, val, rem = self.pending
                take = min(rem, left)
                left -= take
                self.pending = None if take == rem else ("fill", val, rem - take)
            else:
                _k, rem = self.pending
                step = min(rem, left, 8192)
                self.code.read_exact(step)
                left -= step
                self.pending = None if step == rem else ("copy", rem - step)

    def add(self, buf: bytearray):
        filled = 0
        while filled < len(buf):
            if self.pending is None:
                self._load()
            if self.pending[0] == "fill":
                _k, val, rem = self.pending
                take = min(rem, len(buf) - filled)
                if val:
                    for i in range(filled, filled + take):
                        buf[i] = (buf[i] + val) & 0xFF
                filled += take
                self.pending = None if take == rem else ("fill", val, rem - take)
            else:
                _k, rem = self.pending
                step = min(rem, len(buf) - filled, 8192)
                data = self.code.read_exact(step)
                for i in range(step):
                    buf[filled + i] = (buf[filled + i] + data[i]) & 0xFF
                filled += step
                self.pending = None if step == rem else ("copy", rem - step)

    def is_exhausted(self):
        return (self.pending is None and self.ctrl.remaining() == 0
                and self.code.remaining() == 0)


def slice_sections(slice_bytes: bytes, header):
    """Split a whole slice into its four raw sections (raw-only gate)."""
    if header["compress_type"]:
        raise ValueError(f"UnsupportedCompression {header['compress_type']!r}")
    out = []
    pos = header["header_len"]
    for idx, (unc, comp) in enumerate(header["sections"]):
        if comp != 0:
            raise ValueError(f"UnsupportedCompressedSection {idx}")
        out.append(slice_bytes[pos:pos + unc])
        if len(out[-1]) != unc:
            raise ValueError("Truncated")
        pos += unc
    if pos != len(slice_bytes):
        raise ValueError("SectionSizeMismatch(trailing)")
    return out


def apply_slice(old: bytes, slice_bytes: bytes, *, inplace=False, chunk=65536):
    """Python reference apply, mirroring apply.rs.

    disjoint (inplace=False): old is read-only, output is a new bytes.
    inplace=True: `old` is copied into a shared bytearray `f` that is
    also the output (starts at old length; output cursor writes into
    it; truncated/extended to new_size at the end) — same-file
    read-chunk-then-write semantics with the given chunk size. Returns
    bytes. Raises ValueError with crate refusal names.
    """
    header = parse_header(slice_bytes)
    if len(old) != header["old_size"]:
        raise ValueError(f"OldSizeMismatch declared={header['old_size']} actual={len(old)}")
    covers_s, rle_ctrl, rle_code, literals_s = slice_sections(slice_bytes, header)
    covers, tail = parse_covers(covers_s, header)
    rle = RleDecoder(rle_ctrl, rle_code)
    lit = Reader(literals_s)
    f = bytearray(old) if inplace else None
    out = bytearray() if not inplace else None

    def write_at(pos, data):
        if inplace:
            if pos + len(data) > len(f):
                f.extend(b"\x00" * (pos + len(data) - len(f)))
            f[pos:pos + len(data)] = data
        else:
            assert pos == len(out)
            out.extend(data)

    def read_old(pos, n):
        return bytes(f[pos:pos + n]) if inplace else old[pos:pos + n]

    out_pos = 0
    for cov in covers:
        left = cov["copy_len"]
        while left > 0:
            step = min(left, chunk)
            data = lit.read_exact(step)
            write_at(out_pos, data)
            rle.skip(step)
            out_pos += step
            left -= step
        left = cov["cover_len"]
        done = 0
        while left > 0:
            step = min(left, chunk)
            buf = bytearray(read_old(cov["old_pos"] + done, step))
            if len(buf) != step:
                raise ValueError("Truncated")
            rle.add(buf)
            write_at(out_pos, bytes(buf))
            out_pos += step
            done += step
            left -= step
    left = tail
    while left > 0:
        step = min(left, chunk)
        data = lit.read_exact(step)
        write_at(out_pos, data)
        rle.skip(step)
        out_pos += step
        left -= step
    if lit.remaining() != 0:
        raise ValueError("SectionSizeMismatch(literals)")
    if not rle.is_exhausted():
        raise ValueError("SectionSizeMismatch(rle)")
    if inplace:
        del f[header["new_size"]:]
        if len(f) < header["new_size"]:
            f.extend(b"\x00" * (header["new_size"] - len(f)))
        return bytes(f)
    return bytes(out)


def percentile(sorted_vals, q):
    if not sorted_vals:
        return None
    idx = min(len(sorted_vals) - 1, int(q * len(sorted_vals)))
    return sorted_vals[idx]


def dist_stats(vals):
    vals = sorted(vals)
    if not vals:
        return dict(count=0)
    return dict(count=len(vals), min=vals[0], p50=percentile(vals, 0.50),
                p90=percentile(vals, 0.90), p99=percentile(vals, 0.99),
                max=vals[-1], sum=sum(vals))
