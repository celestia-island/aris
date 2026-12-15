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
//!   `onStart`, which the wasm door knows as the exported `lifecycle.start`. The component
//!   moves the host machine to `Running` itself by calling the `start` it imports from
//!   `@celestia-island/tairitsu-world/lifecycle`, exactly as a wasm component does.
//! - Every load and every export call runs under `ScriptLimits`: an iteration limit per
//!   call, a recursion limit, and a wall-clock deadline checked at host calls, at job
//!   queues, and while a scope waits for a promise. The wasm door bounds its guests with
//!   `aris_host::Limits`; this door bounds its scripts here. Memory is not bounded on this
//!   door: the engine has no heap limit.

mod loader;
mod runtime;
mod value;

pub use loader::WORLD_PREFIX;
pub use runtime::{DEFAULT_DEADLINE, START_EXPORT, ScriptError, ScriptLimits, ScriptRuntime};
