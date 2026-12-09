#!/usr/bin/env python3
"""
Unified test runner for the aris USB gadget subsystem.

Runs all tests in sequence and reports results.

Usage:
    python3 tests/run_all.py          # Run all tests
    python3 tests/run_all.py --quick      # Quick mode (skip QEMU and image build)
"""

import argparse
import os
import subprocess
import sys
import time

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
ARIS_ROOT = os.path.join(SCRIPT_DIR, "..")

#: Paths that must not survive a test run of this repository.
#:
#: * `target/output` — a leftover `target/output/<board>/sdcard.img` is what
#:   the board-less `scripts/flash_sd.py` search would pick up as a real build.
#: * `uboot-src` — the mainline U-Boot checkout `scripts/build_uboot.py` clones
#:   (~2 GB, and not ignored by `.gitignore`, so it also shows up as untracked).
#:
#: `output/` is deliberately **not** listed: it is the legitimate destination of
#: `just build-installer-image` (`output/installer.img`), so listing it would
#: report a false positive after any real build. That also means this check
#: says nothing about `output/`: its verdict is about board images, which is
#: what the lane is named after.
ARTIFACT_RESIDUE = ("target/output", "uboot-src")

#: The residue set as the selftest expects it, written out **separately** from
#: :data:`ARTIFACT_RESIDUE` so that removing a member from the one the
#: post-condition reads is caught instead of quietly narrowing the check. Same
#: idea as ``EXPECTED_SELFTEST_ASSERTIONS`` in ``scripts/check_capabilities.py``.
#:
#: The protection is **by value**, not by object identity: CPython interns equal
#: constant tuples, so the two names are in fact the same object at run time
#: (``ARTIFACT_RESIDUE is EXPECTED_ARTIFACT_RESIDUE`` is True). That is fine —
#: the check that catches an edit is the set-equality assertion in the selftest
#: plus the pinned assertion count, both of which fail on either edit.
#:
#: MUT:residue-set-narrowed — drop a member from ARTIFACT_RESIDUE and the
#: selftest's set-equality check reports "residue set is […], pinned […]".
EXPECTED_ARTIFACT_RESIDUE = ("target/output", "uboot-src")

#: Number of assertions :func:`residue_selftest` must run, pinned outside it.
#: One set-equality check, one per planted path (each must be reported), and one
#: final clean-tree check — ``1 + len(EXPECTED_ARTIFACT_RESIDUE) + 1``.
#: Written as a literal on purpose: deriving it from the residue tuple would let
#: a deleted ``ran += 1`` follow the tuple it is supposed to disagree with.
#: MUT:selftest-count-derived — derive this count instead of pinning it and the
#: count check stops disagreeing with the run.
EXPECTED_RESIDUE_SELFTEST_ASSERTIONS = 4

#: Lanes a ``--quick`` run must execute. A lane that quietly joins the skip list
#: would otherwise only show up as a smaller total.
EXPECTED_QUICK_LANES = 15


def find_residue_paths():
    """The residue paths the post-condition is built from."""
    return tuple(ARTIFACT_RESIDUE)


def find_residue(root=None):
    """Paths under ``root`` present from any path in :data:`ARTIFACT_RESIDUE`."""
    root = root or ARIS_ROOT
    return [os.path.join(root, rel) for rel in find_residue_paths()
            if os.path.exists(os.path.join(root, rel))]


def report_residue(root=None):
    """Post-condition: report the residue; True when the tree is clean.

    This is a **post-condition of the runner**, outside the test files: a check
    that proves itself from inside one body cannot be protected from the same
    edit that weakens it. Its inverse is :func:`residue_selftest`, which runs on
    a planted tree on a different code path.
    """
    residue = find_residue(root)
    for path in residue:
        print(f"  RESIDUE: {path}")
    if residue:
        print(f"  test run left {len(residue)} build artifact path(s) behind")
        return False
    return True


def selftest_set_is_pinned() -> int:
    """Assertion 1: the set the post-condition reads is the pinned one.

    A set-equality check, not a tuple-order check: order is not a fact anyone
    relies on. Returns 1 on failure, 0 when it holds.
    """
    got = set(find_residue_paths())
    if got != set(EXPECTED_ARTIFACT_RESIDUE):
        print(f"  [!!] residue set is {sorted(got)!r}, pinned {sorted(EXPECTED_ARTIFACT_RESIDUE)!r}")
        return 1
    return 0


def selftest_reports_a_planted_path(tmp):
    """Assertion 2: every planted path is reported (the "dirty" direction).

    This is the inverse verdict of :func:`report_residue` and it is why the
    post-condition cannot be trivialised: making the post-condition return True
    unconditionally makes *this* fail.

    Returns ``(failed, assertions)`` — kept apart on purpose, because a single
    int cannot say both "how many ran" and "did any fail" without the caller
    reading a non-zero count as a failure.
    """
    assertions = 0
    for rel in EXPECTED_ARTIFACT_RESIDUE:
        planted = os.path.join(tmp, rel)
        os.makedirs(planted, exist_ok=True)
        assertions += 1
        if report_residue(tmp):
            print(f"  [!!] planted residue {rel!r} was not reported")
            return True, assertions
        os.rmdir(planted)
    return False, assertions


def selftest_reports_a_clean_tree(tmp) -> int:
    """Assertion 3: a clean tree is reported clean (the "clean" direction).

    The opposite failure to the one above: making the post-condition reject
    everything must not pass as "the check works".
    """
    if not report_residue(tmp):
        print("  [!!] a clean tree was reported as dirty")
        return 1
    return 0


def residue_selftest() -> int:
    """Prove :func:`report_residue` can fail — and can pass — on known inputs.

    MUT:postcondition-trivialised / MUT:postcondition-always-fails — one
    trivialises the post-condition in each direction; see the block below.
    Three assertions with **opposite** failure directions, each its own
    function, so neither "always True" nor "always False" survives both. The
    planted paths come from :data:`EXPECTED_ARTIFACT_RESIDUE` (the pinned copy),
    not from the tuple the post-condition reads.

    MUT:postcondition-trivialised — make :func:`report_residue` return True
    unconditionally and the "planted residue … was not reported" assertion fires.
    MUT:postcondition-always-fails — make it return False unconditionally and the
    clean-tree assertion fires instead; the two directions are why one trivial
    edit cannot satisfy both.
    """
    import tempfile

    ran = 0
    ran += 1
    if selftest_set_is_pinned():
        return 1
    with tempfile.TemporaryDirectory() as tmp:
        failed, assertions = selftest_reports_a_planted_path(tmp)
        ran += assertions
        if failed:
            return 1
        ran += 1
        if selftest_reports_a_clean_tree(tmp):
            return 1
    if ran != EXPECTED_RESIDUE_SELFTEST_ASSERTIONS:
        print(f"SELFTEST FAIL: expected {EXPECTED_RESIDUE_SELFTEST_ASSERTIONS} "
              f"assertions, ran {ran}")
        return 1
    print(f"selftest ok ({ran} assertions)")
    return 0


def run_test(name, cmd, timeout=120):
    """Run a test and return ``(status, duration)``.

    MUT:missing-command-passes — return ``"pass"`` from the
    ``FileNotFoundError`` branch instead and the lane is counted as a pass.
    ``status`` is ``"pass"``, ``"fail"`` or ``"skip"``. A missing command is a
    **skip**, never a pass: python3 or cargo absent from PATH would otherwise
    turn every lane green without anything running (#36).
    """
    print(f"\n{'─' * 60}")
    print(f"  {name}")
    print(f"{'─' * 60}")

    start = time.time()
    try:
        r = subprocess.run(
            cmd, capture_output=True, text=True, timeout=timeout,
            cwd=ARIS_ROOT,
        )
        duration = time.time() - start
        output = r.stdout + r.stderr
        passed = r.returncode == 0

        # Print the test output
        for line in output.strip().split("\n"):
            print(f"  {line}")

        return ("pass" if passed else "fail"), duration
    except subprocess.TimeoutExpired:
        duration = time.time() - start
        print(f"  TIMEOUT after {timeout}s")
        return "fail", duration
    except FileNotFoundError as e:
        duration = time.time() - start
        print(f"  SKIP: {e}")
        return "skip", duration


def main():
    if "--selftest" in sys.argv[1:]:
        return residue_selftest()

    parser = argparse.ArgumentParser()
    parser.add_argument("--quick", action="store_true", help="Skip slow tests (image build, QEMU)")
    args = parser.parse_args()

    print("=" * 60)
    print("  aris USB Gadget Test Suite")
    print("=" * 60)

    results = []

    # ── Runner selftest ────────────────────────────────────
    # The runner's own post-condition (no build artifacts left behind) is
    # checked here on a planted root; without this lane it could be deleted
    # and stay green.
    results.append(("Runner residue selftest",
        run_test("Runner residue selftest",
            [sys.executable, os.path.abspath(__file__), "--selftest"], 30)))

    # ── Capability gate ────────────────────────────────────
    # The engine must not grow vendor-private interfaces or new stubs.
    # The selftest is its own lane because a gate whose own self-check was
    # deleted never turns red here on its own
    # (MUT: self-check-deleted, aris #179 round R3b A9).
    results.append(("Capability gate selftest",
        run_test("Capability gate selftest",
            ["python3", "scripts/check_capabilities.py", "--selftest"], 30)))
    results.append(("Capability gate",
        run_test("Capability gate",
            ["python3", "scripts/check_capabilities.py"], 30)))

    # ── Pre-requisite: Build installer image ────────────
    if not args.quick:
        results.append(("Build installer image",
            run_test("Building installer image...",
                ["bash", os.path.join(SCRIPT_DIR, "unit", "build_image.sh")], 120)))

    # ── Test 1: Image content ────────────────────────────────
    results.append(("Image content validation",
        run_test("Test 1: Image content validation",
            ["python3", os.path.join(SCRIPT_DIR, "unit", "test_image_content.py")], 30)))

    # ── Test 2: Gadget configfs ────────────────────────
    results.append(("Gadget configfs simulation",
        run_test("Test 2: Gadget configfs simulation",
            ["python3", os.path.join(SCRIPT_DIR, "gadget", "test_gadget_configfs.py")], 30)))

    # ── Test 3: OS installer reactions ─────────────────
    results.append(("OS installer reactions",
        run_test("Test 3: OS installer reactions",
            ["python3", os.path.join(SCRIPT_DIR, "installer", "test_os_reactions.py")], 30)))

    # ── Test 4: QEMU integration ───────────────────────────
    if not args.quick:
        results.append(("QEMU integration",
            run_test("Test 4: QEMU integration",
                ["python3", os.path.join(SCRIPT_DIR, "gadget", "test_qemu_gadget.py"), "--smoke"], 60)))

    # ── Test 5: Windows via Wine ────────────────────────────
    results.append(("Windows installer (Wine)",
        run_test("Test 5: Windows installer (Wine)",
            ["python3", os.path.join(SCRIPT_DIR, "installer", "test_windows_wine.py")], 30)))

    # ── Workspace layout ───────────────────────────────────
    # Structural contract of the engine / firmware split (pure Python).
    results.append(("Workspace layout",
        run_test("Workspace layout",
            ["python3", os.path.join(SCRIPT_DIR, "unit", "test_workspace_layout.py")], 30)))
    # The build scripts' shim over celestia-devtools must keep importing.
    results.append(("Build shim (build_env)",
        run_test("Build shim (build_env)",
            ["python3", os.path.join(SCRIPT_DIR, "unit", "test_build_env.py")], 30)))
    # Where the build chain puts a board's artifacts, told by build.py,
    # build_image.py, flash_sd.py and the CI workflow. Pure Python, no
    # cross-compiler and no toolchain invocation.
    results.append(("Build artifact contract",
        run_test("Build artifact contract",
            ["python3", os.path.join(SCRIPT_DIR, "unit", "test_build_artifacts.py")], 30)))

    # ── Rust tests ────────────────────────────────────────────
    results.append(("Rust unit tests",
        run_test("Rust unit tests",
            ["cargo", "test", "--workspace"], 120)))
    # The firmware line is a second Cargo workspace; cover it too.
    results.append(("Firmware Rust unit tests",
        run_test("Firmware Rust unit tests",
            ["cargo", "test", "--locked", "--workspace", "--manifest-path", "firmware/Cargo.toml"], 120)))

    # ── Clippy ────────────────────────────────────────────
    results.append(("Clippy lint",
        run_test("Clippy",
            ["cargo", "clippy", "--workspace", "--all-targets", "--", "-D", "warnings"], 60)))
    results.append(("Firmware clippy lint",
        run_test("Firmware clippy",
            ["cargo", "clippy", "--locked", "--workspace", "--manifest-path", "firmware/Cargo.toml", "--", "-D", "warnings"], 60)))

    # ── Summary ────────────────────────────────────────────
    print()
    print("=" * 60)
    print("  Summary")
    print("=" * 60)

    # Post-condition: the run must not have left a **board-level** artifact
    # behind. Named for what it measures: the set is `target/output` and
    # `uboot-src` only. `output/installer.img` is deliberately outside it — it
    # is the legitimate destination of `just build-installer-image` and is
    # gitignored, so a check that flagged it would redden every real build and
    # teach people to ignore this lane.
    results.append(("No board-image artifacts left behind",
        ("pass" if report_residue() else "fail", 0.0)))
    if args.quick:
        # ``lanes`` is the number of lanes this run executed, counted on the
        # list as it stands now; the result below is appended *after* the
        # measurement. The earlier version appended its own failing entry and
        # then compared, so a lane that quietly joined the skip list only ever
        # changed the count it was being compared against.
        lanes = len(results)
        results.append((f"--quick lane count ({lanes}/{EXPECTED_QUICK_LANES})",
                        ("pass" if lanes == EXPECTED_QUICK_LANES else "fail", 0.0)))
        if lanes != EXPECTED_QUICK_LANES:
            print(f"  [!!] --quick ran {lanes} lanes, expected {EXPECTED_QUICK_LANES}")

    passed = skipped = 0
    failed = 0
    lanes_passed = 0  # passes that came from a real lane, not the bookkeeping entries
    for name, (status, duration) in results:
        if status is True:
            status = "pass"
        elif status is False:
            status = "fail"
        label = {"pass": "PASS", "fail": "FAIL", "skip": "SKIP"}[status]
        if status == "pass":
            passed += 1
            if not name.startswith(("No board-image artifacts left behind",
                                    "--quick lane count")):
                lanes_passed += 1
        elif status == "skip":
            skipped += 1
        else:
            failed += 1
        print(f"  [{label}] {name:<40} {duration:.1f}s")

    print()
    total = passed + failed + skipped
    print(f"  {passed}/{total} tests passed" + (f" ({skipped} skipped)" if skipped else ""))
    if failed:
        print(f"  {failed} FAILED")
        return 1
    if skipped:
        print(f"  {skipped} SKIPPED — not counted as passes")
        if lanes_passed == 0:
            # Nothing ran at all: a machine without the tools must not report
            # success. "Every lane skipped" is an environment failure, not a
            # green run.
            print("  NOTHING RAN — every lane was skipped; install the tools")
            return 1
        return 0
    print("  ALL PASSED")
    return 0


if __name__ == "__main__":
    sys.exit(main())
