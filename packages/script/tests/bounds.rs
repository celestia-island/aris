//! What the script door refuses and what it waits for: the budget, promises,
//! and what a failed load leaves behind.

use std::time::{Duration, Instant};

use aris_host::{Capabilities, HostDomState, Limits};
use aris_script::{DEFAULT_DEADLINE, ScriptError, ScriptLimits, ScriptRuntime};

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
/// limit instead of taking the host down with it (MUT:iteration-limit-not-applied).
#[test]
fn a_runaway_loop_stops_at_the_iteration_limit() {
    assert!(ScriptLimits::default().loop_iteration < u64::MAX);
    // A budget is always present, and it is the one the doc names in all three
    // of its numbers (MUT:default-limit-changed). A default of no deadline at
    // all, or of a minute, is not the budget this type promises.
    assert_eq!(
        ScriptLimits::default(),
        ScriptLimits {
            loop_iteration: 1_000_000,
            recursion: 512,
            deadline: DEFAULT_DEADLINE,
        }
    );
    assert_eq!(DEFAULT_DEADLINE, Duration::from_secs(5));
    // And the default constructor runs under it: a runtime built with `new`
    // is a runtime built with the default limits, not with limits of its own.
    let runtime = fresh_runtime();
    assert_eq!(runtime.limits(), ScriptLimits::default());
    let mut runtime = constrained(ScriptLimits {
        loop_iteration: 100_000,
        ..ScriptLimits::default()
    });
    assert_eq!(runtime.limits().loop_iteration, 100_000);
    // The script counts its own trips, so the guard sees the budget the engine
    // was handed and not merely that some bound exists: a limit wired in as a
    // constant would stop the loop far from a hundred thousand.
    runtime
        .load(
            r#"
export let trips = 0;
export function onStart() {
    try { for (;;) { trips++; } } catch (error) { trips = trips; }
}
"#,
            "loop.js",
        )
        .unwrap();
    let began = Instant::now();
    let error = runtime.start().unwrap_err();
    assert!(error.to_string().contains("iteration loops"), "{error}");
    let trips = runtime
        .export_value("trips")
        .unwrap()
        .unwrap()
        .as_number()
        .unwrap();
    assert!(
        (99_000.0..=101_000.0).contains(&trips),
        "the loop ran {trips} times under a budget of 100_000"
    );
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
    // The variant and its sentence: a load, like a call, can outlive the budget.
    assert_eq!(
        runtime.start().unwrap_err().to_string(),
        "script: the load or call outlived its deadline"
    );
    assert_eq!(
        text_of(&mut runtime, "refusal"),
        "the call outlived its deadline"
    );
}

/// A storm of microtasks is not a loop the engine can count: each job is
/// cheap and there is always another. The deadline ends it, and the runtime
/// is usable afterwards (MUT:job-queue-behind-deadline).
#[test]
fn a_microtask_storm_ends_at_the_deadline() {
    // The storm is queued by the call, so the load runs under the default
    // budget and only the call is tightened.
    let mut runtime = fresh_runtime();
    runtime
        .load(
            "export function onStart() { const spin = () => Promise.resolve().then(spin); spin(); }",
            "storm.js",
        )
        .unwrap();
    runtime.set_limits(ScriptLimits {
        deadline: Duration::from_millis(200),
        ..ScriptLimits::default()
    });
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
/// call's error, like a sync throw, and never a silent success (MUT:promise-returned-unsettled).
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
/// promise nothing can settle reaches the deadline and never hangs (MUT:wait-no-deadline).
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

    // Load under the default budget, then tighten it for the call alone: the
    // load is itself a job, and a hundred milliseconds does not cover it on a
    // loaded machine (comment-gate-ok: this says why the budget is set here,
    // not what the test proves; that claim is anchored on its doc above).
    let mut stuck = fresh_runtime();
    stuck
        .load(
            "export function onStart() { return new Promise(() => {}); }",
            "stuck.js",
        )
        .unwrap();
    stuck.set_limits(ScriptLimits {
        deadline: Duration::from_millis(100),
        ..ScriptLimits::default()
    });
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

/// A load that runs out of its budget leaves no entry module behind,
/// whatever the module evaluated before the deadline: the host is told the
/// load failed and must not be able to run it.
#[test]
fn a_load_that_runs_out_of_its_budget_leaves_no_entry() {
    let mut runtime = constrained(ScriptLimits {
        deadline: Duration::from_millis(50),
        ..ScriptLimits::default()
    });
    let error = runtime
        .load(
            "const spin = () => Promise.resolve().then(spin); spin();\nexport const ready = \"yes\";\nexport function onStart() {}",
            "storm-at-load.js",
        )
        .unwrap_err();
    assert!(matches!(error, ScriptError::Deadline), "{error}");
    assert!(matches!(
        runtime.start(),
        Err(ScriptError::MissingExport(_))
    ));
    assert!(runtime.export_value("ready").is_err());
}

/// A deadline too far ahead for the clock to represent is no deadline: it
/// never panics and never expires (MUT:default-limit-changed).
#[test]
fn a_deadline_too_far_ahead_never_expires() {
    let mut runtime = constrained(ScriptLimits {
        deadline: Duration::MAX,
        ..ScriptLimits::default()
    });
    runtime
        .load(
            "export function onStart() { return Promise.resolve(1); }",
            "far.js",
        )
        .unwrap();
    runtime.start().unwrap();
}

/// What a script gets back is the script's own value: an absent result and a
/// void call are `undefined`, never `null` (MUT:none-sent-as-null).
#[test]
fn an_absent_result_arrives_as_undefined() {
    let mut runtime = fresh_runtime();
    // The selector text below contains a hash, so the literal is an r## string:
    // an r# string would close at it.
    runtime
        .load(
            r##"
import { createElement, getBody } from "@celestia-island/tairitsu-world/document";
import { appendChild } from "@celestia-island/tairitsu-world/node";
import { setAttribute } from "@celestia-island/tairitsu-world/element";
import { querySelector } from "@celestia-island/tairitsu-world/parent-node";
import { getTextContent } from "@celestia-island/tairitsu-world/node";
export let findings = "";
export function onStart() {
    const body = getBody();
    const heading = createElement("h1", undefined);
    appendChild(body, heading);
    const voidResult = setAttribute(heading, "id", "title");
    const absent = querySelector(body, "#nowhere");
    // A handle the host does not know: the string option comes back absent (MUT:none-sent-as-null).
    const unknownText = getTextContent(999n);
    findings = [
        String(voidResult === undefined),
        String(absent === undefined),
        String(absent === null),
        String(unknownText === undefined),
        String(unknownText === null),
    ].join(" ");
}
"##,
            "absent.js",
        )
        .unwrap();
    runtime.start().unwrap();
    assert_eq!(
        text_of(&mut runtime, "findings"),
        "true true false true false"
    );
}

/// The recursion limit is the engine's, and it is set from the budget: a
/// call nested deeper than it argues with the engine, not with the host.
#[test]
fn a_recursion_deeper_than_the_budget_is_refused() {
    let mut runtime = constrained(ScriptLimits {
        recursion: 8,
        ..ScriptLimits::default()
    });
    assert_eq!(runtime.limits().recursion, 8);
    runtime
        .load(
            "export function onStart() { const down = (n) => (n === 0 ? 0 : 1 + down(n - 1)); return down(200); }",
            "deep.js",
        )
        .unwrap();
    let error = runtime.start().unwrap_err();
    assert!(
        error.to_string().contains("recursive"),
        "the depth was not refused by the engine: {error}"
    );
}

/// A budget tightened after the load reaches the engine at once: the very
/// next call runs under it.
#[test]
fn a_budget_tightened_after_the_load_takes_effect_on_the_next_call() {
    // The runtime is built with a budget the loop cannot reach, so the only
    // thing that can stop it is the one set_limits puts to the engine.
    let mut runtime = constrained(ScriptLimits {
        loop_iteration: u64::MAX / 2,
        ..ScriptLimits::default()
    });
    runtime
        .load(
            "export function onStart() { for (let i = 0; ; i++) {} }",
            "loop.js",
        )
        .unwrap();
    runtime.set_limits(ScriptLimits {
        loop_iteration: 1_000,
        ..ScriptLimits::default()
    });
    let error = runtime.start().unwrap_err();
    assert!(error.to_string().contains("iteration loops"), "{error}");
}

/// `null` and `undefined` are none, not the strings `"null"` and `"undefined"`:
/// the text node keeps what it had. They are the two branches of one
/// `if` in the codec, and this pins both.
#[test]
fn none_is_not_the_string_null_or_undefined() {
    let mut runtime = fresh_runtime();
    runtime
        .load(
            r##"
import { createElement, createTextNode, getBody } from "@celestia-island/tairitsu-world/document";
import { appendChild, setTextContent, getTextContent } from "@celestia-island/tairitsu-world/node";
export let kept = "";
export function onStart() {
    const heading = createElement("h1", undefined);
    const text = createTextNode("first");
    appendChild(getBody(), heading);
    appendChild(heading, text);
    // Each call writes nothing: the node keeps its text through both.
    setTextContent(text, null);
    const afterNull = getTextContent(heading);
    setTextContent(text, undefined);
    const afterUndefined = getTextContent(heading);
    kept = [afterNull, afterUndefined].join(" ");
}
"##,
            "none-not-strings.js",
        )
        .unwrap();
    runtime.start().unwrap();
    assert_eq!(text_of(&mut runtime, "kept"), "first first");
}
