# 能力表面

引擎如今实现了哪些 Web 能力、哪些只是伪造的、哪些则永远不会承载。每一行都描述当前的
`master`，并且可以对着源码核对。本页由人工维护，而脚本桥接每天都在变化：当某一行与代码
不一致时，以代码为准——请开一个 issue，附上能显示该问题的命令。 脚本桥各行最近一次核对的是 `master` 的 `906798f`（2026-12-01），读取在同一段脚本运行内进行，并在重绑后再进行一次。

## 策略

| 状态 | 含义 | 示例 |
|---|---|---|
| **works** | 已实现，并且在引擎所处理的场景中符合标准的规定。 | HTML 解析、CSS 级联与布局、树变更 |
| **partial** | 已实现，但覆盖范围比标准更窄。 | 不认 `:first-child` / `:last-child` 之外伪类的 `querySelector` |
| **stub** | 在脚本中存在，使页面不至于抛错，但它并不做标准规定的事。这些都被排上了移除日程：目标是“除非注册了宿主 provider，否则缺失”。 | `fetch`、`WebSocket`、`localStorage` |
| **broken** | 在脚本中存在，但以该行所述的方式出错——既不是标准 API 的桩，也未排上移除日程。 | 对已在文档中的元素写 `className` / `classList`、`el.id = …` |
| **absent** | 完全未定义；脚本得到的是 `ReferenceError`。 | `XMLHttpRequest`、`Worker`、`URL` |
| **provider**（计划中） | 引擎只定义一个 trait；由应用注册实现，只有在那之后脚本才能看到该 API。 | 网络、存储、设备访问 |
| **never** | 在任何状态下都不会在引擎中实现。应用改为编写原生代码。 | Service Workers、WebRTC、WebGL / WebGPU、Web Bluetooth / WebUSB、厂商私有接口 |

## 渲染

| 能力 | 状态 | 备注 |
|---|---|---|
| HTML 解析 | works | html5ever，经由 Blitz 的 crate。 |
| CSS 级联、布局、文本、光栅化 | works | stylo、taffy、parley、Vello CPU —— 全部为 Rust，全部经由 Blitz（parley 经 `blitz-paint`） 接入。仅限 CPU 光栅化；没有 GPU 路径。 |
| 怪异模式 | never | 引擎始终运行在无怪异模式（no-quirks mode）下。 |
| SVG 内容 | works | 由 `offline_svg_test` 演练。 |
| `<img>` 中的光栅图像 | — | 本仓库的任何测试都未覆盖；本页不作任何断言。 |
| 来自脚本的 Canvas 2D | partial | `fillRect`、`strokeRect`、`clearRect` 和 `fillStyle`。从脚本无法触达其他任何东西：没有路径、变换或 `strokeStyle`。 |
| WebGL / WebGPU | never | `getContext('webgl')` 目前返回一个方法什么也不做的桩。 |
| 硬件加速 3D | never | 同上。 |

## 脚本桥接（`js` 特性）

脚本在 Boa 中运行，对面是手写的 DOM 桥接：JS 对象镜像真实的树，改动随后被回放到树上。
下面这些缺口的根源就在这面镜子里。

| 领域 | API | 状态 | 备注 |
|---|---|---|---|
| 文档查询 | `getElementById`、`getElementsByTagName`、`getElementsByClassName` | works | |
| | `querySelector`、`querySelectorAll` | partial | 能识别单个 `#id`、`.class`、标签名或 `*`，也能识别它们与 `[attr]` / `[attr="v"]` 拼成的复合选择器（`div#h.cls`）、用空白写的后代组合器（`body div`）、子组合器（`div > p`，也支持不带空格的 `div>p`）、相邻兄弟组合器（`h1 + p`）、一般兄弟组合器（`h1 ~ p`）、逗号分隔的选择器列表（`div, p` — 各分支的并集，按文档顺序、去重返回），以及结构伪类 `:first-child` / `:last-child`。带引号的属性值内部的空格和逗号属于值的一部分（`[title="a b"]`、`[title="a,b"]`）。其余伪类（`:nth-child(2)`、`:hover`、`:not(…)`）仍匹配不到任何东西。同样，含 `:` 的 `id` 或 `class` 在这些复合选择器里也匹配不到任何东西（冒号会被当成未知伪类，与标准一致），这类元素请改用 `getElementById` 或属性写法 `[id="a:b"]` 获取。元素侧的 `matches()` / `closest()` 保留各自更简单的解析器：逗号列表和 `:not()` 在那里可用，组合器与结构伪类不可用。属性选择器同样能看到同一次执行里的写入：`setAttribute` 与 `removeAttribute` 会让选择器的属性列表保持同步，`[attr]` 能看到同一次执行里写入、变更或删除的值；删除 `id` 或 `class` 也会连同专用快照字段一起清退 `#id` / `.class` 两种写法。 |
| 树变更 | `createElement`、`createTextNode`、`createComment`、`createDocumentFragment`、`appendChild`、`insertBefore`、`append`、`prepend`、`removeChild`、`replaceChild`、`before`、`after`、`replaceWith` | works | 改动会到达渲染后的树。 |
| 属性 | `setAttribute`、`getAttribute`、`removeAttribute`、`hasAttribute` | partial | 对已在文档中的元素，`setAttribute('class', …)` 会让渲染树保留旧属性并在旁边加上第二个；不同的读取对「当前值」给出不同答案，重绑后答案还会改变。`removeAttribute` 不会从树里删掉任何东西——调用它的那个句柄会报告属性已删，其余读取仍能找到它。 |
| | `el.className = …`、`classList.add` / `remove` / `toggle` | broken | 这次写入只落在脚本的句柄对象上：经同一个句柄读回新值，经新的查找或重绑后读回旧值，渲染树毫无变化。对新建元素，不论在 `appendChild` 之前还是之后设置，`className` 都会丢失；`appendChild` 之后的 `setAttribute('class', …)` 则能到达树。 |
| | 对已在文档中的元素执行 `el.id = …` | broken | 同一段脚本运行内，查找跟随新值。重绑之后，id 索引从树重建，旧值重新生效。 |
| 文本 | `textContent`（读与写）、`Text` 和 `Comment` 上的 `CharacterData` 方法 | works | |
| | `innerHTML`、`outerHTML` | partial | 读取侧会把树序列化；**给 `innerHTML` 赋值什么也不做。** |
| 样式 | `el.style.cssText`、`setAttribute('style', …)` | works | 不支持 `el.style.color` 这类按属性逐项写入。 |
| 事件 | `Event`、`CustomEvent`、`EventTarget`、`addEventListener`（捕获与冒泡，每种类型可多个处理器）、`dispatchEvent`、`stopPropagation`、`preventDefault` | partial | `dispatchEvent` 只运行目标自己的监听器——即使 `bubbles: true` 也不会向祖先传播；浏览器自己的点击路径会沿链传播。演示浏览器把指针与键盘事件送入文档。 |
| 定时器 | `setTimeout`、`setInterval` | partial | 回调在宿主泵动运行时时执行。**没有 `clearTimeout` 或 `clearInterval`**。 |
| | `requestAnimationFrame` | stub | 以时间戳 `0` 同步调用其回调。请求下一帧的回调会无休止地递归。 |
| | `performance.now()` | stub | 恒为 `0`。 |
| 控制台 | `console.log` / `info` / `warn` / `error` | works | 转发到日志。 |
| 网络 | `fetch`、`WebSocket` | stub | `fetch` 返回一个同步解析的对象，其 `status: 0`、正文为空，且什么也没发送； `new WebSocket(…)` 返回一个没有任何方法的空对象；什么也不会发送。 |
| 存储 | `localStorage`、`sessionStorage`、`indexedDB` | stub | 每个存储方法都返回 `null`；什么也不会被存储。 |
| 设备与媒体 | `navigator.mediaDevices.getUserMedia`、`navigator.serviceWorker` | stub | 空操作。 |
| 观察器 | `ResizeObserver`、`IntersectionObserver`、`MutationObserver` | stub | 回调从不触发（`MutationObserver` 只比较类名字符串）。 |
| 杂项 | `crypto`、`BroadcastChannel`、`RTCPeerConnection` | stub | `crypto.getRandomValues` 不填充缓冲区；其余什么也不做。 |
| 未定义 | `XMLHttpRequest`、`Worker`、`matchMedia`、`history`、`getComputedStyle`、`URL`、`URLSearchParams`、`Blob`、`File`、`FileReader`、`TextEncoder`、`TextDecoder`、`btoa`、`atob` | absent | |

## 嵌入与宿主 API

| 能力 | 状态 | 备注 |
|---|---|---|
| 一次性渲染 | works | `aris_render::render_html(html, &RenderConfig)` 返回一个 RGBA `Frame`；`Frame::save_ppm` 写出 PPM。`render_html` 示例用的是 `render_html_with_font`——同样的渲染，但不带 kei 回退。 |
| 帧缓冲输出 | works | `FbDevBackend::present` 把一个 `Frame` 写入 `/dev/fb0`。 |
| 带宿主注入输入的长生命周期文档 | planned | 目前只有演示浏览器外壳跨帧持有一个文档。 |
| provider 注册表（由应用注册的能力） | planned | 在它出现之前，上面的桩会保留，而 **never** 中的一切就是纯粹缺失。 |

## 组件宿主（WIT）

| 能力 | 状态 | 备注 |
|---|---|---|
| 运行一次 `wasm32-wasip2` 组件并光栅化其 HTML | works | `aris-wasm`，经由 `tairitsu-ssr`。 |
| 把事件回传给组件 | planned | |

## 演示浏览器外壳

`aris_browser` 是参考外壳，不是产品：地址栏、标签页、后退 / 前进 / 重新加载、HTTP(S) 与
`file://` 加载、文本输入、页内查找、缩放、上下文菜单、状态栏、会话恢复。其网络、cookie 和会话
存储属于外壳。一个已知缺陷：当 `<head>` 中的样式表加载失败时，页面会一直空白，因为外壳从不把
失败回报给文档。

## CSS 兼容性

- **由上游决定。** ARIS 不添加自己的任何兼容层——没有前缀处理，没有怪异模式。能解析什么，就
  是 stylo 的 servo 构建（经 Blitz 的 crate 分发）接受什么。
- **不在该构建中的遗留特性**：怪异模式；旧的 `-webkit-box` flexbox 模型；`-webkit-line-clamp`；
  `-webkit-text-size-adjust`；`-webkit-font-smoothing`；旧的
  `image-rendering` 取值。依赖它们的页面会失去那部分样式——这是设计使然。
- **仍能解析的厂商前缀别名**：stylo 的 servo 构建携带一组别名（`-webkit-*`、`-moz-*`，以及
  少数无前缀的旧名称如 `word-wrap`）。每个别名与对应的标准属性共享其偏好设置，因此两者无法
  分别关闭，ARIS 也不会假装这些别名不存在。不要依赖它们：它们是上游的事，可能随上游更新而消失。

## 由检查强制执行

当引擎源码中出现带厂商前缀的 JS 标识符（任何后接大写字母的 `webkit` / `moz` / `ms` 前缀、首字母大写的旧式写法、`oCancel` 一族、`attachEvent`）或厂商 CSS 前缀记号（`-webkit-`、`-moz-`、`-ms-`、`-o-`、`-khtml-`、`-apple-`）时，`scripts/check_capabilities.py` 就会失败。当某个清单暴露出名称在脚本 `NEVER` 清单上的 feature、可选依赖或模块（即上文 `never` 的例子再加上 Payment Request），或某个标准 API 的桩安装点多于其 `STUB_DEBT` 表所记——该表只许缩小——时，它同样失败。该命令先跑自身的自检，并由 CI 和 `tests/run_all.py` 运行。
