# Kernel patches for NanoPi R3S (RK3566)

This directory contains kernel patches to enable features not yet upstream.

## Applying

There is no automated patch step. `scripts/build.py` does not build a kernel
yet (its kernel step is a placeholder: the kernel comes from kei or has to be
provided manually), so apply patches by hand inside the kernel tree
(`patch -p1 < <patch-file>`) before building it.

To add a new patch:

1. Place the `.patch` file in this directory
2. Apply it in the kernel tree, then rebuild with `just build-board nanopi-r3s`

## Current Patches

(none — kernel 6.12 has full RK3566 support out of the box)
