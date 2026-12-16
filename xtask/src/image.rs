//! Imagens de boot e de disco: kernel, UEFI/BIOS, sysimg e os discos de teste dos gates.

use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::{root, status};

pub(crate) const KERNEL_TARGET: &str = "x86_64-unknown-none";

pub struct Images {
    pub uefi: PathBuf,
    pub bios: PathBuf,
    /// A sysimg assinada (vai no ramdisk das imagens de boot).
    pub sysimg: PathBuf,
    /// Disco do sistema A/B (C9): bloco de controle + slot A com a `sysimg`.
    pub sys_ab: PathBuf,
    /// Atualização (a mesma sysimg, uma geração acima) num disco à parte.
    pub update: PathBuf,
    /// Pasta servida por HTTP nos gates (C9b): `gen3.img`, `gen4.img` e
    /// `alterada.img` (um byte trocado num arquivo).
    pub updsrv: PathBuf,
    pub scratch: PathBuf,
    pub data: PathBuf,
    /// Disco de conformance da A3 (GPT, somente leitura no QEMU).
    pub conf: PathBuf,
    /// Disco de resgate de teste da A3b (MBR + FAT32 com arquivos).
    pub resc: PathBuf,
    /// Pendrive USB de teste (C10c): setores com um padrão conhecido.
    pub usb: PathBuf,
    /// Discos em branco (4 MiB) para os gates de escrita NVMe e SATA (I5d); `snapshot=on`.
    pub wnvme: PathBuf,
    pub wsata: PathBuf,
    /// Disco em branco do gate `INSTALL write` (240 MiB, esparso).
    pub inst: PathBuf,
}

/// Marcador do pendrive de teste (setor 0).
pub const USB_MAGIC: &[u8; 8] = b"SORAUSB0";
/// Tamanho do pendrive de teste: 16 MiB.
pub(crate) const USB_SECTORS: u64 = 16 * 2048;

/// Pendrive de teste: o setor `n` começa com `n` (u64 LE) e é preenchido com
/// `n as u8`; o setor 0 começa com `SORAUSB0`.
pub(crate) fn usb_image() -> Vec<u8> {
    let mut img = vec![0u8; (USB_SECTORS * 512) as usize];
    for (n, s) in img.chunks_exact_mut(512).enumerate() {
        s.fill(n as u8);
        s[..8].copy_from_slice(&(n as u64).to_le_bytes());
    }
    img[..8].copy_from_slice(USB_MAGIC);
    img
}

/// Disco de resgate de teste: partição 1 FAT32 (`sora_fat32::testimg`),
/// partição 2 ext4 (`libs/ext4/fixtures/ext4.img.gz`, tipo 0x83) e partição 3
/// NTFS (`libs/ntfs/fixtures/ntfs.img.gz`, tipo 0x07), uma depois da outra.
pub(crate) fn resc_image() -> Result<Vec<u8>> {
    use std::io::Read;
    let mut img = sora_fat32::testimg::rescue_image();
    let parts: [(&[u8], u8); 2] = [
        (include_bytes!("../../libs/ext4/fixtures/ext4.img.gz"), 0x83),
        (include_bytes!("../../libs/ntfs/fixtures/ntfs.img.gz"), 0x07),
    ];
    for (slot, (gz, kind)) in parts.into_iter().enumerate() {
        let mut fs = Vec::new();
        flate2::read::GzDecoder::new(gz)
            .read_to_end(&mut fs)
            .context("descomprimindo imagem de teste")?;
        let start = (img.len() / 512) as u32;
        let sectors = (fs.len() / 512) as u32;
        img.extend_from_slice(&fs);
        // Entradas 2 e 3 da MBR (a 1 é a FAT32).
        let at = 446 + (slot + 1) * 16;
        let e = &mut img[at..at + 16];
        e[4] = kind;
        e[8..12].copy_from_slice(&start.to_le_bytes());
        e[12..16].copy_from_slice(&sectors.to_le_bytes());
    }
    Ok(img)
}

pub(crate) fn out_dir() -> PathBuf {
    root().join("target/soraos")
}

/// Compila o kernel e retorna o caminho do ELF.
pub fn build_kernel() -> Result<PathBuf> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let manifest = root().join("kernel/Cargo.toml");
    let target_dir = root().join("target/kernel");
    status(
        Command::new(cargo)
            .arg("build")
            .arg("--release")
            // O perfil release da raiz leva `debug = "line-tables-only"`; no kernel isso incha o ELF
            // (21 MiB) e o bootloader o carrega inteiro, o que tira memória contígua do DMA.
            .arg("--config")
            .arg("profile.release.debug=false")
            .arg("--manifest-path")
            .arg(&manifest)
            .arg("--target")
            .arg(KERNEL_TARGET)
            .arg("--target-dir")
            .arg(&target_dir)
            .current_dir(root()),
    )?;
    let elf = target_dir.join(KERNEL_TARGET).join("release/soraos-kernel");
    if !elf.exists() {
        bail!("kernel não encontrado em {}", elf.display());
    }
    Ok(elf)
}

/// Gera as imagens de disco UEFI e BIOS a partir do kernel.
pub fn build_images() -> Result<Images> {
    let kernel = build_kernel()?;
    let out = out_dir();
    std::fs::create_dir_all(&out)?;
    let images = Images {
        uefi: out.join("soraos-uefi.img"),
        bios: out.join("soraos-bios.img"),
        sysimg: out.join("sysimg.img"),
        sys_ab: out.join("sys-ab.img"),
        update: out.join("update.img"),
        updsrv: out.join("updsrv"),
        scratch: out.join("scratch.img"),
        data: out.join("data-vibe.img"),
        conf: out.join("conf.img"),
        resc: out.join("resc.img"),
        usb: out.join("usb.img"),
        wnvme: out.join("wnvme.img"),
        wsata: out.join("wsata.img"),
        inst: out.join("inst.img"),
    };
    let files = sysimg_files()?;
    let n = files.len() + 1;
    let seed = crate::sysimg::seed()?;
    let main = crate::sysimg::image(&files, GENERATION, &seed);
    std::fs::write(&images.sysimg, &main).context("criando sysimg")?;
    crate::sysimg::ab_disk(&images.sys_ab, &main, GENERATION).context("criando o disco A/B")?;
    std::fs::write(
        &images.update,
        crate::sysimg::image(&files, GENERATION + 1, &seed),
    )
    .context("criando a atualização")?;
    std::fs::create_dir_all(&images.updsrv)?;
    // As imagens servidas pela rede (testes de download) não levam o código nativo (`.cwasm`, o
    // runtime AOT e a sonda), nem as conformances: o download no QEMU/TCG é lento (no Windows
    // chegou perto do teto de 90 s) e os apps têm o `.wasm` de reserva.
    let net_files: Vec<_> = files
        .iter()
        .filter(|(p, _)| {
            !p.ends_with(".cwasm")
                && !matches!(p.as_str(), "/bin/appvm-aot" | "/bin/aotprobe")
                && !p.starts_with("/conformance/")
                && !p.starts_with("/w1/")
                && !p.starts_with("/apps/xferchild/")
                && !p.starts_with("/apps/surfchild/")
                && !p.starts_with("/apps/h1e2e/")
                && !p.starts_with("/apps/h1peer/")
        })
        .cloned()
        .collect();
    for (name, generation) in [("gen3.img", GENERATION + 2), ("gen4.img", GENERATION + 3)] {
        std::fs::write(
            images.updsrv.join(name),
            crate::sysimg::image(&net_files, generation, &seed),
        )?;
    }
    let mut altered = crate::sysimg::image(&net_files, GENERATION + 4, &seed);
    crate::update::tamper(&mut altered, &sora_sysimg::public_key(&seed))?;
    std::fs::write(images.updsrv.join("alterada.img"), altered)?;
    // Arquivo de texto para os gates `CLI curl` (U4c).
    std::fs::write(images.updsrv.join("ola.txt"), "SORAOS-HTTP\n")?;
    // Repositório de pacotes para o gate `CLI pkg` (I4c): `index` e `pkgdemo.sorapkg`, assinados com a
    // chave de teste da sysimg (o Core confia nela). O app é o `echo` compilado, com outro nome.
    {
        let echo = crate::apps::sysimg_files("echo")?
            .into_iter()
            .find(|(p, _)| p == "/apps/echo/echo.wasm")
            .map(|(_, b)| b)
            .context("echo.wasm ausente")?;
        let toml = "name = \"pkgdemo\"\nversion = \"1.0.0\"\nabi = \"0.2.0\"\ncapabilities = [\"term\"]\n";
        let pkg = sora_pkg::build(toml, &echo, &seed);
        let index = sora_pkg::build_index("stable", 1, &[("pkgdemo", "1.0.0", "pkgdemo.sorapkg", &pkg)], &seed);
        std::fs::write(images.updsrv.join("pkgdemo.sorapkg"), pkg)?;
        std::fs::write(images.updsrv.join("index"), index)?;
    }
    // Canais de atualização (I6, ADR-038): imagens pequenas (o download pelo TLS no QEMU/TCG é
    // lento) e um índice assinado por canal (`os-stable`, `os-testing`), cada um com a imagem
    // `sysimg` e a geração dela. Os gates instalam gen5 (stable, por http) e gen6 (testing, por https).
    {
        let tiny: Vec<_> = files.iter().filter(|(p, b)| p.starts_with("/etc/") && b.len() < 4096).take(12).cloned().collect();
        anyhow::ensure!(!tiny.is_empty(), "sem arquivos pequenos para a imagem dos canais");
        // Arquivos de boot do instalador (I5f): o que a ESP leva (bootloader UEFI, kernel e
        // `boot.json`), sem ramdisk (o disco instalado sobe pelo volume A/B, não por ramdisk).
        let boot_dir = images.updsrv.join("boot-files");
        let _ = std::fs::remove_dir_all(&boot_dir);
        bootloader::UefiBoot::new(&kernel)
            .set_boot_config(&bootloader::BootConfig::default())
            .create_pxe_tftp_folder(&boot_dir)
            .context("criando os arquivos de boot do instalador")?;
        let loader = std::fs::read(boot_dir.join("bootloader")).context("bootloader.efi ausente")?;
        let kernel_bin = std::fs::read(boot_dir.join("kernel-x86_64")).context("kernel-x86_64 ausente")?;
        let boot_json = std::fs::read(boot_dir.join("boot.json")).context("boot.json ausente")?;
        std::fs::write(images.updsrv.join("bootloader"), &loader)?;
        std::fs::write(images.updsrv.join("kernel-x86_64"), &kernel_bin)?;
        std::fs::write(images.updsrv.join("boot.json"), &boot_json)?;
        std::fs::remove_dir_all(&boot_dir)?;
        for (channel, name, generation) in [("stable", "gen5.img", GENERATION + 5), ("testing", "gen6.img", GENERATION + 6)] {
            let img = crate::sysimg::image(&tiny, generation, &seed);
            let version = format!("0.0.{generation}");
            let mut items: Vec<(&str, &str, &str, &[u8])> = vec![("sysimg", &version, name, &img)];
            if channel == "stable" {
                items.push(("bootloader", &version, "bootloader", &loader));
                items.push(("kernel", &version, "kernel-x86_64", &kernel_bin));
                items.push(("boot-json", &version, "boot.json", &boot_json));
            }
            let index = sora_pkg::build_index(channel, generation, &items, &seed);
            std::fs::write(images.updsrv.join(name), img)?;
            std::fs::write(images.updsrv.join(format!("os-{channel}")), index)?;
        }
    }
    // Imagens de boot com a sysimg como ramdisk (C11a): é dela que o `/sys`
    // vem num PC de verdade (gravando `soraos-uefi.img` num pendrive).
    bootloader::UefiBoot::new(&kernel)
        .set_ramdisk(&images.sysimg)
        .create_disk_image(&images.uefi)
        .context("criando imagem UEFI")?;
    bootloader::BiosBoot::new(&kernel)
        .set_ramdisk(&images.sysimg)
        .create_disk_image(&images.bios)
        .context("criando imagem BIOS")?;
    crate::sysimg::scratch(&images.scratch).context("criando disco de rascunho")?;
    std::fs::write(&images.conf, sora_parts::conformance_image())
        .context("criando disco de conformance")?;
    std::fs::write(&images.resc, resc_image()?).context("criando disco de resgate de teste")?;
    std::fs::write(&images.usb, usb_image()).context("criando pendrive de teste")?;
    for blank in [&images.wnvme, &images.wsata] {
        std::fs::write(blank, vec![0u8; 4 * 1024 * 1024]).context("criando disco em branco de teste")?;
    }
    {
        // Esparso: o QEMU só materializa o que o instalador grava (`snapshot=on`).
        let f = std::fs::File::create(&images.inst).context("criando o disco do instalador")?;
        f.set_len(240 * 1024 * 1024)?;
    }
    if crate::sysimg::data(&images.data, false)? {
        eprintln!(
            "xtask: disco de dados sora-fs criado em {}",
            images.data.display()
        );
    }
    eprintln!(
        "xtask: imagens em {} (sysimg com {n} arquivos, geração {GENERATION}, assinada)",
        out.display()
    );
    Ok(images)
}

/// Geração da sysimg dos gates (a atualização de teste é a seguinte).
pub const GENERATION: u64 = 1;

/// Arquivos da sysimg: `assets/rootfs` + apps compilados + conformance +
/// runtime de ring 3.
pub fn sysimg_files() -> Result<Vec<(String, Vec<u8>)>> {
    // Conteúdo extra da sysimg: apps compilados + componentes de conformance.
    let mut extra = crate::apps::sysimg_files("hello").context("compilando apps/hello")?;
    extra.extend(crate::apps::sysimg_files("gradient").context("compilando apps/gradient")?);
    // Apps de usuário na sysimg (`/sys/apps/<nome>`), usados pelos gates.
    for app in [
        "sysinfo", "echo", "cat", "ls", "put", "rm", "mkdir", "hexdump", "env", "date", "pkg", "head", "tail", "wc", "cut", "tr", "uniq", "sed", "diff", "patch", "gzip", "gunzip", "zcat", "tar", "unzip", "ping", "host", "ifconfig", "nc", "curl", "wget", "sort", "cksum", "grep", "find", "true", "false", "sh", "terminal", "shell", "edit", "disks",
        "rescue", "paint", "calc", "clock", "monitor", "notes", "files", "photos", "settings", "editor", "degrade", "cube", "update", "install", "installer", "h1e2e", "h1peer",
    ] {
        extra.extend(
            crate::apps::sysimg_files(app).with_context(|| format!("compilando apps/{app}"))?,
        );
    }
    extra.extend(crate::apps::conformance_a0()?);
    extra.extend(crate::apps::conformance_a1()?);
    extra.extend(crate::apps::conformance_a1c()?);
    extra.extend(crate::apps::conformance_a2a()?);
    extra.extend(crate::apps::conformance_u0()?);
    extra.extend(crate::apps::conformance_i0()?);
    extra.extend(crate::apps::conformance("p1", &["pkg"])?);
    extra.extend(crate::apps::conformance_h1()?);
    extra.extend(crate::apps::conformance_a2b()?);
    extra.extend(crate::apps::conformance_a4a()?);
    extra.extend(crate::apps::conformance("a4b", &["wm"])?);
    extra.extend(crate::apps::conformance("a2c", &["keys"])?);
    extra.extend(crate::apps::conformance("a3a", &["storage"])?);
    extra.extend(crate::apps::conformance("i5c", &["disk-write"])?);
    extra.extend(crate::apps::conformance("a5", &["triangle"])?);
    extra.extend(crate::apps::conformance("s1", &["settings"])?);
    extra.extend(crate::apps::conformance("y1", &["sysinfo"])?);
    // Raízes de confiança do TLS (U5c): geradas aqui, nunca commitadas.
    extra.push(("/etc/ssl/roots.bin".to_string(), crate::tls::roots_bin()));
    extra.push(crate::apps::runtime_elf().context("compilando o runtime de ring 3")?);
    extra.push(crate::apps::compositor_elf().context("compilando o compositor de ring 3")?);
    extra.push(crate::apps::runtime_aot_elf().context("compilando o runtime AOT de ring 3")?);
    extra.extend(crate::apps::w1_files().context("compilando a sonda AOT (W1)")?);
    crate::sysimg::files(extra)
}
