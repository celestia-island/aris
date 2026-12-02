//! aris-host — native WASM component host for the aris browser.
//!
//! Implements the browser-world interfaces directly against
//! `blitz_dom::BaseDocument`, skipping the HTML intermediate step entirely.

pub mod host;
pub use host::HostDocument;
