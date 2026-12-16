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
pub mod world;

/// What the stub generator must not emit, and which capability each gated
/// interface needs. `build.rs` includes the same file at build time, and the
/// generated stubs guard the rows the generator emits, which are the rows
/// that are not manual interfaces; the library reads the same table at
/// resolution (`Capabilities::serves`) for every row, so both doors consult
/// one list and each applies it where it registers.
pub mod skip_table;
pub use host::{
    Capabilities, HostDomState, host_dom, host_dom_mut, load_component, start_app_from_manifest,
};
/// The execution bounds an embedder hands to `load_component`, or applies
/// itself to a store it assembles.
pub use limits::Limits;
/// The wasmtime this crate's public API speaks. `Limits::apply_to` and
/// `load_component` take its `Store` and `Linker`; name them through this
/// re-export rather than declaring a `wasmtime` of your own, so the types
/// are the same ones.
pub use wasmtime;
pub use world::{HostVal, WorldFn};

#[cfg(test)]
mod limits_tests;
