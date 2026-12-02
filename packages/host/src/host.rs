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
