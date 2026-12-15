//! `install` — instala o SORAOS Core num disco, baixando tudo pela rede (I5f, ADR-039).
//!
//! ```text
//! install --list                       discos que o sistema deixa gravar
//! install [URL] --disk ID|NOME [opções]
//!
//!   URL                  repositório (a pasta com os-<canal>); guardado em .sora-update-repo
//!   --channel CANAL      stable (padrão) ou testing
//!   --disk ID|NOME       disco de destino: TODO o conteúdo dele é apagado
//!   --language pt-BR|en  --layout us|br-abnt2  --utc-offset MIN  --clock-24h true|false
//!   --theme dark|light   escolhas gravadas em /data/settings.cfg do sistema instalado;
//!                        as que faltarem são perguntadas (a menos que haja --yes)
//!   --yes                não pergunta nada (nem a confirmação)
//! ```
//!
//! Quem baixa é este programa; quem **confia** é o sistema: o índice `os-<canal>` passa por
//! assinatura (`sora:app/update`, `files`) e cada arquivo baixado é conferido contra o tamanho e o
//! SHA-256 dessa lista antes de valer. A imagem do sistema (grande) é gravada no slot A à medida
//! que chega, e relida do disco no fim para conferir o hash. O bloco de controle, que faz o disco
//! valer como sistema, é a **última** gravação: uma instalação interrompida deixa um disco que o
//! kernel ignora, nunca um sistema pela metade.

use sha2::{Digest, Sha256};
use sora_host_common::settings::Prefs;
use sora_install::{Files, SlotWriter, Target};

use crate::{DiskEntry, Io, StorageOps, web};

const REPO_FILE: &str = ".sora-update-repo";
const CHANNEL_FILE: &str = ".sora-update-channel";
const TIMEOUT_MS: u32 = 30_000;
/// Setores por leitura/escrita (o máximo de `sora:app/storage`).
const MAX_SECTORS: usize = 256;
const MAX_BOOT_EFI: usize = 8 << 20;
const MAX_KERNEL: usize = 32 << 20;
const MAX_BOOT_JSON: usize = 64 << 10;
const USAGE: &str = "uso: install --list | install [URL] --disk ID|NOME [--channel C] [--language L] [--layout K] [--utc-offset MIN] [--clock-24h B] [--theme T] [--yes]";

/// Um disco como destino do `sora-install`.
struct DiskTarget<'a> {
    s: &'a mut dyn StorageOps,
    id: u32,
    sectors: u64,
}

impl Target for DiskTarget<'_> {
    fn sectors(&self) -> u64 {
        self.sectors
    }
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> sora_install::Result<()> {
        for (i, c) in buf.chunks_mut(MAX_SECTORS * 512).enumerate() {
            let b = self.s.read(self.id, lba + (i * MAX_SECTORS) as u64, (c.len() / 512) as u32).map_err(|_| sora_install::Error::Io)?;
            if b.len() != c.len() {
                return Err(sora_install::Error::Io);
            }
            c.copy_from_slice(&b);
        }
        Ok(())
    }
    fn write(&mut self, lba: u64, data: &[u8]) -> sora_install::Result<()> {
        for (i, c) in data.chunks(MAX_SECTORS * 512).enumerate() {
            self.s.write(self.id, lba + (i * MAX_SECTORS) as u64, c).map_err(|_| sora_install::Error::Io)?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Opts {
    list: bool,
    yes: bool,
    url: Option<String>,
    channel: Option<String>,
    disk: Option<String>,
    prefs: Vec<(&'static str, String)>,
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |name: &str| it.next().cloned().ok_or_else(|| format!("{name} precisa de um valor"));
        match a.as_str() {
            "--list" => o.list = true,
            "--yes" | "-y" => o.yes = true,
            "--channel" => o.channel = Some(value("--channel")?),
            "--disk" => o.disk = Some(value("--disk")?),
            "--language" => o.prefs.push(("language", value("--language")?)),
            "--layout" => o.prefs.push(("layout", value("--layout")?)),
            "--utc-offset" => o.prefs.push(("utc-offset", value("--utc-offset")?)),
            "--clock-24h" => o.prefs.push(("clock-24h", value("--clock-24h")?)),
            "--theme" => o.prefs.push(("theme", value("--theme")?)),
            u if u.starts_with("http://") || u.starts_with("https://") => o.url = Some(u.to_string()),
            _ => return Err(USAGE.to_string()),
        }
    }
    Ok(o)
}

pub fn main(io: &mut Io) -> u8 {
    let o = match parse(&io.rest()) {
        Ok(o) => o,
        Err(e) => {
            io.fail(&e);
            return 2;
        }
    };
    match run(io, o) {
        Ok(()) => 0,
        Err(e) => {
            io.fail(&e);
            1
        }
    }
}

fn mib(sectors: u64) -> u64 {
    sectors * 512 / (1 << 20)
}

fn list(io: &mut Io) -> Result<(), String> {
    let disks = io.storage()?.disks();
    io.puts("ID  NOME      TAMANHO    GRAVÁVEL\n");
    for d in &disks {
        io.puts(&format!("{:<3} {:<9} {:>6} MiB  {}\n", d.id, d.name, mib(d.sectors), if d.read_only { "não" } else { "sim" }));
    }
    Ok(())
}

fn pick_disk(io: &mut Io, want: &str) -> Result<DiskEntry, String> {
    let disks = io.storage()?.disks();
    let d = disks
        .iter()
        .find(|d| d.name == want || d.id.to_string() == want)
        .ok_or_else(|| format!("disco desconhecido: {want} (veja: install --list)"))?;
    if d.read_only {
        return Err(format!("o disco {} está protegido contra escrita (boot, /sys, /data, USB ou sem driver de escrita)", d.name));
    }
    Ok(d.clone())
}

fn normalize(url: &str) -> String {
    if url.ends_with('/') { url.to_string() } else { format!("{url}/") }
}

fn repo(io: &mut Io, given: Option<&str>) -> Result<String, String> {
    if let Some(u) = given {
        return Ok(normalize(u));
    }
    let b = io.input(REPO_FILE).map_err(|_| "informe a URL do repositório (ex.: install http://servidor/soraos --disk nv1)".to_string())?;
    let u = String::from_utf8_lossy(&b).lines().next().unwrap_or("").trim().to_string();
    if !u.starts_with("http://") && !u.starts_with("https://") {
        return Err("URL do repositório inválida em .sora-update-repo".to_string());
    }
    Ok(normalize(&u))
}

/// Item do índice assinado.
struct Item {
    size: u64,
    sha256: [u8; 32],
    file: String,
}

fn unhex(s: &str) -> Option<[u8; 32]> {
    let b = s.as_bytes();
    if b.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        let hi = (b[2 * i] as char).to_digit(16)?;
        let lo = (b[2 * i + 1] as char).to_digit(16)?;
        *o = (hi * 16 + lo) as u8;
    }
    Some(out)
}

fn items(text: &str, name: &str) -> Result<Item, String> {
    for l in text.lines() {
        let f: Vec<&str> = l.split(' ').collect();
        if let [n, size, sha, file] = f.as_slice()
            && *n == name
        {
            return Ok(Item {
                size: size.parse().map_err(|_| "resposta do sistema inválida".to_string())?,
                sha256: unhex(sha).ok_or("resposta do sistema inválida")?,
                file: file.to_string(),
            });
        }
    }
    Err(format!("o índice não traz '{name}' (o repositório não publica o instalador)"))
}

/// Baixa um arquivo pequeno inteiro e confere tamanho e SHA-256 contra o índice assinado.
fn fetch_small(io: &mut Io, base: &str, item: &Item, max: usize, what: &str) -> Result<Vec<u8>, String> {
    if item.size == 0 || item.size > max as u64 {
        return Err(format!("{what}: tamanho {} fora do limite ({max} bytes)", item.size));
    }
    let url = format!("{base}{}", item.file);
    say(io, &format!("baixando {what} ({} bytes)\n", item.size));
    let r = web::fetch(io, &url, TIMEOUT_MS)?;
    if r.status != 200 {
        return Err(format!("{url}: o servidor respondeu HTTP {}", r.status));
    }
    if r.body.len() as u64 != item.size {
        return Err(format!("{what}: recebi {} bytes, o índice anunciou {}", r.body.len(), item.size));
    }
    if Sha256::digest(&r.body).as_slice() != item.sha256 {
        return Err(format!("{what}: o SHA-256 não confere com o do índice assinado"));
    }
    Ok(r.body)
}

fn ask(io: &mut Io, prompt: &str, default: &str) -> String {
    io.puts(&format!("{prompt} [{default}]: "));
    match io.read_line().map(|s| s.trim().to_string()) {
        Some(s) if !s.is_empty() => s,
        _ => default.to_string(),
    }
}

/// Escreve uma linha de andamento e entrega na hora (o instalador gráfico lê a saída enquanto roda).
fn say(io: &mut Io, line: &str) {
    io.puts(line);
    io.flush();
}

fn io_err(e: sora_install::Error) -> String {
    format!("{e}")
}

fn run(io: &mut Io, o: Opts) -> Result<(), String> {
    if o.list {
        return list(io);
    }
    let want = o.disk.clone().ok_or_else(|| USAGE.to_string())?;
    let disk = pick_disk(io, &want)?;
    let channel = match o.channel.clone() {
        Some(c) => c,
        None => match io.input(CHANNEL_FILE) {
            Ok(b) => String::from_utf8_lossy(&b).trim().to_string(),
            Err(_) => "stable".to_string(),
        },
    };
    if !["stable", "testing"].contains(&channel.as_str()) {
        return Err(format!("canal desconhecido: {channel} (use stable ou testing)"));
    }
    let base = repo(io, o.url.as_deref())?;

    // As escolhas do usuário (idioma, teclado, fuso...) antes de qualquer coisa ser gravada.
    let mut prefs = Prefs::default();
    for (k, v) in &o.prefs {
        prefs.set(k, v)?;
    }
    if !o.yes {
        for (key, label) in [("language", "Idioma (pt-BR, en)"), ("layout", "Teclado (us, br-abnt2)"), ("utc-offset", "Fuso em minutos a leste de UTC (Brasília: -180)")] {
            if o.prefs.iter().any(|(k, _)| *k == key) {
                continue;
            }
            loop {
                let default = prefs.get(key).unwrap_or_default();
                let v = ask(io, label, &default);
                match prefs.set(key, &v) {
                    Ok(()) => break,
                    Err(e) => io.puts(&format!("{e}\n")),
                }
            }
        }
    }

    // O índice assinado: a lista do que baixar, com tamanho e hash.
    say(io, &format!("conferindo o canal {channel} em {base}\n"));
    let r = web::fetch(io, &format!("{base}os-{channel}"), TIMEOUT_MS)?;
    if r.status != 200 {
        return Err(format!("{base}os-{channel}: o servidor respondeu HTTP {}", r.status));
    }
    let listing = io.update()?.files(&channel, &r.body)?;
    let sysimg = items(&listing, "sysimg")?;
    let kernel = items(&listing, "kernel")?;
    let loader = items(&listing, "bootloader")?;
    let json = items(&listing, "boot-json")?;
    if sysimg.size == 0 || sysimg.size > sora_install_max_image() {
        return Err(format!("imagem do sistema com tamanho fora do limite ({} bytes)", sysimg.size));
    }

    let layout = {
        let t = DiskTarget { s: io.storage()?, id: disk.id, sectors: disk.sectors };
        sora_install::plan_layout(&t, sysimg.size).map_err(io_err)?
    };
    io.puts(&format!(
        "disco {} ({} MiB): TODO o conteúdo será apagado.\nidioma {}, teclado {}, fuso {} min\n",
        disk.name,
        mib(disk.sectors),
        prefs.get("language").unwrap_or_default(),
        prefs.get("layout").unwrap_or_default(),
        prefs.get("utc-offset").unwrap_or_default(),
    ));
    if !o.yes {
        let said = ask(io, &format!("Digite o nome do disco ({}) para confirmar", disk.name), "");
        if said != disk.name {
            return Err("não confirmado; nada foi gravado".to_string());
        }
    }

    // Arquivos pequenos primeiro (falha cedo, antes de tocar no disco).
    let boot_efi = fetch_small(io, &base, &loader, MAX_BOOT_EFI, "bootloader")?;
    let kernel_bin = fetch_small(io, &base, &kernel, MAX_KERNEL, "kernel")?;
    let boot_json = fetch_small(io, &base, &json, MAX_BOOT_JSON, "boot.json")?;
    let files = Files { boot_efi: &boot_efi, kernel: &kernel_bin, boot_json: &boot_json };

    // Gravação: GPT, ESP, imagem no slot A, /data, e por último o controle.
    say(io, "gravando a tabela de partições e a ESP\n");
    let mut guid = [0u8; 16];
    // Identificador único do disco: aleatório do sistema; sem entropia, deriva do índice assinado.
    let random_ok = io.tls_env().is_some_and(|e| (e.random)(&mut guid));
    if !random_ok {
        guid.copy_from_slice(&Sha256::digest(&r.body)[..16]);
    }
    {
        let mut t = DiskTarget { s: io.storage()?, id: disk.id, sectors: disk.sectors };
        sora_install::write_gpt(&mut t, &layout, sora_install::Guid(guid)).map_err(io_err)?;
        sora_install::write_esp(&mut t, &layout, &files).map_err(io_err)?;
    }

    let url = format!("{base}{}", sysimg.file);
    say(io, &format!("baixando e gravando o sistema ({} bytes)\n", sysimg.size));
    let mut writer = Some(SlotWriter::new(&layout).map_err(io_err)?);
    let mut total = 0u64;
    let mut last_pct = 101u64;
    let status = web::fetch_to_storage(io, &url, TIMEOUT_MS, sysimg.size as usize, &mut |st, d, say| {
        total += d.len() as u64;
        let pct = (total * 100 / sysimg.size.max(1)).min(100);
        if pct != last_pct {
            last_pct = pct;
            say(&format!("progresso {pct}%\n"));
        }
        let w = writer.as_mut().ok_or("download já terminou")?;
        let mut t = DiskTarget { s: st, id: disk.id, sectors: disk.sectors };
        w.write(&mut t, d).map_err(io_err)
    })?;
    if status != 200 {
        return Err(format!("{url}: o servidor respondeu HTTP {status}"));
    }
    if total != sysimg.size {
        return Err(format!("{url}: recebi {total} bytes, o índice anunciou {}", sysimg.size));
    }
    let done = {
        let mut t = DiskTarget { s: io.storage()?, id: disk.id, sectors: disk.sectors };
        writer.take().ok_or("download já terminou")?.finish_full(&mut t).map_err(io_err)?
    };
    if done.sha256 != sysimg.sha256 {
        return Err("a imagem baixada não confere com o SHA-256 do índice assinado; o disco NÃO foi marcado como sistema".to_string());
    }
    let generation = done.header.ok_or("a imagem baixada não tem cabeçalho de sysimg válido")?.generation;

    say(io, "conferindo o que foi gravado\n");
    let mut t = DiskTarget { s: io.storage()?, id: disk.id, sectors: disk.sectors };
    sora_install::verify_slot(&mut t, &layout, done.len, &done.sha256).map_err(io_err)?;
    sora_install::write_data(&mut t, &layout, &prefs, generation ^ 0x534F_5241_4F53).map_err(io_err)?;
    sora_install::write_control(&mut t, &layout, generation).map_err(io_err)?;
    let report = sora_install::verify(&mut t, &layout, &files).map_err(io_err)?;
    io.puts(&format!(
        "instalado no disco {}: geração {}, imagem de {} bytes. Reinicie pelo disco {} para usar o sistema.\n",
        disk.name, report.generation, report.image_len, disk.name
    ));
    Ok(())
}

fn sora_install_max_image() -> u64 {
    64 << 20
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::UpdateOps;
    use crate::testing::Canned;
    use sora_host_common::update::{BootStatus, Installed};
    use sora_install::Files;
    use sora_sysimg::build_image;

    const SEED: [u8; 32] = [7; 32];
    const SECTORS: u64 = 232 * 2048;

    struct Disks {
        mem: Vec<u8>,
        list: Vec<DiskEntry>,
        writes: usize,
    }

    impl Disks {
        fn new() -> Self {
            Disks {
                mem: vec![0; SECTORS as usize * 512],
                list: vec![
                    DiskEntry { id: 0, name: "sys".into(), sectors: 4096, read_only: true },
                    DiskEntry { id: 1, name: "nv1".into(), sectors: SECTORS, read_only: false },
                ],
                writes: 0,
            }
        }
    }

    impl StorageOps for Disks {
        fn disks(&mut self) -> Vec<DiskEntry> {
            self.list.clone()
        }
        fn read(&mut self, disk: u32, lba: u64, count: u32) -> Result<Vec<u8>, String> {
            assert!((1..=256).contains(&count) && disk == 1);
            let at = lba as usize * 512;
            self.mem.get(at..at + count as usize * 512).map(<[u8]>::to_vec).ok_or_else(|| "fora do disco".to_string())
        }
        fn write(&mut self, disk: u32, lba: u64, data: &[u8]) -> Result<(), String> {
            assert!(disk == 1, "gravou num disco que não era o escolhido");
            assert!(!data.is_empty() && data.len() % 512 == 0 && data.len() <= 256 * 512);
            self.writes += 1;
            let at = lba as usize * 512;
            self.mem.get_mut(at..at + data.len()).ok_or("fora do disco")?.copy_from_slice(data);
            Ok(())
        }
    }

    /// `files` do host: lê o texto do índice de mentira (o "índice" que o servidor entrega é a própria
    /// listagem), como o kernel faria com a assinatura conferida.
    struct Host {
        refuse: bool,
    }
    impl UpdateOps for Host {
        fn status(&mut self) -> Result<BootStatus, String> {
            Err("sem status".into())
        }
        fn install_url(&mut self, _: &str) -> Result<Installed, String> {
            Err("não".into())
        }
        fn check(&mut self, _: &str, _: &[u8]) -> Result<String, String> {
            Err("não".into())
        }
        fn files(&mut self, channel: &str, index: &[u8]) -> Result<String, String> {
            if self.refuse || channel != "stable" {
                return Err("índice recusado: assinatura".into());
            }
            Ok(String::from_utf8_lossy(index).into_owned())
        }
        fn image_begin(&mut self, _: u64) -> Result<(), String> {
            Err("não".into())
        }
        fn image_write(&mut self, _: &[u8]) -> Result<(), String> {
            Err("não".into())
        }
        fn image_commit(&mut self) -> Result<Installed, String> {
            Err("não".into())
        }
    }

    struct Repo {
        index: Vec<u8>,
        efi: Vec<u8>,
        kernel: Vec<u8>,
        json: Vec<u8>,
        image: Vec<u8>,
    }

    fn hex(d: &[u8]) -> String {
        d.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn repo(corrupt_kernel_hash: bool) -> Repo {
        let big: Vec<u8> = (0..400_000u32).map(|i| (i % 251) as u8).collect();
        let image = build_image(&[("/etc/a", &b"um"[..]), ("/etc/big", &big[..])], 12, &SEED);
        let efi = b"MZ-bootloader".to_vec();
        let kernel: Vec<u8> = (0..2 * 1024 * 1024u32).map(|i| (i % 249) as u8).collect();
        let json = br#"{"frame_buffer":{}}"#.to_vec();
        let line = |n: &str, f: &str, b: &[u8], bad: bool| {
            let mut h = Sha256::digest(b).to_vec();
            if bad {
                h[0] ^= 1;
            }
            format!("{n} {} {} {f}\n", b.len(), hex(&h))
        };
        let index = format!(
            "{}{}{}{}",
            line("sysimg", "os.img", &image, false),
            line("kernel", "kernel-x86_64", &kernel, corrupt_kernel_hash),
            line("bootloader", "bootloader", &efi, false),
            line("boot-json", "boot.json", &json, false),
        );
        Repo { index: index.into_bytes(), efi, kernel, json, image }
    }

    fn ok(body: &[u8]) -> Vec<u8> {
        let mut r = format!("HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()).into_bytes();
        r.extend_from_slice(body);
        r
    }

    /// Conexões na ordem em que o `install` as abre: índice, bootloader, kernel, boot.json, imagem.
    fn conns(r: &Repo, image: &[u8]) -> Vec<Vec<Vec<u8>>> {
        vec![vec![ok(&r.index)], vec![ok(&r.efi)], vec![ok(&r.kernel)], vec![ok(&r.json)], vec![ok(image)]]
    }

    fn run(args: &[&str], stdin: &[&str], conns: Vec<Vec<Vec<u8>>>, disks: &mut Disks, host: &mut Host) -> (u8, String, String) {
        let mut net = Canned::conns(conns);
        let mut lines: std::collections::VecDeque<Vec<u8>> = stdin.iter().map(|l| format!("{l}\n").into_bytes()).collect();
        let mut stdin = || lines.pop_front();
        let mut read = |_: &str| Err::<Vec<u8>, String>("não existe".into());
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut sink = |fd: u8, b: &[u8]| if fd == 1 { out.extend_from_slice(b) } else { err.extend_from_slice(b) };
        let mut full = vec!["install".to_string()];
        full.extend(args.iter().map(|s| s.to_string()));
        let mut io = Io::new(full, vec![], &mut stdin, &mut read, &mut sink).with_net(&mut net).with_update(host).with_storage(disks);
        let code = crate::run(&mut io);
        drop(io);
        (code, String::from_utf8_lossy(&out).into_owned(), String::from_utf8_lossy(&err).into_owned())
    }

    fn reread(d: &mut Disks, r: &Repo) -> sora_install::Report {
        struct T<'a>(&'a mut Disks);
        impl Target for T<'_> {
            fn sectors(&self) -> u64 {
                SECTORS
            }
            fn read(&mut self, lba: u64, buf: &mut [u8]) -> sora_install::Result<()> {
                let at = lba as usize * 512;
                buf.copy_from_slice(&self.0.mem[at..at + buf.len()]);
                Ok(())
            }
            fn write(&mut self, _: u64, _: &[u8]) -> sora_install::Result<()> {
                unreachable!()
            }
        }
        let layout = sora_parts::layout::plan(SECTORS, r.image.len() as u64).unwrap();
        sora_install::verify(&mut T(d), &layout, &Files { boot_efi: &r.efi, kernel: &r.kernel, boot_json: &r.json }).unwrap()
    }

    const BASE: &str = "http://h/repo";

    #[test]
    fn installs_with_flags_and_reads_back() {
        let r = repo(false);
        let (mut d, mut h) = (Disks::new(), Host { refuse: false });
        let args = [BASE, "--disk", "nv1", "--language", "en", "--layout", "br-abnt2", "--utc-offset", "-180", "--yes"];
        let (code, out, err) = run(&args, &[], conns(&r, &r.image), &mut d, &mut h);
        assert_eq!((code, err.as_str()), (0, ""), "{out}");
        assert!(out.contains("geração 12") && out.contains("Reinicie pelo disco nv1"), "{out}");
        assert_eq!(reread(&mut d, &r).generation, 12);
        // A imagem veio em pedaços do TLS/HTTP: várias escritas de até 256 setores.
        assert!(d.writes > 5, "{}", d.writes);
    }

    #[test]
    fn asks_for_missing_choices_and_the_disk_name() {
        let r = repo(false);
        let (mut d, mut h) = (Disks::new(), Host { refuse: false });
        // idioma, teclado (inválido, repete), fuso, confirmação.
        let (code, out, err) = run(&[BASE, "--disk", "1"], &["en", "dvorak", "br-abnt2", "-180", "nv1"], conns(&r, &r.image), &mut d, &mut h);
        assert_eq!((code, err.as_str()), (0, ""), "{out}");
        assert!(out.contains("layout desconhecido: dvorak"), "{out}");
        assert!(out.contains("idioma en, teclado br-abnt2, fuso -180 min"), "{out}");
        reread(&mut d, &r);
    }

    #[test]
    fn wrong_confirmation_writes_nothing() {
        let r = repo(false);
        let (mut d, mut h) = (Disks::new(), Host { refuse: false });
        let (code, _, err) = run(&[BASE, "--disk", "nv1"], &["", "", "", "sys"], conns(&r, &r.image), &mut d, &mut h);
        assert_eq!(code, 1);
        assert!(err.contains("não confirmado"), "{err}");
        assert_eq!(d.writes, 0);
    }

    #[test]
    fn refuses_protected_unknown_and_missing_disks() {
        let r = repo(false);
        let (mut d, mut h) = (Disks::new(), Host { refuse: false });
        let (c, _, e) = run(&[BASE, "--disk", "sys", "--yes"], &[], vec![], &mut d, &mut h);
        assert!(c == 1 && e.contains("protegido contra escrita"), "{e}");
        let (c, _, e) = run(&[BASE, "--disk", "zz", "--yes"], &[], vec![], &mut d, &mut h);
        assert!(c == 1 && e.contains("disco desconhecido"), "{e}");
        let (c, _, e) = run(&[BASE, "--yes"], &[], vec![], &mut d, &mut h);
        assert!(c == 2 || e.contains("uso:"), "{e}");
        assert_eq!(d.writes, 0);
        let _ = r;
        let (c, o, _) = run(&["--list"], &[], vec![], &mut d, &mut h);
        assert_eq!(c, 0);
        assert!(o.contains("sys") && o.contains("não") && o.contains("nv1") && o.contains("sim"), "{o}");
    }

    #[test]
    fn a_file_that_does_not_match_the_signed_index_stops_before_the_disk_is_touched() {
        let r = repo(true);
        let (mut d, mut h) = (Disks::new(), Host { refuse: false });
        let (code, _, err) = run(&[BASE, "--disk", "nv1", "--yes"], &[], conns(&r, &r.image), &mut d, &mut h);
        assert_eq!(code, 1);
        assert!(err.contains("kernel") && err.contains("SHA-256"), "{err}");
        assert_eq!(d.writes, 0);
        // Índice que o sistema recusa (assinatura).
        let r = repo(false);
        let (mut d, mut h) = (Disks::new(), Host { refuse: true });
        let (code, _, err) = run(&[BASE, "--disk", "nv1", "--yes"], &[], conns(&r, &r.image), &mut d, &mut h);
        assert!(code == 1 && err.contains("índice recusado"), "{err}");
        assert_eq!(d.writes, 0);
    }

    #[test]
    fn a_corrupted_image_never_becomes_a_system() {
        let r = repo(false);
        let (mut d, mut h) = (Disks::new(), Host { refuse: false });
        let mut bad = r.image.clone();
        let mid = bad.len() / 2;
        bad[mid] ^= 1;
        let (code, _, err) = run(&[BASE, "--disk", "nv1", "--yes"], &[], conns(&r, &bad), &mut d, &mut h);
        assert_eq!(code, 1);
        assert!(err.contains("não confere"), "{err}");
        // O controle (que faz o disco valer) não foi gravado.
        let layout = sora_parts::layout::plan(SECTORS, r.image.len() as u64).unwrap();
        let ctl = layout.get(sora_parts::layout::Role::Control).unwrap().first_lba as usize * 512;
        assert!(d.mem[ctl..ctl + 512].iter().all(|&b| b == 0));
        // Imagem curta (a conexão acabou antes).
        let (mut d, mut h) = (Disks::new(), Host { refuse: false });
        let (code, _, err) = run(&[BASE, "--disk", "nv1", "--yes"], &[], conns(&r, &r.image[..1000]), &mut d, &mut h);
        assert!(code == 1 && err.contains("bytes"), "{err}");
        assert!(d.mem[ctl..ctl + 512].iter().all(|&b| b == 0));
    }
}
