# 能力表面

引擎如今實作了哪些 Web 能力、哪些只是偽造的、哪些則永遠不會承載。每一列都描述當前的
`master`，並且可以對著原始碼核對。本頁由人工維護，而腳本橋接每天都在變化：當某一列與程式碼
不一致時，以程式碼為準——請開一個 issue，附上能顯示該問題的指令。 腳本橋各行最近一次核對的是 `master` 的 `906798f`（2026-12-01），讀取在同一段腳本執行內進行，並在重綁後再進行一次。

## 策略

| 狀態 | 含義 | 範例 |
|---|---|---|
| **works** | 已實作，並且在引擎所處理的情境中符合標準的規定。 | HTML 解析、CSS 級聯與佈局、樹狀變更 |
| **partial** | 已實作，但涵蓋範圍比標準更窄。 | 不認 `:first-child` / `:last-child` 之外偽類的 `querySelector` |
| **stub** | 在腳本中存在，使頁面不至於拋錯，但它並不作標準規定的事。這些都被排上了移除時程：目標是「除非註冊了宿主 provider，否則缺失」。 | `fetch`、`WebSocket`、`localStorage` |
| **broken** | 在腳本中存在，但以該行所述的方式出錯——既不是標準 API 的樁，也未排上移除時程。 | 對已在文件中的元素寫 `className` / `classList`、`el.id = …` |
| **absent** | 完全未定義；腳本得到的是 `ReferenceError`。 | `XMLHttpRequest`、`Worker`、`URL` |
| **provider**（計畫中） | 引擎只定義一個 trait；由應用程式註冊實作，只有在那之後腳本才能看到該 API。 | 網路、儲存、裝置存取 |
| **never** | 在任何狀態下都不會在引擎中實作。應用程式改為編寫原生程式碼。 | Service Workers、WebRTC、WebGL / WebGPU、Web Bluetooth / WebUSB、廠商私有介面 |

## 渲染

| 能力 | 狀態 | 備註 |
|---|---|---|
| HTML 解析 | works | html5ever，經由 Blitz 的 crate。 |
| CSS 級聯、佈局、文字、光柵化 | works | stylo、taffy、parley、Vello CPU —— 全部為 Rust，全部經由 Blitz（parley 經 `blitz-paint`） 接入。僅限 CPU 光柵化；沒有 GPU 路徑。 |
| 怪異模式 | never | 引擎始終執行在無怪異模式（no-quirks mode）下。 |
| SVG 內容 | works | 由 `offline_svg_test` 演練。 |
| `<img>` 中的光柵影像 | — | 本儲存庫的任何測試都未涵蓋；本頁不作任何斷言。 |
| 來自腳本的 Canvas 2D | partial | `fillRect`、`strokeRect`、`clearRect` 和 `fillStyle`。從腳本無法觸達其他任何東西：沒有路徑、變換或 `strokeStyle`。 |
| WebGL / WebGPU | never | `getContext('webgl')` 目前回傳一個方法什麼也不作的樁。 |
| 硬體加速 3D | never | 同上。 |

## 腳本橋接（`js` 特性）

腳本在 Boa 中執行，對面是手寫的 DOM 橋接：JS 物件鏡射真實的樹，改動隨後被回放到樹上。
下面這些缺口的根源就在這面鏡子裡。

| 領域 | API | 狀態 | 備註 |
|---|---|---|---|
| 文件查詢 | `getElementById`、`getElementsByTagName`、`getElementsByClassName` | works | |
| | `querySelector`、`querySelectorAll` | partial | 能辨識單個 `#id`、`.class`、標籤名或 `*`，也能辨識它們與 `[attr]` / `[attr="v"]` 拼成的複合選擇器（`div#h.cls`）、用空白寫的後代組合器（`body div`）、子組合器（`div > p`，也支援不帶空格的 `div>p`）、相鄰兄弟組合器（`h1 + p`）、一般兄弟組合器（`h1 ~ p`）、逗號分隔的選擇器列表（`div, p` — 各分支的聯集，按文件順序、去重傳回），以及結構偽類 `:first-child` / `:last-child`。帶引號的屬性值內部的空格和逗號屬於值的一部分（`[title="a b"]`、`[title="a,b"]`）。其餘偽類（`:nth-child(2)`、`:hover`、`:not(…)`）仍匹配不到任何東西。同樣，含 `:` 的 `id` 或 `class` 在這些複合選擇器裡也匹配不到任何東西（冒號會被當成未知偽類，與標準一致），這類元素請改用 `getElementById` 或屬性寫法 `[id="a:b"]` 取得。元素側的 `matches()` / `closest()` 保留各自更簡單的解析器：逗號列表和 `:not()` 在那裡可用，組合器與結構偽類不可用。屬性選擇器同樣能看到同一次執行裡的寫入：`setAttribute` 與 `removeAttribute` 會讓選擇器的屬性列表保持同步，`[attr]` 能看到同一次執行裡寫入、變更或刪除的值；刪除 `id` 或 `class` 也會連同專用快照欄位一起清退 `#id` / `.class` 兩種寫法。 |
| 樹狀變更 | `createElement`、`createTextNode`、`createComment`、`createDocumentFragment`、`appendChild`、`insertBefore`、`append`、`prepend`、`removeChild`、`replaceChild`、`before`、`after`、`replaceWith` | works | 改動會到達渲染後的樹。 |
| 屬性 | `setAttribute`、`getAttribute`、`removeAttribute`、`hasAttribute` | partial | 對已在文件中的元素，`setAttribute('class', …)` 會讓渲染樹保留舊屬性並在旁邊加上第二個；不同的讀取對「目前值」給出不同答案，重綁後答案還會改變。`removeAttribute` 不會從樹裡刪掉任何東西——呼叫它的那個控制代碼會回報屬性已刪，其餘讀取仍能找到它。 |
| | `el.className = …`、`classList.add` / `remove` / `toggle` | broken | 這次寫入只落在腳本的句柄物件上：經同一個句柄讀回新值，經新的查詢或重綁後讀回舊值，渲染樹毫無變化。對新建元素，不論在 `appendChild` 之前還是之後設定，`className` 都會丟失；`appendChild` 之後的 `setAttribute('class', …)` 則能到達樹。 |
| | 對已在文件中的元素執行 `el.id = …` | broken | 同一段腳本執行內，查詢跟隨新值。重綁之後，id 索引從樹重建，舊值重新生效。 |
| 文字 | `textContent`（讀與寫）、`Text` 和 `Comment` 上的 `CharacterData` 方法 | works | |
| | `innerHTML`、`outerHTML` | partial | 讀取側會把樹序列化；**給 `innerHTML` 賦值什麼也不作。** |
| 樣式 | `el.style.cssText`、`setAttribute('style', …)` | works | 不支援 `el.style.color` 這類逐項屬性寫入。 |
| 事件 | `Event`、`CustomEvent`、`EventTarget`、`addEventListener`（捕獲與冒泡，每種類型可多個處理器）、`dispatchEvent`、`stopPropagation`、`preventDefault` | partial | `dispatchEvent` 只執行目標自己的監聽器——即使 `bubbles: true` 也不會向祖先傳播；瀏覽器自己的點擊路徑會沿鏈傳播。演示瀏覽器把指標與鍵盤事件送入文件。 |
| 計時器 | `setTimeout`、`setInterval` | partial | 回呼在宿主泵動執行時時執行。**沒有 `clearTimeout` 或 `clearInterval`**。 |
| | `requestAnimationFrame` | stub | 以時間戳 `0` 同步呼叫其回呼。請求下一帧的回呼會無休止地遞迴。 |
| | `performance.now()` | stub | 恆為 `0`。 |
| 主控台 | `console.log` / `info` / `warn` / `error` | works | 轉發到日誌。 |
| 網路 | `fetch`、`WebSocket` | stub | `fetch` 回傳一個同步解析的物件，其 `status: 0`、內文為空，且什麼也沒送出； `new WebSocket(…)` 回傳一個沒有任何方法的空物件；什麼也不會傳送。 |
| 儲存 | `localStorage`、`sessionStorage`、`indexedDB` | stub | 每個儲存方法都回傳 `null`；什麼也不會被儲存。 |
| 裝置與媒體 | `navigator.mediaDevices.getUserMedia`、`navigator.serviceWorker` | stub | 空操作。 |
| 觀察器 | `ResizeObserver`、`IntersectionObserver`、`MutationObserver` | stub | 回呼從不觸發（`MutationObserver` 只比較類別名字串）。 |
| 雜項 | `crypto`、`BroadcastChannel`、`RTCPeerConnection` | stub | `crypto.getRandomValues` 不填充緩衝區；其餘什麼也不作。 |
| 未定義 | `XMLHttpRequest`、`Worker`、`matchMedia`、`history`、`getComputedStyle`、`URL`、`URLSearchParams`、`Blob`、`File`、`FileReader`、`TextEncoder`、`TextDecoder`、`btoa`、`atob` | absent | |

## 嵌入與宿主 API

| 能力 | 狀態 | 備註 |
|---|---|---|
| 一次性渲染 | works | `aris_render::render_html(html, &RenderConfig)` 回傳一個 RGBA `Frame`；`Frame::save_ppm` 寫出 PPM。`render_html` 範例用的是 `render_html_with_font`——同樣的渲染，但不帶 kei 回退。 |
| 幀緩衝輸出 | works | `FbDevBackend::present` 把一個 `Frame` 寫入 `/dev/fb0`。 |
| 帶宿主注入輸入的長生命週期文件 | planned | 目前只有示範瀏覽器外殼跨帧持有一個文件。 |
| provider 登錄表（由應用程式註冊的能力） | planned | 在它出現之前，上面的樁會保留，而 **never** 中的一切就是純粹缺失。 |

## 元件宿主（WIT）

| 能力 | 狀態 | 備註 |
|---|---|---|
| 執行一次 `wasm32-wasip2` 元件並光柵化其 HTML | works | `aris-wasm`，經由 `tairitsu-ssr`。 |
| 把事件回傳給元件 | planned | |

## 示範瀏覽器外殼

`aris_browser` 是參考外殼，不是產品：網址列、分頁、上一頁 / 下一頁 / 重新載入、HTTP(S) 與
`file://` 載入、文字輸入、頁內尋找、縮放、右鍵選單、狀態列、工作階段還原。其網路、cookie 和
工作階段儲存屬於外殼。一個已知缺陷：當 `<head>` 中的樣式表載入失敗時，頁面會一直空白，因為
外殼從不把失敗回報給文件。

## CSS 相容性

- **由上游決定。** ARIS 不添加自己的任何相容層——沒有前綴處理，沒有怪異模式。能解析什麼，就
  是 stylo 的 servo 建置（經 Blitz 的 crate 發佈）接受什麼。
- **不在該建置中的遺留特性**：怪異模式；舊的 `-webkit-box` flexbox 模型；`-webkit-line-clamp`；
  `-webkit-text-size-adjust`；`-webkit-font-smoothing`；舊的
  `image-rendering` 取值。依賴它們的頁面會失去那部分樣式——這是設計使然。
- **仍能解析的廠商前綴別名**：stylo 的 servo 建置攜帶一組別名（`-webkit-*`、`-moz-*`，以及
  少數無前綴的舊名稱如 `word-wrap`）。每個別名與對應的標準屬性共享其偏好設定，因此兩者無法
  分別關閉，ARIS 也不會假裝這些別名不存在。不要依賴它們：它們是上游的事，可能隨上游更新而消失。

## 由檢查強制執行

當引擎原始碼中出現帶廠商前綴的 JS 識別碼（任何後接大寫字母的 `webkit` / `moz` / `ms` 前綴、首字母大寫的舊式寫法、`oCancel` 一族、`attachEvent`）或廠商 CSS 前綴記號（`-webkit-`、`-moz-`、`-ms-`、`-o-`、`-khtml-`、`-apple-`）時，`scripts/check_capabilities.py` 就會失敗。當某個清單暴露出名稱在腳本 `NEVER` 清單上的 feature、可選依賴或模組（即上文 `never` 的例子再加上 Payment Request），或某個標準 API 的樁安裝点多於其 `STUB_DEBT` 表所記——該表只許縮小——時，它同樣失敗。該命令先跑自身的自檢，並由 CI 和 `tests/run_all.py` 執行。
