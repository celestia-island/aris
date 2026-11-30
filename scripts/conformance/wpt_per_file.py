#!/usr/bin/env python3
"""Run the aris WPT runner one test file at a time, each with a time limit.

``wpt_runner`` walks a directory and runs every test in one process. One test
that never returns (the script bridge can loop forever on some inputs) then
loses the whole measurement. This driver builds the runner once, starts it
once per file on a directory that holds only that file (a symlink), and
records a file that exceeds the limit as ``timeout`` instead of waiting.

Usage:
    python3 scripts/conformance/wpt_per_file.py
    python3 scripts/conformance/wpt_per_file.py --wpt-dir tests/wpt/wpt-master/dom --limit 60

Writes ``scripts/conformance/wpt_results.json``: the schema ``wpt_report.py``
reads, plus the provenance fields ``aris_commit``, ``wpt_commit``, ``measured``
and ``per_file_limit_seconds``. Fetch the tests first with
``python3 scripts/fetch_wpt.py``.
"""

from __future__ import annotations

import argparse
import datetime
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
DEFAULT_DIR = "tests/wpt/wpt-master/dom"
DEFAULT_OUT = "scripts/conformance/wpt_results.json"
FEATURES = ["desktop", "winit", "js"]


def positive(text: str) -> int:
    """Argparse type: a whole number of one or more."""
    try:
        value = int(text)
    except ValueError:
        raise argparse.ArgumentTypeError(f"{text!r} is not a whole number") from None
    if value < 1:
        raise argparse.ArgumentTypeError(f"{text!r} must be at least 1")
    return value


def git_short(cwd: Path) -> str:
    result = subprocess.run(["git", "rev-parse", "--short", "HEAD"], cwd=cwd, capture_output=True, text=True)
    return result.stdout.strip() if result.returncode == 0 else "unknown"


def runner_path() -> str:
    """Build `wpt_runner` once and return its executable path.

    The path is read from cargo's own message stream, so it is right whatever
    the build-directory layout is.
    """
    try:
        build = subprocess.run(
            ["cargo", "build", "--locked", "--message-format=json", "-p", "aris-render",
             "--features", " ".join(FEATURES), "--bin", "wpt_runner"],
            cwd=ROOT, capture_output=True, text=True,
        )
    except FileNotFoundError:
        raise SystemExit("wpt_per_file: cargo not found on PATH") from None
    if build.returncode != 0:
        raise SystemExit(f"wpt_per_file: cargo build failed:\n{build.stderr[-2000:]}")
    for line in build.stdout.splitlines():
        try:
            message = json.loads(line)
        except ValueError:
            continue
        executable = message.get("executable")
        if executable:
            return executable
    raise SystemExit("wpt_per_file: cargo reported no executable for wpt_runner")


def collect(wpt_dir: Path) -> list[Path]:
    """The files `wpt_runner` would run: every `*.html` but references and manual tests, sorted."""
    return sorted(
        path for path in wpt_dir.rglob("*.html")
        if not path.name.endswith("-ref.html") and ".manual." not in path.name
    )


def run_one(runner: str, wpt_dir: Path, path: Path, box_root: Path, limit: int) -> dict:
    rel = path.relative_to(wpt_dir).as_posix()
    box = box_root / str(threading.get_ident())
    box.mkdir(parents=True, exist_ok=True)
    link = box / path.name
    started = time.time()
    try:
        link.symlink_to(path)
        try:
            run = subprocess.run(
                [runner, str(box)], cwd=ROOT, env=dict(os.environ, RUST_LOG=""),
                capture_output=True, text=True, timeout=limit,
            )
        except subprocess.TimeoutExpired:
            return {"file": rel, "status": "timeout", "tests": 0, "pass": 0, "fail": 0,
                    "reason": f"no result within {limit} s", "seconds": round(time.time() - started, 1)}
        entry = {"file": rel, "status": "crash", "tests": 0, "pass": 0, "fail": 0,
                 "reason": f"exit {run.returncode} without a result"}
        try:
            results = json.loads(run.stdout)["results"]
            if results:
                entry = dict(results[0], file=rel)
        except (ValueError, KeyError, IndexError, TypeError):
            pass
        entry["seconds"] = round(time.time() - started, 1)
        return entry
    finally:
        link.unlink(missing_ok=True)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--wpt-dir", default=DEFAULT_DIR, help="directory of WPT tests (default: %(default)s)")
    parser.add_argument("--limit", type=positive, default=60, help="seconds allowed per file (default: %(default)s)")
    parser.add_argument("--workers", type=positive, default=6, help="files run at once (default: %(default)s)")
    parser.add_argument("--out", default=DEFAULT_OUT, help="result file to write (default: %(default)s)")
    args = parser.parse_args()

    wpt_dir = (ROOT / args.wpt_dir).resolve()
    out = ROOT / args.out
    if not out.parent.is_dir():
        raise SystemExit(f"wpt_per_file: {out.parent} is not a directory")
    files = collect(wpt_dir)
    if not files:
        raise SystemExit(f"wpt_per_file: no test files under {wpt_dir} — run scripts/fetch_wpt.py first")

    runner = runner_path()
    started = time.time()
    with tempfile.TemporaryDirectory(prefix="aris-wpt-per-file-") as box_root:
        with ThreadPoolExecutor(max_workers=args.workers) as pool:
            results = list(pool.map(lambda path: run_one(runner, wpt_dir, path, Path(box_root), args.limit), files))

    tests = sum(r["tests"] for r in results)
    passed = sum(r["pass"] for r in results)
    data = {
        "aris_commit": git_short(ROOT),
        "wpt_commit": git_short(wpt_dir),
        "measured": datetime.date.today().isoformat(),
        "per_file_limit_seconds": args.limit,
        "total_files": len(results),
        "total_tests": tests,
        "total_pass": passed,
        "total_fail": sum(r["fail"] for r in results),
        "total_skip": sum(1 for r in results if r["status"] == "skip"),
        "total_timeout": sum(1 for r in results if r["status"] == "timeout"),
        "pass_rate": round(100 * passed / tests) if tests else 0,
        "results": results,
    }
    out.write_text(json.dumps(data, indent=1) + "\n")
    print(
        f"files={len(results)} tests={tests} pass={data['total_pass']} fail={data['total_fail']} "
        f"skip={data['total_skip']} timeout={data['total_timeout']} "
        f"crash={sum(1 for r in results if r['status'] == 'crash')} in {time.time() - started:.0f}s -> {args.out}"
    )
    return 0



if __name__ == "__main__":
    sys.exit(main())
