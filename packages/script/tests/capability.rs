//! S1: the capability gate, at resolution.
//!
//! The wasm door withholds an unregistered interface and the component fails
//! instantiation (unknown import). The script door fails at the same moment in
//! its own lifecycle: when the import is resolved, before the guest code runs.
//! These tests pin both arms of that one rule, and then that the storage the
//! gate admits is the storage the wasm door serves.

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

fn runtime_with_storage() -> ScriptRuntime {
    let mut capabilities = Capabilities::core_only();
    capabilities.storage = true;
    runtime_with(capabilities)
}

/// The node count of a fresh document, so a test can prove nothing ran.
fn nodes_in_a_fresh_document() -> usize {
    runtime_with(Capabilities::core_only())
        .state()
        .dom
        .node_count()
}

/// Read the string export `name` of the loaded module.
fn text_of(runtime: &mut ScriptRuntime, name: &str) -> String {
    let value = runtime.export_value(name).unwrap().unwrap();
    value.as_string().unwrap().to_std_string_escaped()
}

/// A module that does one visible thing at its top level and then reaches for
/// the persistent area. The DOM work is at the top level on purpose: `load`
/// evaluates the top level, so a gate that let the module run and refused only
/// the call would leave the node behind, and the node count would show it.
const STORAGE_COMPONENT: &str = r##"
import { createElement, getBody } from "@celestia-island/tairitsu-world/document";
import { appendChild } from "@celestia-island/tairitsu-world/node";
import { setAttribute } from "@celestia-island/tairitsu-world/element";
import { getLength } from "@celestia-island/tairitsu-world/storage";

const body = getBody();
const box = createElement("div", undefined);
appendChild(body, box);
setAttribute(box, "id", "touched");

export function onStart() {
  // Reaching the gated interface at all is what the gate is about.
  getLength(1n);
}
"##;

/// The negative arm: no storage declaration, so the import never resolves (MUT:resolution-gate-dropped).
///
/// Two things must hold at once: the load reports the refusal, and the node
/// the module creates at its top level is not there, because the module was
/// never evaluated (MUT:resolution-gate-dropped). The node count is checked
/// before the error, so a gate that let the top level run and refused only the
/// call is caught by it and not hidden by the error assertion.
#[test]
fn an_undeclared_capability_fails_the_import_before_any_dom_work() {
    let mut runtime = runtime_with(Capabilities::core_only());
    let outcome = runtime.load(STORAGE_COMPONENT, "storage.js");
    assert_eq!(
        runtime.state().dom.node_count(),
        nodes_in_a_fresh_document(),
        "a module whose import failed must not have touched the tree"
    );
    let error = outcome.expect_err("the import must not resolve without the capability");
    let message = error.to_string();
    assert!(
        message.contains("storage"),
        "the refusal must name the interface the app did not declare: {message}"
    );
}

/// The positive arm: the same module resolves once the capability is declared.
/// Without it the negative arm would pass on a gate that refuses everything.
#[test]
fn a_declared_capability_lets_the_same_import_resolve() {
    let mut runtime = runtime_with_storage();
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

/// The storage the gate admits is the storage the wasm door serves: the same
/// area, the same handle, the same operations. A write through the script door
/// is what a read through it finds, and the window-local-storage getter hands
/// out a handle the storage operations accept (MUT:storage-body-broken).
#[test]
fn the_admitted_storage_is_the_one_the_wasm_door_serves() {
    let mut runtime = runtime_with_storage();
    runtime
        .load(
            r##"import { getLength, getItem, setItem, key } from "@celestia-island/tairitsu-world/storage";
import { getLocalStorage } from "@celestia-island/tairitsu-world/window-local-storage";
export function onStart() {
  const handle = getLocalStorage(0n);
  setItem(handle, "k", "v");
  findings = [
    String(getLength(handle) === 1n),
    String(getItem(handle, "k") === "v"),
    String(key(handle, 0n) === "k"),
  ].join(" ");
}
export let findings = "";"##,
            "roundtrip.js",
        )
        .expect("storage and window-local-storage resolve when declared");
    runtime.start().expect("onStart runs");
    assert_eq!(text_of(&mut runtime, "findings"), "true true true");
}

/// A handle the host never minted is refused by name on the script door too,
/// and the refusal reaches the area not at all (MUT:storage-body-broken).
#[test]
fn an_unknown_storage_handle_is_refused_on_the_script_door() {
    let mut runtime = runtime_with_storage();
    runtime
        .load(
            r##"import { setItem, getLength } from "@celestia-island/tairitsu-world/storage";
export function onStart() {
  let refusal = "accepted";
  try {
    setItem(999n, "k", "v");
  } catch (error) {
    refusal = error.message;
  }
  findings = refusal;
}
export let findings = "";"##,
            "bad-handle.js",
        )
        .expect("the import resolves");
    runtime.start().unwrap();
    let message = text_of(&mut runtime, "findings");
    assert!(
        message.contains("unknown storage handle"),
        "a handle the host did not mint must be refused by name: {message}"
    );
}

/// Every one of the six storage operations refuses a handle the host did not
/// mint, and refuses it by name. The guard is per operation, so a test that
/// exercised one of them would leave the other five free to answer from
/// another host's area (MUT:storage-body-broken).
#[test]
fn every_storage_operation_refuses_a_foreign_handle() {
    let mut runtime = runtime_with_storage();
    runtime
        .load(
            r##"import { getLength, key, getItem, setItem, removeItem, clear } from "@celestia-island/tairitsu-world/storage";
export function onStart() {
  const refusals = [];
  for (const call of [
    () => getLength(999n),
    () => key(999n, 0n),
    () => getItem(999n, "k"),
    () => setItem(999n, "k", "v"),
    () => removeItem(999n, "k"),
    () => clear(999n),
  ]) {
    try {
      call();
      refusals.push("accepted");
    } catch (error) {
      refusals.push(error.message);
    }
  }
  findings = refusals.join(" | ");
}
export let findings = "";"##,
            "foreign.js",
        )
        .expect("the import resolves");
    runtime.start().unwrap();
    let refused = text_of(&mut runtime, "findings");
    let count = refused.matches("unknown storage handle").count();
    assert_eq!(
        count, 6,
        "all six operations must refuse a foreign handle by name: {refused}"
    );
}

/// `remove-item` and `clear` reach the same area: a key written through the
/// script door is gone after a removal, and everything is gone after a clear
/// (MUT:storage-body-broken).
#[test]
fn removal_and_clear_reach_the_area() {
    let mut runtime = runtime_with_storage();
    runtime
        .load(
            r##"import { getLength, getItem, setItem, removeItem, clear } from "@celestia-island/tairitsu-world/storage";
import { getLocalStorage } from "@celestia-island/tairitsu-world/window-local-storage";
export function onStart() {
  const handle = getLocalStorage(0n);
  setItem(handle, "a", "1");
  setItem(handle, "b", "2");
  const afterTwo = getLength(handle);
  removeItem(handle, "a");
  const goneAfterRemove = getItem(handle, "a") === undefined;
  const afterRemove = getLength(handle);
  clear(handle);
  const afterClear = getLength(handle);
  findings = [
    String(afterTwo === 2n),
    String(goneAfterRemove),
    String(afterRemove === 1n),
    String(afterClear === 0n),
  ].join(" ");
}
export let findings = "";"##,
            "removal.js",
        )
        .expect("the import resolves");
    runtime.start().unwrap();
    assert_eq!(text_of(&mut runtime, "findings"), "true true true true");
}

/// The gate runs before the cache: a refused specifier is never cached, so a
/// second import of it is refused again rather than served from a module the
/// first refusal should have kept out (MUT:resolution-gate-dropped).
#[test]
fn a_refused_import_is_refused_again_on_the_second_load() {
    let mut runtime = runtime_with(Capabilities::core_only());
    for _ in 0..2 {
        let error = runtime
            .load(STORAGE_COMPONENT, "twice.js")
            .expect_err("the import must be refused every time");
        assert!(error.to_string().contains("serves no"), "{error}");
    }
}

/// The window-local-storage getter is gated by the same capability as the
/// storage operations: with neither declared, importing it is refused
/// (MUT:resolution-gate-dropped).
#[test]
fn window_local_storage_is_gated_by_the_storage_capability() {
    let mut runtime = runtime_with(Capabilities::core_only());
    let error = runtime
        .load(
            r##"import { getLocalStorage } from "@celestia-island/tairitsu-world/window-local-storage"; export const kept = getLocalStorage;"##,
            "wls.js",
        )
        .expect_err("window-local-storage needs the storage capability");
    assert!(
        error.to_string().contains("window-local-storage"),
        "{error}"
    );
}
