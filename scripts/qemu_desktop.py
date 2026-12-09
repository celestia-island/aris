#!/usr/bin/env python3
"""QEMU desktop launcher for aris HMI testing.

Boots a prebuilt kernel image and an initramfs in QEMU with a virtio-gpu
display. The launcher builds nothing: it looks for the kernel where the
selected kernel backend leaves it (the board's output directory or the
system QEMU kernel for the Linux backend; kei's build output for the kei
backend), the initramfs in kei's test build or the same output directory,
and it only reports which ``[display] engine`` the board config selects —
it does not put any display binary into an image. ``configs/qemu-hmi.toml``
selects ``blitz-vello``, whose display binary is ``kei_fbtest``, a
fixed-pattern framebuffer smoke test (nothing in that path renders HTML);
the default board config selects ``none``.

Usage:
    python3 scripts/qemu_desktop.py [board] [--kernel-source linux|kei]

By default uses the Linux kernel backend (Phase 1). Use --kernel-source kei
for the kei kernel backend (Phase 2+, experimental).

The script reads the board config from configs/<board>.toml to determine:
  - Display resolution and kiosk URL
  - QEMU machine type and CPU
  - evernight features to compile

When the image carries ``kei_fbtest``, it runs inside the VM and writes to
the framebuffer that virtio-gpu exposes; no X11/Wayland compositor is
involved. With ``engine = "none"`` the VM is headless and the script says so.
"""

import argparse
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(Path(__file__).parent / "utils"))
import build_layout  # noqa: E402  (path setup above)
import cli_format as cf  # noqa: E402  (path setup above)

CONFIGS_DIR = PROJECT_ROOT / "configs"
# Board directories come from the layout module; this script only reads them.
OUTPUT_ROOT = PROJECT_ROOT


def find_qemu(arch: str) -> str:
    """Find the QEMU binary for the given architecture."""
    qemu = f"qemu-system-{arch}"
    path = shutil.which(qemu)
    if path:
        return path
    # Try Windows path
    win_path = f"C:/Program Files/qemu/{qemu}.exe"
    if os.path.exists(win_path):
        return win_path
    print(f"ERROR: {qemu} not found. Install QEMU for {arch}.")
    sys.exit(1)


def build_qemu_cmd(
    board: str,
    kernel: Path,
    initrd: Path,
    dtb: Path | None,
    config: dict,
    gateway_port: int = 8443,
) -> list[str]:
    """Build the QEMU command line from board config."""
    qemu_section = config.get("qemu", {})
    display_section = config.get("display", {})
    machine = qemu_section.get("machine", "virt")
    cpu = qemu_section.get("cpu", "cortex-a72")
    smp = str(qemu_section.get("smp", 2))
    ram = str(config.get("ram_mb", 4096))
    display = qemu_section.get("display", "sdl")
    devices = qemu_section.get("devices", ["virtio-net-device"])

    qemu_bin = find_qemu(config.get("arch", "aarch64"))

    cmd = [
        qemu_bin,
        "-M", machine,
        "-cpu", cpu,
        "-m", ram,
        "-smp", smp,
        "--no-reboot",
        "-display", display,
    ]

    if dtb:
        cmd.extend(["-dtb", str(dtb)])

    # Network: user-mode NAT with gateway port forward
    cmd.extend([
        "-netdev", f"user,id=net0,hostfwd=tcp::{gateway_port}-:{gateway_port}",
    ])

    for dev in devices:
        if dev == "virtio-net-device":
            cmd.extend(["-device", f"{dev},netdev=net0"])
        else:
            cmd.extend(["-device", dev])

    # Serial console
    cmd.extend(["-serial", "mon:stdio"])

    # Kernel and initrd
    cmd.extend([
        "-kernel", str(kernel),
        "-initrd", str(initrd),
        "-append", "console=ttyAMA0 rdinit=/init",
    ])

    return cmd


def main():
    parser = argparse.ArgumentParser(description="QEMU desktop launcher for aris HMI")
    parser.add_argument("board", nargs="?", default="qemu-hmi",
                       help="Board config name (default: qemu-hmi)")
    parser.add_argument("--kernel-source", choices=["linux", "kei"], default="linux",
                       help="Kernel backend (default: linux for Phase 1)")
    parser.add_argument("--gateway-port", type=int, default=8443,
                       help="Port to forward for evernight gateway (default: 8443)")
    parser.add_argument("--display", default=None,
                       help="Override QEMU display backend (sdl/gtk/none/vnc=:0)")
    args = parser.parse_args()

    # One gate for the board name, before it is used to open a config file or
    # build any path: a name that escapes must be refused as such, not reported
    # later as "Board config not found".
    try:
        board = build_layout.board_name(args.board)
    except build_layout.InvalidBoardName as exc:
        cf.fail(str(exc))
        return 2

    # Load board config
    import tomllib
    config_path = CONFIGS_DIR / f"{board}.toml"
    if not config_path.exists():
        print(f"ERROR: Board config not found: {config_path}")
        sys.exit(1)

    with open(config_path, "rb") as f:
        config = tomllib.load(f)

    display_section = config.get("display", {})
    engine = display_section.get("engine", "none")
    if engine == "none":
        print(f"WARNING: Board '{board}' has display engine = 'none' (headless)")
    else:
        res = display_section.get("resolution", [1024, 768])
        url = display_section.get("kiosk_url", "http://127.0.0.1:8080/")
        print(f"[desktop] Board: {board}")
        print(f"[desktop] Engine: {engine}")
        print(f"[desktop] Resolution: {res[0]}x{res[1]}")
        print(f"[desktop] Kiosk URL: {url}")

    # Find kernel
    board_output = build_layout.board_output_dir(OUTPUT_ROOT, board)
    if args.kernel_source == "kei":
        # Look for kei kernel in sibling directory
        kei_root = PROJECT_ROOT.parent / "kei"
        kernel = build_layout.board_output_dir(kei_root, board) / "kei-kernel.bin"
        if not kernel.exists():
            # Fallback to QEMU ELF
            kernel = kei_root / "target" / "osdk" / "aster-kernel" / "aster-kernel-osdk-bin.qemu_elf"
        if not kernel.exists():
            print(f"ERROR: kei kernel not found. Run 'cd ../kei && just build-arch aarch64'")
            sys.exit(1)
    else:
        # Linux kernel: look for prebuilt Image
        kernel = board_output / "Image"
        if not kernel.exists():
            # Try system QEMU kernel
            qemu_img = Path("/usr/lib/qemu-system-aarch64/Image")
            if qemu_img.exists():
                kernel = qemu_img
            else:
                print(f"ERROR: Linux kernel Image not found at {kernel}")
                print(f"Hint: Install qemu-system-aarch64 package or build Linux kernel")
                sys.exit(1)

    # Find initramfs
    kei_root = PROJECT_ROOT.parent / "kei"
    initrd = kei_root / "test" / "initramfs" / "build" / "initramfs_aarch64.cpio.gz"
    if not initrd.exists():
        initrd = board_output / "initramfs.cpio.gz"
    if not initrd.exists():
        print(f"ERROR: initramfs not found")
        sys.exit(1)

    dtb = board_output / "board.dtb" if (board_output / "board.dtb").exists() else None

    print(f"[desktop] Kernel: {kernel}")
    print(f"[desktop] Initrd: {initrd}")
    if dtb:
        print(f"[desktop] DTB: {dtb}")
    print(f"[desktop] Kernel source: {args.kernel_source}")
    print()

    # Override display if specified
    if args.display:
        config.setdefault("qemu", {})["display"] = args.display

    # Build and run QEMU
    cmd = build_qemu_cmd(args.board, kernel, initrd, dtb, config, args.gateway_port)
    print(f"[desktop] QEMU command:")
    print(f"  {' '.join(cmd[:6])} ...")
    print()

    try:
        proc = subprocess.run(cmd)
        sys.exit(proc.returncode)
    except KeyboardInterrupt:
        print("\n[desktop] Interrupted by user")


if __name__ == "__main__":
    sys.exit(main())
