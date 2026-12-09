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
#: report a false positive after any real build.
ARTIFACT_RESIDUE = ("target/output", "uboot-src")

#: The residue set itself is pinned outside the tuple that the check reads, so
#: dropping a member reddens the selftest instead of silently narrowing it.
EXPECTED_ARTIFACT_RESIDUE = ("target/output", "uboot-src")

#: Number of assertions ``selftest()`` must run; a silently skipped check would
#: otherwise print a smaller number and still exit 0 (same idea as
#: ``EXPECTED_SELFTEST_ASSERTIONS`` in ``scripts/check_capabilities.py``).
#: one set-equality check, two per planted path (reported, then clean),
#: and one final clean re-check.
#: one set-equality check, two per planted path (reported, then clean),
#: plus the final clean-tree check.
EXPECTED_RESIDUE_SELFTEST_ASSERTIONS = 1 + 2 * len(EXPECTED_ARTIFACT_RESIDUE) + 2

#: Lanes a ``--quick`` run must execute. A lane that quietly joins the skip list
#: would otherwise only show up as a smaller total.
EXPECTED_QUICK_LANES = 15


def find_residue_paths():
    """The residue paths the post-condition is built from.

    Read by both :func:`find_residue` and :func:`residue_selftest`, so the
    selftest compares against what the post-condition really walks, not
    against ``root`` taken from the environment.
    """
    return tuple(ARTIFACT_RESIDUE)


def find_residue(root=None):
    """Paths under ``root`` present from any path in :data:`ARTIFACT_RESIDUE`."""
    root = root or ARIS_ROOT
    return [os.path.join(root, rel) for rel in find_residue_paths()
            if os.path.exists(os.path.join(root, rel))]


def report_residue(root=None):
    """Report the residue; True when the tree is clean.

    This is a **post-condition of the runner**, outside the test files: a check
    that proves itself from inside one body cannot be protected from the same
    edit that weakens it.
    """
    residue = find_residue(root)
    for path in residue:
        print(f"  RESIDUE: {path}")
    if residue:
        print(f"  test run left {len(residue)} build artifact path(s) behind")
        return False
    return True


def residue_selftest() -> int:
    """Prove :func:`report_residue` can fail — it is the inverse verdict.

    It plants every path in :data:`EXPECTED_ARTIFACT_RESIDUE` (the pinned copy,
    not the tuple the check reads, so removing a member from the check is caught
    here) and requires each one to be reported. Clean-up then re-checks the
    clean direction.
    """
    import tempfile

    ran = 0
    expected = EXPECTED_ARTIFACT_RESIDUE
    # Compare what the check *actually reads*, through the same helper the
    # post-condition uses: editing ARTIFACT_RESIDUE alone must be caught here.
    ran += 1
    if tuple(find_residue_paths()) != tuple(expected):
        print(f"  [!!] residue set is {find_residue_paths()!r}, expected {expected!r}")
        return 1
    with tempfile.TemporaryDirectory() as tmp:
        for rel in expected:
            planted = os.path.join(tmp, rel)
            os.makedirs(planted)
            ran += 1
            if report_residue(tmp):
                print(f"  [!!] planted residue {rel!r} was not reported")
                return 1
            ran += 1
            os.rmdir(planted)
    ran += 1
    if not report_residue(tmp):
        print("  [!!] a clean tree was reported as dirty")
        return 1
    ran += 1
    if ran != EXPECTED_RESIDUE_SELFTEST_ASSERTIONS:
        print(f"SELFTEST FAIL: expected {EXPECTED_RESIDUE_SELFTEST_ASSERTIONS} "
              f"assertions, ran {ran}")
        return 1
    print(f"selftest ok ({ran} assertions)")
    return 0


def run_test(name, cmd, timeout=120):
    """Run a test and return ``(status, duration)``.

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

    # Post-condition: the run must not have left build artifacts in the tree.
    results.append(("No build artifacts left behind",
        ("pass" if report_residue() else "fail", 0.0)))
    if args.quick and len(results) != EXPECTED_QUICK_LANES:
        print(f"  [!!] --quick ran {len(results)} lanes, expected {EXPECTED_QUICK_LANES}")
        results.append(("--quick lane count",
                        ("pass" if len(results) == EXPECTED_QUICK_LANES else "fail", 0.0)))

    passed = skipped = 0
    failed = 0
    for name, (status, duration) in results:
        if status is True:
            status = "pass"
        elif status is False:
            status = "fail"
        label = {"pass": "PASS", "fail": "FAIL", "skip": "SKIP"}[status]
        if status == "pass":
            passed += 1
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
        return 0
    print("  ALL PASSED")
    return 0


if __name__ == "__main__":
    sys.exit(main())
