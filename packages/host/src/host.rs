use wasmtime_wasi::{ResourceTable, WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

/// The host state that implements the browser-world interfaces.
///
/// Wraps a `blitz_dom::BaseDocument` (or a lightweight DOM in the early
/// slices) and provides the native execution environment that
/// `tairitsu-ssr` provides through its virtual DOM — but without the
/// HTML intermediate step.
pub struct HostState {
    pub width: i32,
    pub height: i32,
    pub table: ResourceTable,
    pub wasi: WasiCtx,
    /// Tag names of the elements the component created, in creation order.
    pub elements: Vec<String>,
    /// Text content set by the component, in insertion order.
    pub texts: Vec<String>,
}

impl HostState {
    pub fn new(width: i32, height: i32) -> anyhow::Result<Self> {
        let table = ResourceTable::new();
        let wasi = WasiCtxBuilder::new().inherit_stdio().build();
        Ok(Self {
            width,
            height,
            table,
            wasi,
            elements: Vec::new(),
            texts: Vec::new(),
        })
    }
}

impl WasiView for HostState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

/// The lifecycle Host trait implementation.
impl crate::bindings::tairitsu_browser::full::lifecycle::Host for HostState {
    fn start(&mut self) -> Result<(), String> {
        tracing::info!("[host] lifecycle::start called");
        Ok(())
    }
}

/// Build a wasmtime `Linker` with the browser-world interfaces registered.
pub fn build_linker(engine: &wasmtime::Engine) -> anyhow::Result<wasmtime::component::Linker<HostState>> {
    use wasmtime::component::HasSelf;

    let mut linker = wasmtime::component::Linker::new(engine);

    crate::bindings::tairitsu_browser::full::lifecycle::add_to_linker::<
        HostState,
        HasSelf<HostState>,
    >(&mut linker, |state| state)?;

    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;

    Ok(linker)
}

/// Load a WASM component and instantiate it against the host.
pub fn load_component(
    engine: &wasmtime::Engine,
    linker: &wasmtime::component::Linker<HostState>,
    wasm_bytes: &[u8],
    width: i32,
    height: i32,
) -> anyhow::Result<(wasmtime::Store<HostState>, wasmtime::component::Instance)> {
    let component = wasmtime::component::Component::new(engine, wasm_bytes)?;
    let host = HostState::new(width, height)?;
    let mut store = wasmtime::Store::new(engine, host);
    let _instance = linker.instantiate(&mut store, &component)?;
    Ok((store, _instance))
}
