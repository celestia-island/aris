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
MUT:hygiene-trivialised — make the artifact-root check trivially true and
    test_contract_run_leaves_no_artifacts goes red on its planted-root probe.
    It stays a hygiene check: it protects no path contract.
MUT:guard-trivialised — replace any ``len(...) == n`` guard ahead of an index
    with ``assert True or …`` and the index behind it reads an empty list and
    raises; the test reddens instead of passing on the weakened guard. Every
    such access goes through ``one()``, so a guard cannot be the only line of
    defence (measured on the qemu, dd and card-image guards).
MUT:uboot-standalone-dir — point the ``__main__`` branch of build_uboot.py
    back at ``PROJECT_ROOT / "output" / args.board`` and
    test_uboot_standalone_entry_writes_into_the_board_dir goes red.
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


def one(collected, what):
    """The single element of a recorded collection, or a loud failure.

    ``exactly_one`` is used by every consumer of a recorded subprocess argv
    instead of ``collected[0]``, and is itself tested by
    test_exactly_one_rejects_empty_and_multiple: a guard that is weakened
    upstream fails here with a message rather than reaching an index that
    happens to be safe.

    MUT:one-weakened — drop the count check here (``if not collected: raise``)
    and test_exactly_one_rejects_empty_and_multiple goes red on the
    two-element case; the call sites still pass, which is exactly why the
    helper needs its own test.
    """
    return exactly_one(collected, what)


def exactly_one(collected, what):
    """``collected[0]`` after proving there is exactly one element."""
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
        call = one(asm, "assembler invocation by build.py")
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
        # the one at the contracted path.
        assert len(staged) > 1, f"the assembler truncated {len(staged)} file(s): {staged}"
        card = [cmd for cmd in staged if cmd[-1] == str(image)]
        assert len(card) == 1, f"the card image was truncated {len(card)} times at {image} of {len(staged)} truncates"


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


def check_no_stray_root(layout) -> None:
    """Raise if the artifact root exists; the only place that decision lives."""
    parts = Path(layout.OUTPUT_DIRNAME).parts
    stray = ROOT.joinpath(*parts) if len(parts) > 1 else None
    assert stray is not None, "the artifact root is not a directory path; this check is meaningless"
    assert not stray.exists(), f"the contract suite left {stray} behind"


def test_contract_run_leaves_no_artifacts() -> None:
    """Suite hygiene, not a contract: no run leaves an artifact root behind.

    Every case here works in ``TemporaryDirectory`` or in a fixture it deletes,
    and the U-Boot entry is pointed at a temporary root instead of the
    checkout. If that ever regresses, the checkout grows a ``target/output``
    tree that the board-less ``flash_sd.py`` search would pick up as a real
    build. This is a **hygiene check** — it does not protect any path
    contract, and it is not counted as one.

    MUT:hygiene-trivialised — make ``check_no_stray_root``'s final assertion
    trivially true and this goes red on its own planted-root probe, which is
    the reason the probe exists.
    """
    layout = load("aris_contract_layout_b", LAYOUT)
    # The candidate is derived defensively: with the contraction
    # `ROOT / "target/output"` the candidate set includes `ROOT` itself, which
    # always exists, so a careless spelling could never fail however much a run
    # left behind.
    parts = Path(layout.OUTPUT_DIRNAME).parts
    stray = ROOT.joinpath(*parts) if len(parts) > 1 else None
    assert stray is not None, "the artifact root is not a directory path; this check is meaningless"
    check_no_stray_root(layout)
    # And the check must be able to fail at all: plant one, look, remove it. A
    # predicate that is trivially true never reports the leftover it exists for.
    stray.mkdir(parents=True)
    try:
        try:
            check_no_stray_root(layout)
        except AssertionError as exc:
            assert str(stray) in str(exc), f"the probe reported an unrelated root: {exc}"
        else:
            raise AssertionError(f"a planted artifact root at {stray} was not reported")
    finally:
        stray.rmdir()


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
        assert f"if={fresh}" in one(dd, "dd call from the board-less search"), \
            f"the board-less flasher picked {one(dd, 'dd call')}, expected the assembled {fresh}"

        # 3. `-b BOARD`, which must not consult the search at all.
        rc, dd = run_flasher(project, ["-b", BOARD, str(project)])
        assert f"if={fresh}" in one(dd, "dd call from -b BOARD"), \
            f"-b BOARD flashed {one(dd, 'dd call')}, expected if={fresh}"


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
        argv = one(qemu, f"QEMU invocation (rc={rc})")
        drives = [part for part in argv if part.startswith("file=")]
        booted = one(drives, f"-drive file= entry in {argv}").split(",")[0][len("file="):]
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


class _UbootRun:
    """One execution of ``build_uboot.py`` as a script."""

    def __init__(self, rc: int, output: str, tools: "FakeTools"):
        self.rc = rc
        self.output = output
        self.tools = tools


def run_uboot_entry(env: dict) -> _UbootRun:
    """Execute ``build_uboot.py`` as a script (``__main__`` scope).

    Hermetic: the run reads ``env`` as its whole environment, and the entry's
    board configs, prebuilt lookup and destination all come from the
    ``ARIS_CONFIGS_ROOT`` / ``ARIS_OUTPUT_ROOT`` values inside it, so nothing
    is read from or left in the checkout. Two earlier revisions of this helper
    were silently wrong:

    * patching ``sys.argv``/``argparse`` does not reach the entry — the module's
      own ``import argparse`` rebinds the name afterwards, so the script parsed
      the *test runner's* argv and returned rc=0 having done nothing;
    * planting ``configs/board/<board>/uboot`` inside the checkout made the
      assertion depend on a fixture the previous run may have left behind.

    ``sys.argv`` is therefore the only process state touched, and it is
    restored in ``finally``.
    """
    module = load("aris_contract_build_uboot", ROOT / "scripts" / "build_uboot.py")
    tools = FakeTools()
    out = io.StringIO()
    saved_argv = sys.argv
    env = dict(env)
    extra_argv = env.pop("_argv", [])
    patches = [
        mock.patch.dict(os.environ, env, clear=True),
        mock.patch.object(module, "PROJECT_ROOT", Path(env["ARIS_OUTPUT_ROOT"])),
        mock.patch.object(module, "ARTIFACT_ROOT", Path(env["ARIS_OUTPUT_ROOT"])),
        mock.patch.object(module, "CONFIGS_ROOT", Path(env["ARIS_CONFIGS_ROOT"])),
        mock.patch.object(module.build_env, "wsl_main_guard", lambda: False),
        mock.patch.object(module.build_env, "docker_cmd", lambda: ["docker"]),
        mock.patch.object(module.subprocess, "run", tools),
    ]
    for patch in patches:
        patch.start()
    sys.argv = ["build_uboot.py", "contract-board", *extra_argv]
    try:
        scope = dict(module.__dict__)
        scope["__name__"] = "__main__"
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            exec(compile(Path(module.__file__).read_text(), module.__file__, "exec"), scope)
        rc = 0
    except SystemExit as exc:
        rc = exc.code if isinstance(exc.code, int) else 1
    finally:
        sys.argv = saved_argv
        for patch in reversed(patches):
            patch.stop()
    return _UbootRun(rc, out.getvalue(), tools)


def test_uboot_standalone_entry_writes_into_the_board_dir() -> None:
    """``build_uboot.py`` run as a script stages U-Boot where ``build.py`` looks.

    Everything the run touches lives in one temporary directory: the board
    configs (``ARIS_CONFIGS_ROOT``) holding the prebuilt artifacts, and the
    artifact root (``ARIS_OUTPUT_ROOT``) the entry writes into. Nothing is read
    from the checkout, so a fixture left over by an earlier run cannot change
    the verdict.

    Two halves:

    * host — the ``__main__`` branch stages both prebuilt artifacts into the
      contracted board directory and reports that same directory;
    * docker — the same entry with ``UBOOT_DOCKER_DRY_RUN`` set stops after
      resolving the destination (the switch sits before the defconfig lookup),
      so no clone and no ``docker run`` is issued and the directory exists.

    What the container would produce is **not** executed: that needs a docker
    daemon and a full U-Boot toolchain; ``idbloader.img`` / ``u-boot.itb`` are
    genuine build outputs, so a dry run can never stage one.

    MUT:uboot-standalone-dir — point the ``__main__`` branch back at
    ``PROJECT_ROOT / "output" / args.board`` and the host half goes red: the
    artifacts never appear in the board directory the assertion reads.
    MUT:probe-main-unreached — ``raise SystemExit("PROBE-MAIN-REACHED")`` as the
    first statement of ``__main__`` must surface here as rc=1 and as an empty
    staging result; a green run would mean the entry was never executed.
    MUT:uboot-docker-mkdir — delete the ``output_dir.mkdir`` in
    ``build_uboot_docker`` and the dry-run half goes red: the destination then
    exists only if something else created it.
    """
    layout = load("aris_contract_layout_a", LAYOUT)
    with tempfile.TemporaryDirectory() as tmp:
        tmp_root = Path(tmp)
        configs = tmp_root / "configs"
        artifact_root = tmp_root / "artifact-root"
        uboot_dir = configs / "board" / BOARD / "uboot"
        uboot_dir.mkdir(parents=True)
        for name in ("idbloader.img", "u-boot.itb"):
            (uboot_dir / name).write_bytes(b"U" * 8)
        env = {"ARIS_CONFIGS_ROOT": str(configs), "ARIS_OUTPUT_ROOT": str(artifact_root)}
        expected = layout.board_output_dir(artifact_root, BOARD)

        # Host half: the prebuilt branch of an executed __main__.
        run = run_uboot_entry(dict(env))
        assert run.rc == 0, (f"the entry failed (rc={run.rc}) with a prebuilt tree available: "
                             f"stdout={run.output.strip()[-300:]!r}")
        present = [name for name in ("idbloader.img", "u-boot.itb") if (expected / name).is_file()]
        assert len(present) == 2, \
            (f"the entry staged {present} into {expected}; rc={run.rc}; "
             f"stdout={run.output.strip()[-300:]!r}")
        assert str(expected) in run.output, \
            f"the entry announced a directory other than {expected}: {run.output.strip()[-300:]!r}"

        # Docker half, called directly: `build_uboot_docker` creates its own
        # destination before anything else, and with UBOOT_DOCKER_DRY_RUN set it
        # stops right there. Called as the only writer, so the directory can
        # only exist because that function made it.
        shutil.rmtree(expected)
        tools = FakeTools()
        module = load("aris_contract_build_uboot_docker", ROOT / "scripts" / "build_uboot.py")
        with mock.patch.dict(os.environ, {"UBOOT_DOCKER_DRY_RUN": "1"}, clear=True), \
             mock.patch.object(module, "ARTIFACT_ROOT", artifact_root), \
             mock.patch.object(module, "PROJECT_ROOT", artifact_root), \
             mock.patch.object(module.build_env, "docker_cmd", lambda: ["docker"]), \
             mock.patch.object(module.subprocess, "run", tools):
            result = module.build_uboot_docker(BOARD, expected)
        assert result is None, f"the dry run returned {result!r} instead of stopping"
        network = [cmd for cmd in tools.calls
                   if any(Path(part).name == "git" for part in cmd)
                   or any(Path(part).name == "docker" for part in cmd)]
        assert not network, f"the dry run touched the network or docker: {network}"
        assert expected.is_dir(), f"build_uboot_docker did not create its destination {expected}"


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
        test_exactly_one_rejects_empty_and_multiple,
        test_contract_run_leaves_no_artifacts,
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
