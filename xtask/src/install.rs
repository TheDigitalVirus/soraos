//! `cargo xtask install-test` (I5f-4): o boot de verdade a partir de um disco instalado.
//!
//! O disco é montado no host com a mesma biblioteca do app `install` (`sora-install`): GPT, ESP
//! (bootloader UEFI, kernel e `boot.json`), a sysimg inteira no slot A, `/data` com as escolhas
//! (inglês, ABNT2, fuso −180) e o controle por último. Depois o QEMU sobe **só com esse disco**,
//! num SATA, sem ramdisk e sem virtio: o firmware UEFI lê a ESP, o bootloader carrega o kernel e o
//! kernel (modo `inst`) acha o volume A/B na GPT (I5e), monta o `/sys` do slot A e o `/data` da
//! partição `SORA-DATA` (I5f-1). Termina com `GATE INSTALL boot ok`.

use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use sora_host_common::settings::{Language, Layout, Prefs};
use sora_install::{Files, Guid, Target};

use crate::image::{self, GENERATION};
use crate::uefi::{self, Firmware};
use crate::root;

/// Disco como arquivo (esparso: só o que o instalador grava ocupa espaço).
struct FileDisk {
    f: std::fs::File,
    sectors: u64,
}

impl Target for FileDisk {
    fn sectors(&self) -> u64 {
        self.sectors
    }
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> sora_install::Result<()> {
        self.f.seek(SeekFrom::Start(lba * 512)).map_err(|_| sora_install::Error::Io)?;
        self.f.read_exact(buf).map_err(|_| sora_install::Error::Io)
    }
    fn write(&mut self, lba: u64, data: &[u8]) -> sora_install::Result<()> {
        self.f.seek(SeekFrom::Start(lba * 512)).map_err(|_| sora_install::Error::Io)?;
        self.f.write_all(data).map_err(|_| sora_install::Error::Io)
    }
}

pub fn run(fw: Firmware) -> Result<()> {
    if !matches!(fw, Firmware::Uefi) {
        bail!("install-test só existe em UEFI (a ESP é parte do que se testa)");
    }
    let images = image::build_images()?;
    let kernel = image::build_kernel()?;
    let dir = root().join("target/soraos/installtest");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;

    // Arquivos da ESP, como o servidor de atualizações os publica (sem ramdisk).
    let boot = dir.join("boot-files");
    bootloader::UefiBoot::new(&kernel)
        .set_boot_config(&bootloader::BootConfig::default())
        .create_pxe_tftp_folder(&boot)
        .context("criando os arquivos de boot")?;
    let efi = std::fs::read(boot.join("bootloader"))?;
    let kernel_bin = std::fs::read(boot.join("kernel-x86_64"))?;
    let json = std::fs::read(boot.join("boot.json"))?;
    let image = std::fs::read(&images.sysimg)?;

    // O disco: instala com a biblioteca do app.
    let disk_path = dir.join("installed.img");
    let sectors = 480 * 2048;
    let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&disk_path)?;
    f.set_len(sectors * 512)?;
    let mut disk = FileDisk { f, sectors };
    let prefs = Prefs { language: Language::En, layout: Layout::BrAbnt2, utc_offset_min: -180, ..Prefs::default() };
    let files = Files { boot_efi: &efi, kernel: &kernel_bin, boot_json: &json };
    let report = sora_install::install(&mut disk, &files, &image, &prefs, Guid::parse("50524153-4F43-4E4F-4600-0000000000F5"))
        .map_err(|e| anyhow::anyhow!("instalando no disco de teste: {e}"))?;
    anyhow::ensure!(report.generation == GENERATION, "geração gravada {} != {GENERATION}", report.generation);
    drop(disk);
    eprintln!("xtask: disco instalado em {} (geração {}, {} bytes de imagem)", disk_path.display(), report.generation, report.image_len);

    // O boot: só o disco instalado, num SATA, sem ramdisk.
    let mut cmd = Command::new("qemu-system-x86_64");
    cmd.args(["-m", "512M", "-serial", "stdio", "-no-reboot", "-smp", "4"]);
    cmd.args(["-cpu", "qemu64,+smep,+smap,+rdrand", "-display", "none"]);
    cmd.args(["-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"]);
    cmd.arg("-drive").arg(format!("if=none,id=inst,format=raw,snapshot=on,file={}", disk_path.display()));
    cmd.args(["-device", "ahci,id=ahci0"]);
    cmd.args(["-device", "ide-hd,drive=inst,bus=ahci0.0,bootindex=0"]);
    cmd.args(["-fw_cfg", "name=opt/soraos/mode,string=inst"]);
    uefi::add_firmware(&mut cmd, fw)?;
    cmd.stdout(Stdio::piped()).stderr(Stdio::inherit());
    let mut child = cmd.spawn().context("iniciando qemu-system-x86_64 (está instalado?)")?;
    let out = child.stdout.take().expect("stdout");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    let start = Instant::now();
    let mut lines: Vec<String> = Vec::new();
    let ok = loop {
        while let Ok(l) = rx.try_recv() {
            if l.starts_with("INSTALL") || l.starts_with("sysimg:") {
                eprintln!("    | {l}");
            }
            lines.push(l);
        }
        if let Some(st) = child.try_wait()? {
            while let Ok(l) = rx.recv_timeout(Duration::from_millis(200)) {
                lines.push(l);
            }
            break st.code() == Some(33);
        }
        if start.elapsed() > Duration::from_secs(180) {
            let _ = child.kill();
            bail!("o boot do disco instalado passou de 180 s (o firmware achou a ESP?)");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let has = |needle: &str| lines.iter().any(|l| l.contains(needle));
    if !ok
        || !has(&format!("INSTALL boot slot=A gen={GENERATION} "))
        || !has("INSTALL data language=en layout=br-abnt2 utc=-180")
        || !has("INSTALL ok")
    {
        for l in lines.iter().rev().take(25).rev() {
            eprintln!("  | {l}");
        }
        bail!("o disco instalado não subiu como esperado");
    }
    println!("GATE INSTALL boot ok");
    Ok(())
}
