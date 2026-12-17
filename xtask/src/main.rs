//! `cargo xtask` — automação do monorepo SORAOS.
//!
//! Tudo é orquestrado com `std::process::Command` (sem artifact deps/bindeps).

mod apps;
mod core;
mod image;
mod netserve;
mod qemu;
mod uefi;
mod install;
mod sysimg;
mod tls;
mod update;
mod venus;

use std::path::PathBuf;
use std::process::{Command, ExitCode};

use anyhow::{Result, bail};

const HELP: &str = "\
uso: cargo xtask <comando> [args]

Core (kernel próprio):
  kernel                 compila o kernel (x86_64-unknown-none)
  image                  gera as imagens UEFI/BIOS, a sysimg e o disco de rascunho
  qemu [uefi|bios]       executa no QEMU com janela (padrão: uefi)
  desktop [uefi|bios]    só para ver: sem gates, direto no desktop, com /data persistente
                         (`--sem-janela` roda sem janela)
  hw [uefi|bios]         QEMU como um PC comum (sem virtio): o caminho de um PC de verdade
  gates [uefi|bios|all|hw]  executa no QEMU sem janela e verifica kernel/gates.txt
                         (hw: perfil hardware, kernel/gates-hw.txt)
  reset-data             recria (apaga!) o disco de dados FAT32 de /data

Apps / Linux Edition:
  app <nome>             compila apps/<nome> para wasm e gera o componente
  run-app <nome> [args]  compila o app e executa com o sorad (args vão para o sorad,
                         ex.: --frames target/frames)

Geral:
  test                   testes (host-common, sorad, xtask, fat32, ext4, ntfs, parts, appvm,
                         gpu, fuzz curto) + gates all + gates hw
  update-test [uefi|bios]
                         C9: boots encadeados sobre um disco A/B — instala, recusa
                         (chave, hash, versão) e volta sozinho (rollback); gate UPD rollback
  install-test [uefi]    I5f: instala o sistema num disco (como o app `install`), sobe o QEMU só
                         com ele (sem ramdisk) e confere o boot pela GPT e o /data; gate INSTALL boot
  venus-probe [uefi|bios]
                         C8: boot com virtio-gpu-gl-pci,venus=true (abre janela; tenta várias
                         telas GL, ou só SORA_VENUS_DISPLAY) — diz se este QEMU dá Venus
  sysimg-key <semente>   grava assets/keys/release-sysimg.pub (o kernel passa a aceitar só ela)
  fuzz [alvo|all] [n] [semente]
                         fuzzing dos parsers (C10f): n iterações por alvo (padrão 20000);
                         alvos: fat32 ext4 ext2 ntfs parts sysimg elf manifest wire wasm http
                         keys ipc wm. Usa o /bin/appvm de verdade como semente do ELF.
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
        "kernel" => image::build_kernel().map(|_| ()),
        "image" => image::build_images().map(|_| ()),
        "qemu" => qemu::qemu(
            uefi::Firmware::parse(arg1.unwrap_or("uefi"))?,
            true,
            qemu::Profile::Full,
        ),
        "hw" => qemu::qemu(
            uefi::Firmware::parse(arg1.unwrap_or("uefi"))?,
            true,
            qemu::Profile::Hardware,
        ),
        // Só para ver: sem gates, vai direto ao desktop, com /data persistente. `--sem-janela` roda sem
        // janela (para conferir o boot por script).
        "desktop" => qemu::qemu(
            uefi::Firmware::parse(arg1.filter(|a| !a.starts_with("--")).unwrap_or("uefi"))?,
            !args.iter().any(|a| a == "--sem-janela"),
            qemu::Profile::Desktop,
        ),
        "perf" => core::perf(uefi::Firmware::parse(arg1.unwrap_or("uefi"))?),
        "gates" => match arg1.unwrap_or("all") {
            "all" => {
                core::gates(uefi::Firmware::Uefi)?;
                core::gates(uefi::Firmware::Bios)
            }
            "hw" => {
                core::gates_hw(uefi::Firmware::Uefi)?;
                core::gates_hw(uefi::Firmware::Bios)
            }
            fw => core::gates(uefi::Firmware::parse(fw)?),
        },
        "reset-data" => {
            let path = root().join("target/soraos/data-vibe.img");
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
                "-p",
                "sora-ext4",
                "-p",
                "sora-ntfs",
                "-p",
                "sora-parts",
                "-p",
                "sora-fuzz",
                "-p",
                "sora-gpu",
                "-p",
                "sora-sysimg",
                "-p",
                "sora-gfx",
                "-p",
                "sora-ui",
                "-p",
                "sora-proto",
                "-p",
                "sora-wm",
                "-p",
                "sora-compositor",
                "-p",
                "sora-abi",
                "-p",
                "sora-rt",
                "-p",
                "sora-app",
            ])?;
            core::gates(uefi::Firmware::Uefi)?;
            core::gates(uefi::Firmware::Bios)?;
            core::gates_hw(uefi::Firmware::Uefi)?;
            core::gates_hw(uefi::Firmware::Bios)?;
            update::run(uefi::Firmware::Uefi)?;
            install::run(uefi::Firmware::Uefi)
        }
        "install-test" => install::run(uefi::Firmware::parse(arg1.unwrap_or("uefi"))?),
        "update-test" => update::run(uefi::Firmware::parse(arg1.unwrap_or("uefi"))?),
        "venus-probe" => venus::run(uefi::Firmware::parse(arg1.unwrap_or("uefi"))?),
        "sysimg-key" => {
            // Chave pública de release a partir de uma semente (fora do repo).
            let Some(path) = arg1 else {
                bail!("uso: cargo xtask sysimg-key <arquivo-da-semente>");
            };
            let seed = sysimg::seed_from(std::path::Path::new(path))?;
            let out = root().join("assets/keys/release-sysimg.pub");
            std::fs::write(&out, sora_sysimg::public_key(&seed))?;
            eprintln!(
                "xtask: chave pública de release em {} — o kernel passa a aceitar só ela; assine com SORA_SYSIMG_SEED={path}",
                out.display()
            );
            Ok(())
        }
        "fuzz" => {
            // O ELF real do runtime de apps entra como semente do alvo `elf`.
            let (_, elf) = apps::runtime_elf()?;
            let seed = root().join("target/fuzz-seeds/appvm");
            std::fs::create_dir_all(seed.parent().unwrap())?;
            std::fs::write(&seed, elf)?;
            let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
            let target = arg1.unwrap_or("all");
            let iters = args.get(2).map(String::as_str).unwrap_or("20000");
            let mut cmd = Command::new(cargo);
            cmd.args([
                "run",
                "-p",
                "sora-fuzz",
                "--profile",
                "fuzz",
                "--",
                target,
                iters,
            ])
            .args(args.get(3))
            .env("SORA_FUZZ_ELF", &seed)
            .current_dir(root());
            status(&mut cmd)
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
