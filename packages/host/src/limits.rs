//! Execution bounds for one component instance — the policy layer over the
//! mechanisms wasmtime already provides (fuel, `StoreLimits`, a host-side
//! size check). wasmtime decides *how* a limit is enforced; this module
//! decides *the numbers* and *where they come from*: `app.toml`'s optional
//! `[limits]` table, else the defaults below.
//!
//! In scope: CPU (fuel), the size of one linear memory, how many linear
//! memories a store may hold, and how large a component the host will even
//! compile — all four settable from `app.toml` within a ceiling — plus
//! three fixed bounds a manifest does not set: how many tables and core
//! instances a store may hold and how large a table may be, at the SSR
//! path's numbers. wasmtime leaves table size unbounded by default. Out of
//! scope here: wall-clock timeouts (epoch interruption plus a ticker
//! thread).
//!
//! `app.toml` may set a bound anywhere between one and a host-side ceiling —
//! tighter or looser than the default — but it cannot remove the bound, and
//! no ceiling is more than a small multiple of its default. The ceilings
//! are independent: a manifest may hold all of them at once. Linear memory
//! is capped at 1 GiB in all (up to four memories of up to 256 MiB — the
//! total takes raising both knobs), fuel at a billion units, a component at
//! 32 MiB. An embedder that needs more than a ceiling constructs `Limits`
//! in Rust.

/// Execution bounds for one component instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// WebAssembly fuel the component may burn on its store. `None` turns
    /// fuel accounting off — a choice for trusted components only, and one
    /// `app.toml` cannot make (every manifest limit is a positive integer).
    pub fuel: Option<u64>,
    /// Maximum size, in bytes, of ONE linear memory.
    pub max_memory_bytes: usize,
    /// Maximum number of linear memories on the store.
    pub max_memories: usize,
    /// Maximum component size, in bytes, the host will compile.
    pub max_component_bytes: usize,
}

/// The SSR path bounds a component at 100 M fuel: `aris-wasm` renders
/// through the `tairitsu-ssr` crate, whose `limits.rs` holds that number,
/// and the native host starts from the same one. This side is
/// pinned by `the_defaults_match_the_ssr_path`, so a change here is a
/// deliberate one, and held to the crate's own constants by
/// `the_native_defaults_are_the_ssr_crates_constants`, so a change there
/// fails here as well.
pub const DEFAULT_FUEL: u64 = 100_000_000;
/// 64 MiB per linear memory — the SSR path's per-memory bound.
pub const DEFAULT_MAX_MEMORY_BYTES: usize = 64 * 1024 * 1024;
/// Two linear memories per store, as on the SSR path.
pub const DEFAULT_MAX_MEMORIES: usize = 2;
/// 8 MiB per component, as on the SSR path.
pub const DEFAULT_MAX_COMPONENT_BYTES: usize = 8 * 1024 * 1024;

/// How many times the default a manifest may ask for in fuel. Ten times
/// the default is still a budget a host can reason about; past a small
/// multiple a "limit" only names a number.
pub const FUEL_CEILING_MULTIPLE: u64 = 10;
/// How many times the default one linear memory may be.
pub const MEMORY_BYTES_CEILING_MULTIPLE: usize = 4;
/// How many times the default number of linear memories.
pub const MEMORIES_CEILING_MULTIPLE: usize = 2;
/// How many times the default component size.
pub const COMPONENT_BYTES_CEILING_MULTIPLE: usize = 4;

/// The most `app.toml` may ask for in fuel.
pub const MAX_FUEL: u64 = FUEL_CEILING_MULTIPLE * DEFAULT_FUEL;
/// The most `app.toml` may ask for one linear memory.
pub const MAX_MEMORY_BYTES: usize = MEMORY_BYTES_CEILING_MULTIPLE * DEFAULT_MAX_MEMORY_BYTES;
/// The most `app.toml` may ask in linear memories on one store. At the
/// defaults a store holds two memories of 64 MiB, 128 MiB in all; together
/// with `MAX_MEMORY_BYTES` this caps it at 1 GiB of linear memory — a joint
/// maximum, reached only by raising both knobs.
pub const MAX_MEMORIES: usize = MEMORIES_CEILING_MULTIPLE * DEFAULT_MAX_MEMORIES;
/// The most `app.toml` may ask in component size.
pub const MAX_COMPONENT_BYTES: usize =
    COMPONENT_BYTES_CEILING_MULTIPLE * DEFAULT_MAX_COMPONENT_BYTES;

/// Tables on one store — the SSR path's number, not settable from a manifest.
pub const MAX_TABLES: usize = 8;
/// Elements in one table — the SSR path's number, not settable from a
/// manifest. wasmtime leaves this unbounded by default.
pub const MAX_TABLE_ELEMENTS: usize = 10_000;
/// Core instances on one store — the SSR path's number, not settable from a
/// manifest.
pub const MAX_INSTANCES: usize = 32;

/// Timers (`set-timeout` / `set-interval`) one store may hold. Fixed, not
/// settable from a manifest.
pub const MAX_PENDING_TIMERS: usize = 10_000;
/// Animation frames (`request-animation-frame`) one store may hold. Fixed.
pub const MAX_PENDING_FRAMES: usize = 1_000;
/// Events one store may hold for the deferred pump. Fixed.
pub const MAX_QUEUED_EVENTS: usize = 10_000;

/// A request for more pending work than one store holds. Its message is
/// what the host reads back when a guest's timer or frame request traps;
/// the guest itself sees only a trap. The event queue does not use it:
/// `enqueue_event` returns how many listeners it could not queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingWorkFull {
    pub what: &'static str,
    pub limit: usize,
}

impl std::error::Error for PendingWorkFull {}

impl std::fmt::Display for PendingWorkFull {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "resource limit exceeded: too many pending {} (limit {})",
            self.what, self.limit
        )
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            fuel: Some(DEFAULT_FUEL),
            max_memory_bytes: DEFAULT_MAX_MEMORY_BYTES,
            max_memories: DEFAULT_MAX_MEMORIES,
            max_component_bytes: DEFAULT_MAX_COMPONENT_BYTES,
        }
    }
}

impl Limits {
    /// The limit names `app.toml`'s `[limits]` table accepts.
    pub const KEYS: [&'static str; 4] = [
        "fuel",
        "max_memory_bytes",
        "max_memories",
        "max_component_bytes",
    ];

    /// Read the optional `[limits]` table of a parsed `app.toml`. `Ok(None)`
    /// when the table is absent; the caller then uses the defaults. Every
    /// present key overrides one default. An unknown key is rejected naming
    /// it; a value that is not a positive integer, or that exceeds its
    /// host-side ceiling (`MAX_FUEL` and friends), is rejected naming both
    /// the key and the ceiling.
    pub fn from_manifest(value: &toml::Value) -> Result<Option<Self>, String> {
        let Some(table) = value.get("limits") else {
            return Ok(None);
        };
        let table = table
            .as_table()
            .ok_or("`limits` must be a table of positive integers")?;
        let mut limits = Self::default();
        for (key, v) in table {
            match key.as_str() {
                "fuel" => limits.fuel = Some(bounded(v, "fuel", MAX_FUEL as u128)? as u64),
                "max_memory_bytes" => {
                    limits.max_memory_bytes =
                        bounded(v, "max_memory_bytes", MAX_MEMORY_BYTES as u128)?
                }
                "max_memories" => {
                    limits.max_memories = bounded(v, "max_memories", MAX_MEMORIES as u128)?
                }
                "max_component_bytes" => {
                    limits.max_component_bytes =
                        bounded(v, "max_component_bytes", MAX_COMPONENT_BYTES as u128)?
                }
                other => {
                    return Err(format!(
                        "unknown limit `{other}` (known: {})",
                        Self::KEYS.join(", ")
                    ));
                }
            }
        }
        Ok(Some(limits))
    }

    /// Build the store-level limiter wasmtime will consult on every memory
    /// growth once `apply_to` installs it: the manifest-settable memory
    /// bounds, plus the fixed table and instance bounds.
    pub(crate) fn store_limits(&self) -> wasmtime::StoreLimits {
        wasmtime::StoreLimitsBuilder::new()
            .memory_size(self.max_memory_bytes)
            .memories(self.max_memories)
            .tables(MAX_TABLES)
            .table_elements(MAX_TABLE_ELEMENTS)
            .instances(MAX_INSTANCES)
            .build()
    }

    /// Apply these bounds to a freshly created store: the growth limiter,
    /// then the fuel. Fuel is refused — naming the number — when the engine
    /// was not configured with `Config::consume_fuel(true)`; a requested
    /// limit is never silently dropped.
    ///
    /// `load_component` calls this for you. It is public for an embedder
    /// that assembles its own store from a `HostDomState`. The limiter goes
    /// on first; if a fuel limit was asked for and cannot be set, the store
    /// is left with the limiter but no budget — treat an error here as
    /// "drop the store" (with `fuel: None` no fuel is set at all).
    pub fn apply_to(
        &self,
        store: &mut wasmtime::Store<crate::host::HostDomState>,
    ) -> anyhow::Result<()> {
        store.limiter(|state| &mut state.limiter as &mut dyn wasmtime::ResourceLimiter);
        if let Some(fuel) = self.fuel {
            store.set_fuel(fuel).map_err(|e| {
                anyhow::anyhow!(
                    "a fuel limit of {fuel} was requested, but the engine was not \
                     configured to consume fuel: {e}"
                )
            })?;
        }
        Ok(())
    }

    /// Refuse a component larger than `max_component_bytes`, before any of
    /// it is compiled. The error names both the size and the knob.
    ///
    /// `load_component` calls this for you. It is public for an embedder
    /// that assembles its own store from a `HostDomState`.
    pub fn check_component_size(&self, len: usize) -> anyhow::Result<()> {
        if len > self.max_component_bytes {
            anyhow::bail!(
                "component is {len} bytes; the limit is {} bytes \
                 (app.toml [limits].max_component_bytes)",
                self.max_component_bytes
            )
        }
        Ok(())
    }
}

/// A TOML value that must be a positive integer no greater than `ceiling`.
/// Returns the value as `usize`; it fits, because every ceiling does.
fn bounded(v: &toml::Value, key: &str, ceiling: u128) -> Result<usize, String> {
    let refused = || format!("`limits.{key}` must be a positive integer no greater than {ceiling}");
    let n = v.as_integer().ok_or_else(refused)?;
    if n <= 0 || u128::try_from(n).unwrap_or(u128::MAX) > ceiling {
        return Err(refused());
    }
    usize::try_from(n).map_err(|_| refused())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_match_the_ssr_path() {
        let l = Limits::default();
        assert_eq!(l.fuel, Some(100_000_000));
        assert_eq!(l.max_memory_bytes, 64 * 1024 * 1024);
        assert_eq!(l.max_memories, 2);
        assert_eq!(l.max_component_bytes, 8 * 1024 * 1024);
    }

    /// The native defaults are the SSR crate's constants, read from the
    /// crate rather than copied: when `tairitsu-ssr` moves one, this fails
    /// and the two move together (`MUT:drift-ignored`: a native default
    /// moved on its own; `MUT:ssr-const-moved`: one of the crate's own
    /// constants changed).
    #[test]
    fn the_native_defaults_are_the_ssr_crates_constants() {
        assert_eq!(DEFAULT_FUEL, tairitsu_ssr::limits::DEFAULT_FUEL);
        assert_eq!(
            DEFAULT_MAX_MEMORY_BYTES,
            tairitsu_ssr::limits::DEFAULT_MAX_MEMORY_BYTES
        );
        assert_eq!(
            DEFAULT_MAX_MEMORIES,
            tairitsu_ssr::limits::MAX_MEMORIES_PER_STORE
        );
        assert_eq!(
            DEFAULT_MAX_COMPONENT_BYTES,
            tairitsu_ssr::limits::MAX_COMPONENT_BYTES
        );
        assert_eq!(MAX_INSTANCES, tairitsu_ssr::limits::MAX_INSTANCES_PER_STORE);
    }

    /// The two fixed table bounds are the SSR path's too. The crate declares
    /// no constant for either: the `8` and the `10_000` are literals written
    /// when its `apply_limits` builds the store's `StoreLimits`, so there is
    /// nothing to read. This holds them by
    /// behaviour instead: a store bounded by the crate itself admits the
    /// table at this host's number and refuses the one past it
    /// (`MUT:table-cap-drift`: either native cap moved;
    /// `MUT:ssr-table-moved`: the crate's literal moved).
    #[test]
    fn the_table_bounds_are_the_ssr_paths_by_behaviour() {
        use wasmtime::{Config, Engine, Store};

        let mut config = Config::new();
        config.wasm_component_model(true);
        // `apply_limits` calls `set_fuel` on the store, and a store only
        // meters fuel when its engine was built to.
        config.consume_fuel(true);
        let engine = Engine::new(&config).unwrap();

        // Instantiate one component under the crate's own limits and report
        // whether it was admitted.
        let ssr_admits = |wat: String| -> bool {
            let mut store = Store::new(&engine, tairitsu_ssr::SsrHostState::new().unwrap());
            tairitsu_ssr::apply_limits(&mut store, &tairitsu_ssr::RenderOptions::default())
                .unwrap();
            match wasmtime::component::Component::new(&engine, &wat) {
                Ok(component) => {
                    wasmtime::component::Linker::<tairitsu_ssr::SsrHostState>::new(&engine)
                        .instantiate(&mut store, &component)
                        .is_ok()
                }
                Err(_) => false,
            }
        };

        let tables = |n: usize| {
            let decls: String = (0..n).map(|_| "(table 1 funcref)".to_string()).collect();
            format!("(component (core module $m {decls}) (core instance $i (instantiate $m)))")
        };
        let one_table = |n: usize| {
            format!(
                "(component (core module $m (table {n} funcref)) (core instance $i (instantiate $m)))"
            )
        };

        // The crate admits this host's number and refuses one past it: the
        // two caps are the same number, held on both sides.
        assert!(
            ssr_admits(tables(MAX_TABLES)),
            "the SSR path must admit {MAX_TABLES} tables — this host's fixed bound"
        );
        assert!(
            !ssr_admits(tables(MAX_TABLES + 1)),
            "the SSR path must refuse {} tables",
            MAX_TABLES + 1
        );
        assert!(
            ssr_admits(one_table(MAX_TABLE_ELEMENTS)),
            "the SSR path must admit a {MAX_TABLE_ELEMENTS}-element table — this host's fixed bound"
        );
        assert!(
            !ssr_admits(one_table(MAX_TABLE_ELEMENTS + 1)),
            "the SSR path must refuse a {}-element table",
            MAX_TABLE_ELEMENTS + 1
        );
    }

    #[test]
    fn a_manifest_without_limits_has_none() {
        let v: toml::Value = toml::from_str("name = \"a\"\n").unwrap();
        assert_eq!(Limits::from_manifest(&v), Ok(None));
    }

    #[test]
    fn every_limit_can_be_overridden() {
        let v: toml::Value = toml::from_str(
            "[limits]\nfuel = 7\nmax_memory_bytes = 131072\nmax_memories = 1\nmax_component_bytes = 2048\n",
        )
        .unwrap();
        let got = Limits::from_manifest(&v).unwrap().unwrap();
        assert_eq!(
            got,
            Limits {
                fuel: Some(7),
                max_memory_bytes: 131072,
                max_memories: 1,
                max_component_bytes: 2048,
            }
        );
    }

    /// A partial table overrides only what it names.
    #[test]
    fn unnamed_limits_keep_their_defaults() {
        let v: toml::Value = toml::from_str("[limits]\nfuel = 999\n").unwrap();
        let got = Limits::from_manifest(&v).unwrap().unwrap();
        assert_eq!(got.fuel, Some(999));
        assert_eq!(got.max_memory_bytes, Limits::default().max_memory_bytes);
    }

    /// `KEYS` is a second copy of the set `from_manifest` accepts, and the
    /// error text is built from it — so checking one against the other
    /// proves nothing. This list is spelled out here, independent of both;
    /// `KEYS` must equal it and every name in it must be accepted.
    const ACCEPTED: [&str; 4] = [
        "fuel",
        "max_memory_bytes",
        "max_memories",
        "max_component_bytes",
    ];

    #[test]
    fn keys_is_exactly_the_accepted_set() {
        let mut keys = Limits::KEYS;
        keys.sort_unstable();
        let mut accepted = ACCEPTED;
        accepted.sort_unstable();
        assert_eq!(keys, accepted, "KEYS must list exactly the accepted limits");
        for key in accepted {
            let v: toml::Value = toml::from_str(&format!("[limits]\n{key} = 1\n")).unwrap();
            Limits::from_manifest(&v)
                .unwrap_or_else(|e| panic!("{key}: an accepted key must parse: {e}"));
        }
    }

    /// A key the table does not know is refused, and the error names it.
    #[test]
    fn an_unknown_limit_is_rejected_naming_it() {
        let v: toml::Value = toml::from_str("[limits]\ntimeout_ms = 3\n").unwrap();
        let err = Limits::from_manifest(&v).unwrap_err();
        assert!(err.contains("unknown limit `timeout_ms`"), "{err}");
    }

    /// A manifest can never turn fuel off: every accepted value becomes
    /// `Some`, so `start_app_from_manifest`'s `consume_fuel(fuel.is_some())`
    /// is true on every manifest path. This is the invariant that makes it
    /// so; the guard itself is belt-and-braces for a Rust caller.
    #[test]
    fn a_manifest_can_never_produce_no_fuel() {
        for text in [
            "[limits]\n".to_string(),
            "[limits]\nfuel = 1\n".to_string(),
            format!("[limits]\nfuel = {}\n", MAX_FUEL),
        ] {
            let v: toml::Value = toml::from_str(&text).unwrap();
            // No `unwrap_or_default` here: that would restore the default
            // budget if the override were dropped, which is exactly the
            // change this test has to catch.
            let parsed = Limits::from_manifest(&v)
                .unwrap()
                .expect("the table is present");
            assert!(parsed.fuel.is_some(), "{text:?} must leave a budget");
        }
        let absent: toml::Value = toml::from_str("name = \"a\"\n").unwrap();
        assert!(
            Limits::from_manifest(&absent).unwrap().is_none(),
            "no table: defaults apply"
        );
        assert_eq!(Limits::default().fuel, Some(DEFAULT_FUEL));
    }

    /// A manifest reaches each ceiling exactly, spelled out as the numbers
    /// the documents promise (a billion units of fuel, 256 MiB, four
    /// memories, 32 MiB) rather than as the constants — a ceiling that
    /// drifted would otherwise move the assertion with it.
    #[test]
    fn a_manifest_reaches_each_ceiling_exactly() {
        let v: toml::Value = toml::from_str(
            "[limits]\nfuel = 1000000000\nmax_memory_bytes = 268435456\n\
             max_memories = 4\nmax_component_bytes = 33554432\n",
        )
        .unwrap();
        let got = Limits::from_manifest(&v).unwrap().unwrap();
        assert_eq!(got.fuel, Some(1_000_000_000));
        assert_eq!(got.max_memory_bytes, 256 * 1024 * 1024);
        assert_eq!(got.max_memories, 4);
        assert_eq!(got.max_component_bytes, 32 * 1024 * 1024);
        // And one more of each is refused, so the numbers above are ceilings.
        for (key, over) in [
            ("fuel", 1_000_000_001i64),
            ("max_memory_bytes", 268_435_457),
            ("max_memories", 5),
            ("max_component_bytes", 33_554_433),
        ] {
            let v: toml::Value = toml::from_str(&format!("[limits]\n{key} = {over}\n")).unwrap();
            assert!(Limits::from_manifest(&v).is_err(), "{key} past the ceiling");
        }
    }

    /// The three fixed bounds are the SSR path's numbers, pinned here so a
    /// change to any of them is a deliberate one.
    #[test]
    fn the_fixed_bounds_are_the_ssr_paths_numbers() {
        assert_eq!(MAX_TABLES, 8);
        assert_eq!(MAX_TABLE_ELEMENTS, 10_000);
        assert_eq!(MAX_INSTANCES, 32);
    }

    /// Every ceiling is a small multiple of its default, so loosening stays
    /// loosening: the most a manifest can ask for is pinned here, and a
    /// change to it is a deliberate one.
    #[test]
    fn every_ceiling_is_a_small_multiple_of_its_default() {
        assert_eq!(MAX_FUEL, 1_000_000_000);
        assert_eq!(MAX_MEMORY_BYTES, 256 * 1024 * 1024);
        assert_eq!(MAX_MEMORIES, 4);
        assert_eq!(MAX_COMPONENT_BYTES, 32 * 1024 * 1024);
        assert_eq!(
            MAX_MEMORIES * MAX_MEMORY_BYTES,
            1024 * 1024 * 1024,
            "a store is bounded at 1 GiB of linear memory"
        );
    }

    /// The ceilings are what keep a manifest from removing a bound: a value
    /// past a ceiling is refused naming the ceiling, a value at it is not.
    #[test]
    fn a_limit_past_its_ceiling_is_refused_and_one_at_it_is_not() {
        for (key, ceiling) in [
            ("fuel", MAX_FUEL as u128),
            ("max_memory_bytes", MAX_MEMORY_BYTES as u128),
            ("max_memories", MAX_MEMORIES as u128),
            ("max_component_bytes", MAX_COMPONENT_BYTES as u128),
        ] {
            let over = format!("[limits]\n{key} = {}\n", ceiling + 1);
            let v: toml::Value = toml::from_str(&over).unwrap();
            let err = Limits::from_manifest(&v).unwrap_err();
            assert!(
                err.contains(key) && err.contains(&ceiling.to_string()),
                "{key}: must name the key and the ceiling: {err}"
            );
            let at = format!("[limits]\n{key} = {ceiling}\n");
            let v: toml::Value = toml::from_str(&at).unwrap();
            assert!(
                Limits::from_manifest(&v).is_ok(),
                "{key}: at the ceiling must parse"
            );
        }
    }

    #[test]
    fn limits_that_are_not_positive_integers_are_rejected() {
        for text in [
            "[limits]\nfuel = 0\n",
            "[limits]\nfuel = -1\n",
            "[limits]\nmax_memory_bytes = \"big\"\n",
            "[limits]\nmax_memories = 1.5\n",
        ] {
            let v: toml::Value = toml::from_str(text).unwrap();
            let err = Limits::from_manifest(&v).unwrap_err();
            assert!(err.contains("positive integer"), "{text:?}: {err}");
        }
    }

    #[test]
    fn limits_that_are_not_a_table_say_so() {
        for text in ["limits = 3\n", "limits = \"none\"\n"] {
            let v: toml::Value = toml::from_str(text).unwrap();
            let err = Limits::from_manifest(&v).unwrap_err();
            assert!(err.contains("must be a table"), "{text:?}: {err}");
        }
    }
}
