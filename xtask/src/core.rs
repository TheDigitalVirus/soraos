//! Build, imagens e QEMU do SORAOS Core.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::{root, status};

const KERNEL_TARGET: &str = "x86_64-unknown-none";
/// Porta do servidor de eco TCP para o gate `NET tcp echo`. O kernel conecta
/// em 10.0.2.2:ECHO_PORT, que o QEMU (rede `user`) traduz para 127.0.0.1 do host.
/// Mantenha igual a `selftest::ECHO_PORT` no kernel.
const ECHO_PORT: u16 = 47123;
/// Porta do servidor HTTP de atualizações (C9b, gates `UPD net`/`UPD app`): o
/// kernel baixa de `http://10.0.2.2:UPDATE_PORT/`. Mantenha igual a
/// `selftest::UPDATE_PORT` no kernel.
const UPDATE_PORT: u16 = 47124;
/// Eco UDP no host (`selftest::UDP_ECHO_PORT`) e porta que o QEMU encaminha do host para o
/// guest (`selftest::SOCK_LISTEN_PORT`), usadas pelos gates `NET sock *` (U4b).
const UDP_ECHO_PORT: u16 = 47125;
const SOCK_LISTEN_PORT: u16 = 47126;
/// Sem nenhuma linha nova na serial por este tempo = travou.
const GATE_IDLE_TIMEOUT: Duration = Duration::from_secs(300);
/// Teto do boot de verificação inteiro.
const GATE_TOTAL_TIMEOUT: Duration = Duration::from_secs(900);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Firmware {
    Uefi,
    Bios,
}

impl Firmware {
    pub fn parse(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().as_str() {
            "uefi" => Ok(Self::Uefi),
            "bios" => Ok(Self::Bios),
            other => bail!("firmware desconhecido: {other} (use uefi ou bios)"),
        }
    }
}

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
const USB_SECTORS: u64 = 16 * 2048;

/// Pendrive de teste: o setor `n` começa com `n` (u64 LE) e é preenchido com
/// `n as u8`; o setor 0 começa com `SORAUSB0`.
fn usb_image() -> Vec<u8> {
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
fn resc_image() -> Result<Vec<u8>> {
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

fn out_dir() -> PathBuf {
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

/// Sobe (uma vez por processo) um servidor de eco TCP em 127.0.0.1:ECHO_PORT.
fn start_echo_server() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Once;

    static STARTED: Once = Once::new();
    STARTED.call_once(|| match TcpListener::bind(("127.0.0.1", ECHO_PORT)) {
        Ok(listener) => {
            std::thread::spawn(move || {
                for mut conn in listener.incoming().flatten() {
                    std::thread::spawn(move || {
                        let mut buf = [0u8; 4096];
                        while let Ok(n) = conn.read(&mut buf) {
                            if n == 0 || conn.write_all(&buf[..n]).is_err() {
                                break;
                            }
                        }
                    });
                }
            });
        }
        Err(e) => eprintln!(
            "xtask: aviso: servidor de eco em 127.0.0.1:{ECHO_PORT} indisponível ({e}); \
             o gate NET tcp echo vai falhar"
        ),
    });
}

/// Sobe (uma vez por processo) um eco UDP em 127.0.0.1:UDP_ECHO_PORT.
fn start_udp_echo_server() {
    use std::net::UdpSocket;
    use std::sync::Once;

    static STARTED: Once = Once::new();
    STARTED.call_once(|| match UdpSocket::bind(("127.0.0.1", UDP_ECHO_PORT)) {
        Ok(sock) => {
            std::thread::spawn(move || {
                let mut buf = [0u8; 2048];
                while let Ok((n, from)) = sock.recv_from(&mut buf) {
                    let _ = sock.send_to(&buf[..n], from);
                }
            });
        }
        Err(e) => eprintln!(
            "xtask: aviso: eco UDP em 127.0.0.1:{UDP_ECHO_PORT} indisponível ({e}); \
             o gate NET sock udp vai falhar"
        ),
    });
}

/// Cliente de teste do gate `NET sock tcp` (servidor no guest): tenta conectar em
/// 127.0.0.1:SOCK_LISTEN_PORT (o QEMU encaminha para o guest) até trocar as mensagens, e repete
/// a cada 5 s para as próximas execuções do QEMU neste processo.
fn start_sock_client() {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::sync::Once;
    use std::time::Duration;

    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        std::thread::spawn(|| {
            loop {
                let mut done = false;
                if let Ok(mut c) = TcpStream::connect(("127.0.0.1", SOCK_LISTEN_PORT)) {
                    let _ = c.set_read_timeout(Some(Duration::from_secs(5)));
                    if c.write_all(b"SORAOS-CLIENT\n").is_ok() {
                        let mut buf = [0u8; 64];
                        done = matches!(c.read(&mut buf), Ok(n) if n > 0);
                    }
                }
                std::thread::sleep(Duration::from_millis(if done { 5000 } else { 250 }));
            }
        });
    });
}

/// Sobe (uma vez por processo) o servidor HTTP de atualizações em
/// 127.0.0.1:UPDATE_PORT, servindo os arquivos de `dir` (só nomes simples).
fn start_update_server(dir: PathBuf) {
    use std::net::TcpListener;
    use std::sync::Once;

    static STARTED: Once = Once::new();
    STARTED.call_once(|| match TcpListener::bind(("127.0.0.1", UPDATE_PORT)) {
        Ok(listener) => {
            std::thread::spawn(move || serve_dir(listener, dir));
        }
        Err(e) => eprintln!(
            "xtask: aviso: servidor de atualizações em 127.0.0.1:{UPDATE_PORT} indisponível ({e}); \
             os gates UPD net e UPD app vão falhar"
        ),
    });
}

/// Atende `GET /<nome>` com os arquivos de `dir` (HTTP/1.0); o resto é 404.
fn serve_dir(listener: std::net::TcpListener, dir: PathBuf) {
    for mut conn in listener.incoming().flatten() {
        let dir = dir.clone();
        std::thread::spawn(move || {
            let _ = conn.set_read_timeout(Some(Duration::from_secs(10)));
            answer(&mut conn, &dir);
        });
    }
}

/// Lê um `GET /<nome>` de `conn` e responde com o arquivo de `dir` (ou 404). Serve tanto o
/// servidor HTTP quanto os HTTPS da U5c (`crate::tls`).
pub fn answer(conn: &mut (impl std::io::Read + std::io::Write), dir: &std::path::Path) {
    let mut req = Vec::new();
    let mut buf = [0u8; 1024];
    while !req.windows(4).any(|w| w == b"\r\n\r\n") && req.len() < 16 * 1024 {
        match conn.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => req.extend_from_slice(&buf[..n]),
        }
    }
    let text = String::from_utf8_lossy(&req);
    let path = text
        .lines()
        .next()
        .and_then(|l| l.strip_prefix("GET ").or_else(|| l.strip_prefix("HEAD ")))
        .and_then(|l| l.split(' ').next())
        .unwrap_or("");
    let name = path.trim_start_matches('/');
    let safe = !name.is_empty()
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_');
    let body = if safe {
        std::fs::read(dir.join(name)).ok()
    } else {
        None
    };
    let head_only = text.starts_with("HEAD ");
    let _ = match body {
        Some(b) if head_only => conn.write_all(
            format!("HTTP/1.0 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len()).as_bytes(),
        ),
        Some(b) => conn
            .write_all(
                format!(
                    "HTTP/1.0 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    b.len()
                )
                .as_bytes(),
            )
            .and_then(|()| conn.write_all(&b)),
        None => conn.write_all(
            b"HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        ),
    };
    let _ = conn.flush();
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use sora_host_common::http;

    /// O servidor dos gates responde como o kernel espera (C9b).
    #[test]
    fn update_server() {
        let dir = std::env::temp_dir().join(format!("sora-updsrv-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("gen3.img"), vec![7u8; 100_000]).unwrap();
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let d = dir.clone();
        std::thread::spawn(move || super::serve_dir(listener, d));
        let get = |path: &str| {
            let u = http::parse_url(&format!("http://127.0.0.1:{port}{path}")).unwrap();
            let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            c.write_all(&http::request(&u)).unwrap();
            let mut resp = Vec::new();
            c.read_to_end(&mut resp).unwrap();
            let h = http::parse_head(&resp).unwrap().unwrap();
            (h, resp[h.len..].to_vec())
        };
        let (h, body) = get("/gen3.img");
        assert!(http::check_head(&h, 1 << 20).is_ok());
        assert_eq!(http::body_done(&h, body.len() as u64, true), Ok(true));
        assert_eq!(body, vec![7u8; 100_000]);
        for bad in ["/nada.img", "/../Cargo.toml", "/.oculto", "/"] {
            let (h, _) = get(bad);
            assert_eq!(h.status, 404, "{bad}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Porta do monitor do QEMU nos gates do perfil hardware.
const MONITOR_PORT: u16 = 4446;

/// Aperta (e solta) uma tecla pelo monitor do QEMU (`sendkey`).
fn send_key(key: &str) {
    use std::io::Write;
    for _ in 0..20 {
        if let Ok(mut m) = std::net::TcpStream::connect(("127.0.0.1", MONITOR_PORT)) {
            let _ = m.write_all(format!("sendkey {key}\n").as_bytes());
            // Dá tempo ao monitor de ler antes de fechar.
            std::thread::sleep(Duration::from_millis(300));
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    eprintln!("xtask: aviso: monitor do QEMU indisponível na porta {MONITOR_PORT}");
}

/// Que máquina o QEMU simula.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    /// Tudo dos gates: discos virtio (sysimg, rascunho, dados), rede, teclado
    /// e tablet virtio, mais SATA, NVMe e USB.
    Full,
    /// Um "PC comum" (C11a): só o pendrive de boot (com a sysimg no ramdisk),
    /// SATA, NVMe, USB e teclado PS/2 — nenhum dispositivo virtio.
    Hardware,
    /// Só para ver e usar o sistema (`cargo xtask desktop`): o caminho de um PC comum (sem gates,
    /// `/sys` do ramdisk, desktop direto) mais o disco de dados persistente, a rede e o mouse absoluto.
    Desktop,
}

fn qemu_command(fw: Firmware, images: &Images, gui: bool, profile: Profile) -> Result<Command> {
    let full = profile == Profile::Full;
    let desktop = profile == Profile::Desktop;
    start_echo_server();
    start_udp_echo_server();
    start_sock_client();
    crate::tls::start_servers(images.updsrv.clone());
    start_update_server(images.updsrv.clone());
    let mut cmd = Command::new("qemu-system-x86_64");
    cmd.args(["-m", "512M", "-serial", "stdio", "-no-reboot"]);
    // SMP (C10e): 4 CPUs; o kernel acorda as outras três (gate `SMP boot`).
    cmd.args(["-smp", "4"]);
    // SMEP/SMAP para o gate `CPU smep smap` (o modelo padrão qemu64 não tem);
    // RDRAND para semear o gerador aleatório do kernel (`rng.rs`).
    cmd.args(["-cpu", "qemu64,+smep,+smap,+rdrand"]);
    cmd.args(["-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"]);
    if !gui {
        cmd.args(["-display", "none"]);
    }
    // Disco de boot com bootindex explícito: o firmware não deve tentar
    // inicializar pelos discos virtio.
    let boot = match fw {
        Firmware::Uefi => &images.uefi,
        Firmware::Bios => &images.bios,
    };
    cmd.arg("-drive").arg(format!(
        "if=none,id=boot,format=raw,file={}",
        boot.display()
    ));
    // Barramento IDE explícito: com a controladora AHCI presente, o disco de
    // boot continua no IDE da placa (PIIX).
    cmd.args(["-device", "ide-hd,drive=boot,bus=ide.0,bootindex=0"]);
    // Dispositivos virtio (C3a): disco do sistema A/B (C9; `snapshot=on`: o
    // que o kernel grava nele — bloco de controle, slot B — some ao desligar),
    // rascunho, dados, atualização, rede, teclado.
    if full {
        cmd.arg("-drive").arg(format!(
            "if=none,id=sys,format=raw,snapshot=on,file={}",
            images.sys_ab.display()
        ));
        cmd.args(["-device", "virtio-blk-pci,drive=sys"]);
        cmd.arg("-drive").arg(format!(
            "if=none,id=scratch,format=raw,file={}",
            images.scratch.display()
        ));
        cmd.args(["-device", "virtio-blk-pci,drive=scratch"]);
        // Disco de dados sora-fs, persistente: montado em /data.
        cmd.arg("-drive").arg(format!(
            "if=none,id=data,format=raw,file={}",
            images.data.display()
        ));
        cmd.args(["-device", "virtio-blk-pci,drive=data"]);
        // Atualização à espera (gate `UPD install`).
        cmd.arg("-drive").arg(format!(
            "if=none,id=upd,format=raw,readonly=on,file={}",
            images.update.display()
        ));
        cmd.args(["-device", "virtio-blk-pci,drive=upd"]);
    }
    if desktop {
        // Disco de dados sora-fs persistente (o mesmo do perfil completo): o que se salva fica.
        cmd.arg("-drive").arg(format!("if=none,id=data,format=raw,file={}", images.data.display()));
        cmd.args(["-device", "virtio-blk-pci,drive=data"]);
    }
    // Disco de conformance da A3 (GPT, `SORACONF`), num disco NVMe (C10b).
    // Como no SATA, `snapshot=on` mantém o arquivo intocado.
    cmd.arg("-drive").arg(format!(
        "if=none,id=conf,format=raw,snapshot=on,file={}",
        images.conf.display()
    ));
    cmd.args(["-device", "nvme,serial=SORANVME,drive=conf"]);
    // Disco de resgate de teste (MBR: FAT32, ext4, NTFS), somente leitura, num
    // disco SATA de uma controladora AHCI (C10a) — como um HD de verdade.
    cmd.arg("-drive").arg(format!(
        // `ide-hd` não aceita disco somente leitura: `snapshot=on` mantém o
        // arquivo intocado (escritas, que o driver nem tem, iriam para uma
        // cópia temporária).
        "if=none,id=resc,format=raw,snapshot=on,file={}",
        images.resc.display()
    ));
    cmd.args(["-device", "ahci,id=ahci0"]);
    cmd.args(["-device", "ide-hd,drive=resc,bus=ahci0.0"]);
    // Discos em branco para os gates de escrita (I5d): um SATA (ahci0.1) e um NVMe.
    // `snapshot=on`: o arquivo nunca muda, as escritas vão para uma cópia temporária.
    cmd.arg("-drive").arg(format!(
        "if=none,id=wsata,format=raw,snapshot=on,file={}",
        images.wsata.display()
    ));
    cmd.args(["-device", "ide-hd,drive=wsata,bus=ahci0.1"]);
    // Disco em branco de 240 MiB para o instalador (I5f): `sd2`, na porta ahci0.2.
    cmd.arg("-drive").arg(format!(
        "if=none,id=inst,format=raw,snapshot=on,file={}",
        images.inst.display()
    ));
    cmd.args(["-device", "ide-hd,drive=inst,bus=ahci0.2"]);
    cmd.arg("-drive").arg(format!(
        "if=none,id=wnvme,format=raw,snapshot=on,file={}",
        images.wnvme.display()
    ));
    cmd.args(["-device", "nvme,serial=SORAWNVM,drive=wnvme"]);
    // Pendrive USB de teste (C10c): controladora xHCI + `usb-storage`.
    cmd.arg("-drive").arg(format!(
        "if=none,id=usbstick,format=raw,snapshot=on,file={}",
        images.usb.display()
    ));
    // virtio-rng (U5a): entropia de hardware para o gerador do kernel (gate `RNG virtio`).
    cmd.args(["-device", "virtio-rng-pci"]);
    cmd.args(["-device", "qemu-xhci,id=xhci"]);
    cmd.args(["-device", "usb-storage,bus=xhci.0,drive=usbstick"]);
    // Teclado USB (C11b) atrás de um hub (C11c), na porta 1 dele. No perfil
    // hardware é o teclado "do PC" (o QEMU manda as teclas para o último
    // teclado criado: este, e não o PS/2).
    cmd.args(["-device", "usb-hub,bus=xhci.0,port=3"]);
    cmd.args(["-device", "usb-kbd,bus=xhci.0,port=3.1"]);
    if full || desktop {
        let netdev = format!("user,id=n0,hostfwd=tcp:127.0.0.1:{SOCK_LISTEN_PORT}-:{SOCK_LISTEN_PORT}");
        cmd.args([
            "-netdev",
            netdev.as_str(),
            "-device",
            "virtio-net-pci,netdev=n0",
        ]);
        if full {
            cmd.args(["-device", "virtio-keyboard-pci"]);
        }
        // Ponteiro absoluto (C6b): o cursor do Core segue o mouse da janela do QEMU.
        cmd.args(["-device", "virtio-tablet-pci"]);
    }
    add_firmware(&mut cmd, fw)?;
    Ok(cmd)
}

/// Firmware UEFI (OVMF) no QEMU; BIOS é o padrão dele.
pub fn add_firmware(cmd: &mut Command, fw: Firmware) -> Result<()> {
    match fw {
        Firmware::Uefi => {
            // Sem rede (ou com proxy): SORA_OVMF_CODE e SORA_OVMF_VARS apontam para um OVMF já instalado
            // (ex.: /usr/share/OVMF/OVMF_CODE_4M.fd e OVMF_VARS_4M.fd).
            let (code, vars) = match (
                std::env::var_os("SORA_OVMF_CODE"),
                std::env::var_os("SORA_OVMF_VARS"),
            ) {
                (Some(c), Some(v)) => (std::path::PathBuf::from(c), std::path::PathBuf::from(v)),
                _ => {
                    use ovmf_prebuilt::{Arch, FileType, Prebuilt, Source};
                    let ovmf = Prebuilt::fetch(Source::LATEST, root().join("target/ovmf"))
                        .map_err(|e| anyhow::anyhow!("baixando OVMF: {e:?}"))?;
                    (
                        ovmf.get_file(Arch::X64, FileType::Code),
                        ovmf.get_file(Arch::X64, FileType::Vars),
                    )
                }
            };
            cmd.arg("-drive").arg(format!(
                "if=pflash,format=raw,unit=0,readonly=on,file={}",
                code.display()
            ));
            cmd.arg("-drive").arg(format!(
                "if=pflash,format=raw,unit=1,snapshot=on,file={}",
                vars.display()
            ));
        }
        Firmware::Bios => {}
    }
    Ok(())
}

/// Executa interativamente.
pub fn qemu(fw: Firmware, gui: bool, profile: Profile) -> Result<()> {
    let images = build_images()?;
    let mut cmd = qemu_command(fw, &images, gui, profile)?;
    // Avisa o kernel (fw_cfg) como seguir: perfil completo → gates e depois o
    // shell no teclado; perfil hardware → o mesmo caminho de um PC de verdade.
    let mode = match profile {
        Profile::Full => "interactive",
        Profile::Hardware | Profile::Desktop => "hardware",
    };
    cmd.args(["-fw_cfg", &format!("name=opt/soraos/mode,string={mode}")]);
    eprintln!("xtask: $ {cmd:?}");
    let st = cmd
        .status()
        .context("iniciando qemu-system-x86_64 (está instalado?)")?;
    // 33 = sucesso via isa-debug-exit
    eprintln!("xtask: qemu terminou: {st}");
    Ok(())
}

fn expected_gates(profile: Profile) -> Result<BTreeSet<String>> {
    let file = match profile {
        Profile::Full => "kernel/gates.txt",
        Profile::Hardware | Profile::Desktop => "kernel/gates-hw.txt",
    };
    let src = std::fs::read_to_string(root().join(file))?;
    Ok(src
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(String::from)
        .collect())
}

/// Boot sem janela, lê a serial e confere os gates.
pub fn gates(fw: Firmware) -> Result<()> {
    run_gates(fw, Profile::Full)
}

/// Gates do perfil hardware (`kernel/gates-hw.txt`): boot sem virtio, `/sys` do
/// ramdisk, `/data` na memória, shell roteirizado.
pub fn gates_hw(fw: Firmware) -> Result<()> {
    run_gates(fw, Profile::Hardware)
}

fn run_gates(fw: Firmware, profile: Profile) -> Result<()> {
    let expected = expected_gates(profile)?;
    let images = build_images()?;
    let mut cmd = qemu_command(fw, &images, false, profile)?;
    if profile == Profile::Hardware {
        cmd.args(["-fw_cfg", "name=opt/soraos/mode,string=hwcheck"]);
        // Monitor do QEMU: o gate `HW usb keyboard` aperta uma tecla por ele.
        cmd.args([
            "-monitor",
            &format!("tcp:127.0.0.1:{MONITOR_PORT},server,nowait"),
        ]);
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::inherit());
    eprintln!("xtask: gates {fw:?}: $ {cmd:?}");
    let mut child = cmd
        .spawn()
        .context("iniciando qemu-system-x86_64 (está instalado?)")?;

    let stdout = child.stdout.take().expect("stdout com pipe");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });

    let mut passed = BTreeSet::new();
    let mut failed = Vec::new();
    let mut done = false;
    let started = Instant::now();
    let mut last_line = Instant::now();

    while last_line.elapsed() < GATE_IDLE_TIMEOUT && started.elapsed() < GATE_TOTAL_TIMEOUT {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(line) => {
                last_line = Instant::now();
                let line = line.trim_end_matches('\r').to_string();
                println!("  | {line}");
                if line == "GATES DONE" {
                    done = true;
                    break;
                }
                if line == "KEYWAIT usb" {
                    send_key("s");
                }
                if let Some(rest) = line.strip_prefix("GATE ") {
                    if let Some(name) = rest.strip_suffix(" ok") {
                        passed.insert(name.to_string());
                    } else if let Some((name, reason)) = rest.split_once(" FAIL: ") {
                        failed.push(format!("{name}: {reason}"));
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if child.try_wait()?.is_some() {
                    // QEMU saiu; drena o que restar
                    while let Ok(line) = rx.try_recv() {
                        println!("  | {line}");
                    }
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    // Espera o QEMU sair sozinho (isa-debug-exit); se não sair, mata.
    let exit = wait_or_kill(&mut child, Duration::from_secs(5))?;

    let missing: Vec<_> = expected.difference(&passed).cloned().collect();
    println!(
        "\n== gates {fw:?} {profile:?}: {}/{} ok (em {:.0?})",
        passed.intersection(&expected).count(),
        expected.len(),
        started.elapsed()
    );
    for f in &failed {
        println!("   FAIL    {f}");
    }
    for m in &missing {
        println!("   AUSENTE {m}");
    }
    if !done {
        println!(
            "   o kernel não emitiu 'GATES DONE' ({:?} sem saída na serial, teto de {GATE_TOTAL_TIMEOUT:?}, ou travamento)",
            GATE_IDLE_TIMEOUT
        );
    }
    if let Some(code) = exit {
        // isa-debug-exit: (0x10 << 1) | 1 = 33 → sucesso
        if code != 33 {
            println!("   QEMU saiu com código {code} (esperado 33)");
        }
    }

    if failed.is_empty() && missing.is_empty() && done && exit == Some(33) {
        Ok(())
    } else {
        bail!("gates {fw:?} {profile:?} falharam")
    }
}

fn wait_or_kill(child: &mut std::process::Child, grace: Duration) -> Result<Option<i32>> {
    let until = Instant::now() + grace;
    while Instant::now() < until {
        if let Some(st) = child.try_wait()? {
            return Ok(st.code());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
    Ok(None)
}

/// Boot real (perfil hardware, sem gates) sem janela: mostra as linhas `[perf]` do kernel (tempo até o primeiro
/// quadro do desktop e RAM em uso com o desktop parado) e encerra o QEMU.
pub fn perf(fw: Firmware) -> Result<()> {
    let images = build_images()?;
    let mut cmd = qemu_command(fw, &images, false, Profile::Hardware)?;
    cmd.args(["-fw_cfg", "name=opt/soraos/mode,string=hardware"]);
    cmd.stdout(Stdio::piped()).stderr(Stdio::inherit());
    let mut child = cmd.spawn().context("iniciando qemu-system-x86_64 (está instalado?)")?;
    let stdout = child.stdout.take().expect("stdout com pipe");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let started = Instant::now();
    let mut done = false;
    while started.elapsed() < Duration::from_secs(300) {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(line) => {
                let line = line.trim_end_matches('\r');
                if line.contains("[perf]") {
                    println!("{line}");
                }
                if line == "PERF done" {
                    done = true;
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    if !done {
        bail!("o kernel não terminou as medidas em 300 s");
    }
    Ok(())
}
