//! Host-driven document: load once, click to focus an input, insert text via
//! paste, render two frames across a viewport change — proving DOM state
//! survives a resize without a rebuild.
//!
//! ```text
//! cargo run -p aris-render --features "render js" --example engine_host
//! ```
#[cfg(feature = "render")]
fn main() {
    use aris_render::engine::{EngineDocument, EngineOptions, PointerKind};
    use blitz_traits::shell::Viewport;

    let vp = |w, h| Viewport {
        window_size: (w, h),
        hidpi_scale: 1.0,
        ..Default::default()
    };
    let html = "<input id='box' style='margin:40px;width:300px' value=''><p>scroll me</p><div style='height:3000px'></div>";
    let mut d = EngineDocument::load(
        html,
        EngineOptions {
            viewport: vp(800, 600),
            ..Default::default()
        },
    );

    // Click into the input to focus it, then insert text via the paste route.
    d.pointer(PointerKind::Down, 60.0, 60.0, Default::default());
    d.pointer(PointerKind::Up, 60.0, 60.0, Default::default());
    d.paste("hello");
    d.poll();

    let mut frame = aris_render::Frame::new(800, 600);
    d.render(&mut frame);
    frame.save_ppm("engine_host_a.ppm").unwrap();

    // Resize without a rebuild: the pasted input value must survive.
    d.set_viewport(vp(1024, 768));
    d.poll();
    let mut frame2 = aris_render::Frame::new(1024, 768);
    d.render(&mut frame2);
    frame2.save_ppm("engine_host_b.ppm").unwrap();

    println!(
        "needs_redraw={} viewport={}x{}",
        d.needs_redraw(),
        d.viewport().window_size.0,
        d.viewport().window_size.1,
    );
}
#[cfg(not(feature = "render"))]
fn main() {}
