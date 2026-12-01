<p align="center"><img src="https://raw.githubusercontent.com/celestia-island/celestia-island.github.io/main/res/logos/aris.webp" alt="ARIS" width="240" /></p>

<h1 align="center">ARIS</h1>

<p align="center"><strong>純 Rust 渲染引擎，也是 WASM 元件的原生宿主。</strong></p>

<div align="center">

[![License: SySL-1.0](https://img.shields.io/badge/License-SySL--1.0-blue.svg)](https://sysl.celestia.world)

</div>

<div align="center">

[English](../../README.md) ·
[简体中文](../zh-Hans/README.md) ·
**繁體中文** ·
[日本語](../ja/README.md) ·
[한국어](../ko/README.md) ·
[Français](../fr/README.md) ·
[Español](../es/README.md) ·
[Русский](../ru/README.md) ·
[العربية](../ar/README.md)

</div>

## ARIS 是什麼

ARIS 用純 Rust 把 HTML 和 CSS 變成像素，並且正被塑造成**封裝的本地應用程式**所依託的執行時：
一個 WASM 元件（WIT）的原生宿主，負責渲染這些元件產出的內容。

它**不是通用瀏覽器**，也不試圖取代通用瀏覽器（專案裁決，2026-11-30）：

- 一等公民的應用程式模型是 **WASM 元件**。HTML 和 JavaScript 只是可選的橋接（`js` 特性），
  並非產品本體。
- 周邊的瀏覽器能力——Web Bluetooth / WebUSB、Service Workers、硬體加速 3D、廠商私有或非標準
  介面——**不由引擎實作**。應用程式需自行編寫原生程式碼，或向引擎註冊宿主 provider（provider
  登錄表尚在計畫中；在它出現之前，這類 API 在腳本中是乾脆缺失的）。
- 只以現代的、標準的介面面為目標：沒有 quirks 模式，也不在這裡新增舊介面。目前構建實際帶有的東西——包括 stylo 的 servo 構建自帶的廠商別名——記錄在[能力表面](./architecture/capabilities.md)裡，而不是在這裡改動。

## 與 Servo 的關係

Servo 捆綁了 SpiderMonkey（C++）、WebRender（C++/SWGL）以及龐大的組件依賴圖。ARIS 取 servo 最精華的部分——純 Rust 實現的 HTML/CSS 前端（html5ever、stylo、cssparser、selectors）——並用純 Rust 方案重建 JavaScript、光柵化和 WASM 層。最終產物是一個更小、更簡潔、完全自包含的 Rust 程式碼庫。

| Servo 組件 | ARIS 替代方案 | 理由 |
|-----------|-------------|------|
| SpiderMonkey (C++) | boa_engine | 純 Rust，無需 C++ 構建 |
| WebRender + SWGL (C++) | vello_cpu | 純 Rust CPU 光柵化 |
| components/script | Boa 橋接層 | 無 SpiderMonkey 耦合 |
| — | wasmtime | WASM Component Model, WASI |

## 儲存庫內容

| 部分 | 位置 | 狀態 |
|---|---|---|
| 渲染引擎 | `aris-render`（函式庫） | **可用。** HTML → CSS → 佈局 → 文字 → 像素，全程為 Rust。可作為一次性渲染器嵌入。 |
| 示範瀏覽器 | `aris_browser` 二進位檔 | **可作為示範使用。** 一個用於演練引擎的參考桌面外殼（網址列、分頁、頁內尋找、縮放、右鍵選單）。不是產品。 |
| 腳本橋接 | 啟用 `js` 特性的 `aris-render`、`aris-js` | **部分實作。** 透過 Boa 執行 `<script>`，並配以手寫的 DOM 橋接。DOM 與事件 API 的一個子集可用；若干 Web API 是樁，還有許多則缺失。 |
| 元件載入器 | `aris-wasm` | **一次性。** 執行一次 `wasm32-wasip2` 元件，並把它產出的 HTML 光柵化。事件尚未回傳給元件。 |
| 韌體 | `firmware/` —— 第二個獨立的 Cargo 工作區 | 閘道盒監督程式（`aris-core`）與 kei ABI 相容層（`aris-abi`）。兩個方向都沒有 Cargo 依賴。 |

逐個 API 的實際情況見[能力表面](./architecture/capabilities.md)。

## 渲染管線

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

## 建置與執行

前置條件：Rust 1.91 或更新版本。預設特性需要 fontconfig 開發標頭檔與 `pkg-config`
（Debian/Ubuntu：`sudo apt install libfontconfig-dev pkg-config`）。示範瀏覽器在 Linux 上還需要
winit 所需的系統函式庫（`libx11-dev`、`libxkbcommon-dev`、`libwayland-dev`）。

```bash
# Render an HTML file to a PPM image — no window, no network, no framebuffer
cargo run -p aris-render --example render_html -- page.html out.ppm

# Demo browser in a desktop window (needs a graphical session)
cargo run -p aris-render --features "winit js" --bin aris_browser -- https://example.com

# Run a WASM component once and rasterize the HTML it produced
cargo run -p aris-wasm --bin render_wasm -- path/to/component.wasm out.ppm
```

`render_wasm` 預期一個針對 `tairitsu-browser:full` world 建置的元件。儲存庫在
`tests/fixtures/tairitsu_website.wasm` 附帶了一個，但它是測試輸入，不是可用的示範：在當今的宿主上，
該元件在輸出自己的 HTML 之後陷入 trap，影像幾乎是空白的（該二進位檔按其自身 1% 非黑像素閾值
判定，退出碼為 2）。

### 嵌入引擎

```rust
use aris_render::{render_html, RenderConfig};

let frame = render_html(
    "<h1>Hello</h1>",
    &RenderConfig { width: 800, height: 600, scale: 1.0 },
)?;
frame.save_ppm("out.ppm")?;
```

它目前是一次性渲染器：回傳一個 RGBA 緩衝區，不保留任何文件。下一批工作是帶宿主注入輸入的
長生命週期文件控制代碼，以及面向元件的宿主 API——參見[架構](./architecture/overview.md)。

## 一段話概述現況

HTML/CSS 渲染與示範瀏覽器可用。腳本橋接是一個不斷縮小的子集，存在已知缺口——例如
`requestAnimationFrame` 是同步樁，沒有 `clearTimeout`，給 `innerHTML` 賦值什麼也不會發生。
元件宿主只渲染一次，尚未投遞事件。自編檢查的數字見
[一致性報告](../guides/conformance-report.md)；[WPT 報告](../guides/wpt-report.md) 寫明了最近一次測量所在的提交與日期。

## 文件

- [架構概覽](./architecture/overview.md)
- [能力表面](./architecture/capabilities.md)
- [建置指南](./build/quickstart.md)
- [一致性報告](../guides/conformance-report.md) · [WPT 報告](../guides/wpt-report.md)

## 授權條款

SySL-1.0（Synthetic Source License）。詳見 [LICENSE](../../LICENSE) 或
[SySL 網站](https://sysl.celestia.world)。
