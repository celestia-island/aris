<p align="center"><img src="https://raw.githubusercontent.com/celestia-island/celestia-island.github.io/main/res/logos/aris.webp" alt="ARIS" width="240" /></p>

<h1 align="center">ARIS</h1>

<p align="center"><strong>순수 Rust 렌더링 엔진이자 WASM 컴포넌트를 위한 네이티브 호스트.</strong></p>

<div align="center">

[![License: SySL-1.0](https://img.shields.io/badge/License-SySL--1.0-blue.svg)](https://sysl.celestia.world)

</div>

<div align="center">

[English](../../README.md) ·
[简体中文](../zh-Hans/README.md) ·
[繁體中文](../zh-Hant/README.md) ·
[日本語](../ja/README.md) ·
**한국어** ·
[Français](../fr/README.md) ·
[Español](../es/README.md) ·
[Русский](../ru/README.md) ·
[العربية](../ar/README.md)

</div>

## ARIS란 무엇인가

ARIS는 HTML과 CSS를 순수 Rust로 픽셀로 바꾸며, **패키징된 로컬 애플리케이션**이 그 위에
구축되는 런타임으로 다듬어지고 있습니다. 즉, WASM 컴포넌트(WIT)를 위한 네이티브
호스트로서, 컴포넌트가 만들어 내는 것을 렌더링합니다.

이것은 **범용 브라우저가 아니며**, 범용 브라우저를 대체하려 하지도 않습니다(프로젝트
결정, 2026-11-30):

- 일급 애플리케이션 모델은 **WASM 컴포넌트**입니다. HTML과 JavaScript는 선택적인
  브리지(`js` 피처)일 뿐이며, 제품 자체가 아닙니다.
- 주변적인 브라우저 기능 — Web Bluetooth / WebUSB, Service Workers, 하드웨어 가속 3D,
  벤더 전용 또는 비표준 인터페이스 — 은 **엔진이 구현하지 않습니다**. 애플리케이션은
  이를 위해 네이티브 코드를 작성하거나, 호스트 provider를 엔진에 등록합니다(provider
  레지스트리는 계획 중이며, 그것이 존재하기 전까지 그러한 API는 스크립트에서 그저
  없습니다).
- 대상은 현대의 표준 인터페이스 면만입니다. quirks 모드는 없고, 여기서 구식 인터페이스를 추가하지도 않습니다. 현재 빌드가 실제로 갖고 있는 것 — stylo의 servo 빌드에 포함된 벤더 별칭을 포함해 — 는 [케이퍼빌리티 서피스](./architecture/capabilities.md)에 적혀 있으며, 여기서 바뀌는 것이 아닙니다.

## Servo와의 관계

Servo는 SpiderMonkey(C++), WebRender(C++/SWGL), 방대한 컴포넌트 의존성 그래프를 묶고 있습니다. ARIS는 servo의 가장 뛰어난 부분인 순수 Rust HTML/CSS 프론트엔드(html5ever, stylo, cssparser, selectors)를 취하고, JavaScript, 래스터화, WASM 계층을 순수 Rust 대안으로 재구축합니다.

| Servo 컴포넌트 | ARIS 대안 | 이유 |
|---------------|----------|------|
| SpiderMonkey (C++) | boa_engine | 순수 Rust, C++ 빌드 불필요 |
| WebRender + SWGL (C++) | vello_cpu | 순수 Rust CPU 래스터화 |
| components/script | Boa 브릿지 | SpiderMonkey 결합 없음 |
| — | wasmtime | WASM Component Model, WASI |

## 저장소 구성

| 부분 | 위치 | 상태 |
|---|---|---|
| 렌더링 엔진 | `aris-render`(라이브러리) | **동작합니다.** HTML → CSS → 레이아웃 → 텍스트 → 픽셀까지 전부 Rust입니다. 일회성 렌더러로 임베딩할 수 있습니다. |
| 데모 브라우저 | `aris_browser` 바이너리 | **데모로는 동작합니다.** 엔진을 시험해 보기 위한 참조용 데스크톱 셸(주소 표시줄, 탭, 페이지 내 찾기, 확대/축소, 컨텍스트 메뉴)입니다. 제품이 아닙니다. |
| 스크립트 브리지 | `js` 피처를 켠 `aris-render`, `aris-js` | **부분적입니다.** 손으로 작성한 DOM 브리지를 갖춘 Boa로 `<script>`를 실행합니다. DOM과 이벤트 API의 일부가 동작하며, 여러 Web API는 스텁이고 많은 수가 없습니다. |
| 컴포넌트 로더 | `aris-wasm` | **일회성입니다.** `wasm32-wasip2` 컴포넌트를 한 번 실행하고 그것이 생성한 HTML을 래스터화합니다. 이벤트는 아직 컴포넌트로 전달되지 않습니다. |
| 펌웨어 | `firmware/` — 두 번째의 독립적인 Cargo 워크스페이스 | 게이트웨이 박스 슈퍼바이저(`aris-core`)와 kei ABI 호환 계층(`aris-abi`). 어느 방향으로도 Cargo 의존성이 없습니다. |

API별 실제 상황은 [케이퍼빌리티 서피스](./architecture/capabilities.md)에 있습니다.

## 렌더링 파이프라인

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

## 빌드와 실행

사전 요구 사항: Rust 1.91 이상. 기본 피처에는 fontconfig 개발 헤더와 `pkg-config`가
필요합니다(Debian/Ubuntu: `sudo apt install libfontconfig-dev pkg-config`). 데모
브라우저는 Linux에서 winit가 요구하는 시스템 라이브러리
(`libx11-dev`, `libxkbcommon-dev`, `libwayland-dev`)도 추가로 필요합니다.

```bash
# Render an HTML file to a PPM image — no window, no network, no framebuffer
cargo run -p aris-render --example render_html -- page.html out.ppm

# Demo browser in a desktop window (needs a graphical session)
cargo run -p aris-render --features "winit js" --bin aris_browser -- https://example.com

# Run a WASM component once and rasterize the HTML it produced
cargo run -p aris-wasm --bin render_wasm -- path/to/component.wasm out.ppm
```

`render_wasm`은 `tairitsu-browser:full` world에 맞춰 빌드된 컴포넌트를 기대합니다.
저장소는 `tests/fixtures/tairitsu_website.wasm`에 하나를 함께 제공하지만, 그것은 테스트
입력일 뿐 동작하는 데모가 아닙니다. 오늘날의 호스트에서는 그 컴포넌트가 자신의 HTML을
내보낸 뒤 트랩에 빠지고 이미지는 거의 비어 있게 나옵니다(이 바이너리는 자체적인 1% 비검정
임계값에 따라 종료 코드 2로 종료됩니다).

### 엔진 임베딩하기

```rust
use aris_render::{render_html, RenderConfig};

let frame = render_html(
    "<h1>Hello</h1>",
    &RenderConfig { width: 800, height: 600, scale: 1.0 },
)?;
frame.save_ppm("out.ppm")?;
```

오늘날 이것은 일회성 렌더러입니다. RGBA 버퍼를 반환하고 문서는 보관하지 않습니다. 호스트가
입력을 주입하는 장수명 문서 핸들과 컴포넌트를 위한 호스트 API가 다음 작업입니다 —
[아키텍처](./architecture/overview.md)를 참조하세요.

## 한 문단으로 요약한 현재 상태

HTML/CSS 렌더링과 데모 브라우저는 동작합니다. 스크립트 브리지는 점점 줄어드는 부분 집합이며
알려진 격차가 있습니다 — 예를 들어 `requestAnimationFrame`은 동기 스텁이고,
`clearTimeout`은 없으며, `innerHTML`에 대입하면 아무 일도 일어나지 않습니다. 컴포넌트
호스팅은 한 번 렌더링하고 아직 이벤트를 전달하지 않습니다. 자체 작성한 검사의 수치는
[적합성 보고서](../guides/conformance-report.md)에 있고,
[WPT 보고서](../guides/wpt-report.md)는 최근 측정을 수행한 커밋과 날짜를 명시합니다.

## 문서

- [아키텍처 개요](./architecture/overview.md)
- [케이퍼빌리티 서피스](./architecture/capabilities.md)
- [빌드 가이드](./build/quickstart.md)
- [적합성 보고서](../guides/conformance-report.md) · [WPT 보고서](../guides/wpt-report.md)

## 라이선스

SySL-1.0(Synthetic Source License). [LICENSE](../../LICENSE) 또는
[SySL 웹사이트](https://sysl.celestia.world)를 참조하세요.
