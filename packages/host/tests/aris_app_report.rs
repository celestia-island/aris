//! The `aris_app` binary is the one place the applied bounds are printed
//! for a human, so what it prints is checked by running it: an app dir
//! holding the repository's website fixture, and the two lines read back
//! and compared whole. Every claim below names its row in the mutation
//! table (`MUT:print-lines-off`, `MUT:print-wrong`, `MUT:print-defaults`).

use std::path::{Path, PathBuf};
use std::process::Command;

/// A throwaway app dir (manifest plus the fixture as `x.wasm`), removed
/// when the guard drops.
struct AppDir(PathBuf);

impl AppDir {
    fn new(manifest: &str) -> Self {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .expect("crates live in packages/");
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let dir =
            std::env::temp_dir().join(format!("aris-app-report-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch app dir");
        std::fs::copy(
            workspace.join("tests/fixtures/tairitsu_website.wasm"),
            dir.join("x.wasm"),
        )
        .expect("the fixture");
        std::fs::write(dir.join("app.toml"), manifest).expect("the manifest");
        Self(dir)
    }
}

impl Drop for AppDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Run the binary on `app` and return its stdout; a failed run panics with
/// both streams.
fn stdout_of(app: &AppDir) -> String {
    stdout_of_with(app, &[])
}

/// Same, with extra arguments appended after the four positionals.
fn stdout_of_with(app: &AppDir, extra: &[&str]) -> String {
    let out = app.0.join("out.rgba");
    let output = Command::new(env!("CARGO_BIN_EXE_aris_app"))
        .arg(&app.0)
        .arg(&out)
        .args(["320", "240"])
        .args(extra)
        .output()
        .expect("aris_app runs");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        output.status.success(),
        "aris_app failed\nstderr: {stderr}\nstdout: {stdout}"
    );
    stdout
}

fn line_of<'a>(stdout: &'a str, marker: &str) -> &'a str {
    stdout
        .lines()
        .find(|l| l.contains(marker))
        .unwrap_or_else(|| panic!("no {marker:?} line in:\n{stdout}"))
}

/// With no `[limits]` table the binary prints the defaults and the fixed
/// bounds on two lines, split by where their numbers come from; removing
/// any line reds this test (`MUT:print-lines-off`), and printing a stale
/// number reds it too (`MUT:print-wrong`).
#[test]
fn aris_app_prints_the_defaults_and_the_fixed_bounds() {
    let app = AppDir::new("name = \"t\"\nversion = \"0.1.0\"\nentry = \"x.wasm\"\n");
    let stdout = stdout_of(&app);
    assert_eq!(
        line_of(&stdout, "limits applied:"),
        "[aris-app] limits applied: Limits { fuel: Some(100000000), max_memory_bytes: 67108864, \
         max_memories: 2, max_component_bytes: 8388608 }"
    );
    assert_eq!(
        line_of(&stdout, "the SSR path's numbers:"),
        "[aris-app] fixed bounds, the SSR path's numbers: tables<=8 table-elements<=10000 instances<=32"
    );
    assert_eq!(
        line_of(&stdout, "this host's own:"),
        "[aris-app] fixed bounds, this host's own: timers<=10000 frames<=1000 queued-events<=10000"
    );
}

/// What the manifest asked for is what gets printed — every knob at a
/// value away from its default, so a binary that prints the defaults
/// instead of the request reds this test (`MUT:print-defaults`).
#[test]
fn aris_app_prints_the_limits_the_manifest_asked_for() {
    let app = AppDir::new(
        "name = \"t\"\nversion = \"0.1.0\"\nentry = \"x.wasm\"\n\
         [limits]\nfuel = 1000000000\nmax_memory_bytes = 134217728\nmax_memories = 3\n\
         max_component_bytes = 16777216\n",
    );
    let stdout = stdout_of(&app);
    assert_eq!(
        line_of(&stdout, "limits applied:"),
        "[aris-app] limits applied: Limits { fuel: Some(1000000000), max_memory_bytes: 134217728, \
         max_memories: 3, max_component_bytes: 16777216 }"
    );
    assert_eq!(
        line_of(&stdout, "the SSR path's numbers:"),
        "[aris-app] fixed bounds, the SSR path's numbers: tables<=8 table-elements<=10000 instances<=32"
    );
    assert_eq!(
        line_of(&stdout, "this host's own:"),
        "[aris-app] fixed bounds, this host's own: timers<=10000 frames<=1000 queued-events<=10000"
    );
}

/// `--ticks N` drives the host's loop and says what it did
/// (`MUT:loop-wired`: the flag parsed but the loop not run, so the line
/// disappears or reports 0 turns).
#[test]
fn aris_app_runs_the_event_loop_when_asked() {
    let app = AppDir::new("name = \"t\"\nversion = \"0.1.0\"\nentry = \"x.wasm\"\n");
    let stdout = stdout_of_with(&app, &["--ticks", "4"]);
    let line = line_of(&stdout, "loop ran");
    assert!(
        line.contains("turn(s) of at most 4"),
        "the ceiling the caller asked for must be named: {line}"
    );
    assert!(
        line.contains("idle="),
        "the last turn's state must be reported: {line}"
    );
    // The loop really ran: a binary that parses the flag but never calls
    // `pump_loop` would print zero turns and still satisfy the two checks
    // above (`MUT:loop-wired`).
    assert!(
        !line.contains("loop ran 0 turn(s)"),
        "the loop must actually run when asked: {line}"
    );
}

/// Without `--ticks` the binary renders immediately — the loop line is
/// absent, which is what keeps the flag opt-in (`MUT:loop-always-on`: the
/// loop run unconditionally, printing the line for a plain invocation).
#[test]
fn aris_app_skips_the_loop_without_the_flag() {
    let app = AppDir::new("name = \"t\"\nversion = \"0.1.0\"\nentry = \"x.wasm\"\n");
    let stdout = stdout_of(&app);
    assert!(
        !stdout.contains("loop ran"),
        "the loop must not run unless asked:\n{stdout}"
    );
}

/// The binary drives the host's lifecycle machine, not just the guest's
/// export: it reports the state it moved to (`MUT:app-lifecycle`: the
/// transition dropped from `main`, so the line disappears or reports a
/// state other than running).
#[test]
fn aris_app_reports_the_running_lifecycle_state() {
    let app = AppDir::new("name = \"t\"\nversion = \"0.1.0\"\nentry = \"x.wasm\"\n");
    let stdout = stdout_of(&app);
    assert_eq!(
        line_of(&stdout, "lifecycle state:"),
        "[aris-app] lifecycle state: running"
    );
}
