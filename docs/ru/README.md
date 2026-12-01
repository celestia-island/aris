<p align="center"><img src="https://raw.githubusercontent.com/celestia-island/celestia-island.github.io/main/res/logos/aris.webp" alt="ARIS" width="240" /></p>

<h1 align="center">ARIS</h1>

<p align="center"><strong>Движок рендеринга на чистом Rust и нативный хост для WASM-компонентов.</strong></p>

<div align="center">

[![License: SySL-1.0](https://img.shields.io/badge/License-SySL--1.0-blue.svg)](https://sysl.celestia.world)

</div>

<div align="center">

[English](../../README.md) ·
[简体中文](../zh-Hans/README.md) ·
[繁體中文](../zh-Hant/README.md) ·
[日本語](../ja/README.md) ·
[한국어](../ko/README.md) ·
[Français](../fr/README.md) ·
[Español](../es/README.md) ·
**Русский** ·
[العربية](../ar/README.md)

</div>

## Что такое ARIS

ARIS превращает HTML и CSS в пиксели на чистом Rust и складывается в среду исполнения, под которую строится **упакованное локальное приложение**: нативный хост для WASM-компонентов (WIT), который отрисовывает то, что они производят.

Это **не браузер общего назначения**, и он не пытается его заменить (решение проекта,
2026-11-30):

- Основная модель приложения — **WASM-компонент**. HTML и JavaScript — необязательный мост (функция `js`), а не продукт.
- Периферийные возможности браузера — Web Bluetooth / WebUSB, Service Workers, аппаратно-ускоренная 3D-графика, закрытые или нестандартные интерфейсы поставщиков — **движком не реализуются**. Для них приложение пишет нативный код или регистрирует в движке хостовый поставщик (реестр поставщиков запланирован; пока его нет, такие API просто отсутствуют в скрипте).
- Ориентация — только на современную стандартную поверхность: без режима quirks, без добавления унаследованных интерфейсов здесь. То, что текущая сборка реально несёт — включая псевдонимы поставщика из servo-сборки stylo — перечислено на [поверхности возможностей](./architecture/capabilities.md), а не меняется здесь.

## Связь с Servo

Servo включает SpiderMonkey (C++), WebRender (C++/SWGL) и обширный граф зависимостей. ARIS берёт лучшие части servo — фронтенд HTML/CSS на чистом Rust (html5ever, stylo, cssparser, selectors) — и перестраивает слои JavaScript, растеризации и WASM на 100% Rust альтернативах.

| Компонент Servo | Альтернатива ARIS | Причина |
|-----------------|-------------------|---------|
| SpiderMonkey (C++) | boa_engine | 100% Rust, без сборки C++ |
| WebRender + SWGL (C++) | vello_cpu | Растеризация CPU на 100% Rust |
| components/script | Мост Boa | Без привязки к SpiderMonkey |
| — | wasmtime | WASM Component Model, WASI |

## Что есть в репозитории

| Часть | Где | Состояние |
|---|---|---|
| Движок рендеринга | `aris-render` (библиотека) | **Работает.** HTML → CSS → раскладка → текст → пиксели, целиком на Rust. Встраивается как одноразовый рендерер. |
| Демонстрационный браузер | бинарник `aris_browser` | **Работает как демонстрация.** Эталонная настольная оболочка (адресная строка, вкладки, поиск по странице, масштабирование, контекстное меню), которая упражняет движок. Это не продукт. |
| Мост скриптов | `aris-render` с функцией `js`, `aris-js` | **Частично.** Выполняет `<script>` через Boa с написанным вручную мостом DOM. Работает подмножество API DOM и событий; несколько веб-API — заглушки, многие отсутствуют. |
| Загрузчик компонентов | `aris-wasm` | **Один прогон.** Выполняет `wasm32-wasip2`-компонент один раз и растеризует HTML, который тот произвёл. События обратно в компонент пока не доставляются. |
| Прошивка | `firmware/` — второе, независимое рабочее пространство Cargo | Супервизор шлюзового устройства (`aris-core`) и слой совместимости с ABI kei (`aris-abi`). Зависимостей Cargo ни в одну, ни в другую сторону нет. |

Правда по каждому API — в [поверхности возможностей](./architecture/capabilities.md).

## Конвейер рендеринга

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

## Сборка и запуск

Требования: Rust 1.91 или новее. Функции по умолчанию требуют заголовков разработки fontconfig и `pkg-config` (Debian/Ubuntu: `sudo apt install libfontconfig-dev pkg-config`). Демонстрационному браузеру дополнительно нужны системные библиотеки, которые требует winit в Linux (`libx11-dev`, `libxkbcommon-dev`, `libwayland-dev`).

```bash
# Render an HTML file to a PPM image — no window, no network, no framebuffer
cargo run -p aris-render --example render_html -- page.html out.ppm

# Demo browser in a desktop window (needs a graphical session)
cargo run -p aris-render --features "winit js" --bin aris_browser -- https://example.com

# Run a WASM component once and rasterize the HTML it produced
cargo run -p aris-wasm --bin render_wasm -- path/to/component.wasm out.ppm
```

`render_wasm` ожидает компонент, собранный под мир `tairitsu-browser:full`. В репозитории есть такой файл в `tests/fixtures/tairitsu_website.wasm`, но это тестовый вход, а не работающая демонстрация: на текущем хосте компонент срабатывает trap после выдачи своего HTML, и изображение получается почти пустым (бинарник завершается с кодом 2 по собственному порогу в 1 % нечёрных пикселей).

### Встраивание движка

```rust
use aris_render::{render_html, RenderConfig};

let frame = render_html(
    "<h1>Hello</h1>",
    &RenderConfig { width: 800, height: 600, scale: 1.0 },
)?;
frame.save_ppm("out.ppm")?;
```

Сегодня это одноразовый рендерер: он возвращает буфер RGBA и не хранит документ. Долгоживущий дескриптор документа с событиями, внедряемыми хостом, и хостовый API для компонентов — следующие куски работы — см. [Архитектура](./architecture/overview.md).

## Состояние одним абзацем

Рендеринг HTML/CSS и демонстрационный браузер работают. Мост скриптов — сокращающееся подмножество с известными пробелами: например, `requestAnimationFrame` — синхронная заглушка, `clearTimeout` нет, а присваивание в `innerHTML` ничего не делает. Хостинг компонентов отрисовывает один раз и пока не доставляет события. Цифры собственных проверок — в
[отчёте о соответствии](../guides/conformance-report.md); [отчёт WPT](../guides/wpt-report.md) указывает коммит и дату последнего измерения.

## Документация

- [Обзор архитектуры](./architecture/overview.md)
- [Поверхность возможностей](./architecture/capabilities.md)
- [Руководство по сборке](./build/quickstart.md)
- [Отчёт о соответствии](../guides/conformance-report.md) · [Отчёт WPT](../guides/wpt-report.md)

## Лицензия

SySL-1.0 (Synthetic Source License). См. [LICENSE](../../LICENSE) или
[сайт SySL](https://sysl.celestia.world).
