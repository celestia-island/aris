//! Render an HTML file to a PPM image: no window, no network, no framebuffer.
//!
//! Usage:
//!   cargo run -p aris-render --example render_html -- page.html out.ppm
//!   cargo run -p aris-render --example render_html -- page.html
//!   cargo run -p aris-render --example render_html        # built-in sample page
//!
//! With one argument the page is rendered at 800×600 CSS pixels into
//! `render_html.ppm` in the working directory; with none, a built-in sample
//! page is. Any other argument count is a usage error (exit status 2).
//!
//! The example calls `render_html_with_font`, the plain embedding path: a
//! renderer panic aborts the process. It deliberately stays away from
//! `render_html`, the same rendering with kei-compatibility fallbacks — that
//! path catches a renderer panic and returns a placeholder frame, and it
//! honours the `KEI_NO_DOM` escape hatch, which turns the whole rendering off.
//! A page that sets no background colour renders on black. Logging is not
//! initialised, so the only output is the result line.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

const SAMPLE: &str = r#"<!DOCTYPE html><html><head><meta charset="utf-8"><style>
body { margin: 0; background: #282c34; color: #61afef; font-family: sans-serif; }
h1 { padding: 24px; }
</style></head><body><h1>Hello from aris</h1></body></html>"#;

const USAGE: &str =
    "usage: cargo run -p aris-render --example render_html -- [page.html] [out.ppm]";

fn read(input: &OsString) -> String {
    match std::fs::read_to_string(input) {
        Ok(html) => html,
        Err(error) => {
            eprintln!(
                "render_html: cannot read {}: {error}",
                input.to_string_lossy()
            );
            std::process::exit(1);
        }
    }
}

#[cfg(feature = "render")]
fn main() {
    // `args_os`: a path that is not valid UTF-8 is reported, not a panic.
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let (html, output): (String, PathBuf) = match args.as_slice() {
        [] => (SAMPLE.to_string(), PathBuf::from("render_html.ppm")),
        [input] => (read(input), PathBuf::from("render_html.ppm")),
        [input, output] => (read(input), PathBuf::from(output)),
        _ => {
            eprintln!("{USAGE}");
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
    let output = output.to_string_lossy().into_owned();
    if let Err(error) = frame.save_ppm(&output) {
        eprintln!("render_html: cannot write {output}: {error}");
        std::process::exit(1);
    }
    println!("{}x{} -> {output}", frame.width, frame.height);
}

#[cfg(not(feature = "render"))]
fn main() {}
