//! `cargo xtask` — automação do monorepo SORAOS.
//!
//! Tudo é orquestrado com `std::process::Command` (sem artifact deps/bindeps).

mod apps;
mod core;
mod sysimg;

use std::path::PathBuf;
use std::process::{Command, ExitCode};

use anyhow::{Result, bail};

const HELP: &str = "\
uso: cargo xtask <comando> [args]

Core (kernel próprio):
  kernel                 compila o kernel (x86_64-unknown-none)
  image                  gera as imagens UEFI/BIOS, a sysimg e o disco de rascunho
  qemu [uefi|bios]       executa no QEMU com janela (padrão: uefi)
  gates [uefi|bios|all]  executa no QEMU sem janela e verifica core/gates.txt

Apps / Linux Edition:
  app <nome>             compila apps/<nome> para wasm e gera o componente
  run-app <nome>         compila o app e executa com o sorad

Geral:
  test                   testes (host-common, sorad/conformance A0, xtask) + gates all
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xtask: erro: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> Result<()> {
    let cmd = args.first().map(String::as_str).unwrap_or("help");
    let arg1 = args.get(1).map(String::as_str);
    match cmd {
        "kernel" => core::build_kernel().map(|_| ()),
        "image" => core::build_images().map(|_| ()),
        "qemu" => core::qemu(core::Firmware::parse(arg1.unwrap_or("uefi"))?, true),
        "gates" => match arg1.unwrap_or("all") {
            "all" => {
                core::gates(core::Firmware::Uefi)?;
                core::gates(core::Firmware::Bios)
            }
            fw => core::gates(core::Firmware::parse(fw)?),
        },
        "app" => apps::build(required(arg1, "nome do app")?).map(|_| ()),
        "run-app" => apps::run(required(arg1, "nome do app")?),
        "test" => {
            cargo(&["test", "-p", "sora-host-common", "-p", "sorad", "-p", "xtask"])?;
            core::gates(core::Firmware::Uefi)?;
            core::gates(core::Firmware::Bios)
        }
        "help" | "-h" | "--help" => {
            print!("{HELP}");
            Ok(())
        }
        other => bail!("comando desconhecido: {other}\n\n{HELP}"),
    }
}

fn required<'a>(v: Option<&'a str>, what: &str) -> Result<&'a str> {
    v.ok_or_else(|| anyhow::anyhow!("faltou o argumento: {what}"))
}

/// Raiz do repositório.
pub fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask fica dentro do repositório")
        .to_path_buf()
}

/// Executa `cargo <args>` na raiz e falha se o comando falhar.
pub fn cargo(args: &[&str]) -> Result<()> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    status(Command::new(cargo).args(args).current_dir(root()))
}

pub fn status(cmd: &mut Command) -> Result<()> {
    eprintln!("xtask: $ {cmd:?}");
    let st = cmd.status()?;
    if !st.success() {
        bail!("comando falhou ({st}): {cmd:?}");
    }
    Ok(())
}
