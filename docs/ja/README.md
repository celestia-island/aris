<p align="center"><img src="https://raw.githubusercontent.com/celestia-island/celestia-island.github.io/main/res/logos/aris.webp" alt="ARIS" width="240" /></p>

<h1 align="center">ARIS</h1>

<p align="center"><strong>純 Rust のレンダリングエンジンであり、WASM コンポーネントのネイティブホスト。</strong></p>

<div align="center">

[![License: SySL-1.0](https://img.shields.io/badge/License-SySL--1.0-blue.svg)](https://sysl.celestia.world)

</div>

<div align="center">

[English](../../README.md) ·
[简体中文](../zh-Hans/README.md) ·
[繁體中文](../zh-Hant/README.md) ·
**日本語** ·
[한국어](../ko/README.md) ·
[Français](../fr/README.md) ·
[Español](../es/README.md) ·
[Русский](../ru/README.md) ·
[العربية](../ar/README.md)

</div>

## ARIS とは

ARIS は HTML と CSS を純 Rust でピクセルに変換し、**パッケージ化されたローカルアプリケーション**
がその上に構築されるランタイムへと形を整えつつあります。すなわち、WASM コンポーネント（WIT）の
ネイティブホストであり、コンポーネントが生み出すものをレンダリングします。

これは**汎用ブラウザではなく**、汎用ブラウザを置き換えようともしていません（プロジェクトの裁定、
2026-11-30）。

- 一級のアプリケーションモデルは **WASM コンポーネント**です。HTML と JavaScript は任意の
  ブリッジ（`js` フィーチャー）にすぎず、製品ではありません。
- 周辺的なブラウザ機能——Web Bluetooth / WebUSB、Service Workers、ハードウェアアクセラレーション
  3D、ベンダー独自または非標準のインターフェース——は**エンジンによって実装されません**。
  アプリケーションはそれらに対してネイティブコードを書くか、ホスト provider をエンジンに登録します
  （provider レジストリは計画中です。それが存在するまでは、そうした API はスクリプトから単に欠落
  しています）。
- 対象とするのは最新の標準的なインターフェース面だけです。quirks モードはなく、旧式のインターフェースをここで追加することもありません。現在のビルドが実際に備えているもの——stylo の servo ビルドが同梱するベンダーエイリアスを含め——は[ケイパビリティサーフェス](./architecture/capabilities.md)に記載されており、ここで変更されるものではありません。

## Servo との関係

Servo は SpiderMonkey（C++）、WebRender（C++/SWGL）、そして巨大なコンポーネント依存グラフを抱えています。ARIS は servo の最も優れた部分——純 Rust の HTML/CSS フロントエンド（html5ever、stylo、cssparser、selectors）——を採用し、JavaScript、ラスタライズ、WASM の各層を純 Rust の代替で再構築しています。

| Servo コンポーネント | ARIS の代替 | 理由 |
|---------------------|------------|------|
| SpiderMonkey (C++) | boa_engine | 純 Rust、C++ ビルド不要 |
| WebRender + SWGL (C++) | vello_cpu | 純 Rust CPU ラスタライズ |
| components/script | Boa ブリッジ | SpiderMonkey 結合なし |
| — | wasmtime | WASM Component Model, WASI |

## リポジトリの中身

| 部分 | 場所 | 状態 |
|---|---|---|
| レンダリングエンジン | `aris-render`（ライブラリ） | **動作します。** HTML → CSS → レイアウト → テキスト → ピクセル、すべて Rust で。ワンショットのレンダラとして埋め込めます。 |
| デモブラウザ | `aris_browser` バイナリ | **デモとしては動作します。** エンジンを動かすための参照用デスクトップシェル（アドレスバー、タブ、ページ内検索、ズーム、コンテキストメニュー）。製品ではありません。 |
| スクリプトブリッジ | `js` フィーチャー有効の `aris-render`、`aris-js` | **部分的です。** 手書きの DOM ブリッジを伴う Boa で `<script>` を実行します。DOM とイベント API の一部が動作し、いくつかの Web API はスタブ、多くは欠落しています。 |
| コンポーネントローダ | `aris-wasm` | **ワンショットです。** `wasm32-wasip2` コンポーネントを一度だけ実行し、それが生成した HTML をラスタライズします。イベントはまだコンポーネントに返されません。 |
| ファームウェア | `firmware/` —— 第二の独立した Cargo ワークスペース | ゲートウェイボックスのスーパーバイザ（`aris-core`）と kei ABI 互換レイヤ（`aris-abi`）。どちらの方向にも Cargo 依存はありません。 |

API ごとの実際の状況は[ケイパビリティサーフェス](./architecture/capabilities.md)にあります。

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

## ビルドと実行

前提条件：Rust 1.91 以降。デフォルトのフィーチャーには fontconfig の開発用ヘッダーと
`pkg-config` が必要です（Debian/Ubuntu：`sudo apt install libfontconfig-dev pkg-config`）。
デモブラウザはさらに、Linux で winit が要求するシステムライブラリ
（`libx11-dev`、`libxkbcommon-dev`、`libwayland-dev`）も必要です。

```bash
# Render an HTML file to a PPM image — no window, no network, no framebuffer
cargo run -p aris-render --example render_html -- page.html out.ppm

# Demo browser in a desktop window (needs a graphical session)
cargo run -p aris-render --features "winit js" --bin aris_browser -- https://example.com

# Run a WASM component once and rasterize the HTML it produced
cargo run -p aris-wasm --bin render_wasm -- path/to/component.wasm out.ppm
```

`render_wasm` は `tairitsu-browser:full` world に対してビルドされたコンポーネントを想定して
います。リポジトリは `tests/fixtures/tairitsu_website.wasm` に 1 つ同梱していますが、それはテスト
入力であって動作するデモではありません。今日のホストでは、そのコンポーネントは自身の HTML を
出力した後にトラップし、画像はほとんど空白になります（このバイナリは独自の非黒ピクセル 1%
しきい値に基づいて終了コード 2 で終了します）。

### エンジンを埋め込む

```rust
use aris_render::{render_html, RenderConfig};

let frame = render_html(
    "<h1>Hello</h1>",
    &RenderConfig { width: 800, height: 600, scale: 1.0 },
)?;
frame.save_ppm("out.ppm")?;
```

今日の時点ではワンショットのレンダラです。RGBA バッファを返し、ドキュメントは保持しません。
ホストが入力を注入する長命のドキュメントハンドルと、コンポーネント向けのホスト API が次の作業です
——[アーキテクチャ](./architecture/overview.md)を参照してください。

## 一段落でまとめた現状

HTML/CSS のレンダリングとデモブラウザは動作します。スクリプトブリッジは縮小しつつある部分集合で、
既知の欠落があります。たとえば `requestAnimationFrame` は同期的なスタブであり、`clearTimeout` は
存在せず、`innerHTML` への代入は何もしません。コンポーネントホスティングは一度だけレンダリングし、
まだイベントを配送しません。独自のチェックの数値は
[適合性レポート](../guides/conformance-report.md)にあり、
[WPT レポート](../guides/wpt-report.md)は直近の計測を行ったコミットと日付を記しています。

## ドキュメント

- [アーキテクチャ概要](./architecture/overview.md)
- [ケイパビリティサーフェス](./architecture/capabilities.md)
- [ビルドガイド](./build/quickstart.md)
- [適合性レポート](../guides/conformance-report.md) · [WPT レポート](../guides/wpt-report.md)

## ライセンス

SySL-1.0（Synthetic Source License）。詳細は [LICENSE](../../LICENSE) または
[SySL のウェブサイト](https://sysl.celestia.world)を参照してください。
