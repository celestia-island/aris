//! `aris-cli` — the app packaging command line.
pub mod pack_app {
    use anyhow::{Context, bail};
    use aris_host::manifest::AppManifest;
    use sha2::{Digest, Sha256};
    use std::path::Path;

    pub fn sha256_hex(bytes: &[u8]) -> String {
        let mut h = Sha256::new();
        h.update(bytes);
        format!("{:x}", h.finalize())
    }

    /// Pack an app directory: read + validate `app.toml`, verify the entry
    /// WASM exists, and write a bundle directory containing the manifest,
    /// the entry, and a `PACKED` checksum file.
    pub fn pack(app_dir: &Path, out_dir: &Path) -> anyhow::Result<()> {
        let manifest_path = app_dir.join("app.toml");
        let manifest_text = std::fs::read_to_string(&manifest_path)
            .with_context(|| format!("reading {}", manifest_path.display()))?;
        let manifest = AppManifest::parse(&manifest_text)
            .map_err(|e| anyhow::anyhow!("invalid {}: {e}", manifest_path.display()))?;

        let entry_path = app_dir.join(&manifest.entry);
        if !entry_path.exists() {
            bail!(
                "entry `{}` (from app.toml) does not exist in {}",
                manifest.entry,
                app_dir.display()
            );
        }
        let entry_bytes = std::fs::read(&entry_path)?;
        if entry_bytes.len() < 4 || &entry_bytes[..4] != b"\0asm" {
            bail!("entry `{}` is not a WASM binary", entry_path.display());
        }

        let mut files: Vec<(String, Vec<u8>)> = vec![
            ("app.toml".to_string(), manifest_text.into_bytes()),
            (manifest.entry.clone(), entry_bytes),
        ];
        if let Some(icon) = &manifest.icon {
            let icon_path = app_dir.join(icon);
            if !icon_path.exists() {
                bail!("icon `{icon}` (from app.toml) does not exist");
            }
            files.push((icon.clone(), std::fs::read(&icon_path)?));
        }

        std::fs::create_dir_all(out_dir)
            .with_context(|| format!("creating {}", out_dir.display()))?;
        let mut checksums = String::new();
        for (rel, bytes) in &files {
            let dst = out_dir.join(rel);
            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&dst, bytes)?;
            checksums.push_str(&format!("{}  {}\n", sha256_hex(bytes), rel));
        }
        std::fs::write(out_dir.join("PACKED"), checksums)?;
        Ok(())
    }
}
