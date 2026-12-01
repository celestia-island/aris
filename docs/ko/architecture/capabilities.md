# 케이퍼빌리티 서피스

엔진이 오늘 구현하는 웹 기능, 흉내만 내는 기능, 그리고 결코 담지 않을 기능을 정리합니다.
모든 행은 현재 `master`를 서술하며 소스와 대조해 확인할 수 있습니다. 이 문서는 손으로
유지되며 스크립트 브리지는 매일 바뀝니다. 행과 코드가 어긋날 때는 코드가 이깁니다 —
해당 문제를 보여 주는 명령과 함께 이슈를 열어 주세요. 스크립트 브리지 행들은 마지막으로 `master`의 `906798f`(2026-12-01)에서 확인했으며, 읽기는 같은 스크립트 실행 안에서와 다시 바인딩한 뒤에 모두 이루어졌습니다.

## 정책

| 상태 | 의미 | 예시 |
|---|---|---|
| **works** | 구현되어 있으며, 엔진이 다루는 경우에 대해 표준이 규정한 대로 동작합니다. | HTML 파싱, CSS 캐스케이드와 레이아웃, 트리 변형 |
| **partial** | 구현되어 있지만 표준보다 좁은 범위에 그칩니다. | `:first-child` / `:last-child` 이외의 의사 클래스를 다루지 않는 `querySelector` |
| **stub** | 페이지가 예외를 던지지 않도록 스크립트에 존재하지만, 표준이 규정한 일을 하지 않습니다. 이것들은 제거가 예정되어 있습니다. 목표는 "호스트 provider가 등록되지 않는 한 존재하지 않음"입니다. | `fetch`, `WebSocket`, `localStorage` |
| **broken** | 스크립트에 존재하지만 해당 행이 설명하는 대로 잘못 동작합니다. 표준 API의 스텁도 아니고 제거 예정도 아닙니다. | 이미 문서에 있는 요소에 대한 `className` / `classList` 쓰기, `el.id = …` |
| **absent** | 아예 정의되어 있지 않습니다. 스크립트는 `ReferenceError`를 받습니다. | `XMLHttpRequest`, `Worker`, `URL` |
| **provider**(계획됨) | 엔진은 트레이트만 정의하고, 애플리케이션이 구현을 등록하며, 그 뒤에야 스크립트가 그 API를 봅니다. | 네트워킹, 스토리지, 기기 접근 |
| **never** | 어떤 상태로도 엔진에 구현되지 않습니다. 애플리케이션이 대신 네이티브 코드를 작성합니다. | Service Workers, WebRTC, WebGL / WebGPU, Web Bluetooth / WebUSB, 벤더 전용 인터페이스 |

## 렌더링

| 기능 | 상태 | 비고 |
|---|---|---|
| HTML 파싱 | works | html5ever, Blitz 크레이트를 통해. |
| CSS 캐스케이드, 레이아웃, 텍스트, 래스터화 | works | stylo, taffy, parley, Vello CPU — 모두 Rust이며 모두 Blitz（parley는 `blitz-paint`를 거침）를 통해 접근합니다. CPU 래스터화만 있으며 GPU 경로는 없습니다. |
| quirks 모드 | never | 엔진은 언제나 no-quirks 모드로 동작합니다. |
| SVG 콘텐츠 | works | `offline_svg_test`로 검증합니다. |
| `<img>`의 래스터 이미지 | — | 이 저장소의 어떤 테스트도 다루지 않으며, 이 문서는 어느 쪽으로도 주장하지 않습니다. |
| 스크립트에서의 Canvas 2D | partial | `fillRect`, `strokeRect`, `clearRect`, `fillStyle`. 스크립트에서 닿을 수 있는 것은 그것뿐입니다. 경로, 변환, `strokeStyle`은 없습니다. |
| WebGL / WebGPU | never | `getContext('webgl')`은 현재 메서드가 아무 일도 하지 않는 스텁을 반환합니다. |
| 하드웨어 가속 3D | never | 위와 같습니다. |

## 스크립트 브리지(`js` 피처)

스크립트는 손으로 작성한 DOM 브리지를 상대로 Boa에서 실행됩니다. JS 객체가 실제 트리를
비추고, 변경 사항은 그 뒤 트리 위로 재생됩니다. 아래의 격차들은 바로 그 거울에서 비롯됩니다.

| 영역 | API | 상태 | 비고 |
|---|---|---|---|
| 문서 질의 | `getElementById`, `getElementsByTagName`, `getElementsByClassName` | works | |
| | `querySelector`, `querySelectorAll` | partial | 단일 `#id`, `.class`, 태그 이름, `*`에 더해 그것들을 `[attr]` / `[attr="v"]`와 조합한 복합 선택자(`div#h.cls`), 공백 자손 결합자(`body div`), 자식 결합자(`div > p`, 공백 없이 쓴 `div>p`도 같음), 인접 형제 결합자(`h1 + p`), 일반 형제 결합자(`h1 ~ p`), 쉼표로 나눈 선택자 목록(`div, p` — 각 분기의 합집합을 문서 순서로, 중복 없이 반환), 구조 의사 클래스 `:first-child` / `:last-child`를 이해합니다. 따옴표로 감싼 속성 값 안의 공백과 쉼표는 값의 일부로 취급합니다(`[title="a b"]`, `[title="a,b"]`). 그 밖의 의사 클래스(`:nth-child(2)`, `:hover`, `:not(…)`)는 아무것도 일치시키지 못합니다. 마찬가지로 콜론을 포함하는 `id`나 `class`는 이러한 복합 선택자에서 아무것도 일치시키지 못하며(콜론은 알 수 없는 의사 클래스로 읽히는 표준에 맞는 동작입니다), 그런 요소는 `getElementById`나 속성 형식 `[id="a:b"]`로 접근합니다. 요소 쪽 `matches()` / `closest()`는 자체 더 단순한 파서를 유지하며, 쉼표 목록과 `:not()`은 동작하지만 결합자와 구조 의사 클래스는 동작하지 않습니다. 속성 선택자도 같은 실행 안의 쓰기를 따릅니다. `setAttribute`와 `removeAttribute`가 선택자의 속성 목록을 동기화하므로, `[attr]`은 같은 실행 안에서 쓰이거나 변경되거나 제거된 값을 봅니다. `id`나 `class`를 제거하면 전용 스냅샷 필드도 함께 정리되어 `#id` / `.class`도 같은 실행 안에서 더 이상 일치하지 않습니다. |
| 트리 변형 | `createElement`, `createTextNode`, `createComment`, `createDocumentFragment`, `appendChild`, `insertBefore`, `append`, `prepend`, `removeChild`, `replaceChild`, `before`, `after`, `replaceWith` | works | 변경 사항이 렌더링되는 트리에 도달합니다. |
| 속성 | `setAttribute`, `getAttribute`, `removeAttribute`, `hasAttribute` | partial | 이미 문서에 있는 요소에 `setAttribute('class', …)`를 쓰면 렌더링되는 트리에 이전 속성이 남은 채 옆에 두 번째 속성이 추가됩니다. 읽기마다 '현재 값'에 대한 답이 서로 다르고, 다시 바인딩한 뒤에는 답이 바뀝니다. `removeAttribute`는 트리에서 아무것도 지우지 않습니다. 호출한 핸들은 지워졌다고 보고하지만 다른 읽기에서는 여전히 찾을 수 있습니다. |
| | `el.className = …`, `classList.add` / `remove` / `toggle` | broken | 이 쓰기는 스크립트의 핸들 객체에만 남습니다. 같은 핸들로 읽으면 새 값, 새로 조회한 핸들이나 다시 바인딩한 뒤에 읽으면 이전 값이 반환되며 렌더링되는 트리에는 아무것도 반영되지 않습니다. 새로 만든 요소에서는 `className`이 `appendChild` 전후 어느 쪽이든 사라지고, `appendChild` 후의 `setAttribute('class', …)`는 트리에 반영됩니다. |
| | 이미 문서에 있는 요소에 대한 `el.id = …` | broken | 같은 스크립트 실행 안에서는 조회가 새 값을 따릅니다. 다시 바인딩한 뒤에는 id 인덱스가 트리에서 다시 만들어지며 이전 값이 다시 조회됩니다. |
| 텍스트 | `textContent`(읽기와 쓰기), `Text`와 `Comment`의 `CharacterData` 메서드 | works | |
| | `innerHTML`, `outerHTML` | partial | 읽기 쪽은 트리를 직렬화합니다. **`innerHTML`에 대입하면 아무 일도 일어나지 않습니다.** |
| 스타일 | `el.style.cssText`, `setAttribute('style', …)` | works | `el.style.color` 같은 속성 단위 쓰기는 지원되지 않습니다. |
| 이벤트 | `Event`, `CustomEvent`, `EventTarget`, `addEventListener`(캡처와 버블, 유형마다 여러 핸들러), `dispatchEvent`, `stopPropagation`, `preventDefault` | partial | `dispatchEvent`는 대상 자신의 리스너만 실행합니다. `bubbles: true`여도 조상으로 전파되지 않으며, 체인을 따라가는 것은 브라우저 자체의 클릭 경로뿐입니다. 데모 브라우저는 포인터와 키보드 이벤트를 문서에 전달합니다. |
| 타이머 | `setTimeout`, `setInterval` | partial | 콜백은 호스트가 런타임을 펌프할 때 실행됩니다. **`clearTimeout`도 `clearInterval`도 없습니다**. |
| | `requestAnimationFrame` | stub | 타임스탬프 `0`으로 콜백을 동기적으로 호출합니다. 다음 프레임을 요청하는 콜백은 끝없이 재귀합니다. |
| | `performance.now()` | stub | 언제나 `0`입니다. |
| 콘솔 | `console.log` / `info` / `warn` / `error` | works | 로그로 전달됩니다. |
| 네트워킹 | `fetch`, `WebSocket` | stub | `fetch`는 동기적으로 해결된 객체를 반환하며, 그 `status: 0`에 본문은 비어 있고 아무것도 보내지 않습니다. `new WebSocket(…)`는 메서드 없는 빈 객체를 반환합니다. 아무것도 전송되지 않습니다. |
| 스토리지 | `localStorage`, `sessionStorage`, `indexedDB` | stub | 모든 스토리지 메서드가 `null`을 반환하며 아무것도 저장되지 않습니다. |
| 기기와 미디어 | `navigator.mediaDevices.getUserMedia`, `navigator.serviceWorker` | stub | 아무것도 하지 않습니다. |
| 옵저버 | `ResizeObserver`, `IntersectionObserver`, `MutationObserver` | stub | 콜백이 결코 발생하지 않습니다(`MutationObserver`는 클래스 이름 문자열만 비교합니다). |
| 기타 | `crypto`, `BroadcastChannel`, `RTCPeerConnection` | stub | `crypto.getRandomValues`는 버퍼를 채우지 않고, 나머지는 아무 일도 하지 않습니다. |
| 정의되지 않음 | `XMLHttpRequest`, `Worker`, `matchMedia`, `history`, `getComputedStyle`, `URL`, `URLSearchParams`, `Blob`, `File`, `FileReader`, `TextEncoder`, `TextDecoder`, `btoa`, `atob` | absent | |

## 임베딩과 호스트 API

| 기능 | 상태 | 비고 |
|---|---|---|
| 일회성 렌더링 | works | `aris_render::render_html(html, &RenderConfig)`가 RGBA `Frame`을 반환하며, `Frame::save_ppm`이 PPM을 씁니다. `render_html` 예제는 `render_html_with_font`를 사용합니다. 같은 렌더링이지만 kei 폴백은 없습니다. |
| 프레임버퍼 출력 | works | `FbDevBackend::present`가 `Frame`을 `/dev/fb0`에 씁니다. |
| 호스트가 입력을 주입하는 장수명 문서 | planned | 오늘날 프레임을 넘겨 문서를 소유하는 것은 데모 브라우저 셸뿐입니다. |
| provider 레지스트리(애플리케이션이 등록하는 기능) | planned | 그것이 존재하기 전까지 위의 스텁은 남고, **never**에 속한 것은 그저 존재하지 않습니다. |

## 컴포넌트 호스팅(WIT)

| 기능 | 상태 | 비고 |
|---|---|---|
| `wasm32-wasip2` 컴포넌트를 한 번 실행하고 그 HTML을 래스터화하기 | works | `aris-wasm`, `tairitsu-ssr`을 통해. |
| 이벤트를 컴포넌트로 되돌려 전달하기 | planned | |

## 데모 브라우저 셸

`aris_browser`는 참조용 셸이지 제품이 아닙니다. 주소 표시줄, 탭, 뒤로 / 앞으로 / 새로 고침,
HTTP(S)와 `file://` 로딩, 텍스트 입력, 페이지 내 찾기, 확대/축소, 컨텍스트 메뉴, 상태 표시줄,
세션 복원. 그 네트워킹, 쿠키, 세션 스토리지는 셸에 속합니다. 알려진 결함 하나: `<head>`의
스타일시트가 로드에 실패하면 셸이 그 실패를 문서로 결코 보고하지 않기 때문에 페이지가 빈 채로
남습니다.

## CSS 호환성

- **업스트림이 결정합니다.** ARIS는 자체 호환 계층을 전혀 더하지 않습니다 — 프리픽스 처리도,
  quirks 모드도 없습니다. 무엇이 파싱되는지는 Blitz 크레이트로 배포되는 stylo의 servo 빌드가
  받아들이는 것과 같습니다.
- **그 빌드에 없는 레거시 기능**: quirks 모드, 옛 `-webkit-box` flexbox 모델,
  `-webkit-line-clamp`, `-webkit-text-size-adjust`,
  `-webkit-font-smoothing`, 옛 `image-rendering` 값. 이것들에 의존하는 페이지는 그 스타일을
  잃습니다 — 설계상 그렇습니다.
- **지금도 파싱되는 벤더 프리픽스 별칭**: stylo의 servo 빌드는 일련의 별칭(`-webkit-*`,
  `-moz-*`, 그리고 `word-wrap` 같은 몇 가지 프리픽스 없는 옛 이름)을 담고 있습니다. 각 별칭은
  표준 속성과 그 환경 설정을 공유하므로 둘을 따로 끌 수 없고, ARIS는 별칭이 없는 척하지도
  않습니다. 이것들에 의존하지 마세요. 업스트림의 일이며 업스트림 갱신과 함께 사라질 수
  있습니다.

## 검사로 강제됨

엔진 소스에 벤더 접두사가 붙은 JS 식별자(대문자가 뒤따르는 `webkit` / `moz` / `ms` 접두사, 첫 글자가 대문자인 옛 형태, `oCancel` 계열, `attachEvent`)나 벤더 CSS 접두사 토큰(`-webkit-`, `-moz-`, `-ms-`, `-o-`, `-khtml-`, `-apple-`)이 있으면 `scripts/check_capabilities.py`가 실패합니다. 매니페스트가 스크립트의 `NEVER` 목록(위 `never` 예시에 Payment Request를 더한 것)에 이름이 있는 feature, 선택적 의존성, 모듈을 노출하거나, 어떤 표준 API의 스텁 설치 지점이 `STUB_DEBT` 표의 기록보다 많아지면(이 표는 줄어들기만 할 수 있습니다) 역시 실패합니다. 이 명령은 먼저 자체 셀프테스트를 실행하며 CI와 `tests/run_all.py`에서 실행됩니다.
