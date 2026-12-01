<p align="center"><img src="https://raw.githubusercontent.com/celestia-island/celestia-island.github.io/main/res/logos/aris.webp" alt="ARIS" width="240" /></p>

<h1 align="center">ARIS</h1>

<p align="center"><strong>Un motor de renderizado en Rust puro y un anfitrión nativo para componentes WASM.</strong></p>

<div align="center">

[![License: SySL-1.0](https://img.shields.io/badge/License-SySL--1.0-blue.svg)](https://sysl.celestia.world)

</div>

<div align="center">

[English](../../README.md) ·
[简体中文](../zh-Hans/README.md) ·
[繁體中文](../zh-Hant/README.md) ·
[日本語](../ja/README.md) ·
[한국어](../ko/README.md) ·
[Français](../fr/README.md) ·
**Español** ·
[Русский](../ru/README.md) ·
[العربية](../ar/README.md)

</div>

## Qué es ARIS

ARIS convierte HTML y CSS en píxeles en Rust puro, y se está moldeando como el runtime sobre el que se construye una **aplicación local empaquetada**: un anfitrión nativo para componentes WASM (WIT) que renderiza lo que estos producen.

**No es un navegador de propósito general** ni intenta sustituir a uno (decisión de proyecto,
2026-11-30):

- El modelo de aplicación de primera clase es el **componente WASM**. HTML y JavaScript son un puente opcional (la característica `js`), no el producto.
- Las capacidades periféricas del navegador — Web Bluetooth / WebUSB, Service Workers, 3D acelerado por hardware, interfaces privadas de un fabricante o no estándar — **no están implementadas por el motor**. Una aplicación escribe código nativo para ellas, o registra un proveedor de anfitrión en el motor (el registro de proveedores está previsto; hasta que exista, esas API simplemente están ausentes en el script).
- Solo se apunta a la superficie moderna y estándar: sin modo quirks, sin interfaces heredadas añadidas aquí. Lo que el build actual lleva realmente — incluidos los alias de fabricante que el build servo de stylo incluye — se enumera en la [superficie de capacidades](./architecture/capabilities.md) en lugar de cambiarse aquí.

## La relación con Servo

Servo agrupa SpiderMonkey (C++), WebRender (C++/SWGL) y un amplio grafo de dependencias. ARIS toma las mejores piezas de servo — el frontal HTML/CSS en Rust puro (html5ever, stylo, cssparser, selectors) — y reconstruye las capas de JavaScript, rasterización y WASM con alternativas 100% Rust.

| Componente Servo | Alternativa ARIS | Razón |
|-----------------|-----------------|-------|
| SpiderMonkey (C++) | boa_engine | 100% Rust, sin build C++ |
| WebRender + SWGL (C++) | vello_cpu | Rasterización CPU 100% Rust |
| components/script | Puente Boa | Sin acoplamiento a SpiderMonkey |
| — | wasmtime | WASM Component Model, WASI |

## Qué hay en el repositorio

| Parte | Dónde | Estado |
|---|---|---|
| Motor de renderizado | `aris-render` (biblioteca) | **Funciona.** HTML → CSS → maquetación → texto → píxeles, enteramente en Rust. Embebible como renderizador de un solo uso. |
| Navegador de demostración | binario `aris_browser` | **Funciona como demostración.** Un shell de escritorio de referencia (barra de direcciones, pestañas, buscar en la página, zoom, menú contextual) que ejercita el motor. No es el producto. |
| Puente de script | `aris-render` con la característica `js`, `aris-js` | **Parcial.** Ejecuta `<script>` mediante Boa con un puente DOM escrito a mano. Funciona un subconjunto de las API del DOM y de eventos; varias API web son stubs y muchas están ausentes. |
| Cargador de componentes | `aris-wasm` | **Un solo uso.** Ejecuta una vez un componente `wasm32-wasip2` y rasteriza el HTML que produjo. Todavía no se entrega ningún evento de vuelta al componente. |
| Firmware | `firmware/` — un segundo espacio de trabajo Cargo independiente | Supervisor del equipo de pasarela (`aris-core`) y capa de compatibilidad ABI de kei (`aris-abi`). Sin dependencia Cargo en ninguna dirección. |

La verdad API por API está en la [superficie de capacidades](./architecture/capabilities.md).

## Canalización de renderizado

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

## Compilar y ejecutar

Requisitos previos: Rust 1.91 o posterior. Las características por defecto necesitan las cabeceras de desarrollo de fontconfig y `pkg-config` (Debian/Ubuntu: `sudo apt install libfontconfig-dev pkg-config`). El navegador de demostración necesita además las bibliotecas del sistema que winit requiere en Linux (`libx11-dev`, `libxkbcommon-dev`, `libwayland-dev`).

```bash
# Render an HTML file to a PPM image — no window, no network, no framebuffer
cargo run -p aris-render --example render_html -- page.html out.ppm

# Demo browser in a desktop window (needs a graphical session)
cargo run -p aris-render --features "winit js" --bin aris_browser -- https://example.com

# Run a WASM component once and rasterize the HTML it produced
cargo run -p aris-wasm --bin render_wasm -- path/to/component.wasm out.ppm
```

`render_wasm` espera un componente construido contra el mundo `tairitsu-browser:full`. El repositorio incluye uno en `tests/fixtures/tairitsu_website.wasm`, pero es una entrada de prueba, no una demostración funcional: en el anfitrión actual el componente lanza un trap después de emitir su HTML y la imagen sale casi en blanco (el binario termina con código 2 según su propio umbral del 1 % de píxeles no negros).

### Incrustar el motor

```rust
use aris_render::{render_html, RenderConfig};

let frame = render_html(
    "<h1>Hello</h1>",
    &RenderConfig { width: 800, height: 600, scale: 1.0 },
)?;
frame.save_ppm("out.ppm")?;
```

Hoy es un renderizador de un solo uso: devuelve un búfer RGBA y no conserva ningún documento. Un manejador de documento persistente con entrada inyectada por el anfitrión, y una API de anfitrión para componentes, son las siguientes piezas — véase [Arquitectura](./architecture/overview.md).

## Estado en un párrafo

El renderizado HTML/CSS y el navegador de demostración funcionan. El puente de script es un subconjunto que se reduce, con lagunas conocidas — por ejemplo, `requestAnimationFrame` es un stub síncrono, no hay `clearTimeout`, y asignar a `innerHTML` no hace nada. El alojamiento de componentes renderiza una vez y todavía no entrega eventos. Las cifras de las comprobaciones propias están en el [informe de conformidad](../guides/conformance-report.md); el [informe WPT](../guides/wpt-report.md) indica el commit y la fecha de su última medición.

## Documentación

- [Resumen de la arquitectura](./architecture/overview.md)
- [Superficie de capacidades](./architecture/capabilities.md)
- [Guía de compilación](./build/quickstart.md)
- [Informe de conformidad](../guides/conformance-report.md) · [Informe WPT](../guides/wpt-report.md)

## Licencia

SySL-1.0 (Synthetic Source License). Véase [LICENSE](../../LICENSE) o el
[sitio de SySL](https://sysl.celestia.world).
