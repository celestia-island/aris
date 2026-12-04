//! Embedded-document facade: a host supplies HTML once and drives the
//! document — pointer, keys, wheel, IME, paste, timers — without owning a
//! window or the demo-browser chrome.
//!
//! Slice 1 is additive: `load` mirrors the
//! demo browser's `build_doc` minus its chrome arithmetic, `wheel` mirrors
//! the demo's `scroll_hovered`, `pointer` mirrors its `dispatch_pointer`.
//! Nothing in `js_runtime.rs` or `winit_backend.rs` is edited by the facade itself.
//!

use blitz_dom::{Document, DocumentConfig};
use blitz_html::HtmlDocument;
use blitz_traits::events::{
    BlitzPointerEvent, BlitzPointerId, KeyState, MouseEventButton, MouseEventButtons,
    PointerCoords, UiEvent,
};
use blitz_traits::shell::Viewport;
use std::sync::Arc;

#[cfg(feature = "js")]
use crate::js_runtime::JsRuntime;

/// Everything a host supplies once per document. Networking and navigation are
/// blitz-traits trait objects a host builds (or leaves as blitz-dom's stubs);
/// there are no `reqwest` or `url` types here.
#[derive(Default)]
pub struct EngineOptions {
    /// Full viewport, including size and colour scheme.
    pub viewport: Viewport,
    /// Base URL for relative links and stylesheets.
    pub base_url: Option<String>,
    /// Font context. `None` uses the crate's embedded DejaVu faces
    /// (`new_embedded_font_context`).
    pub font_ctx: Option<parley::FontContext>,
    /// Network provider. `None` uses blitz-dom's default (no-op fetch).
    pub net_provider: Option<Arc<dyn blitz_traits::net::NetProvider>>,
    /// Navigation provider. `None` uses blitz-dom's default.
    pub navigation_provider: Option<Arc<dyn blitz_traits::navigation::NavigationProvider>>,
    /// Shell provider. `None` uses blitz-dom's default.
    pub shell_provider: Option<Arc<dyn blitz_traits::shell::ShellProvider>>,
    /// Injected as a blitz-dom UA stylesheet; `None` injects nothing.
    pub ua_stylesheet: Option<String>,
}
/// The pointer action a host reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerKind {
    /// Hover only: moves the hover node, dispatches `PointerMove`.
    Move,
    /// Button pressed: dispatches `PointerDown`.
    Down,
    /// Button released: dispatches `PointerUp` and fires the JS click handlers
    /// (under the `js` feature).
    Up,
}

pub struct EngineDocument {
    doc: HtmlDocument,
    viewport: Viewport,
    needs_redraw: bool,
    /// `Some(depth)` when the requested HTML exceeded the nesting-depth bound
    /// and an error page was substituted for it (see [`crate::depth_guard`]).
    too_deep: Option<usize>,
    #[cfg(feature = "js")]
    js: Option<JsRuntime>,
}

impl EngineDocument {
    /// Parse `html`, inject `opts.ua_stylesheet`, resolve, and (under `js`)
    /// run the page's own `<script>` blocks through a persistent runtime so
    /// `addEventListener` registrations survive to be fired by `pointer`. The
    /// scripts are bound with an empty URL where the demo browser passes the
    /// page's URL, so `location.href` inside those scripts is `""` even when
    /// `EngineOptions.base_url` is set.
    pub fn load(html: &str, opts: EngineOptions) -> Self {
        let EngineOptions {
            viewport,
            base_url,
            font_ctx,
            net_provider,
            navigation_provider,
            shell_provider,
            ua_stylesheet,
        } = opts;

        let mut doc_config = DocumentConfig {
            viewport: Some(viewport.clone()),
            net_provider,
            navigation_provider,
            shell_provider,
            font_ctx: Some(font_ctx.unwrap_or_else(crate::new_embedded_font_context)),
            ..Default::default()
        };
        doc_config.base_url = base_url;

        // Parse the RAW html first so the depth guard can vet it BEFORE any
        // page script runs. (Round-3 S1 of #208: the SSR pre-pass used to run
        // here, ahead of the guard, so a rejected document's scripts executed
        // anyway — measured with a console.log marker.)
        // The shared seam (see `depth_guard::vet_before_scripts`): vet the RAW
        // html first, and only apply the SSR pre-pass to a document that
        // passes — untrusted input must not run while we decide.
        #[cfg(feature = "js")]
        let (rejected, html) = crate::depth_guard::vet_before_scripts(html, ssr_pre_pass);
        #[cfg(not(feature = "js"))]
        let (rejected, html) = crate::depth_guard::vet_before_scripts(html, |raw| raw.to_owned());

        let mut doc = HtmlDocument::from_html(&html, doc_config);
        // A caller-supplied sheet is additive on top of the base one, so an
        // embedder can extend the defaults without losing them.
        doc.add_user_agent_stylesheet(blitz_dom::UserAgentStylesheet::parse(
            crate::DEFAULT_UA_STYLESHEET,
        ));
        if let Some(sheet) = ua_stylesheet {
            doc.add_user_agent_stylesheet(blitz_dom::UserAgentStylesheet::parse(&sheet));
        }
        // Depth guard BEFORE resolve/bind: past the bound the taffy
        // block-layout recursion inside `resolve` overflows the stack — a
        // process kill, not a recoverable failure (see `crate::depth_guard`
        // for the measured thresholds). Substitute an error page; the
        // rejected document's drop is a flat arena walk and stays safe.
        let mut too_deep: Option<usize> = None;
        // TWO checks, each guarding a different property:
        //
        //  * `rejected` (the raw pre-vet, above) guards the SECURITY property:
        //    a document we are about to reject must not run its scripts.
        //  * `post_depth` (here) guards the CRASH property: a document that is
        //    shallow when parsed but deep afterwards must still be rejected, or
        //    `document.write()` walks past the guard into `resolve()` and kills
        //    the process (round-5 S1: a 129-byte page built 3000 levels that
        //    way and aborted with a stack overflow).
        //
        // Neither subsumes the other: skipping the post check lets a
        // write-deepened page abort; skipping the pre check lets a rejected
        // page's scripts run.
        let post_depth = crate::depth_guard::over_depth_bound(&doc);
        if let Some(depth) = rejected.or(post_depth) {
            too_deep = Some(depth);
            doc = too_deep_error_page(depth, crate::depth_guard::max_dom_depth());
        }
        doc.resolve(0.0);

        #[cfg(feature = "js")]
        let js = {
            // SECURITY: a REJECTED document's scripts must not run. `html` is
            // the untrusted original; executing its scripts against the
            // substitute error page would run arbitrary input on a page that
            // never laid out (round-2 S2 of #208: measured a script tag in a
            // too-deep document still executed). The page gets no JS at all.
            let scripts = if too_deep.is_some() {
                Vec::new()
            } else {
                aris_js::extract_scripts(&html)
            };
            let mut rt = JsRuntime::new();
            rt.bind_page_scripts(&mut doc, &scripts, "", true);
            Some(rt)
        };
        #[cfg(not(feature = "js"))]
        let _js = ();

        Self {
            doc,
            viewport,
            needs_redraw: true,
            too_deep,
            #[cfg(feature = "js")]
            js,
        }
    }

    /// Total node count of the loaded document (probe observability for the
    /// depth-guard funnels; the rejected path installs a fixed-shape error
    /// page).
    pub fn node_count(&self) -> usize {
        self.doc.tree().iter().count()
    }

    /// `Some(depth)` when the requested HTML exceeded the nesting-depth bound
    /// and an error page was substituted (see [`crate::depth_guard`]).
    pub fn too_deep(&self) -> Option<usize> {
        self.too_deep
    }

    /// Report a pointer event at CSS-pixel coordinates. `Down` dispatches
    /// `PointerDown`; `Up` dispatches `PointerUp` and (under `js`) fires the
    /// click handlers of the hovered node; `Move` moves the hover node.
    /// Returns whether a repaint is advised.
    pub fn pointer(
        &mut self,
        kind: PointerKind,
        x: f32,
        y: f32,
        mods: keyboard_types::Modifiers,
    ) -> bool {
        let pressed = matches!(kind, PointerKind::Down);
        let event = BlitzPointerEvent {
            id: BlitzPointerId::Mouse,
            is_primary: true,
            coords: PointerCoords {
                page_x: x,
                page_y: y,
                screen_x: x,
                screen_y: y,
                client_x: x,
                client_y: y,
            },
            button: MouseEventButton::Main,
            buttons: if pressed {
                MouseEventButtons::Primary
            } else {
                MouseEventButtons::empty()
            },
            mods,
            details: unsafe { core::mem::zeroed() },
            element: Default::default(),
            active_pointers: Default::default(),
        };
        let ui = match kind {
            PointerKind::Move => UiEvent::PointerMove(event),
            PointerKind::Down => UiEvent::PointerDown(event),
            PointerKind::Up => UiEvent::PointerUp(event),
        };
        self.doc.handle_ui_event(ui);
        if pressed {
            self.needs_redraw = true;
            return true;
        }
        if matches!(kind, PointerKind::Up) {
            #[cfg(feature = "js")]
            {
                let target = self.doc.get_hover_node_id().unwrap_or_default();
                if let (Some(rt), doc) = (self.js.as_mut(), &mut self.doc) {
                    rt.fire_click(doc, target.as_u64());
                }
            }
            self.needs_redraw = true;
            return true;
        }
        false
    }

    /// Dispatch a key press or release (chosen by `event.state`).
    /// Returns whether a repaint is advised.
    pub fn key(&mut self, event: blitz_traits::events::BlitzKeyEvent) -> bool {
        let ui = match event.state {
            KeyState::Pressed => UiEvent::KeyDown(event),
            KeyState::Released => UiEvent::KeyUp(event),
        };
        self.doc.handle_ui_event(ui);
        self.needs_redraw = true;
        true
    }

    /// Scroll the hovered node vertically by `dy` CSS pixels (a positive `dy`
    /// scrolls towards the top; the demo browser injects
    /// `overflow-x:hidden`, so only the vertical axis has range). Returns
    /// whether the document changed.
    pub fn wheel(&mut self, dy: f64) -> bool {
        let hover = self.doc.get_hover_node_id().unwrap_or_default();
        let changed = self.doc.scroll_node_by_has_changed(hover, 0.0, dy);
        if changed {
            self.needs_redraw = true;
        }
        changed
    }

    /// Deliver an IME event to the focused node. Returns whether a repaint is
    /// advised. Additive — no demo-browser path exercises this yet.
    pub fn ime(&mut self, event: blitz_traits::events::BlitzImeEvent) -> bool {
        self.doc.handle_ui_event(UiEvent::Ime(event));
        self.needs_redraw = true;
        true
    }

    /// Insert `text` into the focused node. Returns whether a repaint is
    /// advised. Additive — no demo-browser path exercises this yet.
    pub fn paste(&mut self, text: &str) -> bool {
        self.doc.handle_ui_event(UiEvent::Paste(text.to_owned()));
        self.needs_redraw = true;
        true
    }

    /// Set the viewport (size, scale, colour scheme, zoom) without rebuilding
    /// the document: DOM state — input values, scroll positions, registered
    /// listeners — survives. blitz-dom flushes the new size on the next
    /// `resolve`, which `render` performs. Returns whether a repaint is
    /// advised.
    pub fn set_viewport(&mut self, viewport: Viewport) -> bool {
        let changed = self.viewport != viewport;
        if changed {
            self.doc.set_viewport(viewport.clone());
            self.viewport = viewport;
            self.needs_redraw = true;
        }
        changed
    }

    /// Dispatch queued document events and poll the JS timers. Returns
    /// whether a repaint is advised (true when a timer fired).
    pub fn poll(&mut self) -> bool {
        self.doc.handle_messages();
        #[cfg(feature = "js")]
        {
            if let (Some(rt), doc) = (self.js.as_mut(), &mut self.doc) {
                // Both MUST run each tick: `||` would short-circuit past
                // fire_raf whenever a timer is due, starving the rAF queue.
                let timers = rt.poll_timers(doc);
                let raf = rt.fire_raf(doc);
                if timers || raf {
                    self.needs_redraw = true;
                    return true;
                }
            }
        }
        false
    }

    /// Resolve layout and paint into `frame`, which must match the viewport
    /// size. Clears the redraw flag.
    #[cfg(feature = "render")]
    pub fn render(&mut self, frame: &mut crate::Frame) {
        debug_assert_eq!(
            (frame.width, frame.height),
            (self.viewport.window_size.0, self.viewport.window_size.1),
            "frame size must match the viewport"
        );
        let scale = self.viewport.hidpi_scale as f64;
        let width = frame.width;
        let height = frame.height;
        self.doc.resolve(0.0);
        use anyrender::ImageRenderer as _;
        let mut renderer = anyrender_vello_cpu::VelloCpuImageRenderer::new(width, height);
        renderer.render(
            |scene| {
                blitz_paint::paint_scene(scene, &mut self.doc, scale, width, height, 0, 0);
            },
            &mut frame.rgba,
        );
        self.needs_redraw = false;
    }

    /// True between any state-changing call and the next `render`.
    pub fn needs_redraw(&self) -> bool {
        self.needs_redraw
    }

    /// The viewport last set (initially the one `load` received).
    pub fn viewport(&self) -> &Viewport {
        &self.viewport
    }

    /// Escape hatch for hosts that need chrome-level detail: hover rect,
    /// cursor, link URL, scroll metrics.
    pub fn doc(&self) -> &HtmlDocument {
        &self.doc
    }

    /// Mutable escape hatch (draw into it before `render`).
    pub fn doc_mut(&mut self) -> &mut HtmlDocument {
        &mut self.doc
    }
}

/// SSR pre-pass shared with the demo browser: runs the page's `<script>`
/// blocks once through aris-js and splices any `document.write` body output
/// into the HTML before parsing. Mirrors `winit_backend::run_scripts_ssr`.
#[cfg(feature = "js")]
fn ssr_pre_pass(html: &str) -> String {
    let result = aris_js::execute_scripts(html);
    for e in &result.errors {
        tracing::warn!("[engine] {}", e);
    }
    if let Some(body) = result.document_props.get("body")
        && !body.is_empty()
    {
        return html.replace("</body>", &format!("{}\n</body>", body));
    }
    html.to_string()
}

/// The substitute document shown when a load breaches the nesting-depth bound
/// (`crate::depth_guard`). Deliberately shallow — it must pass the same guard.
fn too_deep_error_page(depth: usize, max: usize) -> HtmlDocument {
    let config = DocumentConfig {
        font_ctx: Some(crate::new_embedded_font_context()),
        ..Default::default()
    };
    let html = format!(
        "<!DOCTYPE html><html><head><style>\
         body {{ margin: 2rem; font-family: sans-serif; }}\
         h1 {{ font-size: 1.4rem; }}\
         </style></head><body>\
         <h1>Page not rendered: too deeply nested</h1>\
         <p>This document nests elements {depth} levels deep; the supported \
         maximum is {max}. Rendering deeper trees overflows the layout \
         engine's stack, so the document was rejected before layout.</p>\
         </body></html>"
    );
    HtmlDocument::from_html(&html, config)
}

#[cfg(all(test, feature = "js"))]
mod depth_guard_funnel_tests {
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

    /// SECURITY pin (round-4 S1 of #208): a document the depth guard REJECTS
    /// must not run its own scripts. The discriminator is a script that APPENDS
    /// a node when executed — the substituted error page is a normal document
    /// with a real `<body>`, so an executed script measurably grows the arena.
    /// Measured: gate present → 10 nodes; bind gate removed → 11 (and five
    /// appends → 15). The round-3 attempt used an attribute write and could not
    /// discriminate; this one does.
    #[test]
    fn a_rejected_document_does_not_append_into_the_error_page_body() {
        let without = EngineDocument::load(&deep_html(4000, ""), EngineOptions::default());
        let with = EngineDocument::load(
            &deep_html(
                4000,
                "<script>document.body.appendChild(document.createElement('div'))</script>",
            ),
            EngineOptions::default(),
        );
        assert!(without.too_deep().is_some(), "the fixture must be rejected");
        assert!(
            with.too_deep().is_some(),
            "the scripted fixture must be rejected too"
        );
        assert_eq!(
            without.node_count(),
            with.node_count(),
            "a rejected document's scripts must not run: the script appends a node, \
             so an executed script makes the error page's node count differ"
        );
    }

    /// SECURITY pin: several appends amplify the signal (guard against an
    /// off-by-one that a single node would hide).
    #[test]
    fn a_rejected_document_does_not_run_repeated_appends() {
        let without = EngineDocument::load(&deep_html(4000, ""), EngineOptions::default());
        let with = EngineDocument::load(
            &deep_html(
                4000,
                "<script>for(var i=0;i<5;i++){document.body.appendChild(document.createElement('div'))}</script>",
            ),
            EngineOptions::default(),
        );
        assert_eq!(
            without.node_count(),
            with.node_count(),
            "five appends from a rejected document must not reach the error page"
        );
    }

    /// Control: a SHALLOW document's script still runs. The comparison is
    /// between TWO script-bearing documents (one no-op, one appending), so the
    /// `<script>` element's own node cost cancels out — an earlier version
    /// compared a script-less document against a script-bearing one and stayed
    /// green even with page scripts disabled wholesale (round-5 F2c).
    #[test]
    fn a_shallow_document_still_runs_its_appends() {
        let noop = EngineDocument::load(
            "<html><body><p>x</p><script>var unused=1;</script></body></html>",
            EngineOptions::default(),
        );
        let appending = EngineDocument::load(
            "<html><body><p>x</p><script>document.body.appendChild(document.createElement('div'))</script></body></html>",
            EngineOptions::default(),
        );
        assert!(
            noop.too_deep().is_none(),
            "the shallow fixture must pass the guard"
        );
        assert!(
            appending.node_count() > noop.node_count(),
            "a shallow page's own script must still run: with both documents \
             carrying a script element, only a real append explains a count difference"
        );
    }

    /// CALLER-SIDE pin (round-7 S2 of #208): the shared pin in
    /// `depth_guard::tests` fixes the FUNCTION; this one fixes the FUNNEL, so
    /// deleting the engine's call to `vet_before_scripts` cannot pass silently.
    ///
    /// Observable: the SSR closure logs a `tracing::warn!` per script error, so
    /// a scoped subscriber sees whether it ran. Measured: pristine -> no such
    /// warning for a rejected document; with the pre-vet call removed ->
    /// `Script 0 error: Error: PWNED` appears.
    #[test]
    fn the_engine_funnel_does_not_run_a_rejected_documents_scripts() {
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

        let _ = with_default(subscriber, || {
            EngineDocument::load(
                &deep_html(4000, "<script>throw new Error('PWNED')</script>"),
                EngineOptions::default(),
            )
        });

        let logged = String::from_utf8_lossy(&cap.0.lock().unwrap()).to_string();
        assert!(
            !logged.contains("PWNED"),
            "the engine funnel must not run a rejected document's scripts \
             (a script error would be logged); logged tail: {logged}"
        );
    }

    /// SECURITY pin (round-5 S1): a document that is SHALLOW when parsed but
    /// becomes deep through `document.write()` must still be rejected — a
    /// 129-byte page can otherwise build thousands of levels and walk past the
    /// guard into `resolve()`, which aborts the process (measured rc=134).
    #[test]
    fn a_document_that_document_write_deepens_is_still_rejected() {
        let mut doc_write = String::from("<html><body><script>document.write('");
        for _ in 0..3000 {
            doc_write.push_str("<div>");
        }
        doc_write.push('x');
        for _ in 0..3000 {
            doc_write.push_str("</div>");
        }
        doc_write.push_str("')</script></body></html>");
        let doc = EngineDocument::load(&doc_write, EngineOptions::default());
        assert!(
            doc.too_deep().is_some(),
            "a document that becomes deep after the SSR pass must be rejected \
             (post-parse re-vet); without it the process aborts in resolve()"
        );
    }
    /// R17's S3: a WEAK guard for the dual-drain wiring — it proves the rAF
    /// drain runs in a tick sequence that also has a recurring timer, but
    /// NOT that both drains run in the SAME tick: measured, the rAF fires on
    /// tick 1 while the interval is not yet due, so reverting to
    /// `poll_timers() || fire_raf()` still passes. A discriminating form
    /// needs a timer that is guaranteed due on the tick the rAF is queued
    /// (a same-tick ordering control the EngineDocument harness does not
    /// yet expose). Recorded rather than claimed as a pin.
    #[test]
    fn a_tick_runs_both_the_timer_and_the_raf_drain() {
        let html = r#"<html><body><div id="out">i</div>
            <script>
            setInterval(function () {
                document.getElementById('out').setText(
                    document.getElementById('out').textContent + 'T');
            }, 0);
            requestAnimationFrame(function () {
                document.getElementById('out').setText(
                    document.getElementById('out').textContent + 'R');
            });
            </script></body></html>"#;
        let mut doc = EngineDocument::load(html, EngineOptions::default());
        // Several ticks: an interval stays due every tick, so a short-
        // circuiting wiring would never let the rAF fire.
        let mut any = false;
        for _ in 0..5 {
            any |= doc.poll();
        }
        assert!(any, "the tick must report work");
        let out: String = doc
            .doc()
            .tree()
            .iter()
            .find(|(_, n)| n.attr(blitz_dom::local_name!("id")) == Some("out"))
            .and_then(|(i, _)| doc.doc().get_node(i).map(|n| n.text_content()))
            .unwrap_or_default();
        assert!(
            out.contains('R'),
            "the rAF drain must run even when a timer is due (got {out:?}) — `||` would starve it"
        );
    }
}
