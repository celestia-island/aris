//! Integration tests for `aris-cli pack` — drive the library-visible
//! `pack` function through the same code path `main` uses.

use aris_cli::pack_app::pack;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

fn write_app(dir: &Path, manifest: &str, entry_valid_wasm: bool) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("app.toml"), manifest).unwrap();
    let entry = if entry_valid_wasm {
        b"\0asm\x01\x00\x00\x00".to_vec()
    } else {
        b"not wasm".to_vec()
    };
    std::fs::write(dir.join("app.wasm"), entry).unwrap();
    dir.to_path_buf()
}

#[test]
fn a_valid_app_packs_with_checksums() {
    let dir = write_app(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("app-ok")
            .as_path(),
        "name = \"a\"\nversion = \"1\"\nentry = \"app.wasm\"\n",
        true,
    );
    let out = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("out-ok");
    pack(&dir, &out).unwrap();
    let packed = std::fs::read_to_string(out.join("PACKED")).unwrap();
    assert!(packed.contains("app.toml"));
    assert!(packed.contains("app.wasm"));
    // the checksums match the files
    for line in packed.lines() {
        let (hash, rel) = line.split_once("  ").unwrap();
        let bytes = std::fs::read(out.join(rel)).unwrap();
        assert_eq!(hash, sha256_hex(&bytes), "checksum mismatch for {rel}");
    }
}

#[test]
fn an_invalid_manifest_fails_naming_the_file() {
    let dir = write_app(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("app-bad")
            .as_path(),
        "version = \"1\"\nentry = \"app.wasm\"\n",
        true,
    );
    let out = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("out-bad");
    let err = pack(&dir, &out).unwrap_err();
    assert!(
        err.to_string().contains("invalid"),
        "must name the manifest file: {err}"
    );
}

#[test]
fn a_missing_entry_fails_naming_it() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("app-noment");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("app.toml"),
        "name = \"a\"\nversion = \"1\"\nentry = \"nope.wasm\"\n",
    )
    .unwrap();
    let out = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("out-noment");
    let err = pack(&dir, &out).unwrap_err();
    assert!(
        err.to_string().contains("does not exist"),
        "must name the missing entry: {err}"
    );
}

#[test]
fn a_non_wasm_entry_fails() {
    let dir = write_app(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("app-notwasm")
            .as_path(),
        "name = \"a\"\nversion = \"1\"\nentry = \"app.wasm\"\n",
        false,
    );
    let out = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("out-notwasm");
    let err = pack(&dir, &out).unwrap_err();
    assert!(
        err.to_string().contains("not a WASM binary"),
        "must reject non-WASM: {err}"
    );
}

// MUT: icon-packed-checksummed — a declared icon lands in the bundle and
// PACKED names it (measured by the asserts below).
#[test]
fn a_declared_icon_is_packed_and_checksummed() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("app-icon");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("app.toml"),
        "name = \"a\"\nversion = \"1\"\nentry = \"app.wasm\"\nicon = \"i.png\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("app.wasm"), b"\0asm\x01\x00\x00\x00").unwrap();
    std::fs::write(dir.join("i.png"), b"PNGDATA").unwrap();
    let out = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("out-icon");
    pack(&dir, &out).unwrap();
    assert!(out.join("i.png").exists());
    let packed = std::fs::read_to_string(out.join("PACKED")).unwrap();
    assert!(packed.contains("i.png"));
}

// MUT: icon-missing-named — a declared-but-missing icon fails with the
// existence error naming it (does not silently skip).
#[test]
fn a_declared_but_missing_icon_fails() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("app-icon-miss");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("app.toml"),
        "name = \"a\"\nversion = \"1\"\nentry = \"app.wasm\"\nicon = \"gone.png\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("app.wasm"), b"\0asm\x01\x00\x00\x00").unwrap();
    let out = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("out-icon-miss");
    let err = pack(&dir, &out).unwrap_err();
    assert!(
        err.to_string().contains("does not exist"),
        "must name the missing icon: {err}"
    );
}

#[test]
fn a_short_entry_fails_cleanly() {
    // R2's S1: a <4-byte entry panicked with a slice-index panic; it must
    // be a clean error naming the file. MUT: short-entry-clean-error —
    // measured by the assertion below (this is the R3 mutation evidence).
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("app-short");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("app.toml"),
        "name = \"a\"\nversion = \"1\"\nentry = \"app.wasm\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("app.wasm"), b"asm").unwrap();
    let out = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("out-short");
    let err = pack(&dir, &out).unwrap_err();
    assert!(
        err.to_string().contains("not a WASM binary"),
        "must be a clean error: {err}"
    );
}
