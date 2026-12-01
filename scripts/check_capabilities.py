#!/usr/bin/env python3
"""Capability gate for the aris engine.

Fails when the engine grows capabilities it must not carry. Four checks run
over the engine sources (``packages/*/src/**/*.rs``) and manifests:

  vendor-js   a vendor-private JS identifier: ``webkit`` / ``moz`` / ``ms``
              followed by a capital letter (also with a leading underscore,
              or capitalised as ``Webkit`` / ``WebKit`` / ``Moz``), the
              ``oCancel`` / ``oRequest…`` / ``oMatches…`` / ``oSet…`` /
              ``oGet…`` family, or ``attachEvent``;
  vendor-css  a vendor CSS prefix followed by a letter (``-webkit-``,
              ``-moz-``, ``-ms-``, ``-o-``, ``-khtml-``, ``-apple-``, in any
              case) where
              the character before the dash is not alphanumeric;
  never       a feature equal, after removing ``-`` / ``_`` and lower-casing,
              to a name in ``NEVER`` — declared in ``[features]``, named
              after ``dep:``, forwarded from a dependency (``dep/feature``),
              or implied by an optional dependency (its key and, when
              renamed, its ``package``) — or a ``mod`` name or any segment
              of a ``pub use`` path in an engine crate's ``lib.rs``;
  debt        more install sites of a stubbed standard API than the
              ``STUB_DEBT`` table records. The table may only shrink: a
              count above the record is a new stub; a count below it means
              the table has to be lowered.

The first three are zero-tolerance. ``debt`` is a ratchet: it does not judge
whether a stub is right, only that the list of them does not grow and stays
truthful. Install sites are counted as ``js_string!("<name>")`` occurrences
(whitespace and raw strings allowed); a stub installed through another
spelling is not seen. Comments are scanned like code. Other ``o``-prefixed
legacy APIs than the family listed above are not matched, and an engine
feature spelled with an abbreviation (``svc-worker``) is not recognised. A
manifest that cannot be parsed counts as a violation.

The command first runs its own selftest and refuses to judge the tree when
that fails, so a broken checker never reports "ok".

Usage:
    python3 scripts/check_capabilities.py             # exit 1 on any violation
    python3 scripts/check_capabilities.py --selftest  # run only the selftest
"""
from __future__ import annotations

import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ENGINE = ROOT / "packages"

# Vendor-private names the engine must never install. Standard names such as
# ``requestAnimationFrame`` or ``fetch`` do not match. The ``o`` forms are
# limited to a known family on purpose: a bare ``o`` + capital would flag
# ``Ok``, ``Option`` and the like.
VENDOR_JS = re.compile(
    r"(?<![A-Za-z0-9])(?:_?(?:webkit|moz|ms)[A-Z]\w*|[Ww]eb[Kk]it[A-Z]\w*|[Mm]oz[A-Z]\w*"
    r"|o(?:Cancel|Request|Matches|Set|Get)[A-Z]\w*|attachEvent)\b"
)
# A vendor CSS prefix: the prefix is its own token, so the character before
# the dash must not be a word character (``theme-o-bar`` is not a prefix).
VENDOR_CSS = re.compile(r"(?<![A-Za-z0-9])-(?i:webkit|moz|ms|o|khtml|apple)-[a-z]")

# Features and modules the engine will not carry, compared after removing
# ``-`` and ``_`` and lower-casing. Abbreviations are not guessed: an engine
# feature called ``svc-worker`` is not recognised as a Service Worker.
NEVER = {
    "webgl",
    "webrtc",
    "webgpu",
    "webbluetooth",
    "bluetooth",
    "webusb",
    "serviceworker",
    "serviceworkers",
    "paymentrequest",
}

# Standard APIs that are stubbed today, with the number of places the engine
# installs them (``js_string!("<name>")`` in Rust sources under packages/).
# Lower a number when a stub is removed; never raise one to admit a new stub.
STUB_DEBT = {
    "fetch": 1,
    "WebSocket": 1,
    "RTCPeerConnection": 1,
    "serviceWorker": 1,
    "localStorage": 1,
    "sessionStorage": 1,
    "indexedDB": 1,
    "BroadcastChannel": 1,
    "ResizeObserver": 1,
    "IntersectionObserver": 1,
    "MutationObserver": 2,
    "getUserMedia": 1,
}

# The selftest must run exactly this many assertions; a silently skipped check
# would otherwise leave the count unchanged and pass.
EXPECTED_SELFTEST_ASSERTIONS = 42

_MOD = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+(?:r#)?([A-Za-z_][A-Za-z0-9_]*)", re.M)
_PUB_USE = re.compile(
    r"^\s*pub(?:\([^)]*\))?\s+use\s+((?:r#)?[A-Za-z_][A-Za-z0-9_]*(?:::(?:r#)?[A-Za-z_][A-Za-z0-9_]*)*)", re.M
)
_PATH_SELF = {"self", "crate", "super"}


def normalise(name: str) -> str:
    return name.replace("-", "").replace("_", "").lower()


def rust_sources(engine: Path) -> list[Path]:
    files = sorted(engine.glob("*/src/**/*.rs"))
    if not files:
        raise SystemExit("check-capabilities: no Rust sources found under packages/*/src — wrong root?")
    return files


def check_vendor_js(text: str, where: str) -> list[str]:
    found = []
    for number, line in enumerate(text.splitlines(), 1):
        found += [f"vendor-js   {where}:{number}: {m.group(0)}" for m in VENDOR_JS.finditer(line)]
    return found


def check_vendor_css(text: str, where: str) -> list[str]:
    found = []
    for number, line in enumerate(text.splitlines(), 1):
        found += [f"vendor-css  {where}:{number}: {m.group(0)}" for m in VENDOR_CSS.finditer(line)]
    return found


def dependency_tables(manifest: dict) -> list[dict]:
    """Plain and `target.'cfg(…)'.` dependency tables of one manifest."""
    tables = [manifest.get("dependencies", {})]
    for target in manifest.get("target", {}).values():
        if isinstance(target, dict):
            tables.append(target.get("dependencies", {}))
    return [table for table in tables if isinstance(table, dict)]


def manifest_feature_names(manifest_text: str) -> list[str]:
    """Features a manifest exposes: declared ones, names after `dep:`, and the
    implicit feature cargo creates for every optional dependency."""
    try:
        manifest = tomllib.loads(manifest_text)
    except tomllib.TOMLDecodeError as error:
        raise ValueError(f"cannot parse manifest: {error}") from error
    features = manifest.get("features", {})
    if not isinstance(features, dict):
        raise ValueError("cannot parse manifest: [features] is not a table")
    names = list(features)
    for value in features.values():
        for item in value if isinstance(value, list) else []:
            if isinstance(item, str):
                # `dep:x` enables a dependency; `dep/feature` forwards one of its features.
                name = item[4:] if item.startswith("dep:") else item
                names.append(name.rsplit("/", 1)[-1])
    for table in dependency_tables(manifest):
        for name, spec in table.items():
            if isinstance(spec, dict) and spec.get("optional"):
                # The implicit feature is named after the key; a renamed
                # dependency still brings in the package it names.
                names.append(name)
                if isinstance(spec.get("package"), str):
                    names.append(spec["package"])
    return names


def module_names(lib_text: str) -> list[str]:
    """Names declared with `mod` (public or private), and every segment of a
    `pub use` path except `self` / `crate` / `super`."""
    names = _MOD.findall(lib_text)
    for path in _PUB_USE.findall(lib_text):
        names += [segment[2:] if segment.startswith("r#") else segment
                  for segment in path.split("::") if segment not in _PATH_SELF]
    return names


def check_never(names: list[str], where: str) -> list[str]:
    hits = sorted({name for name in names if normalise(name) in NEVER})
    return [f"never       {where}: feature or module {name!r}" for name in hits]


def debt_count(text: str, name: str) -> int:
    return len(re.findall(r'js_string!\(\s*(?:r#)?"%s"(?:#)?\s*\)' % re.escape(name), text))


def judge_debt(recorded: dict[str, int], found: dict[str, int]) -> list[str]:
    problems = []
    for name, record in sorted(recorded.items()):
        count = found.get(name, 0)
        if count > record:
            problems.append(f"debt        {name}: {count} install sites, table records {record} (new stub)")
        elif count < record:
            problems.append(f"debt        {name}: {count} install sites, table records {record} (lower the table)")
    return problems


def selftest() -> int:
    """Exercise every check against known positives and negatives."""
    failures: list[str] = []
    ran = 0

    def expect(condition: bool, what: str) -> None:
        nonlocal ran
        ran += 1
        if not condition:
            failures.append(what)

    # vendor-js
    expect(check_vendor_js('ctx.register_global_callable(js_string!("webkitRequestAnimationFrame"), 1, f);', "t") != [], "vendor-js flags webkitRequestAnimationFrame")
    expect(check_vendor_js('let x = el.attachEvent;', "t") != [], "vendor-js flags attachEvent")
    expect(check_vendor_js('js_string!("mozRTCPeerConnection")', "t") != [], "vendor-js flags mozRTCPeerConnection")
    expect(check_vendor_js('js_string!("msSaveBlob")', "t") != [], "vendor-js flags msSaveBlob")
    expect(check_vendor_js('js_string!("requestAnimationFrame"); js_string!("fetch"); js_string!("ms")', "t") == [], "vendor-js ignores standard names")
    expect(check_vendor_js('js_string!("webkitAudioContext"); js_string!("mozIndexedDB")', "t") != [], "vendor-js flags other webkit / moz names")
    expect(check_vendor_js('js_string!("msIndexedDB"); js_string!("oCancel")', "t") != [], "vendor-js flags msIndexedDB and oCancel")
    expect(check_vendor_js('let otag = 1; let ms = 2; let mozila = 3; let message = 4;', "t") == [], "vendor-js ignores near misses")
    expect(len(check_vendor_js('a webkitRequestAnimationFrame b attachEvent', "t")) == 2, "vendor-js reports every match on a line")
    expect(check_vendor_js('const _T: &str = "_webkitTransitionEnd";', "t") != [], "vendor-js flags a leading underscore")
    expect(len(check_vendor_js('WebkitTransform; MozBoxSizing; WebKitCSSMatrix', "t")) == 3, "vendor-js flags capitalised legacy prefixes")
    expect(check_vendor_js('let Ok = 1; let Option = 2; let Ord = 3;', "t") == [], "vendor-js ignores Rust names starting with a capital O")
    # vendor-css
    expect(check_vendor_css('"-webkit-transform"', "t") != [], "vendor-css flags -webkit-")
    expect(check_vendor_css('"-moz-appearance"', "t") != [], "vendor-css flags -moz-")
    expect(check_vendor_css('"transform"; "theme-o-bar"; "sub-ms-token"', "t") == [], "vendor-css ignores ordinary hyphens")
    expect(check_vendor_css('"-khtml-opacity"; "-apple-system"', "t") != [], "vendor-css flags khtml and apple")
    expect(len(check_vendor_css('"-ms-flex" and "-o-box"', "t")) == 2, "vendor-css reports every match on a line")
    expect(check_vendor_css('"-WEBKIT-transform"; "-WebKit-box"', "t") != [], "vendor-css ignores the case of the prefix")
    # never
    expect(check_never(["webgl", "winit"], "t") == ['never       t: feature or module \'webgl\''], "never flags webgl feature")
    expect(check_never(["service-worker", "png"], "t") != [], "never flags service-worker")
    names = manifest_feature_names('[features]\nwebrtc = ["dep:webgpu"]\nwinit = ["dep:softbuffer"]\n')
    expect("winit" in names and "webgpu" in names and "dep:webgpu" not in names, "manifest_feature_names strips dep:")
    expect(check_never(names, "t") != [], "never flags a feature and its dep")
    expect(check_never(["winit", "desktop", "png", "render"], "t") == [], "never ignores engine features")
    optional = manifest_feature_names('[dependencies]\nwebrtc = { version = "1", optional = true }\nanyhow = "1"\n')
    expect(optional == ["webrtc"], "optional dependencies are implicit features")
    expect(check_never(optional, "t") != [], "never flags an optional dependency's implicit feature")
    target_optional = manifest_feature_names("[target.'cfg(unix)'.dependencies]\nwebgpu = { version = \"1\", optional = true }\n")
    expect(check_never(target_optional, "t") != [], "never flags a target-specific optional dependency")
    raised = False
    try:
        manifest_feature_names("[[[ broken")
    except ValueError:
        raised = True
    expect(raised, "an unparsable manifest raises")
    renamed = manifest_feature_names('[dependencies.mut_webrtc]\npackage = "webrtc"\noptional = true\n')
    expect("mut_webrtc" in renamed and "webrtc" in renamed, "a renamed optional dependency names its package")
    expect(check_never(renamed, "t") != [], "never flags a renamed optional dependency")
    forwarded = manifest_feature_names('[features]\ndefault = ["anyrender/webgl", "dep:softbuffer"]\n')
    expect(check_never(forwarded, "t") != [], "never flags a dependency feature forwarded by name")
    expect(check_never(module_names("pub mod canvas;\npub mod webrtc;\nmod inner;\n"), "t") != [], "never flags a pub mod")
    expect(check_never(module_names("mod webgpu;\n"), "t") != [], "never flags a private mod")
    expect(check_never(module_names("pub(crate) mod r#webrtc;\npub use r#webgpu::x;\n"), "t") != [], "never flags raw identifiers")
    expect(check_never(module_names("pub use fbdev::FbDevBackend;\nmod render;\nuse webgl::thing;\n"), "t") == [], "never ignores ordinary modules and plain use")
    reexported = module_names("pub use self::webrtc::NativeStream;\npub use crate::r#webgpu::x;\n")
    expect("webrtc" in reexported and "webgpu" in reexported and not _PATH_SELF & set(reexported), "pub use paths are read past self and crate")
    # debt
    sample = 'a %s; b %s;' % ('js_string!("fetch")', 'js_string!("fetch")')
    expect(debt_count(sample, "fetch") == 2, "debt_count counts install sites")
    expect(debt_count('js_string!("fetchX"); "fetch"', "fetch") == 0, "debt_count ignores near misses")
    expect(debt_count('js_string!(  "fetch"  ); js_string!(r#"fetch"#)', "fetch") == 2, "debt_count tolerates whitespace and raw strings")
    expect(judge_debt({"fetch": 1}, {"fetch": 2}) != [], "debt flags growth")
    expect(judge_debt({"fetch": 1}, {"fetch": 1}) == [], "debt accepts the record")
    expect(judge_debt({"fetch": 1}, {"fetch": 0}) != [], "debt flags an unrecorded removal")
    expect(judge_debt({"fetch": 1}, {}) != [], "debt flags a name that no longer matches anywhere")

    if ran != EXPECTED_SELFTEST_ASSERTIONS:
        print(f"SELFTEST FAIL: expected to run {EXPECTED_SELFTEST_ASSERTIONS} assertions, ran {ran}")
        return 1
    for what in failures:
        print(f"SELFTEST FAIL: {what}")
    if failures:
        return 1
    print(f"selftest ok ({ran} assertions)")
    return 0


def main() -> int:
    if "--selftest" in sys.argv[1:]:
        return selftest()

    # The gate judges the tree; the selftest judges the gate. A checker whose
    # patterns were broken must never report "ok".
    if selftest() != 0:
        print("check-capabilities: self-check failed — refusing to judge the tree")
        return 1

    sources = rust_sources(ENGINE)
    problems: list[str] = []
    blob = []
    for path in sources:
        where = path.relative_to(ROOT).as_posix()
        try:
            text = path.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError) as error:
            problems.append(f"unreadable   {where}: {error}")
            continue
        blob.append(text)
        problems += check_vendor_js(text, where)
        problems += check_vendor_css(text, where)
    for manifest in sorted(ENGINE.glob("*/Cargo.toml")):
        where = manifest.relative_to(ROOT).as_posix()
        try:
            names = manifest_feature_names(manifest.read_text(encoding="utf-8"))
        except (OSError, ValueError) as error:
            problems.append(f"never       {where}: {error}")
            continue
        problems += check_never(names, where)
    for lib in sorted(ENGINE.glob("*/src/lib.rs")):
        where = lib.relative_to(ROOT).as_posix()
        try:
            names = module_names(lib.read_text(encoding="utf-8"))
        except (OSError, UnicodeDecodeError) as error:
            problems.append(f"never       {where}: {error}")
            continue
        problems += check_never(names, where)

    joined = "\n".join(blob)
    found = {name: debt_count(joined, name) for name in STUB_DEBT}
    problems += judge_debt(STUB_DEBT, found)

    print("stub debt (standard APIs that are stubs today; the table may only shrink):")
    for name in sorted(STUB_DEBT):
        print(f"  {name:<20} {found[name]}/{STUB_DEBT[name]}")
    for problem in problems:
        print(problem)
    if problems:
        print(f"check-capabilities: {len(problems)} violation(s)")
        return 1
    print(f"check-capabilities: ok ({len(sources)} Rust files, {len(STUB_DEBT)} debt entries)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
