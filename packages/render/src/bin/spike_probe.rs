//! spike-lazy-materialization acceptance probe (#198 R2).
//!
//! Measures the wall-clock of the `populate_props ↔ cached_element_handle_inner`
//! mutual recursion on two fixture families:
//!
//! 1. DEPTH: a chain of N nested `<div>`s + `getElementById` on the deepest
//!    node. R2 (master) measured 790ms / 2.8s / 10.8s / 43s / 173s for
//!    depth 8/10/12/14/16 (~4× per +2 levels — exponential in depth).
//! 2. HANDLE COUNT: 500 flat `<div>`s + `getElementById` on each. R2
//!    measured 19.2s for 500 (17.7s for 300) — linear in handle count but
//!    with a huge per-handle constant from ancestor re-population.
//!
//! Each case runs TWICE against identically-built documents: once with an
//! empty script (bind-only floor) and once with the lookup script, so the
//! reported delta isolates the lookup-driven recursion from parse/bind cost.
//!
//! Usage: `cargo run -p aris-render --features "winit js" --bin spike_probe [-- release]`
//! `release` arg switches the depth sweep to the small set used for
//! release-mode sanity numbers.
#![cfg(feature = "js")]

use std::sync::Arc;
use std::time::Instant;

use blitz_dom::DocumentConfig;
use blitz_html::HtmlDocument;
use blitz_traits::shell::Viewport;

use aris_render::browser::{BrowserNavigationProvider, BrowserShellProvider, HttpNetProvider};

fn make_doc(html: &str) -> HtmlDocument {
    let viewport = Viewport {
        window_size: (800, 600),
        hidpi_scale: 1.0,
        ..Default::default()
    };
    let state = Arc::new(aris_render::browser::BrowserState::new());
    let doc_config = DocumentConfig {
        viewport: Some(viewport),
        net_provider: Some(Arc::new(HttpNetProvider::new())),
        navigation_provider: Some(Arc::new(BrowserNavigationProvider::new(Arc::clone(&state)))),
        shell_provider: Some(Arc::new(BrowserShellProvider::new(Arc::clone(&state)))),
        ..Default::default()
    };
    let mut doc = HtmlDocument::from_html(html, doc_config);
    doc.resolve(0.0);
    doc
}

/// Runs one case; returns (bind_only_ms, lookup_ms).
fn run_case(html: &str, lookup_script: &str) -> (u128, u128) {
    let mut doc = make_doc(html);
    let mut rt = aris_render::js_runtime::JsRuntime::new();
    let t0 = Instant::now();
    rt.bind_and_run(&mut doc, "");
    let bind_only = t0.elapsed().as_millis();

    let mut doc2 = make_doc(html);
    let mut rt2 = aris_render::js_runtime::JsRuntime::new();
    let t1 = Instant::now();
    rt2.bind_and_run(&mut doc2, lookup_script);
    let with_lookup = t1.elapsed().as_millis();
    let _ = rt;
    let _ = rt2;
    (bind_only, with_lookup)
}

fn chain_html(depth: usize) -> String {
    let mut html = String::from("<!DOCTYPE html><html><body>");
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

fn flat_html(n: usize) -> String {
    let mut html = String::from("<!DOCTYPE html><html><body>");
    for i in 0..n {
        html.push_str(&format!("<div id=\"n{i}\">x</div>"));
    }
    html.push_str("</body></html>");
    html
}

/// NESTED wide page: `groups` 4-deep branches, `per` leaf divs each, so
/// getElementById on a leaf sits at depth ~4+ — the shape where master's
/// per-lookup ancestor re-population (with its 2× per level) costs ~13
/// populate passes ≈ 38 ms/handle, matching R2's 19.2 s / 500 handles.
fn nested_wide_html(groups: usize, per: usize) -> String {
    let mut html = String::from("<!DOCTYPE html><html><body>");
    let mut id = 0usize;
    for g in 0..groups {
        html.push_str(&format!(
            "<div id=\"g{g}\"><div id=\"g{g}a\"><div id=\"g{g}b\">"
        ));
        for _ in 0..per {
            html.push_str(&format!("<div id=\"n{id}\">x</div>"));
            id += 1;
        }
        html.push_str("</div></div></div>");
    }
    html.push_str("</body></html>");
    html
}

fn main() {
    let release_mode = std::env::args().nth(1).as_deref() == Some("release");
    let depths: Vec<usize> = if release_mode {
        vec![8, 16]
    } else {
        vec![8, 10, 12, 14, 16]
    };

    println!("=== spike_probe: depth chain (1 handle = deepest node) ===");
    for d in depths {
        let html = chain_html(d);
        let script = format!("document.getElementById('d{}');", d - 1);
        let (bind_only, with_lookup) = run_case(&html, &script);
        println!(
            "depth={d:>2} bind_only={bind_only}ms with_lookup={with_lookup}ms lookup_delta={}ms",
            with_lookup.saturating_sub(bind_only)
        );
    }

    println!("=== spike_probe: handle count (flat divs, getElementById each) ===");
    for n in [1usize, 100, 500] {
        let html = flat_html(n);
        let script = if n == 1 {
            "document.getElementById('n0');".to_string()
        } else {
            format!("for (var i = 0; i < {n}; i++) {{ document.getElementById('n' + i); }}")
        };
        let (bind_only, with_lookup) = run_case(&html, &script);
        println!(
            "nodes={n:>3} bind_only={bind_only}ms with_lookup={with_lookup}ms lookup_delta={}ms",
            with_lookup.saturating_sub(bind_only)
        );
    }

    println!("=== spike_probe: nested wide (500 leaves at depth ~4) ===");
    {
        let html = nested_wide_html(10, 50);
        let script = "for (var i = 0; i < 500; i++) { document.getElementById('n' + i); }";
        let (bind_only, with_lookup) = run_case(&html, script);
        println!(
            "nested500 bind_only={bind_only}ms with_lookup={with_lookup}ms lookup_delta={}ms",
            with_lookup.saturating_sub(bind_only)
        );
    }

    println!("=== spike_probe: 500-div fast-path fixtures ===");
    {
        // Sibling WALK (the walk_handle fast path, round-2 S1 of PR #101):
        // hop nextElementSibling across all 500 children.
        let html = flat_html(500);
        let walk = "var el = document.getElementById('n0'); var c = 0; while (el) { c++; el = el.nextElementSibling; }";
        let (bind_only, with_lookup) = run_case(&html, walk);
        println!(
            "walk500 bind_only={bind_only}ms with_lookup={with_lookup}ms lookup_delta={}ms",
            with_lookup.saturating_sub(bind_only)
        );

        // children collection iteration (every child touched through the
        // element-scoped collection).
        let iter = "var kids = document.body.children; var c = 0; for (var i = 0; i < kids.length; i++) { c += kids[i].nodeType; }";
        let (bind_only, with_lookup) = run_case(&html, iter);
        println!(
            "iter500 bind_only={bind_only}ms with_lookup={with_lookup}ms lookup_delta={}ms",
            with_lookup.saturating_sub(bind_only)
        );

        // childNodes accessor reads (L940 live mirror).
        let cn = "var kids = document.body.childNodes; var c = 0; for (var i = 0; i < kids.length; i++) { c += (kids[i].nodeType || 0); }";
        let (bind_only, with_lookup) = run_case(&html, cn);
        println!(
            "childNodes500 bind_only={bind_only}ms with_lookup={with_lookup}ms lookup_delta={}ms",
            with_lookup.saturating_sub(bind_only)
        );
    }
    println!("=== done ===");
}
