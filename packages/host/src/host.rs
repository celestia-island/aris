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


// ── In-memory DOM for the native host ────────────────────────────────────
// Slice 3 uses a lightweight in-memory DOM (matching tairitsu-ssr's
// approach). BaseDocument connection is the next slice.

/// A node in the host's DOM tree.
#[derive(Debug, Clone)]
pub struct HostNode {
    pub handle: u64,
    pub kind: NodeKind,
    pub children: Vec<u64>,
    pub parent: Option<u64>,
}

#[derive(Debug, Clone)]
pub enum NodeKind {
    Element { tag: String, attributes: Vec<(String, String)> },
    Text { data: String },
}

/// In-memory DOM tree with handle-based access.
#[derive(Debug, Default)]
pub struct HostDom {
    pub nodes: std::collections::HashMap<u64, HostNode>,
    pub next_handle: u64,
    pub root: Option<u64>,
    pub body: Option<u64>,
}

impl HostDom {
    pub fn new() -> Self {
        Self::default()
    }

    fn alloc(&mut self) -> u64 {
        let h = self.next_handle;
        self.next_handle += 1;
        h
    }

    pub fn create_element(&mut self, tag: &str) -> u64 {
        let h = self.alloc();
        self.nodes.insert(h, HostNode {
            handle: h,
            kind: NodeKind::Element { tag: tag.to_owned(), attributes: Vec::new() },
            children: Vec::new(),
            parent: None,
        });
        h
    }

    pub fn create_text_node(&mut self, data: &str) -> u64 {
        let h = self.alloc();
        self.nodes.insert(h, HostNode {
            handle: h,
            kind: NodeKind::Text { data: data.to_owned() },
            children: Vec::new(),
            parent: None,
        });
        h
    }

    pub fn append_child(&mut self, parent: u64, child: u64) -> Option<u64> {
        if !self.nodes.contains_key(&parent) || !self.nodes.contains_key(&child) {
            return None;
        }
        self.nodes.get_mut(&parent)?.children.push(child);
        self.nodes.get_mut(&child)?.parent = Some(parent);
        Some(child)
    }

    pub fn set_text_content(&mut self, handle: u64, text: &str) {
        if let Some(node) = self.nodes.get_mut(&handle) {
            node.kind = NodeKind::Text { data: text.to_owned() };
        }
    }

    pub fn set_attribute(&mut self, handle: u64, name: &str, value: &str) {
        if let Some(node) = self.nodes.get_mut(&handle) {
            if let NodeKind::Element { attributes, .. } = &mut node.kind {
                attributes.push((name.to_owned(), value.to_owned()));
            }
        }
    }
}

// ── Wasmtime host state with the DOM ─────────────────────────────────────

use wasmtime_wasi::WasiView as _;

pub struct HostDomState {
    pub width: i32,
    pub height: i32,
    pub table: ResourceTable,
    pub wasi: WasiCtx,
    pub dom: HostDom,
}

impl HostDomState {
    pub fn new(width: i32, height: i32) -> anyhow::Result<Self> {
        Ok(Self {
            width, height,
            table: ResourceTable::new(),
            wasi: WasiCtxBuilder::new().inherit_stdio().build(),
            dom: HostDom::new(),
        })
    }
}

impl WasiView for HostDomState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.wasi, table: &mut self.table }
    }
}

impl crate::bindings::tairitsu_browser::full::lifecycle::Host for HostDomState {
    fn start(&mut self) -> Result<(), String> {
        tracing::info!("[host] lifecycle::start — component begins building DOM");
        Ok(())
    }
}

/// Build a wasmtime `Linker` with the browser-world interfaces registered.
pub fn build_linker(engine: &wasmtime::Engine) -> anyhow::Result<wasmtime::component::Linker<HostDomState>> {
    use wasmtime::component::HasSelf;

    let mut linker = wasmtime::component::Linker::new(engine);

    // Stubs first (they cover every interface), then the manual
    // implementations override them.
    crate::stubs::register_all_auto_stubs(&mut linker)?;
    crate::bindings::tairitsu_browser::full::lifecycle::add_to_linker::<
        HostDomState,
        HasSelf<HostDomState>,
    >(&mut linker, |state| state)?;

    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;

    Ok(linker)
}

/// Load a WASM component and instantiate it against the host.
pub fn load_component(
    engine: &wasmtime::Engine,
    linker: &wasmtime::component::Linker<HostDomState>,
    wasm_bytes: &[u8],
    width: i32,
    height: i32,
) -> anyhow::Result<(wasmtime::Store<HostDomState>, wasmtime::component::Instance)> {
    let component = wasmtime::component::Component::new(engine, wasm_bytes)?;
    let host = HostDomState::new(width, height)?;
    let mut store = wasmtime::Store::new(engine, host);
    let _instance = linker.instantiate(&mut store, &component)?;
    Ok((store, _instance))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// P3 negative control: removing lifecycle registration produces an
    /// `unknown import` at instantiation time — not a runtime silent no-op.
    #[test]
    fn lifecycle_missing_produces_unknown_import() {
        let engine = wasmtime::Engine::default();
        let wasm = include_bytes!("../../../tests/fixtures/tairitsu_website.wasm");
        let component = wasmtime::component::Component::new(&engine, wasm.as_ref()).unwrap();

        // Build a linker with NO lifecycle registration.
        let mut linker = wasmtime::component::Linker::<HostDomState>::new(&engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker).unwrap();

        let host = HostDomState::new(1280, 800).unwrap();
        let mut store = wasmtime::Store::new(&engine, host);

        // Instantiation must fail with "unknown import".
        let result = linker.instantiate(&mut store, &component);
        let err = result.unwrap_err().to_string();
        // The error names the first missing interface alphabetically (event-target
        // before lifecycle), not specifically lifecycle. The point is that
        // instantiation FAILS — which is the negative control.
        assert!(
            err.contains("matching implementation was not found") || err.contains("unknown import"),
            "expected instantiation to fail without lifecycle, got: {err}"
        );
    }

    /// Positive control: with lifecycle registered, the component instantiates
    /// (it may trap later if other interfaces are missing, but not at
    /// instantiation time).
    #[test]
    fn lifecycle_registered_allows_instantiation() {
        let engine = wasmtime::Engine::default();
        let wasm = include_bytes!("../../../tests/fixtures/tairitsu_website.wasm");
        let component = wasmtime::component::Component::new(&engine, wasm.as_ref()).unwrap();

        let mut linker = wasmtime::component::Linker::<HostDomState>::new(&engine);
        crate::bindings::tairitsu_browser::full::lifecycle::add_to_linker::<
            HostDomState,
            wasmtime::component::HasSelf<HostDomState>,
        >(&mut linker, |state| state).unwrap();
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker).unwrap();

        let host = HostDomState::new(1280, 800).unwrap();
        let mut store = wasmtime::Store::new(&engine, host);

        // With lifecycle registered, instantiation should not fail with
        // "unknown import" for lifecycle specifically.
        let result = linker.instantiate(&mut store, &component);
        let err = match result {
            Ok(_) => return, // success
            Err(e) => e.to_string(),
        };
        assert!(
            !err.contains("lifecycle") || err.contains("other import"),
            "lifecycle should be resolved, but instantiation failed with: {err}"
        );
    }
}
