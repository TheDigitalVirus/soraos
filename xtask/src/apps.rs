//! Build de apps WASM e execução na Linux Edition.

use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result, bail};
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

use crate::{root, status};

const APP_TARGET: &str = "wasm32-unknown-unknown";

/// Compila `apps/<name>` e gera `target/apps/<name>/<name>.wasm` (componente)
/// + `app.toml`. Retorna o diretório do app pronto.
pub fn build(name: &str) -> Result<PathBuf> {
    let app_dir = root().join("apps").join(name);
    if !app_dir.join("Cargo.toml").exists() {
        bail!("app não encontrado: {}", app_dir.display());
    }
    let target_dir = root().join("target/apps-build");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    status(
        Command::new(cargo)
            .args(["build", "--release", "--target", APP_TARGET])
            .arg("--manifest-path")
            .arg(app_dir.join("Cargo.toml"))
            .arg("--target-dir")
            .arg(&target_dir)
            .current_dir(root()),
    )?;

    let core_wasm = target_dir
        .join(APP_TARGET)
        .join("release")
        .join(format!("{}.wasm", name.replace('-', "_")));
    let module =
        std::fs::read(&core_wasm).with_context(|| format!("lendo {}", core_wasm.display()))?;
    let component = componentize(module)?;

    let out = root().join("target/apps").join(name);
    std::fs::create_dir_all(&out)?;
    std::fs::write(out.join(format!("{name}.wasm")), component)?;
    std::fs::copy(app_dir.join("app.toml"), out.join("app.toml"))
        .context("o app precisa de um app.toml")?;
    eprintln!("xtask: app pronto em {}", out.display());
    Ok(out)
}

/// Transforma um módulo core (gerado com wit-bindgen) em componente.
///
/// O wit-bindgen já embute os metadados do mundo; reembutimos a partir de
/// `wit/sora-app` para garantir que o app use exatamente a ABI deste repositório.
pub fn componentize(mut module: Vec<u8>) -> Result<Vec<u8>> {
    let mut resolve = Resolve::default();
    let (pkg, _) = resolve.push_dir(root().join("wit/sora-app"))?;
    // `gui-app` inclui `app`: serve para os componentes A0 e A1.
    let world = resolve.select_world(&[pkg], Some("gui-app"))?;
    embed_component_metadata(&mut module, &resolve, world, StringEncoding::UTF8, false)?;
    ComponentEncoder::default()
        .module(&module)?
        .validate(true)
        .encode()
        .context("gerando componente")
}

/// Compila o runtime de apps de ring 3 (`core/appvm-user`, ELF PIE para
/// `x86_64-unknown-none`) e devolve o arquivo para a sysimg (`/bin/appvm`).
pub fn runtime_elf() -> Result<(String, Vec<u8>)> {
    let manifest = root().join("core/appvm-user/Cargo.toml");
    let target_dir = root().join("target/appvm-user");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    status(
        Command::new(cargo)
            .args(["build", "--release", "--target", "x86_64-unknown-none"])
            .arg("--manifest-path")
            .arg(&manifest)
            .arg("--target-dir")
            .arg(&target_dir)
            .current_dir(root()),
    )?;
    let elf = target_dir.join("x86_64-unknown-none/release/appvm");
    let bytes = std::fs::read(&elf).with_context(|| format!("lendo {}", elf.display()))?;
    Ok(("/bin/appvm".to_string(), bytes))
}

/// Componentes da conformance A0 (WAT → componente), para a `sysimg` do Core.
pub fn conformance_a0() -> Result<Vec<(String, Vec<u8>)>> {
    conformance("a0", &["hello", "error", "spin"])
}

/// Componentes da conformance A1 (gráficos e entrada) para a sysimg.
pub fn conformance_a1() -> Result<Vec<(String, Vec<u8>)>> {
    conformance("a1", &["draw", "badpresent", "input"])
}

/// Componentes da conformance A2a (terminal e arquivos) para a sysimg.
pub fn conformance_a2a() -> Result<Vec<(String, Vec<u8>)>> {
    conformance("a2a", &["term", "fs"])
}

/// Componentes da conformance A1c (subconjunto WASI) para a sysimg.
pub fn conformance_a1c() -> Result<Vec<(String, Vec<u8>)>> {
    conformance("a1c", &["wasi", "exit", "exitcode", "pollable"])
}

fn conformance(suite: &str, names: &[&str]) -> Result<Vec<(String, Vec<u8>)>> {
    names
        .iter()
        .map(|name| {
            let wat = root().join(format!("conformance/{suite}/{name}.wat"));
            let module =
                wat::parse_file(&wat).with_context(|| format!("lendo {}", wat.display()))?;
            Ok((
                format!("/conformance/{suite}/{name}.wasm"),
                componentize(module)?,
            ))
        })
        .collect()
}

/// Arquivos de um app pronto (`target/apps/<nome>`) com caminhos de `sysimg`.
pub fn sysimg_files(name: &str) -> Result<Vec<(String, Vec<u8>)>> {
    let dir = build(name)?;
    let mut out = Vec::new();
    for file in ["app.toml".to_string(), format!("{name}.wasm")] {
        out.push((
            format!("/apps/{name}/{file}"),
            std::fs::read(dir.join(&file))?,
        ));
    }
    Ok(out)
}

/// Compila o app e executa com o `sorad`.
pub fn run(name: &str, extra: &[String]) -> Result<()> {
    let dir = build(name)?;
    let mut args = vec!["run", "-p", "sorad", "--", "run", dir.to_str().unwrap()];
    args.extend(extra.iter().map(String::as_str));
    crate::cargo(&args)
}
