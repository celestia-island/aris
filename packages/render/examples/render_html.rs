//! Render an HTML file to a PPM image: no window, no network, no framebuffer.
//!
//! Usage:
//!   cargo run -p aris-render --example render_html -- page.html out.ppm
//!   cargo run -p aris-render --example render_html        # built-in sample page
//!
//! This is the reference use of the engine's one-shot embedding API. It calls
//! `render_html_with_font`, the plain path (embedded fonts; a renderer panic
//! aborts the process). `render_html` is the same rendering with
//! kei-compatibility fallbacks that swallow a renderer panic and return a
//! placeholder frame instead.

use std::path::Path;

const SAMPLE: &str = r#"<!DOCTYPE html><html><head><meta charset="utf-8"><style>
body { margin: 0; background: #282c34; color: #61afef; font-family: sans-serif; }
h1 { padding: 24px; }
</style></head><body><h1>Hello from aris</h1></body></html>"#;

fn main() {
    let mut args = std::env::args().skip(1);
    let (html, output) = match (args.next(), args.next()) {
        (None, _) => (SAMPLE.to_string(), "render_html.ppm".to_string()),
        (Some(input), Some(output)) => match std::fs::read_to_string(&input) {
            Ok(html) => (html, output),
            Err(error) => {
                eprintln!("render_html: cannot read {input}: {error}");
                std::process::exit(1);
            }
        },
        _ => {
            eprintln!(
                "usage: cargo run -p aris-render --example render_html -- [page.html] [out.ppm]"
            );
            std::process::exit(2);
        }
    };

    let config = aris_render::RenderConfig {
        width: 800,
        height: 600,
        scale: 1.0,
    };
    let frame = match aris_render::render_html_with_font(&html, &config) {
        Ok(frame) => frame,
        Err(error) => {
            eprintln!("render_html: {error}");
            std::process::exit(1);
        }
    };

    if let Some(dir) = Path::new(&output).parent()
        && let Err(error) = std::fs::create_dir_all(dir)
    {
        eprintln!("render_html: cannot create {}: {error}", dir.display());
        std::process::exit(1);
    }
    if let Err(error) = frame.save_ppm(&output) {
        eprintln!("render_html: cannot write {output}: {error}");
        std::process::exit(1);
    }
    println!("{}x{} -> {}", frame.width, frame.height, output);
}
