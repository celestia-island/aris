<p align="center"><img src="https://raw.githubusercontent.com/celestia-island/celestia-island.github.io/main/res/logos/aris.webp" alt="ARIS" width="240" /></p>

<h1 align="center">ARIS</h1>

<p align="center"><strong>A pure-Rust rendering engine and native host for WASM components.</strong></p>

<div align="center">

[![License: SySL-1.0](https://img.shields.io/badge/License-SySL--1.0-blue.svg)](https://sysl.celestia.world)

</div>

<div align="center">

**English** ·
[简体中文](./docs/zh-Hans/README.md) ·
[繁體中文](./docs/zh-Hant/README.md) ·
[日本語](./docs/ja/README.md) ·
[한국어](./docs/ko/README.md) ·
[Français](./docs/fr/README.md) ·
[Español](./docs/es/README.md) ·
[Русский](./docs/ru/README.md) ·
[العربية](./docs/ar/README.md)

</div>

## What ARIS is

ARIS turns HTML and CSS into pixels in pure Rust, and is being shaped into the runtime that a
**packaged local application** is built against: a native host for WASM components (WIT) that
renders what they produce.

It is **not a general-purpose browser** and does not try to replace one (project ruling,
2026-11-30):

- The first-class application model is the **WASM component**. HTML and JavaScript are an
  optional bridge (the `js` feature), not the product.
- Peripheral browser capabilities — Web Bluetooth / WebUSB, Service Workers, hardware-accelerated
  3D, vendor-private or non-standard interfaces — are **not implemented by the engine**. An
  application writes native code for them, or registers a host provider with the engine
  (the provider registry is planned; until it exists such APIs are simply absent from script).
- Only the modern, standard surface is targeted: no quirks mode, no legacy interface is added here. What the current build actually carries — including the vendor aliases stylo's servo build ships — is listed on the [capability surface](./docs/en/architecture/capabilities.md#css-compatibility) rather than changed.

## The relationship to Servo

Servo ties SpiderMonkey (C++), WebRender (C++/SWGL), and a sprawling component
graph together. ARIS takes servo's strongest pieces — the pure-Rust HTML/CSS
front-end (html5ever, stylo, cssparser, selectors) — and rebuilds the
JavaScript, rasterization, and WASM layers with pure-Rust alternatives. The
result is a smaller, simpler, and fully self-contained Rust codebase.

| Servo component | ARIS replacement | Rationale |
|----------------|-----------------|-----|
| SpiderMonkey (C++) | boa_engine | Pure Rust, no C++ build |
| WebRender + SWGL (C++) | vello_cpu | Pure Rust CPU rasterization |
| components/script | Boa bridge | No SpiderMonkey coupling |
| — | wasmtime | WASM Component Model, WASI |

## What is in the repository

| Part | Where | State |
|---|---|---|
| Rendering engine | `aris-render` (library) | **Works.** HTML → CSS → layout → text → pixels, entirely in Rust. Embeddable as a one-shot renderer. |
| Demo browser | `aris_browser` binary | **Works as a demo.** A reference desktop shell (address bar, tabs, find-in-page, zoom, context menu) that exercises the engine. Not the product. |
| Script bridge | `aris-render` with the `js` feature, `aris-js` | **Partial.** Runs `<script>` through Boa with a hand-written DOM bridge. A subset of the DOM and event APIs works; several web APIs are stubs and many are absent. |
| Component loader | `aris-wasm` | **One-shot.** Runs a `wasm32-wasip2` component once and rasterizes the HTML it produced. No events are delivered back to the component yet. |
| Firmware | `firmware/` — a second, independent Cargo workspace | Gateway-box supervisor (`aris-core`) and kei ABI compatibility layer (`aris-abi`). No Cargo dependency in either direction. |

The per-API truth is in the [capability surface](./docs/en/architecture/capabilities.md).

## Rendering pipeline

```mermaid
flowchart LR
    HTML["HTML<br/>html5ever"] --> DOM["DOM tree"]
    CSS["CSS<br/>stylo"] --> STYLE["computed styles"]
    DOM --> LAYOUT["layout<br/>taffy"]
    STYLE --> LAYOUT
    LAYOUT --> TEXT["text shaping<br/>parley"]
    TEXT --> RAST["rasterization<br/>vello_cpu"]
    RAST --> RGBA["RGBA buffer"]
    JS["JavaScript<br/>boa_engine"] -.-> DOM
    WASM["WASM component<br/>wasmtime"] -.-> HTML
```

## Build and run

Prerequisites: Rust 1.91 or newer. The default features need the fontconfig development headers
and `pkg-config` (Debian/Ubuntu: `sudo apt install libfontconfig-dev pkg-config`). The demo
browser additionally needs the system libraries winit requires on Linux
(`libx11-dev`, `libxkbcommon-dev`, `libwayland-dev`).

```bash
# Render an HTML file to a PPM image — no window, no network, no framebuffer
cargo run -p aris-render --example render_html -- page.html out.ppm

# Demo browser in a desktop window (needs a graphical session)
cargo run -p aris-render --features "winit js" --bin aris_browser -- https://example.com

# Run a WASM component once and rasterize the HTML it produced
cargo run -p aris-wasm --bin render_wasm -- path/to/component.wasm out.ppm
```

`render_wasm` expects a component built against the `tairitsu-browser:full` world. The repository
ships one at `tests/fixtures/tairitsu_website.wasm`, but it is a test input, not a working demo:
on today's host the component traps after emitting its HTML and the image comes out almost
blank (the binary exits 2 on its own 1% non-black threshold).

### Build a board image (firmware)

```bash
just build-board BOARD=nanopi-r3s      # stages and assembles target/output/<board>/
just flash-board BOARD=nanopi-r3s DEVICE=/dev/sdb
```

The board directory and the image name are decided in one place
(`scripts/utils/build_layout.py`); every script in the chain resolves them through it. Two
scripts that stage artifacts on their own take explicit path arguments:

- `python3 scripts/build_uboot.py <board> --output-dir <dir> --configs-dir <dir>` — `--output-dir`
  is the directory the caller will read `idbloader.img` / `u-boot.itb` back from (defaults to the
  board's directory), `--configs-dir` is where prebuilt artifacts are looked for under
  `board/<board>/uboot/` (defaults to the checkout's `configs/`). A flag that is present but empty
  or blank exits 2 instead of falling back, because a fallback silently writes somewhere else.
- Board names are validated by `scripts/utils/build_layout.py` before any path is built; anything
  that is not `^[a-z0-9][a-z0-9._-]*$` — empty, `.`, `..`, a path separator, a leading `-` — is
  refused rather than resolved.

The firmware build chain is **Linux or WSL only**: it shells out to `truncate`,
`/usr/sbin/mkfs.ext4`, `genimage`/`mtools` and a Docker-based U-Boot build. Native Windows is not
supported; on a Windows-native invocation `wsl_main_guard` re-execs the entry into WSL instead of
running it there.

### Embed the engine

```rust
use aris_render::{render_html, RenderConfig};

let frame = render_html(
    "<h1>Hello</h1>",
    &RenderConfig { width: 800, height: 600, scale: 1.0 },
)?;
frame.save_ppm("out.ppm")?;
```

This is a one-shot renderer today: it returns an RGBA buffer and keeps no document. A long-lived
document handle with host-injected input, and a host API for components, are the next pieces of
work — see [Architecture](./docs/en/architecture/overview.md).

## Status in one paragraph

HTML/CSS rendering and the demo browser work. The script bridge is a shrinking subset with known
gaps — for example `requestAnimationFrame` is a synchronous stub, there is no `clearTimeout`, and
assigning to `innerHTML` does nothing. Component hosting renders once and does not yet deliver
events. Numbers for the self-authored checks are in the
[conformance report](./docs/guides/conformance-report.md); the
[WPT report](./docs/guides/wpt-report.md) states the commit and date of its last measurement.

## Documentation

- [Architecture overview](./docs/en/architecture/overview.md)
- [Capability surface](./docs/en/architecture/capabilities.md)
- [Build guide](./docs/en/build/quickstart.md)
- [Conformance report](./docs/guides/conformance-report.md) · [WPT report](./docs/guides/wpt-report.md)

## License

SySL-1.0 (Synthetic Source License). See [LICENSE](./LICENSE) or the
[SySL website](https://sysl.celestia.world).
