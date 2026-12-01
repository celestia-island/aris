# Superficie de capacidades

Qué capacidades web implementa hoy el motor, cuáles solo finge, y cuáles nunca portará. Cada fila describe el `master` actual y puede comprobarse contra el código fuente. La página se mantiene a mano y el puente de script cambia a diario: cuando una fila y el código no coinciden, gana el código — por favor, abre un issue con el comando que lo demuestra. Las filas del puente de scripts se comprobaron por última vez contra `master` en `906798f` (2026-12-01), con lecturas dentro de la misma ejecución del script y de nuevo tras una nueva vinculación.

## Política

| Estado | Significado | Ejemplos |
|---|---|---|
| **works** (funciona) | Implementado, y se comporta como dice el estándar para los casos que el motor maneja. | Análisis HTML, cascada y maquetación CSS, mutación del árbol |
| **partial** (parcial) | Implementado para un rango más estrecho que el estándar. | `querySelector` con pseudoclases más allá de `:first-child` / `:last-child` |
| **stub** (stub) | Presente en el script para que una página no lance una excepción, pero no hace lo que dice el estándar. Están programados para eliminarse: el objetivo es «ausente salvo que se registre un proveedor de anfitrión». | `fetch`, `WebSocket`, `localStorage` |
| **broken** (roto) | Presente en el script pero incorrecto en la forma que la fila describe; no es un stub de una API estándar ni está programado para eliminarse. | escrituras `className` / `classList` en un elemento que ya está en el documento, `el.id = …` |
| **absent** (ausente) | No definido en absoluto; el script recibe un `ReferenceError`. | `XMLHttpRequest`, `Worker`, `URL` |
| **provider** (proveedor, previsto) | El motor define solo un trait; una aplicación registra una implementación, y solo entonces el script ve la API. | red, almacenamiento, acceso a dispositivos |
| **never** (nunca) | No se implementará en el motor en ningún estado. En su lugar, una aplicación escribe código nativo. | Service Workers, WebRTC, WebGL / WebGPU, Web Bluetooth / WebUSB, interfaces privadas de fabricante |

## Renderizado

| Capacidad | Estado | Notas |
|---|---|---|
| Análisis HTML | works | html5ever, mediante los crates de Blitz. |
| Cascada CSS, maquetación, texto, rasterización | works | stylo, taffy, parley, Vello CPU — todo en Rust, todo alcanzado mediante Blitz (parley a través de `blitz-paint`). Solo rasterización en CPU; no hay ruta de GPU. |
| Modo quirks | never | El motor siempre se ejecuta en modo no-quirks. |
| Contenido SVG | works | Ejercitado por `offline_svg_test`. |
| Imágenes de mapa de bits en `<img>` | — | No lo cubre ninguna prueba de este repositorio; esta página no afirma nada en ningún sentido. |
| Canvas 2D desde script | partial | `fillRect`, `strokeRect`, `clearRect` y `fillStyle`. Nada más es alcanzable desde el script: ni rutas, ni transformaciones, ni `strokeStyle`. |
| WebGL / WebGPU | never | `getContext('webgl')` devuelve actualmente un stub cuyos métodos no hacen nada. |
| 3D acelerado por hardware | never | Igual que arriba. |

## Puente de script (característica `js`)

Los scripts se ejecutan en Boa contra un puente DOM escrito a mano: los objetos JS reflejan el árbol real y los cambios se reproducen sobre él. Ese espejo es el origen de las lagunas siguientes.

| Área | API | Estado | Notas |
|---|---|---|---|
| Consultas al documento | `getElementById`, `getElementsByTagName`, `getElementsByClassName` | works | |
| | `querySelector`, `querySelectorAll` | partial | Entiende un único `#id`, `.class`, nombre de etiqueta o `*`, un compuesto de esas formas más `[attr]` / `[attr="v"]` (`div#h.cls`), el combinador de DESCENDENCIA por espacio (`body div`), el combinador de hijo (`div > p`, también escrito `div>p`), el combinador de hermano adyacente (`h1 + p`), el combinador de hermanos general (`h1 ~ p`), las listas de selectores separadas por comas (`div, p` — la unión de las ramas, en orden del documento, sin duplicados) y las pseudoclases estructurales `:first-child` / `:last-child`. Los espacios y las comas dentro de un valor de atributo entrecomillado permanecen dentro del valor (`[title="a b"]`, `[title="a,b"]`). Las demás pseudoclases (`:nth-child(2)`, `:hover`, `:not(…)`) no coinciden con nada. Asimismo, un `id` o una clase que contenga `:` no coincide con nada en estos selectores compuestos (los dos puntos se leen como una pseudoclase desconocida, conforme al estándar); llega a dichos elementos con `getElementById` o con la forma de atributo `[id="a:b"]`. Los `matches()` / `closest()` del elemento conservan su propio analizador más simple: las listas con comas y `:not()` funcionan allí; los combinadores y las pseudoclases estructurales no. Los selectores de atributo siguen las escrituras de la misma ejecución: `setAttribute` y `removeAttribute` mantienen sincronizada la lista de atributos del selector, de modo que `[attr]` ve un valor escrito, cambiado o eliminado en la misma ejecución; eliminar `id` o `class` también retira las formas `#id` / `.class` a través de sus campos dedicados de la instantánea. |
| Mutación del árbol | `createElement`, `createTextNode`, `createComment`, `createDocumentFragment`, `appendChild`, `insertBefore`, `append`, `prepend`, `removeChild`, `replaceChild`, `before`, `after`, `replaceWith` | works | Los cambios llegan al árbol renderizado. |
| Atributos | `setAttribute`, `getAttribute`, `removeAttribute`, `hasAttribute` | partial | En un elemento que ya está en el documento, `setAttribute('class', …)` deja el atributo antiguo en el árbol renderizado y añade un segundo a su lado; las lecturas no se ponen de acuerdo sobre el valor actual y cambian de respuesta tras una nueva vinculación. `removeAttribute` no quita nada del árbol: el asa que lo llama lo da por eliminado, cualquier otra lectura lo encuentra todavía. |
| | `el.className = …`, `classList.add` / `remove` / `toggle` | broken | La escritura se queda en el objeto asa del script: leída a través del mismo asa devuelve el valor nuevo, a través de una nueva búsqueda o tras una nueva vinculación el antiguo, y nada llega al árbol renderizado. En un elemento recién creado, `className` se pierde tanto si se define antes como después de `appendChild`; `setAttribute('class', …)` después de `appendChild` llega al árbol. |
| | `el.id = …` en un elemento que ya está en el documento | broken | Durante la misma ejecución del script, las búsquedas siguen el nuevo valor. Después de una nueva vinculación, el índice de id se reconstruye desde el árbol y vuelve a encontrarse el valor antiguo. |
| Texto | `textContent` (lectura y escritura), métodos de `CharacterData` en `Text` y `Comment` | works | |
| | `innerHTML`, `outerHTML` | partial | El lado de lectura serializa el árbol; **asignar a `innerHTML` no hace nada.** |
| Estilo | `el.style.cssText`, `setAttribute('style', …)` | works | Las escrituras por propiedad como `el.style.color` no están soportadas. |
| Eventos | `Event`, `CustomEvent`, `EventTarget`, `addEventListener` (captura y burbujeo, varios manejadores por tipo), `dispatchEvent`, `stopPropagation`, `preventDefault` | partial | `dispatchEvent` solo ejecuta los oyentes del propio objetivo — no se propaga a los ancestros ni siquiera con `bubbles: true`; solo la ruta de clic del navegador recorre la cadena. El navegador de demostración alimenta el documento con eventos de puntero y teclado. |
| Temporizadores | `setTimeout`, `setInterval` | partial | Los callbacks se ejecutan cuando el anfitrión bombea el runtime. **No hay `clearTimeout` ni `clearInterval`**. |
| | `requestAnimationFrame` | stub | Llama a su callback de forma síncrona con la marca de tiempo `0`. Un callback que solicita otro fotograma recursa sin fin. |
| | `performance.now()` | stub | Siempre `0`. |
| Consola | `console.log` / `info` / `warn` / `error` | works | Reenviado al log. |
| Red | `fetch`, `WebSocket` | stub | `fetch` devuelve un objeto resuelto de forma síncrona con `status: 0` y cuerpos vacíos, y no envía nada; `new WebSocket(…)` devuelve un objeto vacío sin métodos; no se envía nada. |
| Almacenamiento | `localStorage`, `sessionStorage`, `indexedDB` | stub | Cada método de almacenamiento devuelve `null`; no se guarda nada. |
| Dispositivos y medios | `navigator.mediaDevices.getUserMedia`, `navigator.serviceWorker` | stub | No hacen nada. |
| Observadores | `ResizeObserver`, `IntersectionObserver`, `MutationObserver` | stub | Los callbacks nunca se disparan (`MutationObserver` solo compara cadenas de nombres de clase). |
| Varios | `crypto`, `BroadcastChannel`, `RTCPeerConnection` | stub | `crypto.getRandomValues` no llena el búfer; los demás no hacen nada. |
| No definido | `XMLHttpRequest`, `Worker`, `matchMedia`, `history`, `getComputedStyle`, `URL`, `URLSearchParams`, `Blob`, `File`, `FileReader`, `TextEncoder`, `TextDecoder`, `btoa`, `atob` | absent | |

## Incrustación y API de anfitrión

| Capacidad | Estado | Notas |
|---|---|---|
| Renderizado de un solo uso | works | `aris_render::render_html(html, &RenderConfig)` devuelve un `Frame` RGBA; `Frame::save_ppm` escribe un PPM. El ejemplo `render_html` usa `render_html_with_font`: el mismo renderizado, sin los fallbacks de kei. |
| Salida a framebuffer | works | `FbDevBackend::present` escribe un `Frame` en `/dev/fb0`. |
| Documento persistente con entrada inyectada por el anfitrión | planned | Hoy solo el shell del navegador de demostración posee un documento entre fotogramas. |
| Registro de proveedores (capacidades que registra una aplicación) | planned | Mientras no exista, los stubs de arriba siguen y todo lo que está en **never** simplemente está ausente. |

## Alojamiento de componentes (WIT)

| Capacidad | Estado | Notas |
|---|---|---|
| Ejecutar una vez un componente `wasm32-wasip2` y rasterizar su HTML | works | `aris-wasm`, mediante `tairitsu-ssr`. |
| Entregar eventos de vuelta a un componente | planned | |

## Shell del navegador de demostración

`aris_browser` es un shell de referencia, no el producto: barra de direcciones, pestañas, atrás / adelante / recargar, carga por HTTP(S) y `file://`, entrada de texto, buscar en la página, zoom, menú contextual, barra de estado, restauración de sesión. Su red, sus cookies y su almacenamiento de sesión pertenecen al shell. Un defecto conocido: cuando una hoja de estilos de `<head>` no se carga, la página se queda en blanco, porque el shell nunca informa del fallo al documento.

## Compatibilidad CSS

- **Decidida en upstream.** ARIS no añade ninguna capa de compatibilidad propia — ni manejo de prefijos, ni modo quirks. Lo que se analiza es lo que la compilación servo de stylo, tal como se entrega mediante los crates de Blitz, acepta.
- **Características heredadas que no están en esa compilación**: el modo quirks; el antiguo modelo flexbox `-webkit-box`; `-webkit-line-clamp`; `-webkit-text-size-adjust`; `-webkit-font-smoothing`; los antiguos valores de `image-rendering`. Una página que depende de ellas pierde ese estilo — por diseño.
- **Alias con prefijo de fabricante que todavía se analizan**: la compilación servo de stylo lleva un conjunto de alias (`-webkit-*`, `-moz-*`, y unos pocos nombres antiguos sin prefijo como `word-wrap`). Cada alias comparte su preferencia con la propiedad estándar, así que ambos no pueden desactivarse por separado, y ARIS no finge que los alias estén ausentes. No dependas de ellos: son asunto de upstream y pueden desaparecer con una actualización de upstream.

## Verificado por una comprobación

`scripts/check_capabilities.py` falla cuando las fuentes del motor contienen un identificador JS con prefijo de fabricante (cualquier prefijo `webkit` / `moz` / `ms` seguido de una mayúscula, las formas antiguas capitalizadas, la familia `oCancel`, `attachEvent`) o un token de prefijo CSS de fabricante (`-webkit-`, `-moz-`, `-ms-`, `-o-`, `-khtml-`, `-apple-`). También falla cuando un manifiesto expone una feature, una dependencia opcional o un módulo cuyo nombre está en la lista `NEVER` del script (los ejemplos `never` de arriba más Payment Request), o cuando una API estándar tiene más stubs instalados de los que registra su tabla `STUB_DEBT`; esa tabla solo puede disminuir. El comando ejecuta primero su propia autocomprobación y lo lanzan CI y `tests/run_all.py`.
