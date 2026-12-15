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

/// Compila o runtime de apps de ring 3 (`user/appvm`, ELF PIE para
/// `x86_64-unknown-none`) e devolve o arquivo para a sysimg (`/bin/appvm`).
pub fn runtime_elf() -> Result<(String, Vec<u8>)> {
    let manifest = root().join("user/appvm/Cargo.toml");
    let target_dir = root().join("target/appvm-user");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    status(
        Command::new(cargo)
            .args(["build", "--release", "--target", "x86_64-unknown-none"])
            .arg("--manifest-path")
            .arg(&manifest)
            .arg("--target-dir")
            .arg(&target_dir)
            // W^X (C10d): código e dados em páginas separadas (o kernel
            // recusa um ELF com página gravável e executável).
            .env(
                "CARGO_TARGET_X86_64_UNKNOWN_NONE_RUSTFLAGS",
                "-C link-arg=-zseparate-code",
            )
            .current_dir(root()),
    )?;
    let elf = target_dir.join("x86_64-unknown-none/release/appvm");
    let bytes = std::fs::read(&elf).with_context(|| format!("lendo {}", elf.display()))?;
    Ok(("/bin/appvm".to_string(), bytes))
}

/// Compila o compositor de ring 3 (`user/compositor`, ELF para `x86_64-unknown-none`) e
/// devolve o arquivo para a sysimg (`/bin/compd`).
pub fn compositor_elf() -> Result<(String, Vec<u8>)> {
    let manifest = root().join("user/compositor/Cargo.toml");
    let target_dir = root().join("target/compositor-user");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    status(
        Command::new(cargo)
            .args(["build", "--release", "--target", "x86_64-unknown-none"])
            .arg("--manifest-path")
            .arg(&manifest)
            .arg("--target-dir")
            .arg(&target_dir)
            .env(
                "CARGO_TARGET_X86_64_UNKNOWN_NONE_RUSTFLAGS",
                "-C link-arg=-zseparate-code",
            )
            .current_dir(root()),
    )?;
    let elf = target_dir.join("x86_64-unknown-none/release/compd");
    let bytes = std::fs::read(&elf).with_context(|| format!("lendo {}", elf.display()))?;
    Ok(("/bin/compd".to_string(), bytes))
}

/// Compila um binário de ring 3 com o runtime wasmtime: alvo próprio (SSE2, float em hardware) com
/// `-Zbuild-std`, porque o wasmtime só carrega código nativo se o runtime usar a mesma ABI de ponto
/// flutuante do Cranelift. O arquivo do alvo se chama `x86_64-unknown-none.json` para o wasmtime
/// reconhecer o triplo. Devolve o ELF.
fn build_aot_ring3(manifest: &str, target_dir: &str, bin: &str, features: &[&str]) -> Result<Vec<u8>> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let spec = root().join("user/aot/target-spec/x86_64-unknown-none.json");
    let target_dir = root().join(target_dir);
    let mut cmd = Command::new(cargo);
    cmd.args(["build", "--release", "-Zjson-target-spec"])
        .arg("--target")
        .arg(&spec)
        .args([
            "-Zbuild-std=core,alloc,compiler_builtins",
            "-Zbuild-std-features=compiler-builtins-mem",
        ])
        .arg("--manifest-path")
        .arg(root().join(manifest))
        .arg("--target-dir")
        .arg(&target_dir)
        .env(
            "CARGO_TARGET_X86_64_UNKNOWN_NONE_RUSTFLAGS",
            "-C link-arg=-zseparate-code",
        )
        .current_dir(root());
    if !features.is_empty() {
        cmd.arg("--features").arg(features.join(","));
    }
    status(&mut cmd)?;
    let elf = target_dir.join(format!("x86_64-unknown-none/release/{bin}"));
    std::fs::read(&elf).with_context(|| format!("lendo {}", elf.display()))
}

/// Motor que compila `.cwasm`: a configuração de `sora-aotcfg` (a mesma do runtime de ring 3).
fn aot_engine() -> Result<wasmtime::Engine> {
    let mut config = sora_aotcfg::config();
    // O runtime de ring 3 não tem o modelo de componentes (o wasmtime recusa um `.cwasm` que o use).
    config.wasm_component_model(false);
    config
        .target(sora_aotcfg::TARGET)
        .map_err(|e| anyhow::anyhow!("alvo do .cwasm: {e}"))?;
    wasmtime::Engine::new(&config).map_err(|e| anyhow::anyhow!("engine: {e}"))
}

/// Compila (AOT) o módulo core de um componente de app para um `.cwasm`.
pub fn aot_compile(component: &[u8]) -> Result<Vec<u8>> {
    let module = sora_appvm::main_module(component)
        .map_err(|e| anyhow::anyhow!("extraindo o módulo core: {e:?}"))?;
    aot_engine()?
        .precompile_module(module)
        .map_err(|e| anyhow::anyhow!("compilando o .cwasm: {e}"))
}

/// Runtime de apps de ring 3 com wasmtime (`/bin/appvm-aot`): carrega os `.cwasm` da sysimg.
pub fn runtime_aot_elf() -> Result<(String, Vec<u8>)> {
    let bytes = build_aot_ring3("user/appvm/Cargo.toml", "target/appvm-aot", "appvm", &["aot"])?;
    Ok(("/bin/appvm-aot".to_string(), bytes))
}

/// Compila a sonda da W1 (`user/aot`) e o `.cwasm` dela (wasmtime/Cranelift, AOT) para a sysimg:
/// `/bin/aotprobe` e `/w1/probe.cwasm`.
pub fn w1_files() -> Result<Vec<(String, Vec<u8>)>> {
    let bytes = build_aot_ring3("user/aot/Cargo.toml", "target/aot-user", "aotprobe", &[])?;
    let wat = root().join("conformance/w1/probe.wat");
    let wasm = wat::parse_file(&wat).with_context(|| format!("lendo {}", wat.display()))?;
    let cwasm = aot_engine()?
        .precompile_module(&wasm)
        .map_err(|e| anyhow::anyhow!("compilando o .cwasm: {e}"))?;
    Ok(vec![
        ("/bin/aotprobe".to_string(), bytes),
        ("/w1/probe.cwasm".to_string(), cwasm),
    ])
}

/// Componentes da conformance A0 (WAT → componente), para a `sysimg` do Core.
pub fn conformance_a0() -> Result<Vec<(String, Vec<u8>)>> {
    conformance("a0", &["hello", "error", "spin"])
}

/// Conformance U0 para a sysimg: fluxos padrão (`stdio`) e o pai de `exitcode`,
/// com os filhos instalados como apps `conf-ok0`, `conf-exit3` e `conf-falha`.
pub fn conformance_u0() -> Result<Vec<(String, Vec<u8>)>> {
    let mut files = conformance("u0", &["stdio", "exitcode", "pipe", "pipe_perf", "files"])?;
    for app in ["ok0", "exit3", "falha"] {
        let wat = root().join(format!("conformance/u0/child_{app}.wat"));
        let module = wat::parse_file(&wat).with_context(|| format!("lendo {}", wat.display()))?;
        files.push((
            format!("/apps/conf-{app}/app.toml"),
            format!("name = \"conf-{app}\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = []\n")
                .into_bytes(),
        ));
        files.push((format!("/apps/conf-{app}/conf-{app}.wasm"), componentize(module)?));
    }
    // `pipe_perf` (PERF pipe) lança `conf-flood`, que escreve 16 MiB na saída padrão.
    {
        let wat = root().join("conformance/u0/flood.wat");
        let module = wat::parse_file(&wat).with_context(|| format!("lendo {}", wat.display()))?;
        files.push((
            "/apps/conf-flood/app.toml".into(),
            b"name = \"conf-flood\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"term\"]\n".to_vec(),
        ));
        files.push(("/apps/conf-flood/conf-flood.wasm".into(), componentize(module)?));
    }
    // `pipe` liga os fluxos de `conf-stdio` (o próprio `stdio.wat`, capability `term`).
    files.push((
        "/apps/conf-stdio/app.toml".into(),
        b"name = \"conf-stdio\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"term\"]\n".to_vec(),
    ));
    let wat = root().join("conformance/u0/stdio.wat");
    let module = wat::parse_file(&wat).with_context(|| format!("lendo {}", wat.display()))?;
    files.push(("/apps/conf-stdio/conf-stdio.wasm".into(), componentize(module)?));
    Ok(files)
}

/// Conformance I0 (`proc.kill`, `proc.kill-pid`): os pais `kill` e `killpid` e o filho `conf-loop`
/// (laço infinito) instalado como app.
pub fn conformance_i0() -> Result<Vec<(String, Vec<u8>)>> {
    let mut files = conformance("i0", &["kill", "killpid"])?;
    let wat = root().join("conformance/i0/child_loop.wat");
    let module = wat::parse_file(&wat).with_context(|| format!("lendo {}", wat.display()))?;
    files.push((
        "/apps/conf-loop/app.toml".into(),
        b"name = \"conf-loop\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = []\n".to_vec(),
    ));
    files.push(("/apps/conf-loop/conf-loop.wasm".into(), componentize(module)?));
    Ok(files)
}

/// Componentes da conformance A1 (gráficos e entrada) para a sysimg.
pub fn conformance_a1() -> Result<Vec<(String, Vec<u8>)>> {
    conformance("a1", &["draw", "swap", "fence", "badpresent", "input", "pointer", "swaploop"])
}

/// Conformance A2b para a sysimg: o pai em `/conformance/a2b/parent.wasm` e o
/// filho instalado como o app `child` (`/apps/child`).
/// Conformance A4a para a sysimg: o pai em `/conformance/a4a/parent.wasm` e o
/// filho instalado como o app `pong` (`/apps/pong`).
pub fn conformance_a4a() -> Result<Vec<(String, Vec<u8>)>> {
    let comp = |name: &str| -> Result<Vec<u8>> {
        let wat = root().join(format!("conformance/a4a/{name}.wat"));
        let module = wat::parse_file(&wat).with_context(|| format!("lendo {}", wat.display()))?;
        componentize(module)
    };
    Ok(vec![
        ("/conformance/a4a/parent.wasm".into(), comp("parent")?),
        (
            "/apps/pong/app.toml".into(),
            b"name = \"pong\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"ipc\"]\n"
                .to_vec(),
        ),
        ("/apps/pong/pong.wasm".into(), comp("pong")?),
    ])
}

pub fn conformance_a2b() -> Result<Vec<(String, Vec<u8>)>> {
    let comp = |name: &str| -> Result<Vec<u8>> {
        let wat = root().join(format!("conformance/a2b/{name}.wat"));
        let module = wat::parse_file(&wat).with_context(|| format!("lendo {}", wat.display()))?;
        componentize(module)
    };
    Ok(vec![
        ("/conformance/a2b/parent.wasm".into(), comp("parent")?),
        (
            "/apps/child/app.toml".into(),
            b"name = \"child\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"term\"]\n"
                .to_vec(),
        ),
        ("/apps/child/child.wasm".into(), comp("child")?),
    ])
}

/// Todos os apps em `apps/` (diretórios com `Cargo.toml` e `app.toml`).
pub fn all_apps() -> Result<Vec<String>> {
    let mut names = Vec::new();
    for e in std::fs::read_dir(root().join("apps"))? {
        let e = e?;
        if e.path().join("Cargo.toml").exists() && e.path().join("app.toml").exists() {
            names.push(e.file_name().to_string_lossy().into_owned());
        }
    }
    names.sort();
    Ok(names)
}

/// Componentes da conformance A2a (terminal e arquivos) para a sysimg.
pub fn conformance_a2a() -> Result<Vec<(String, Vec<u8>)>> {
    conformance("a2a", &["term", "fs"])
}

/// Componentes da conformance U0 (fluxos padrão, ADR-028) para a sysimg.

/// Componentes da conformance H1 (`sora:app/handle`) para a sysimg.
pub fn conformance_h1() -> Result<Vec<(String, Vec<u8>)>> {
    let mut files = conformance("h1", &["handle", "transfer", "xfer_parent", "surf_parent"])?;
    // O filho de `xfer_parent` fica instalado como o app `xferchild` (`/apps/xferchild`).
    let child = wat::parse_file(root().join("conformance/h1/xfer_child.wat"))
        .context("lendo xfer_child.wat")?;
    files.push((
        "/apps/xferchild/app.toml".into(),
        b"name = \"xferchild\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"ipc\", \"fs\"]\n"
            .to_vec(),
    ));
    files.push(("/apps/xferchild/xferchild.wasm".into(), componentize(child)?));
    // O filho de `surf_parent` (superfícies emprestadas, só no Core): o app `surfchild`.
    let child = wat::parse_file(root().join("conformance/h1/surf_child.wat"))
        .context("lendo surf_child.wat")?;
    files.push((
        "/apps/surfchild/app.toml".into(),
        b"name = \"surfchild\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"gfx\", \"ipc\"]\n"
            .to_vec(),
    ));
    files.push(("/apps/surfchild/surfchild.wasm".into(), componentize(child)?));
    Ok(files)
}

/// Componentes da conformance A1c (subconjunto WASI) para a sysimg.
pub fn conformance_a1c() -> Result<Vec<(String, Vec<u8>)>> {
    conformance("a1c", &["wasi", "exit", "exitcode", "pollable"])
}

pub fn conformance(suite: &str, names: &[&str]) -> Result<Vec<(String, Vec<u8>)>> {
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
    // W1b: o mesmo app compilado antes para código nativo; o kernel prefere o `.cwasm` (só dentro
    // da sysimg assinada) e o `.wasm` fica de reserva.
    let wasm = std::fs::read(dir.join(format!("{name}.wasm")))?;
    let cwasm = aot_compile(&wasm).with_context(|| format!("compilando o .cwasm de {name}"))?;
    out.push((format!("/apps/{name}/{name}.cwasm"), cwasm));
    Ok(out)
}

/// Compila o app e executa com o `sorad`. Se o app tem a capability `proc`
/// (ex.: o shell), compila todos os apps e aponta `SORA_APPS` para eles.
pub fn run(name: &str, extra: &[String]) -> Result<()> {
    let dir = build(name)?;
    let manifest = std::fs::read_to_string(dir.join("app.toml"))?;
    if manifest.contains("\"proc\"") {
        for app in all_apps()? {
            if app != name {
                build(&app)?;
            }
        }
        // SAFETY (edição 2024): o xtask é de thread única neste ponto.
        unsafe { std::env::set_var("SORA_APPS", root().join("target/apps")) };
    }
    let mut args = vec!["run", "-p", "sorad", "--", "run", dir.to_str().unwrap()];
    args.extend(extra.iter().map(String::as_str));
    crate::cargo(&args)
}
