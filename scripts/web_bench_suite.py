#!/usr/bin/env python3
"""Reproducible web-render benchmark suite for aris.

Drives `web_benchmark` over a set of pages, samples each one several times, and
reports per-stage medians. Optionally compares each frame against a saved
baseline (pixel-difference percentage) so a rendering regression shows up as a
number rather than as "the picture looks off".

Every input is a URL or a local file. Network pages are the point of the suite,
but they are never required: `--only-offline` restricts a run to the local
fixtures, so the suite still produces a usable report on a disconnected host.

Usage:
    scripts/web_bench_suite.py                       # default set, 3 samples
    scripts/web_bench_suite.py --samples 5
    scripts/web_bench_suite.py --only-offline
    scripts/web_bench_suite.py --baseline-dir bench/baseline   # compare
    scripts/web_bench_suite.py --update-baseline              # write baselines

The binary is located via `--binary`, then `$ARIS_WEB_BENCHMARK`, then a debug
build under the workspace target dir. Build it with:

    cargo build -p aris-render --features "net js" --bin web_benchmark

Exit codes: 0 all pages rendered and (if comparing) within tolerance,
1 a page failed to render, 2 bad arguments, 3 a baseline drifted past tolerance.
"""

from __future__ import annotations

import argparse
import json
import os
import statistics
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

# Pages the suite renders by default. Kept small and stable: a benchmark that is
# flaky about *whether* it runs is worse than one that measures fewer pages.
DEFAULT_PAGES = [
    ("example.com", "https://example.com", "tiny, no CSS of its own"),
    ("rust-lang.org", "https://www.rust-lang.org", "marketing page, web fonts"),
    ("blog.rust-lang.org", "https://blog.rust-lang.org", "list page, dark section"),
    ("docs.rs", "https://docs.rs", "docs index, many links"),
]

# Local fixtures the suite writes itself, so `--only-offline` always has inputs.
LOCAL_FIXTURES = {
    "fixture-basic.html": """<!DOCTYPE html>
<html><head><title>basic</title><style>
  body { margin: 0; font-family: sans-serif; background: #0d1117; color: #e6edf3; }
  header { background: #161b22; padding: 24px 40px; border-bottom: 1px solid #30363d; }
  h1 { margin: 0; font-size: 30px; color: #58a6ff; }
  .grid { display: flex; flex-wrap: wrap; gap: 16px; padding: 40px; }
  .card { width: 240px; padding: 20px; background: #161b22; border: 1px solid #30363d;
          border-radius: 8px; }
  .card h2 { margin: 0 0 8px; font-size: 18px; color: #7ee787; }
  .card p { margin: 0; font-size: 14px; color: #8b949e; line-height: 1.5; }
  .bar { height: 6px; background: #238636; border-radius: 3px; margin-top: 12px; }
</style></head>
<body><header><h1>aris headless benchmark</h1></header>
<div class="grid">
  <div class="card"><h2>Layout</h2><p>Flex, borders, radius, padding.</p>
    <div class="bar" style="width:80%"></div></div>
  <div class="card"><h2>Text</h2><p>Shaped and wrapped across lines.</p>
    <div class="bar" style="width:60%"></div></div>
  <div class="card"><h2>Paint</h2><p>Rasterised to RGBA.</p>
    <div class="bar" style="width:40%"></div></div>
</div></body></html>
""",
    "fixture-svg.html": """<!DOCTYPE html>
<html><body style="margin:0;background:#fff">
<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120" viewBox="0 0 200 120">
  <rect width="200" height="120" fill="#0f80c0"/>
  <circle cx="100" cy="60" r="40" fill="#e0b000"/>
</svg></body></html>
""",
    "fixture-deep.html": "<!DOCTYPE html><html><body>"
    + "<div>" * 200
    + "<p>nested</p>"
    + "</div>" * 200
    + "</body></html>",
}


def find_binary(explicit: str | None) -> Path:
    # An explicit --binary that does not exist is an error, not a hint to go
    # looking elsewhere: silently benchmarking a different build than the one
    # asked for is worse than failing.
    if explicit:
        path = Path(explicit)
        if not (path.is_file() and os.access(path, os.X_OK)):
            sys.stderr.write(f"--binary {explicit}: not an executable file\n")
            raise SystemExit(2)
    candidates = []
    if explicit:
        candidates.append(Path(explicit))
    env = os.environ.get("ARIS_WEB_BENCHMARK")
    if env:
        candidates.append(Path(env))
    root = Path(__file__).resolve().parent.parent
    for profile in ("debug", "release"):
        target = os.environ.get("CARGO_TARGET_DIR")
        if target:
            candidates.append(Path(target) / profile / "web_benchmark")
        candidates.append(root / "target" / profile / "web_benchmark")
    for candidate in candidates:
        if candidate.is_file() and os.access(candidate, os.X_OK):
            return candidate
    sys.stderr.write(
        "web_benchmark binary not found. Build it with:\n"
        "  cargo build -p aris-render --features \"net js\" --bin web_benchmark\n"
        "or pass --binary / set $ARIS_WEB_BENCHMARK.\n"
    )
    raise SystemExit(2)


def render_once(binary: Path, target: str, out_png: Path, width: int, height: int) -> dict:
    """Run the binary once and parse its BENCHMARK line."""
    try:
        proc = subprocess.run(
            [str(binary), target, str(out_png), str(width), str(height)],
            capture_output=True,
            text=True,
            timeout=300,
        )
    except subprocess.TimeoutExpired:
        # A hung page must be recorded as a failure, not kill the run with a
        # traceback (the exit-code contract lives in this script).
        return {"ok": False, "detail": [f"timeout: {target} exceeded 300s"]}
    if proc.returncode != 0:
        return {"ok": False, "detail": (proc.stderr or proc.stdout).strip().splitlines()[-1:] or ["?"]}
    for line in proc.stdout.splitlines():
        if not line.startswith("BENCHMARK "):
            continue
        fields = {}
        for token in line.split()[1:]:
            key, _, value = token.partition("=")
            fields[key] = value
        return {
            "ok": True,
            "html_bytes": int(fields.get("html_bytes", 0)),
            "load_ms": float(fields.get("load_ms", 0)),
            "render_ms": float(fields.get("render_ms", 0)),
            "write_ms": float(fields.get("write_ms", 0)),
            "total_ms": float(fields.get("total_ms", 0)),
        }
    return {"ok": False, "detail": ["no BENCHMARK line in output"]}


def read_png_rgba(path: Path) -> tuple[int, int, bytes]:
    """Decode an 8-bit RGBA PNG. Only what the benchmark writes is supported."""
    raw = path.read_bytes()
    if raw[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError(f"{path}: not a PNG")
    pos = 8
    width = height = 0
    idat = bytearray()
    while pos < len(raw):
        (length,) = struct.unpack(">I", raw[pos : pos + 4])
        kind = raw[pos + 4 : pos + 8]
        body = raw[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if kind == b"IHDR":
            width, height, depth, color = struct.unpack(">IIBB", body[:10])
            if depth != 8 or color != 6:
                raise ValueError(f"{path}: expected 8-bit RGBA")
        elif kind == b"IDAT":
            idat += body
        elif kind == b"IEND":
            break
    data = zlib.decompress(bytes(idat))
    stride = width * 4
    out = bytearray()
    prev = bytearray(stride)
    pos = 0
    while pos < len(data):
        filt = data[pos]
        pos += 1
        line = bytearray(data[pos : pos + stride])
        pos += stride
        if filt == 1:  # Sub
            for i in range(4, stride):
                line[i] = (line[i] + line[i - 4]) & 0xFF
        elif filt == 2:  # Up
            for i in range(stride):
                line[i] = (line[i] + prev[i]) & 0xFF
        elif filt == 3:  # Average
            for i in range(stride):
                left = line[i - 4] if i >= 4 else 0
                line[i] = (line[i] + ((left + prev[i]) >> 1)) & 0xFF
        elif filt == 4:  # Paeth
            for i in range(stride):
                a = line[i - 4] if i >= 4 else 0
                b = prev[i]
                c = prev[i - 4] if i >= 4 else 0
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pred = a if (pa <= pb and pa <= pc) else (b if pb <= pc else c)
                line[i] = (line[i] + pred) & 0xFF
        out += line
        prev = line
    return width, height, bytes(out)


def diff_ratio(a: Path, b: Path) -> float | None:
    """Fraction of pixels that differ by more than a small threshold."""
    try:
        wa, ha, ra = read_png_rgba(a)
        wb, hb, rb = read_png_rgba(b)
    except (ValueError, OSError, zlib.error) as exc:
        sys.stderr.write(f"baseline compare skipped: {exc}\n")
        return None
    if (wa, ha) != (wb, hb):
        return 1.0
    differing = 0
    for i in range(0, len(ra), 4):
        if (
            abs(ra[i] - rb[i]) > 8
            or abs(ra[i + 1] - rb[i + 1]) > 8
            or abs(ra[i + 2] - rb[i + 2]) > 8
        ):
            differing += 1
    return differing / (wa * ha) if wa * ha else 0.0


def median(values: list[float]) -> float:
    return statistics.median(values) if values else float("nan")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", help="path to the web_benchmark binary")
    parser.add_argument("--samples", type=int, default=3, help="runs per page (default 3)")
    parser.add_argument("--width", type=int, default=1280)
    parser.add_argument("--height", type=int, default=800)
    parser.add_argument("--out-dir", default="bench/out", help="where frames are written")
    parser.add_argument("--baseline-dir", help="compare frames against this directory")
    parser.add_argument("--update-baseline", action="store_true", help="write this run's frames as the baseline")
    parser.add_argument("--tolerance", type=float, default=0.5, help="max %% of differing pixels (default 0.5)")
    parser.add_argument("--only-offline", action="store_true", help="local fixtures only, no network")
    parser.add_argument("--json", help="also write the results as JSON here")
    args = parser.parse_args()

    if args.samples < 1:
        parser.error("--samples must be >= 1")

    binary = find_binary(args.binary)
    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    fixtures_dir = out_dir / "fixtures"
    fixtures_dir.mkdir(exist_ok=True)
    for name, body in LOCAL_FIXTURES.items():
        (fixtures_dir / name).write_text(body, encoding="utf-8")

    pages: list[tuple[str, str, str]] = []
    if not args.only_offline:
        pages.extend(DEFAULT_PAGES)
    for name in LOCAL_FIXTURES:
        pages.append((f"local:{name}", str(fixtures_dir / name), "offline fixture"))

    results = []
    failures = 0
    print(f"binary: {binary}")
    print(f"viewport: {args.width}x{args.height}, samples: {args.samples}\n")
    header = f"{'page':<28}{'kind':<10}{'html':>9}{'load':>9}{'render':>9}{'total':>9}"
    if args.baseline_dir:
        header += f"{'diff%':>8}"
    print(header)
    print("-" * len(header))

    for label, target, kind in pages:
        kind_tag = "net" if target.startswith("http") else "local"
        samples = []
        frame = out_dir / f"{label.replace(':', '-').replace('/', '_')}.png"
        for _ in range(args.samples):
            sample = render_once(binary, target, frame, args.width, args.height)
            if not sample["ok"]:
                failures += 1
                print(f"{label:<28}{kind_tag:<10}  FAILED: {sample['detail'][0][:60]}")
                break
            samples.append(sample)
        else:
            load = median([s["load_ms"] for s in samples])
            render = median([s["render_ms"] for s in samples])
            total = median([s["total_ms"] for s in samples])
            html_bytes = samples[0]["html_bytes"]
            line = f"{label:<28}{kind_tag:<10}{html_bytes:>9}{load:>8.0f}m{render:>8.0f}m{total:>8.0f}m"
            diff = None
            if args.baseline_dir:
                baseline = Path(args.baseline_dir) / frame.name
                if args.update_baseline:
                    # This run is the new reference; comparing it to itself
                    # would only print a misleading 0.00%.
                    line += f"{'written':>8}"
                elif baseline.is_file():
                    diff = diff_ratio(baseline, frame)
                    line += f"{diff * 100:>7.2f}%" if diff is not None else f"{'n/a':>8}"
                else:
                    line += f"{'missing':>8}"
            print(line)
            results.append(
                {
                    "page": label,
                    "kind": kind_tag,
                    "target": target,
                    "description": kind,
                    "html_bytes": html_bytes,
                    "load_ms_median": round(load, 1),
                    "render_ms_median": round(render, 1),
                    "total_ms_median": round(total, 1),
                    "samples": len(samples),
                    "diff_ratio": diff,
                    "frame": str(frame),
                }
            )
            if args.update_baseline and args.baseline_dir:
                dest = Path(args.baseline_dir) / frame.name
                dest.parent.mkdir(parents=True, exist_ok=True)
                dest.write_bytes(frame.read_bytes())

    print()
    if failures:
        print(f"{failures} page(s) failed to render.")
    drifted = (
        []
        if args.update_baseline
        else [r for r in results if r.get("diff_ratio") is not None and r["diff_ratio"] * 100 > args.tolerance]
    )
    if args.baseline_dir:
        if drifted:
            print(f"{len(drifted)} frame(s) drifted past {args.tolerance}%:")
            for row in drifted:
                print(f"  {row['page']}: {row['diff_ratio'] * 100:.2f}%")
        elif results:
            print(f"All {len(results)} frame(s) within {args.tolerance}% of the baseline.")

    if args.json:
        Path(args.json).parent.mkdir(parents=True, exist_ok=True)
        Path(args.json).write_text(json.dumps({"results": results}, indent=2) + "\n", encoding="utf-8")
        print(f"json: {args.json}")

    if failures:
        return 1
    if drifted:
        return 3
    return 0


if __name__ == "__main__":
    sys.exit(main())