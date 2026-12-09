#!/usr/bin/env python3
"""aris — obtain or build U-Boot for a target board.

For Rockchip boards (RK3566/RK3588), U-Boot consists of two artifacts:
  - idbloader.img  — SPL + DDR init, written at SD offset 32KB (sector 64)
  - u-boot.itb     — U-Boot proper FIT image, written at SD offset 8MB

Strategy (in order of preference):
  1. Use prebuilt binaries from board directory (configs/board/<board>/uboot/)
  2. Download prebuilt from official vendor/manufacturer
  3. Build from mainline U-Boot source inside Docker (needs aarch64 GCC)

Usage:
    python3 scripts/build_uboot.py nanopi-r3s
    python3 scripts/build_uboot.py nanopi-r3s --build   # build from source

Options:
    --output-dir <dir>    where the artifacts go (default: the board directory
                          the layout module defines). `build.py` passes its own
                          so the child writes where the parent will read.
    --configs-dir <dir>   root for the prebuilt lookup (<dir>/board/<board>/uboot/);
                          defaults to the checkout's configs/.
    --dry-run             report where the artifacts would go and stop: no
                          clone, no container, and **nothing created on disk**.
                          Exit status 0 — it answered the question it was
                          asked; 1 is reserved for a real failure.
"""
from __future__ import annotations

import os
import shutil
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent / "utils"))
import build_env
import build_layout
import cli_format as cf

PROJECT_ROOT = Path(__file__).resolve().parent.parent

# Prebuilt U-Boot download URLs keyed by board name.
# These point to FriendlyELEC's official GitHub release assets.
PREBUILT_URLS = {
    "nanopi-r3s": {
        # FriendlyELEC rk3568 uboot works for rk3566 nanopi-r3s
        # We bundle our own prebuilt in configs/board/nanopi-r3s/uboot/ instead.
    },
}


def find_prebuilt(board: str, configs_root: Path | None = None) -> dict[str, Path] | None:
    """Look for prebuilt U-Boot artifacts in <configs>/board/<board>/uboot/.

    ``configs_root`` defaults to ``<checkout>/configs``; a caller may pass
    another root explicitly.
    """
    uboot_dir = (configs_root or PROJECT_ROOT / "configs") / "board" / board / "uboot"
    artifacts = {}
    for name in ("idbloader.img", "u-boot.itb"):
        p = uboot_dir / name
        if p.exists():
            artifacts[name] = p
    if "idbloader.img" in artifacts and "u-boot.itb" in artifacts:
        return artifacts
    return None


#: Boards U-Boot can be built for from source. Kept at module level so a test
#: can add a fixture board without patching a function.
UBOOT_BOARD_CFG = {
    "nanopi-r3s": {
        "defconfig": "nanopi-r3s-rk3566_defconfig",
        "arch": "arm64",
    },
}


def build_uboot_docker(board: str, output_dir: Path, *,
                       dry_run: bool = False) -> dict[str, Path] | None:
    """Build U-Boot from mainline source inside a Docker container.

    Uses the official U-Boot defconfig for the board. Produces
    idbloader.img and u-boot.itb.

    ``dry_run`` is passed explicitly by the caller (the entry's ``--dry-run``);
    it is deliberately **not** read from the environment. An environment
    variable is invisible to anyone reading the command line, so whoever sets
    it silently gets a loader-less image while every message says the build
    succeeded.

    A dry run has **no side effects at all** — it returns before the
    destination is created. Creating it was the one thing this branch still
    did, and it did it only here (the prebuilt branch is clean), so the same
    flag behaved differently depending on what happened to be on disk.

    MUT:dry-run-mkdir — move the ``mkdir`` back above the ``dry_run`` return and
    test_dry_run_succeeds_and_creates_nothing goes red ("the dry run created …").
    MUT:uboot-docker-mkdir — delete the ``mkdir`` entirely and
    test_docker_branch_creates_its_own_destination goes red (a real run leaves
    no destination).
    """
    board_cfg = UBOOT_BOARD_CFG

    # Dry run: stop here, before the destination, the defconfig lookup, and any
    # network or docker activity. What it proves is that the call reached this
    # point with an acceptable destination — idbloader.img / u-boot.itb are real
    # U-Boot build outputs, so a dry run can never stage anything.
    if dry_run:
        cf.info(f"  Dry run: destination would be {output_dir}, no clone, no container")
        return None

    # This function owns its destination: the entry above no longer creates one
    # on its behalf, so a subprocess call that arrives with a path that does not
    # exist yet still gets its artifacts. Callers: `build.py` through
    # `__main__` (which reads the artifacts back out of this same directory).
    output_dir.mkdir(parents=True, exist_ok=True)

    cfg = board_cfg.get(board)
    if not cfg:
        cf.fail(f"No U-Boot build config for board '{board}'")
        return None

    cf.info(f"  Building U-Boot from mainline source ({cfg['defconfig']})")
    cf.info("  This requires Docker and ~2GB download (one-time)")

    uboot_src = PROJECT_ROOT / "uboot-src"
    docker_image = "ubuntu:22.04"

    # Clone U-Boot if not present
    if not (uboot_src / ".git").exists():
        cf.pending("  Cloning mainline U-Boot...")
        subprocess.run(
            ["git", "clone", "--depth=1",
             "https://github.com/u-boot/u-boot.git",
             str(uboot_src)],
            check=False,
        )

    if not (uboot_src / "Makefile").exists():
        cf.fail("Failed to clone U-Boot source")
        return None

    # Build in Docker with cross-compiler
    cmd = f"""
set -ex
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq build-essential bc bison flex libssl-dev \
    libgnutls28-dev swig gcc-aarch64-linux-gnu python3-dev \
    >/dev/null 2>&1

cd /uboot
make CROSS_COMPILE=aarch64-linux-gnu- {cfg['defconfig']}
make CROSS_COMPILE=aarch64-linux-gnu- -j$(nproc) tools

# idbloader.img = spl/u-boot-spl.bin wrapped with Rockchip header
if [ -f spl/u-boot-spl.bin ]; then
    ./tools/mkimage -n -T rksd -d spl/u-boot-spl.bin /output/idbloader.img
fi

# u-boot.itb is produced by the main build
if [ -f u-boot.itb ]; then
    cp u-boot.itb /output/u-boot.itb
fi

echo "BUILD_OK"
"""

    result = subprocess.run(
        [*build_env.docker_cmd(), "run", "--rm",
         "-v", f"{uboot_src}:/uboot",
         "-v", f"{output_dir}:/output",
         docker_image,
         "bash", "-c", cmd],
        capture_output=True, text=True,
    )

    if result.returncode != 0:
        cf.fail("U-Boot Docker build failed")
        cf.info(result.stderr[-500:] if result.stderr else "")
        return None

    artifacts = {}
    for name in ("idbloader.img", "u-boot.itb"):
        p = output_dir / name
        if p.exists():
            artifacts[name] = p

    if artifacts:
        cf.ok(f"  Built: {list(artifacts.keys())}")
        return artifacts

    cf.fail("U-Boot build produced no artifacts")
    return None


def obtain_uboot(board: str, output_dir: Path, force_build: bool = False,
                 configs_root: Path | None = None, *,
                 dry_run: bool = False) -> dict[str, Path] | None:
    """Main entry: obtain U-Boot artifacts for a board.

    ``dry_run`` reports what would happen and stages nothing: no copy, no
    clone, no container.
    """
    cf.step(f"Obtaining U-Boot for {board}")

    # Strategy 1: prebuilt in board directory
    if not force_build:
        prebuilt = find_prebuilt(board, configs_root)
        if prebuilt:
            if dry_run:
                cf.info(f"  Dry run: would stage {list(prebuilt.keys())}, nothing written")
                return None
            cf.ok(f"  Found prebuilt: {list(prebuilt.keys())}")
            result = {}
            output_dir.mkdir(parents=True, exist_ok=True)
            for name, src in prebuilt.items():
                dst = output_dir / name
                shutil.copy2(src, dst)
                result[name] = dst
            return result

    # Strategy 2: build from source in Docker
    return build_uboot_docker(board, output_dir, dry_run=dry_run)


if __name__ == "__main__":
    if build_env.wsl_main_guard():
        sys.exit(0)
    import argparse
    parser = argparse.ArgumentParser(description="Obtain U-Boot for a board")
    parser.add_argument("board", nargs="?", default="nanopi-r3s")
    parser.add_argument("--build", action="store_true", help="Build from source (Docker)")
    parser.add_argument("--dry-run", action="store_true",
                        help="Report the destination and stop: no clone, no container, "
                             "nothing written. Exits 0 on success; 1 means a real failure.")
    parser.add_argument("--output-dir", default=None,
                        help="Artifact directory to write into. build.py passes its own, "
                             "because it is the side that reads the artifacts back; "
                             "defaults to the layout module's path for this board.")
    parser.add_argument("--configs-dir", default=None,
                        help="Where to look for prebuilt artifacts "
                             "(<dir>/board/<board>/uboot/). Defaults to the checkout's configs/.")
    args = parser.parse_args()

    # The caller's directory wins: `build.py` looks for idbloader.img /
    # u-boot.itb in the directory it built, so a child that wrote anywhere else
    # would silently produce a loader-less image. Anything the child resolves
    # for itself is only the default for a standalone run.
    #
    # `None` means "not given, resolve it"; an empty string is a caller bug and
    # exits rather than falling back — a fallback would put artifacts in the
    # checkout's (gitignored) target/output, where `git status` still looks
    # clean and nobody notices the build went somewhere else.
    try:
        output_arg = build_layout.require_path_argument(args.output_dir, "--output-dir")
        configs_arg = build_layout.require_path_argument(args.configs_dir, "--configs-dir")
    except build_layout.InvalidPathArgument as exc:
        print(f"build_uboot: {exc}", file=sys.stderr)
        sys.exit(2)

    # One gate for the board name, before any path is built from it. Without
    # this the name only reached ``board_name`` on the default-directory path,
    # so an explicit ``--output-dir`` left ``configs/board/<board>/uboot`` — the
    # prebuilt lookup — unguarded.
    try:
        board = build_layout.board_name(args.board)
    except build_layout.InvalidBoardName as exc:
        print(f"build_uboot: {exc}", file=sys.stderr)
        sys.exit(2)

    # The destination is created by whoever writes into it —
    # build_uboot_docker creates its own before it does anything else, and the
    # prebuilt branch gets it made in obtain_uboot. This entry keeps no copy of
    # that step, so there is one place to keep right, not two.
    out = Path(output_arg) if output_arg is not None else None
    if out is None:
        out = build_layout.board_output_dir(PROJECT_ROOT, board)
    result = obtain_uboot(board, out, force_build=args.build,
                          configs_root=Path(configs_arg) if configs_arg is not None else None,
                          dry_run=args.dry_run)
    if result:
        print("\nU-Boot artifacts:")
        for name, path in result.items():
            print(f"  {name}: {path}")
    elif args.dry_run:
        # A dry run that resolved its destination is a *success*: it is the
        # documented way to ask where the artifacts would go, and `1` is the
        # real-failure code, so a caller chaining with `&&` would break on a
        # question that was answered fine.
        print(f"\nDry run: nothing staged. Destination would be {out}")
    else:
        sys.exit(1)
