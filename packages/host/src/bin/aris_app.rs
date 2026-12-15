//! The app-host binary (P7 slice 4): read an `app.toml`, start the app
//! through `start_app_from_manifest`, run `lifecycle::start`, and — when
//! asked — drive the host's event loop before rendering the resulting DOM
//! to pixels through the native funnel.
//!
//! Usage: aris_app <app-dir> <out.rgba> [width] [height] [--ticks N]
//!
//! `--ticks N` runs up to N turns of `pump_loop` (which parks on its own
//! once the store goes idle for `MAX_IDLE_TICKS` turns) before rendering,
//! and prints how many turns ran and what the last one did. Without it the
//! binary renders immediately, which is what it did before this flag.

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
    // `--ticks N` (the flag may sit anywhere after the four positionals).
    let mut ticks: usize = 0;
    let rest: Vec<String> = args.collect();
    let mut i = 0;
    while i < rest.len() {
        if rest[i] == "--ticks" {
            let n = rest.get(i + 1).context("--ticks needs a number")?;
            ticks = n
                .parse()
                .with_context(|| format!("--ticks must be a number, got {n}"))?;
            i += 2;
        } else {
            anyhow::bail!(
                "unknown argument: {} (usage: aris_app <app-dir> <out.rgba> [width] [height] [--ticks N])",
                rest[i]
            );
        }
    }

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
    // Printed after startup succeeds: the four bounds the manifest set,
    // then the fixed ones every store carries, split by where their numbers
    // come from. Together they are what the component runs under; an
    // embedder that applies bounds of its own prints its own.
    println!("[aris-app] limits applied: {:?}", manifest.limits);
    println!(
        "[aris-app] fixed bounds, the SSR path's numbers: tables<={} table-elements<={} instances<={}",
        aris_host::limits::MAX_TABLES,
        aris_host::limits::MAX_TABLE_ELEMENTS,
        aris_host::limits::MAX_INSTANCES
    );
    println!(
        "[aris-app] fixed bounds, this host's own: timers<={} frames<={} queued-events<={}",
        aris_host::limits::MAX_PENDING_TIMERS,
        aris_host::limits::MAX_PENDING_FRAMES,
        aris_host::limits::MAX_QUEUED_EVENTS
    );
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
    // The guest's exported `start` built its DOM; the host's own machine is
    // what the pumps honour, so move it to the running state here — unless the
    // component already did, by calling the `lifecycle.start` it imports. A
    // component may do either; a second move from `Running` is not an edge, and
    // would fail the whole run. Only `Running` is left alone: a machine that
    // stopped may be started again, and that is an edge too.
    if store.data().lifecycle != aris_host::host::LifecycleState::Running {
        store
            .data_mut()
            .transition(aris_host::host::LifecycleState::Running)
            .map_err(|e| anyhow::anyhow!("lifecycle: {e}"))?;
    }
    // Print the state the store is actually in, not a literal: a binary that
    // moved nothing must not be able to print "running" anyway.
    println!("[aris-app] lifecycle state: {:?}", store.data().lifecycle);

    // Drive the event loop when asked. `pump_loop` stops on its own once
    // the store has been idle for `MAX_IDLE_TICKS` turns, so a `--ticks`
    // larger than the actual work is a ceiling, not a promise.
    if ticks > 0 {
        let (last, ran) = aris_host::host::pump_loop(&mut store, &instance, ticks)?;
        println!(
            "[aris-app] loop ran {ran} turn(s) of at most {ticks}; last turn fired {} timer/frame callback(s), dispatched {} event(s), idle={}",
            last.fired,
            last.events,
            last.is_idle()
        );
    }

    // Render the resulting DOM through the native funnel.
    let config = aris_render::RenderConfig {
        width,
        height,
        scale: 1.0,
    };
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
