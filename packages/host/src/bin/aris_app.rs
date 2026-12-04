//! The app-host binary (P7 slice 4): read an `app.toml`, start the app
//! through `start_app_from_manifest`, run `lifecycle::start`, and render
//! the resulting DOM to pixels through the native funnel.
//!
//! # Event loop
//!
//! After `lifecycle::start` the binary drives aris-render's `JsRuntime`
//! against the host's own `BaseDocument`: each tick harvests the due timers
//! and the pending rAF callbacks (BOTH drains unconditionally — see
//! `engine.rs`'s `poll`), applies the resulting DOM ops, and re-renders. The
//! loop stops when a tick produces no work (or the tick cap is hit), so a
//! finished app exits promptly instead of spinning.
//!
//! Requires `--features js` (hand-written JS only; the component path — the
//! one this binary exists for — never needs it).
//!
//! Usage: aris_app <app-dir> <out.rgba> [width] [height]

use anyhow::Context;
use std::path::{Path, PathBuf};

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let app_dir = args
        .next()
        .context("usage: aris_app <app-dir> <out.rgba> [width] [height]")?;
    let out_path: PathBuf = args
        .next()
        .map(PathBuf::from)
        .context("missing <out.rgba>")?;
    let width: u32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(1200);
    let height: u32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(900);

    let manifest_path = Path::new(&app_dir).join("app.toml");
    let manifest = aris_host::manifest::AppManifest::parse(
        &std::fs::read_to_string(&manifest_path)
            .with_context(|| format!("reading {}", manifest_path.display()))?,
    )
    .map_err(|e| anyhow::anyhow!("invalid {}: {e}", manifest_path.display()))?;
    println!(
        "[aris-app] {} v{} (capabilities: {})",
        manifest.name,
        manifest.version,
        if manifest.capabilities.is_empty() {
            "none".to_string()
        } else {
            manifest
                .capabilities
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(",")
        }
    );

    let entry_path = Path::new(&app_dir).join(&manifest.entry);
    let wasm =
        std::fs::read(&entry_path).with_context(|| format!("reading {}", entry_path.display()))?;

    let (mut store, instance, _linker) =
        aris_host::start_app_from_manifest(&wasm, &manifest, width as i32, height as i32)?;
    println!("[aris-app] component instantiated");

    {
        let browser = aris_host::bindings::BrowserFull::new(&mut store, &instance)?;
        let lifecycle = browser.tairitsu_browser_full_lifecycle();
        match lifecycle.call_start(&mut store) {
            Ok(Ok(())) => println!("[aris-app] lifecycle::start complete"),
            Ok(Err(e)) => anyhow::bail!("lifecycle::start rejected: {e}"),
            Err(e) => return Err(e.into()),
        }
    }

    let config = aris_render::RenderConfig {
        width,
        height,
        scale: 1.0,
    };

    // The event loop: drive the JS runtime against the host's DOM until a
    // tick produces no work. `poll_timers` and `fire_raf` MUST both run every
    // tick (the `||` short-circuit starves the rAF queue whenever a timer is
    // due — pinned in engine.rs).
    #[cfg(feature = "js")]
    {
        let mut rt = aris_render::js_runtime::JsRuntime::new();
        // Bind the runtime to the component-produced DOM. An empty script
        // still installs the globals (timers, rAF, classList, …).
        rt.bind_and_run(aris_host::host_dom_mut(&mut store), "");
        let mut ticks = 0u32;
        loop {
            let doc = aris_host::host_dom_mut(&mut store);
            let timers = rt.poll_timers(doc);
            let doc = aris_host::host_dom_mut(&mut store);
            let raf = rt.fire_raf(doc);
            if !timers && !raf {
                break;
            }
            ticks += 1;
            if ticks >= 1000 {
                println!("[aris-app] tick cap reached ({ticks})");
                break;
            }
        }
        if ticks > 0 {
            println!("[aris-app] event loop ran {ticks} tick(s)");
        }
    }

    // Render the resulting DOM through the native funnel.
    let doc = aris_host::host_dom_mut(&mut store);
    let frame = aris_render::render_native_document(doc, &config)?;
    let non_white = frame
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| !(px[0] == 255 && px[1] == 255 && px[2] == 255))
        .count();
    println!(
        "[aris-app] rendered {}x{} ({} non-white px of {})",
        width,
        height,
        non_white,
        frame.rgba.len() / 4
    );
    std::fs::write(&out_path, &frame.rgba)
        .with_context(|| format!("writing {}", out_path.display()))?;
    println!("[aris-app] pixels written to {}", out_path.display());
    Ok(())
}
