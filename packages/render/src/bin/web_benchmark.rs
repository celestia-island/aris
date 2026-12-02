// web_benchmark — render real web pages headlessly and dump a PNG.
//
// No window, no display, no input: fetch (or read) a page, run it through the
// same Blitz + Vello CPU pipeline the browser uses, and write the frame as a
// PNG. Timings are reported per stage so a slow page can be attributed to
// fetching, parsing/JS, layout or painting.
//
//   cargo run -p aris-render --features "net js" --bin web_benchmark -- \
//       <url-or-path> <out.png> [width] [height]
//
// Examples:
//   web_benchmark https://example.com out.png 1280 800
//   web_benchmark ./page.html out.png            # file:// or a bare path
//
// Exit codes: 0 = rendered, 1 = the page could not be fetched/read, 2 = bad
// arguments, 3 = the render itself failed (e.g. the depth guard rejected it).

use std::io::Write as _;
use std::time::Instant;

/// Fetch `target` and return its HTML. `target` may be an http(s) URL, a
/// `file://` URL, or a plain filesystem path.
#[cfg(feature = "net")]
fn load_html(target: &str) -> Result<String, String> {
    if target.starts_with("http://") || target.starts_with("https://") {
        let client = reqwest::blocking::Client::builder()
            .user_agent("aris/0.1 (like Gecko) web_benchmark")
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|e| format!("http client: {e}"))?;
        let response = client
            .get(target)
            .send()
            .map_err(|e| format!("GET {target}: {e}"))?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!("GET {target}: HTTP {status}"));
        }
        return response.text().map_err(|e| format!("read body: {e}"));
    }

    let path = target.strip_prefix("file://").unwrap_or(target);
    std::fs::read_to_string(path).map_err(|e| format!("read {path}: {e}"))
}

#[cfg(not(feature = "net"))]
fn load_html(target: &str) -> Result<String, String> {
    let path = target.strip_prefix("file://").unwrap_or(target);
    std::fs::read_to_string(path)
        .map_err(|e| format!("read {path}: {e} (rebuild with the `net` feature for http(s))"))
}

/// A minimal `NetProvider` for the headless benchmark: blocking HTTP(S) and
/// `file://` fetches dispatched on a background thread, so the renderer's
/// subresource requests (stylesheets, images, fonts) actually resolve without
/// pulling in the winit browser shell.
#[cfg(feature = "net")]
struct BenchNetProvider {
    client: reqwest::blocking::Client,
}

#[cfg(feature = "net")]
impl BenchNetProvider {
    fn new() -> Self {
        let client = reqwest::blocking::Client::builder()
            .user_agent("aris/0.1 (like Gecko) web_benchmark")
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .unwrap_or_else(|_| reqwest::blocking::Client::new());
        Self { client }
    }
}

#[cfg(feature = "net")]
impl blitz_traits::net::NetProvider for BenchNetProvider {
    fn fetch(
        &self,
        _doc_id: usize,
        request: blitz_traits::net::Request,
        handler: Box<dyn blitz_traits::net::NetHandler>,
    ) {
        let url = request.url.to_string();
        if std::env::var("ARIS_BENCH_VERBOSE").is_ok() {
            eprintln!("FETCH {url}");
        }
        let client = self.client.clone();
        std::thread::spawn(move || match fetch_bytes(&client, &url) {
            Ok(bytes) => {
                if std::env::var("ARIS_BENCH_VERBOSE").is_ok() {
                    eprintln!("DELIVER {url} ({} bytes)", bytes.len());
                }
                handler.bytes(url, bytes::Bytes::from(bytes))
            }
            Err(e) => {
                // `NetHandler` has no failure channel: report on stderr and
                // deliver an empty body so the renderer does not wait forever.
                eprintln!("SUBRESOURCE FAILED: {e}");
                handler.bytes(url, bytes::Bytes::new());
            }
        });
    }
}

#[cfg(feature = "net")]
fn fetch_bytes(client: &reqwest::blocking::Client, url: &str) -> Result<Vec<u8>, String> {
    if let Some(path) = url.strip_prefix("file://") {
        return std::fs::read(path).map_err(|e| format!("{url}: {e}"));
    }
    let response = client.get(url).send().map_err(|e| format!("{url}: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("{url}: HTTP {}", response.status()));
    }
    Ok(response
        .bytes()
        .map_err(|e| format!("{url}: {e}"))?
        .to_vec())
}

/// The base URL subresources resolve against: the page's own URL, or a
/// `file://` directory for a local file.
fn base_url_for(target: &str) -> Option<String> {
    if target.starts_with("http://") || target.starts_with("https://") {
        return Some(target.to_string());
    }
    let path = target.strip_prefix("file://").unwrap_or(target);
    let absolute = std::fs::canonicalize(path).ok()?;
    Some(format!("file://{}", absolute.display()))
}

/// How long to let background subresource fetches land (milliseconds).
fn settle_ms() -> u64 {
    std::env::var("ARIS_BENCH_SETTLE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1500)
}

fn main() {
    aris_render::init_logging();

    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: web_benchmark <url-or-path> <out.png> [width] [height]");
        std::process::exit(2);
    }
    let target = &args[1];
    let out = &args[2];
    let width: u32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(1280);
    let height: u32 = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(800);

    // Stage 1: fetch / read.
    let t_load = Instant::now();
    let html = match load_html(target) {
        Ok(html) => html,
        Err(e) => {
            eprintln!("LOAD FAILED: {e}");
            std::process::exit(1);
        }
    };
    let load_ms = t_load.elapsed().as_secs_f64() * 1000.0;

    // Stage 2: the whole render pipeline (parse -> subresources -> layout ->
    // paint). The EngineDocument path is used rather than `render_html*` so a
    // net provider can fetch the page's own CSS/images/fonts: without one the
    // frame renders with the user-agent stylesheet only.
    let t_render = Instant::now();
    let viewport = blitz_traits::shell::Viewport {
        window_size: (width, height),
        hidpi_scale: 1.0,
        zoom: 1.0,
        ..Default::default()
    };
    let mut options = aris_render::engine::EngineOptions {
        viewport,
        base_url: base_url_for(target),
        ..Default::default()
    };
    #[cfg(feature = "net")]
    {
        options.net_provider = Some(std::sync::Arc::new(BenchNetProvider::new()));
    }
    let mut doc = aris_render::engine::EngineDocument::load(&html, options);
    // Subresource fetches run on background threads. They land in the
    // document's message queue, so the queue has to be drained for the
    // images/stylesheets to reach the layout tree — a bare `render()` after a
    // sleep would paint against a document that never saw them (measured: a
    // page with any `<img>` came out as an empty black frame).
    #[cfg(feature = "net")]
    {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(settle_ms());
        loop {
            doc.poll();
            if std::time::Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    let mut frame = aris_render::Frame::new(width, height);
    // The engine paints the page background itself, but a frame that is never
    // fully covered would otherwise stay at `Frame::new`'s zeroes (transparent
    // black). Start from the conventional white page so a screenshot always
    // shows what a browser would, and so a partially-painted frame is visible
    // as white rather than as an all-black image.
    if std::env::var("ARIS_BENCH_TRANSPARENT").is_err() {
        // Fill opaque white per pixel: written this way rather than via
        // `chunks_exact_mut(4)` so no clippy lint about chunk sizes fires on
        // either the winit or the net feature lane.
        let rgba = &mut frame.rgba;
        for i in (0..rgba.len()).step_by(4) {
            rgba[i] = 255;
            rgba[i + 1] = 255;
            rgba[i + 2] = 255;
            rgba[i + 3] = 255;
        }
    }
    doc.render(&mut frame);
    let render_ms = t_render.elapsed().as_secs_f64() * 1000.0;

    // Stage 3: encode + write.
    let t_write = Instant::now();
    let file = match std::fs::File::create(out) {
        Ok(file) => file,
        Err(e) => {
            eprintln!("WRITE FAILED: {out}: {e}");
            std::process::exit(3);
        }
    };
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), frame.width, frame.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = match encoder.write_header() {
        Ok(w) => w,
        Err(e) => {
            eprintln!("PNG HEADER FAILED: {e}");
            std::process::exit(3);
        }
    };
    if let Err(e) = writer.write_image_data(&frame.rgba) {
        eprintln!("PNG DATA FAILED: {e}");
        std::process::exit(3);
    }
    if let Err(e) = writer.finish() {
        eprintln!("PNG FINISH FAILED: {e}");
        std::process::exit(3);
    }
    let write_ms = t_write.elapsed().as_secs_f64() * 1000.0;

    // A one-line, machine-greppable summary.
    println!(
        "BENCHMARK target={target} html_bytes={} frame={}x{} load_ms={load_ms:.1} render_ms={render_ms:.1} write_ms={write_ms:.1} total_ms={:.1} out={out}",
        html.len(),
        frame.width,
        frame.height,
        load_ms + render_ms + write_ms
    );
    let _ = std::io::stdout().flush();
}
