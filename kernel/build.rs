//! Chave pública da `sysimg` embutida no kernel (C9): a de release, se
//! `assets/keys/release-sysimg.pub` existir; senão a de teste.

use std::path::PathBuf;

fn main() {
    let keys = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../assets/keys");
    println!("cargo:rerun-if-changed={}", keys.display());
    let release = keys.join("release-sysimg.pub");
    let (file, name) = if release.exists() {
        (release, "release")
    } else {
        (keys.join("test-sysimg.pub"), "teste")
    };
    println!("cargo:rerun-if-changed={}", file.display());
    let key = std::fs::read(&file).unwrap_or_else(|e| panic!("lendo {}: {e}", file.display()));
    assert_eq!(key.len(), 32, "{} precisa ter 32 bytes", file.display());
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("sysimg_key.rs");
    std::fs::write(
        out,
        format!(
            "/// Chaves aceitas na assinatura da sysimg.\npub const SYSIMG_KEYS: &[[u8; 32]] = &[{key:?}];\n/// Qual chave (\"teste\" ou \"release\").\npub const SYSIMG_KEY_NAME: &str = \"{name}\";\n"
        ),
    )
    .unwrap();
}
