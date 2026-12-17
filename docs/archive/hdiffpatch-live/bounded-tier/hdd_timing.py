#!/usr/bin/env python3
"""Wall-time timing of the three in-place copy schedules on this
machine's game disk (E:, Seagate ST1000LM048 HDD; 12 GiB RAM).

Synthetic uniform-shift transform, chunk-granularity, one handle:
384 x 1 MiB chunks; dest chunk j>=SHIFT takes old chunk j-SHIFT
(SHIFT=6 => 6 MiB bounce, near the measured demoted-file shift
p50 of 1.4-5.9 MiB); dest chunks < SHIFT are new bytes. Schedules:

  ordered   shipped Ordered descending, 512 KiB pieces alternating
            read/write per piece (copy_within shape)
  banded    64 MiB bands: capture band sources (source-ascending,
            whole chunks in RAM), then write band descending
  staged    capture all sources (dest-ascending), write ascending
  seqcopy   in-place sequential read/write same offsets (bandwidth
            reference)

All timed IO is unbuffered (FILE_FLAG_NO_BUFFERING via ctypes) so
the page cache does not serve the runs; the work file is a fresh
buffered copy of the template per rep (untimed). Buffers and
offsets are 4096-aligned as NO_BUFFERING requires. Caveats: the
drive's own cache (~file size halves) and NTFS allocation of the
fresh copy still apply; treat ratios, not absolutes, as the
signal. Output: timing-stats.json beside this script.

Usage: python hdd_timing.py [--workdir DIR] [--reps 3] [--chunks 384]
"""
import argparse
import ctypes
import json
import shutil
import statistics
import sys
import time
from pathlib import Path

kernel32 = ctypes.WinDLL("kernel32", use_errno=True)
kernel32.CreateFileW.restype = ctypes.c_void_p
kernel32.CreateFileW.argtypes = [ctypes.c_wchar_p, ctypes.c_ulong,
                                ctypes.c_ulong, ctypes.c_void_p,
                                ctypes.c_ulong, ctypes.c_ulong, ctypes.c_void_p]
kernel32.SetFilePointerEx.restype = ctypes.c_int
kernel32.SetFilePointerEx.argtypes = [ctypes.c_void_p, ctypes.c_longlong,
                                      ctypes.POINTER(ctypes.c_longlong),
                                      ctypes.c_ulong]
kernel32.ReadFile.restype = ctypes.c_int
kernel32.ReadFile.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_ulong,
                              ctypes.POINTER(ctypes.c_ulong), ctypes.c_void_p]
kernel32.WriteFile.restype = ctypes.c_int
kernel32.WriteFile.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_ulong,
                               ctypes.POINTER(ctypes.c_ulong), ctypes.c_void_p]
kernel32.CloseHandle.argtypes = [ctypes.c_void_p]
kernel32.FlushFileBuffers.argtypes = [ctypes.c_void_p]
GENERIC_READ = 0x80000000
GENERIC_WRITE = 0x40000000
OPEN_EXISTING = 3
FILE_FLAG_NO_BUFFERING = 0x20000000
INVALID_HANDLE = ctypes.c_void_p(-1).value

CHUNK = 1024 * 1024
PIECE = 512 * 1024
SHIFT = 6
BAND_CHUNKS = 64


def pattern_byte(i):
    return ((i * 31 + 7) % 251) + 1


class AlignedBuf:
    def __init__(self, size):
        self.raw = ctypes.create_string_buffer(size + 4096)
        addr = ctypes.addressof(self.raw)
        aligned = (addr + 4095) & ~4095
        self._factory = ctypes.c_char * size
        self.view = self._factory.from_address(aligned)
        self.size = size

    def bytes(self):
        return bytes(self.view)


def open_nb(path):
    h = kernel32.CreateFileW(str(path), GENERIC_READ | GENERIC_WRITE, 0,
                             None, OPEN_EXISTING, FILE_FLAG_NO_BUFFERING, None)
    if h == INVALID_HANDLE or h is None:
        raise OSError(ctypes.get_last_error(), f"CreateFileW {path}")
    return h


def seek(h, off):
    big = ctypes.c_longlong(off)
    if not kernel32.SetFilePointerEx(h, big, None, 0):  # FILE_BEGIN=0
        e = ctypes.get_errno()
        raise OSError(e, f"SetFilePointerEx h={h} off={off}: "
                         f"{ctypes.WinError(e)}")


def _addr(buf):
    return ctypes.addressof(buf.view) if hasattr(buf, "view") \
        else ctypes.addressof(buf)


def read_exact(h, buf, n):
    got = ctypes.c_ulong(0)
    ok = kernel32.ReadFile(h, _addr(buf), n, ctypes.byref(got), None)
    if not ok or got.value != n:
        raise OSError(ctypes.get_last_error(), f"ReadFile got={got.value} want={n}")


def write_exact(h, buf, n):
    put = ctypes.c_ulong(0)
    ok = kernel32.WriteFile(h, _addr(buf), n, ctypes.byref(put), None)
    if not ok or put.value != n:
        raise OSError(ctypes.get_last_error(), f"WriteFile put={put.value} want={n}")


def make_template(path, nchunks):
    if path.is_file():
        path.unlink()
    fill = {}
    with open(path, "wb", buffering=1024 * 1024) as f:
        for i in range(nchunks):
            b = pattern_byte(i)
            if b not in fill:
                fill[b] = bytes([b]) * CHUNK
            f.write(fill[b])
        f.flush()
    # push to platter before timing runs read unbuffered
    h = open_nb(path)
    kernel32.FlushFileBuffers(h)
    kernel32.CloseHandle(h)


def expected_byte(dest_idx):
    if dest_idx < SHIFT:
        return 0xEE
    return pattern_byte(dest_idx - SHIFT)


def verify(path, nchunks):
    with open(path, "rb", buffering=1024 * 1024) as f:
        for j in range(nchunks):
            data = f.read(CHUNK)
            if len(data) != CHUNK or data[0] != expected_byte(j) \
                    or data[-1] != expected_byte(j) \
                    or data.count(bytes([expected_byte(j)])) != CHUNK:
                return False
    return True


def write_new_chunks(h, tmp):
    ctypes.memmove(tmp.view, bytes([0xEE]) * CHUNK, CHUNK)
    for j in range(SHIFT - 1, -1, -1):
        seek(h, j * CHUNK)
        write_exact(h, tmp.view, CHUNK)


def run_ordered(h, nchunks, buf):
    for j in range(nchunks - 1, SHIFT - 1, -1):
        src = (j - SHIFT) * CHUNK
        dst = j * CHUNK
        for off in range(0, CHUNK, PIECE):
            seek(h, src + off)
            read_exact(h, buf.view, PIECE)
            seek(h, dst + off)
            write_exact(h, buf.view, PIECE)
    write_new_chunks(h, AlignedBuf(CHUNK))


def run_banded(h, nchunks, buf):
    dests = list(range(SHIFT, nchunks))
    bands = [dests[i:i + BAND_CHUNKS] for i in range(0, len(dests), BAND_CHUNKS)]
    # bands processed in descending dest order: lowest band = last slice
    for band in reversed(bands):
        captured = {}
        for j in sorted(band, key=lambda j: j - SHIFT):
            seek(h, (j - SHIFT) * CHUNK)
            read_exact(h, buf.view, CHUNK)
            captured[j] = buf.bytes()
        for j in sorted(band, reverse=True):
            seek(h, j * CHUNK)
            data = AlignedBuf(CHUNK)
            ctypes.memmove(data.view, captured[j], CHUNK)
            write_exact(h, data.view, CHUNK)
    write_new_chunks(h, AlignedBuf(CHUNK))


def run_staged(h, nchunks, buf):
    captured = {}
    for j in range(SHIFT, nchunks):
        seek(h, (j - SHIFT) * CHUNK)
        read_exact(h, buf.view, CHUNK)
        captured[j] = buf.bytes()
    for j in range(nchunks):
        seek(h, j * CHUNK)
        data = AlignedBuf(CHUNK)
        ctypes.memmove(data.view, captured.get(j, bytes([0xEE]) * CHUNK), CHUNK)
        write_exact(h, data.view, CHUNK)


def run_seqcopy(h, nchunks, buf):
    for j in range(nchunks):
        seek(h, j * CHUNK)
        read_exact(h, buf.view, CHUNK)
        seek(h, j * CHUNK)
        write_exact(h, buf.view, CHUNK)


RUNNERS = dict(ordered=run_ordered, banded=run_banded,
               staged=run_staged, seqcopy=run_seqcopy)


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--workdir", default=r"E:\Symlinks\Temp\opencode\banded-timing")
    ap.add_argument("--reps", type=int, default=3)
    ap.add_argument("--chunks", type=int, default=384)
    args = ap.parse_args()
    workdir = Path(args.workdir)
    workdir.mkdir(parents=True, exist_ok=True)
    template = workdir / "template.bin"
    work = workdir / "work.bin"
    print(f"building template {args.chunks} chunks...", flush=True)
    make_template(template, args.chunks)
    buf = AlignedBuf(CHUNK)
    results = {name: [] for name in RUNNERS}
    order_names = list(RUNNERS)
    for rep in range(args.reps):
        rotated = order_names[rep % len(order_names):] + order_names[:rep % len(order_names)]
        for name in rotated:
            shutil.copyfile(template, work)
            h = open_nb(work)
            t0 = time.perf_counter()
            RUNNERS[name](h, args.chunks, buf)
            kernel32.FlushFileBuffers(h)
            dt = time.perf_counter() - t0
            kernel32.CloseHandle(h)
            if name == "seqcopy":
                # bandwidth reference: identity copy, verify unchanged
                ok = True
                with open(work, "rb", buffering=1024 * 1024) as fh:
                    for j in range(args.chunks):
                        fh.seek(j * CHUNK)
                        if fh.read(1)[0] != pattern_byte(j):
                            ok = False
                            break
            else:
                ok = verify(work, args.chunks)
            results[name].append(dt)
            print(f"rep{rep} {name:8s} {dt:6.2f}s verify={ok}", flush=True)
            if not ok:
                raise SystemExit(f"verify failed for {name}")
    summary = {}
    for name, times in results.items():
        summary[name] = dict(times=times, median=statistics.median(times),
                             mean=statistics.mean(times))
        mib = args.chunks  # MiB read + MiB written ~= 2x in copy policies
        print(f"{name:8s} median={summary[name]['median']:.2f}s "
              f"mean={summary[name]['mean']:.2f}s ({2*mib/max(summary[name]['median'],1e-9):.0f} MiB/s r+w)")
    vol = dict(volume_serial="n/a")
    out = dict(workdir=str(workdir), chunks=args.chunks, chunk_bytes=CHUNK,
               shift_chunks=SHIFT, band_chunks=BAND_CHUNKS,
               note="FILE_FLAG_NO_BUFFERING timed IO; fresh buffered copy per rep (untimed); FlushFileBuffers inside timing",
               results=summary)
    dest = Path(__file__).resolve().parent / "timing-stats.json"
    dest.write_text(json.dumps(out, indent=1))
    print(f"[done] wrote {dest}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
