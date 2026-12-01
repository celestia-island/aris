# Arquitectura

ARIS es un motor de renderizado en Rust puro que se está convirtiendo en un anfitrión nativo para componentes WASM. Esta página describe lo que existe hoy en el repositorio y dónde están las costuras. Qué API web funcionan se sigue por separado en la [superficie de capacidades](./capabilities.md).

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

| Capa | Crate | Se alcanza a través de |
|---|---|---|
| Análisis HTML | html5ever | Blitz (`blitz-html`) |
| Cascada CSS | stylo | Blitz (`blitz-dom`) |
| Maquetación | taffy | Blitz (`stylo_taffy`) |
| Modelado de texto | parley | Blitz (`blitz-paint`) |
| Rasterización | Vello CPU | `anyrender_vello_cpu`, pintado por `blitz-paint` |
| JavaScript | boa_engine | directo |
| WASM | wasmtime | `tairitsu-ssr` |

El código propio de ARIS es el pegamento: un puente de Boa a DOM, los shells de ventana y de framebuffer, el cargador de componentes, y el montaje de la configuración de fuentes y de documento.

## Organización de los paquetes

| Crate o directorio | Función |
|---|---|
| `packages/render` — `aris-render` | El motor. Canalización de renderizado, el puente Boa (característica `js`), el backend de framebuffer, el shell del navegador de demostración (característica `winit`), el ejemplo `render_html` y los binarios de prueba. |
| `packages/js` — `aris-js` | Prepaso de script mínimo de un solo uso usado por `render_html_with_js`. |
| `packages/wasm` — `aris-wasm` | Cargador de componentes: ejecuta un componente una vez y entrega su HTML al renderizador. |
| `firmware/` | Un segundo espacio de trabajo Cargo independiente: `core` (el supervisor de pasarela `aris-core`) y `abi` (la capa de compatibilidad ABI de kei `aris-abi`). No hay ninguna dependencia Cargo entre él y el motor; `tests/unit/test_workspace_layout.py` lo fija. |

El `Cargo.toml` de la raíz del repositorio es el espacio de trabajo del motor. El espacio de trabajo de firmware tiene su propio manifiesto y su propio lockfile bajo `firmware/`.

## Tres formas de manejar el motor

### Incrustado (biblioteca)

```rust
use aris_render::{render_html, RenderConfig};

let frame = render_html("<h1>Hello</h1>", &RenderConfig { width: 800, height: 600, scale: 1.0 })?;
frame.save_ppm("out.ppm")?;
```

Es un renderizador de un solo uso: devuelve un búfer RGBA y no conserva ningún documento. `render_html` es una ruta de compatibilidad con kei: si el análisis o el diseño entran en pánico, devuelve un fotograma de reemplazo en lugar de un error; un pánico posterior, en la rasterización, aborta el proceso. Todavía no hay manejador de documento persistente ni API para inyectar entrada.

### Navegador de demostración (`aris_browser`)

El shell posee una ventana de winit, carga páginas por HTTP(S) o `file://`, inyecta en el documento los eventos de puntero y de teclado, ejecuta los scripts de la página y pinta. Su red, sus cookies y su almacenamiento de sesión pertenecen al shell, no al motor. Existe para ejercitar el motor; no es el producto.

### Cargador de componentes (`aris-wasm`)

`tairitsu-ssr` instancia un componente `wasm32-wasip2` contra el mundo `tairitsu-browser:full`, llama a `lifecycle::start` y entrega el HTML resultante al renderizador. Un solo uso: no se entrega nada de vuelta al componente.

## Limitaciones conocidas

- **- **Redimensionar conserva el documento.** El navegador de demostración aplica la nueva geometría, escala y zoom al documento existente en lugar de reconstruirlo: los globales de la página, los listeners registrados, los valores de formulario y las posiciones de desplazamiento sobreviven a un redimensionado o a un cambio de zoom. Una recarga sí reconstruye el documento y vuelve a ejecutar sus scripts.
- **El puente de script refleja el árbol.** Los objetos JS hacen de nodos reales y los cambios se reproducen sobre el árbol después; la mayoría de los defectos viven en ese espejo. Las lagunas concretas se listan en la [superficie de capacidades](./capabilities.md).
- **Una hoja de estilos fallida deja la página en blanco.** El shell de demostración no devuelve al documento el fallo al cargar un recurso, así que una página cuya hoja de estilos de `<head>` no pueda obtenerse nunca se renderiza.
- **`render_test` y `render_lagrange` presentan en `/dev/fb0` por defecto** cuando existe uno. Use el ejemplo `render_html` para una salida sin pantalla a un archivo.

## Dirección

La dirección decidida es convertir el motor en un anfitrión nativo para componentes WASM: un documento persistente con eventos inyectados por el anfitrión, una implementación de anfitrión WIT, y un registro de proveedores para que las capacidades que registra una aplicación sean las únicas que el script pueda ver. Los stubs falsos listados en la superficie de capacidades deben eliminarse por el camino. El trabajo se sigue en el registro del proyecto, fuera de este repositorio.
