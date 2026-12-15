//! `update` — estado e atualização do sistema (C9b, I6, ADR-038).
//!
//! ```text
//! update                       estado do boot (slot A/B, geração) e canal escolhido
//! update channel [CANAL]       mostra ou escolhe o canal (stable ou testing)
//! update check [URL]           confere se há geração nova no canal (guarda a URL em .sora-update-repo)
//! update upgrade [URL]         baixa e instala a geração nova do canal (vale no próximo boot)
//! update URL                   instala uma imagem direta (http:// pelo kernel, https:// em partes)
//! ```
//! `--channel CANAL` vale só para aquela execução. Quem baixa é este programa (`http://` ou
//! `https://`); quem **confia** é o sistema (`sora:app/update`): o índice do canal e a imagem
//! passam por assinatura ed25519, hashes e geração maior que a atual antes de qualquer gravação.
//! O índice do canal é o arquivo `os-<canal>` ao lado da imagem.

use sora_host_common::update::{Installed, slot_name};

use crate::{Io, http, web};

const REPO_FILE: &str = ".sora-update-repo";
const CHANNEL_FILE: &str = ".sora-update-channel";
const DEFAULT_CHANNEL: &str = "stable";
const CHANNELS: [&str; 2] = ["stable", "testing"];
const TIMEOUT_MS: u32 = 30_000;
/// Maior imagem aceita (o mesmo teto da sysimg).
const MAX_IMAGE: usize = 64 << 20;
/// Pedaço entregue ao sistema de cada vez.
const CHUNK: usize = 256 * 1024;
const USAGE: &str = "uso: update | channel [stable|testing] | check [URL] | upgrade [URL] | URL";

pub fn main(io: &mut Io) -> u8 {
    let mut args = io.rest();
    // `--channel X` (em qualquer posição).
    let mut channel_opt = None;
    if let Some(i) = args.iter().position(|a| a == "--channel") {
        if i + 1 >= args.len() {
            io.fail("--channel precisa de um valor (stable ou testing)");
            return 2;
        }
        channel_opt = Some(args.remove(i + 1));
        args.remove(i);
    }
    let r = match args.first().map(String::as_str) {
        None => status(io),
        Some("-h" | "--help") => {
            io.puts(&format!("{USAGE}\n"));
            Ok(())
        }
        Some("channel") if args.len() <= 2 => channel_cmd(io, args.get(1).map(String::as_str)),
        Some("check") if args.len() <= 2 => check(io, args.get(1).map(String::as_str), channel_opt.as_deref()).map(|_| ()),
        Some("upgrade") if args.len() <= 2 => upgrade(io, args.get(1).map(String::as_str), channel_opt.as_deref()),
        Some(url) if args.len() == 1 && (url.starts_with("http://") || url.starts_with("https://")) => direct(io, url),
        _ => {
            io.fail(USAGE);
            return 2;
        }
    };
    match r {
        Ok(()) => 0,
        Err(e) => {
            io.fail(&e);
            1
        }
    }
}

fn valid_channel(c: &str) -> Result<&str, String> {
    if CHANNELS.contains(&c) { Ok(c) } else { Err(format!("canal desconhecido: {c} (use stable ou testing)")) }
}

fn saved_channel(io: &mut Io) -> String {
    match io.input(CHANNEL_FILE) {
        Ok(b) => {
            let t = String::from_utf8_lossy(&b).trim().to_string();
            if CHANNELS.contains(&t.as_str()) { t } else { DEFAULT_CHANNEL.to_string() }
        }
        Err(_) => DEFAULT_CHANNEL.to_string(),
    }
}

fn channel(io: &mut Io, opt: Option<&str>) -> Result<String, String> {
    match opt {
        Some(c) => valid_channel(c).map(str::to_string),
        None => Ok(saved_channel(io)),
    }
}

fn status(io: &mut Io) -> Result<(), String> {
    let s = io.update()?.status()?;
    if s.slot == sora_host_common::update::RAMDISK {
        io.puts(&format!("sistema: ramdisk (sem disco A/B), geração {}\n", s.generation));
    } else {
        io.puts(&format!("sistema: slot {}, geração {}\n", slot_name(s.slot), s.generation));
    }
    if s.fell_back {
        io.puts("aviso: o slot preferido falhou; o sistema subiu pelo reserva\n");
    }
    if s.staged != 0 {
        io.puts(&format!("atualização à espera do próximo boot: geração {}\n", s.staged));
    } else {
        io.puts("nenhuma atualização à espera\n");
    }
    let c = saved_channel(io);
    io.puts(&format!("canal: {c}\n"));
    Ok(())
}

fn channel_cmd(io: &mut Io, new: Option<&str>) -> Result<(), String> {
    match new {
        None => {
            let c = saved_channel(io);
            io.puts(&format!("{c}\n"));
        }
        Some(c) => {
            let c = valid_channel(c)?;
            io.write_file(CHANNEL_FILE, format!("{c}\n").as_bytes())?;
            io.puts(&format!("canal: {c}\n"));
        }
    }
    Ok(())
}

/// `https://host/dir` → `https://host/dir/`.
fn normalize(url: &str) -> Result<String, String> {
    let u = url.trim();
    if !u.starts_with("http://") && !u.starts_with("https://") {
        return Err(format!("URL do repositório inválida: {u} (use http:// ou https://)"));
    }
    Ok(if u.ends_with('/') { u.to_string() } else { format!("{u}/") })
}

fn repo_url(io: &mut Io, given: Option<&str>) -> Result<String, String> {
    if let Some(u) = given {
        return normalize(u);
    }
    let b = io.input(REPO_FILE).map_err(|_| "nenhum repositório configurado (use: update check URL)".to_string())?;
    normalize(String::from_utf8_lossy(&b).lines().next().unwrap_or(""))
}

fn get(io: &mut Io, url: &str) -> Result<Vec<u8>, String> {
    let r = web::fetch(io, url, TIMEOUT_MS)?;
    if r.status != 200 {
        return Err(format!("{url}: o servidor respondeu HTTP {}", r.status));
    }
    Ok(r.body)
}

/// Resposta conferida do `check`.
struct Found {
    channel: String,
    generation: u64,
    size: u64,
    file: String,
    newer: bool,
    base: String,
}

fn parse_found(text: &str, base: &str) -> Result<Found, String> {
    let f: Vec<&str> = text.split(' ').collect();
    match f.as_slice() {
        [channel, generation, size, _sha, file, state] => Ok(Found {
            channel: channel.to_string(),
            generation: generation.parse().map_err(|_| "resposta do sistema inválida".to_string())?,
            size: size.parse().map_err(|_| "resposta do sistema inválida".to_string())?,
            file: file.to_string(),
            newer: *state == "novo",
            base: base.to_string(),
        }),
        _ => Err("resposta do sistema inválida".to_string()),
    }
}

fn check(io: &mut Io, url: Option<&str>, channel_opt: Option<&str>) -> Result<Found, String> {
    let base = repo_url(io, url)?;
    let ch = channel(io, channel_opt)?;
    let data = get(io, &format!("{base}os-{ch}"))?;
    let text = io.update()?.check(&ch, &data)?;
    if url.is_some() {
        // Guardar a URL é uma comodidade: sem pasta gravável, o `check` vale mesmo assim.
        let _ = io.write_file(REPO_FILE, format!("{base}\n").as_bytes());
    }
    let f = parse_found(&text, &base)?;
    if f.newer {
        io.puts(&format!("canal {}: geração {} disponível ({} bytes)\n", f.channel, f.generation, f.size));
    } else {
        io.puts(&format!("canal {}: o sistema já está em dia (geração {} é a mais nova)\n", f.channel, f.generation));
    }
    Ok(f)
}

fn upgrade(io: &mut Io, url: Option<&str>, channel_opt: Option<&str>) -> Result<(), String> {
    let f = check(io, url, channel_opt)?;
    if !f.newer {
        return Ok(());
    }
    let image_url = format!("{}{}", f.base, f.file);
    let done = download(io, &image_url, f.size)?;
    report(io, &done);
    Ok(())
}

fn report(io: &mut Io, i: &Installed) {
    io.puts(&format!(
        "instalada no slot {}: geração {} ({} arquivos); vale no próximo boot\n",
        slot_name(i.slot),
        i.generation,
        i.files
    ));
}

/// Baixa `url` (`size` bytes) em pedaços direto para o sistema e manda conferir e gravar.
fn download(io: &mut Io, url: &str, size: u64) -> Result<Installed, String> {
    io.puts(&format!("baixando {url} ({size} bytes)\n"));
    io.update()?.image_begin(size)?;
    let mut pending: Vec<u8> = Vec::with_capacity(CHUNK);
    let mut total = 0u64;
    let status = web::fetch_to(io, url, TIMEOUT_MS, size as usize, &mut |up, d| {
        total += d.len() as u64;
        pending.extend_from_slice(d);
        if pending.len() >= CHUNK {
            up.image_write(&pending)?;
            pending.clear();
        }
        Ok(())
    })?;
    if status != 200 {
        return Err(format!("{url}: o servidor respondeu HTTP {status}"));
    }
    let up = io.update()?;
    if !pending.is_empty() {
        up.image_write(&pending)?;
    }
    if total != size {
        return Err(format!("{url}: recebi {total} bytes, o índice anunciou {size}"));
    }
    up.image_commit()
}

/// Imagem direta: `http://` pelo kernel; `https://` em partes (o tamanho vem de um `HEAD`).
fn direct(io: &mut Io, url: &str) -> Result<(), String> {
    if url.starts_with("http://") {
        io.puts(&format!("baixando {url}\n"));
        let i = io.update()?.install_url(url)?;
        report(io, &i);
        return Ok(());
    }
    let size = head_length(io, url)?;
    if size == 0 || size > MAX_IMAGE as u64 {
        return Err(format!("{url}: tamanho da imagem fora do limite ({size} bytes)"));
    }
    let done = download(io, url, size)?;
    report(io, &done);
    Ok(())
}

fn head_length(io: &mut Io, url: &str) -> Result<u64, String> {
    let env = io.tls_env().map(|e| http::Tls { random: e.random, now: e.now });
    let n = io.net()?;
    let r = http::get(n, env.as_ref(), url, true, TIMEOUT_MS, 5).map_err(|e| e.message())?;
    if r.status != 200 {
        return Err(format!("{url}: o servidor respondeu HTTP {}", r.status));
    }
    r.header("content-length")
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| format!("{url}: o servidor não informou o tamanho (Content-Length)"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::UpdateOps;
    use crate::testing::Canned;
    use sora_host_common::update::BootStatus;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Mock {
        checked: Vec<(String, usize)>,
        begun: Vec<u64>,
        written: Vec<u8>,
        commits: u32,
        urls: Vec<String>,
        /// Resposta do `check`.
        reply: String,
    }
    impl UpdateOps for Mock {
        fn status(&mut self) -> Result<BootStatus, String> {
            Ok(BootStatus { slot: 0, generation: 5, fell_back: false, staged: 7 })
        }
        fn install_url(&mut self, url: &str) -> Result<Installed, String> {
            self.urls.push(url.to_string());
            Ok(Installed { slot: 1, generation: 9, files: 3 })
        }
        fn check(&mut self, channel: &str, index: &[u8]) -> Result<String, String> {
            self.checked.push((channel.to_string(), index.len()));
            if index == b"RUIM" { Err("índice recusado: assinatura".into()) } else { Ok(self.reply.clone()) }
        }
        fn image_begin(&mut self, size: u64) -> Result<(), String> {
            self.begun.push(size);
            self.written.clear();
            Ok(())
        }
        fn image_write(&mut self, data: &[u8]) -> Result<(), String> {
            self.written.extend_from_slice(data);
            Ok(())
        }
        fn image_commit(&mut self) -> Result<Installed, String> {
            self.commits += 1;
            Ok(Installed { slot: 1, generation: 9, files: 3 })
        }
    }

    fn ok(body: &[u8]) -> Vec<u8> {
        let mut r = format!("HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()).into_bytes();
        r.extend_from_slice(body);
        r
    }

    type Out = (u8, String, String, BTreeMap<String, String>, String);

    fn run(args: &[&str], files: &[(&str, &str)], conns: Vec<Vec<Vec<u8>>>, mock: &mut Mock) -> Out {
        let mut net = Canned::conns(conns);
        let store = std::cell::RefCell::new(files.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<_, _>>());
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut stdin = || None;
        let mut read = |p: &str| store.borrow().get(p).map(|s| s.as_bytes().to_vec()).ok_or_else(|| "não existe".to_string());
        let mut sink = |fd: u8, b: &[u8]| if fd == 1 { out.extend_from_slice(b) } else { err.extend_from_slice(b) };
        let mut write = |p: &str, d: &[u8]| {
            store.borrow_mut().insert(p.to_string(), String::from_utf8_lossy(d).into_owned());
            Ok(())
        };
        let mut rm = |_: &str| Ok(());
        let mut full = vec!["update".to_string()];
        full.extend(args.iter().map(|s| s.to_string()));
        let mut io = Io::new(full, vec![], &mut stdin, &mut read, &mut sink)
            .with_net(&mut net)
            .with_write(&mut write, &mut rm)
            .with_update(mock);
        let code = crate::run(&mut io);
        drop(io);
        let sent = String::from_utf8_lossy(&net.sent).into_owned();
        let saved = store.borrow().clone();
        (code, String::from_utf8_lossy(&out).into_owned(), String::from_utf8_lossy(&err).into_owned(), saved, sent)
    }

    fn mock(state: &str) -> Mock {
        Mock { reply: format!("stable 9 10 {} sysimg-9.img {state}", "ab".repeat(32)), ..Mock::default() }
    }

    #[test]
    fn status_shows_slot_and_channel() {
        let mut m = mock("novo");
        let (c, o, _, _, _) = run(&[], &[(CHANNEL_FILE, "testing\n")], vec![], &mut m);
        assert_eq!(c, 0);
        assert_eq!(o, "sistema: slot A, geração 5\natualização à espera do próximo boot: geração 7\ncanal: testing\n");
    }

    #[test]
    fn channel_is_validated_and_saved() {
        let mut m = mock("novo");
        let (c, o, _, saved, _) = run(&["channel", "testing"], &[], vec![], &mut m);
        assert_eq!((c, o.as_str()), (0, "canal: testing\n"));
        assert_eq!(saved.get(CHANNEL_FILE).map(String::as_str), Some("testing\n"));
        let (c, _, e, _, _) = run(&["channel", "nightly"], &[], vec![], &mut m);
        assert_eq!(c, 1);
        assert!(e.contains("canal desconhecido"), "{e}");
        assert_eq!(run(&["channel"], &[], vec![], &mut m).1, "stable\n");
    }

    #[test]
    fn check_reports_new_and_current() {
        let mut m = mock("novo");
        let (c, o, _, saved, sent) = run(&["check", "http://h/repo"], &[], vec![vec![ok(b"INDICE")]], &mut m);
        assert_eq!(c, 0);
        assert!(sent.starts_with("GET /repo/os-stable HTTP/1.0"), "{sent}");
        assert_eq!(o, "canal stable: geração 9 disponível (10 bytes)\n");
        assert_eq!(saved.get(REPO_FILE).map(String::as_str), Some("http://h/repo/\n"));
        assert_eq!(m.checked, [("stable".to_string(), 6)]);
        let mut m = mock("atual");
        let (_, o, _, _, _) = run(&["check"], &[(REPO_FILE, "http://h/repo/\n")], vec![vec![ok(b"INDICE")]], &mut m);
        assert!(o.contains("já está em dia"), "{o}");
    }

    #[test]
    fn channel_option_overrides_the_saved_one() {
        let mut m = mock("novo");
        let (c, _, _, _, sent) = run(&["check", "--channel", "testing"], &[(REPO_FILE, "http://h/r/\n"), (CHANNEL_FILE, "stable\n")], vec![vec![ok(b"I")]], &mut m);
        assert_eq!(c, 0);
        assert!(sent.contains("GET /r/os-testing "), "{sent}");
        assert_eq!(m.checked[0].0, "testing");
        assert_eq!(run(&["check", "--channel"], &[], vec![], &mut m).0, 2);
        assert_eq!(run(&["check", "--channel", "x"], &[(REPO_FILE, "http://h/\n")], vec![], &mut m).0, 1);
    }

    #[test]
    fn upgrade_streams_the_image_in_chunks() {
        // Imagem de 600 KiB: passa de um pedaço (256 KiB) e é entregue em várias escritas.
        let image: Vec<u8> = (0..600 * 1024u32).map(|i| (i % 251) as u8).collect();
        let mut m = mock("novo");
        m.reply = format!("stable 9 {} {} sysimg-9.img novo", image.len(), "ab".repeat(32));
        let conns = vec![vec![ok(b"INDICE")], vec![ok(&image)]];
        let (c, o, e, _, sent) = run(&["upgrade", "http://h/r"], &[], conns, &mut m);
        assert_eq!((c, e.as_str()), (0, ""), "{o}");
        assert!(sent.contains("GET /r/sysimg-9.img "), "{sent}");
        assert_eq!(m.begun, [image.len() as u64]);
        assert_eq!(m.written, image);
        assert_eq!(m.commits, 1);
        assert!(o.contains("instalada no slot B: geração 9 (3 arquivos)"), "{o}");
    }

    #[test]
    fn upgrade_does_nothing_when_current() {
        let mut m = mock("atual");
        let (c, o, _, _, sent) = run(&["upgrade", "http://h/r"], &[], vec![vec![ok(b"I")]], &mut m);
        assert_eq!(c, 0);
        assert!(o.contains("em dia") && m.begun.is_empty() && !sent.contains("sysimg"), "{o}");
    }

    #[test]
    fn upgrade_rejects_a_short_download() {
        let mut m = mock("novo");
        m.reply = format!("stable 9 20 {} sysimg-9.img novo", "ab".repeat(32));
        // O índice anuncia 20 bytes, o servidor entrega 10.
        let (c, _, e, _, _) = run(&["upgrade", "http://h/r"], &[], vec![vec![ok(b"I")], vec![ok(b"0123456789")]], &mut m);
        assert_eq!(c, 1);
        assert!(e.contains("recebi 10 bytes"), "{e}");
        assert_eq!(m.commits, 0);
    }

    #[test]
    fn rejected_index_stops_before_any_download() {
        let mut m = mock("novo");
        let (c, _, e, _, _) = run(&["upgrade", "http://h/r"], &[], vec![vec![ok(b"RUIM")]], &mut m);
        assert_eq!(c, 1);
        assert!(e.contains("índice recusado"), "{e}");
        assert!(m.begun.is_empty());
    }

    #[test]
    fn direct_http_goes_through_the_kernel() {
        let mut m = mock("novo");
        let (c, o, _, _, _) = run(&["http://h/x.img"], &[], vec![], &mut m);
        assert_eq!(c, 0);
        assert_eq!(m.urls, ["http://h/x.img"]);
        assert!(o.contains("geração 9"), "{o}");
    }

    #[test]
    fn usage_errors() {
        let mut m = mock("novo");
        assert_eq!(run(&["foo"], &[], vec![], &mut m).0, 2);
        assert_eq!(run(&["check", "a", "b"], &[], vec![], &mut m).0, 2);
        let (c, _, e, _, _) = run(&["check"], &[], vec![], &mut m);
        assert_eq!(c, 1);
        assert!(e.contains("nenhum repositório"), "{e}");
    }
}
