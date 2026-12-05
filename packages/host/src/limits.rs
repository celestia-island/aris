//! Execution bounds for one component instance — the policy layer over the
//! mechanisms wasmtime already provides (fuel, `StoreLimits`, a host-side
//! size check). wasmtime decides *how* a limit is enforced; this module
//! decides *the numbers* and *where they come from*: `app.toml`'s optional
//! `[limits]` table, else the defaults below.
//!
//! In scope: CPU (fuel), the size of one linear memory, how many linear
//! memories a store may hold, and how large a component the host will even
//! compile. Out of scope here: wall-clock timeouts (epoch interruption plus
//! a ticker thread), and table / instance counts, which keep wasmtime's own
//! defaults.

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

/// The SSR path (`aris-wasm`, through `tairitsu-ssr`) bounds a component at
/// 100 M fuel; the native host starts from the same number so the two paths
/// cannot drift apart unnoticed. `the_defaults_match_the_ssr_path` pins it.
pub const DEFAULT_FUEL: u64 = 100_000_000;
/// 64 MiB per linear memory — the SSR path's per-memory bound.
pub const DEFAULT_MAX_MEMORY_BYTES: usize = 64 * 1024 * 1024;
/// Two linear memories per store, as on the SSR path.
pub const DEFAULT_MAX_MEMORIES: usize = 2;
/// 8 MiB per component, as on the SSR path.
pub const DEFAULT_MAX_COMPONENT_BYTES: usize = 8 * 1024 * 1024;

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
    /// present key overrides one default; an unknown key or a value that is
    /// not a positive integer is rejected naming the key.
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
                "fuel" => limits.fuel = Some(positive(v, "fuel")? as u64),
                "max_memory_bytes" => limits.max_memory_bytes = positive(v, "max_memory_bytes")?,
                "max_memories" => limits.max_memories = positive(v, "max_memories")?,
                "max_component_bytes" => {
                    limits.max_component_bytes = positive(v, "max_component_bytes")?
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

    /// The store-level limiter wasmtime consults on every memory growth.
    pub(crate) fn store_limits(&self) -> wasmtime::StoreLimits {
        wasmtime::StoreLimitsBuilder::new()
            .memory_size(self.max_memory_bytes)
            .memories(self.max_memories)
            .build()
    }

    /// Apply these bounds to a freshly created store: the growth limiter,
    /// then the fuel. Fuel is refused — naming the number — when the engine
    /// was not configured with `Config::consume_fuel(true)`; a requested
    /// limit is never silently dropped.
    pub(crate) fn apply_to(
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
    pub(crate) fn check_component_size(&self, len: usize) -> anyhow::Result<()> {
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

/// A TOML value that must be a positive integer.
fn positive(v: &toml::Value, key: &str) -> Result<usize, String> {
    let n = v
        .as_integer()
        .filter(|n| *n > 0)
        .ok_or_else(|| format!("`limits.{key}` must be a positive integer"))?;
    usize::try_from(n).map_err(|_| format!("`limits.{key}` is too large"))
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

    #[test]
    fn an_unknown_limit_is_rejected_naming_it() {
        let v: toml::Value = toml::from_str("[limits]\ntimeout_ms = 3\n").unwrap();
        let err = Limits::from_manifest(&v).unwrap_err();
        assert!(err.contains("unknown limit `timeout_ms`"), "{err}");
    }

    #[test]
    fn limits_that_are_not_positive_integers_are_rejected() {
        for text in [
            "[limits]\nfuel = 0\n",
            "[limits]\nfuel = -1\n",
            "[limits]\nmax_memory_bytes = \"big\"\n",
            "[limits]\nmax_memories = 1.5\n",
            "limits = 3\n",
            "limits = \"none\"\n",
        ] {
            let v: toml::Value = toml::from_str(text).unwrap();
            let err = Limits::from_manifest(&v).unwrap_err();
            assert!(!err.is_empty(), "{text:?} must be rejected");
        }
        // And the two non-table shapes say so.
        for text in ["limits = 3\n", "limits = \"none\"\n"] {
            let v: toml::Value = toml::from_str(text).unwrap();
            let err = Limits::from_manifest(&v).unwrap_err();
            assert!(err.contains("must be a table"), "{text:?}: {err}");
        }
    }
}
