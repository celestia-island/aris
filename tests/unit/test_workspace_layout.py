#!/usr/bin/env python3
"""Workspace layout checks for the engine / firmware split.

Pure Python (tomllib only, no cargo invocation). Guards the structural
contract of the split:

  1. firmware/ is an independent Cargo workspace listing `core` and `abi`,
     and the repository-root workspace lists only engine crates;
  2. neither workspace path-depends on the other — directly or through
     inherited, target-specific or `[patch]` entries (the split is physical);
  3. every `[[bin]]` of aris-render points at a source file inside the crate
     and only requires declared features;
  4. scripts/build.py builds `core` from the firmware workspace.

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


def dependency_tables(manifest: dict) -> list[dict]:
    """Every dependency table of one package: plain and `target.'cfg(…)'.` ones."""
    tables = [manifest.get(table, {}) for table in DEP_TABLES]
    for target in manifest.get("target", {}).values():
        if isinstance(target, dict):
            tables.extend(target.get(table, {}) for table in DEP_TABLES)
    return [table for table in tables if isinstance(table, dict)]


def workspace_deps(manifest: dict) -> dict:
    """`[workspace.dependencies]` of a workspace manifest."""
    return manifest.get("workspace", {}).get("dependencies", {})


def path_deps(member_dir: Path, manifest: dict, workspace_dir: Path, inherited: dict) -> list[Path]:
    """Resolved `path = ...` dependencies of one package.

    Includes specs the package inherits from `[workspace.dependencies]`
    through `x.workspace = true`: cargo resolves those as real edges, so a
    guard that only reads literal `path = …` lines in member manifests lets a
    cross-workspace dependency through (found by a surviving mutant in
    review). Paths in member tables are relative to the member; inherited
    ones are relative to the workspace root.
    """
    found = []
    for table in dependency_tables(manifest):
        for name, spec in table.items():
            if not isinstance(spec, dict):
                continue
            if spec.get("workspace") is True:
                base = workspace_dir
                spec = inherited.get(spec.get("package", name), {})
            else:
                base = member_dir
            if isinstance(spec, dict) and "path" in spec:
                found.append((base / spec["path"]).resolve())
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
    sides = (
        (ENGINE_DIR, engine, FIRMWARE_DIR, "firmware", "engine"),
        (FIRMWARE_DIR, firmware, ENGINE_DIR / "packages", "engine", "firmware"),
    )
    for workspace_dir, manifest, other_dir, other_label, own_label in sides:
        inherited = workspace_deps(manifest)
        # A path entry in `[workspace.dependencies]` is inheritable by every
        # member, so it counts as an edge of the workspace as a whole.
        for name, spec in inherited.items():
            if isinstance(spec, dict) and "path" in spec:
                dep = (workspace_dir / spec["path"]).resolve()
                judge(dep, workspace_dir, other_dir, f"{own_label} workspace dependency {name!r}", other_label)
        # `[patch.<registry>] path = …` overrides a registry crate with a
        # local one: the other way to re-couple two workspaces without a
        # dependency-table entry. With this loop removed the matching
        # cross-workspace patch never fails the test
        # (MUT: patch-loop-reverted, aris #176 rounds B and B2).
        for registry, patches in manifest.get("patch", {}).items():
            # Both cargo spellings: `[[patch.crates-io]]` (array of tables) and
            # the inline `[patch.crates-io] name = { path = … }` (found by a
            # surviving mutant). Git-sourced patches are not examined: they
            # cannot name a local workspace directory cargo would accept.
            if isinstance(patches, list):
                entries = patches
            elif isinstance(patches, dict):
                entries = [dict(spec, name=name) for name, spec in patches.items() if isinstance(spec, dict)]
            else:
                entries = []
            for patch in entries:
                if "path" in patch:
                    dep = (workspace_dir / patch["path"]).resolve()
                    judge(dep, workspace_dir, other_dir, f"{own_label} [patch.{registry}] {patch.get('name', '')}".rstrip(), other_label)
        for member in member_dirs(workspace_dir, manifest):
            for dep in path_deps(member, load(member / "Cargo.toml"), workspace_dir, inherited):
                judge(dep, workspace_dir, other_dir, f"{own_label} crate {member.name}", other_label)


def judge(dep: Path, workspace_dir: Path, other_dir: Path, subject: str, other_label: str) -> None:
    if dep.is_relative_to(other_dir):
        fail(f"{subject} path-depends on the {other_label} side at {dep}")
    if not dep.is_relative_to(workspace_dir):
        fail(f"{subject} path-depends outside its own workspace: {dep}")


def check_bin_targets() -> None:
    render_dir = ENGINE_DIR / "packages" / "render"
    manifest = load(render_dir / "Cargo.toml")
    features = set(manifest.get("features", {}))
    # Optional dependencies double as implicit `dep:<name>` features.
    features |= {
        name for name, spec in manifest.get("dependencies", {}).items()
        if isinstance(spec, dict) and spec.get("optional")
    }
    bins = manifest.get("bin", [])
    if not bins:
        fail("aris-render declares no [[bin]] targets")
    for bin_target in bins:
        # A `[[bin]]` without `path` means `src/bin/<name>.rs` (cargo's rule).
        declared = bin_target.get("path") or f"src/bin/{bin_target['name']}.rs"
        # Resolve first: an absolute `path` would otherwise escape the crate.
        path = (render_dir / declared).resolve()
        if not path.is_relative_to(render_dir.resolve()):
            fail(f"[[bin]] {bin_target['name']} points outside the crate: {declared}")
        if not path.is_file():
            fail(f"[[bin]] {bin_target['name']} points at a missing file: {declared}")
        for feature in bin_target.get("required-features", []):
            if feature not in features:
                fail(f"[[bin]] {bin_target['name']} requires undeclared feature {feature!r}")


def load_source(name: str, path: Path):
    """Execute a module from source and register it, bypassing the bytecode cache.

    The cache is keyed by (mtime in seconds, size). An edit-then-test cycle
    inside the same second with an equal-length change keeps serving the OLD
    bytecode — observed on this very test while mutating ``cwd=FIRMWARE_DIR``
    to ``cwd=PROJECT_ROOT`` (both 12 characters): the restored source was
    correct, the test still saw the mutant.

    ``register=False`` is for modules executed only for their side effects
    (``reload_layout`` below): the registered copy is expected to be the one
    imported from the real ``scripts/utils`` directory.
    """
    import types

    module = types.ModuleType(name)
    module.__file__ = str(path)
    sys.modules[name] = module
    exec(compile(path.read_text(), str(path), "exec"), module.__dict__)
    return module


def load_layout():
    """Register ``build_layout`` as imported from ``scripts/utils``.

    Resolved the way the build scripts resolve it (``sys.path`` entry), not by
    file path: a file-path registration leaves ``module.__file__`` pointing at
    the test's own copy, and the tests that read the layout source from
    ``build_layout.__file__`` would then inspect that copy instead of the
    shipped module.
    """
    import importlib

    utils_dir = str(ROOT / "scripts" / "utils")
    if utils_dir not in sys.path:
        sys.path.insert(0, utils_dir)
    sys.modules.pop("build_layout", None)
    return importlib.import_module("build_layout")


def reload_layout():
    """Drop the registered ``build_layout`` so the next ``load_layout`` re-executes it.

    The artifact contract re-reads the layout module after the test module has
    been rewritten in place: without this the contract would grade the copy
    imported at start-up rather than the one just changed.
    """
    sys.modules.pop("build_layout", None)


def check_build_script() -> None:
    script = ROOT / "scripts" / "build.py"
    # build.py does `import build_env` / `build_layout`; preload both
    # cache-free as well. build_layout's working directory is imported
    # early by the artifact contract check, so it registers through it.
    sys.path.insert(0, str(ROOT / "scripts" / "utils"))
    load_source("build_env", ROOT / "scripts" / "utils" / "build_env.py")
    load_layout()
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
