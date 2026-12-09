#!/usr/bin/env python3
"""aris — flash firmware image to SD card.

Usage:
    python3 scripts/flash_sd.py [-b BOARD] /dev/sdX
    python3 scripts/flash_sd.py /dev/sdb
    python3 scripts/flash_sd.py -b nanopi-r3s /dev/sdb
"""
from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent / "utils"))
import build_layout
import cli_format as cf

PROJECT_ROOT = Path(__file__).resolve().parent.parent


def find_latest_image() -> Path | None:
    # Candidate files are exactly the ones build_image.py writes; a stale
    # image under an older name is never a candidate (see the module).
    return build_layout.find_latest_image(PROJECT_ROOT)


def main() -> int:
    import argparse

    parser = argparse.ArgumentParser(description="Flash aris firmware to SD card")
    parser.add_argument("device", help="Block device (e.g. /dev/sdb)")
    parser.add_argument("-b", "--board", default=None, help="Board name")
    args = parser.parse_args()

    # Validate the board before touching the device: a bad name is a caller
    # error and must be reported as such, not masked by "device not found".
    board = None
    if args.board is not None:
        try:
            board = build_layout.board_name(args.board)
        except build_layout.InvalidBoardName as exc:
            cf.fail(str(exc))
            return 2

    device = args.device
    if not os.path.exists(device):
        cf.fail(f"Device not found: {device}")
        cf.info("  Check with: lsblk")
        return 1

    if board is not None:
        image_path = build_layout.image_path(PROJECT_ROOT, board)
    else:
        image_path = find_latest_image()

    if not image_path or not image_path.exists():
        cf.fail("Image not found. Run build first.")
        return 1

    cf.section(f"Flashing {image_path.name} to {device}")
    cf.warn("This will DESTROY all data on the device.")
    response = input("Continue? [y/N] ")
    if response.lower() != "y":
        cf.info("Aborted.")
        return 0

    cf.pending("Writing image...")
    result = subprocess.run(
        ["sudo", "dd",
         f"if={image_path}",
         f"of={device}",
         "bs=4M",
         "status=progress",
         "conv=fsync"],
    )
    if result.returncode != 0:
        cf.fail("dd failed")
        return 1

    subprocess.run(["sync"], check=False)
    cf.ok("Firmware flashed successfully")
    cf.info("Remove SD card and insert into device.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
