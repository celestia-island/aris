#!/usr/bin/env python3
"""Contract test: one build path, told four ways.

The F1 defect was that the build chain named the same artifact in four
independent places — ``scripts/build.py`` wrote one directory, the assembler
read another, the flasher globbed a third name and CI uploaded under an older
name. Nothing compared them, so ``just build-board`` failed at ``[7/7]`` while
every file looked reasonable on its own.

This test compiles nothing and produces no real artifact. It

  1. runs ``scripts/build_image.py`` for real with a stubbed tool set and a
     rootfs planted at the path ``scripts/build.py`` stages into, and asserts
     the assembler read that tree and wrote the board image there;
  2. runs ``scripts/build.py`` with its compile / kernel / U-Boot steps
     stubbed, asserts the board it reports, the arguments it hands the
     assembler, the flasher's image and the QEMU image are one path (and that
     the board-less flasher picks that image over an older ``image.img``);
  3. reads the artifact path out of ``.github/workflows/build-image.yml`` —
     YAML cannot import Python — and compares it with the module's contract.

Pass ``--check`` to run only step 3 against the sources as they are on disk;
the contract re-runs itself that way after editing either side, so a break in
the module or in the workflow fails here instead of passing on whatever was
imported before the edit.

MUT:assembler-dir-drift — point ``build_image.py`` back at ``output/<board>``
    and test_builder_stages_where_the_assembler_reads goes red (the planted
    rootfs is not found: "Rootfs not found", exit 1).
MUT:flasher-name-drift — point ``flash_sd.py`` back at ``*/image.img`` and
    test_flasher_resolves_the_assembled_image goes red.
X5 pin: the older-image board is named ``aaa-board`` so the name order and
    the mtime order disagree; ``contract-board`` sorts after it, so a
    "first by name" selector would redden the assertion below.
MUT:flasher-oldest-wins — reverse the mtime sort (``images[-1:]`` →
    ``images[:1]``, same length, newest dropped) in ``find_latest_image`` and
    the same test goes red on the board-less branch.
MUT:qemu-image-name-drift — point ``qemu_test.py`` back at
    ``output_dir / "image.img"`` and test_qemu_boots_the_assembled_image goes
    red.
MUT:browser-dir-drift — point ``build_browser.py`` back at
    ``PROJECT_ROOT / "output" / board`` and
    test_browser_stages_into_the_assembled_rootfs goes red.
Hygiene (not a contract): see test_contract_run_leaves_no_artifacts;
    the verdict is enforced by tests/run_all.py's post-condition, self-tested
    by `python3 tests/run_all.py --selftest`.
MUT:guard-trivialised — replace a ``len(...) == n`` guard ahead of an index
    with ``assert True or …`` and the access behind it reaches an empty list and
    raises; the test reddens instead of passing on the weakened guard. Every
    recorded-argv access goes through ``exactly_one``, and the two counting
    guards (card truncate, ``-drive file=``) are their own assertions.
MUT:empty-arg-fallback — treat an empty ``--output-dir`` as "not given" and
    test_entry_rejects_an_empty_output_dir goes red: the entry exits 0 and
    stages into the fallback directory.
MUT:uboot-docker-mkdir — delete the ``output_dir.mkdir`` inside
    build_uboot_docker and test_docker_branch_creates_its_own_destination goes
    red (the directory is never created).
MUT:uboot-standalone-dir — ignore ``--output-dir`` in build_uboot.py's
    ``__main__`` and test_uboot_standalone_entry_writes_into_the_board_dir goes
    red.
MUT:parent-forwards-wrong-dir — hand build_uboot.py a directory other than the
    one build.py reads and test_build_forwards_the_uboot_dir_to_the_child goes
    red.
MUT:workflow-path-drift — put ``output/…`` back into the workflow and
    test_workflow_artifact_path_matches_the_module goes red.
MUT:layout-dir-drift — change ``OUTPUT_DIRNAME`` in the layout module alone and
    the same workflow test goes red, because the re-check reads the edited
    module from disk instead of the copy imported at start-up.
"""

import contextlib
import importlib.util
import io
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import types
import uuid

import yaml
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent.parent
UTILS = ROOT / "scripts" / "utils"
LAYOUT = UTILS / "build_layout.py"
WORKFLOW = ROOT / ".github" / "workflows" / "build-image.yml"
BOARD = "contract-board"
BOARD_TOKEN = "${{ inputs.board }}"


def load(name: str, path: Path):
    """Execute one repository script from its source under a private name.

    The source is read, ``compile``d and ``exec``ed, so the import machinery
    stays out of it entirely. That matters for the mutations: Python's bytecode
    cache is keyed by ``(int(mtime), size)``, so a file edited and restored
    within one second, or edited to the same byte length, would otherwise keep
    serving the **old** bytecode. A private ``sys.modules`` name alone is not
    enough either — it sidesteps the module cache, not the ``__pycache__``
    entry. Reading the source costs nothing here, and cannot be stale.

    The script's own directory goes on ``sys.path`` first, the way it is when
    the script runs as ``python3 <script>``: otherwise a flat ``import`` of a
    sibling module inside it would fail here while working in production, and
    the contract test would be exercising a different program than the one that
    ships. ``sys.path`` is restored afterwards, so one load cannot change what
    the next one imports.

    MUT:load-via-pyccache — go back to ``spec_from_file_location`` +
    ``exec_module`` and a same-second, same-length edit keeps returning the old
    module, which test_load_reads_the_source_on_disk pins.
    MUT:load-no-syspath — drop the ``sys.path`` insertion and
    test_load_matches_the_script_directory goes red (a sibling import fails).
    """
    source = path.read_text(encoding="utf-8")
    module = types.ModuleType(name)
    module.__file__ = str(path)
    module.__name__ = name
    sys.modules[name] = module
    saved = list(sys.path)
    sys.path.insert(0, str(path.parent))
    try:
        exec(compile(source, str(path), "exec"), module.__dict__)
    finally:
        sys.path[:] = saved
    return module


class FakeTools:
    """Records every subprocess argv; creates exactly the files a real tool would.

    ``core_rc`` is the status the ``cargo build --package core`` call returns;
    every other call succeeds.
    """

    def __init__(self, core_rc: int = 0):
        self.calls = []
        self.core_rc = core_rc

    def __call__(self, cmd, **kwargs):
        argv = [str(part) for part in cmd]
        self.calls.append(argv)
        program = Path(argv[0]).name if argv else ""
        if program == "cargo" and "core" in argv:
            return types.SimpleNamespace(returncode=self.core_rc, stdout="", stderr="")
        if program == "truncate":
            # truncate -s <bytes|NNM> <file>; the sizes here are whole MiB.
            size = argv[2]
            length = int(size[:-1]) * 1024 * 1024 if size[-1] in "Mm" else int(size)
            Path(argv[-1]).parent.mkdir(parents=True, exist_ok=True)
            Path(argv[-1]).write_bytes(b"\0" * length)
        elif program == "mkfs.ext4":
            # mkfs.ext4 -q -F -L <label> [-d <source>] <image>
            Path(argv[-1]).parent.mkdir(parents=True, exist_ok=True)
            Path(argv[-1]).write_bytes(b"\0" * 4096)
        return types.SimpleNamespace(returncode=0, stdout="", stderr="")

    def wrote(self, predicate) -> list[list[str]]:
        return [cmd for cmd in self.calls if predicate([Path(part).name for part in cmd])]


def exactly_one(collected, what):
    """``collected[0]`` after proving there is exactly one element.

    Every recorded-argv access below goes through this; test_exactly_one_
    rejects_empty_and_multiple pins the count check itself, because the call
    sites only ever see one element when the code under test is right.

    MUT:one-weakened — replace the count check with ``if not collected: raise``
    and the two-element case goes red while every call site still passes.
    """
    assert len(collected) == 1, f"expected exactly one {what}, got {len(collected)}: {collected}"
    return collected[0]


def plant_staging_tree(board_dir: Path) -> Path:
    """What ``scripts/build.py`` leaves behind for the assembler."""
    rootfs = board_dir / "rootfs"
    (rootfs / "usr" / "bin").mkdir(parents=True, exist_ok=True)
    (rootfs / "etc").mkdir(parents=True, exist_ok=True)
    (rootfs / "usr" / "bin" / "aris-core").write_text("", encoding="utf-8")
    (board_dir / "Image").write_bytes(b"K" * 4096)
    return rootfs


def run_assembler(project: Path, layout) -> "tuple[int, FakeTools]":
    module = load("aris_contract_build_image", ROOT / "scripts" / "build_image.py")
    plant_staging_tree(layout.board_output_dir(project, BOARD))
    tools = FakeTools()
    with mock.patch.object(module, "PROJECT_ROOT", project), \
         mock.patch.object(module.build_env, "wsl_main_guard", lambda: False), \
         mock.patch.object(module.build_env, "docker_cmd", lambda: ["docker"]), \
         mock.patch.object(module.subprocess, "run", tools), \
         mock.patch.object(sys, "argv", ["build_image.py", BOARD]):
        # create_ext4_image builds paths through the module-level
        # PROJECT_ROOT, so it sees the patched root; the GPT writer is the
        # partition table, not the artifact location, so its layout constants
        # stand in here rather than letting a whole disk test file be written.
        with mock.patch.object(module, "write_gpt", lambda image, partitions: None):
            rc = module.main()
    return rc, tools


def run_builder(project: Path, fake=None, core_rc: int = 0) -> "tuple[int, FakeTools]":
    """Run ``build.py``'s ``main`` with its compile / kernel / U-Boot steps stubbed.

    MUT:core-failure-swallowed — make ``build_aris_core`` return True
    unconditionally and the ``core_rc=1`` case stops failing, which is what
    test_build_fails_when_aris_core_fails reports.
    ``build_aris_core`` is deliberately **not** stubbed: the ``[2/7]`` step's
    return-code check is what test_build_fails_when_aris_core_fails drives, and
    a `lambda: True` stub would never execute it. ``core_rc`` is what the
    recorded ``cargo`` call returns, so a failing toolchain is a real toolchain
    failure as far as ``build.py`` can tell.
    """
    module = load("aris_contract_build", ROOT / "scripts" / "build.py")
    tools = fake if fake is not None else FakeTools(core_rc=core_rc)
    with mock.patch.object(module, "PROJECT_ROOT", project), \
         mock.patch.object(module, "FIRMWARE_DIR", project / "firmware"), \
         mock.patch.object(module.build_env, "wsl_main_guard", lambda: False), \
         mock.patch.object(module.subprocess, "run", tools), \
         mock.patch.object(sys, "argv", ["build.py", BOARD]), \
         mock.patch.object(module, "build_evernight", lambda rust_target, features: None), \
         mock.patch.object(module, "obtain_kernel", lambda board, source, arch: None):
        rc = module.main()
    return rc, tools


def test_builder_stages_where_the_assembler_reads() -> None:
    """One run of the chain: build.py stages, build_image.py assembles there."""
    layout = load("aris_contract_layout_a", LAYOUT)
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp)
        board_dir = layout.board_output_dir(project, BOARD)
        rc, tools = run_builder(project)
        assert rc == 0, f"build.py exited {rc} with its compile steps stubbed out"
        asm = [cmd for cmd in tools.calls if any(Path(part).name == "build_image.py" for part in cmd)]
        call = exactly_one(asm, "assembler invocation by build.py")
        assert call[-1] == BOARD, f"the assembler was called as {call!r}, expected the board as its last argument"
        # The builder already made the board directory it reports.
        assert board_dir.is_dir(), \
            f"build.py did not stage into {board_dir}; the assembler resolves the same path from the layout module"

        # Now the assembler, run from the same root against the tree the
        # builder laid down. With drift this is "Rootfs not found", exit 1.
        rc, tools = run_assembler(project, layout)
        image = layout.image_path(project, BOARD)
        assert rc == 0, f"build_image.py exited {rc}: the staging tree at {board_dir / 'rootfs'} was not found"
        assert image.is_file(), f"build_image.py wrote nothing at the contracted path {image}"
        staged = [cmd for cmd in tools.calls if Path(cmd[0]).name == "truncate"]
        # Partition files and the card image are all truncate'd; the card is
        # the one at the contracted path. Two truncates of the same path would
        # mean the assembly ran twice into one file.
        assert len(staged) > 1, f"the assembler truncated {len(staged)} file(s): {staged}"
        card = [cmd for cmd in staged if cmd[-1] == str(image)]
        assert exactly_one(card, f"truncate of the card image at {image}")[-1] == str(image), \
            f"the card image was truncated {len(card)} times at {image} of {len(staged)} truncates"


def run_flasher(project: Path, args: list[str]) -> "tuple[int, list[list[str]]]":
    """Run ``flash_sd.py``'s image lookup with ``dd`` / ``sudo`` recorded."""
    module = load("aris_contract_flash_sd", ROOT / "scripts" / "flash_sd.py")
    tools = FakeTools()
    with mock.patch.object(module, "PROJECT_ROOT", project), \
         mock.patch.object(module.os.path, "exists", lambda path: str(path).startswith(str(project))), \
         mock.patch.object(module.subprocess, "run", tools), \
         mock.patch.object(module, "input", lambda prompt: "y", create=True), \
         mock.patch.object(sys, "argv", ["flash_sd.py", *args]):
        try:
            module.main()
        except BaseException:  # noqa: BLE001  — any exit before dd is the observation
            pass
    dd = [cmd for cmd in tools.calls if cmd and cmd[0] == "sudo" and cmd[1] == "dd"]
    return (0 if dd else 1), dd


def test_contract_run_leaves_no_artifacts() -> None:
    """Suite hygiene, not a contract: a run leaves no artifact root behind.

    Every case here works in ``TemporaryDirectory`` or in a fixture it deletes.
    The verdict is enforced by ``tests/run_all.py`` as a post-condition of the
    run, with its own known-bad input in ``run_all.py --selftest``: a check that
    proves itself from inside one test body cannot be protected from the same
    edit that weakens it, so the guard lives on a different code path.

    This case states the same fact for anyone running the file directly. It is
    a hygiene check and protects no path contract.
    """
    layout = load("aris_contract_layout_b", LAYOUT)
    parts = Path(layout.OUTPUT_DIRNAME).parts
    stray = ROOT.joinpath(*parts) if len(parts) > 1 else None
    assert stray is not None, "the artifact root is not a directory path; this check is meaningless"
    assert not stray.exists(), f"the contract suite left {stray} behind"


def test_flasher_resolves_the_assembled_image() -> None:
    """The flasher dd's exactly the image the assembler wrote.

    ``-b BOARD`` must hit the contracted path, and the board-less search must
    prefer that image over an older one under the older ``image.img`` name.
    The selector is checked on its own first, on a fixture built for it, so a
    wrong direction is reported by the assertion that owns it rather than by
    whatever the flasher happens to do next.

    MUT:flasher-name-drift — restore the ``output/<board>/image.img`` lookup and
    this goes red in the board-less sample ("the board-less flasher found no
    image …"): the retired name is the only candidate left.
    MUT:flasher-oldest-wins — reverse the mtime sort (``images[0]``) and this
    goes red on the selector assertion first: ``aaa-board``'s image is older
    but sorts first.
    """
    layout = load("aris_contract_layout_b", LAYOUT)
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp)
        board_dir = layout.board_output_dir(project, BOARD)
        fresh = layout.image_path(project, BOARD)
        fresh.parent.mkdir(parents=True)
        fresh.write_bytes(b"x" * 16)
        # MUT:flasher-name-drift — reading the retired ``image.img`` name here
        # is the edit this fixture is built to catch; MUT:flasher-oldest-wins
        # covers the reverse sort.
        # An older image under one of two *contracted* names, plus a stale
        # file under the retired name: the newest contracted image must win,
        # the retired name must never be a candidate.
        # Named to sort BEFORE the fresh board ("aaa" < "contract"): with the
        # names reversed, "pick the newest" and "pick the first by name" agree
        # and the fixture could not tell them apart.
        older_board, older = "aaa-board", project / layout.OUTPUT_DIRNAME / "aaa-board" / layout.IMAGE_NAME
        older.parent.mkdir(parents=True)
        older.write_bytes(b"")
        import os as _os
        _os.utime(older, (1_000_000_000, 1_000_000_000))
        _os.utime(fresh, (1_600_000_000, 1_600_000_000))
        retired = project / layout.OUTPUT_DIRNAME / "retired-board" / "image.img"
        retired.parent.mkdir(parents=True)
        retired.write_bytes(b"")
        _os.utime(retired, (1_900_000_000, 1_900_000_000))

        # 1. The selector alone, on its own fixture: nothing downstream can
        #    mask its direction, and no flasher run is needed to check it.
        found = layout.find_latest_image(project)
        assert found == fresh, \
            (f"find_latest_image returned {found}, expected the newest contracted image {fresh} "
             f"(newer mtime) over {older_board}'s {older} and the retired {retired}")

        # 2. The flasher's board-less search, through its own code path.
        rc, dd = run_flasher(project, [str(project)])
        assert dd, "the board-less flasher found no image although the assembled one exists"
        assert f"if={fresh}" in exactly_one(dd, "dd call from the board-less search"), \
            f"the board-less flasher picked {exactly_one(dd, 'dd call')}, expected the assembled {fresh}"

        # 3. `-b BOARD`, which must not consult the search at all.
        rc, dd = run_flasher(project, ["-b", BOARD, str(project)])
        assert f"if={fresh}" in exactly_one(dd, "dd call from -b BOARD"), \
            f"-b BOARD flashed {exactly_one(dd, 'dd call')}, expected if={fresh}"


def run_qemu(project: Path) -> "tuple[int, list[list[str]]]":
    """Run ``qemu_test.py``'s ``main`` far enough to see what it boots.

    MUT:qemu-image-name-drift — point ``qemu_test.py`` back at the retired
    ``image.img`` and the planted image is not what it resolves either.
    ``main`` bails out before building the QEMU argv when the image it resolved
    does not exist, so the image is planted first; ``qemu-system-aarch64`` is
    faked on ``PATH`` and the real ``subprocess.run`` is recorded. The
    reference returns whatever ``qemu_test.py`` decided to hand QEMU.
    """
    image = project / "target" / "output" / BOARD / "sdcard.img"
    image.parent.mkdir(parents=True, exist_ok=True)
    image.write_bytes(b"x" * 16)
    with tempfile.TemporaryDirectory() as bindir:
        (Path(bindir) / "qemu-system-aarch64").write_text("#!/bin/sh\nexit 0\n")
        (Path(bindir) / "qemu-system-aarch64").chmod(0o755)
        module = load("aris_contract_qemu_test", ROOT / "scripts" / "qemu_test.py")
        tools = FakeTools()
        with mock.patch.object(module, "PROJECT_ROOT", project), \
             mock.patch.object(module.build_env, "wsl_main_guard", lambda: False), \
             mock.patch.object(module.shutil, "which", lambda name: str(Path(bindir) / name)), \
             mock.patch.object(module.subprocess, "run", tools), \
             mock.patch.object(sys, "argv", ["qemu_test.py", BOARD]):
            rc = module.main()
    return rc, tools.calls


def test_qemu_boots_the_assembled_image() -> None:
    """``qemu_test.py`` drives QEMU with the very file the assembler wrote.

    Not a comparison of two copies of the layout module: the script runs, and
    the ``-drive file=…`` it hands QEMU is read back here.
    MUT:qemu-image-name-drift — point ``qemu_test.py``'s image back at
    ``output_dir / "image.img"`` and this goes red ("Image not found:
    …/image.img", no QEMU call).
    """
    layout = load("aris_contract_layout_c", LAYOUT)
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp)
        rc, calls = run_qemu(project)
        qemu = [cmd for cmd in calls if any(Path(part).name == "qemu-system-aarch64" for part in cmd)]
        argv = exactly_one(qemu, f"QEMU invocation (rc={rc})")
        drives = [part for part in argv if part.startswith("file=")]
        # Two -drive file= entries would mean QEMU was handed two disks with
        # no indication which one the board boots from.
        assert len(drives) == 1, f"the QEMU argv carries {len(drives)} -drive file= entries: {argv}"
        booted = exactly_one(drives, f"-drive file= entry in {argv}").split(",")[0][len("file="):]
        assert booted == str(layout.image_path(project, BOARD)), \
            f"qemu_test.py boots {booted}, the assembler writes {layout.image_path(project, BOARD)}"


def test_browser_stages_into_the_assembled_rootfs() -> None:
    """``build_browser.py`` puts the engine binary in the assembler's rootfs.

    The builder runs with its engine builder stubbed; what is asserted is the
    rootfs it created, which must be the contract's ``rootfs``.

    MUT:browser-dir-drift — point ``build_browser.py`` back at
    ``PROJECT_ROOT / "output" / board`` and this goes red (the rootfs is
    created beside the contract, never inside it).
    """
    layout = load("aris_contract_layout_d", LAYOUT)
    module = load("aris_contract_build_browser", ROOT / "scripts" / "build_browser.py")
    seen = {}

    def fake_builder(arch, rootfs):
        seen["rootfs"] = Path(rootfs)
        return True

    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp)
        with mock.patch.object(module, "PROJECT_ROOT", project), \
             mock.patch.object(module.build_env, "wsl_main_guard", lambda: False), \
             mock.patch.object(module, "build_kei_fbtest", fake_builder), \
             mock.patch.object(module, "load_board_config", lambda board: {
                 "display": {"engine": "blitz-vello"}, "arch": "aarch64"}), \
             mock.patch.object(sys, "argv", ["build_browser.py", BOARD]):
            rc = module.main()
        assert rc == 0, f"build_browser.py exited {rc} with a stubbed engine builder"
        expected = layout.board_output_dir(project, BOARD) / "rootfs"
        assert seen.get("rootfs") == expected, \
            f"build_browser.py stages into {seen.get('rootfs')}, the assembler reads {expected}"
        assert seen["rootfs"].is_dir()


def run_entry(args: list[str], board: str, *, timeout: int = 120) -> "subprocess.CompletedProcess":
    """Run one repository script as **the real process it is** at build time.

    ``python3 scripts/<script> <board> ...`` — nothing is exec'd, imported or
    mocked: the exit code and stdout under test are the ones a build sees. The
    test drives it with a throwaway configs/output root instead of the
    checkout's, which is why every relocation is an explicit argument.
    """
    return subprocess.run([sys.executable, str(ROOT / "scripts" / args[0]), board, *args[1:]],
                          capture_output=True, text=True, timeout=timeout)


def test_uboot_standalone_entry_writes_into_the_board_dir() -> None:
    """``build_uboot.py --output-dir`` stages U-Boot into the given directory.

    Run as a subprocess, so the assertions are about the real entry: exit code,
    the line it prints, and the files that land in the directory it was told to
    use. Everything lives in one ``TemporaryDirectory`` — the prebuilt fixtures
    under ``--configs-dir`` and the destination under ``--output-dir`` — so
    nothing is read from or left in this checkout.

    MUT:probe-main-unreached — ``raise SystemExit("PROBE-MAIN-REACHED")`` as the
    first statement of ``__main__`` makes this go red (rc=1, nothing staged).
    MUT:uboot-standalone-dir — ignore ``--output-dir`` in ``__main__`` and the
    staged artifacts appear somewhere other than the directory named to it.
    MUT:uboot-configs-ignored — ignore ``--configs-dir`` and the prebuilt lookup
    misses the fixtures, so the docker branch runs instead of staging them.
    """
    layout = load("aris_contract_layout_a", LAYOUT)
    with tempfile.TemporaryDirectory() as tmp:
        tmp_root = Path(tmp)
        configs = tmp_root / "configs"
        uboot_dir = configs / "board" / BOARD / "uboot"
        uboot_dir.mkdir(parents=True)
        contents = {"idbloader.img": b"IDBLOADER-FIXTURE\n", "u-boot.itb": b"UBOOT-ITB-FIXTURE\n"}
        for name, blob in contents.items():
            (uboot_dir / name).write_bytes(blob)
        expected = layout.board_output_dir(tmp_root / "artifact-root", BOARD)

        done = run_entry(["build_uboot.py",
                          "--output-dir", str(expected),
                          "--configs-dir", str(configs)], BOARD)
        assert done.returncode == 0, (f"the entry exited {done.returncode} with a prebuilt tree "
                                      f"available: stdout={done.stdout.strip()[-300:]!r} "
                                      f"stderr={done.stderr.strip()[-300:]!r}")
        staged = {name: (expected / name).read_bytes() for name in contents if (expected / name).is_file()}
        assert staged == contents, (f"the entry staged {sorted(staged)} into {expected}; "
                                    f"stdout={done.stdout.strip()[-300:]!r}")
        assert str(expected) in done.stdout, \
            f"the entry announced a directory other than {expected}: {done.stdout.strip()[-300:]!r}"

        # Docker half: with no prebuilt artifacts the entry falls through to
        # build_uboot_docker. A dry run stops there and creates **nothing** —
        # no destination, no clone, no container. Both halves of the flag now
        # behave the same; it used to create the directory on this branch only,
        # so the same flag had a side effect depending on what was on disk.
        empty_configs = tmp_root / "no-prebuilt"
        (empty_configs / "board" / BOARD).mkdir(parents=True)
        dry_out = layout.board_output_dir(tmp_root / "artifact-root-2", BOARD)
        dry = run_entry(["build_uboot.py", "--dry-run",
                         "--output-dir", str(dry_out),
                         "--configs-dir", str(empty_configs)], BOARD)
        assert not dry_out.exists(), (f"the dry run created {dry_out}; "
                                      f"stdout={dry.stdout.strip()[-300:]!r}")
        assert "Dry run" in dry.stdout, \
            f"the run did not reach the dry-run exit: {dry.stdout.strip()[-300:]!r}"


def test_build_forwards_the_uboot_dir_to_the_child() -> None:
    """The parent hands the child the directory it will read artifacts from.

    This is the parent/child seam an environment channel broke: the child wrote
    into an overridden root, the parent looked in its own, ``[6/7]`` only warned
    and the build still returned 0 with a loader-less image. ``build.py`` is
    driven here with its compile steps stubbed; the argument it passes is read
    back, and the directory it later reads is the same one.

    MUT:parent-forwards-wrong-dir — hand the child any other directory and this
    goes red: the child would stage where the parent never looks.
    """
    layout = load("aris_contract_layout_b", LAYOUT)
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp)
        expected = layout.board_output_dir(project, BOARD)
        rc, tools = run_builder(project)
        assert rc == 0, f"build.py exited {rc} with its compile steps stubbed out"

        calls = [cmd for cmd in tools.calls
                 if any(Path(part).name == "build_uboot.py" for part in cmd)]
        child = exactly_one(calls, "build_uboot.py invocation by build.py")
        assert "--output-dir" in child, f"build.py did not forward a directory: {child}"
        forwarded = child[child.index("--output-dir") + 1]
        assert forwarded == str(expected), \
            f"build.py forwarded {forwarded}, but it looks for the artifacts in {expected}"


def test_board_name_rejects_escapes() -> None:
    """``build_layout.board_name`` is the one gate for every board name.

    Each rejected class is a way to leave the artifact root (``..``, a
    separator, an absolute path), to address a board nobody can build (empty,
    ``.``), or to confuse a CLI (leading ``-``).

    MUT:board-name-escape — drop the checks (``return board``) and this goes
    red on the first escape it tries.
    """
    layout = load("aris_contract_layout_b", LAYOUT)
    accepted = ["nanopi-r3s", "qemu-hmi", "a", "board.v2", "b_1"]
    rejected = {
        None: "required",
        "": "empty",
        "   ": "empty",
        ".": "relative path element",
        "..": "relative path element",
        "../x": "path separator",
        "a/b": "path separator",
        "a\\b": "path separator",
        "/abs": "path separator",
        "-x": "starts with",
        "A": "not accepted",
        "a b": "not accepted",
        "a\0b": "NUL",
    }
    for board in accepted:
        assert layout.board_name(board) == board, f"{board!r} should be accepted"
    for board, reason in rejected.items():
        try:
            got = layout.board_name(board)
        except layout.InvalidBoardName as exc:
            assert reason in str(exc), f"{board!r} was rejected without saying {reason!r}: {exc}"
        else:
            raise AssertionError(f"board_name({board!r}) returned {got!r} instead of failing")


def test_board_output_dir_is_absolute_below_its_root() -> None:
    """A relative root is resolved, and the result stays below it.
    MUT:board-output-root-relative — skip ``resolve()`` on the root and the
    result is no longer absolute, which is the assertion below.

    A relative root would reach ``sudo dd if=<relative>``, whose working
    directory is ``/``.
    """
    layout = load("aris_contract_layout_c", LAYOUT)
    out = layout.board_output_dir("scripts", "nanopi-r3s")
    assert out.is_absolute(), f"{out} is not absolute"
    assert str(out).startswith(str(Path("scripts").resolve()) + "/"), \
        f"{out} is not below the resolved root {Path('scripts').resolve()}"
    try:
        layout.board_output_dir(Path("/tmp"), "../etc")
    except layout.InvalidBoardName as exc:
        assert "path separator" in str(exc) or "relative path element" in str(exc)
    else:
        raise AssertionError("board_output_dir accepted an escaping board name")


def test_entry_points_reject_an_invalid_board() -> None:
    """Every argparse entry exits non-zero on a board name that would escape.

    Driven as subprocesses, one script at a time, so the gate is checked where
    it is actually reached.

    MUT:entry-board-gate-missing — delete the ``board_name`` call from an entry
    and that entry's case here goes red.
    """
    with tempfile.TemporaryDirectory() as tmp:
        for script, extra in (
            ("build_image.py", []),
            ("qemu_test.py", []),
            ("qemu_desktop.py", []),
            ("build_browser.py", []),
            ("build.py", ["--kernel-source", "linux"]),
            ("build_uboot.py", ["--output-dir", str(Path(tmp) / "out"),
                                "--configs-dir", str(Path(tmp) / "configs")]),
            ("flash_sd.py", [str(Path(tmp) / "no-device")]),
        ):
            argv = [sys.executable, str(ROOT / "scripts" / script), "../escape", *extra]
            if script == "flash_sd.py":
                argv = [sys.executable, str(ROOT / "scripts" / script), "-b", "../escape",
                        str(Path(tmp) / "no-device")]
            done = subprocess.run(argv, capture_output=True, text=True, timeout=120)
            out = done.stdout + done.stderr
            # A refusal must be the *gate's* refusal, not a later accident
            # (missing device, missing image, bad config) that also exits
            # non-zero.
            # The gate must be the entry's own: a `[ FAIL ] board name …`
            # line, not a traceback from whatever later rejected the path and
            # not an unrelated error that also exits non-zero. build_uboot.py
            # reports through its own prefixed channel, so it is matched on the
            # board-name message instead.
            assert done.returncode != 0, f"{script} accepted a board name that escapes the root"
            assert "[ FAIL ] board name" in out or "board name" in out, \
                f"{script} did not refuse at its board-name gate: {out}"
            assert "Traceback" not in out, f"{script} crashed instead of refusing: {out}"
            assert "escape" in out and "path separator" in out, \
                f"{script} refused without naming the violated rule: {out}"
            if script == "flash_sd.py":
                # MUT:entry-board-gate-missing — move the board gate below the
                # device check and this fixture (whose device never exists)
                # reports "Device not found" instead of the board refusal.
                # The gate runs before the device check: the refusal must name
                # the board name, and must not be the "device not found" of the
                # path it was given (which does not exist in this fixture).
                assert "board name" in out, \
                    f"flash_sd.py refused without naming the board name: {out}"
                assert "Device not found" not in out, \
                    (f"flash_sd.py reached the device check before the board gate, "
                     f"so a bad name only surfaces as a missing device: {out}")


def _run_qemu_desktop(project: Path, *argv: str) -> str:
    """Run a throwaway copy of ``qemu_desktop.py`` rooted at ``project``."""
    script = project / "scripts" / "qemu_desktop.py"
    script.parent.mkdir(parents=True, exist_ok=True)
    # Same file, run from a throwaway checkout: the sibling utils/ tree is
    # symlinked so the script's own sys.path setup works unchanged.
    utils = project / "scripts" / "utils"
    if not utils.exists():
        utils.symlink_to(ROOT / "scripts" / "utils")
    script.write_text(
        (ROOT / "scripts" / "qemu_desktop.py").read_text()
        .replace('PROJECT_ROOT = Path(__file__).resolve().parent.parent',
                 f'PROJECT_ROOT = Path({str(project)!r})'))
    done = subprocess.run([sys.executable, str(script), *argv],
                          capture_output=True, text=True, timeout=120)
    return done.returncode, done.stdout + done.stderr


def test_qemu_ignition_finds_the_staged_kernel() -> None:
    """``qemu_ignition.get_linux_kernel`` finds the file its hint line names.

    MUT:ignition-kernel-candidate — put the per-board spelling back and this
    goes red (the planted file is not found).
    MUT:ignition-hint-text — change only the hint string and the hint/candidate
    binding at the end of this test goes red (blocked at that assertion).

    This is the script's first implementation test. Its former candidate was a
    per-board directory for a board called ``linux-arm64`` — a position no board
    in this repository has, so the candidate could not match and the hint that
    teaches the user to place ``linux-arm64-Image`` under the artifact root led
    nowhere.

    Also covers ``get_kei_kernel``, which had no implementation test at all.
    """
    module = load("aris_contract_qemu_ignition", ROOT / "scripts" / "qemu_ignition.py")
    layout = load("aris_contract_layout_i", LAYOUT)
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp)
        # A private root: the system candidates (/usr/lib/..., /boot/...) are
        # what they are on the host, and none of them is under this directory.
        artifact_root = project / layout.OUTPUT_DIRNAME
        artifact_root.mkdir(parents=True)
        staged = artifact_root / "linux-arm64-Image"
        # Real bytes, above the size threshold: a placeholder must not count.
        staged.write_bytes(b"K" * (1_000_001))

        module.PROJECT_ROOT = project
        got = module.get_linux_kernel()
        assert got == staged, f"get_linux_kernel returned {got!r}, expected the staged {staged}"

        # MUT:ignition-kernel-candidate — put the per-board spelling back and
        # this candidate check is the one that reddens.
        # A per-board directory for a board this repository does not define is
        # not the candidate: the name must stay the flat ``linux-arm64-Image``.
        elsewhere = layout.board_output_dir(project, "linux-arm64")
        elsewhere.mkdir(parents=True)
        staged.unlink()
        (elsewhere / "Image").write_bytes(b"K" * (1_000_001))
        got = module.get_linux_kernel()
        assert got != elsewhere / "Image", \
            "a per-board linux-arm64/Image was accepted; the candidate regressed"

        # kei: found where the layout module says the board output is.
        kei_root = project / "kei"
        kei_dir = layout.board_output_dir(kei_root, "nanopi-r3s")
        kei_dir.mkdir(parents=True)
        (kei_dir / "kei-kernel.bin").write_bytes(b"K" * 16)
        module.KEI_ROOT = kei_root
        got = module.get_kei_kernel()
        assert got == kei_dir / "kei-kernel.bin", \
            f"get_kei_kernel returned {got!r}, expected {kei_dir / 'kei-kernel.bin'}"

        # ── The hint line and the candidate are one fact ──
        # MUT:ignition-hint-text — change only the hint string in
        # qemu_ignition.py (the candidate untouched) and the last assertion
        # below goes red: "the hint tells the user to write
        # output/linux-arm64-Image, but the candidate is
        # <root>/target/output/linux-arm64-Image". Measured on bc06d9cb5 by
        # editing the cf.info line alone.
        # This PR exists because a hint taught users to put a file where the
        # code did not look. The hint is printed when no kernel is found, so the
        # fixture leaves the staged file absent and captures the advice.
        if staged.exists():
            staged.unlink()
        module.PROJECT_ROOT = project
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            assert module.get_linux_kernel() is None, "the fixture still holds a staged kernel"
        hint = [line.strip() for line in out.getvalue().splitlines() if "wget -O" in line]
        assert hint, f"the not-found path printed no download hint: {out.getvalue()[-400:]!r}"
        hint_path = hint[0].split("wget -O ", 1)[1].split()[0]
        assert Path(hint_path) == staged, \
            (f"the hint tells the user to write {hint_path}, but the candidate is {staged}: "
             "a hint that names a different path is how this bug started")


def test_qemu_desktop_reads_the_assembled_directory() -> None:
    """``qemu_desktop.py`` looks for the kernel where ``build.py`` wrote it.

    The seventh script to decide this directory; it used to build
    ``<root>/output/<board>`` on its own. Driven through ``main`` as a
    subprocess so the resolution is the real one, on both kernel backends: the
    kei branch used to spell ``<kei>/target/output/<board>`` by hand.

    MUT:qemu-desktop-old-dir — point the Linux lookup back at ``OUTPUT_ROOT /
    "output" / board`` and the kernel lookup misses the planted ``Image``.
    MUT:qemu-desktop-kei-old-dir — spell the kei path ``<kei_root>/target/output/
    <board>`` by hand again and the kei case misses the planted ``kei-kernel.bin``.
    """
    layout = load("aris_contract_layout_f", LAYOUT)
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp) / "aris"
        project.mkdir()
        board_dir = layout.board_output_dir(project, BOARD)
        board_dir.mkdir(parents=True)
        (board_dir / "Image").write_bytes(b"K" * 4096)
        configs = project / "configs"
        configs.mkdir()
        (configs / f"{BOARD}.toml").write_text('[display]\nengine = "none"\n')
        rc, out = _run_qemu_desktop(project, BOARD)
        # The run stops at "initramfs not found" on this host, which is only
        # reachable *after* the kernel lookup succeeded; a regressed directory
        # stops earlier with "Linux kernel Image not found at <other path>".
        assert "initramfs not found" in out, \
            f"qemu_desktop did not get past the kernel lookup: {out[-400:]!r}"
        assert "kernel Image not found" not in out, out[-300:]

        # The kei backend resolves a sibling checkout, through the same module.
        # The fixture plants the kernel **only** at the layout module's answer,
        # and the assertion reads the path the script reports back, so writing
        # the old hand-spelled location makes this red instead of leaving the
        # "not found" line absent for the wrong reason.
        kei_root = project.parent / "kei"
        kei_board_dir = layout.board_output_dir(kei_root, BOARD)
        kei_board_dir.mkdir(parents=True)
        kei_kernel = kei_board_dir / "kei-kernel.bin"
        kei_kernel.write_bytes(b"KEI" * 512)
        # An initramfs in the checkout's board output, so the run gets past
        # that check and prints the kernel it resolved (it exits before
        # reporting when the initramfs is missing).
        (board_dir / "initramfs.cpio.gz").write_bytes(b"CPIO")
        rc, out = _run_qemu_desktop(project, BOARD, "--kernel-source", "kei")
        assert str(kei_kernel) in out, \
            (f"qemu_desktop did not resolve the kei kernel to {kei_kernel}; "
             f"it reported: {out[-400:]!r}")
        assert "kei kernel not found" not in out, out[-300:]


def test_build_fails_when_the_assembler_fails() -> None:
    """``[7/7]`` propagates the assembler's exit status.

    A build that cannot make the image must not report success; the whole point
    of this PR is that a broken chain is visible.

    MUT:assembler-failure-swallowed — drop the return-code check in build.py and
    this goes red (rc becomes 0).
    """
    class _Failing(FakeTools):
        def __call__(self, cmd, **kwargs):
            result = super().__call__(cmd, **kwargs)
            if any(Path(part).name == "build_image.py" for part in cmd):
                return types.SimpleNamespace(returncode=3, stdout="", stderr="")
            return result

    layout = load("aris_contract_layout_d", LAYOUT)
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp)
        rc, tools = run_builder(project, fake=_Failing())
        assert rc != 0, "build.py returned success although the assembler exited 3"
        assert any(Path(part).name == "build_image.py" for cmd in tools.calls for part in cmd), \
            "the assembler was never called, so this test proves nothing"


def test_build_fails_when_aris_core_fails() -> None:
    """``[2/7]`` propagates aris-core's failure instead of building on nothing.

    The real ``build_aris_core`` runs here — only the recorded ``cargo`` call
    fails — so the return-code check in ``build.py`` is what is under test, not
    a stubbed verdict.

    MUT:core-failure-swallowed — make ``build_aris_core`` return True
    unconditionally and this goes red.
    """
    layout = load("aris_contract_layout_a", LAYOUT)
    with tempfile.TemporaryDirectory() as tmp:
        rc, tools = run_builder(Path(tmp), core_rc=1)
        core = [cmd for cmd in tools.calls if "core" in cmd]
        assert core, "cargo was never asked to build aris-core, so this test proves nothing"
        assert rc != 0, "build.py continued past a failed aris-core build"


def test_prebuilt_needs_both_artifacts() -> None:
    """A half-populated prebuilt directory is not "found".

    Staging only idbloader.img produces an image with no U-Boot proper; the
    entry must fall through (and, with no build recipe and no docker, fail).

    MUT:prebuilt-partial-accepted — change the check to ``if artifacts:`` and
    this goes red.
    """
    with tempfile.TemporaryDirectory() as tmp:
        tmp_root = Path(tmp)
        configs = tmp_root / "configs"
        uboot_dir = configs / "board" / BOARD / "uboot"
        uboot_dir.mkdir(parents=True)
        (uboot_dir / "idbloader.img").write_bytes(b"IDB")
        out = layout_artifact_root(tmp_root) / BOARD
        done = run_entry(["build_uboot.py", "--output-dir", str(out),
                          "--configs-dir", str(configs)], BOARD)
        assert done.returncode != 0, \
            f"a half-populated prebuilt directory was accepted: stdout={done.stdout.strip()[-200:]!r}"
        assert not (out / "idbloader.img").exists(), "idbloader.img was staged without u-boot.itb"


def test_dry_run_succeeds_and_creates_nothing() -> None:
    """A resolved ``--dry-run`` exits 0 and leaves the filesystem alone.

    ``1`` is the real-failure code. A dry run is the documented way to ask
    where the artifacts would go; exiting 1 made a successful question
    indistinguishable from a failed build and broke any caller chaining on
    ``&&``.

    MUT:dry-run-exit-one — return 1 for a dry run again and this goes red.
    MUT:dry-run-mkdir — let the docker branch create its destination before the
    dry-run return and the "nothing created" assertion goes red.
    """
    with tempfile.TemporaryDirectory() as tmp:
        tmp_root = Path(tmp)
        configs = tmp_root / "configs"
        (configs / "board" / BOARD).mkdir(parents=True)
        out = layout_artifact_root(tmp_root) / BOARD
        done = run_entry(["build_uboot.py", "--dry-run", "--output-dir", str(out),
                          "--configs-dir", str(configs)], BOARD)
        text = done.stdout + done.stderr
        assert done.returncode == 0, \
            f"a successful dry run exited {done.returncode}: {text[-400:]!r}"
        assert "Dry run" in text, f"the entry did not report a dry run: {text[-300:]!r}"
        assert not out.exists(), f"the dry run created {out}"
        assert not any(out.parent.iterdir()) if out.parent.exists() else True, \
            f"the dry run wrote under {out.parent}"

        # And a real failure still exits non-zero: no artifacts and no dry run.
        real = run_entry(["build_uboot.py", "--output-dir", str(out),
                          "--configs-dir", str(configs)], BOARD)
        assert real.returncode != 0, \
            (f"the entry exited 0 with nothing to report: "
             f"stdout={(real.stdout + real.stderr)[-300:]!r}")


def layout_artifact_root(root: Path) -> Path:
    layout = load("aris_contract_layout_e", LAYOUT)
    return root / Path(layout.OUTPUT_DIRNAME)


def test_exactly_one_rejects_empty_and_multiple() -> None:
    """``exactly_one`` fails on an empty collection and on two elements.

    Its call sites only ever see a single element when the code under test is
    correct, so a weakened count check would pass them all. This test pins the
    check itself.

    MUT:one-weakened — replace the count check with ``if not collected: raise``
    and the two-element case below stops raising, which this test reports.
    """
    for empty, what in (([], "empty"), ([1, 2], "two elements")):
        try:
            got = exactly_one(empty, what)
        except AssertionError as exc:
            assert "expected exactly one" in str(exc) or "got" in str(exc), \
                f"exactly_one({empty!r}) raised an unexpected message: {exc}"
        else:
            raise AssertionError(f"exactly_one({empty!r}) returned {got!r} instead of failing")
    assert exactly_one(["only"], "single") == "only"


def test_entry_rejects_an_empty_output_dir() -> None:
    """``--output-dir ""`` exits instead of falling back to the checkout.

    An explicit but empty value is a caller bug. Falling back would write into
    the checkout's gitignored ``target/output`` where ``git status`` still looks
    clean — the silent drift this PR exists to remove.

    MUT:empty-arg-fallback — restore ``if args.output_dir:`` instead of
    ``is not None`` and this goes red: the entry exits 0 and stages into the
    fallback directory.
    """
    layout = load("aris_contract_layout_a", LAYOUT)
    with tempfile.TemporaryDirectory() as tmp:
        tmp_root = Path(tmp)
        configs = tmp_root / "configs"
        uboot_dir = configs / "board" / BOARD / "uboot"
        uboot_dir.mkdir(parents=True)
        for name in ("idbloader.img", "u-boot.itb"):
            (uboot_dir / name).write_bytes(b"X")
        fallback = ROOT / layout.OUTPUT_DIRNAME / BOARD
        existed = fallback.exists()
        done = run_entry(["build_uboot.py", "--output-dir", "", "--configs-dir", str(configs)], BOARD)
        assert done.returncode != 0, (f"an empty --output-dir exited 0: stdout={done.stdout.strip()[-200:]!r}")
        assert "--output-dir" in (done.stdout + done.stderr), \
            f"the refusal does not name the argument: {done.stdout + done.stderr}"
        assert fallback.exists() == existed, \
            f"the entry wrote the fallback directory {fallback} although the argument was empty"
        for name in ("idbloader.img", "u-boot.itb"):
            assert not (fallback / name).exists(), f"the entry staged {name} into the fallback directory"


def test_entry_rejects_a_blank_configs_dir() -> None:
    """``--configs-dir`` is guarded on its own, for every Unicode blank.

    The output-directory case above only ever reached the ``--configs-dir``
    guard indirectly (the entry exits on the first bad flag it meets), so a
    separate case is what pins *this* argument. "Blank" must mean every Unicode
    whitespace character, not ASCII space: a NBSP survives ``strip()`` only if
    the guard compiles the wrong way round, and then the value travels down the
    chain until the prebuilt lookup misses — reported as "no U-Boot config",
    which is indistinguishable from an ignored argument.

    MUT:blank-arg-fallback — treat a blank ``--configs-dir`` as absent
    (``if value and value.strip() == ""`` → ``if value:``) and the NBSP case
    goes red: the entry exits 1 from the prebuilt miss instead of 2 at the
    guard, and never names the argument.
    MUT:nbsp-not-blank — narrow the guard to ``value.strip(" ")`` so a NBSP is
    not blank and this goes red on the same case.
    """
    with tempfile.TemporaryDirectory() as tmp:
        tmp_root = Path(tmp)
        configs = tmp_root / "configs"
        (configs / "board" / BOARD / "uboot").mkdir(parents=True)
        out = tmp_root / "artifacts" / BOARD
        for blank in ("", " ", "   ", "\t", "\u00a0", "\u3000", " \u00a0 "):
            done = run_entry(["build_uboot.py", "--dry-run", "--output-dir", str(out),
                              "--configs-dir", blank], BOARD)
            text = done.stdout + done.stderr
            assert done.returncode == 2, (
                f"--configs-dir {blank!r} exited {done.returncode} instead of refusing at the "
                f"guard: stdout={done.stdout.strip()[-200:]!r} stderr={done.stderr.strip()[-200:]!r}")
            assert "--configs-dir" in text, \
                f"the refusal does not name the argument for {blank!r}: {text}"
            assert not out.exists(), f"--configs-dir {blank!r} still staged into {out}"


def test_board_output_dir_rejects_an_unvalidated_board() -> None:
    """``board_output_dir`` runs the gate itself, not just its callers.

    It is the function that turns a name into a path, so a caller that forgot
    ``board_name`` must still not get a directory outside the root. This is also
    the only place the *absolute-and-below-root* self-check is observed: every
    real entry hands it a resolved root, so the relative case has to be
    constructed.

    MUT:board-output-raw-name — ``board_output_dir`` uses ``board`` as given
    (``root / OUTPUT_DIRNAME / board``) and the ``../escape`` case lands in
    ``<root>/escape`` instead of raising.
    MUT:board-output-root-relative — skip ``resolve()`` and the relative root
    below is no longer absolute.
    """
    layout = load("aris_contract_layout_g", LAYOUT)
    with tempfile.TemporaryDirectory() as tmp:
        tmp_root = Path(tmp)
        for bad in ("../escape", "..", ".", "", "a/b", "/abs", "-x"):
            try:
                got = layout.board_output_dir(tmp_root, bad)
            except (layout.InvalidBoardName, layout.LayoutInvariantError):
                continue
            raise AssertionError(f"board_output_dir({bad!r}) returned {got} instead of refusing")
        # A relative root is resolved, so the returned path is absolute and its
        # only parent outside the root is the filesystem itself.
        relative = os.path.relpath(tmp_root, Path.cwd())
        try:
            out = layout.board_output_dir(relative, BOARD)
        except layout.LayoutInvariantError as exc:
            raise AssertionError(
                f"a relative root {relative!r} was not resolved: {exc}") from None
        assert out.is_absolute(), f"a relative root produced the relative path {out}"
        assert out == (tmp_root / layout.OUTPUT_DIRNAME / BOARD).resolve(), \
            f"a relative root resolved to {out}, expected {(tmp_root / layout.OUTPUT_DIRNAME / BOARD)}"
        assert out.parent.parent.parent == tmp_root.resolve(), \
            f"{out} is not <root>/<OUTPUT_DIRNAME>/<board>"


def test_layout_selfcheck_is_a_raise() -> None:
    """The below-the-root check raises, so ``python -O`` cannot delete it.

    ``assert`` statements vanish under ``-O``; a second line of defence a flag
    removes is not one. The verdict is taken in a ``-O`` child: in *this*
    process an ``assert`` would still fire and the test would pass on the very
    code it is meant to reject.

    The two halves are self-locking within this file — the ``-O`` child and the
    in-process calls fail on different edits — and nothing outside this test
    re-checks it; a weakened guard is caught by the mutation table at review
    time.

    MUT:assert-selfcheck — replace the two ``raise`` statements in
    ``require_below_root`` with ``assert`` and the ``-O`` child stops refusing
    (rc 0 instead of 3), so this goes red.
    """
    layout = load("aris_contract_layout_o", LAYOUT)
    assert callable(getattr(layout, "require_below_root", None)), \
        "the layout invariant is not a function this test can drive"
    assert issubclass(layout.LayoutInvariantError, RuntimeError)
    assert not issubclass(layout.LayoutInvariantError, AssertionError), \
        "the guard must not be catchable as AssertionError"

    # The verdict first, in a child with asserts stripped: this is the half an
    # `assert` cannot fake. In this process an `assert` would still fire, so
    # running it here first would mask the regression.
    program = (
        "import sys; sys.path.insert(0, %r); import build_layout as L\n"
        "from pathlib import Path\n"
        "try:\n"
        "    L.require_below_root(Path('/tmp/root-for-invariant'), Path('/elsewhere/x'))\n"
        "except L.LayoutInvariantError:\n"
        "    raise SystemExit(3)\n"
        "raise SystemExit(0)\n"
    ) % (str(UTILS),)
    done = subprocess.run([sys.executable, "-O", "-c", program],
                          capture_output=True, text=True, timeout=60)
    assert done.returncode == 3, \
        (f"under -O the invariant no longer refuses (rc={done.returncode}); "
         f"it is an assert, not a raise: {done.stderr[-400:]!r}")

    # And in this process both branches refuse as well.
    root = Path("/tmp/root-for-invariant")
    for root_arg, target in ((root, Path("/elsewhere/x")),
                             (root, Path("relative/x"))):
        try:
            layout.require_below_root(root_arg, target)
        except layout.LayoutInvariantError:
            continue
        raise AssertionError(f"require_below_root({root_arg}, {target}) accepted an escaping target")


def test_docker_branch_creates_its_own_destination() -> None:
    """A real run creates the destination; a dry run creates nothing.

    Both halves are asserted in one place, because the defect was that they
    disagreed: the docker branch made its directory *before* the dry-run return,
    so ``--dry-run`` had a side effect on this branch and none on the prebuilt
    one. The two now sit side by side — the real run proving the inner ``mkdir``
    still exists, the dry run proving it is below the short-circuit.

    The environment is cleared for both calls, so a ``UBOOT_DOCKER_DRY_RUN``
    channel — or anything else read from the environment — cannot be what
    produced either outcome: only the parameter can.

    MUT:uboot-docker-mkdir — delete the ``mkdir`` inside ``build_uboot_docker``
    and the real-run half goes red ("did not create").
    MUT:dry-run-mkdir — move it back above the ``dry_run`` return and the dry-run
    half goes red ("the dry run created").
    MUT:dry-run-env-channel — read ``UBOOT_DOCKER_DRY_RUN`` again instead of the
    parameter and the dry-run half goes red (the run reaches git/docker).
    """
    module = load("aris_contract_build_uboot_docker", ROOT / "scripts" / "build_uboot.py")
    with tempfile.TemporaryDirectory() as tmp:
        tmp_root = Path(tmp)

        def run(target: Path, *, dry_run: bool):
            tools = FakeTools()
            with mock.patch.dict(os.environ, {}, clear=True), \
                 mock.patch.dict(module.UBOOT_BOARD_CFG,
                                 {BOARD: {"defconfig": "fixture", "arch": "arm64"}}), \
                 mock.patch.object(module, "PROJECT_ROOT", tmp_root), \
                 mock.patch.object(module.build_env, "docker_cmd", lambda: ["docker"]), \
                 mock.patch.object(module.subprocess, "run", tools):
                result = module.build_uboot_docker(BOARD, target, dry_run=dry_run)
            return result, tools

        # ── Dry run: no side effects at all ──
        dry_target = tmp_root / "artifacts" / BOARD
        assert not dry_target.exists()
        result, tools = run(dry_target, dry_run=True)
        assert result is None, f"the dry run returned {result!r} instead of stopping"
        assert not dry_target.exists(), f"the dry run created {dry_target}"
        network = [cmd for cmd in tools.calls
                   if any(Path(part).name in ("git", "docker") for part in cmd)]
        assert not network, f"the dry run touched the network or docker: {network}"

        # ── Real run: the destination is this function's to create ──
        real_target = tmp_root / "artifacts-real" / BOARD
        assert not real_target.exists()
        # No U-Boot config for the board: the real branch stops right after
        # creating its destination, which is the step under test. A fake source
        # tree is planted so the clone step is skipped.
        (tmp_root / "uboot-src").mkdir()
        (tmp_root / "uboot-src" / "Makefile").write_text("all:\n")
        result, tools = run(real_target, dry_run=False)
        assert real_target.is_dir(), \
            (f"build_uboot_docker did not create {real_target}; calls={tools.calls!r}")
        assert result is None, f"a board with no U-Boot recipe returned {result!r}"


def test_workflow_validator_reports_rather_than_crashing() -> None:
    """The CI validation step refuses with the gate's message, not a traceback.

    The step runs the same ``board_name`` the entries do, so it must fail the
    same way: a printed reason and status 2. A bare ``python3 -c`` let the
    exception escape, which turned a caller error into a stack dump that does
    not say what the rule is.

    The step's own body is extracted from the YAML and run for real, with the
    input passed the way the workflow passes it (``BOARD`` in the environment),
    so this observes the text a CI user actually sees.

    MUT:workflow-bare-validator — drop the ``try``/``except`` and the
    invalid-name case goes red (``Traceback`` in the output, rc 1).
    """
    document = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))
    steps = document["jobs"]["build-image"]["steps"]
    step = next((s for s in steps if s.get("name") == "Validate board name"), None)
    assert step is not None, f"{WORKFLOW.name} has no board-name validation step"
    assert "BOARD" in (step.get("env") or {}),         "the validation step no longer takes its input from env:"
    body = step["run"]

    for board, expected in (("nanopi-r3s", 0), ("../escape", 2), ("", 2)):
        env = dict(os.environ)
        env["BOARD"] = board
        done = subprocess.run(["bash", "-c", body], cwd=ROOT, env=env,
                              capture_output=True, text=True, timeout=60)
        text = done.stdout + done.stderr
        assert done.returncode == expected, \
            (f"the validation step exited {done.returncode} for {board!r}, "
             f"expected {expected}: {text[-300:]!r}")
        if expected:
            assert "Traceback" not in text, f"the step crashed instead of refusing: {text[-300:]!r}"
            assert "board name" in text, f"the refusal does not name the rule: {text[-300:]!r}"


def test_dry_run_has_no_environment_channel() -> None:
    """A dry run is requested by argument; no environment variable can fake one.

    The old code short-circuited the production Docker branch when
    ``UBOOT_DOCKER_DRY_RUN`` was set. Whoever exported it got no U-Boot, a
    loader-less image, and a build that still reported success — the same shape
    as the ``ARIS_*`` channel this PR removed elsewhere. ``build_uboot_docker``
    must not consult the environment at all.

    The two halves below are self-locking within this file: the source scan and
    the behavioural call fail on different edits, so neither passes the other.
    Nothing outside this test re-checks it — a guard test that has been
    weakened is caught at review time by the mutation table, not by a second
    lane in the suite.

    MUT:dry-run-env-channel / MUT:dry-run-env-read — reintroduce an
    ``os.environ`` read in the function and this goes red.
    """
    source = (ROOT / "scripts" / "build_uboot.py").read_text(encoding="utf-8")
    code_lines = [line for line in source.splitlines() if not line.lstrip().startswith("#")]
    # Docstrings explain the removed channel on purpose; what must be gone is
    # any *read* of it.
    reads = [line for line in code_lines
             if "UBOOT_DOCKER_DRY_RUN" in line and "MUT:" not in line
             and not line.lstrip().startswith(('"', "'"))]
    assert not reads, f"build_uboot.py still reads the environment channel: {reads}"
    # Behavioural half: with the variable set in the environment, a call that
    # does *not* ask for a dry run must still take the real branch.
    module = load("aris_contract_build_uboot_env", ROOT / "scripts" / "build_uboot.py")
    tools = FakeTools()
    with tempfile.TemporaryDirectory() as tmp:
        tmp_root = Path(tmp)
        target = tmp_root / "artifacts" / BOARD
        with mock.patch.dict(os.environ, {"UBOOT_DOCKER_DRY_RUN": "1"}, clear=False), \
             mock.patch.dict(module.UBOOT_BOARD_CFG, {BOARD: {"defconfig": "fixture", "arch": "arm64"}}), \
             mock.patch.object(module, "PROJECT_ROOT", tmp_root), \
             mock.patch.object(module.build_env, "docker_cmd", lambda: ["docker"]), \
             mock.patch.object(module.subprocess, "run", tools):
            result = module.build_uboot_docker(BOARD, target)
        # The real branch starts by looking for the U-Boot source tree and runs
        # git/docker; the dry-run branch returns None without touching either.
        touches = [cmd for cmd in tools.calls
                   if any(Path(p).name in ("git", "docker") for p in cmd)]
        assert touches, \
            (f"the env variable short-circuited the real branch: result={result!r}, "
             f"calls={tools.calls!r}")


def test_dry_run_stages_nothing_from_prebuilt() -> None:
    """``--dry-run`` reports what it would stage and writes nothing.

    The prebuilt branch is the one path that can succeed without Docker, so a
    dry run that still copied files would make ``--dry-run`` secretly build.

    MUT:dry-run-copies-prebuilt — drop the ``dry_run`` return in the prebuilt
    branch and the staged-file assertion goes red.
    """
    with tempfile.TemporaryDirectory() as tmp:
        tmp_root = Path(tmp)
        configs = tmp_root / "configs"
        uboot_dir = configs / "board" / BOARD / "uboot"
        uboot_dir.mkdir(parents=True)
        for name in ("idbloader.img", "u-boot.itb"):
            (uboot_dir / name).write_bytes(b"X")
        out = tmp_root / "artifacts" / BOARD
        done = run_entry(["build_uboot.py", "--dry-run",
                          "--output-dir", str(out),
                          "--configs-dir", str(configs)], BOARD)
        staged = sorted(p.name for p in out.iterdir()) if out.is_dir() else []
        assert not staged, f"--dry-run staged {staged} into {out}"
        text = done.stdout + done.stderr
        assert "would stage" in text, f"--dry-run did not report what it would do: {text[-300:]!r}"


def workflow_run_blocks() -> list[str]:
    """Every ``run:`` block body in the workflow, as written."""
    lines = WORKFLOW.read_text(encoding="utf-8").splitlines()
    blocks: list[str] = []
    for index, line in enumerate(lines):
        if line.strip() != "run: |" and line.strip() != "run: >":
            continue
        indent = len(line) - len(line.lstrip())
        body: list[str] = []
        for follow in lines[index + 1:]:
            if follow.strip() and (len(follow) - len(follow.lstrip())) <= indent:
                break
            body.append(follow)
        blocks.append("\n".join(body))
    return blocks


def test_workflow_never_interpolates_into_a_shell() -> None:
    """A workflow input reaches a ``run:`` block only through ``env:``.

    The shell parses the command line before any validator runs, so a
    ``${{ … }}`` expression inside ``run:`` puts the value in command position:
    an input shaped like ``"; <command>; #`` executes before the check that is
    meant to reject it, and the check itself becomes the injection point. The
    inputs must arrive as ``$BOARD`` / ``$ARCH`` from ``env:`` instead.

    MUT:workflow-shell-interpolation — put ``${{ inputs.board }}`` back inside
    a ``run:`` block and this goes red, naming the block.
    """
    blocks = workflow_run_blocks()
    assert blocks, f"{WORKFLOW.name} has no run: block; this check would be vacuous"
    offenders = [block for block in blocks if "inputs." in block]
    assert not offenders, \
        (f"{WORKFLOW.name} interpolates an input directly into a shell block; "
         f"pass it through env: instead: {offenders!r}")


def test_workflow_fails_when_the_artifact_is_missing() -> None:
    """The upload step must fail the job when there is no image.

    ``if-no-files-found: error`` is the difference between a red job and a
    green job that shipped nothing; it sits in the same step as the ``path:``
    the contract test already parses.

    MUT:workflow-silent-missing — drop that line and this goes red.
    """
    lines = WORKFLOW.read_text(encoding="utf-8").splitlines()
    uploads = [i for i, line in enumerate(lines) if "upload-artifact" in line]
    assert uploads, f"{WORKFLOW.name} has no upload-artifact step"
    step_end = min([i for i in range(uploads[0] + 1, len(lines))
                    if lines[i].startswith("      - ") and i != uploads[0]] or [len(lines)])
    step = [line.strip() for line in lines[uploads[0]:step_end]]
    assert "if-no-files-found: error" in step, \
        f"the artifact step does not fail on a missing file: {step}"


def workflow_artifact_path() -> str:
    """The ``path:`` the upload step reads, exactly as written in the YAML."""
    literal = None
    for line in WORKFLOW.read_text(encoding="utf-8").splitlines():
        stripped = line.strip()
        if stripped.startswith("path:") and BOARD_TOKEN in stripped:
            literal = stripped[len("path:"):].strip()
    assert literal is not None, f"{WORKFLOW.name} has no artifact path line naming {BOARD_TOKEN}"
    return literal


def test_workflow_artifact_path_matches_the_module() -> None:
    literal = workflow_artifact_path()
    expected = literal.replace(BOARD_TOKEN, BOARD)
    # Read the module from disk as it is right now: this test doubles as the
    # re-check after a mutation, when the copy imported earlier in the
    # process predates the edit.
    fresh = load("aris_contract_layout_d", LAYOUT)
    assert expected == fresh.image_relpath(BOARD), \
        f"{WORKFLOW.name} uploads {expected!r}, {LAYOUT.name} says {fresh.image_relpath(BOARD)!r}"


def test_uuid_str_to_bytes_matches_bytes_le() -> None:
    """A UUID becomes the 16 bytes GPT stores, for every valid input.

    The hand-written parser this replaced sliced the fourth group as
    ``[4:6]``; that group has four hex digits, so the slice was empty and every
    valid UUID raised there instead of producing bytes. That is the defect the
    identifier below restores; this paragraph is its history.
    MUT:uuid-group-pair — the same claim, anchored on the line it qualifies.

    MUT:uuid-group-pair — slice the fourth group as ``[4:6]`` again and this
    goes red with a ``ValueError`` on the first id it is given. The paragraph
    above is the history of the defect this identifier restores.
    """
    module = load("aris_contract_build_image_uuid", ROOT / "scripts" / "build_image.py")
    for text in (module.GPT_TYPE_LINUX,
                 "00000000-0000-0000-0000-000000000000",
                 "123e4567-e89b-12d3-a456-426614174000",
                 "ffffffff-ffff-ffff-ffff-ffffffffffff"):
        got = module.uuid_str_to_bytes(text)
        assert isinstance(got, bytes) and len(got) == 16, f"{text} produced {got!r}, not 16 bytes"
        assert got == uuid.UUID(text).bytes_le, \
            f"{text} produced {got.hex()}, expected {uuid.UUID(text).bytes_le.hex()}"
    # A malformed value is reported, not turned into an all-zero GUID: a zero
    # type GUID is a valid-looking entry no OS acts on.
    for bad in ("not-a-uuid", "0fc63daf-8483-4772-8e79", ""):
        try:
            got = module.uuid_str_to_bytes(bad)
        except ValueError:
            continue
        raise AssertionError(f"uuid_str_to_bytes({bad!r}) returned {got.hex()} instead of raising")


def test_real_entry_writes_the_gpt_table() -> None:
    """The real ``build_image.py`` writes a GPT header and typed partitions.

    ``write_gpt`` was mocked away in every other case, which is how its
    deterministic crash stayed green: the parser raised for every valid UUID.
    This drives the entry as a subprocess in a throwaway checkout, with stand-in
    ``truncate`` / ``mkfs.ext4`` first on ``PATH``, and then reads the produced
    image back.

    MUT:mkfs-absolute-path — call the absolute path again and the log has no
    ``mkfs.ext4`` entry at all.
    The stand-ins append their argv to a log, and the log is asserted: the
    parser looks the tool up with ``shutil.which``, so the stand-in really is
    what ran. Before that, ``mkfs.ext4`` was called by absolute path, the
    stand-in was bypassed, the host's real ``mkfs`` formatted the staging trees
    — and this test's "no real ``mkfs``" claim was false. Now the log shows how
    many times each stand-in ran, and the host's ``mkfs`` runs zero times
    because it is never on the path taken.

    MUT:uuid-group-pair — restore the ``[4:6]`` slice and the entry exits 1
    (``ValueError``) before the header is written.
    MUT:gpt-header-signature — stop writing ``EFI PART`` and the signature
    assertion below reddens.
    MUT:mkfs-absolute-path — call ``/usr/sbin/mkfs.ext4`` unconditionally and
    the call log records no ``mkfs.ext4`` at all.
    MUT:mkfs-drop-source-dir — stop passing ``-d <staging dir>`` and the argv
    assertion reddens.
    MUT:backup-header-lba — write the wrong ``my LBA`` into the backup header
    and the ``total_lba - 1`` assertion reddens.
    """
    with tempfile.TemporaryDirectory() as tmp:
        tmp_root = Path(tmp)
        project = tmp_root / "checkout"
        project.mkdir()
        board_dir = project / "target" / "output" / BOARD
        (board_dir / "rootfs" / "etc").mkdir(parents=True)
        (board_dir / "rootfs" / "etc" / "hostname").write_text("fixture\n")
        # No configs/board/<board>/boot.cmd: the boot.scr step needs Docker and
        # is skipped when the file is absent.
        utils = project / "scripts" / "utils"
        utils.parent.mkdir()
        utils.symlink_to(ROOT / "scripts" / "utils")
        script = project / "scripts" / "build_image.py"
        script.write_text(
            (ROOT / "scripts" / "build_image.py").read_text()
            .replace('PROJECT_ROOT = Path(__file__).resolve().parent.parent',
                     f'PROJECT_ROOT = Path({str(project)!r})'))

        # Stand-in tools, ahead of everything else on PATH. Each one records
        # its name and argv, then behaves the way the real tool would for the
        # one effect the assembler depends on: the file exists at that size.
        bindir = tmp_root / "bin"
        bindir.mkdir()
        log = tmp_root / "tool-calls.jsonl"
        for name in ("truncate", "mkfs.ext4"):
            tool = bindir / name
            tool.write_text(
                "#!/usr/bin/env python3\n"
                "import json, sys\n"
                "from pathlib import Path\n"
                f"# stand-in for {name}: record the call, then make the target file\n"
                "args = sys.argv[1:]\n"
                f"with open({str(log)!r}, 'a', encoding='utf-8') as fh:\n"
                f"    fh.write(json.dumps({{'tool': {name!r}, 'argv': args}}) + '\\n')\n"
                "path = Path(args[-1])\n"
                "size = 0\n"
                "for i, a in enumerate(args):\n"
                "    if a == '-s' and i + 1 < len(args):\n"
                "        v = args[i + 1]\n"
                "        if v[-1] in 'Mm':\n"
                "            size = int(v[:-1]) * 1024 * 1024\n"
                "        elif v[-1] in 'Kk':\n"
                "            size = int(v[:-1]) * 1024\n"
                "        else:\n"
                "            size = int(v)\n"
                "path.parent.mkdir(parents=True, exist_ok=True)\n"
                "with open(path, 'wb') as fh:\n"
                "    if size:\n"
                "        fh.truncate(size)\n"
                "sys.exit(0)\n")
            tool.chmod(0o755)

        env = dict(os.environ)
        env["PATH"] = f"{bindir}{os.pathsep}{env.get('PATH', '')}"
        done = subprocess.run([sys.executable, str(script), BOARD],
                              capture_output=True, text=True, timeout=180, env=env)
        assert done.returncode == 0, \
            (f"the assembler failed (rc={done.returncode}); stdout={done.stdout[-600:]!r} "
             f"stderr={done.stderr[-600:]!r}")

        # ── The tools the assembler actually ran ──
        assert log.is_file(), "no stand-in tool was called at all"
        calls = [json.loads(line) for line in log.read_text(encoding="utf-8").splitlines() if line]
        by_tool: dict[str, list[list[str]]] = {"truncate": [], "mkfs.ext4": []}
        for call in calls:
            by_tool[call["tool"]].append(call["argv"])
        # Three partition files plus the card image.
        assert len(by_tool["truncate"]) == 4, \
            f"truncate ran {len(by_tool['truncate'])} times, expected 4: {by_tool['truncate']}"
        # One filesystem per partition.
        assert len(by_tool["mkfs.ext4"]) == 3, \
            f"mkfs.ext4 ran {len(by_tool['mkfs.ext4'])} times, expected 3: {by_tool['mkfs.ext4']}"
        for argv in by_tool["mkfs.ext4"]:
            assert "-q" in argv and "-F" in argv and "-L" in argv, f"mkfs argv: {argv}"
        boot_mkfs = [a for a in by_tool["mkfs.ext4"] if a[-1].endswith("boot.ext4")]
        assert boot_mkfs, f"no mkfs call for boot.ext4: {by_tool['mkfs.ext4']}"
        boot_argv = boot_mkfs[0]
        assert "-d" in boot_argv, f"mkfs was not told to populate boot.ext4: {boot_argv}"
        staged = boot_argv[boot_argv.index("-d") + 1]
        assert staged == str(board_dir / "boot-staging"), \
            f"mkfs -d points at {staged}, expected the boot staging directory"
        assert "ARISBOOT" in boot_argv, f"boot.ext4 label: {boot_argv}"

        image = board_dir / "sdcard.img"
        assert image.is_file(), f"no image at {image}"
        raw = image.read_bytes()

        # ── Protective MBR (sector 0) ──
        assert raw[510:512] == b"\x55\xaa", f"no MBR boot signature: {raw[510:512]!r}"
        assert raw[446 + 4] == 0xEE, f"protective MBR type is {raw[446 + 4]:#04x}, expected 0xEE"

        total_lba = len(raw) // 512

        # ── Primary GPT header (sector 1) ──
        header = raw[512:1024]
        assert header[0:8] == b"EFI PART", f"no GPT header signature: {header[0:8]!r}"
        assert struct.unpack_from("<I", header, 80)[0] == 3, "expected three partition entries"
        primary_backup_lba = struct.unpack_from("<Q", header, 32)[0]
        primary_entries_lba = struct.unpack_from("<Q", header, 72)[0]
        assert primary_backup_lba == total_lba - 1, \
            f"primary header points its backup at LBA {primary_backup_lba}, expected {total_lba - 1}"
        assert primary_entries_lba == 2, \
            f"primary header puts the entries at LBA {primary_entries_lba}, expected 2"

        # ── Partition entries (sector 2+) ──
        expected_type = uuid.UUID(module_GPT_TYPE_LINUX()).bytes_le
        entries = raw[1024:1024 + 128 * 3]
        for index in range(3):
            entry = entries[index * 128:(index + 1) * 128]
            assert entry[0:16] == expected_type, \
                (f"entry {index} type GUID is {entry[0:16].hex()}, "
                 f"expected {expected_type.hex()}")

        # ── Backup GPT header (last sector) ──
        tail = raw[(total_lba - 1) * 512:total_lba * 512]
        assert tail[0:8] == b"EFI PART", f"no backup GPT header: {tail[0:8]!r}"
        backup_my_lba = struct.unpack_from("<Q", tail, 24)[0]
        backup_alt_lba = struct.unpack_from("<Q", tail, 32)[0]
        backup_entries_lba = struct.unpack_from("<Q", tail, 72)[0]
        assert backup_my_lba == total_lba - 1, \
            f"backup header says it is at LBA {backup_my_lba}, expected {total_lba - 1}"
        assert backup_alt_lba == 1, \
            f"backup header points its primary at LBA {backup_alt_lba}, expected 1"
        assert backup_entries_lba == total_lba - 33, \
            f"backup entries at LBA {backup_entries_lba}, expected {total_lba - 33}"
        # The backup entry array is a copy of the primary one.
        backup_entries = raw[backup_entries_lba * 512:backup_entries_lba * 512 + 128 * 3]
        assert backup_entries == entries, "the backup partition entries differ from the primary ones"


def module_GPT_TYPE_LINUX() -> str:
    """``GPT_TYPE_LINUX`` as the shipped module defines it right now."""
    return load("aris_contract_build_image_type", ROOT / "scripts" / "build_image.py").GPT_TYPE_LINUX


def test_runner_skips_a_missing_command() -> None:
    """A lane whose command is absent is a SKIP in the summary, never a pass.
    MUT:missing-command-passes — restore ``return True, duration`` in the
    ``FileNotFoundError`` branch and the summary counts it as a pass instead.

    ``python3`` / ``cargo`` missing from PATH used to make ``run_test`` return
    "passed" (the ``FileNotFoundError`` branch returned ``True``), so every lane
    went green without anything running. This drives the runner's real ``main``
    with one lane whose command is absent, so the numbers asserted below are the
    ones the summary actually prints.
    """
    runner = load("aris_contract_run_all", ROOT / "tests" / "run_all.py")
    missing = "aris-no-such-command-2f9c1"
    real_run_test = runner.run_test

    def one_missing_lane(name, cmd, timeout=120):
        if name == "Capability gate":
            return real_run_test(name, [missing], timeout)
        return "pass", 0.0

    argv = sys.argv
    out = io.StringIO()
    try:
        sys.argv = ["run_all.py", "--quick"]
        with mock.patch.object(runner, "run_test", one_missing_lane), \
             contextlib.redirect_stdout(out):
            rc = runner.main()
    finally:
        sys.argv = argv
    text = out.getvalue()

    assert "[SKIP] Capability gate" in text, f"the missing lane was not listed as SKIP: {text[-600:]!r}"
    assert rc == 0, f"a run with a skipped lane exited {rc}: {text[-600:]!r}"
    # counts: lanes - 1 pass, 1 skip, 0 fail. The summary line says so.
    lanes = runner.EXPECTED_QUICK_LANES + 1  # + the --quick lane-count entry
    expected_line = f"  {lanes - 1}/{lanes} tests passed (1 skipped)"
    assert expected_line in text, f"the summary does not count the skip: {text[-600:]!r}"
    assert "SKIPPED — not counted as passes" in text, \
        f"the summary does not state that a skip is not a pass: {text[-600:]!r}"
    assert "FAILED" not in text, f"a skipped lane was counted as a failure: {text[-600:]!r}"


def test_runner_selftest_pins_its_assertion_count() -> None:
    """``--selftest`` must run exactly ``EXPECTED_RESIDUE_SELFTEST_ASSERTIONS``.

    A silently skipped assertion would otherwise print a smaller number and
    still exit 0 — the number was free text before this PR.

    MUT:selftest-count-derived — derive the constant from
    ``EXPECTED_ARTIFACT_RESIDUE`` and delete one ``ran += 1``; the count check
    no longer disagrees with the run and this goes red.
    """
    runner = load("aris_contract_run_all_b", ROOT / "tests" / "run_all.py")
    assert runner.EXPECTED_RESIDUE_SELFTEST_ASSERTIONS == \
        1 + len(runner.EXPECTED_ARTIFACT_RESIDUE) + 1, \
        ("the assertion count and the residue set disagree: "
         f"{runner.EXPECTED_RESIDUE_SELFTEST_ASSERTIONS} vs "
         f"{len(runner.EXPECTED_ARTIFACT_RESIDUE)} paths")
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        rc = runner.residue_selftest()
    text = out.getvalue()
    assert rc == 0, f"the runner selftest failed: {text!r}"
    assert f"selftest ok ({runner.EXPECTED_RESIDUE_SELFTEST_ASSERTIONS} assertions)" in text, \
        f"the selftest ran a different number of assertions: {text!r}"

    # MUT:residue-set-narrowed / MUT:selftest-count-derived — an edit to either
    # side reddens this equality or the count check above.
    # The pinned residue set must equal the one the post-condition walks. This
    # is a value comparison on purpose: CPython interns the two equal constant
    # tuples, so they are the same object and "a separate object" is not a
    # property this code has or needs.
    assert set(runner.find_residue_paths()) == set(runner.EXPECTED_ARTIFACT_RESIDUE), \
        f"the post-condition walks {runner.find_residue_paths()!r}, pinned {runner.EXPECTED_ARTIFACT_RESIDUE!r}"


def test_quick_lane_count_is_pinned() -> None:
    """``--quick`` runs ``EXPECTED_QUICK_LANES``; a lane joining the skip list is red.

    The runner's ``main`` is driven with every lane stubbed out, so what is
    observed is the lane bookkeeping itself: the number of lanes executed, and
    whether the ``--quick lane count`` entry agrees with the pinned constant.
    A test that only read the constant would pass while the comparison stayed
    broken — the earlier version appended its own entry before measuring.

    MUT:quick-lane-added — let one more lane run under ``--quick`` and the
    ``--quick lane count`` entry is ``FAIL`` in this run's output.
    MUT:quick-lane-constant-drift — move ``EXPECTED_QUICK_LANES`` off the real
    lane count and the same entry is ``FAIL``.
    """
    runner = load("aris_contract_run_all_c", ROOT / "tests" / "run_all.py")
    lanes = []

    def fake_run_test(name, cmd, timeout=120):
        lanes.append(name)
        return "pass", 0.0

    argv = sys.argv
    out = io.StringIO()
    try:
        sys.argv = ["run_all.py", "--quick"]
        with mock.patch.object(runner, "run_test", fake_run_test), \
             contextlib.redirect_stdout(out):
            rc = runner.main()
    finally:
        sys.argv = argv
    text = out.getvalue()
    assert rc == 0, f"the stubbed quick run did not pass: {text[-800:]!r}"
    # MUT:quick-lane-added / MUT:quick-lane-constant-drift — either edit moves
    # this count away from the pinned constant.
    # The measured count is every lane the run executed, including the
    # post-condition lane, which is recorded without going through ``run_test``.
    executed = len(lanes) + 1
    assert executed == runner.EXPECTED_QUICK_LANES, \
        (f"--quick executed {executed} lanes ({len(lanes)} through run_test plus the "
         f"post-condition), pinned {runner.EXPECTED_QUICK_LANES}: {lanes}")
    assert f"--quick lane count ({executed}/{runner.EXPECTED_QUICK_LANES})" in text, \
        f"the lane-count entry does not report the measured number: {text[-400:]!r}"
    assert "[FAIL]" not in text, f"a stubbed --quick run reported a failure: {text[-400:]!r}"


def test_load_reads_the_source_on_disk() -> None:
    """``load`` sees an edit made within the same second at the same length.

    The bytecode cache is keyed by ``(int(mtime), size)``, so an edit and its
    restore inside one second — or an edit that keeps the byte length — would
    otherwise keep running the *previous* module and a mutation could report a
    false green. That applies to the mutations that reload a module whose source
    was just edited; the ones that re-run a script as a subprocess or rewrite a
    YAML file are unaffected. The fixture is built for exactly the collision
    shape: same size, same second.

    MUT:load-via-pyccache — go back to the import machinery and this goes red:
    the second load returns the first text.
    """
    with tempfile.TemporaryDirectory() as tmp:
        fixture = Path(tmp) / "fixture_module.py"
        first = 'MARKER = "aaaa"\n'
        second = 'MARKER = "bbbb"\n'
        assert len(first) == len(second) and first != second, "the fixture must be equal-length"

        fixture.write_text(first, encoding="utf-8")
        before = os.stat(fixture)
        assert load("aris_contract_fixture_a", fixture).MARKER == "aaaa"

        # Same size, same mtime second: exactly the cache-key collision.
        fixture.write_text(second, encoding="utf-8")
        os.utime(fixture, ns=(before.st_atime_ns, before.st_mtime_ns))
        after = os.stat(fixture)
        assert after.st_size == before.st_size and int(after.st_mtime) == int(before.st_mtime), \
            "the fixture no longer collides on the cache key; this test would be vacuous"

        got = load("aris_contract_fixture_b", fixture).MARKER
        assert got == "bbbb", f"load() returned the pre-edit {got!r} from a same-size, same-second edit"


def test_load_matches_the_script_directory() -> None:
    """A loaded script can import its siblings, the way a real run does.

    ``python3 scripts/<name>.py`` puts ``scripts/`` on ``sys.path``; every script
    here relies on that for its flat ``import build_env`` / ``import cli_format``
    / ``import build_layout``. If ``load()`` did not reproduce it, the contract
    suite would be testing a program that cannot run.

    MUT:load-no-syspath — drop the ``sys.path`` insertion in ``load()`` and this
    goes red with ``ModuleNotFoundError``.
    """
    with tempfile.TemporaryDirectory() as tmp:
        tmp_dir = Path(tmp)
        (tmp_dir / "sibling_module.py").write_text("VALUE = 'from-sibling'\n", encoding="utf-8")
        script = tmp_dir / "importer.py"
        script.write_text("import sibling_module\nRESULT = sibling_module.VALUE\n", encoding="utf-8")
        module = load("aris_contract_sibling_import", script)
        assert module.RESULT == "from-sibling", \
            f"the loaded script could not import its sibling: RESULT={module.RESULT!r}"


def test_runner_fails_when_every_lane_is_skipped() -> None:
    """A run in which nothing executed is not a success.

    A machine without the tools skips every lane; reporting success there is the
    same silent green this runner exists to remove.

    MUT:nothing-ran-passes — drop the ``passed == 0`` branch and this goes red
    (rc becomes 0).
    """
    runner = load("aris_contract_run_all_skips", ROOT / "tests" / "run_all.py")

    def all_skipped(name, cmd, timeout=120):
        return "skip", 0.0

    argv = sys.argv
    out = io.StringIO()
    try:
        sys.argv = ["run_all.py"]
        with mock.patch.object(runner, "run_test", all_skipped), \
             contextlib.redirect_stdout(out):
            rc = runner.main()
    finally:
        sys.argv = argv
    text = out.getvalue()
    assert "NOTHING RAN" in text, f"an all-skipped run did not say so: {text[-400:]!r}"
    assert rc != 0, f"an all-skipped run exited {rc}"


def main() -> int:
    if len(sys.argv) == 2 and sys.argv[1] == "--check":
        test_workflow_artifact_path_matches_the_module()
        print(f"ok  workflow artifact path == {LAYOUT.name} contract")
        return 0
    for test in (
        test_builder_stages_where_the_assembler_reads,
        test_flasher_resolves_the_assembled_image,
        test_qemu_boots_the_assembled_image,
        test_browser_stages_into_the_assembled_rootfs,
        test_uboot_standalone_entry_writes_into_the_board_dir,
        test_build_forwards_the_uboot_dir_to_the_child,
        test_exactly_one_rejects_empty_and_multiple,
        test_load_reads_the_source_on_disk,
        test_load_matches_the_script_directory,
        test_runner_fails_when_every_lane_is_skipped,
        test_contract_run_leaves_no_artifacts,
        test_entry_rejects_an_empty_output_dir,
        test_entry_rejects_a_blank_configs_dir,
        test_board_output_dir_rejects_an_unvalidated_board,
        test_layout_selfcheck_is_a_raise,
        test_docker_branch_creates_its_own_destination,
        test_dry_run_has_no_environment_channel,
        test_dry_run_stages_nothing_from_prebuilt,
        test_workflow_fails_when_the_artifact_is_missing,
        test_workflow_never_interpolates_into_a_shell,
        test_workflow_validator_reports_rather_than_crashing,
        test_board_name_rejects_escapes,
        test_board_output_dir_is_absolute_below_its_root,
        test_entry_points_reject_an_invalid_board,
        test_build_fails_when_the_assembler_fails,
        test_build_fails_when_aris_core_fails,
        test_prebuilt_needs_both_artifacts,
        test_qemu_desktop_reads_the_assembled_directory,
        test_qemu_ignition_finds_the_staged_kernel,
        test_dry_run_succeeds_and_creates_nothing,
        test_uuid_str_to_bytes_matches_bytes_le,
        test_real_entry_writes_the_gpt_table,
        test_runner_skips_a_missing_command,
        test_runner_selftest_pins_its_assertion_count,
        test_quick_lane_count_is_pinned,
    ):
        test()
        print(f"ok  {test.__name__}")
    # The workflow half is the one the ``--check`` re-run observes, and it is
    # the only one that reads the module from disk instead of through the
    # already-imported objects: run it through the same entry point here.
    check_contract()
    return 0


def check_contract() -> None:
    """Fail if the workflow's artifact path differs from the module on disk."""
    test_workflow_artifact_path_matches_the_module()


if __name__ == "__main__":
    sys.exit(main())
