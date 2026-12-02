//! aris-render — HTML/CSS rendering pipeline for the aris HMI.

#![allow(unsafe_code)]
#![allow(dead_code)]

use alloc::vec::Vec;

extern crate alloc;

#[cfg(unix)]
pub mod fbdev;
#[cfg(unix)]
pub use fbdev::FbDevBackend;

#[cfg(feature = "winit")]
pub mod winit_backend;

// `browser` hosts the HTTP net provider used by both the winit browser and the
// headless `web_benchmark`, so it is gated on either.
#[cfg(any(feature = "winit", feature = "net"))]
pub mod browser;

#[cfg(feature = "js")]
pub mod js_runtime;

#[cfg(feature = "core")]
pub mod engine;

/// Load-time DOM-depth guard (see module docs for the measured crash
/// thresholds it exists for).
#[cfg(feature = "core")]
pub mod depth_guard;

#[cfg(feature = "js")]
pub mod canvas;

#[cfg(feature = "render")]
use anyrender::ImageRenderer;

/// Embedded fallback font for headless/fbdev builds where `system_fonts` is off.
/// DejaVu Sans (latin-400) — SIL-compatible open-source license
/// (see `assets/LICENSE.dejavu`).
#[cfg(any(feature = "core", feature = "render"))]
pub(crate) const EMBEDDED_FONT: &[u8] = include_bytes!("../assets/font.ttf");

/// Embedded monospace font for terminal/console output (kei vtty).
/// DejaVu Sans Mono, subset to Basic Latin + Latin-1 + box-drawing (~41 KB)
/// so it registers fast and stays small enough for embedded targets.
#[cfg(any(feature = "core", feature = "render"))]
pub(crate) const EMBEDDED_MONO_FONT: &[u8] = include_bytes!("../assets/font-mono.ttf");

/// Raw bytes of the embedded proportional font (DejaVu Sans).
#[cfg(feature = "render")]
pub fn embedded_font() -> &'static [u8] {
    EMBEDDED_FONT
}

/// Raw bytes of the embedded monospace font (DejaVu Sans Mono subset).
#[cfg(feature = "render")]
pub fn embedded_mono_font() -> &'static [u8] {
    EMBEDDED_MONO_FONT
}

/// Build a `FontContext` backed only by the embedded fonts — no system font
/// discovery. This is the context every headless/fbdev render path must use.
///
/// Critical: after `register_fonts`, fontique's generic-family map and
/// script-fallback map are EMPTY (they are only populated from the system
/// font store). Without explicit wiring, CSS generic families like
/// `sans-serif`/`monospace` match zero fonts and parley lays out no glyphs —
/// the "text does not render" bug seen on kei. Here we map every generic
/// family and the common scripts onto the embedded faces.
#[cfg(feature = "core")]
pub fn new_embedded_font_context() -> parley::FontContext {
    use parley::fontique::{
        Blob, Collection, CollectionOptions, FallbackKey, GenericFamily, Script, SourceCache,
    };
    use std::sync::Arc;

    let mut font_ctx = parley::FontContext {
        source_cache: SourceCache::new_shared(),
        collection: Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        }),
    };

    // Register with a concrete Vec<u8> blob (not Arc<dyn AsRef<[u8]>>) —
    // the dyn vtable dispatch produced NULL reads on kei's VM.
    let sans_ids: Vec<_> = font_ctx
        .collection
        .register_fonts(Blob::new(Arc::new(EMBEDDED_FONT.to_vec())), None)
        .into_iter()
        .map(|(family_id, _)| family_id)
        .collect();
    let mono_ids: Vec<_> = font_ctx
        .collection
        .register_fonts(Blob::new(Arc::new(EMBEDDED_MONO_FONT.to_vec())), None)
        .into_iter()
        .map(|(family_id, _)| family_id)
        .collect();

    // Generic families → embedded faces. Mono-first for monospace,
    // DejaVu Sans for everything else.
    use GenericFamily::*;
    for generic in [
        SansSerif,
        Serif,
        Cursive,
        Fantasy,
        SystemUi,
        UiSerif,
        UiSansSerif,
        UiRounded,
        Emoji,
        Math,
        FangSong,
    ] {
        font_ctx
            .collection
            .set_generic_families(generic, sans_ids.iter().copied());
    }
    for generic in [Monospace, UiMonospace] {
        font_ctx
            .collection
            .set_generic_families(generic, mono_ids.iter().chain(sans_ids.iter()).copied());
    }

    // Script fallbacks → embedded faces, so runs in any of these scripts
    // still find a font instead of an empty fallback chain.
    let all_ids = || sans_ids.iter().chain(mono_ids.iter()).copied();
    for tag in [
        *b"Latn", *b"Grek", *b"Cyrl", *b"Armn", *b"Geor", *b"Hebr", *b"Zyyy", *b"Zinh",
    ] {
        font_ctx
            .collection
            .append_fallbacks(FallbackKey::new(Script::from_bytes(tag), None), all_ids());
    }

    font_ctx
}

/// Initialize structured logging with timestamps and levels.
///
/// Call this at the top of every binary's `main()`:
/// ```no_run
/// aris_render::init_logging();
/// ```
/// Output format: `2026-07-11T10:30:45.123Z  INFO aris_render::fbdev: message`
///
/// Control verbosity with `RUST_LOG=debug`, `RUST_LOG=aris_render=trace`, etc.
pub fn init_logging() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(true)
        .init();
}

/// Configuration for the rendering pipeline.
#[derive(Debug, Clone)]
pub struct RenderConfig {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
}

impl Default for RenderConfig {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 800,
            scale: 1.0,
        }
    }
}

/// The user-agent stylesheet every render path injects before the page's own
/// CSS.
///
/// Without it a document that ships no CSS of its own paints a *transparent*
/// background, which a framebuffer or PNG then shows as black — a plain
/// `<p>hello</p>` came out as white-on-black rather than the black-on-white a
/// browser shows (measured with PR #209's benchmark: `sum` over the RGBA buffer
/// was 71 531 for a 400x200 frame that should have been almost entirely white).
///
/// These are the load-bearing parts of a browser's default sheet, not a full
/// one: canvas colour, default text colour, a readable base size, and the
/// margins that keep text off the window edge. User-agent rules have the lowest
/// priority, so any page CSS still overrides them.
pub const DEFAULT_UA_STYLESHEET: &str = "\
html, body { background-color: #ffffff; color: #000000; }\
body { margin: 8px; font-family: sans-serif; font-size: 16px; line-height: 1.4; }\
p, blockquote, figure { margin: 1em 0; }\
h1 { font-size: 2em; margin: 0.67em 0; }\
h2 { font-size: 1.5em; margin: 0.83em 0; }\
h3 { font-size: 1.17em; margin: 1em 0; }\
a { color: #0000ee; text-decoration: underline; }\
img { max-width: 100%; }\
";

/// A rendered frame as an RGBA pixel buffer.
#[derive(Debug)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Frame {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            rgba: vec![0; (width * height * 4) as usize],
        }
    }

    pub fn save_ppm(&self, path: &str) -> anyhow::Result<()> {
        use std::fs::File;
        use std::io::Write;
        let mut file = File::create(path)?;
        writeln!(file, "P6")?;
        writeln!(file, "{} {}", self.width, self.height)?;
        writeln!(file, "255")?;
        let mut rgb = Vec::with_capacity((self.width * self.height * 3) as usize);
        for chunk in self.rgba.as_chunks::<4>().0 {
            rgb.push(chunk[0]);
            rgb.push(chunk[1]);
            rgb.push(chunk[2]);
        }
        file.write_all(&rgb)?;
        Ok(())
    }
}

/// A `NetProvider` for the synchronous render funnels: `data:` and `file://`
/// only, resolved on the calling thread.
///
/// `render_html*` used to run with blitz-dom's `DummyNetProvider`, so *no*
/// subresource ever resolved — not even a `data:` URI, which needs no I/O at
/// all. An `<img src="data:image/svg+xml;base64,…">` was laid out and left
/// blank (that is why `offline_svg_test` reported "no red pixels"). This
/// provider answers the two schemes a self-contained render can honour; remote
/// http(s) still needs an explicit provider (see the `net` feature and the
/// `web_benchmark` binary).
#[cfg(feature = "render")]
struct LocalNetProvider;

#[cfg(feature = "render")]
impl blitz_traits::net::NetProvider for LocalNetProvider {
    fn fetch(
        &self,
        _doc_id: usize,
        request: blitz_traits::net::Request,
        handler: Box<dyn blitz_traits::net::NetHandler>,
    ) {
        let url = request.url.to_string();
        let resolved = url.clone();
        let payload = local_resource(&url).unwrap_or_default();
        handler.bytes(resolved, blitz_traits::net::Bytes::from(payload));
    }
}

/// Read a `data:` or `file://` resource. Anything else yields an empty body.
#[cfg(feature = "render")]
fn local_resource(url: &str) -> Option<Vec<u8>> {
    // RFC 3986: schemes are case-insensitive, and `DATA:` shows up in the wild.
    if let Some(rest) = url
        .strip_prefix("data:")
        .or_else(|| url.strip_prefix("DATA:"))
        .or_else(|| url.strip_prefix("Data:"))
    {
        let (meta, payload) = rest.split_once(',')?;
        if meta.ends_with(";base64") {
            return base64_decode(payload);
        }
        // A non-base64 `data:` body is percent-encoded text.
        return Some(percent_decode(payload));
    }
    if let Some(path) = url.strip_prefix("file://") {
        return std::fs::read(path).ok();
    }
    None
}

#[cfg(feature = "render")]
fn percent_decode(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

/// Minimal base64 decoder (RFC 4648 alphabet, `=` padding), so the render
/// crate needs no extra dependency for `data:` URIs.
#[cfg(feature = "render")]
fn base64_decode(input: &str) -> Option<Vec<u8>> {
    fn value(c: u8) -> Option<u8> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        })
    }
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    for &c in input.as_bytes() {
        if c == b'=' || c.is_ascii_whitespace() {
            continue;
        }
        let v = value(c)? as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// Renders an HTML string into a pixel buffer using Blitz + Vello CPU.
#[cfg(feature = "render")]
pub fn render_html(html: &str, config: &RenderConfig) -> anyhow::Result<Frame> {
    let width = config.width;
    let height = config.height;
    let scale = config.scale as f64;

    // Check if we should skip DOM/Vello entirely (kei fontique NULL workaround).
    // This must be checked BEFORE any fontique/parley/skrifa code runs.
    let skip_dom = std::env::var("KEI_NO_DOM").is_ok();
    if skip_dom {
        let mut frame = Frame::new(width, height);
        fill_fallback(&mut frame.rgba, width, height);
        return Ok(frame);
    }

    // Use blitz-html's HtmlDocument to parse HTML properly
    use blitz_dom::DocumentConfig;
    use blitz_html::HtmlDocument;
    use blitz_traits::shell::Viewport;

    // FontContext with the embedded fonts registered AND generic-family /
    // script-fallback maps wired (see new_embedded_font_context).
    let font_ctx = new_embedded_font_context();

    let viewport: Viewport = Viewport {
        window_size: (width, height),
        hidpi_scale: config.scale,
        ..Default::default()
    };

    let doc_config = DocumentConfig {
        viewport: Some(viewport),
        net_provider: Some(std::sync::Arc::new(LocalNetProvider)),
        font_ctx: Some(font_ctx),
        ..Default::default()
    };

    let doc: Option<HtmlDocument> = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut doc = HtmlDocument::from_html(html, doc_config);
        // Base document styling, so a page that ships no CSS is still
        // black-on-white rather than transparent (see `DEFAULT_UA_STYLESHEET`).
        // Applied HERE as well as in `render_html_with_font`: this function is
        // its own funnel (it handles the fontique panic path and has a
        // different net provider), and R2 of this PR measured the sheet missing
        // from exactly this path.
        doc.add_user_agent_stylesheet(blitz_dom::UserAgentStylesheet::parse(DEFAULT_UA_STYLESHEET));
        Some(doc)
    }))
    .unwrap_or(None);

    // Depth guard BEFORE resolve: past the bound the layout pass overflows
    // the stack, which is a process kill — catch_unwind below cannot catch
    // it (see depth_guard module docs for the measured thresholds).
    if let Some(doc) = doc.as_ref()
        && let Some(depth) = depth_guard::over_depth_bound(doc)
    {
        let max = depth_guard::max_dom_depth();
        anyhow::bail!(
            "document rejected: nesting depth {depth} exceeds the supported maximum {max} \
             (deeper trees overflow the stack during layout; adjust with ARIS_MAX_DOM_DEPTH)"
        );
    }

    // Resolve styles (Stylo CSS cascade) and compute layout (Taffy).
    // On kei, this triggers fontique/skrifa font metrics init which NULL-derefs.
    // Skip resolve and paint with raw DOM (no CSS cascade, no font metrics).
    // doc.resolve(0.0);
    // Instead, manually set basic layout on the root node:
    // We skip resolve entirely and let Vello paint whatever the DOM has.
    // Without resolve, elements have no computed style, so Vello paints
    // transparent backgrounds. We handle the painting manually below.

    // Paint to anyrender scene, then rasterize via Vello CPU.
    // Try calling resolve first — if it panics (fontique NULL on kei),
    // catch the panic and paint with raw DOM.
    // Actually, we skipped resolve above. Let's try paint_scene directly.
    // paint_scene may still call font code, but for simple divs without text
    // it should just paint colored rectangles.
    let _frame = Frame::new(width, height);
    let _renderer = anyrender_vello_cpu::VelloCpuImageRenderer::new(width, height);
    // On kei, doc.resolve() triggers fontique/skrifa font metrics init
    // which enters an infinite loop. Skip resolve and use fallback if
    // DOM creation also failed.
    let _resolve_ok = doc.is_some();

    // Paint to anyrender scene, then rasterize via Vello CPU
    let mut frame = Frame::new(width, height);
    let mut renderer = anyrender_vello_cpu::VelloCpuImageRenderer::new(width, height);
    if let Some(mut doc) = doc {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            doc.resolve(0.0);
        }))
        .is_ok()
        {
            renderer.render(
                |scene| {
                    blitz_paint::paint_scene(scene, &mut doc, scale, width, height, 0, 0);
                },
                &mut frame.rgba,
            );
        } else {
            fill_fallback(&mut frame.rgba, width, height);
        }
    } else {
        // DOM creation failed (fontique NULL on kei). Use fallback.
        fill_fallback(&mut frame.rgba, width, height);
    }

    Ok(frame)
}

/// Fallback pixel-fill when Blitz DOM/Vello rendering fails (e.g., on kei
/// where fontique/skrifa font metrics init NULL-derefs). Draws a simple
/// browser-style UI (header bar + content cards) directly into the RGBA buffer.
#[cfg(feature = "render")]
fn fill_fallback(rgba: &mut [u8], width: u32, height: u32) {
    for y in 0..height as usize {
        for x in 0..width as usize {
            let idx = (y * width as usize + x) * 4;
            let (r, g, b) = if y < 60 {
                (0x61, 0xAF, 0xEF) // blue header
            } else if (80..160).contains(&y) || (180..260).contains(&y) || (280..360).contains(&y) {
                (0x21, 0x25, 0x2B) // cards
            } else {
                (0x28, 0x2C, 0x34) // dark bg
            };
            rgba[idx] = r;
            rgba[idx + 1] = g;
            rgba[idx + 2] = b;
            rgba[idx + 3] = 0xFF;
        }
    }
}

/// Renders HTML with an embedded font, bypassing `system_fonts`/fontconfig.
///
/// This is for headless targets (aarch64-musl, kei fbdev) where fontconfig
/// cannot be linked. The embedded DejaVu Sans is registered into a custom
/// `FontContext` so text renders without system font discovery.
#[cfg(feature = "render")]
pub fn render_html_with_font(html: &str, config: &RenderConfig) -> anyhow::Result<Frame> {
    let width = config.width;
    let height = config.height;
    let scale = config.scale as f64;

    use blitz_dom::DocumentConfig;
    use blitz_html::HtmlDocument;
    use blitz_traits::shell::Viewport;

    // Embedded-font FontContext with generic families + fallbacks wired
    // (same context as render_html; no system font discovery).
    let font_ctx = new_embedded_font_context();

    let viewport = Viewport {
        window_size: (width, height),
        hidpi_scale: config.scale,
        ..Default::default()
    };

    let doc_config = DocumentConfig {
        viewport: Some(viewport),
        net_provider: Some(std::sync::Arc::new(LocalNetProvider)),
        font_ctx: Some(font_ctx),
        ..Default::default()
    };

    let mut doc = HtmlDocument::from_html(html, doc_config);
    // Base document styling, so a page that ships no CSS is still black-on-white
    // rather than transparent (see `DEFAULT_UA_STYLESHEET`).
    doc.add_user_agent_stylesheet(blitz_dom::UserAgentStylesheet::parse(DEFAULT_UA_STYLESHEET));
    // NOTE: no explicit message pump here. blitz-dom's `resolve()` drains the
    // document's message queue internally (resolve.rs calls handle_messages),
    // so an explicit pump was dead code (round-9 R3 mutation (d): removing it
    // changed nothing).    // Depth guard BEFORE resolve: past the bound the taffy block-layout
    // recursion inside resolve overflows the stack (process kill; see
    // depth_guard module docs). Refuse with an explicit error instead.
    if let Some(depth) = depth_guard::over_depth_bound(&doc) {
        let max = depth_guard::max_dom_depth();
        anyhow::bail!(
            "document rejected: nesting depth {depth} exceeds the supported maximum {max} \
             (deeper trees overflow the stack during layout; adjust with ARIS_MAX_DOM_DEPTH)"
        );
    }
    doc.resolve(0.0);

    let mut frame = Frame::new(width, height);
    let mut renderer = anyrender_vello_cpu::VelloCpuImageRenderer::new(width, height);
    renderer.render(
        |scene| {
            blitz_paint::paint_scene(scene, &mut doc, scale, width, height, 0, 0);
        },
        &mut frame.rgba,
    );

    Ok(frame)
}

/// Execute `<script>` blocks in the HTML via Boa, then render.
///
/// When the `js` feature is enabled, this runs any inline `<script>` tags
/// through the Boa JS engine before feeding the (possibly modified) HTML to
/// [`render_html`]. JS side effects that write to `document.body` or
/// `document.write` are injected into the HTML so the rendered output reflects
/// the script's output.
///
/// Without the `js` feature, this is equivalent to [`render_html`].
#[cfg(feature = "js")]
#[cfg(feature = "render")]
pub fn render_html_with_js(html: &str, config: &RenderConfig) -> anyhow::Result<Frame> {
    // Vet the RAW html FIRST: this funnel executes the page's scripts through
    // `execute_scripts` before delegating to `render_html` (which would bail on
    // the depth guard), so without this pre-check a to-be-rejected document's
    // scripts run — round-8 S2 of #208. The seam shares the exact decision the
    // other funnels use.
    let (rejected, html) = crate::depth_guard::vet_before_scripts(html, |raw| raw.to_owned());
    if let Some(depth) = rejected {
        anyhow::bail!(
            "document nesting depth {depth} exceeds the supported maximum {}",
            crate::depth_guard::max_dom_depth()
        );
    }
    let result = aris_js::execute_scripts(&html);
    if !result.errors.is_empty() {
        for e in &result.errors {
            tracing::warn!("[js] {}", e);
        }
    }
    // If the script wrote body content via document.write, inject it before
    // </body>. This is a minimal integration — full DOM mutation would need
    // the tairitsu WIT host (Phase 4).
    let final_html = if let Some(body) = result.document_props.get("body") {
        if !body.is_empty() {
            html.replace("</body>", &format!("{}\n</body>", body))
        } else {
            html.to_string()
        }
    } else {
        html.to_string()
    };
    render_html(&final_html, config)
}

/// CALLER-SIDE pins for the three direct load funnels (round-9 S2 of #208).
///
/// The shared seam is pinned on its own, and the `EngineDocument` / winit
/// funnels each have a caller pin — but `lib.rs` had NO test module at all, so
/// deleting any of these guards left the whole lane green (measured: 371
/// passed) while `spike_depthprobe guarded 4000` aborted with a stack overflow.
/// These pins close that: each calls the real funnel and requires the depth
/// error, so removing the guard makes the call either succeed (red) or abort
/// (red).
#[cfg(all(test, feature = "render"))]
mod depth_guard_caller_pins {
    use super::*;

    fn deep_html(depth: usize, extra: &str) -> String {
        let mut h = String::from("<html><body>");
        for _ in 0..depth {
            h.push_str("<div>");
        }
        h.push_str("leaf");
        for _ in 0..depth {
            h.push_str("</div>");
        }
        h.push_str(extra);
        h.push_str("</body></html>");
        h
    }

    fn config() -> RenderConfig {
        RenderConfig {
            width: 200,
            height: 200,
            scale: 1.0,
        }
    }

    #[test]
    fn render_html_rejects_a_too_deep_document() {
        let err = render_html(&deep_html(4000, ""), &config())
            .expect_err("render_html must refuse a document past the depth bound");
        let msg = format!("{err}");
        assert!(
            msg.contains("nesting depth"),
            "the error must name the depth bound, got: {msg}"
        );
        // Control: a shallow document still renders (the guard must not refuse
        // legitimate content).
        assert!(
            render_html("<html><body><p>x</p></body></html>", &config()).is_ok(),
            "a shallow document must still render"
        );
    }

    #[test]
    fn render_html_with_font_rejects_a_too_deep_document() {
        let err = render_html_with_font(&deep_html(4000, ""), &config())
            .expect_err("render_html_with_font must refuse a document past the depth bound");
        let msg = format!("{err}");
        assert!(
            msg.contains("nesting depth"),
            "the error must name the depth bound, got: {msg}"
        );
        assert!(
            render_html_with_font("<html><body><p>x</p></body></html>", &config()).is_ok(),
            "a shallow document must still render"
        );
    }

    /// `render_html_with_js` runs the page's scripts through
    /// `aris_js::execute_scripts` BEFORE delegating to `render_html`, so its own
    /// pre-vet is the only thing stopping an untrusted script from running on a
    /// document that will be rejected. The observable is the script-error
    /// warning: with the pre-vet present none is logged; with it deleted the
    /// script throws `PWNED` and the warning appears.
    #[cfg(feature = "js")]
    #[test]
    fn render_html_with_js_vets_before_it_runs_scripts() {
        use std::sync::{Arc, Mutex};
        use tracing::subscriber::with_default;
        use tracing_subscriber::fmt::MakeWriter;

        #[derive(Clone, Default)]
        struct Capture(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Capture {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        impl<'a> MakeWriter<'a> for Capture {
            type Writer = Capture;
            fn make_writer(&'a self) -> Self::Writer {
                self.clone()
            }
        }

        let cap = Capture::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(cap.clone())
            .with_max_level(tracing::Level::WARN)
            .finish();
        let html = deep_html(4000, "<script>throw new Error('PWNED')</script>");
        let _ = with_default(subscriber, || render_html_with_js(&html, &config()));
        let logged = String::from_utf8_lossy(&cap.0.lock().unwrap()).to_string();
        assert!(
            !logged.contains("PWNED"),
            "render_html_with_js must vet the depth BEFORE it runs scripts; \
             logged tail: {logged}"
        );
        // Known-positive control: the same script DOES log when the document is
        // shallow (proves the capture is not blind).
        let cap2 = Capture::default();
        let sub2 = tracing_subscriber::fmt()
            .with_writer(cap2.clone())
            .with_max_level(tracing::Level::WARN)
            .finish();
        let _ = with_default(sub2, || {
            render_html_with_js(
                "<html><body><p>x</p><script>throw new Error('PWNED')</script></body></html>",
                &config(),
            )
        });
        let logged2 = String::from_utf8_lossy(&cap2.0.lock().unwrap()).to_string();
        assert!(
            logged2.contains("PWNED"),
            "the capture must see a shallow document's script error (control); \
             got: {logged2}"
        );
    }

    #[cfg(test)]
    mod local_net_unit_tests {
        use super::*;

        /// base64_decode round-trip: canonical payload, `=` padding, unpadded,
        /// whitespace-embedded, and an invalid character -> None.
        #[test]
        fn base64_decode_round_trip_and_edges() {
            // "hello" in base64 with padding.
            assert_eq!(base64_decode("aGVsbG8="), Some(b"hello".to_vec()));
            // Unpadded single-char tail ("hell" + 'o' needs 2 bits short).
            assert_eq!(base64_decode("aGVsbG8"), Some(b"hello".to_vec()));
            // Whitespace embedded.
            assert_eq!(base64_decode("aGVs bG8="), Some(b"hello".to_vec()));
            // Empty input -> empty output.
            assert_eq!(base64_decode(""), Some(Vec::new()));
            // Invalid character -> None.
            assert_eq!(base64_decode("!!!!"), None);
        }

        /// percent_decode: normal escapes, invalid escapes stay literal, trailing
        /// partial escape stays literal.
        #[test]
        fn percent_decode_escapes_and_edges() {
            assert_eq!(percent_decode("%3C%3E"), b"<>".to_vec());
            assert_eq!(percent_decode("a%20b"), b"a b".to_vec());
            // `%` not followed by two hex digits stays literal.
            assert_eq!(percent_decode("%ZZ"), b"%ZZ".to_vec());
            assert_eq!(percent_decode("100%"), b"100%".to_vec());
            assert_eq!(percent_decode("%4"), b"%4".to_vec());
        }

        /// local_resource: data: base64, plain data:, file:// hit, file:// miss,
        /// http:// -> None (remote needs an explicit provider).
        #[test]
        fn local_resource_schemes() {
            assert_eq!(
                local_resource("data:text/plain;base64,aGVsbG8="),
                Some(b"hello".to_vec())
            );
            assert_eq!(local_resource("data:text/plain,hi"), Some(b"hi".to_vec()));
            // file:// hit uses a fixture written next to this test's run dir.
            let dir = std::env::temp_dir();
            let path = dir.join("aris_local_resource_hit.txt");
            std::fs::write(&path, b"filebody").unwrap();
            assert_eq!(
                local_resource(&format!("file://{}", path.display())),
                Some(b"filebody".to_vec())
            );
            // file:// miss -> None.
            assert_eq!(
                local_resource(&format!(
                    "file://{}",
                    dir.join("no_such_aris_file").display()
                )),
                None
            );
            // http(s) is not a local scheme.
            assert_eq!(local_resource("https://example.com/x"), None);
        }
    }

    #[cfg(all(test, feature = "render"))]
    mod ua_sheet_pins {
        use super::*;

        fn non_white_fraction(frame: &crate::Frame) -> f64 {
            let total = frame.rgba.len() / 4;
            let non_white = frame
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[0] < 200 && px[1] < 200 && px[2] < 200)
                .count();
            non_white as f64 / total as f64
        }

        /// Pin (round-8 S2 of #211): `render_html` and `render_html_with_font` must
        /// BOTH inject the default UA sheet, so a no-CSS page renders
        /// black-on-white instead of transparent-on-black. Measured before the
        /// sheet: render_html's frame was ~100% non-white; with it, ~100% white.
        #[test]
        fn no_css_pages_render_black_on_white_on_both_funneys() {
            let html = "<html><body><p>hello world</p></body></html>";
            let config = RenderConfig {
                width: 400,
                height: 200,
                scale: 1.0,
            };

            let plain = render_html(html, &config).unwrap();
            let plain_frac = non_white_fraction(&plain);
            let font = render_html_with_font(html, &config).unwrap();
            let font_frac = non_white_fraction(&font);

            // White background dominates: less than 10% non-white on a page whose
            // only content is one small paragraph.
            assert!(
                plain_frac < 0.1,
                "render_html must inject the default UA sheet (got {plain_frac:.2} non-white)"
            );
            assert!(
                font_frac < 0.1,
                "render_html_with_font must inject the default UA sheet (got {font_frac:.2} non-white)"
            );
            // The two funnels agree: the sheet must not diverge between them
            // (round-8 F5-class divergence would show up here).
            assert!(
                (plain_frac - font_frac).abs() < 0.02,
                "the two funnels must agree on the no-CSS background"
            );
        }
    }
}

/// Renders an already-built [`BaseDocument`] into a pixel buffer.
///
/// This is the native host's render funnel: a WASM component builds the
/// document directly through the host (no HTML intermediate), and this
/// function shares the exact resolve + paint pipeline that `render_html`
/// uses — same UA stylesheet, same Vello CPU rasterizer.
#[cfg(feature = "render")]
pub fn render_native_document(
    doc: &mut blitz_dom::BaseDocument,
    config: &RenderConfig,
) -> anyhow::Result<Frame> {
    let width = config.width;
    let height = config.height;
    let scale = config.scale as f64;

    // UA baseline: same sheet render_html installs, so a document that
    // ships no CSS still paints black-on-white rather than transparent.
    doc.add_user_agent_stylesheet(blitz_dom::UserAgentStylesheet::parse(DEFAULT_UA_STYLESHEET));

    // Depth guard BEFORE resolve (same rationale as render_html: past the
    // bound the layout recursion overflows the stack, which a catch_unwind
    // cannot intercept).
    if let Some(depth) = depth_guard::over_depth_bound(doc) {
        let max = depth_guard::max_dom_depth();
        anyhow::bail!(
            "document rejected: nesting depth {depth} exceeds the supported maximum {max}"
        );
    }

    doc.resolve(0.0);

    use anyrender::ImageRenderer as _;
    let mut renderer = anyrender_vello_cpu::VelloCpuImageRenderer::new(width, height);
    let mut frame = Frame::new(width, height);
    renderer.render(
        |scene| {
            blitz_paint::paint_scene(scene, doc, scale, width, height, 0, 0);
        },
        &mut frame.rgba,
    );
    Ok(frame)
}
