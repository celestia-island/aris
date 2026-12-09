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
import os
import shutil
import subprocess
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


def exactly_one(collected, what):
    """``collected[0]`` after proving there is exactly one element.

    Every recorded-argv access below goes through this; test_exactly_one_
    rejects_empty_and_multiple pins the count check itself, because the call
    sites only ever see one element when the code under test is right.

    MUT:one-weakened — drop the count check (``if not collected: raise``) and
    test_exactly_one_rejects_empty_and_multiple goes red on the two-element
    case while every call site still passes.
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


def run_builder(project: Path, fake=None, core_ok: bool = True) -> "tuple[int, FakeTools]":
    module = load("aris_contract_build", ROOT / "scripts" / "build.py")
    tools = fake or FakeTools()
    with mock.patch.object(module, "PROJECT_ROOT", project), \
         mock.patch.object(module, "FIRMWARE_DIR", project / "firmware"), \
         mock.patch.object(module.build_env, "wsl_main_guard", lambda: False), \
         mock.patch.object(module.subprocess, "run", tools), \
         mock.patch.object(sys, "argv", ["build.py", BOARD]), \
         mock.patch.object(module, "build_aris_core", lambda rust_target: core_ok), \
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

        with mock.patch.dict(os.environ, {"UBOOT_DOCKER_DRY_RUN": "1"}, clear=False):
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
        # build_uboot_docker, which — in a dry run — stops right after creating
        # its destination. Nothing but that function may have created it.
        empty_configs = tmp_root / "no-prebuilt"
        (empty_configs / "board" / BOARD).mkdir(parents=True)
        dry_out = layout.board_output_dir(tmp_root / "artifact-root-2", BOARD)
        with mock.patch.dict(os.environ, {"UBOOT_DOCKER_DRY_RUN": "1"}, clear=False):
            dry = run_entry(["build_uboot.py",
                             "--output-dir", str(dry_out),
                             "--configs-dir", str(empty_configs)], BOARD)
        assert dry_out.is_dir(), (f"the docker branch did not create {dry_out}; "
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
    """A relative root is resolved, and the result never leaves it.

    A relative root would reach ``sudo dd if=<relative>``, whose working
    directory is ``/``.

    MUT:board-output-root-relative — skip ``resolve()`` and this goes red for
    a relative root.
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
            ("build_browser.py", []),
            ("build.py", ["--kernel-source", "linux"]),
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
            # not an unrelated error that also exits non-zero.
            assert done.returncode != 0, f"{script} accepted a board name that escapes the root"
            assert "[ FAIL ] board name" in out, \
                f"{script} did not refuse at its board-name gate: {out}"
            assert "Traceback" not in out, f"{script} crashed instead of refusing: {out}"


def test_qemu_desktop_reads_the_assembled_directory() -> None:
    """``qemu_desktop.py`` looks for the kernel where ``build.py`` wrote it.

    The seventh script to decide this directory; it used to build
    ``<root>/output/<board>`` on its own. Driven through ``main`` as a
    subprocess so the resolution is the real one.

    MUT:qemu-desktop-old-dir — point it back at ``OUTPUT_ROOT / "output" /
    board`` and the kernel lookup misses the planted ``Image``.
    """
    layout = load("aris_contract_layout_f", LAYOUT)
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp)
        board_dir = layout.board_output_dir(project, BOARD)
        board_dir.mkdir(parents=True)
        (board_dir / "Image").write_bytes(b"K" * 4096)
        configs = project / "configs"
        configs.mkdir()
        (configs / f"{BOARD}.toml").write_text('[display]\nengine = "none"\n')
        script = project / "scripts" / "qemu_desktop.py"
        script.parent.mkdir()
        # Same file, run from a throwaway checkout: the sibling utils/ tree is
        # symlinked so the script's own sys.path setup works unchanged.
        (project / "scripts" / "utils").symlink_to(ROOT / "scripts" / "utils")
        script.write_text(
            (ROOT / "scripts" / "qemu_desktop.py").read_text()
            .replace('PROJECT_ROOT = Path(__file__).resolve().parent.parent',
                     f'PROJECT_ROOT = Path({str(project)!r})'))
        done = subprocess.run([sys.executable, str(script), BOARD],
                              capture_output=True, text=True, timeout=120)
        out = done.stdout + done.stderr
        # The run stops at "initramfs not found" on this host, which is only
        # reachable *after* the kernel lookup succeeded; a regressed directory
        # stops earlier with "Linux kernel Image not found at <other path>".
        assert "initramfs not found" in out, \
            f"qemu_desktop did not get past the kernel lookup: {out[-400:]!r}"
        assert "kernel Image not found" not in out, out[-300:]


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

    MUT:core-failure-swallowed — make ``build_aris_core`` return True
    unconditionally and this goes red.
    """
    layout = load("aris_contract_layout_a", LAYOUT)
    with tempfile.TemporaryDirectory() as tmp:
        rc, _ = run_builder(Path(tmp), core_ok=False)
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


def test_entry_exits_nonzero_without_artifacts() -> None:
    """No artifacts to report means a non-zero exit from the entry.

    MUT:entry-success-without-artifacts — replace the final ``sys.exit(1)``
    with a pass and this goes red.
    """
    with tempfile.TemporaryDirectory() as tmp:
        tmp_root = Path(tmp)
        configs = tmp_root / "configs"
        (configs / "board" / BOARD).mkdir(parents=True)
        out = layout_artifact_root(tmp_root) / BOARD
        with mock.patch.dict(os.environ, {"UBOOT_DOCKER_DRY_RUN": "1"}, clear=False):
            done = run_entry(["build_uboot.py", "--output-dir", str(out),
                              "--configs-dir", str(configs)], BOARD)
        assert done.returncode == 1, f"the entry exited {done.returncode} with nothing to report"


def layout_artifact_root(root: Path) -> Path:
    layout = load("aris_contract_layout_e", LAYOUT)
    return root / Path(layout.OUTPUT_DIRNAME)


def test_exactly_one_rejects_empty_and_multiple() -> None:
    """``exactly_one`` fails on an empty collection and on two elements.

    Its call sites only ever see a single element when the code under test is
    correct, so a weakened count check would pass them all. This test pins the
    check itself.

    MUT:one-weakened — drop the count check in ``one`` (or in ``exactly_one``)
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


def test_docker_branch_creates_its_own_destination() -> None:
    """``build_uboot_docker`` makes the destination before it does anything else.

    Called directly with a path that does not exist and the dry-run switch set:
    the directory must be there afterwards, and nothing may reach git or docker.
    The entry's own `mkdir` is not involved, so this is the only exercise of the
    inner one.

    MUT:uboot-docker-mkdir — delete the ``output_dir.mkdir`` inside
    ``build_uboot_docker`` and this goes red.
    """
    module = load("aris_contract_build_uboot_docker", ROOT / "scripts" / "build_uboot.py")
    tools = FakeTools()
    with tempfile.TemporaryDirectory() as tmp:
        tmp_root = Path(tmp)
        target = tmp_root / "artifacts" / BOARD
        assert not target.exists()
        with mock.patch.dict(os.environ, {"UBOOT_DOCKER_DRY_RUN": "1"}, clear=True), \
             mock.patch.dict(module.UBOOT_BOARD_CFG, {BOARD: {"defconfig": "fixture", "arch": "arm64"}}), \
             mock.patch.object(module, "PROJECT_ROOT", tmp_root), \
             mock.patch.object(module.build_env, "docker_cmd", lambda: ["docker"]), \
             mock.patch.object(module.subprocess, "run", tools):
            result = module.build_uboot_docker(BOARD, target)
        assert result is None, f"the dry run returned {result!r} instead of stopping"
        assert target.is_dir(), f"build_uboot_docker did not create {target}"
        network = [cmd for cmd in tools.calls
                   if any(Path(part).name in ("git", "docker") for part in cmd)]
        assert not network, f"the dry run touched the network or docker: {network}"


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
        test_contract_run_leaves_no_artifacts,
        test_entry_rejects_an_empty_output_dir,
        test_docker_branch_creates_its_own_destination,
        test_workflow_fails_when_the_artifact_is_missing,
        test_board_name_rejects_escapes,
        test_board_output_dir_is_absolute_below_its_root,
        test_entry_points_reject_an_invalid_board,
        test_build_fails_when_the_assembler_fails,
        test_build_fails_when_aris_core_fails,
        test_prebuilt_needs_both_artifacts,
        test_qemu_desktop_reads_the_assembled_directory,
        test_entry_exits_nonzero_without_artifacts,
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
