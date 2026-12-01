# 架構

ARIS 是一個正被改造成 WASM 元件原生宿主的純 Rust 渲染引擎。本頁描述儲存庫中今天已有的東西，
以及接縫在哪裡。哪些 Web API 可用，另在[能力表面](./capabilities.md)中追蹤。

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

| 層 | Crate | 經由 |
|---|---|---|
| HTML 解析 | html5ever | Blitz（`blitz-html`） |
| CSS 級聯 | stylo | Blitz（`blitz-dom`） |
| 佈局 | taffy | Blitz（`stylo_taffy`） |
| 文字排版 | parley | Blitz（`blitz-paint`） |
| 光柵化 | Vello CPU | `anyrender_vello_cpu`，由 `blitz-paint` 繪製 |
| JavaScript | boa_engine | 直接 |
| WASM | wasmtime | `tairitsu-ssr` |

ARIS 自己的程式碼是膠水：Boa 到 DOM 的橋接、視窗與幀緩衝外殼、元件載入器，以及字型與文件
設定的組裝。

## 套件佈局

| Crate 或目錄 | 角色 |
|---|---|
| `packages/render` —— `aris-render` | 引擎。渲染管線、Boa 橋接（`js` 特性）、幀緩衝後端、示範瀏覽器外殼（`winit` 特性）、`render_html` 範例以及測試二進位檔。 |
| `packages/js` —— `aris-js` | `render_html_with_js` 所用的極簡一次性腳本前置處理。 |
| `packages/wasm` —— `aris-wasm` | 元件載入器：執行一次元件，並把它的 HTML 交給渲染器。 |
| `firmware/` | 第二個獨立的 Cargo 工作區：`core`（`aris-core` 閘道監督程式）與 `abi`（`aris-abi` kei ABI 相容層）。它與引擎之間沒有 Cargo 依賴；`tests/unit/test_workspace_layout.py` 對此做了固定。 |

儲存庫根目錄的 `Cargo.toml` 是引擎工作區。韌體工作區有自己的清單與鎖定檔，位於 `firmware/` 之下。

## 引擎的三種驅動方式

### 嵌入（函式庫）

```rust
use aris_render::{render_html, RenderConfig};

let frame = render_html("<h1>Hello</h1>", &RenderConfig { width: 800, height: 600, scale: 1.0 })?;
frame.save_ppm("out.ppm")?;
```

這是一個一次性渲染器：回傳一個 RGBA 緩衝區，不保留任何文件。`render_html` 是一條 kei 相容
路徑：如果解析或佈局階段 panic，它會回傳一個佔位帧而不是錯誤；若 panic 發生在更後面的繪製階段，程序會直接中止。目前還沒有長生命週期的文件控制代碼，也
沒有注入輸入的 API。

### 示範瀏覽器（`aris_browser`）

外殼持有一個 winit 視窗，透過 HTTP(S) 或 `file://` 載入頁面，把指標與鍵盤事件送入文件，執行
頁面腳本並繪製。它的網路、cookie 和工作階段儲存屬於外殼，而不屬於引擎。它的存在是為了演練
引擎；它不是產品。

### 元件載入器（`aris-wasm`）

`tairitsu-ssr` 針對 `tairitsu-browser:full` world 實例化一個 `wasm32-wasip2` 元件，呼叫
`lifecycle::start`，並把得到的 HTML 交給渲染器。一次性：什麼也不會回傳給元件。

## 已知限制

- **- **改變視窗大小會保留文件。** 演示瀏覽器不重建文件，而是把新的幾何尺寸、縮放比例和縮放層級推入現有文件：頁面全域變數、已註冊的監聽器、表單值和捲動位置在改變視窗大小或縮放後都會保留。重新載入仍會重建文件並重新執行頁面腳本。
- **腳本橋接是樹的鏡像。** JS 物件代替真實節點，改動隨後被回放到樹上；大多數缺陷都出在這面
  鏡子裡。具體的缺口列在[能力表面](./capabilities.md)中。
- **樣式表載入失敗會讓頁面空白。** 示範外殼不會把資源載入失敗回報給文件，因此一個 `<head>`
  中的樣式表取不到的頁面永遠渲染不出來。
- **`render_test` 與 `render_lagrange` 預設呈現到 `/dev/fb0`**（當它存在時）。要輸出到檔案，
  請使用 `render_html` 範例。

## 方向

已裁定的方向是讓引擎成為 WASM 元件的原生宿主：一個由宿主注入事件的長生命週期文件、一份 WIT
宿主實作，以及一個 provider 登錄表，使應用程式註冊的能力成為腳本唯一能看到的能力。能力表面中
列出的偽造樁將在這個過程中移除。工作在儲存庫之外的專案帳本中追蹤。
