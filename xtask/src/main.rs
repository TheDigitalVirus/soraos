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
  hw [uefi|bios]         QEMU como um PC comum (sem virtio): o caminho de um PC de verdade
  gates [uefi|bios|all|hw]  executa no QEMU sem janela e verifica core/gates.txt
                         (hw: perfil hardware, core/gates-hw.txt)
  reset-data             recria (apaga!) o disco de dados FAT32 de /data

Apps / Linux Edition:
  app <nome>             compila apps/<nome> para wasm e gera o componente
  run-app <nome> [args]  compila o app e executa com o sorad (args vão para o sorad,
                         ex.: --frames target/frames)

Geral:
  test                   testes (host-common, sorad, xtask, fat32, appvm) + gates all + gates hw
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
        "qemu" => core::qemu(
            core::Firmware::parse(arg1.unwrap_or("uefi"))?,
            true,
            core::Profile::Full,
        ),
        "hw" => core::qemu(
            core::Firmware::parse(arg1.unwrap_or("uefi"))?,
            true,
            core::Profile::Hardware,
        ),
        "gates" => match arg1.unwrap_or("all") {
            "all" => {
                core::gates(core::Firmware::Uefi)?;
                core::gates(core::Firmware::Bios)
            }
            "hw" => {
                core::gates_hw(core::Firmware::Uefi)?;
                core::gates_hw(core::Firmware::Bios)
            }
            fw => core::gates(core::Firmware::parse(fw)?),
        },
        "reset-data" => {
            let path = root().join("target/soraos/data.img");
            std::fs::create_dir_all(path.parent().unwrap())?;
            sysimg::data(&path, true)?;
            eprintln!("xtask: disco de dados recriado em {}", path.display());
            Ok(())
        }
        "app" => apps::build(required(arg1, "nome do app")?).map(|_| ()),
        "run-app" => apps::run(required(arg1, "nome do app")?, &args[2..]),
        "test" => {
            cargo(&[
                "test",
                "-p",
                "sora-host-common",
                "-p",
                "sorad",
                "-p",
                "xtask",
                "-p",
                "sora-fat32",
                "-p",
                "sora-appvm",
            ])?;
            core::gates(core::Firmware::Uefi)?;
            core::gates(core::Firmware::Bios)?;
            core::gates_hw(core::Firmware::Uefi)?;
            core::gates_hw(core::Firmware::Bios)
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
