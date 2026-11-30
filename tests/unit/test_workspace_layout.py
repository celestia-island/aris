#!/usr/bin/env python3
"""Workspace layout checks for the engine / firmware split.

Pure Python (tomllib only, no cargo invocation). Guards the structural
contract of the split:

  1. firmware/ is an independent Cargo workspace listing `core` and `abi`;
  2. the repository-root workspace lists only the engine crates;
  3. neither workspace path-depends on the other (the split is physical);
  4. every `[[bin]]` of aris-render points at an existing source file;
  5. scripts/build.py builds `core` from the firmware workspace.

Exit status is non-zero on the first failed check.
"""

import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
ENGINE_DIR = ROOT
FIRMWARE_DIR = ROOT / "firmware"
DEP_TABLES = ("dependencies", "dev-dependencies", "build-dependencies")


def fail(message: str) -> None:
    print(f"FAIL: {message}")
    sys.exit(1)


def load(path: Path) -> dict:
    if not path.is_file():
        fail(f"missing manifest {path.relative_to(ROOT)}")
    with path.open("rb") as fh:
        return tomllib.load(fh)


def path_deps(member_dir: Path, manifest: dict) -> list[Path]:
    """Resolved `path = ...` dependencies of one package."""
    found = []
    for table in DEP_TABLES:
        for spec in manifest.get(table, {}).values():
            if isinstance(spec, dict) and "path" in spec:
                found.append((member_dir / spec["path"]).resolve())
    return found


def member_dirs(workspace_dir: Path, manifest: dict) -> list[Path]:
    members = manifest.get("workspace", {}).get("members", [])
    if not members:
        fail(f"{workspace_dir.relative_to(ROOT)} declares no workspace members")
    dirs = []
    for member in members:
        # Only literal members are expected here; no globs in this repository.
        if any(ch in member for ch in "*?[]"):
            fail(f"unexpected glob workspace member {member!r}")
        dirs.append(workspace_dir / member)
    return dirs


def check_workspaces() -> None:
    engine = load(ENGINE_DIR / "Cargo.toml")
    firmware = load(FIRMWARE_DIR / "Cargo.toml")

    engine_members = engine["workspace"]["members"]
    if any(m.startswith("firmware") for m in engine_members):
        fail(f"engine workspace still lists a firmware crate: {engine_members}")
    fw_members = firmware["workspace"]["members"]
    if sorted(fw_members) != ["abi", "core"]:
        fail(f"firmware workspace members are {fw_members}, expected ['abi', 'core']")
    if "workspace" not in firmware or "package" not in firmware["workspace"]:
        fail("firmware/Cargo.toml is not a standalone [workspace] manifest")
    if not (FIRMWARE_DIR / "Cargo.lock").is_file():
        fail("firmware/Cargo.lock is missing (the firmware workspace needs its own lockfile)")


def check_isolation() -> None:
    engine = load(ENGINE_DIR / "Cargo.toml")
    firmware = load(FIRMWARE_DIR / "Cargo.toml")
    for member in member_dirs(ENGINE_DIR, engine):
        for dep in path_deps(member, load(member / "Cargo.toml")):
            if dep.is_relative_to(FIRMWARE_DIR):
                fail(f"engine crate {member.name} path-depends on the firmware crate at {dep}")
            if not dep.is_relative_to(ENGINE_DIR):
                fail(f"engine crate {member.name} path-depends outside the workspace: {dep}")
    for member in member_dirs(FIRMWARE_DIR, firmware):
        for dep in path_deps(member, load(member / "Cargo.toml")):
            if dep.is_relative_to(ENGINE_DIR / "packages"):
                fail(f"firmware crate {member.name} path-depends on the engine crate at {dep}")
            if not dep.is_relative_to(FIRMWARE_DIR):
                fail(f"firmware crate {member.name} path-depends outside its workspace: {dep}")


def check_bin_targets() -> None:
    render_dir = ENGINE_DIR / "packages" / "render"
    manifest = load(render_dir / "Cargo.toml")
    bins = manifest.get("bin", [])
    if not bins:
        fail("aris-render declares no [[bin]] targets")
    for bin_target in bins:
        path = render_dir / bin_target["path"]
        if not path.is_file():
            fail(f"[[bin]] {bin_target['name']} points at a missing file: {bin_target['path']}")


def load_source(name: str, path: Path):
    """Execute a module from source and register it, bypassing the bytecode cache.

    The cache is keyed by (mtime in seconds, size). An edit-then-test cycle
    inside the same second with an equal-length change keeps serving the OLD
    bytecode — observed on this very test while mutating ``cwd=FIRMWARE_DIR``
    to ``cwd=PROJECT_ROOT`` (both 12 characters): the restored source was
    correct, the test still saw the mutant.
    """
    import types

    module = types.ModuleType(name)
    module.__file__ = str(path)
    sys.modules[name] = module
    exec(compile(path.read_text(), str(path), "exec"), module.__dict__)
    return module


def check_build_script() -> None:
    script = ROOT / "scripts" / "build.py"
    # build.py does `import build_env`; preload it cache-free as well.
    sys.path.insert(0, str(ROOT / "scripts" / "utils"))
    load_source("build_env", ROOT / "scripts" / "utils" / "build_env.py")
    module = load_source("aris_build_script", script)
    seen: dict = {}

    class _Result:
        returncode = 0

    def fake_run(cmd, **kwargs):
        seen["cmd"] = cmd
        seen["cwd"] = kwargs.get("cwd")
        return _Result()

    module.subprocess.run = fake_run
    if not module.build_aris_core("aarch64-unknown-linux-musl"):
        fail("build_aris_core reported failure although cargo succeeded")
    if seen.get("cwd") != FIRMWARE_DIR:
        fail(f"build_aris_core ran cargo with cwd={seen.get('cwd')}, expected {FIRMWARE_DIR}")
    if seen.get("cmd", [])[:4] != ["cargo", "build", "--package", "core"]:
        fail(f"build_aris_core invoked {seen.get('cmd')}")


def main() -> int:
    checks = [
        ("two independent workspaces", check_workspaces),
        ("no cross-workspace path dependencies", check_isolation),
        ("aris-render bin targets exist", check_bin_targets),
        ("build.py builds core from firmware/", check_build_script),
    ]
    for name, check in checks:
        check()
        print(f"ok  {name}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
