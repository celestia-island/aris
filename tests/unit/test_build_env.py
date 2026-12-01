#!/usr/bin/env python3
"""Import and behaviour checks for scripts/utils/build_env.py.

That module is aris' shim over celestia-devtools' shared WSL2 env. Upstream
removed ``wsl_select.summarise_container`` as dead code (devtools #287) while
this shim still re-exported it, so every script importing ``build_env``
(``scripts/build.py`` first of all) died with ``AttributeError`` at import
time. These checks pin that the shim imports and that the project-local
``_summarise_container`` keeps its five outcomes.
"""

import os
import sys

SCRIPTS_UTILS = os.path.join(
    os.path.dirname(os.path.abspath(__file__)), "..", "..", "scripts", "utils"
)


def load_source(name: str, path: str):
    """Execute a module from source, bypassing the bytecode cache.

    The cache is keyed by (mtime in seconds, size), so an equal-length edit
    tested inside the same second would keep running the previous bytecode.
    """
    import types

    module = types.ModuleType(name)
    module.__file__ = path
    sys.modules[name] = module
    with open(path, encoding="utf-8") as fh:
        exec(compile(fh.read(), path, "exec"), module.__dict__)
    return module


sys.path.insert(0, SCRIPTS_UTILS)
build_env = load_source("build_env", os.path.join(SCRIPTS_UTILS, "build_env.py"))  # noqa: E402

# Public names the aris build scripts call on the shim.
EXPORTED = [
    "detect_host_kind",
    "docker_cmd",
    "ensure_podman_socket",
    "host_machine",
    "list_wsl_distros",
    "select_distro",
    "wsl_main_guard",
    "_probe_distro_tools",
    "_summarise_tools",
    "_summarise_container",
]

CASES = [
    ({"docker": "/usr/bin/docker", "__docker_alive__": "29.6"}, "docker (server 29.6)"),
    ({"podman": "/usr/bin/podman", "__podman_alive__": True}, "podman (已就绪)"),
    ({"podman": "/usr/bin/podman"}, "podman (socket 待启，将自动拉起)"),
    ({"docker": "/usr/bin/docker"}, "docker (守护进程未启动 — 需 sudo systemctl start docker)"),
    ({}, "无容器后端（docker/podman 均未安装）"),
]


def main() -> int:
    missing = [name for name in EXPORTED if not callable(getattr(build_env, name, None))]
    if missing:
        print(f"FAIL: build_env does not export callables: {missing}")
        return 1
    for tools, expected in CASES:
        got = build_env._summarise_container(tools)
        if got != expected:
            print(f"FAIL: _summarise_container({tools!r}) -> {got!r}, expected {expected!r}")
            return 1
    print(f"ok  build_env exports {len(EXPORTED)} callables; _summarise_container {len(CASES)}/{len(CASES)} cases")
    return 0


if __name__ == "__main__":
    sys.exit(main())
