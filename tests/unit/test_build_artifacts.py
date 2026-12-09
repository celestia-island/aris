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
    and test_assembler_reads_the_builder_s_staging_tree goes red (the planted
    rootfs is not found: "Rootfs not found", exit 1).
MUT:flasher-name-drift — point ``flash_sd.py`` back at ``*/image.img`` and
    test_flasher_resolves_the_assembled_image goes red.
MUT:flasher-oldest-wins — reverse the mtime sort (``images[-1:]`` →
    ``images[:1]``, same length) in ``find_latest_image`` and
    the same test goes red on the board-less branch.
MUT:qemu-image-name-drift — point ``qemu_test.py`` back at
    ``output_dir / "image.img"`` and test_qemu_boots_the_assembled_image goes
    red.
MUT:browser-dir-drift — point ``build_browser.py`` back at
    ``PROJECT_ROOT / "output" / board`` and
    test_browser_stages_into_the_assembled_rootfs goes red.
MUT:workflow-path-drift — put ``output/…`` back into the workflow and
    test_workflow_artifact_path_matches_the_module goes red.
MUT:layout-dir-drift — change ``OUTPUT_DIRNAME`` in the layout module alone and
    the same workflow test goes red, because the re-check reads the edited
    module from disk instead of the copy imported at start-up.
"""

import importlib.util
import sys
import tempfile
import types
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent.parent
UTILS = ROOT / "scripts" / "utils"
LAYOUT = UTILS / "build_layout.py"
WORKFLOW = ROOT / ".github" / "workflows" / "build-image.yml"
BOARD = "contract-board"
BOARD_TOKEN = "${{ inputs.board }}"


def load(name: str, path: Path):
    """Load one repository script under a private name.

    Private names on purpose: a module imported under its plain name stays in
    ``sys.modules``, and Python's bytecode cache is keyed by (mtime in seconds,
    size), so an edit and a restore inside the same second keep serving the old
    module. Distinct names per call make every load a fresh execution.
    """
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


class FakeTools:
    """Records every subprocess argv; creates exactly the files a real tool would."""

    def __init__(self):
        self.calls = []

    def __call__(self, cmd, **kwargs):
        argv = [str(part) for part in cmd]
        self.calls.append(argv)
        program = Path(argv[0]).name if argv else ""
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


def run_builder(project: Path) -> "tuple[int, FakeTools]":
    module = load("aris_contract_build", ROOT / "scripts" / "build.py")
    tools = FakeTools()
    with mock.patch.object(module, "PROJECT_ROOT", project), \
         mock.patch.object(module, "FIRMWARE_DIR", project / "firmware"), \
         mock.patch.object(module.build_env, "wsl_main_guard", lambda: False), \
         mock.patch.object(module.subprocess, "run", tools), \
         mock.patch.object(sys, "argv", ["build.py", BOARD]), \
         mock.patch.object(module, "build_aris_core", lambda rust_target: True), \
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
        assert len(asm) == 1, f"build.py invoked the assembler {len(asm)} times: {asm}"
        assert asm[0][-1] == BOARD, \
            f"the assembler was called as {asm[0]!r}, expected the board as its last argument"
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
        assert staged and staged[-1][-1] == str(image), \
            f"the card image was truncated at {staged[-1][-1] if staged else None}, expected {image}"


def run_flasher(project: Path, args: list[str]) -> "tuple[int, list[list[str]]]":
    """Run ``flash_sd.py``'s image lookup with ``dd`` / ``sudo`` recorded."""
    module = load("aris_contract_flash_sd", ROOT / "scripts" / "flash_sd.py")
    calls: list[list[str]] = []
    with mock.patch.object(module, "PROJECT_ROOT", project), \
         mock.patch.object(module.os.path, "exists", lambda path: str(path).startswith(str(project))), \
         mock.patch.object(module.subprocess, "run", FakeTools.__call__.__get__(
             (lambda: None, calls))) as unused, \
         mock.patch.object(sys, "argv", ["flash_sd.py", *args]):
        pass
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


def test_flasher_resolves_the_assembled_image() -> None:
    """The flasher dd's exactly the image the assembler wrote.

    ``-b BOARD`` must hit the contracted path, and the board-less search must
    prefer that image over an older one under the older ``image.img`` name.
    MUT:flasher-name-drift — restore the ``*/image.img`` glob and this goes red
    ("-b BOARD did not reach dd: flash_sd.py looked outside the contracted
    path": the candidate does not exist, so nothing is flashed).
    MUT:flasher-oldest-wins — reverse the mtime sort (``images[0]``) and this
    goes red: the board-less branch then dd's the older board's image.
    """
    layout = load("aris_contract_layout_b", LAYOUT)
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp)
        board_dir = layout.board_output_dir(project, BOARD)
        fresh = layout.image_path(project, BOARD)
        fresh.parent.mkdir(parents=True)
        fresh.write_bytes(b"x" * 16)
        # An older image under one of two *contracted* names, plus a stale
        # file under the retired name: the newest contracted image must win,
        # the retired name must never be a candidate.
        older_board, older = "older-board", project / layout.OUTPUT_DIRNAME / "older-board" / layout.IMAGE_NAME
        older.parent.mkdir(parents=True)
        older.write_bytes(b"")
        import os as _os
        _os.utime(older, (1_000_000_000, 1_000_000_000))
        _os.utime(fresh, (1_600_000_000, 1_600_000_000))
        retired = project / layout.OUTPUT_DIRNAME / "retired-board" / "image.img"
        retired.parent.mkdir(parents=True)
        retired.write_bytes(b"")
        _os.utime(retired, (1_900_000_000, 1_900_000_000))

        rc, dd = run_flasher(project, ["-b", BOARD, str(project)])
        assert dd, "-b BOARD did not reach dd: flash_sd.py looked outside the contracted path"
        assert f"if={fresh}" in dd[0], f"-b BOARD flashed {dd[0]}, expected if={fresh}"

        rc, dd = run_flasher(project, [str(project)])
        assert dd, "the board-less flasher found no image although the assembled one exists"
        assert f"if={fresh}" in dd[0], \
            (f"the board-less flasher picked {dd[0]}, expected the newest contracted image {fresh} "
             f"(newer mtime) over {older_board}'s {older} and the retired {retired}")


def run_qemu(project: Path) -> "tuple[int, list[list[str]]]":
    """Run ``qemu_test.py``'s ``main`` far enough to see what it boots.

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
        assert qemu, f"qemu_test.py never reached QEMU (rc={rc}); it resolved {layout.image_path(project, BOARD)}"
        drives = [part for part in qemu[0] if part.startswith("file=")]
        assert drives, f"the QEMU argv carries no -drive file=: {qemu[0]}"
        drives = [drives[0].split(",")[0][len("file="):]]
        assert drives == [str(layout.image_path(project, BOARD))], \
            f"qemu_test.py boots {drives}, the assembler writes {[str(layout.image_path(project, BOARD))]}"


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
