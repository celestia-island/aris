//! The script door, end to end: a JS module imports the world's interfaces,
//! builds a document, and the document paints.

use aris_host::{
    Capabilities, HostDomState, Limits,
    host::{LifecycleState, render_to_frame},
};
use aris_render::RenderConfig;
use aris_script::{START_EXPORT, ScriptError, ScriptRuntime, WORLD_PREFIX};
use std::io::Read;
use std::process::Stdio;
use std::time::{Duration, Instant};

/// The component under test: it moves the host machine to `Running` itself and
/// builds on `onStart`, importing only world interfaces.
///
/// The box is what makes the pixel assertion mean something: this host gives
/// its document no fonts (`HostDom::new` takes the default document config, and
/// `aris-host` builds blitz-dom without `system-fonts`), so glyphs do not paint
/// yet: a gap tracked with the stylesheet slice. Boxes paint, so a
/// document that differs from the empty seed proves the paint path ran over
/// the tree the script built.
const COMPONENT: &str = r#"
import { createElement, createTextNode, getBody } from "@celestia-island/tairitsu-world/document";
import { appendChild } from "@celestia-island/tairitsu-world/node";
import { setAttribute } from "@celestia-island/tairitsu-world/element";
import { setProperty } from "@celestia-island/tairitsu-world/css-style-declaration";
import { start } from "@celestia-island/tairitsu-world/lifecycle";

export function onStart() {
    start();
    const heading = createElement("h1", undefined);
    const text = createTextNode("hello from script");
    const box = createElement("div", undefined);
    const body = getBody();
    appendChild(body, box);
    appendChild(body, heading);
    appendChild(heading, text);
    setAttribute(heading, "id", "title");
    setProperty(box, "width", "32px", undefined);
    setProperty(box, "height", "32px", undefined);
    setProperty(box, "background-color", "rgb(0, 0, 0)", undefined);
}
"#;

fn config() -> RenderConfig {
    RenderConfig {
        width: 64,
        height: 64,
        scale: 1.0,
    }
}

fn fresh_runtime() -> ScriptRuntime {
    ScriptRuntime::new(HostDomState::with_limits(
        64,
        64,
        Capabilities::core_only(),
        Limits::default(),
    ))
    .unwrap()
}

fn paints(runtime: &mut ScriptRuntime) -> Vec<u8> {
    let mut state = runtime.state_mut();
    render_to_frame(&mut state.dom, &config()).unwrap().rgba
}

fn text_of(runtime: &mut ScriptRuntime, name: &str) -> String {
    let value = runtime.export_value(name).unwrap().unwrap();
    value.as_string().unwrap().to_std_string_escaped()
}

/// The acceptance: a module that imports only world interfaces builds the
/// same tree, node for node, as the host methods behind those interfaces.
#[test]
fn a_script_component_builds_the_tree_the_host_methods_build() {
    let mut component = fresh_runtime();
    component.load(COMPONENT, "component.js").unwrap();

    // Loading runs the module, not the component: nothing is built until the
    // host calls `onStart`, exactly as `lifecycle.start` works on the wasm door.
    assert_eq!(paints(&mut component), paints(&mut fresh_runtime()));
    assert_eq!(component.state().lifecycle, LifecycleState::Idle);

    component.start().unwrap();
    assert_eq!(component.state().lifecycle, LifecycleState::Running);

    let mut oracle = fresh_runtime();
    let (heading, box_node, nodes, handles, next_handle) = {
        let mut state = oracle.state_mut();
        let heading = state.dom.create_element("h1");
        let text = state.dom.create_text_node("hello from script");
        let box_node = state.dom.create_element("div");
        let body = state.dom.body.unwrap();
        state.dom.append_child(body, box_node);
        state.dom.append_child(body, heading);
        state.dom.append_child(heading, text);
        state.dom.set_attribute(heading, "id", "title");
        state.dom.set_style_property(box_node, "width", "32px");
        state.dom.set_style_property(box_node, "height", "32px");
        state
            .dom
            .set_style_property(box_node, "background-color", "rgb(0, 0, 0)");
        (
            heading,
            box_node,
            state.dom.node_count(),
            state.dom.handles.len(),
            state.dom.next_handle,
        )
    };

    let state = component.state_mut();
    // The script door handed out the handles the host methods hand out…
    assert_eq!(state.dom.find_by_id("title"), Some(heading));
    assert_eq!(state.dom.find_by_tag("div"), Some(box_node));
    assert_eq!(
        state.dom.text_content(heading).as_deref(),
        Some("hello from script")
    );
    assert_eq!(state.dom.node_count(), nodes);
    assert_eq!(state.dom.handles.len(), handles);
    assert_eq!(state.dom.next_handle, next_handle);
    drop(state);

    // …and the tree it built paints what the same tree paints when the host
    // methods build it directly.
    let painted = paints(&mut component);
    assert_eq!(painted, paints(&mut oracle));
    assert_ne!(painted, paints(&mut fresh_runtime()));
}

/// `onStart` is the export the host calls; a module without it is not a
/// component, exactly as a wasm component must export `lifecycle.start`.
#[test]
fn a_module_without_on_start_is_not_a_component() {
    let mut runtime = fresh_runtime();
    runtime
        .load("export const answer = 42;", "no-lifecycle.js")
        .unwrap();
    let error = runtime.start().unwrap_err();
    assert_eq!(
        error.to_string(),
        format!("script: the entry module does not export `{START_EXPORT}`")
    );
    assert_eq!(
        runtime.export_value("answer").unwrap().unwrap().as_number(),
        Some(42.0)
    );
    assert!(runtime.call_export("missing", &[]).unwrap().is_none());
}

#[test]
fn nothing_is_exported_before_a_module_is_loaded() {
    let mut runtime = fresh_runtime();
    assert!(matches!(
        runtime.call_export(START_EXPORT, &[]),
        Err(ScriptError::MissingExport(_))
    ));
}

/// An export that is there but is not a function is refused in its own words:
/// the module did export it, and saying it did not would be false.
#[test]
fn a_non_function_start_export_is_refused_as_such() {
    let mut runtime = fresh_runtime();
    runtime
        .load("export const onStart = 42;", "number.js")
        .unwrap();
    let error = runtime.start().unwrap_err();
    assert_eq!(
        error.to_string(),
        "script: the entry module's `onStart` is not a function"
    );
}

/// A boolean argument crosses as one, both ways: the script's `true` and `false` are the
/// host's, read back off the listeners they registered; and anything else is
/// refused by name, leaving no listener behind. It is the one declared parameter
/// of that type, and neither arm of the codec had a test for ten rounds.
#[test]
fn a_boolean_argument_crosses_as_itself() {
    let mut runtime = fresh_runtime();
    runtime
        .load(
            r##"
import { createElement, getBody } from "@celestia-island/tairitsu-world/document";
import { appendChild } from "@celestia-island/tairitsu-world/node";
import { addEventListener } from "@celestia-island/tairitsu-world/event-target";
export let refusals = "";
export function onStart() {
    const heading = createElement("h1", undefined);
    appendChild(getBody(), heading);
    addEventListener(heading, "click", false);
    addEventListener(heading, "click", true);
    const lines = [];
    for (const bad of [undefined, null, "true", 1n]) {
        try {
            addEventListener(heading, "click", bad);
            lines.push("accepted");
        } catch (error) {
            lines.push(error.message);
        }
    }
    refusals = lines.join("\n");
}
"##,
            "boolean.js",
        )
        .unwrap();
    runtime.start().unwrap();
    let mut ids: Vec<u64> = runtime
        .state()
        .listeners
        .values()
        .map(|listener| listener.id)
        .collect();
    ids.sort();
    assert_eq!(
        ids,
        vec![1, 2],
        "one listener per accepted call, and none per refused one"
    );
    {
        let state = runtime.state();
        assert!(!state.listeners[&1].capture, "false arrived as false");
        assert!(state.listeners[&2].capture, "true arrived as true");
    }
    assert_eq!(
        text_of(&mut runtime, "refusals"),
        "expected a boolean, got undefined\n\
         expected a boolean, got undefined\n\
         expected a boolean, got \"true\"\n\
         expected a boolean, got 1n"
    );
}

/// The environment is server-style: the ECMAScript built-ins and `console`.
#[test]
fn the_environment_has_no_browser_globals() {
    let mut runtime = fresh_runtime();
    runtime
        .load(
            r#"export const globals = [typeof window, typeof document, typeof self,
               typeof setTimeout, typeof requestAnimationFrame, typeof fetch,
               typeof console, typeof console.log, typeof console.info,
               typeof console.warn, typeof console.error].join(" ");
export const logged = ["log", "info", "warn", "error"].map((level) => {
    try {
        console[level]("probe", 1n, null);
        return "ok";
    } catch (error) {
        return "threw";
    }
}).join(" ");"#,
            "globals.js",
        )
        .unwrap();
    assert_eq!(
        text_of(&mut runtime, "globals"),
        "undefined undefined undefined undefined undefined undefined object \
         function function function function"
    );
    // …and each level writes a line instead of throwing.
    assert_eq!(text_of(&mut runtime, "logged"), "ok ok ok ok");
}

/// Only world interfaces resolve, and only the interfaces the host declares.
#[test]
fn imports_resolve_only_to_declared_world_interfaces() {
    let cases: [(&str, &str); 3] = [
        (
            r#"import { readFileSync } from "node:fs";"#,
            "only `@celestia-island/tairitsu-world/<interface>` imports resolve here, not `node:fs`",
        ),
        (
            r#"import { innerWidth } from "@celestia-island/tairitsu-world/window";"#,
            "this host declares no function of the `window` interface",
        ),
        (
            r#"import { noSuchOperation } from "@celestia-island/tairitsu-world/document";"#,
            "noSuchOperation",
        ),
    ];
    for (source, expected) in cases {
        let mut runtime = fresh_runtime();
        let error = runtime.load(source, "importer.js").unwrap_err();
        assert!(
            error.to_string().contains(expected),
            "{source:?} failed with {error}, not with {expected:?}"
        );
        // A refused load leaves the document as it was.
        assert_eq!(paints(&mut runtime), paints(&mut fresh_runtime()));
    }
}

/// Arguments are read strictly: a number is not a handle, a missing argument
/// is a wrong count. A wrong count names the function; the other refusals name
/// what was expected and what arrived.
#[test]
fn refused_arguments_are_thrown_by_name() {
    let mut runtime = fresh_runtime();
    runtime
        .load(
            r#"
import { createElement } from "@celestia-island/tairitsu-world/document";
import { setAttribute } from "@celestia-island/tairitsu-world/element";
export let refusals = "";
export function onStart() {
    const lines = [];
    for (const attempt of [
        () => setAttribute(5, "id", "x"),
        () => createElement("h1"),
        () => createElement("h1", undefined, "extra"),
        () => createElement("h1", 1n),
        () => setAttribute(-1n, "id", "x"),
    ]) {
        try {
            attempt();
            lines.push("accepted");
        } catch (error) {
            lines.push(error.message);
        }
    }
    refusals = lines.join("\n");
}
"#,
            "refusals.js",
        )
        .unwrap();
    runtime.start().unwrap();
    assert_eq!(
        text_of(&mut runtime, "refusals"),
        "expected a bigint handle, a string, a boolean or undefined, got 5\n\
         document.create-element takes 2 argument(s), got 1\n\
         document.create-element takes 2 argument(s), got 3\n\
         expected a string, got 1n\n\
         handle out of range: -1"
    );
}

/// One specifier is one module: a static import and a dynamic one see the
/// same function objects, so the loader is not re-parsing per referrer.
#[test]
fn one_specifier_is_one_module() {
    let mut runtime = fresh_runtime();
    runtime
        .load(
            r#"
import { createElement as staticCreateElement } from "@celestia-island/tairitsu-world/document";
export let verdict = "unset";
export function onStart() {
    import("@celestia-island/tairitsu-world/document").then((again) => {
        verdict = String(staticCreateElement === again.createElement);
    });
}
"#,
            "identity.js",
        )
        .unwrap();
    runtime.start().unwrap();
    assert_eq!(text_of(&mut runtime, "verdict"), "true");
}

/// The prefix the loader accepts is the one this crate exports.
#[test]
fn the_world_prefix_is_the_import_root() {
    assert_eq!(WORLD_PREFIX, "@celestia-island/tairitsu-world/");
}

/// `onStart` is the export the host calls, and the component moves the host
/// machine to `Running` itself by calling the declared `start`: a component that
/// never calls it leaves the machine `Idle`, and a second call is refused with the
/// machine's own words — as on the wasm door (MUT:lifecycle-start-never-moves, MUT:start-ok-without-on-start).
#[test]
fn the_component_moves_the_machine_to_running_itself() {
    let mut runtime = fresh_runtime();
    runtime
        .load(
            r#"
import { start } from "@celestia-island/tairitsu-world/lifecycle";
export let refusal = "none";
export function onStart() {
    start();
    try {
        start();
    } catch (error) {
        refusal = error.message;
    }
}
"#,
            "twice.js",
        )
        .unwrap();
    assert_eq!(runtime.state().lifecycle, LifecycleState::Idle);
    runtime.start().unwrap();
    assert_eq!(runtime.state().lifecycle, LifecycleState::Running);
    assert_eq!(
        text_of(&mut runtime, "refusal"),
        "cannot move from Running to Running; the lifecycle has no such edge"
    );

    let mut idle = fresh_runtime();
    idle.load("export function onStart() {}", "idle.js")
        .unwrap();
    idle.start().unwrap();
    assert_eq!(idle.state().lifecycle, LifecycleState::Idle);
}

/// The switch that lets a component's console reach the host's stderr only
/// works one way: unset writes nothing, set writes the line. Seeing stderr
/// takes another process, so the test runs itself.
#[test]
fn the_console_switch_is_what_lets_a_line_out() {
    const PROBE: &str = "ARIS_SCRIPT_CONSOLE_PROBE";
    if std::env::var_os(PROBE).is_some() {
        let mut runtime = fresh_runtime();
        runtime
            .load(
                "export function onStart() { console.log(\"probe line\"); console.warn(\"warn line\"); }",
                "probe.js",
            )
            .unwrap();
        runtime.start().unwrap();
        return;
    }
    let exe = std::env::current_exe().unwrap();
    for (setting, written) in [(None, false), (Some("1"), true)] {
        let mut command = std::process::Command::new(&exe);
        command
            .arg("the_console_switch_is_what_lets_a_line_out")
            .arg("--exact")
            .arg("--nocapture")
            .env(PROBE, "1")
            .env_remove("ARIS_SCRIPT_CONSOLE");
        if let Some(value) = setting {
            command.env("ARIS_SCRIPT_CONSOLE", value);
        }
        // The child runs a script under the default budget. A child that hangs
        // is the regression this test exists for, so it is not waited on for
        // ever: two minutes is well past that budget and far past a startup.
        let mut child = command
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut pipe = child.stderr.take().unwrap();
        let reader = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = pipe.read_to_string(&mut text);
            text
        });
        let give_up = Instant::now() + Duration::from_secs(120);
        let status = loop {
            match child.try_wait().unwrap() {
                Some(status) => break status,
                None if Instant::now() < give_up => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                None => {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("the probe child did not finish within 120 s with {setting:?}");
                }
            }
        };
        let stderr = reader.join().unwrap();
        assert!(
            status.success(),
            "the probe child failed with {setting:?}; its stderr was:\n{stderr}"
        );
        let found = stderr
            .lines()
            .any(|line| line.contains("[script log]") && line.contains("probe line"));
        let warned = stderr
            .lines()
            .any(|line| line.contains("[script warning]") && line.contains("warn line"));
        assert_eq!(found, written, "with {setting:?} the stderr was:\n{stderr}");
        assert_eq!(
            warned, written,
            "with {setting:?} the stderr was:\n{stderr}"
        );
    }
}

/// `call_export`'s half of the same rule: a name that is exported but is not a
/// function is `Ok(None)`, while `export_value` still hands the value back.
#[test]
fn call_export_answers_none_for_an_export_that_is_not_a_function() {
    let mut runtime = fresh_runtime();
    runtime
        .load("export const other = 42;", "other.js")
        .unwrap();
    assert!(runtime.call_export("other", &[]).unwrap().is_none());
    assert!(runtime.call_export("absent", &[]).unwrap().is_none());
    // The value is still there to read: none of this is a missing name.
    let value = runtime.export_value("other").unwrap().unwrap();
    assert_eq!(value.as_number(), Some(42.0));
}

/// A name the module exports with the value `undefined` is exported: it is not
/// callable, and it is not missing either.
#[test]
fn an_undefined_start_export_is_still_an_export() {
    let mut runtime = fresh_runtime();
    runtime
        .load("export const onStart = undefined;", "undef.js")
        .unwrap();
    let error = runtime.start().unwrap_err();
    assert_eq!(
        error.to_string(),
        "script: the entry module's `onStart` is not a function"
    );
    // And a name it does not export is still missing (MUT:on-start-as-number).
    let mut absent = fresh_runtime();
    absent.load("export const other = 1;", "absent.js").unwrap();
    assert!(matches!(absent.start(), Err(ScriptError::MissingExport(_))));
}
