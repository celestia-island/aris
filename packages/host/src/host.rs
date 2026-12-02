//! The native host: wires Wasmtime + WASI p2 + the browser-world interfaces
//! to a `BaseDocument`, skipping the HTML intermediate step.

/// The native document state a component manipulates through the
/// browser-world interfaces.
pub struct HostDocument {
    pub width: i32,
    pub height: i32,
    /// Tag names of the elements the component created, in creation order.
    pub elements: Vec<String>,
    /// Text content set by the component, in insertion order.
    pub texts: Vec<String>,
}

/// The host state that implements the browser-world interfaces.
///
/// Wraps a `blitz_dom::BaseDocument` (or a lightweight DOM in the early
/// slices) and provides the native execution environment that
/// `tairitsu-ssr` provides through its virtual DOM — but without the
/// HTML intermediate step.
pub use wasmtime_wasi::WasiView;

pub struct HostState {
    pub width: i32,
    pub height: i32,
}

impl HostState {
    pub fn new(width: i32, height: i32) -> Self {
        Self { width, height }
    }
}

/// The lifecycle Host trait implementation.
///
/// `lifecycle::start` is the component's entry point — the browser calls
/// it once after instantiation. Returning `Ok(())` tells the guest the
/// host environment is ready.
impl crate::bindings::tairitsu_browser::full::lifecycle::Host for HostState {
    fn start(&mut self) -> Result<(), String> {
        tracing::info!("[host] lifecycle::start called");
        Ok(())
    }
}

/// Build a wasmtime `Linker` with the browser-world interfaces registered.
///
/// In the early slices, only `lifecycle` is implemented; the rest return
/// `Err("not implemented")` or are simply not registered (which produces
/// an `unknown import` at instantiation time — the plan's negative control).
pub fn build_linker(engine: &wasmtime::Engine) -> wasmtime::component::Linker<HostState> {
    use wasmtime::component::HasSelf;

    let mut linker = wasmtime::component::Linker::new(engine);

    // Register the lifecycle interface (the component's entry point).
    crate::bindings::tairitsu_browser::full::lifecycle::add_to_linker::<
        HostState,
        HasSelf<HostState>,
    >(&mut linker, |state| state)
    .expect("failed to register lifecycle");

    linker
}

/// Load a WASM component and call `lifecycle::start` on it.
///
/// Returns the host state after the call (for inspection of the DOM tree
/// the component built).
pub fn load_and_start(wasm_bytes: &[u8], width: i32, height: i32) -> anyhow::Result<HostState> {
    use wasmtime::{Config, Engine, Store};

    let mut config = Config::new();
    config.wasm_component_model(true);
    let engine = Engine::new(&config)?;

    let component = wasmtime::component::Component::new(&engine, wasm_bytes)?;

    let mut linker = build_linker(&engine);

    // WASI p2 — required by most components.
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;

    let host = HostState::new(width, height);
    let mut store = Store::new(&engine, host);

    let instance = linker.instantiate(&mut store, &component)?;

    // Call lifecycle::start — the component's entry point.
    // The bindgen generates the correct types for the exported function.
    // We use the bindgen-generated wrapper instead of manual get_typed_func.
    // This requires the component to have been built with the same WIT world.
    // For now, just instantiate — the lifecycle call is done via the bindgen
    // bindings once the full interface set is registered.
    tracing::info!("[host] component instantiated, lifecycle::start deferred to full interface registration");

    // Take the host state back from the store.
    let host = store.into_data();
    Ok(host)
}
