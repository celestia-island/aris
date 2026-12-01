# 架构

ARIS 是一个正在被改造成 WASM 组件原生宿主的纯 Rust 渲染引擎。本页描述仓库中今天已有的东西，
以及接缝在哪里。哪些 Web API 可用，另在[能力表面](./capabilities.md)中追踪。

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

| 层 | Crate | 经由 |
|---|---|---|
| HTML 解析 | html5ever | Blitz（`blitz-html`） |
| CSS 级联 | stylo | Blitz（`blitz-dom`） |
| 布局 | taffy | Blitz（`stylo_taffy`） |
| 文本排版 | parley | Blitz（`blitz-paint`） |
| 光栅化 | Vello CPU | `anyrender_vello_cpu`，由 `blitz-paint` 绘制 |
| JavaScript | boa_engine | 直接 |
| WASM | wasmtime | `tairitsu-ssr` |

ARIS 自己的代码是胶水：Boa 到 DOM 的桥接、窗口与帧缓冲外壳、组件加载器，以及字体与文档
配置的组装。

## 包布局

| Crate 或目录 | 角色 |
|---|---|
| `packages/render` —— `aris-render` | 引擎。渲染管线、Boa 桥接（`js` 特性）、帧缓冲后端、演示浏览器外壳（`winit` 特性）、`render_html` 示例以及测试二进制。 |
| `packages/js` —— `aris-js` | `render_html_with_js` 所用的极简一次性脚本预处理。 |
| `packages/wasm` —— `aris-wasm` | 组件加载器：运行一次组件，并把它的 HTML 交给渲染器。 |
| `firmware/` | 第二个独立的 Cargo 工作区：`core`（`aris-core` 网关监督程序）与 `abi`（`aris-abi` kei ABI 兼容层）。它与引擎之间没有 Cargo 依赖；`tests/unit/test_workspace_layout.py` 对此做了固定。 |

仓库根目录的 `Cargo.toml` 是引擎工作区。固件工作区有自己的清单与锁文件，位于 `firmware/` 之下。

## 引擎的三种驱动方式

### 嵌入（库）

```rust
use aris_render::{render_html, RenderConfig};

let frame = render_html("<h1>Hello</h1>", &RenderConfig { width: 800, height: 600, scale: 1.0 })?;
frame.save_ppm("out.ppm")?;
```

这是一个一次性渲染器：返回一个 RGBA 缓冲区，不保留任何文档。`render_html` 是一条 kei 兼容
路径：如果解析或布局阶段 panic，它会返回一个占位帧而不是错误；若 panic 发生在更后面的绘制阶段，进程会直接中止。目前还没有长生命周期的文档句柄，也
没有注入输入的 API。

### 演示浏览器（`aris_browser`）

外壳持有一个 winit 窗口，通过 HTTP(S) 或 `file://` 加载页面，把指针与键盘事件送入文档，运行
页面脚本并绘制。它的网络、cookie 和会话存储属于外壳，而不属于引擎。它的存在是为了演练引擎；
它不是产品。

### 组件加载器（`aris-wasm`）

`tairitsu-ssr` 针对 `tairitsu-browser:full` world 实例化一个 `wasm32-wasip2` 组件，调用
`lifecycle::start`，并把得到的 HTML 交给渲染器。一次性：什么也不会回传给组件。

## 已知限制

- **- **改变窗口大小会保留文档。** 演示浏览器不重建文档，而是把新的几何尺寸、缩放比例和缩放级别推入现有文档：页面全局变量、已注册的监听器、表单值和滚动位置在改变窗口大小或缩放后都会保留。重新加载仍会重建文档并重新执行页面脚本。
- **脚本桥接是树的镜像。** JS 对象代替真实节点，改动随后被回放到树上；大多数缺陷都出在这面
  镜子里。具体的缺口列在[能力表面](./capabilities.md)中。
- **样式表加载失败会让页面空白。** 演示外壳不会把资源加载失败回报给文档，因此一个 `<head>`
  中的样式表取不到的页面永远渲染不出来。
- **`render_test` 与 `render_lagrange` 默认呈现到 `/dev/fb0`**（当它存在时）。要输出到文件，
  请使用 `render_html` 示例。

## 方向

已裁定的方向是让引擎成为 WASM 组件的原生宿主：一个由宿主注入事件的长生命周期文档、一份 WIT
宿主实现，以及一个 provider 注册表，使应用注册的能力成为脚本唯一能看到的能力。能力表面中列出
的伪造桩将在这个过程中被移除。工作在仓库之外的项目账本中追踪。
