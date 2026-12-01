# Capability surface

Which web capabilities the engine implements today, which ones it only fakes, and which ones it
will never carry. Every row describes the current `master` and can be checked against the source.
The page is maintained by hand and the script bridge changes daily: when a row and the code
disagree, the code wins — please open an issue with the command that shows it. The script-bridge rows were last checked against `master` at `906798f` (2026-12-01), with reads taken inside the same script run and again after a re-bind.

## Policy

| State | Meaning | Examples |
|---|---|---|
| **works** | Implemented, and behaves as the standard says for the cases the engine handles. | HTML parsing, CSS cascade and layout, tree mutation |
| **partial** | Implemented for a narrower range than the standard. | `querySelector` with pseudo-classes beyond `:first-child` / `:last-child` |
| **stub** | Present in script so that a page does not throw, but it does not do what the standard says. These are scheduled for removal: the target is "absent unless a host provider is registered". | `fetch`, `WebSocket`, `localStorage` |
| **broken** | Present in script but wrong in the way the row spells out — neither a stub of a standard API nor scheduled for removal. | `className` / `classList` writes on an element already in the document, `el.id = …` |
| **absent** | Not defined at all; script gets a `ReferenceError`. | `XMLHttpRequest`, `Worker`, `URL` |
| **provider** (planned) | The engine defines only a trait; an application registers an implementation, and only then does script see the API. | networking, storage, device access |
| **never** | Will not be implemented in the engine in any state. An application writes native code instead. | Service Workers, WebRTC, WebGL / WebGPU, Web Bluetooth / WebUSB, vendor-private interfaces |

## Rendering

| Capability | State | Notes |
|---|---|---|
| HTML parsing | works | html5ever, through the Blitz crates. |
| CSS cascade, layout, text, rasterization | works | stylo, taffy, parley, Vello CPU — all in Rust, all reached through Blitz (parley through `blitz-paint`). CPU rasterization only; there is no GPU path. |
| Quirks mode | never | The engine always runs in no-quirks mode. |
| SVG content | works | Exercised by `offline_svg_test`. |
| Raster images in `<img>` | — | Not covered by any test in this repository; this page makes no claim either way. |
| Canvas 2D from script | partial | `fillRect`, `strokeRect`, `clearRect` and `fillStyle`. Nothing else is reachable from script: no paths, transforms, or `strokeStyle`. |
| WebGL / WebGPU | never | `getContext('webgl')` currently returns a stub whose methods do nothing. |
| Hardware-accelerated 3D | never | Same as above. |

## Script bridge (`js` feature)

Scripts run in Boa against a hand-written DOM bridge: the JS objects mirror the real tree and
changes are replayed onto it. That mirror is where the gaps below come from.

| Area | API | State | Notes |
|---|---|---|---|
| Document queries | `getElementById`, `getElementsByTagName`, `getElementsByClassName` | works | |
| | `querySelector`, `querySelectorAll` | partial | Understands a single `#id`, `.class`, tag name or `*`, a compound of those plus `[attr]` / `[attr="v"]` (`div#h.cls`), the whitespace DESCENDANT combinator (`body div`), the child combinator (`div > p`, also written `div>p`), the adjacent-sibling combinator (`h1 + p`), the general-sibling combinator (`h1 ~ p`), selector lists separated by commas (`div, p` — the union of the branches, in document order, deduplicated), and the structural pseudo-classes `:first-child` / `:last-child`. Spaces and commas inside a quoted attribute value stay inside the value (`[title="a b"]`, `[title="a,b"]`). Other pseudo-classes (`:nth-child(2)`, `:hover`, `:not(…)`) match nothing. An id or class carrying `:` matches nothing in these compound selectors either — the colon reads as an unknown pseudo-class, the standards-aligned outcome — so reach such elements with `getElementById` or the attribute form `[id="a:b"]`. The element-side `matches()` / `closest()` keep their own simpler parser: comma lists and `:not()` work there, the combinators and structural pseudo-classes do not. Attribute selectors follow same-run writes: `setAttribute` and `removeAttribute` keep the selector's attribute list in step, so `[attr]` sees a value written, changed or removed in the same run; removing `id` or `class` also retires the `#id` / `.class` spellings through their dedicated snapshot fields. |
| Tree mutation | `createElement`, `createTextNode`, `createComment`, `createDocumentFragment`, `appendChild`, `insertBefore`, `append`, `prepend`, `removeChild`, `replaceChild`, `before`, `after`, `replaceWith` | works | Changes reach the rendered tree. |
| Attributes | `setAttribute`, `getAttribute`, `removeAttribute`, `hasAttribute` | partial | On an element already in the document, `setAttribute('class', …)` leaves the old attribute in the rendered tree and adds a second one next to it; reads disagree with each other about which value is current, and change their answer after a re-bind. `removeAttribute` removes nothing from the tree — the handle used reports it gone, every other read still finds it. |
| | `el.className = …`, `classList.add` / `remove` / `toggle` | broken | The write stays on the script's handle object: read through the same handle it returns the new value, through a fresh lookup or after a re-bind the old one, and nothing reaches the rendered tree. On a freshly created element `className` is lost whether it is set before or after `appendChild`; `setAttribute('class', …)` after `appendChild` reaches the tree. |
| | `el.id = …` on an element already in the document | broken | Lookups follow the new value within the same script run. After a re-bind the id index is rebuilt from the tree and the old value resolves again. |
| Text | `textContent` (read and write), `CharacterData` methods on `Text` and `Comment` | works | |
| | `innerHTML`, `outerHTML` | partial | Read side serialises the tree; **assigning to `innerHTML` does nothing.** |
| Style | `el.style.cssText`, `setAttribute('style', …)` | works | Per-property writes such as `el.style.color` are not supported. |
| Events | `Event`, `CustomEvent`, `EventTarget`, `addEventListener` (capture and bubble, several handlers per type), `dispatchEvent`, `stopPropagation`, `preventDefault` | partial | `dispatchEvent` runs only the target's own listeners — it does not propagate to ancestors even with `bubbles: true`; the browser's own click path does walk the chain. The demo browser feeds pointer and keyboard events into the document. |
| Timers | `setTimeout`, `setInterval` | partial | Callbacks run when the host pumps the runtime. There is **no `clearTimeout` or `clearInterval`**. |
| | `requestAnimationFrame` | stub | Calls its callback synchronously with the timestamp `0`. A callback that requests another frame recurses without end. |
| | `performance.now()` | stub | Always `0`. |
| Console | `console.log` / `info` / `warn` / `error` | works | Forwarded to the log. |
| Networking | `fetch`, `WebSocket` | stub | `fetch` returns a synchronously resolved object with `status: 0` and empty bodies and sends nothing; `new WebSocket(…)` returns an empty object with no methods; nothing is sent. |
| Storage | `localStorage`, `sessionStorage`, `indexedDB` | stub | Every storage method returns `null`; nothing is stored. |
| Device and media | `navigator.mediaDevices.getUserMedia`, `navigator.serviceWorker` | stub | No-ops. |
| Observers | `ResizeObserver`, `IntersectionObserver`, `MutationObserver` | stub | Callbacks never fire (`MutationObserver` only compares class-name strings). |
| Misc | `crypto`, `BroadcastChannel`, `RTCPeerConnection` | stub | `crypto.getRandomValues` does not fill the buffer; the others do nothing. |
| Not defined | `XMLHttpRequest`, `Worker`, `matchMedia`, `history`, `getComputedStyle`, `URL`, `URLSearchParams`, `Blob`, `File`, `FileReader`, `TextEncoder`, `TextDecoder`, `btoa`, `atob` | absent | |

## Embedding and host API

| Capability | State | Notes |
|---|---|---|
| One-shot rendering | works | `aris_render::render_html(html, &RenderConfig)` returns an RGBA `Frame`; `Frame::save_ppm` writes a PPM. The `render_html` example shows this with `render_html_with_font`, the same rendering without the kei fallbacks. |
| Framebuffer output | works | `FbDevBackend::present` writes a `Frame` to `/dev/fb0`. |
| Long-lived document with host-injected input | planned | Today only the demo-browser shell owns a document across frames. |
| Provider registry (capabilities an application registers) | planned | Until it exists, the stubs above stay and everything in **never** is simply absent. |

## Component hosting (WIT)

| Capability | State | Notes |
|---|---|---|
| Run a `wasm32-wasip2` component once and rasterize its HTML | works | `aris-wasm`, through `tairitsu-ssr`. |
| Deliver events back to a component | planned | |

## Demo browser shell

`aris_browser` is a reference shell, not the product: address bar, tabs, back / forward / reload,
HTTP(S) and `file://` loading, text input, find-in-page, zoom, context menu, status bar,
session restore. Its networking, cookies and session storage belong to the shell. One known
defect: when a stylesheet in `<head>` fails to load, the page stays blank, because the shell never
reports the failure back to the document.

## CSS compatibility

- **Decided upstream.** ARIS adds no compatibility layer of its own — no prefix handling, no
  quirks mode. What parses is what stylo's servo build, as shipped through the Blitz crates,
  accepts.
- **Legacy features that are not in that build**: quirks mode; the old `-webkit-box` flexbox
  model; `-webkit-line-clamp`; `-webkit-text-size-adjust`;
  `-webkit-font-smoothing`; the old `image-rendering` values. A page that relies on them loses
  that styling — by design.
- **Vendor-prefixed aliases that still parse**: stylo's servo build carries a set of aliases
  (`-webkit-*`, `-moz-*`, and a few unprefixed old names such as `word-wrap`). Each alias shares
  its preference with the standard property, so the two cannot be switched off separately, and
  ARIS does not pretend the aliases are absent. Do not rely on them: they are upstream's business
  and may disappear with an upstream update.

## Enforced by a check

`scripts/check_capabilities.py` fails when the engine sources contain a vendor-prefixed JS identifier (any `webkit` / `moz` / `ms` prefix followed by a capital letter, capitalised legacy forms, the `oCancel` family, `attachEvent`) or a vendor CSS prefix token (`-webkit-`, `-moz-`, `-ms-`, `-o-`, `-khtml-`, `-apple-`). It also fails when a manifest exposes a feature, optional dependency or module whose name is on the script's `NEVER` list (the `never` examples above plus Payment Request), or when a standard API has more stub install sites than its `STUB_DEBT` table records — that table may only shrink. The command runs its own selftest first and is run by CI and by `tests/run_all.py`.
