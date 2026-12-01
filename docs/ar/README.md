<p align="center"><img src="https://raw.githubusercontent.com/celestia-island/celestia-island.github.io/main/res/logos/aris.webp" alt="ARIS" width="240" /></p>

<h1 align="center">ARIS</h1>

<p align="center"><strong>محرّك عرض مكتوب بلغة Rust الخالصة، ومضيف أصلي لمكوّنات WASM.</strong></p>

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
[Русский](../ru/README.md) ·
**العربية**

</div>

## ما هو ARIS

يحوّل ARIS ملفات HTML وCSS إلى بكسلات بلغة Rust الخالصة، ويجري تشكيله ليصبح بيئة التشغيل التي يُبنى عليها **تطبيق محلي مُحزَّم**: مضيف أصلي لمكوّنات WASM (WIT) يعرض ما تُنتجه هذه المكوّنات.

وهو **ليس متصفحًا عام الغرض** ولا يحاول أن يحلّ محلّ واحد (قرار المشروع،
2026-11-30):

- نموذج التطبيق من الدرجة الأولى هو **مكوّن WASM**. أما HTML وJavaScript فهما جسر اختياري (ميزة `js`)، لا المنتج.
- قدرات المتصفح الطرفية — ‏Web Bluetooth / WebUSB وService Workers والرسوم ثلاثية الأبعاد المعجّلة عتاديًا والواجهات الخاصة بمورّد أو غير القياسية — **لا ينفّذها المحرّك**. يكتب التطبيق لها شيفرة أصلية، أو يسجّل مزوّدًا مضيفًا لدى المحرّك (سجلّ المزوّدين مخطَّط له؛ وإلى أن يوجد، تكون هذه الواجهات ببساطة غائبة عن السكربت).
- الهدف هو السطح الحديث القياسي فقط: لا وضع quirks، ولا تُضاف هنا واجهات قديمة. ما تحمله البنية الحالية فعليًا — بما في ذلك أسماء المورّدين البديلة التي تضمّها بنية servo الخاصة بـ stylo — مدرج في [سطح القدرات](./architecture/capabilities.md) ولا يُغيَّر هنا.

## العلاقة مع Servo

يجمع Servo بين SpiderMonkey (C++) و WebRender (C++/SWGL) ورسم بياني ضخم من الاعتماديات. يأخذ ARIS أفضل قطع servo — واجهة HTML/CSS الأمامية بـ Rust الخالص (html5ever و stylo و cssparser و selectors) — ويعيد بناء طبقات JavaScript والتنقيط و WASM ببدائل Rust خالصة.

| مكون Servo | بديل ARIS | السبب |
|-----------|----------|------|
| SpiderMonkey (C++) | boa_engine | Rust خالص، بدون بناء C++ |
| WebRender + SWGL (C++) | vello_cpu | تنقيط CPU بـ Rust خالص |
| components/script | جسر Boa | بدون اقتران بـ SpiderMonkey |
| — | wasmtime | WASM Component Model, WASI |

## ما يوجد في المستودع

| الجزء | الموضع | الحالة |
|---|---|---|
| محرّك العرض | `aris-render` (مكتبة) | **يعمل.** HTML → CSS → التخطيط → النص → البكسلات، بالكامل بلغة Rust. قابل للتضمين كعارض يُنفَّذ مرة واحدة. |
| المتصفح التجريبي | الملف التنفيذي `aris_browser` | **يعمل كعرض توضيحي.** قشرة سطح مكتب مرجعية (شريط العنوان، التبويبات، البحث داخل الصفحة، التكبير، قائمة السياق) تُشغّل المحرّك. ليست المنتج. |
| جسر السكربت | `aris-render` مع ميزة `js`، و`aris-js` | **جزئي.** ينفّذ `<script>` عبر Boa بجسر DOM مكتوب يدويًا. تعمل مجموعة فرعية من واجهات DOM والأحداث؛ وعدة واجهات ويب مجرّد أغلفة شكلية، وكثير منها غائب. |
| محمّل المكوّنات | `aris-wasm` | **لمرة واحدة.** ينفّذ مكوّن `wasm32-wasip2` مرة واحدة ويرسم HTML الذي أنتجه. لا تُسلَّم أي أحداث إلى المكوّن بعد. |
| البرنامج الثابت | `firmware/` — مساحة عمل Cargo ثانية مستقلة | مشرف جهاز البوابة (`aris-core`) وطبقة توافق ABI الخاصة بـ kei (`aris-abi`). لا تبعية Cargo في أي من الاتجاهين. |

الحقيقة بحسب كل واجهة موجودة في [سطح القدرات](./architecture/capabilities.md).

## مسار العرض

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

## البناء والتشغيل

المتطلبات المسبقة: ‏Rust 1.91 أو أحدث. تحتاج الميزات الافتراضية إلى ترويسات تطوير fontconfig وإلى `pkg-config` (‏Debian/Ubuntu: `sudo apt install libfontconfig-dev pkg-config`). ويحتاج المتصفح التجريبي إضافةً إلى ذلك إلى مكتبات النظام التي يتطلبها winit على Linux (`libx11-dev`، `libxkbcommon-dev`، `libwayland-dev`).

```bash
# Render an HTML file to a PPM image — no window, no network, no framebuffer
cargo run -p aris-render --example render_html -- page.html out.ppm

# Demo browser in a desktop window (needs a graphical session)
cargo run -p aris-render --features "winit js" --bin aris_browser -- https://example.com

# Run a WASM component once and rasterize the HTML it produced
cargo run -p aris-wasm --bin render_wasm -- path/to/component.wasm out.ppm
```

يتوقع `render_wasm` مكوّنًا مبنيًّا وفق العالم `tairitsu-browser:full`. يوفّر المستودع واحدًا في `tests/fixtures/tairitsu_website.wasm`، لكنه مدخل اختبار لا عرض توضيحي عامل: على المضيف الحالي يُصيب المكوّن trap بعد إخراجه HTML، فتخرج الصورة شبه فارغة (يخرج الملف التنفيذي بالرمز 2 وفق حدّه الخاص البالغ 1% من البكسلات غير السوداء).

### تضمين المحرّك

```rust
use aris_render::{render_html, RenderConfig};

let frame = render_html(
    "<h1>Hello</h1>",
    &RenderConfig { width: 800, height: 600, scale: 1.0 },
)?;
frame.save_ppm("out.ppm")?;
```

هذا عارض يُنفَّذ مرة واحدة اليوم: يعيد مخزنًا مؤقتًا بتنسيق RGBA ولا يحتفظ بأي مستند. مقبض المستند الطويل العمر مع إدخال يُحقنه المضيف، وواجهة مضيف للمكوّنات، هما القطعتان التاليتان من العمل — انظر [البنية](./architecture/overview.md).

## الحالة في فقرة واحدة

يعمل عرض HTML/CSS والمتصفح التجريبي. أما جسر السكربت فهو مجموعة فرعية تتقلّص مع ثغرات معروفة — فمثلًا `requestAnimationFrame` غلاف شكلي متزامن، ولا يوجد `clearTimeout`، والإسناد إلى `innerHTML` لا يفعل شيئًا. يستضيف المكوّنات عرضًا واحدًا ولا يسلّم الأحداث بعد. أرقام الفحوص التي كتبناها موجودة في
[تقرير التوافق](../guides/conformance-report.md)؛ أما [تقرير WPT](../guides/wpt-report.md) يذكر الإيداع وتاريخ آخر قياس له.

## الوثائق

- [نظرة عامة على البنية](./architecture/overview.md)
- [سطح القدرات](./architecture/capabilities.md)
- [دليل البناء](./build/quickstart.md)
- [تقرير التوافق](../guides/conformance-report.md) · [تقرير WPT](../guides/wpt-report.md)

## الترخيص

‏SySL-1.0 (‏Synthetic Source License). انظر [LICENSE](../../LICENSE) أو
[موقع SySL](https://sysl.celestia.world).
