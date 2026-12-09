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

import re
from pathlib import Path

#: Board artifacts (rootfs staging tree, kernel, U-Boot blobs, image) live
#: under this directory of the repository root.
OUTPUT_DIRNAME = "target/output"

#: The one assembled, flashable image per board.
IMAGE_NAME = "sdcard.img"

#: The only board names the build chain accepts. Anything else would let a
#: caller write outside the artifact root (``..``, an absolute path, a
#: separator) or address a board nobody can build (empty, ``.``, leading ``-``
#: which argparse would read as an option), so the pattern is both a safety
#: rule and the naming convention: lowercase, digits, ``.`` ``_`` ``-``.
BOARD_NAME_RE = re.compile(r"[a-z0-9][a-z0-9._-]*")

#: What a board name may not be, for the error message.
_BOARD_NAME_RULES = (
    "a board name must match ^[a-z0-9][a-z0-9._-]*$ "
    "(lowercase letters, digits, '.', '_' and '-'; the first character is a "
    "letter or digit)"
)


class InvalidBoardName(ValueError):
    """A board name that would escape the artifact root or cannot be built."""


class InvalidPathArgument(ValueError):
    """A path argument that is present but empty (or blank)."""


class LayoutInvariantError(RuntimeError):
    """A path the layout computed is not shaped the way the chain requires.

    Raised instead of ``assert`` so it survives ``python -O``: this is the
    second line of defence behind :func:`board_name`, and a check that a flag
    can delete is not a check.
    """


def board_name(board) -> str:
    """Validate and return ``board``; the single entry point for board names.

    Every script that maps a board to a directory calls this before building a
    path, and so does the CI workflow, so the rule has one home.

    The checks run in sequence and the first one that matches raises, so they
    are **not** one edit. Removing all of them (``return board``) reddens
    test_board_name_rejects_escapes on its first rejected case
    (``board_name(None) returned None instead of failing``, ``None`` being tried
    before ``../x``); removing a **single** check reddens only that check's own
    case, because the ones before it still refuse the earlier inputs. The
    trailing-hyphen decision is deliberate: ``a-`` is a legal single-segment
    directory name, while a **leading** ``-`` reaches argparse as an option.
    """
    if board is None:
        raise InvalidBoardName(f"a board name is required; {_BOARD_NAME_RULES}")
    if not isinstance(board, str):
        raise InvalidBoardName(f"board name must be a string, got {type(board).__name__}")
    if "\0" in board:
        raise InvalidBoardName(f"board name contains a NUL byte; {_BOARD_NAME_RULES}")
    if board.strip() == "":
        raise InvalidBoardName(f"board name is empty; {_BOARD_NAME_RULES}")
    if "/" in board or "\\" in board:
        raise InvalidBoardName(f"board name {board!r} contains a path separator; {_BOARD_NAME_RULES}")
    if board in (".", ".."):
        raise InvalidBoardName(f"board name {board!r} is a relative path element; {_BOARD_NAME_RULES}")
    if board.startswith("-"):
        raise InvalidBoardName(f"board name {board!r} starts with '-', which a CLI reads as an option; "
                               f"{_BOARD_NAME_RULES}")
    if not BOARD_NAME_RE.fullmatch(board):
        raise InvalidBoardName(f"board name {board!r} is not accepted; {_BOARD_NAME_RULES}")
    return board


def require_path_argument(value: str | None, flag: str) -> str | None:
    """A path argument: ``None`` when absent, otherwise non-blank.

    "Present but empty" is a caller bug — falling back to a default would put
    artifacts where nobody looks. Blank means blank for *every* Unicode
    whitespace character, not just ASCII space.

    MUT:empty-arg-fallback — remove this branch (accept everything) and
    test_entry_rejects_an_empty_output_dir goes red on its second assertion,
    ``the refusal does not name the argument: "==> Obtaining U-Boot for
    contract-board\n[  OK  ]   Found prebuilt: [...]\n\nU-Boot artifacts:\n
    idbloader.img: idbloader.img\n u-boot.itb: u-boot.itb"`` — the entry falls
    back to the checkout's board directory and stages there.
    MUT:nbsp-not-blank — narrow the guard to ``value.strip(" \t\n\r")`` and
    test_entry_rejects_a_blank_configs_dir goes red on the NBSP case:
    ``--configs-dir '\xa0' exited 1 instead of refusing at the guard``.
    """
    if value is None:
        return None
    if value.strip() == "":
        raise InvalidPathArgument(f"{flag} was given but is empty")
    return value


def board_output_dir(project_root: Path, board: str) -> Path:
    """Artifact directory of one board: ``<root>/target/output/<board>``.

    ``project_root`` is resolved first and the result is checked to be absolute
    and below it: a relative root would otherwise hand a relative ``if=`` to
    ``sudo dd``, whose working directory is ``/``.

    Both self-checks ``raise`` a :class:`LayoutInvariantError` instead of using
    ``assert``: an assertion disappears under ``python -O``, which would leave
    the second line of defence silently gone. The first line (``board_name``)
    is unaffected, so this is a belt, not the gate.

    MUT:board-output-root-relative — skip ``resolve()`` and
    test_board_output_dir_is_absolute_below_its_root goes red for a relative
    root.
    """
    name = board_name(board)
    root = Path(project_root).resolve()
    target = root / OUTPUT_DIRNAME / name
    require_below_root(root, target)
    return target


def require_below_root(root: Path, target: Path) -> None:
    """The layout invariant: ``target`` is absolute and really below ``root``.

    A separate function so it can be exercised on its own — including from a
    ``python -O`` child, which is the only way to show that a check is a
    ``raise`` and not an ``assert`` (asserts disappear under ``-O``, silently
    removing the second line of defence behind :func:`board_name`).

    MUT:assert-selfcheck — replace both ``raise`` statements with ``assert``
    and test_layout_selfcheck_is_a_raise goes red.
    """
    if not target.is_absolute():
        raise LayoutInvariantError(f"{target} is not absolute")
    if root not in target.parents:
        raise LayoutInvariantError(f"{target} is not below {root}")


def image_relpath(board: str) -> str:
    """Board's image, relative to the repository root (POSIX separators).

    The literal the CI workflow hard-codes must equal this string.
    """
    return f"{OUTPUT_DIRNAME}/{board_name(board)}/{IMAGE_NAME}"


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
    root = Path(project_root).resolve() / OUTPUT_DIRNAME
    if not root.is_dir():
        return None
    images = sorted(root.glob(f"*/{IMAGE_NAME}"), key=lambda p: p.stat().st_mtime)
    return images[-1] if images else None
