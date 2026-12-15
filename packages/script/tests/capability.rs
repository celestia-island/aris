//! S1: the capability gate, at resolution.
//!
//! The wasm door withholds an unregistered interface and the component fails
//! instantiation (unknown import). The script door fails at the same moment in
//! its own lifecycle: when the import is resolved, before the guest code runs.
//! These tests pin both arms of that one rule.

use aris_host::{Capabilities, HostDomState, Limits};
use aris_script::ScriptRuntime;

fn runtime_with(capabilities: Capabilities) -> ScriptRuntime {
    ScriptRuntime::new(HostDomState::with_limits(
        64,
        64,
        capabilities,
        Limits::default(),
    ))
    .unwrap()
}

/// The node count of a fresh document, so a test can prove nothing ran.
fn nodes_in_a_fresh_document() -> usize {
    HostDomState::with_limits(64, 64, Capabilities::core_only(), Limits::default())
        .dom
        .node_count()
}

/// A module that reaches for the persistent area, and does one visible thing
/// first so a failed load can be told from a module that ran and was refused.
const STORAGE_COMPONENT: &str = r##"
import { createElement, getBody } from "@celestia-island/tairitsu-world/document";
import { appendChild } from "@celestia-island/tairitsu-world/node";
import { setAttribute } from "@celestia-island/tairitsu-world/element";
import { getLength } from "@celestia-island/tairitsu-world/storage";

export function onStart() {
  const body = getBody();
  const box = createElement("div", undefined);
  appendChild(body, box);
  setAttribute(box, "id", "touched");
  getLength(1n);
}
"##;

/// The negative arm: no storage declaration, so the import never resolves (MUT:resolution-gate-dropped).
///
/// Two things must hold at once: the load reports the refusal, and the DOM
/// shows no work, because the module was never evaluated (MUT:resolution-gate-dropped). A gate that refused
/// only at call time would leave the tree half-built.
#[test]
fn an_undeclared_capability_fails_the_import_before_any_dom_work() {
    let mut runtime = runtime_with(Capabilities::core_only());
    let error = runtime
        .load(STORAGE_COMPONENT, "storage.js")
        .expect_err("the import must not resolve without the capability");
    let message = error.to_string();
    assert!(
        message.contains("storage"),
        "the refusal must name the interface the app did not declare: {message}"
    );
    assert_eq!(
        runtime.state().dom.node_count(),
        nodes_in_a_fresh_document(),
        "a module whose import failed must not have touched the tree"
    );
}

/// The positive arm: the same module resolves once the capability is declared.
/// Without it the negative arm would pass on a gate that refuses everything.
#[test]
fn a_declared_capability_lets_the_same_import_resolve() {
    let mut capabilities = Capabilities::core_only();
    capabilities.storage = true;
    let mut runtime = runtime_with(capabilities);
    runtime
        .load(STORAGE_COMPONENT, "storage.js")
        .expect("the import must resolve when the capability is declared");
}

/// The gate reads the interface, not the call: importing without calling is
/// refused just the same.
#[test]
fn importing_without_calling_is_refused_the_same_way() {
    let mut runtime = runtime_with(Capabilities::core_only());
    let error = runtime
        .load(
            r##"import { getLength } from "@celestia-island/tairitsu-world/storage"; export const kept = getLength;"##,
            "unused.js",
        )
        .expect_err("an unused import of a gated interface must still be refused");
    assert!(error.to_string().contains("storage"), "{error}");
}

/// The core interfaces need no capability: they resolve under the empty set,
/// which is what makes the gate above a gate and not a blanket refusal.
#[test]
fn the_core_interfaces_need_no_capability() {
    let mut runtime = runtime_with(Capabilities::core_only());
    runtime
        .load(
            r##"import { createElement } from "@celestia-island/tairitsu-world/document"; export function onStart() { createElement("div", undefined); }"##,
            "core.js",
        )
        .expect("a core interface must resolve without any capability");
}
