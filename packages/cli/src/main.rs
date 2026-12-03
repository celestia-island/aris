//! `aris-cli` binary entry.
use anyhow::{Context, bail};
use std::path::PathBuf;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let cmd = args.next().unwrap_or_default();
    match cmd.as_str() {
        "pack" => {
            let app_dir = args
                .next()
                .map(PathBuf::from)
                .context("usage: aris-cli pack <app-dir> <out-dir>")?;
            let out_dir = args
                .next()
                .map(PathBuf::from)
                .context("usage: aris-cli pack <app-dir> <out-dir>")?;
            aris_cli::pack_app::pack(&app_dir, &out_dir)
        }
        other => {
            bail!("unknown command `{other}` (expected: pack)");
        }
    }
}
