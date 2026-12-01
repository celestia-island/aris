<p align="center"><img src="https://raw.githubusercontent.com/celestia-island/celestia-island.github.io/main/res/logos/aris.webp" alt="ARIS" width="240" /></p>

<h1 align="center">ARIS</h1>

<p align="center"><strong>纯 Rust 渲染引擎，也是 WASM 组件的原生宿主。</strong></p>

<div align="center">

[![License: SySL-1.0](https://img.shields.io/badge/License-SySL--1.0-blue.svg)](https://sysl.celestia.world)

</div>

<div align="center">

[English](../../README.md) ·
**简体中文** ·
[繁體中文](../zh-Hant/README.md) ·
[日本語](../ja/README.md) ·
[한국어](../ko/README.md) ·
[Français](../fr/README.md) ·
[Español](../es/README.md) ·
[Русский](../ru/README.md) ·
[العربية](../ar/README.md)

</div>

## ARIS 是什么

ARIS 用纯 Rust 把 HTML 和 CSS 变成像素，并且正在被塑造成**打包的本地应用**所依托的运行时：
一个 WASM 组件（WIT）的原生宿主，负责渲染这些组件产出的内容。

它**不是通用浏览器**，也不试图取代通用浏览器（项目裁决，2026-11-30）：

- 一等公民的应用模型是 **WASM 组件**。HTML 和 JavaScript 只是可选的桥接（`js` 特性），
  并非产品本体。
- 外围的浏览器能力——Web Bluetooth / WebUSB、Service Workers、硬件加速 3D、厂商私有或非标准
  接口——**不由引擎实现**。应用需自行编写原生代码，或向引擎注册宿主 provider（provider
  注册表尚在计划中；在它出现之前，这类 API 在脚本中是干脆缺失的）。
- 只以现代的、标准的接口面为目标：没有 quirks 模式，也不在这里添加旧接口。当前构建实际带有的东西——包括 stylo 的 servo 构建自带的厂商别名——记录在[能力表面](./architecture/capabilities.md)里，而不是在这里改动。

## 与 Servo 的关系

Servo 捆绑了 SpiderMonkey（C++）、WebRender（C++/SWGL）以及庞大的组件依赖图。ARIS 取 servo 最精华的部分——纯 Rust 实现的 HTML/CSS 前端（html5ever、stylo、cssparser、selectors）——并用纯 Rust 方案重建 JavaScript、光栅化和 WASM 层。最终产物是一个更小、更简洁、完全自包含的 Rust 代码库。

| Servo 组件 | ARIS 替代方案 | 理由 |
|-----------|-------------|------|
| SpiderMonkey (C++) | boa_engine | 纯 Rust，无需 C++ 构建 |
| WebRender + SWGL (C++) | vello_cpu | 纯 Rust CPU 光栅化 |
| components/script | Boa 桥接层 | 无 SpiderMonkey 耦合 |
| — | wasmtime | WASM Component Model, WASI |

## 仓库内容

| 部分 | 位置 | 状态 |
|---|---|---|
| 渲染引擎 | `aris-render`（库） | **可用。** HTML → CSS → 布局 → 文本 → 像素，全程为 Rust。可作为一次性渲染器嵌入。 |
| 演示浏览器 | `aris_browser` 二进制 | **可作为演示使用。** 一个用于演练引擎的参考桌面外壳（地址栏、标签页、页内查找、缩放、上下文菜单）。不是产品。 |
| 脚本桥接 | 启用 `js` 特性的 `aris-render`、`aris-js` | **部分实现。** 通过 Boa 运行 `<script>`，并配有手写的 DOM 桥接。DOM 与事件 API 的一个子集可用；若干 Web API 是桩，还有许多则缺失。 |
| 组件加载器 | `aris-wasm` | **一次性。** 运行一次 `wasm32-wasip2` 组件，并把它产出的 HTML 光栅化。事件尚未回传给组件。 |
| 固件 | `firmware/` —— 第二个独立的 Cargo 工作区 | 网关盒子监督程序（`aris-core`）与 kei ABI 兼容层（`aris-abi`）。两个方向都没有 Cargo 依赖。 |

逐个 API 的实际情况见[能力表面](./architecture/capabilities.md)。

## 渲染管线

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

## 构建与运行

前置条件：Rust 1.91 或更新版本。默认特性需要 fontconfig 开发头文件与 `pkg-config`
（Debian/Ubuntu：`sudo apt install libfontconfig-dev pkg-config`）。演示浏览器在 Linux 上还需要
winit 所需的系统库（`libx11-dev`、`libxkbcommon-dev`、`libwayland-dev`）。

```bash
# Render an HTML file to a PPM image — no window, no network, no framebuffer
cargo run -p aris-render --example render_html -- page.html out.ppm

# Demo browser in a desktop window (needs a graphical session)
cargo run -p aris-render --features "winit js" --bin aris_browser -- https://example.com

# Run a WASM component once and rasterize the HTML it produced
cargo run -p aris-wasm --bin render_wasm -- path/to/component.wasm out.ppm
```

`render_wasm` 期望一个针对 `tairitsu-browser:full` world 构建的组件。仓库在
`tests/fixtures/tairitsu_website.wasm` 附带了一个，但它是测试输入，不是可用的演示：在当今的宿主上，
该组件在输出自己的 HTML 之后陷入 trap，图像几乎是空白的（该二进制按其自身 1% 非黑像素阈值
判定，退出码为 2）。

### 嵌入引擎

```rust
use aris_render::{render_html, RenderConfig};

let frame = render_html(
    "<h1>Hello</h1>",
    &RenderConfig { width: 800, height: 600, scale: 1.0 },
)?;
frame.save_ppm("out.ppm")?;
```

目前它是一次性渲染器：返回一个 RGBA 缓冲区，不保留任何文档。下一批工作是带宿主注入输入的
长生命周期文档句柄，以及面向组件的宿主 API——参见[架构](./architecture/overview.md)。

## 一段话概括现状

HTML/CSS 渲染与演示浏览器可用。脚本桥接是一个不断缩小的子集，存在已知缺口——例如
`requestAnimationFrame` 是同步桩，没有 `clearTimeout`，给 `innerHTML` 赋值什么也不会发生。
组件宿主只渲染一次，尚未投递事件。自编检查的数字见
[一致性报告](../guides/conformance-report.md)；[WPT 报告](../guides/wpt-report.md) 写明了最近一次测量所在的提交与日期。

## 文档

- [架构概览](./architecture/overview.md)
- [能力表面](./architecture/capabilities.md)
- [构建指南](./build/quickstart.md)
- [一致性报告](../guides/conformance-report.md) · [WPT 报告](../guides/wpt-report.md)

## 许可证

SySL-1.0（Synthetic Source License）。详见 [LICENSE](../../LICENSE) 或
[SySL 网站](https://sysl.celestia.world)。
