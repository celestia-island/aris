#!/usr/bin/env python3
"""Capability gate for the aris engine.

Fails when the engine grows capabilities it must not carry. Four checks run
over the engine sources (``packages/*/src/**/*.rs``) and manifests:

  vendor-js   a vendor-private JS identifier installed by the engine
              (``webkit…`` / ``moz…`` / ``ms…`` followed by a capital, the
              few ``o``-prefixed legacy APIs, ``attachEvent``);
  vendor-css  a vendor CSS prefix inside a string literal (``-webkit-``,
              ``-moz-``, ``-ms-``, ``-o-``, ``-khtml-``, ``-apple-``);
  never       a feature or ``pub mod`` named after something the engine will
              not implement (WebGL, WebRTC, WebGPU, Service Workers,
              WebUSB, Web Bluetooth, Payment Request);
  debt        more install sites of a stubbed standard API than the
              ``STUB_DEBT`` table records. The table may only shrink: a
              count above the record is a new stub; a count below it means
              the table has to be lowered.

The first three are zero-tolerance. ``debt`` is a ratchet: it does not judge
whether a stub is right, only that the list of them does not grow and stays
truthful. Install sites are counted as ``js_string!("<name>")`` occurrences;
a stub installed through another spelling is not seen.

Usage:
    python3 scripts/check_capabilities.py             # exit 1 on any violation
    python3 scripts/check_capabilities.py --selftest  # exercise the checks
"""
from __future__ import annotations

import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ENGINE = ROOT / "packages"

# Vendor-private names the engine must never install: an identifier that
# starts with ``webkit`` / ``moz`` / ``ms`` followed by a capital letter, the
# few ``o``-prefixed legacy APIs, or ``attachEvent``. Standard names such as
# ``requestAnimationFrame`` or ``fetch`` do not match.
VENDOR_JS = re.compile(
    r"\b(?:(?:webkit|moz|ms)[A-Z]\w*|o(?:Cancel|Request|Matches|Set|Get)[A-Z]\w*|attachEvent)\b"
)
# A vendor CSS prefix inside a string literal: the prefix is its own token, so
# the character before the dash must not be a word character (``theme-o-bar``
# is not a prefix).
VENDOR_CSS = re.compile(r"(?<![A-Za-z0-9])-(?:webkit|moz|ms|o|khtml|apple)-[a-z]")

# Features and modules the engine will not carry, compared after removing
# ``-`` and ``_`` and lower-casing.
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
EXPECTED_SELFTEST_ASSERTIONS = 26


def normalise(name: str) -> str:
    return name.replace("-", "").replace("_", "").lower()


def rust_sources(engine: Path) -> list[Path]:
    files = sorted(engine.glob("*/src/**/*.rs"))
    if not files:
        raise SystemExit("check-capabilities: no Rust sources found under packages/*/src — wrong root?")
    return files


def check_vendor_js(text: str, where: str) -> list[str]:
    return [f"vendor-js   {where}:{n}: {m.group(0)}" for n, line in enumerate(text.splitlines(), 1) for m in [VENDOR_JS.search(line)] if m]


def check_vendor_css(text: str, where: str) -> list[str]:
    return [f"vendor-css  {where}:{n}: {m.group(0)}" for n, line in enumerate(text.splitlines(), 1) for m in [VENDOR_CSS.search(line)] if m]


def feature_names(manifest_text: str) -> list[str]:
    manifest = tomllib.loads(manifest_text)
    features = manifest.get("features", {})
    names = list(features)
    for value in features.values():
        for item in value if isinstance(value, list) else []:
            if isinstance(item, str) and item.startswith("dep:"):
                names.append(item[4:])
    return names


def module_names(lib_text: str) -> list[str]:
    """Names declared with `mod` (public or private) or re-exported with `pub use`."""
    mods = re.findall(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)", lib_text, re.M)
    uses = re.findall(r"^\s*pub(?:\([^)]*\))?\s+use\s+([A-Za-z_][A-Za-z0-9_]*)", lib_text, re.M)
    return mods + uses


def check_never(names: list[str], where: str) -> list[str]:
    hits = sorted({name for name in names if normalise(name) in NEVER})
    return [f"never       {where}: feature or module {name!r}" for name in hits]


def debt_count(text: str, name: str) -> int:
    return len(re.findall(r'js_string!\("%s"\)' % re.escape(name), text))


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
    # vendor-css
    expect(check_vendor_css('"-webkit-transform"', "t") != [], "vendor-css flags -webkit-")
    expect(check_vendor_css('"-moz-appearance"', "t") != [], "vendor-css flags -moz-")
    expect(check_vendor_css('"transform"; "theme-o-bar"; "sub-ms-token"', "t") == [], "vendor-css ignores ordinary hyphens")
    expect(check_vendor_css('"-khtml-opacity"; "-apple-system"', "t") != [], "vendor-css flags khtml and apple")
    # never
    expect(check_never(["webgl", "winit"], "t") == ['never       t: feature or module \'webgl\''], "never flags webgl feature")
    expect(check_never(["service-worker", "png"], "t") != [], "never flags service-worker")
    names = feature_names('[features]\nwebrtc = ["dep:webgpu"]\nwinit = ["dep:softbuffer"]\n')
    expect("winit" in names and "webgpu" in names and "dep:webgpu" not in names, "feature_names strips dep:")
    expect(check_never(names, "t") != [], "never flags a feature and its dep")
    expect(check_never(["winit", "desktop", "png", "render"], "t") == [], "never ignores engine features")
    expect(check_never(module_names("pub mod canvas;\npub mod webrtc;\nmod inner;\n"), "t") != [], "never flags a pub mod")
    expect(check_never(module_names("mod webgpu;\n"), "t") != [], "never flags a private mod")
    expect(check_never(module_names("pub use fbdev::FbDevBackend;\nmod render;\n"), "t") == [], "never ignores ordinary modules")
    # debt
    sample = 'a %s; b %s;' % ('js_string!("fetch")', 'js_string!("fetch")')
    expect(debt_count(sample, "fetch") == 2, "debt_count counts install sites")
    expect(debt_count('js_string!("fetchX"); "fetch"', "fetch") == 0, "debt_count ignores near misses")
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


def judge_debt(recorded: dict[str, int], found: dict[str, int]) -> list[str]:
    problems = []
    for name, record in sorted(recorded.items()):
        count = found.get(name, 0)
        if count > record:
            problems.append(f"debt        {name}: {count} install sites, table records {record} (new stub)")
        elif count < record:
            problems.append(f"debt        {name}: {count} install sites, table records {record} (lower the table)")
    return problems


def main() -> int:
    if "--selftest" in sys.argv[1:]:
        return selftest()

    sources = rust_sources(ENGINE)
    problems: list[str] = []
    blob = []
    for path in sources:
        text = path.read_text(encoding="utf-8")
        where = path.relative_to(ROOT).as_posix()
        blob.append(text)
        problems += check_vendor_js(text, where)
        problems += check_vendor_css(text, where)
    for manifest in sorted(ENGINE.glob("*/Cargo.toml")):
        problems += check_never(feature_names(manifest.read_text(encoding="utf-8")), manifest.relative_to(ROOT).as_posix())
    for lib in sorted(ENGINE.glob("*/src/lib.rs")):
        problems += check_never(module_names(lib.read_text(encoding="utf-8")), lib.relative_to(ROOT).as_posix())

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
