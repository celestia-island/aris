#!/usr/bin/env python3
"""aris — where the build chain puts a board's artifacts.

One fact, one home. The artifact directory and the SD-card image file name
are decided **here** and nowhere else; every script in the chain imports
this module instead of pasting its own copy of a path:

  ``scripts/build.py``       assembles the rootfs / kernel / U-Boot into it
  ``scripts/build_image.py`` reads that staging tree and writes the image
  ``scripts/flash_sd.py``    finds the image and dd's it to a card
  ``scripts/qemu_test.py``   boots the image already assembled

``.github/workflows/build-image.yml`` is YAML and cannot import Python, so it
keeps the path as a literal and a test
(``tests/unit/test_build_artifacts.py``) compares that literal against
:func:`image_relpath` — the workflow says in a comment that the path is owned
by this module.

Which directory.
    ``target/output/<board>/``. Evidence for that choice:

    * ``scripts/build.py`` has staged the rootfs there since it was written, and
      ``scripts/build_browser.py``'s own docstring states that
      ``target/output/<board>/rootfs`` is "the staging directory
      ``scripts/build.py`` assembles its rootfs in";
    * ``/target/`` is already ignored by ``.gitignore`` while ``/output/`` is
      also where the unrelated USB installer image
      (``output/installer.img``, ``just build-installer-image``) lives — one
      directory of *firmware* artifacts should not sit on top of it;
    * ``just clean`` removes ``output/ target/ build/`` wholesale, so either
      name survives a clean; nothing else in the repository (justfile, CI,
      README, docs) pins one of the two.

Why the image is not called ``image.img``.
    ``sdcard.img`` is what ``scripts/build_image.py``, its docstring, the
    Rockchip genimage config (``configs/board/nanopi-r3s/genimage.cfg``) and
    the CI artifact all say. Renaming it would move the artifact relative to
    the vendor flow; the scripts were the outlier.
"""
from __future__ import annotations

from pathlib import Path

#: Board artifacts (rootfs staging tree, kernel, U-Boot blobs, image) live
#: under this directory of the repository root.
OUTPUT_DIRNAME = "target/output"

#: The one assembled, flashable image per board.
IMAGE_NAME = "sdcard.img"


def board_output_dir(project_root: Path, board: str) -> Path:
    """Artifact directory of one board: ``<root>/target/output/<board>``."""
    return project_root / OUTPUT_DIRNAME / board


def image_relpath(board: str) -> str:
    """Board's image, relative to the repository root (POSIX separators).

    The literal the CI workflow hard-codes must equal this string.
    """
    return f"{OUTPUT_DIRNAME}/{board}/{IMAGE_NAME}"


def image_path(project_root: Path, board: str) -> Path:
    """Board's image as an absolute path."""
    return board_output_dir(project_root, board) / IMAGE_NAME


def find_latest_image(project_root: Path) -> Path | None:
    """Newest board image under the artifact root, or ``None``.

    Used by ``flash_sd.py`` when no board is named. Only files literally
    called :data:`IMAGE_NAME` are candidates: a stale ``image.img`` left by an
    older revision of the scripts must never be flashed.
    MUT:flasher-name-drift — globbing ``*/image.img`` here (or in flash_sd.py)
    turns test_flasher_resolves_the_assembled_image red.
    """
    root = project_root / OUTPUT_DIRNAME
    if not root.is_dir():
        return None
    images = sorted(root.glob(f"*/{IMAGE_NAME}"), key=lambda p: p.stat().st_mtime)
    return images[-1] if images else None
