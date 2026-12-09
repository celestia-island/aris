//! The `app.toml` application manifest (P7 slice 1).
//!
//! An app declares its identity (name / version), its entry (the component
//! WASM path), the capabilities it needs (checked against the host's
//! [`Capabilities`]), an optional icon path, and optionally the execution
//! bounds it asks for (a `[limits]` table, see [`crate::limits::Limits`]).
//! Parsing fails naming the first unknown capability, the same semantics
//! as the capability gate. An unknown `[limits]` key is likewise rejected
//! by name (see [`crate::limits::Limits::from_manifest`]), and the rest of
//! the gate holds when the component is instantiated:
//! a component that imports an interface the host does not serve fails
//! instantiation naming the interface.

use crate::host::Capabilities;
use std::collections::BTreeSet;

/// The declared application, parsed from `app.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppManifest {
    pub name: String,
    pub version: String,
    /// Path to the component WASM (relative to the manifest).
    pub entry: String,
    /// Declared capability names. Unknown names fail parsing.
    pub capabilities: BTreeSet<String>,
    /// Optional icon path.
    pub icon: Option<String>,
    /// Execution bounds: the defaults, overridden key by key by an optional
    /// `[limits]` table.
    pub limits: crate::limits::Limits,
}

/// Capability names this host understands.
pub const KNOWN_CAPABILITIES: [&str; 4] = ["fetch", "clock", "random", "storage"];

impl AppManifest {
    /// Parse from TOML text. Unknown capability names are rejected with the
    /// offending name in the error.
    pub fn parse(toml_text: &str) -> Result<Self, String> {
        let value: toml::Value =
            toml::from_str(toml_text).map_err(|e| format!("invalid TOML: {e}"))?;
        let name = value
            .get("name")
            .and_then(|v| v.as_str())
            .ok_or("missing `name`")?
            .to_string();
        let version = value
            .get("version")
            .and_then(|v| v.as_str())
            .ok_or("missing `version`")?
            .to_string();
        let entry = value
            .get("entry")
            .and_then(|v| v.as_str())
            .ok_or("missing `entry`")?
            .to_string();
        let icon = value
            .get("icon")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let mut capabilities = BTreeSet::new();
        if let Some(caps_value) = value.get("capabilities") {
            let caps = caps_value
                .as_array()
                .ok_or_else(|| "`capabilities` must be an array of strings".to_string())?;
            for cap in caps {
                let name = cap
                    .as_str()
                    .ok_or("capabilities[] entries must be strings")?;
                if !KNOWN_CAPABILITIES.contains(&name) {
                    return Err(format!(
                        "unknown capability `{name}` (known: {})",
                        KNOWN_CAPABILITIES.join(", ")
                    ));
                }
                capabilities.insert(name.to_string());
            }
        }
        // Every limit in the table overrides one default; an absent table
        // leaves all of them. An unknown key is refused by name; a
        // non-table `limits` is refused with the shape it wanted.
        let limits = crate::limits::Limits::from_manifest(&value)?.unwrap_or_default();
        Ok(Self {
            name,
            version,
            entry,
            capabilities,
            icon,
            limits,
        })
    }

    /// The host capability set this manifest requires.
    pub fn required_capabilities(&self) -> Capabilities {
        Capabilities {
            fetch: self.capabilities.contains("fetch"),
            clock: self.capabilities.contains("clock"),
            random: self.capabilities.contains("random"),
            storage: self.capabilities.contains("storage"),
            // WASI knobs are capability-gated too (the stdio/env/preopen
            // fields added in the provider slice); the manifest's
            // capability list is a fetch/clock/random string set and does
            // not carry WASI knobs yet, so they stay off here.
            stdio: false,
            env: false,
            preopen: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_manifest_parses() {
        let m = AppManifest::parse(
            r#"
name = "hello"
version = "0.1.0"
entry = "app.wasm"
icon = "icon.png"
capabilities = ["fetch", "clock", "random"]
"#,
        )
        .unwrap();
        assert_eq!(m.name, "hello");
        assert_eq!(m.version, "0.1.0");
        assert_eq!(m.entry, "app.wasm");
        assert_eq!(m.icon.as_deref(), Some("icon.png"));
        let caps = m.required_capabilities();
        assert!(caps.fetch && caps.clock && caps.random);
    }

    #[test]
    fn an_empty_capability_list_maps_to_core_only() {
        let m = AppManifest::parse("name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\n").unwrap();
        assert!(m.capabilities.is_empty());
        let caps = m.required_capabilities();
        assert!(!caps.fetch && !caps.clock && !caps.random);
    }

    #[test]
    fn an_unknown_capability_fails_naming_it() {
        // `storage` became a known capability (P0-6); use a name that is
        // still unknown so the rejection path stays covered.
        let err = AppManifest::parse(
            "name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\ncapabilities = [\"bluetooth\"]\n",
        )
        .unwrap_err();
        assert!(
            err.contains("unknown capability `bluetooth`"),
            "must name the offending capability: {err}"
        );
    }

    #[test]
    fn a_wrong_typed_capabilities_field_fails() {
        // R2's S2: a string / integer / table must NOT be silently parsed
        // as an empty capability set.
        for text in [
            "name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\ncapabilities = \"fetch\"\n",
            "name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\ncapabilities = 3\n",
            "name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\n[capabilities]\nfetch = true\n",
        ] {
            let err = AppManifest::parse(text).unwrap_err();
            assert!(
                err.contains("`capabilities` must be an array"),
                "wrong-typed capabilities must fail: {err}"
            );
        }
    }

    /// A bad `[limits]` table fails `parse` itself, naming the key — the
    /// manifest is the level a caller sees, so the rejection must surface
    /// here and not only inside `Limits::from_manifest`.
    #[test]
    fn a_bad_limits_table_fails_the_manifest_naming_the_key() {
        for text in [
            "name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\n[limits]\ntimeout_ms = 3\n",
            "name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\n[limits]\nfuel = 0\n",
            "name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\nlimits = 3\n",
        ] {
            let err = AppManifest::parse(text).expect_err("a bad [limits] table must fail");
            assert!(
                err.to_lowercase().contains("limit"),
                "the error must name the limit: {err}"
            );
        }
        let named = AppManifest::parse(
            "name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\n[limits]\ntimeout_ms = 3\n",
        )
        .unwrap_err();
        assert!(
            named.contains("timeout_ms"),
            "must name the unknown key: {named}"
        );
    }

    /// The `[limits]` table reaches `AppManifest::limits`; an absent table
    /// leaves the defaults.
    #[test]
    fn a_limits_table_reaches_the_manifest() {
        let with = AppManifest::parse(
            "name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\n[limits]\nfuel = 7\nmax_memories = 1\n",
        )
        .unwrap();
        assert_eq!(with.limits.fuel, Some(7));
        assert_eq!(with.limits.max_memories, 1);
        assert_eq!(
            with.limits.max_memory_bytes,
            crate::limits::DEFAULT_MAX_MEMORY_BYTES
        );
        let without =
            AppManifest::parse("name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\n").unwrap();
        assert_eq!(without.limits, crate::limits::Limits::default());
    }

    #[test]
    fn missing_fields_fail_naming_the_field() {
        assert_eq!(
            AppManifest::parse("version = \"1\"\nentry = \"a.wasm\"").unwrap_err(),
            "missing `name`"
        );
        assert_eq!(
            AppManifest::parse("name = \"a\"\nentry = \"a.wasm\"").unwrap_err(),
            "missing `version`"
        );
        assert_eq!(
            AppManifest::parse("name = \"a\"\nversion = \"1\"").unwrap_err(),
            "missing `entry`"
        );
    }
}
