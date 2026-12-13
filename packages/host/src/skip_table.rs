// What the stub generator must not emit, from one source: `build.rs` includes this
// file at build time, and under test it is the crate's `skip_table` module, so the
// tests compare against the constants the generator really reads.
//
// The comments are plain, not doc comments: an included file cannot open with
// inner docs in the middle of `build.rs`.

/// Interfaces the generator leaves alone entirely.
pub const MANUAL_INTERFACES: &[&str] = &[
    // aris-host declares lifecycle in host.rs (world_functions!).
    "lifecycle",
    // Guest-owned callback interfaces: the component implements these
    // (13 of them are both imported and exported in the composed world;
    // only web-socket-callbacks is export-only). The host must not
    // register instances for them — a future guest that imports one of
    // the 13 will fail instantiation until host callbacks land.
    "web-socket-callbacks",
    "timer-callbacks",
    "animation-callbacks",
    "resize-observer-callbacks",
    "mutation-observer-callbacks",
    "media-query-list-callbacks",
    "scroll-callbacks",
    "window-resize-callbacks",
    "video-frame-callbacks",
    "event-callbacks",
    "promise-callbacks",
    "geolocation-callbacks",
    "idb-callbacks",
    "file-reader-callbacks",
    // The clock, random and storage interfaces are REAL providers
    // (P0-6): their load-bearing operations are hand-registered with
    // live implementations (clock/random) or a persistent file-backed
    // map (storage), and the generator must not emit them at all.
    "performance",
    "crypto",
    "storage",
    "window-local-storage",
];

/// Functions the generator skips by name, in interfaces it stubs otherwise:
/// `world_functions!` in `src/host.rs` declares them, and wasmtime refuses a
/// second definition of one import.
pub const MANUAL_FUNCTIONS: &[(&str, &[&str])] = &[
    (
        "document",
        &["create-element", "create-text-node", "get-body"],
    ),
    (
        "node",
        &["append-child", "set-text-content", "get-text-content"],
    ),
    ("element", &["set-attribute"]),
    ("parent-node", &["query-selector"]),
    ("non-element-parent-node", &["get-element-by-id"]),
    ("css-style-declaration", &["set-property"]),
    (
        "event-target",
        &[
            "add-event-listener",
            "remove-event-listener",
            "prevent-default",
            "stop-propagation",
        ],
    ),
];
