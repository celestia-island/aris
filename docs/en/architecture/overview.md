# Architecture

ARIS is a pure-Rust rendering engine being turned into a native host for WASM components. This
page describes what exists in the repository today and where the seams are. Which web APIs work
is tracked separately in the [capability surface](./capabilities.md).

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

| Layer | Crate | Reached through |
|---|---|---|
| HTML parsing | html5ever | Blitz (`blitz-html`) |
| CSS cascade | stylo | Blitz (`blitz-dom`) |
| Layout | taffy | Blitz (`stylo_taffy`) |
| Text shaping | parley | Blitz (`blitz-paint`) |
| Rasterization | Vello CPU | `anyrender_vello_cpu`, painted by `blitz-paint` |
| JavaScript | boa_engine | direct |
| WASM | wasmtime | `tairitsu-ssr` |

ARIS's own code is the glue: a Boa-to-DOM bridge, the window and framebuffer shells, the component
loader, and the build-up of font and document configuration.

## Package layout

| Crate or directory | Role |
|---|---|
| `packages/render` — `aris-render` | The engine. Rendering pipeline, the Boa bridge (`js` feature), the framebuffer backend, the demo-browser shell (`winit` feature), the `render_html` example and the test binaries. |
| `packages/js` — `aris-js` | Minimal one-shot script pre-pass used by `render_html_with_js`. |
| `packages/wasm` — `aris-wasm` | Component loader: runs a component once and hands its HTML to the renderer. |
| `firmware/` | A second, independent Cargo workspace: `core` (the `aris-core` gateway supervisor) and `abi` (the `aris-abi` kei ABI compatibility layer). There is no Cargo dependency between it and the engine; `tests/unit/test_workspace_layout.py` pins that. |

The repository root `Cargo.toml` is the engine workspace. The firmware workspace has its own
manifest and lockfile under `firmware/`.

## Three ways the engine is driven

### Embedded (library)

```rust
use aris_render::{render_html, RenderConfig};

let frame = render_html("<h1>Hello</h1>", &RenderConfig { width: 800, height: 600, scale: 1.0 })?;
frame.save_ppm("out.ppm")?;
```

This is a one-shot renderer: it returns an RGBA buffer and keeps no document. `render_html` is a
kei-compatibility path: if parsing or layout panics it returns a placeholder frame
instead of an error; a panic later, in painting, aborts the process. There is no long-lived document handle and no API to inject input yet.

### Demo browser (`aris_browser`)

The shell owns a winit window, loads pages over HTTP(S) or `file://`, feeds pointer and keyboard
events to the document, runs page scripts and paints. Its networking, cookies and session storage
belong to the shell, not to the engine. It exists to exercise the engine; it is not the product.

### Component loader (`aris-wasm`)

`tairitsu-ssr` instantiates a `wasm32-wasip2` component against the `tairitsu-browser:full`
world, calls `lifecycle::start`, and hands the resulting HTML to the renderer. One-shot: nothing
is delivered back to the component.

## Known limitations

- **Resizing keeps the document.** The demo browser pushes the new geometry, scale and zoom into the existing document instead of rebuilding it: page globals, registered listeners, form values and scroll positions all survive a resize or a zoom step. A reload still rebuilds the document and re-runs its scripts.
- **The script bridge mirrors the tree.** JS objects stand in for real nodes and changes are
  replayed onto the tree afterwards; most defects live in that mirror. The concrete gaps are
  listed in the [capability surface](./capabilities.md).
- **A failed stylesheet leaves the page blank.** The demo shell does not report a failed resource
  load back to the document, so a page whose `<head>` stylesheet cannot be fetched never renders.
- **`render_test` and `render_lagrange` present to `/dev/fb0` by default** when one exists. Use the
  `render_html` example for headless output to a file.

## Direction

The ruled direction is to make the engine a native host for WASM components: a long-lived document
with host-injected events, a WIT host implementation, and a provider registry so that the
capabilities an application registers are the only ones script can see. The fake stubs listed in
the capability surface are to be removed on the way. Work is tracked in the project ledger outside
this repository.
