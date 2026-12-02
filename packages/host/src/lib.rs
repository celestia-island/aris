//! aris-host — native WASM component host for the aris browser.
//!
//! Implements the browser-world interfaces directly against
//! `blitz_dom::BaseDocument`, skipping the HTML intermediate step entirely.

pub mod host;
pub use host::HostDocument;

// Component-model bindings for the browser-full world.
// The bindgen macro generates type-safe traits and linker plumbing
// from the WIT files vendored in `wit/`.
pub mod bindings {
    wasmtime::component::bindgen!({
        path: "wit/composed",
        world: "browser-full",
    });
}

pub use host::HostState;
