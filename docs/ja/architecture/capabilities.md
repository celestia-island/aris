# ケイパビリティサーフェス

エンジンが今日実装している Web 機能、偽装しているだけの機能、そしていつになっても担わない機能を
示します。各行は現在の `master` を記述しており、ソースと突き合わせて確認できます。このページは
手作業で維持されており、スクリプトブリッジは日々変化します。行とコードが食い違う場合にはコードが
優先されます——そのことを示すコマンドを添えて issue を開いてください。 スクリプトブリッジの行は最後に `master` の `906798f`（2026-12-01）で確認したもので、読み取りは同じスクリプト実行内と再バインド後の両方で行っています。

## ポリシー

| 状態 | 意味 | 例 |
|---|---|---|
| **works** | 実装済みで、エンジンが扱うケースにおいて標準の規定どおりに振る舞う。 | HTML パース、CSS カスケードとレイアウト、ツリー変更 |
| **partial** | 実装済みだが、標準より狭い範囲に限られる。 | `:first-child` / `:last-child` 以外の擬似クラスを扱わない `querySelector` |
| **stub** | ページが例外を投げないようスクリプト上に存在するが、標準の規定どおりには動作しない。これらは削除が予定されている。目標は「ホスト provider が登録されていない限り欠落」である。 | `fetch`、`WebSocket`、`localStorage` |
| **broken** | スクリプト上に存在するが、その行が述べるとおりに誤って動作するもの。標準 API のスタブではなく、削除も予定されていません。 | すでにドキュメントにある要素への `className` / `classList` の書き込み、`el.id = …` |
| **absent** | まったく定義されていない。スクリプトは `ReferenceError` を受け取る。 | `XMLHttpRequest`、`Worker`、`URL` |
| **provider**（計画中） | エンジンはトレイトだけを定義し、アプリケーションが実装を登録する。その後になって初めてスクリプトからその API が見える。 | ネットワーク、ストレージ、デバイスアクセス |
| **never** | いかなる状態でもエンジンには実装されない。アプリケーションが代わりにネイティブコードを書く。 | Service Workers、WebRTC、WebGL / WebGPU、Web Bluetooth / WebUSB、ベンダー独自のインターフェース |

## レンダリング

| 機能 | 状態 | 備考 |
|---|---|---|
| HTML パース | works | html5ever を、Blitz のクレート経由で。 |
| CSS カスケード、レイアウト、テキスト、ラスタライズ | works | stylo、taffy、parley、Vello CPU —— すべて Rust 製で、すべて Blitz（parley は `blitz-paint` 経由） を経由して到達する。CPU ラスタライズのみで、GPU パスはない。 |
| quirks モード | never | エンジンは常に no-quirks モードで動作する。 |
| SVG コンテンツ | works | `offline_svg_test` で検証している。 |
| `<img>` 内のラスタ画像 | — | このリポジトリのどのテストでも対象外であり、このページはどちらとも主張しない。 |
| スクリプトからの Canvas 2D | partial | `fillRect`、`strokeRect`、`clearRect`、`fillStyle`。スクリプトから到達できるのはこれだけである。パス、変換、`strokeStyle` はない。 |
| WebGL / WebGPU | never | `getContext('webgl')` は現在、メソッドが何もしないスタブを返す。 |
| ハードウェアアクセラレーション 3D | never | 上記と同じ。 |

## スクリプトブリッジ（`js` フィーチャー）

スクリプトは手書きの DOM ブリッジを相手に Boa で実行される。JS オブジェクトは実際のツリーを
ミラーし、変更はその後ツリーに再生される。以下に挙げる欠落の根源は、このミラーにある。

| 領域 | API | 状態 | 備考 |
|---|---|---|---|
| ドキュメントクエリ | `getElementById`、`getElementsByTagName`、`getElementsByClassName` | works | |
| | `querySelector`、`querySelectorAll` | partial | 単一の `#id`、`.class`、タグ名、`*` に加え、それらと `[attr]` / `[attr="v"]` を組み合わせた複合セレクタ（`div#h.cls`）、空白による子孫結合子（`body div`）、子結合子（`div > p`、空白なしの `div>p` も同様）、隣接兄弟結合子（`h1 + p`）、一般兄弟結合子（`h1 ~ p`）、カンマ区切りのセレクタリスト（`div, p` — 各分岐の和集合を文書順・重複なしで返す）、構造擬似クラス `:first-child` / `:last-child` を理解する。引用符で囲まれた属性値の中の空白とカンマは値の一部として扱う（`[title="a b"]`、`[title="a,b"]`）。それ以外の擬似クラス（`:nth-child(2)`、`:hover`、`:not(…)`）は何にもマッチしない。同様に、コロンを含む `id` や `class` はこれらの複合セレクタでは何にもマッチせず（コロンは未知の擬似クラスとして解釈される、標準に沿った挙動です）、そのような要素は `getElementById` か属性形式 `[id="a:b"]` で取得します。要素側の `matches()` / `closest()` は独自のより単純なパーサを保持しており、カンマリストと `:not()` は動作するが、結合子と構造擬似クラスは動作しない。属性セレクタも同じ実行内の書き込みに追従します。`setAttribute` と `removeAttribute` がセレクタの属性リストを同期するため、`[attr]` は同じ実行内で書かれた・変更された・削除された値を見ることができます。`id` / `class` の削除は専用スナップショットフィールドも退避させるため、`#id` / `.class` も同じ実行内で解決しなくなります。 |
| ツリー変更 | `createElement`、`createTextNode`、`createComment`、`createDocumentFragment`、`appendChild`、`insertBefore`、`append`、`prepend`、`removeChild`、`replaceChild`、`before`、`after`、`replaceWith` | works | 変更はレンダリングされるツリーに届く。 |
| 属性 | `setAttribute`、`getAttribute`、`removeAttribute`、`hasAttribute` | partial | すでにドキュメントにある要素に対する `setAttribute('class', …)` は、描画されるツリーに古い属性を残したまま隣に 2 つ目を加えます。読み取りどうしで「現在の値」の答えが食い違い、再バインドの後には答えが変わります。`removeAttribute` はツリーから何も削除しません。呼び出したハンドルは削除されたと報告しますが、他の読み取りではまだ見つかります。 |
| | `el.className = …`、`classList.add` / `remove` / `toggle` | broken | この書き込みはスクリプトのハンドルオブジェクトにとどまります。同じハンドルから読むと新しい値、新しく検索したハンドルや再バインドの後から読むと古い値が返り、描画されるツリーには何も届きません。新しく作成した要素では、`className` は `appendChild` の前でも後でも失われ、`appendChild` の後の `setAttribute('class', …)` はツリーに届きます。 |
| | すでにドキュメントにある要素に対する `el.id = …` | broken | 同じスクリプト実行の中では検索は新しい値に従います。再バインドの後は id インデックスがツリーから再構築され、古い値が再び見つかります。 |
| テキスト | `textContent`（読み取りと書き込み）、`Text` と `Comment` 上の `CharacterData` メソッド | works | |
| | `innerHTML`、`outerHTML` | partial | 読み取り側はツリーをシリアライズする。**`innerHTML` への代入は何もしない。** |
| スタイル | `el.style.cssText`、`setAttribute('style', …)` | works | `el.style.color` のようなプロパティ単位の書き込みはサポートされていない。 |
| イベント | `Event`、`CustomEvent`、`EventTarget`、`addEventListener`（キャプチャとバブル、型ごとに複数のハンドラ）、`dispatchEvent`、`stopPropagation`、`preventDefault` | partial | `dispatchEvent` はターゲット自身のリスナーしか実行しません。`bubbles: true` でも祖先には伝播せず、チェーンをたどるのはブラウザ自身のクリック経路だけです。デモブラウザはポインタとキーボードのイベントをドキュメントに渡します。 |
| タイマー | `setTimeout`、`setInterval` | partial | コールバックはホストがランタイムをポンプすると実行される。**`clearTimeout` も `clearInterval` も存在しない**。 |
| | `requestAnimationFrame` | stub | タイムスタンプ `0` でコールバックを同期的に呼び出す。次のフレームを要求するコールバックは終わりなく再帰する。 |
| | `performance.now()` | stub | 常に `0`。 |
| コンソール | `console.log` / `info` / `warn` / `error` | works | ログに転送される。 |
| ネットワーク | `fetch`、`WebSocket` | stub | `fetch` は同期的に解決されたオブジェクトを返し、その `status: 0`、本文は空で、何も送信しない。 `new WebSocket(…)` はメソッドを持たない空のオブジェクトを返します。何も送信されません。 |
| ストレージ | `localStorage`、`sessionStorage`、`indexedDB` | stub | すべてのストレージメソッドが `null` を返し、何も保存されない。 |
| デバイスとメディア | `navigator.mediaDevices.getUserMedia`、`navigator.serviceWorker` | stub | 何もしない。 |
| オブザーバ | `ResizeObserver`、`IntersectionObserver`、`MutationObserver` | stub | コールバックは決して発火しない（`MutationObserver` はクラス名文字列を比較するだけである）。 |
| その他 | `crypto`、`BroadcastChannel`、`RTCPeerConnection` | stub | `crypto.getRandomValues` はバッファを埋めず、ほかは何もしない。 |
| 未定義 | `XMLHttpRequest`、`Worker`、`matchMedia`、`history`、`getComputedStyle`、`URL`、`URLSearchParams`、`Blob`、`File`、`FileReader`、`TextEncoder`、`TextDecoder`、`btoa`、`atob` | absent | |

## 埋め込みとホスト API

| 機能 | 状態 | 備考 |
|---|---|---|
| ワンショットレンダリング | works | `aris_render::render_html(html, &RenderConfig)` は RGBA の `Frame` を返し、`Frame::save_ppm` が PPM を書き出す。`render_html` の例は `render_html_with_font` を使っています。同じ描画ですが、kei 互換のフォールバックはありません。 |
| フレームバッファ出力 | works | `FbDevBackend::present` が `Frame` を `/dev/fb0` に書き込む。 |
| ホストが入力を注入する長命ドキュメント | planned | 今日、フレームをまたいでドキュメントを所有しているのはデモブラウザのシェルだけである。 |
| provider レジストリ（アプリケーションが登録する機能） | planned | それが存在するまでは上記のスタブが残り、**never** のものは単に欠落している。 |

## コンポーネントホスティング（WIT）

| 機能 | 状態 | 備考 |
|---|---|---|
| `wasm32-wasip2` コンポーネントを一度実行し、その HTML をラスタライズする | works | `aris-wasm` を、`tairitsu-ssr` 経由で。 |
| イベントをコンポーネントに返す | planned | |

## デモブラウザのシェル

`aris_browser` は参照用のシェルであり、製品ではない。アドレスバー、タブ、戻る / 進む / 再読み込み、
HTTP(S) と `file://` の読み込み、テキスト入力、ページ内検索、ズーム、コンテキストメニュー、ステータス
バー、セッション復元。そのネットワーク、Cookie、セッションストレージはシェルに属する。既知の欠陥が
1 つある。`<head>` 内のスタイルシートの読み込みが失敗すると、シェルは決してその失敗をドキュメントに
報告しないため、ページは空白のままになる。

## CSS 互換性

- **上流で決まる。** ARIS は独自の互換レイヤを一切加えない——プレフィックス処理も quirks モードも
  ない。何がパースされるかは、stylo の servo ビルド（Blitz のクレートとして提供される）が受け付け
  るものと同じである。
- **そのビルドに含まれないレガシー機能**：quirks モード、旧来の `-webkit-box` flexbox モデル、
  `-webkit-line-clamp`、`-webkit-text-size-adjust`、
  `-webkit-font-smoothing`、旧来の `image-rendering` 値。これらに依存するページはそのスタイルを
  失う——これは設計によるものである。
- **今もパースされるベンダープレフィックス付きエイリアス**：stylo の servo ビルドは一連のエイリアス
  （`-webkit-*`、`-moz-*`、および `word-wrap` のようないくつかのプレフィックスなしの旧名）を携えて
  いる。各エイリアスは標準プロパティとその設定を共有するため、両者を別々に無効にすることはできず、
  ARIS はエイリアスが存在しないふりもしない。それらに依存しないこと。上流の都合であり、上流の更新
  で消えるかもしれない。

## チェックによる強制

エンジンのソースに、ベンダー接頭辞付きの JS 識別子（大文字が続く `webkit` / `moz` / `ms` 接頭辞、先頭大文字の旧式、`oCancel` 系、`attachEvent`）やベンダー CSS 接頭辞トークン（`-webkit-`、`-moz-`、`-ms-`、`-o-`、`-khtml-`、`-apple-`）が含まれるとき、`scripts/check_capabilities.py` は失敗します。また、マニフェストがスクリプトの `NEVER` リスト（上の `never` の例に Payment Request を加えたもの）に名前がある feature、オプション依存、モジュールを公開しているとき、あるいはある標準 API のスタブの設置箇所が `STUB_DEBT` テーブルの記録より多くなったとき（このテーブルは減ることしかできません）も失敗します。このコマンドはまず自己テストを実行し、CI と `tests/run_all.py` から実行されます。
