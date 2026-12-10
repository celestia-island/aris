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
    /// Declared resources (P0-7): name → (source, sha256). An empty list
    /// means the app loads no resources.
    pub resources: Vec<ResourceDecl>,
}

/// One declared resource (P0-7): a name, its source path (relative to the
/// manifest), and its SHA-256 digest. The digest is REQUIRED — a resource
/// without one cannot be verified after load, so the manifest refuses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceDecl {
    pub name: String,
    pub source: String,
    pub sha256: String,
}

/// Capability names this host understands.
pub const KNOWN_CAPABILITIES: [&str; 5] = ["fetch", "clock", "random", "storage", "preopen"];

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
        // P0-7: the optional [[resources]] array. Each entry needs name,
        // source and sha256 — a missing field is refused naming the entry,
        // and the digest must be 64 hex characters (a SHA-256 hex encoding).
        let mut resources = Vec::new();
        if let Some(res_value) = value.get("resources") {
            let entries = res_value
                .as_array()
                .ok_or_else(|| "`resources` must be an array of tables".to_string())?;
            for (i, entry) in entries.iter().enumerate() {
                let table = entry
                    .as_table()
                    .ok_or_else(|| format!("resources[{i}] must be a table"))?;
                let name = table
                    .get("name")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| format!("resources[{i}] is missing `name`"))?
                    .to_string();
                let source = table
                    .get("source")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| format!("resources[{i}] is missing `source`"))?
                    .to_string();
                let sha256 = table
                    .get("sha256")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| format!("resources[{i}] is missing `sha256`"))?
                    .to_string();
                if sha256.len() != 64 || !sha256.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Err(format!(
                        "resources[{i}] (`{name}`) sha256 must be 64 hex characters, got {sha256}"
                    ));
                }
                if resources.iter().any(|r: &ResourceDecl| r.name == name) {
                    return Err(format!("duplicate resource name `{name}` (entry {i})"));
                }
                resources.push(ResourceDecl {
                    name,
                    source,
                    sha256,
                });
            }
        }
        Ok(Self {
            name,
            version,
            entry,
            capabilities,
            icon,
            limits,
            resources,
        })
    }

    /// The host capability set this manifest requires.
    pub fn required_capabilities(&self) -> Capabilities {
        Capabilities {
            fetch: self.capabilities.contains("fetch"),
            clock: self.capabilities.contains("clock"),
            random: self.capabilities.contains("random"),
            storage: self.capabilities.contains("storage"),
            preopen: self.capabilities.contains("preopen"),
            stdio: false,
            env: false,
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

    /// P0-7: the resources table parses into declared entries with their
    /// digests; every required field is checked by name.
    #[test]
    fn a_resources_table_parses_with_digests() {
        let m = AppManifest::parse(
            "name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\n\n[[resources]]\nname = \"font\"\nsource = \"fonts/main.ttf\"\nsha256 = \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\n\n[[resources]]\nname = \"cfg\"\nsource = \"cfg.json\"\nsha256 = \"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"\n",
        )
        .unwrap();
        assert_eq!(m.resources.len(), 2);
        assert_eq!(m.resources[0].name, "font");
        assert_eq!(m.resources[0].source, "fonts/main.ttf");
        assert_eq!(m.resources[0].sha256, "a".repeat(64));
        assert_eq!(m.resources[1].name, "cfg");
    }

    /// P0-7 negative control: a resource entry missing its digest is
    /// refused naming the entry index.
    #[test]
    fn a_resource_without_a_digest_is_refused() {
        let err = AppManifest::parse(
            "name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\n\n[[resources]]\nname = \"font\"\nsource = \"fonts/main.ttf\"\n",
        )
        .unwrap_err();
        assert!(
            err.contains("resources[0] is missing `sha256`"),
            "must name the entry and field: {err}"
        );
    }

    /// P0-7 negative control: a non-hex or wrong-length digest is refused.
    #[test]
    fn a_resource_with_a_bad_digest_is_refused() {
        let err = AppManifest::parse(
            "name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\n\n[[resources]]\nname = \"font\"\nsource = \"f.ttf\"\nsha256 = \"not-a-digest\"\n",
        )
        .unwrap_err();
        assert!(
            err.contains("64 hex characters"),
            "must name the shape: {err}"
        );
    }

    /// P0-7 negative control: a DUPLICATE resource name is refused naming
    /// it (`MUT:duplicate-name`: the refusal dropped, so two entries
    /// silently collapse into one).
    #[test]
    fn a_duplicate_resource_name_is_refused() {
        let err = AppManifest::parse(
            "name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\n\n[[resources]]\nname = \"font\"\nsource = \"a.ttf\"\nsha256 = \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\n\n[[resources]]\nname = \"font\"\nsource = \"b.ttf\"\nsha256 = \"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"\n",
        )
        .unwrap_err();
        assert!(
            err.contains("duplicate resource name `font`"),
            "must name the duplicate: {err}"
        );
    }

    /// P0-7: an absent resources table means no resources.
    #[test]
    fn an_absent_resources_table_means_none() {
        let m = AppManifest::parse("name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\n").unwrap();
        assert!(m.resources.is_empty());
    }

    /// The `[limits]` table reaches `AppManifest::limits`; an absent table
    /// leaves the defaults.
    #[test]
    /// P0(6) preopen capability: a manifest declaring `preopen` reaches the
    /// Capabilities struct.
    #[test]
    fn a_preopen_capability_reaches_the_manifest() {
        let m = AppManifest::parse(
            "name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\ncapabilities = [\"preopen\"]\n",
        )
        .unwrap();
        assert!(
            m.required_capabilities().preopen,
            "preopen must be declarable via the manifest"
        );
    }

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
