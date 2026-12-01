# 아키텍처

ARIS는 WASM 컴포넌트를 위한 네이티브 호스트로 탈바꿈하고 있는 순수 Rust 렌더링
엔진입니다. 이 문서는 오늘 저장소에 존재하는 것과 그 이음매가 어디에 있는지를 설명합니다.
어떤 웹 API가 동작하는지는 별도로 [케이퍼빌리티 서피스](./capabilities.md)에서 추적합니다.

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

| 계층 | 크레이트 | 접근 경로 |
|---|---|---|
| HTML 파싱 | html5ever | Blitz(`blitz-html`) |
| CSS 캐스케이드 | stylo | Blitz(`blitz-dom`) |
| 레이아웃 | taffy | Blitz(`stylo_taffy`) |
| 텍스트 셰이핑 | parley | Blitz(`blitz-paint`) |
| 래스터화 | Vello CPU | `anyrender_vello_cpu`, `blitz-paint`가 그립니다 |
| JavaScript | boa_engine | 직접 |
| WASM | wasmtime | `tairitsu-ssr` |

ARIS 자신의 코드는 접착제입니다. Boa에서 DOM으로의 브리지, 윈도우와 프레임버퍼 셸,
컴포넌트 로더, 그리고 폰트와 문서 설정의 조립입니다.

## 패키지 구성

| 크레이트 또는 디렉터리 | 역할 |
|---|---|
| `packages/render` — `aris-render` | 엔진. 렌더링 파이프라인, Boa 브리지(`js` 피처), 프레임버퍼 백엔드, 데모 브라우저 셸(`winit` 피처), `render_html` 예제와 테스트 바이너리. |
| `packages/js` — `aris-js` | `render_html_with_js`가 쓰는 최소한의 일회성 스크립트 사전 처리. |
| `packages/wasm` — `aris-wasm` | 컴포넌트 로더. 컴포넌트를 한 번 실행하고 그 HTML을 렌더러에 넘깁니다. |
| `firmware/` | 두 번째의 독립적인 Cargo 워크스페이스. `core`(`aris-core` 게이트웨이 슈퍼바이저)와 `abi`(`aris-abi` kei ABI 호환 계층). 엔진과의 사이에 Cargo 의존성이 없으며, `tests/unit/test_workspace_layout.py`가 그것을 고정합니다. |

저장소 루트의 `Cargo.toml`이 엔진 워크스페이스입니다. 펌웨어 워크스페이스는 `firmware/`
아래에 자체 매니페스트와 록 파일을 가지고 있습니다.

## 엔진을 구동하는 세 가지 방법

### 임베딩(라이브러리)

```rust
use aris_render::{render_html, RenderConfig};

let frame = render_html("<h1>Hello</h1>", &RenderConfig { width: 800, height: 600, scale: 1.0 })?;
frame.save_ppm("out.ppm")?;
```

이것은 일회성 렌더러입니다. RGBA 버퍼를 반환하고 문서는 보관하지 않습니다. `render_html`은
kei 호환 경로입니다. 파싱이나 레이아웃이 panic하면 오류 대신 자리 표시자 프레임을 반환하지만, 그 이후의 페인팅 단계에서 panic하면 프로세스가 중단됩니다. 장수명 문서
핸들도, 입력을 주입하는 API도 아직 없습니다.

### 데모 브라우저(`aris_browser`)

셸은 winit 윈도우를 소유하고, HTTP(S) 또는 `file://`로 페이지를 로드하며, 포인터와 키보드
이벤트를 문서로 흘려보내고, 페이지 스크립트를 실행하고 그립니다. 그 네트워킹, 쿠키, 세션
스토리지는 엔진이 아니라 셸에 속합니다. 이것은 엔진을 시험해 보기 위해 존재하며, 제품이
아닙니다.

### 컴포넌트 로더(`aris-wasm`)

`tairitsu-ssr`이 `tairitsu-browser:full` world에 대해 `wasm32-wasip2` 컴포넌트를
인스턴스화하고 `lifecycle::start`를 호출한 뒤, 나온 HTML을 렌더러에 넘깁니다. 일회성이며,
아무것도 컴포넌트로 되돌려 전달되지 않습니다.

## 알려진 제한

- **- **크기 조정은 문서를 유지합니다.** 데모 브라우저는 문서를 다시 빌드하지 않고 새 지오메트리·배율·줌을 기존 문서에 반영합니다. 페이지 전역, 등록된 리스너, 폼 값, 스크롤 위치가 크기 조정이나 줌 후에도 유지됩니다. 새로고침은 여전히 문서를 다시 빌드하고 스크립트를 재실행합니다.
- **스크립트 브리지는 트리를 비춥니다.** JS 객체가 실제 노드를 대신하고, 변경 사항은 그 뒤
  트리 위로 재생됩니다. 결함 대부분이 그 거울에 있습니다. 구체적인 격차는
  [케이퍼빌리티 서피스](./capabilities.md)에 나열되어 있습니다.
- **스타일시트 실패는 페이지를 빈 채로 남깁니다.** 데모 셸은 리소스 로드 실패를 문서로
  되돌려 보고하지 않으며, 그래서 `<head>`의 스타일시트를 가져올 수 없는 페이지는 결코
  렌더링되지 않습니다.
- **`render_test`와 `render_lagrange`는 기본적으로 `/dev/fb0`에 표시합니다**(그것이 존재할
  때). 파일로의 헤드리스 출력에는 `render_html` 예제를 쓰세요.

## 방향

결정된 방향은 엔진을 WASM 컴포넌트를 위한 네이티브 호스트로 만드는 것입니다. 호스트가
이벤트를 주입하는 장수명 문서, WIT 호스트 구현, 그리고 애플리케이션이 등록한 기능만이
스크립트가 볼 수 있는 유일한 기능이 되게 하는 provider 레지스트리입니다. 케이퍼빌리티
서피스에 나열된 가짜 스텁은 그 과정에서 제거될 예정입니다. 작업은 이 저장소 밖의 프로젝트
장부에서 추적됩니다.
