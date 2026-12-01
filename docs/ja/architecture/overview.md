# アーキテクチャ

ARIS は WASM コンポーネントのネイティブホストへと姿を変えつつある、純 Rust のレンダリング
エンジンです。このページでは、今日リポジトリに存在するものと、その継ぎ目がどこにあるかを
述べます。どの Web API が動作するかは、別途[ケイパビリティサーフェス](./capabilities.md)で
追跡しています。

## レンダリングパイプライン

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

| 層 | クレート | 到達経路 |
|---|---|---|
| HTML パース | html5ever | Blitz（`blitz-html`） |
| CSS カスケード | stylo | Blitz（`blitz-dom`） |
| レイアウト | taffy | Blitz（`stylo_taffy`） |
| テキストシェイピング | parley | Blitz（`blitz-paint`） |
| ラスタライズ | Vello CPU | `anyrender_vello_cpu`、`blitz-paint` が描画 |
| JavaScript | boa_engine | 直接 |
| WASM | wasmtime | `tairitsu-ssr` |

ARIS 自身のコードは接着剤です。Boa から DOM へのブリッジ、ウィンドウとフレームバッファの
シェル、コンポーネントローダ、そしてフォントとドキュメントの設定の組み上げです。

## パッケージ構成

| クレートまたはディレクトリ | 役割 |
|---|---|
| `packages/render` —— `aris-render` | エンジン。レンダリングパイプライン、Boa ブリッジ（`js` フィーチャー）、フレームバッファバックエンド、デモブラウザのシェル（`winit` フィーチャー）、`render_html` の例、およびテスト用バイナリ。 |
| `packages/js` —— `aris-js` | `render_html_with_js` が使う、最小限のワンショットのスクリプト事前パス。 |
| `packages/wasm` —— `aris-wasm` | コンポーネントローダ。コンポーネントを一度実行し、その HTML をレンダラに渡す。 |
| `firmware/` | 第二の独立した Cargo ワークスペース。`core`（`aris-core` ゲートウェイスーパーバイザ）と `abi`（`aris-abi` kei ABI 互換レイヤ）。エンジンとの間に Cargo 依存はなく、`tests/unit/test_workspace_layout.py` がそれを固定している。 |

リポジトリルートの `Cargo.toml` がエンジンのワークスペースです。ファームウェアのワークスペースは
`firmware/` の下に独自のマニフェストとロックファイルを持ちます。

## エンジンの 3 つの駆動方法

### 埋め込み（ライブラリ）

```rust
use aris_render::{render_html, RenderConfig};

let frame = render_html("<h1>Hello</h1>", &RenderConfig { width: 800, height: 600, scale: 1.0 })?;
frame.save_ppm("out.ppm")?;
```

これはワンショットのレンダラです。RGBA バッファを返し、ドキュメントは保持しません。
`render_html` は kei 互換の経路です。パースやレイアウトが panic した場合にはエラーではなく
プレースホルダのフレームを返しますが、それ以降の描画段階での panic はプロセスを中止させます。長命のドキュメントハンドルも、入力を注入する API もまだ
ありません。

### デモブラウザ（`aris_browser`）

シェルは winit のウィンドウを所有し、HTTP(S) または `file://` でページを読み込み、ポインタと
キーボードのイベントをドキュメントに流し込み、ページのスクリプトを実行して描画します。その
ネットワーク、Cookie、セッションストレージはエンジンではなくシェルに属します。これはエンジンを
動かすために存在するものであり、製品ではありません。

### コンポーネントローダ（`aris-wasm`）

`tairitsu-ssr` が `tairitsu-browser:full` world に対して `wasm32-wasip2` コンポーネントを
インスタンス化し、`lifecycle::start` を呼び、得られた HTML をレンダラに渡します。ワンショットで
あり、何もコンポーネントには返されません。

## 既知の制限

- **- **リサイズしてもドキュメントは保持されます。** デモブラウザはドキュメントを再構築せず、新しいジオメトリ・スケール・ズームを既存のドキュメントに反映します。ページのグローバル、登録済みリスナー、フォームの値、スクロール位置はリサイズやズームの後も保持されます。リロードは従来どおりドキュメントを再構築し、スクリプトを再実行します。
- **スクリプトブリッジはツリーのミラーです。** JS オブジェクトが実際のノードの代わりに立ち、
  変更はその後ツリーに再生されます。欠陥のほとんどはこのミラーに潜んでいます。具体的な欠落は
  [ケイパビリティサーフェス](./capabilities.md)に列挙されています。
- **スタイルシートの失敗はページを空白にします。** デモシェルはリソースの読み込み失敗を
  ドキュメントに報告して戻さないため、`<head>` のスタイルシートを取得できないページは決して
  レンダリングされません。
- **`render_test` と `render_lagrange` はデフォルトで `/dev/fb0` に提示します**（それが存在する
  場合）。ファイルへのヘッドレス出力には `render_html` の例を使ってください。

## 方向性

裁定された方向性は、エンジンを WASM コンポーネントのネイティブホストにすることです。すなわち、
ホストがイベントを注入する長命のドキュメント、WIT ホストの実装、そしてアプリケーションが登録
する機能だけがスクリプトから見えるようにする provider レジストリです。ケイパビリティサーフェスに
列挙された偽物のスタブは、その途中で取り除かれる予定です。作業はこのリポジトリの外にある
プロジェクト台帳で追跡されています。
