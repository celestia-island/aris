# سطح القدرات

أي قدرات الويب ينفّذها المحرّك اليوم، وأيها يتظاهر بها فقط، وأيها لن يحملها أبدًا. كل صف يصف `master` الحالي ويمكن التحقق منه مقابل الشيفرة المصدرية. تُصان الصفحة يدويًا وجسر السكربت يتغيّر يوميًا: وعند اختلاف صف مع الشيفرة، تفوز الشيفرة — يُرجى فتح مسألة (issue) مع الأمر الذي يُظهر ذلك.

## السياسة

| الحالة | المعنى | أمثلة |
|---|---|---|
| **works** (يعمل) | منفَّذ، ويتصرف كما ينصّ المعيار في الحالات التي يعالجها المحرّك. | تحليل HTML، وتسلسل CSS وتخطيطه، وتعديل الشجرة، والأحداث |
| **partial** (جزئي) | منفَّذ لنطاق أضيق من المعيار. | `querySelector` مع المحدّدات المركّبة |
| **stub** (غلاف شكلي) | موجود في السكربت كي لا تطلق الصفحة استثناءً، لكنه لا يفعل ما ينصّ عليه المعيار. وهذه مبرمجة للإزالة: الهدف هو «غائب ما لم يُسجَّل مزوّد مضيف». | `fetch`، `WebSocket`، `localStorage` |
| **absent** (غائب) | غير معرَّف على الإطلاق؛ فيحصل السكربت على `ReferenceError`. | `XMLHttpRequest`، `Worker`، `URL` |
| **provider** (مزوّد، مخطَّط له) | لا يعرّف المحرّك سوى سِمَة (trait)؛ ويسجّل التطبيق تنفيذًا، وعندئذٍ فقط يرى السكربت الواجهة. | الشبكة، والتخزين، والوصول إلى الأجهزة |
| **never** (أبدًا) | لن يُنفَّذ في المحرّك في أي حالة. ويكتب التطبيق شيفرة أصلية بدلًا من ذلك. | ‏Service Workers، ‏WebRTC، ‏WebGL / WebGPU، ‏Web Bluetooth / WebUSB، الواجهات الخاصة بالمورّد |

## العرض

| القدرة | الحالة | ملاحظات |
|---|---|---|
| تحليل HTML | works | ‏html5ever، عبر حزم Blitz. |
| تسلسل CSS والتخطيط والنص والترسيم | works | ‏stylo وtaffy وparley وVello CPU — كلها بلغة Rust، وكلها يُوصَل إليها عبر Blitz. الترسيم على المعالج فقط؛ لا يوجد مسار GPU. |
| وضع quirks | never | يعمل المحرّك دائمًا في وضع no-quirks. |
| محتوى SVG | works | يُشغَّل عبر `offline_svg_test`. |
| الصور النقطية في `<img>` | — | لا يغطّيها أي اختبار في هذا المستودع؛ ولا تزعم هذه الصفحة شيئًا في أي اتجاه. |
| ‏Canvas 2D من السكربت | partial | `fillRect` و`strokeRect` و`clearRect` و`fillStyle`. ولا يُوصَل من السكربت إلى شيء آخر: لا مسارات ولا تحويلات ولا `strokeStyle`. |
| ‏WebGL / WebGPU | never | يُعيد `getContext('webgl')` حاليًا غلافًا شكليًا لا تفعل طرقه شيئًا. |
| الرسوم ثلاثية الأبعاد المعجّلة عتاديًا | never | مثل ما سبق. |

## جسر السكربت (ميزة `js`)

تعمل السكربتات في Boa فوق جسر DOM مكتوب يدويًا: تعكس كائنات JS الشجرة الحقيقية وتُعاد التغييرات عليها. وهذا الانعكاس هو مصدر الثغرات أدناه.

| المجال | الواجهة | الحالة | ملاحظات |
|---|---|---|---|
| استعلامات المستند | `getElementById`، `getElementsByTagName`، `getElementsByClassName` | works | |
| | `querySelector`، `querySelectorAll` | partial | يفهم محدّدًا مفردًا من نوع `#id` أو `.class` أو اسم وسم أو `*`. أما المحدّدات المركّبة والروابط فلا تُطابق شيئًا. |
| تعديل الشجرة | `createElement`، `createTextNode`، `createComment`، `createDocumentFragment`، `appendChild`، `insertBefore`، `append`، `prepend`، `removeChild`، `replaceChild`، `before`، `after`، `replaceWith` | works | التغييرات تصل إلى الشجرة المعروضة. |
| السمات | `setAttribute`، `getAttribute`، `removeAttribute`، `hasAttribute` | partial | تعيين سمة **موجودة** أصلًا في العنصر يضيف سمة ثانية بدل استبدال الأولى، فيبقى القديم هو الفائز (لوحظ ذلك في `class` و`id`). |
| | `el.className = …`، `classList.add` / `remove` / `toggle` | broken | الكتابة مرئية للقراءات اللاحقة في الأمد نفسه من تنفيذ السكربت لكنها لا تغيّر ما يُعرض أبدًا. وعلى عنصر أُنشئ للتوّ، تُفقد قيمة `className` المعيَّنة قبل `appendChild`. |
| | `el.id = …` على عنصر موجود أصلًا في المستند | broken | تُخزَّن القيمة الجديدة كسمة `id` ثانية؛ وقتب البحث تُظل تعيد القديمة. |
| النص | `textContent` (قراءةً وكتابةً)، وطرق `CharacterData` على `Text` و`Comment` | works | |
| | `innerHTML`، `outerHTML` | partial | جهة القراءة تُسلسِل الشجرة؛ **والإسناد إلى `innerHTML` لا يفعل شيئًا.** |
| الأنماط | `el.style.cssText`، `setAttribute('style', …)` | works | الكتابات لكل خاصية على حدة مثل `el.style.color` غير مدعومة. |
| الأحداث | `Event`، `CustomEvent`، `EventTarget`، `addEventListener` (الالتقاط والفقاعة، ومعالجات متعددة لكل نوع)، `dispatchEvent`، `stopPropagation`، `preventDefault` | works | يغذّي المتصفح التجريبي المستند بأحداث المؤشر ولوحة المفاتيح. |
| المؤقتات | `setTimeout`، `setInterval` | partial | تُنفَّذ الردود عندما يضخّ المضيف بيئة التشغيل. **لا يوجد `clearTimeout` ولا `clearInterval`**. |
| | `requestAnimationFrame` | stub | يستدعي ردّه بشكل متزامن بطابع زمني `0`. والرد الذي يطلب إطارًا آخر يتكرّر بلا نهاية. |
| | `performance.now()` | stub | دائمًا `0`. |
| وحدة التحكم | `console.log` / `info` / `warn` / `error` | works | تُمرَّر إلى السجل. |
| الشبكة | `fetch`، `WebSocket` | stub | ‏`fetch` يعيد كائنًا يُحلّ بشكل متزامن مع `status: 0` وأجسام فارغة، ولا يرسل شيئًا؛ و`new WebSocket(…)` يُقيَّم إلى `undefined`. |
| التخزين | `localStorage`، `sessionStorage`، `indexedDB` | stub | كل طريقة تخزين تعيد `null`؛ ولا يُخزَّن شيء. |
| الأجهزة والوسائط | `navigator.mediaDevices.getUserMedia`، `navigator.serviceWorker` | stub | بلا أثر. |
| المراقبات | `ResizeObserver`، `IntersectionObserver`، `MutationObserver` | stub | لا تنطلق الردود أبدًا (`MutationObserver` يقارن سلاسل أسماء الأصناف فقط). |
| متفرقات | `crypto`، `BroadcastChannel`، `RTCPeerConnection` | stub | ‏`crypto.getRandomValues` لا يملأ المخزن المؤقت؛ والبقية لا تفعل شيئًا. |
| غير معرَّف | `XMLHttpRequest`، `Worker`، `matchMedia`، `history`، `getComputedStyle`، `URL`، `URLSearchParams`، `Blob`، `File`، `FileReader`، `TextEncoder`، `TextDecoder`، `btoa`، `atob` | absent | |

## التضمين وواجهة المضيف

| القدرة | الحالة | ملاحظات |
|---|---|---|
| عرض يُنفَّذ مرة واحدة | works | يعيد `aris_render::render_html(html, &RenderConfig)` إطار `Frame` بتنسيق RGBA؛ ويكتب `Frame::save_ppm` ملف PPM. ومثال `render_html` هو الاستخدام المرجعي. |
| إخراج إلى المخزن المؤقت للإطارات | works | يكتب `FbDevBackend::present` إطار `Frame` إلى `/dev/fb0`. |
| مستند طويل العمر بإدخال يحقنه المضيف | planned | اليوم لا تملك مستندًا عبر الإطارات إلا قشرة المتصفح التجريبي. |
| سجلّ المزوّدين (القدرات التي يسجّلها التطبيق) | planned | إلى أن يوجد، تبقى الأغلفة الشكلية أعلاه، وكل ما في **never** يكون ببساطة غائبًا. |

## استضافة المكوّنات (WIT)

| القدرة | الحالة | ملاحظات |
|---|---|---|
| تنفيذ مكوّن `wasm32-wasip2` مرة واحدة وترسيم HTML الخاص به | works | ‏`aris-wasm`، عبر `tairitsu-ssr`. |
| تسليم الأحداث إلى المكوّن | planned | |

## قشرة المتصفح التجريبي

‏`aris_browser` قشرة مرجعية لا المنتج: شريط العنوان، والتبويبات، والرجوع / التقدّم / إعادة التحميل، والتحميل عبر HTTP(S) و`file://`، وإدخال النص، والبحث داخل الصفحة، والتكبير، وقائمة السياق، وشريط الحالة، واستعادة الجلسة. شبكتها وملفات تعريف الارتباط وتخزين الجلسة تخصّ القشرة. عيب معروف واحد: عندما تفشل ورقة أنماط في `<head>` عند التحميل، تبقى الصفحة فارغة، لأن القشرة لا تُبلّغ المستند بالفشل أبدًا.

## توافق CSS

- **يُحسم في المنبع.** لا يضيف ARIS أي طبقة توافق خاصة به — لا معالجة بادئات ولا وضع quirks. وما يُحلَّل هو ما تقبله نسخة servo من stylo كما تُسلَّم عبر حزم Blitz.
- **ميزات قديمة ليست في تلك النسخة**: وضع quirks؛ ونموذج flexbox القديم `-webkit-box`؛ و`-webkit-line-clamp`؛ و`@-webkit-keyframes`؛ و`-webkit-text-size-adjust`؛ و`-webkit-font-smoothing`؛ وقيم `image-rendering` القديمة. والصفحة التي تعتمد عليها تفقد ذلك التنسيق — بحكم التصميم.
- **أسماء بديلة مسبوقة ببادئة المورّد ما زالت تُحلَّل**: تحمل نسخة servo من stylo مجموعة من الأسماء البديلة (`-webkit-*` و`-moz-*` وعددًا قليلًا من الأسماء القديمة غير المسبوقة مثل `word-wrap`). وكل اسم بديل يتشارك تفضيله مع الخاصية القياسية، فلا يمكن تعطيل الاثنين بشكل منفصل، وARIS لا يتظاهر بأن الأسماء البديلة غائبة. لا تتّكل عليها: فهي شأن المنبع وقد تختفي مع تحديث في المنبع.

## يُفرَض بفحص

يفشل `scripts/check_capabilities.py` عندما تثبّت شيفرة المحرّك معرّف JS خاصًّا بمورّد (`webkit…`، `moz…`، `msSave…`، `attachEvent`)، أو تحمل سلسلة بادئة CSS لمورّد، أو تزيد عدد واجهات المعيار المغلفة شكليًا المدرجة في جدوله. ويعمل في CI وفي `tests/run_all.py`.
