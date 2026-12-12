//! The script door of the browser world: a JS module is a component.
//!
//! A wasm component imports the world's interfaces and exports the functions
//! the host calls back. A JS entry module does the same here:
//!
//! ```js
//! import { createElement } from "@celestia-island/tairitsu-world/document";
//!
//! export function onStart() {
//!     createElement("h1", undefined);
//! }
//! ```
//!
//! - `@celestia-island/tairitsu-world/<interface>` resolves in memory to the functions
//!   `aris_host::host::world_table` declares for that interface: the same ones the wasm
//!   door binds. Any other specifier, and an interface with nothing declared, is a
//!   link error.
//! - Handles cross as `bigint`, text as strings, flags as booleans, `none` as
//!   `undefined`. A number never stands in for a handle. A call that fails throws.
//! - The environment is the ECMAScript built-ins and `console`: no `window`, no
//!   `document`, no timers. What a module may do, it imports.
//! - The entry module's exports are the component's exports. `ScriptRuntime::start` calls
//!   `onStart`, which the wasm door knows as `lifecycle.start`.

mod loader;
mod runtime;
mod value;

pub use loader::WORLD_PREFIX;
pub use runtime::{START_EXPORT, ScriptError, ScriptRuntime};
