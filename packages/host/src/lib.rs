#![allow(clippy::collapsible_if)]
#![allow(clippy::new_without_default)]
#![allow(clippy::chunks_exact_to_as_chunks)]
#![allow(clippy::drop_non_drop)]
#![allow(unused_variables)]
#![allow(unused_mut)]
//! aris-host — native WASM component host for the aris browser.
//!
//! Implements the browser-world interfaces directly against
//! `blitz_dom::BaseDocument`, skipping the HTML intermediate step entirely.

pub mod host;
pub mod stubs;

// Component-model bindings for the browser-full world.
// The bindgen macro generates type-safe traits and linker plumbing
// from the WIT files vendored in `wit/`.
pub mod bindings {
    wasmtime::component::bindgen!({
        path: "wit/composed",
        world: "browser-full",
    });
}

pub mod limits;
pub mod manifest;
pub use host::{
    Capabilities, HostDomState, host_dom, host_dom_mut, load_component, start_app_from_manifest,
};
pub use limits::Limits;

#[cfg(test)]
mod limits_tests;
