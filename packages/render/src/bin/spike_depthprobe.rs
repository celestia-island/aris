//! spike-deepdom-locate: stage-isolated deep-DOM stack-overflow locator (#198 R3).
//!
//! DEPTH-RAMP CRASH LOCATOR, not a perf probe (see `spike_probe` for the R2
//! perf lane). Runs ONE stage of the document pipeline at ONE nesting depth,
//! so a crash can be attributed to exactly that stage:
//!
//! - `parse`: `HtmlDocument::from_html` (html5ever / blitz-html), doc leaked
//! - `resolve`: parse + `doc.resolve(0.0)` (stylo cascade + taffy layout), leaked
//! - `bind`: parse + resolve + aris `JsRuntime::bind_and_run` (empty script),
//!   BOTH doc and runtime leaked (drop excluded)
//! - `js`: bind + a JS tree access (`getElementById` on the deepest node)
//! - `rtdrop`: parse + resolve + bind, then drop the runtime only (doc leaked)
//! - `drop`: parse + resolve, then explicit `drop(doc)` (blitz-dom drop)
//! - `dropbind`: parse + resolve + bind(empty), then drop doc then runtime —
//!   the real end-of-window sequence
//! - `render`: full `render_html_with_font` pipeline (parse+resolve+paint)
//!   and its natural drops
//!
//! Each phase prints a flushed `PHASE <name>` marker to stderr, so even a hard
//! crash leaves the exact phase of death in the log tail. Pair with
//! `RUST_BACKTRACE=1` and/or gdb for frames.
//!
//! Usage: `spike_depthprobe <stage> <depth>`
#![cfg(feature = "js")]

use std::io::Write;

use blitz_dom::DocumentConfig;
use blitz_html::HtmlDocument;

fn phase(name: &str) {
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "PHASE {name}");
    let _ = err.flush();
}

/// A chain of `depth` nested `<div>`s with a text leaf, same shape as the
/// R2 probe's `chain_html` but scaled past the crash threshold.
fn chain_html(depth: usize) -> String {
    let mut html = String::with_capacity(depth * 22);
    html.push_str("<!DOCTYPE html><html><body>");
    for i in 0..depth {
        html.push_str(&format!("<div id=\"d{i}\">"));
    }
    html.push_str("leaf");
    for _ in 0..depth {
        html.push_str("</div>");
    }
    html.push_str("</body></html>");
    html
}

fn make_doc(html: &str) -> HtmlDocument {
    phase("parse-start");
    let config = DocumentConfig::default();
    let doc = HtmlDocument::from_html(html, config);
    phase("parse-done");
    doc
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: spike_depthprobe <stage> <depth>");
        std::process::exit(2);
    }
    let stage = args[1].clone();
    let depth: usize = args[2].parse().expect("depth must be a number");
    let html = chain_html(depth);
    eprintln!(
        "PROBE stage={stage} depth={depth} html_bytes={} pid={}",
        html.len(),
        std::process::id()
    );

    match stage.as_str() {
        "parse" => {
            let doc = make_doc(&html);
            std::mem::forget(doc);
        }
        "resolve" => {
            let mut doc = make_doc(&html);
            phase("resolve-start");
            doc.resolve(0.0);
            phase("resolve-done");
            std::mem::forget(doc);
        }
        "bind" => {
            let mut doc = make_doc(&html);
            phase("resolve-start");
            doc.resolve(0.0);
            phase("resolve-done");
            phase("bind-start");
            let mut rt = aris_render::js_runtime::JsRuntime::new();
            rt.bind_and_run(&mut doc, "");
            phase("bind-done");
            std::mem::forget(doc);
            std::mem::forget(rt);
        }
        "js" => {
            let mut doc = make_doc(&html);
            phase("resolve-start");
            doc.resolve(0.0);
            phase("resolve-done");
            phase("bind-start");
            let mut rt = aris_render::js_runtime::JsRuntime::new();
            rt.bind_and_run(&mut doc, "");
            phase("bind-done");
            phase("js-start");
            let script = format!(
                "var el = document.getElementById('d{}'); if (!el) throw 'missing'; el.tagName; el.id;",
                depth - 1
            );
            rt.bind_and_run_with_url(&mut doc, &script, "https://probe.local/");
            phase("js-done");
            std::mem::forget(doc);
            std::mem::forget(rt);
        }
        "rtdrop" => {
            let mut doc = make_doc(&html);
            phase("resolve-start");
            doc.resolve(0.0);
            phase("resolve-done");
            phase("bind-start");
            let mut rt = aris_render::js_runtime::JsRuntime::new();
            rt.bind_and_run(&mut doc, "");
            phase("bind-done");
            std::mem::forget(doc);
            drop(rt);
            phase("rtdrop-done");
        }
        "drop" => {
            let mut doc = make_doc(&html);
            phase("resolve-start");
            doc.resolve(0.0);
            phase("resolve-done");
            phase("drop-start");
            drop(doc);
            phase("drop-done");
        }
        "dropbind" => {
            let mut doc = make_doc(&html);
            phase("resolve-start");
            doc.resolve(0.0);
            phase("resolve-done");
            phase("bind-start");
            let mut rt = aris_render::js_runtime::JsRuntime::new();
            rt.bind_and_run(&mut doc, "");
            phase("bind-done");
            phase("drop-start");
            drop(doc);
            phase("drop-done");
            drop(rt);
            phase("rtdrop-done");
        }
        "render" => {
            phase("render-start");
            let config = aris_render::RenderConfig {
                width: 800,
                height: 600,
                scale: 1.0,
            };
            let frame = aris_render::render_html_with_font(&html, &config)
                .expect("render_html_with_font failed");
            phase("render-done");
            drop(frame);
            phase("frame-drop-done");
        }
        // ── No-resolve variants: establish each stage's OWN stack ceiling
        // below/without the layout recursion. The load-time guard skips
        // resolve entirely, so what must survive at the guard bound is
        // parse + drop (mandatory) and bind/js (if aris still binds a
        // rejected document to show an error page).
        "bindnr" => {
            let mut doc = make_doc(&html);
            phase("bind-start");
            let mut rt = aris_render::js_runtime::JsRuntime::new();
            rt.bind_and_run(&mut doc, "");
            phase("bind-done");
            std::mem::forget(doc);
            std::mem::forget(rt);
        }
        "jsnr" => {
            let mut doc = make_doc(&html);
            phase("bind-start");
            let mut rt = aris_render::js_runtime::JsRuntime::new();
            rt.bind_and_run(&mut doc, "");
            phase("bind-done");
            phase("js-start");
            let script = format!(
                "var el = document.getElementById('d{}'); if (!el) throw 'missing'; el.tagName; el.id;",
                depth - 1
            );
            rt.bind_and_run_with_url(&mut doc, &script, "https://probe.local/");
            phase("js-done");
            std::mem::forget(doc);
            std::mem::forget(rt);
        }
        "dropnr" => {
            let doc = make_doc(&html);
            phase("drop-start");
            drop(doc);
            phase("drop-done");
        }
        "rtdropnr" => {
            let mut doc = make_doc(&html);
            phase("bind-start");
            let mut rt = aris_render::js_runtime::JsRuntime::new();
            rt.bind_and_run(&mut doc, "");
            phase("bind-done");
            std::mem::forget(doc);
            drop(rt);
            phase("rtdrop-done");
        }
        // The depth guard end-to-end: the same full render path as `render`,
        // but through the guarded funnel. Over the bound this must print a
        // clean error and exit 0-ish instead of SIGSEGV.
        "guarded" => {
            phase("guarded-start");
            let config = aris_render::RenderConfig {
                width: 800,
                height: 600,
                scale: 1.0,
            };
            match aris_render::render_html_with_font(&html, &config) {
                Ok(_frame) => {
                    phase("guarded-ok");
                    eprintln!("GUARD stage=guarded depth={depth} result=rendered");
                }
                Err(e) => {
                    phase("guarded-rejected");
                    eprintln!("GUARD stage=guarded depth={depth} result=rejected error={e}");
                }
            }
        }
        // Security probe (#208 round-2 S2): a REJECTED document's own scripts
        // must not run. Builds the deep fixture WITH a script tag and loads it
        // through `EngineDocument::load`, then reports whether the page gained
        // the script's node. `result=rejected` plus `scriptExecuted=false` is
        // the contract; `scriptExecuted=true` is the bug this pins.
        "scripts" => {
            phase("scripts-start");
            // Default EngineOptions (Default derive) with our viewport.
            let opts = aris_render::engine::EngineOptions::default();
            let with_script = format!("{}\n<script>var x = 1;</script>", html);
            let doc = aris_render::engine::EngineDocument::load(&with_script, opts);
            // The security contract: a rejected document installs the error
            // page and must NOT run the untrusted script. We cannot observe
            // the script's effect without an attribute accessor, so report the
            // two facts the guard owns: the rejection and the node count of the
            // substituted page (a script-free error page has a fixed shape).
            eprintln!(
                "SCRIPTS depth={depth} tooDeep={} nodes={}",
                doc.too_deep()
                    .map(|d| d.to_string())
                    .unwrap_or_else(|| "none".into()),
                doc.node_count()
            );
        }
        other => {
            eprintln!("unknown stage: {other}");
            std::process::exit(2);
        }
    }
    eprintln!("PROBE stage={stage} depth={depth} ok");
}
