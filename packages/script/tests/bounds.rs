//! What the script door refuses and what it waits for: the budget, promises,
//! and what a failed load leaves behind.

use std::time::{Duration, Instant};

use aris_host::{Capabilities, HostDomState, Limits};
use aris_script::{ScriptError, ScriptLimits, ScriptRuntime};

fn state() -> HostDomState {
    HostDomState::with_limits(64, 64, Capabilities::core_only(), Limits::default())
}

fn fresh_runtime() -> ScriptRuntime {
    ScriptRuntime::new(state()).unwrap()
}

fn constrained(limits: ScriptLimits) -> ScriptRuntime {
    ScriptRuntime::with_limits(state(), limits).unwrap()
}

fn text_of(runtime: &mut ScriptRuntime, name: &str) -> String {
    let value = runtime.export_value(name).unwrap().unwrap();
    value.as_string().unwrap().to_std_string_escaped()
}

/// A budget is always present, and a runaway loop stops at the iteration
/// limit instead of taking the host down with it.
#[test]
fn a_runaway_loop_stops_at_the_iteration_limit() {
    assert!(ScriptLimits::default().loop_iteration < u64::MAX);
    let mut runtime = constrained(ScriptLimits {
        loop_iteration: 100_000,
        ..ScriptLimits::default()
    });
    assert_eq!(runtime.limits().loop_iteration, 100_000);
    runtime
        .load("export function onStart() { while (true) {} }", "loop.js")
        .unwrap();
    let began = Instant::now();
    let error = runtime.start().unwrap_err();
    assert!(error.to_string().contains("iteration loops"), "{error}");
    assert!(
        began.elapsed() < Duration::from_secs(60),
        "the loop ran for {:?}",
        began.elapsed()
    );
}

/// A host function called after the deadline refuses, and the scope reports
/// the deadline whatever the script did with the refusal.
#[test]
fn a_host_call_after_the_deadline_is_refused() {
    let mut runtime = fresh_runtime();
    runtime
        .load(
            r#"
import { getBody } from "@celestia-island/tairitsu-world/document";
export let refusal = "none";
export function onStart() {
    for (let i = 0; i < 300000; i++) {}
    try {
        getBody();
        refusal = "accepted";
    } catch (error) {
        refusal = error.message;
    }
}
"#,
            "late.js",
        )
        .unwrap();
    // Tighten the budget after the load: loading imports is itself a job.
    runtime.set_limits(ScriptLimits {
        loop_iteration: 10_000_000,
        deadline: Duration::from_millis(1),
        ..ScriptLimits::default()
    });
    assert!(matches!(runtime.start(), Err(ScriptError::Deadline)));
    assert_eq!(
        text_of(&mut runtime, "refusal"),
        "the call outlived its deadline"
    );
}

/// A storm of microtasks is not a loop the engine can count: each job is
/// cheap and there is always another. The deadline ends it, and the runtime
/// is usable afterwards.
#[test]
fn a_microtask_storm_ends_at_the_deadline() {
    let mut runtime = constrained(ScriptLimits {
        deadline: Duration::from_millis(200),
        ..ScriptLimits::default()
    });
    runtime
        .load(
            "export function onStart() { const spin = () => Promise.resolve().then(spin); spin(); }",
            "storm.js",
        )
        .unwrap();
    let began = Instant::now();
    assert!(matches!(runtime.start(), Err(ScriptError::Deadline)));
    assert!(
        began.elapsed() < Duration::from_secs(60),
        "the storm ran for {:?}",
        began.elapsed()
    );
    assert!(runtime.call_export("missing", &[]).unwrap().is_none());
}

/// An export that returned a promise has not finished: its rejection is the
/// call's error, like a sync throw, and never a silent success.
#[test]
fn an_async_export_reports_its_rejection() {
    let mut runtime = fresh_runtime();
    runtime
        .load(
            r#"
export async function onStart() {
    await Promise.resolve();
    throw new Error("async boom");
}
"#,
            "async-rejects.js",
        )
        .unwrap();
    let error = runtime.start().unwrap_err();
    assert!(error.to_string().contains("async boom"), "{error}");
}

/// What an export awaits runs inside the call, up to the deadline: a
/// promise nothing can settle reaches the deadline and never hangs.
#[test]
fn an_awaiting_export_finishes_or_reaches_the_deadline() {
    let mut runtime = fresh_runtime();
    runtime
        .load(
            r#"
export let reached = "unset";
export function onStart() {
    return Promise.resolve(1).then((value) => { reached = String(value + 1); });
}
"#,
            "awaits.js",
        )
        .unwrap();
    runtime.start().unwrap();
    assert_eq!(text_of(&mut runtime, "reached"), "2");

    let mut stuck = constrained(ScriptLimits {
        deadline: Duration::from_millis(100),
        ..ScriptLimits::default()
    });
    stuck
        .load(
            "export function onStart() { return new Promise(() => {}); }",
            "stuck.js",
        )
        .unwrap();
    let began = Instant::now();
    assert!(matches!(stuck.start(), Err(ScriptError::Deadline)));
    assert!(
        began.elapsed() < Duration::from_secs(60),
        "the wait lasted {:?}",
        began.elapsed()
    );
}

/// Top-level await is the same wait: it finishes inside the load.
#[test]
fn a_top_level_await_finishes_inside_the_load() {
    let mut runtime = fresh_runtime();
    runtime
        .load(
            "const answer = await Promise.resolve(41);\nexport const doubled = String(answer + 1);",
            "tla.js",
        )
        .unwrap();
    assert_eq!(text_of(&mut runtime, "doubled"), "42");
}

/// A failed load leaves no entry module behind: nothing of the component
/// loaded before it runs afterwards.
#[test]
fn a_failed_load_leaves_no_entry_module_behind() {
    let mut runtime = fresh_runtime();
    runtime
        .load(
            r#"
import { createElement, getBody } from "@celestia-island/tairitsu-world/document";
import { appendChild } from "@celestia-island/tairitsu-world/node";
export function onStart() {
    appendChild(getBody(), createElement("p", undefined));
}
"#,
            "first.js",
        )
        .unwrap();
    let nodes = runtime.state().dom.node_count();
    let error = runtime
        .load(
            r#"import { nope } from "@celestia-island/tairitsu-world/document";"#,
            "broken.js",
        )
        .unwrap_err();
    assert!(error.to_string().contains("nope"), "{error}");
    assert!(matches!(
        runtime.start(),
        Err(ScriptError::MissingExport(_))
    ));
    assert!(runtime.export_value("anything").is_err());
    assert_eq!(runtime.state().dom.node_count(), nodes);
}

/// `none` is `undefined` or `null`, and a bare value is a present `option`.
#[test]
fn an_option_reads_undefined_null_and_a_bare_value() {
    let mut runtime = fresh_runtime();
    runtime
        .load(
            r#"
import { createElement, getBody } from "@celestia-island/tairitsu-world/document";
import { appendChild } from "@celestia-island/tairitsu-world/node";
export function onStart() {
    const body = getBody();
    appendChild(body, createElement("p", null));
    appendChild(body, createElement("section", "some options"));
    appendChild(body, createElement("article", undefined));
}
"#,
            "options.js",
        )
        .unwrap();
    runtime.start().unwrap();
    let state = runtime.state();
    for tag in ["p", "section", "article"] {
        assert!(state.dom.find_by_tag(tag).is_some(), "no {tag} element");
    }
}
