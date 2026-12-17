//! `sh` — o shell do SORAOS (U1, ADR-028). A linguagem está em `libs/sh`; aqui ficam o terminal
//! e o `Host` que roda os programas com `proc.spawn-io` e canais.
//!
//! Uso: `sh` (interativo), `sh arquivo [args...]`, `sh -c 'comandos' [nome args...]`.
//! `sh --stdio` é o modo interativo de um terminal de janela: lê linhas da entrada padrão, escreve o
//! prompt e o resultado na saída padrão (o terminal faz o eco e a edição da linha).
//!
//! O diretório de trabalho (`cd`, `pwd`) é do processo e herdado pelos programas que o `sh` inicia.
//!
//! Limitações atuais: os estágios de um pipeline rodam em sequência (a saída de um é guardada
//! para o seguinte) e não há `&`.

use std::cell::{Cell, RefCell};

use sora_sdk::{App, cli, env, fs, ipc, proc, process, term};
use sora_sh::{Host, ParseError, Run, Shell};

struct Sh;

struct AppHost;

thread_local! {
    /// Modo `--stdio`: `read` e o laço interativo leem linhas da entrada padrão em vez do `term`.
    static STDIO: Cell<bool> = const { Cell::new(false) };
    static PENDING: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static EOF: Cell<bool> = const { Cell::new(false) };
}

/// Próxima linha da entrada padrão (sem o `\n`); `None` = fim da entrada.
fn stdin_line() -> Option<String> {
    loop {
        let hit = PENDING.with(|p| {
            let mut p = p.borrow_mut();
            let i = p.iter().position(|&b| b == b'\n')?;
            let line: Vec<u8> = p.drain(..=i).collect();
            Some(String::from_utf8_lossy(&line[..i]).into_owned())
        });
        if hit.is_some() {
            return hit;
        }
        if EOF.with(Cell::get) {
            return PENDING.with(|p| {
                let mut p = p.borrow_mut();
                (!p.is_empty()).then(|| String::from_utf8_lossy(&std::mem::take(&mut *p)).into_owned())
            });
        }
        match cli::read_chunk() {
            Some(d) => PENDING.with(|p| p.borrow_mut().extend_from_slice(&d)),
            None => EOF.with(|e| e.set(true)),
        }
    }
}

fn read_input_line() -> Option<String> {
    if STDIO.with(Cell::get) { stdin_line() } else { term::read_line() }
}

/// Quanto esperar por uma mensagem quando nada se mexe (ms).
const IDLE_MS: u32 = 5;
const CHUNK: usize = 4096;

impl Host for AppHost {
    fn exec(
        &mut self,
        argv: &[String],
        _env: &[(String, String)],
        stdin: Option<&[u8]>,
        out: &mut dyn FnMut(u8, &[u8]),
    ) -> i32 {
        let args: Vec<&str> = argv[1..].iter().map(String::as_str).collect();
        let (out_a, out_b) = match ipc::channel() {
            Ok(c) => c,
            Err(e) => {
                out(2, format!("sh: {e}\n").as_bytes());
                return 126;
            }
        };
        let (err_a, err_b) = match ipc::channel() {
            Ok(c) => c,
            Err(e) => {
                ipc::close(out_a);
                ipc::close(out_b);
                out(2, format!("sh: {e}\n").as_bytes());
                return 126;
            }
        };
        let (in_a, in_b) = match stdin {
            Some(_) => match ipc::channel() {
                Ok((a, b)) => (Some(a), Some(b)),
                Err(_) => (None, None),
            },
            None => (None, None),
        };
        let pid = match proc::spawn_io(&argv[0], &args, &[], in_b, Some(out_b), Some(err_b)) {
            Ok(p) => p,
            Err(e) => {
                for h in [out_a, err_a].into_iter().chain(in_a) {
                    ipc::close(h);
                }
                if e.starts_with("app não encontrado") {
                    return 127;
                }
                out(2, format!("sh: {}: {e}\n", argv[0]).as_bytes());
                return 126;
            }
        };
        let data = stdin.unwrap_or(&[]);
        let mut off = 0usize;
        let mut in_open = in_a;
        let (mut out_open, mut err_open) = (true, true);
        if in_open.is_some() && data.is_empty() {
            ipc::close(in_open.take().unwrap());
        }
        while out_open || err_open {
            let mut progressed = false;
            if let Some(h) = in_open {
                while off < data.len() {
                    let end = (off + CHUNK).min(data.len());
                    match ipc::send(h, &data[off..end]) {
                        Ok(()) => {
                            off = end;
                            progressed = true;
                        }
                        Err(e) if e.contains("cheia") => break,
                        Err(_) => off = data.len(), // o filho fechou a entrada: descarta o resto
                    }
                }
                if off >= data.len() {
                    ipc::close(h);
                    in_open = None;
                }
            }
            for (h, fd, open) in [(out_a, 1u8, &mut out_open), (err_a, 2u8, &mut err_open)] {
                if !*open {
                    continue;
                }
                match ipc::recv(h, 0) {
                    Ok(Some(d)) => {
                        out(fd, &d);
                        progressed = true;
                    }
                    Ok(None) => {}
                    Err(_) => *open = false,
                }
            }
            if !progressed && (out_open || err_open) {
                // espera um pouco pela saída que ainda vem
                let (h, fd, open) = if out_open { (out_a, 1u8, &mut out_open) } else { (err_a, 2u8, &mut err_open) };
                match ipc::recv(h, IDLE_MS) {
                    Ok(Some(d)) => out(fd, &d),
                    Ok(None) => {}
                    Err(_) => *open = false,
                }
            }
        }
        if let Some(h) = in_open {
            ipc::close(h);
        }
        ipc::close(out_a);
        ipc::close(err_a);
        loop {
            if let Some((code, msg)) = proc::wait_code(pid, 1000) {
                if let Some(m) = msg.filter(|m| code != 0 && !m.starts_with("o app saiu com código")) {
                    out(2, format!("{}: {m}\n", argv[0]).as_bytes());
                }
                return i32::from(code);
            }
        }
    }

    fn read_file(&mut self, path: &str) -> Result<Vec<u8>, String> {
        fs::read(path)
    }

    fn write_file(&mut self, path: &str, data: &[u8], append: bool) -> Result<(), String> {
        if append {
            let mut all = fs::read(path).unwrap_or_default();
            all.extend_from_slice(data);
            fs::write(path, &all)
        } else {
            fs::write(path, data)
        }
    }

    fn list_dir(&mut self, path: &str) -> Result<Vec<(String, bool)>, String> {
        fs::list(path).map(|v| v.into_iter().map(|e| (e.name, e.is_dir)).collect())
    }

    fn chdir(&mut self, path: &str) -> Result<(), String> {
        fs::chdir(path)
    }

    fn getcwd(&mut self) -> String {
        fs::getcwd()
    }

    fn read_line(&mut self) -> Option<String> {
        read_input_line()
    }

    fn remove(&mut self, path: &str) -> Result<(), String> {
        fs::remove(path)
    }

    fn mkdir(&mut self, path: &str) -> Result<(), String> {
        fs::mkdir(path)
    }

    fn sleep_ms(&mut self, ms: u64) {
        // Espera numa mensagem que nunca chega (canal sem escritor): `ipc::recv` volta no prazo.
        if let Ok((a, b)) = ipc::channel() {
            let mut left = ms;
            while left > 0 {
                let step = left.min(1000) as u32;
                let _ = ipc::recv(a, step);
                left -= u64::from(step);
            }
            ipc::close(a);
            ipc::close(b);
        }
    }

    fn now_ms(&mut self) -> u64 {
        sora_sdk::time::monotonic_ns() / 1_000_000
    }

    fn builtin(&mut self, argv: &[String], out: &mut dyn FnMut(u8, &[u8])) -> Option<i32> {
        match argv[0].as_str() {
            "ajuda" | "help" => {
                out(1, help_text(&proc::list()).as_bytes());
                Some(0)
            }
            "uname" => {
                let edition = env::edition().unwrap_or_else(|| "?".into());
                let version = env!("CARGO_PKG_VERSION");
                let mut parts: Vec<String> = Vec::new();
                let flags: Vec<&str> = argv[1..].iter().map(String::as_str).collect();
                let all = flags.contains(&"-a");
                if let Some(bad) = flags.iter().find(|f| !matches!(**f, "-a" | "-s" | "-n" | "-r" | "-v" | "-m")) {
                    out(2, format!("uname: opção inválida: {bad}\nuso: uname [-a|-s|-n|-r|-v|-m]\n").as_bytes());
                    return Some(2);
                }
                let want = |f: &str| all || flags.contains(&f) || (flags.is_empty() && f == "-s");
                if want("-s") {
                    parts.push("SORAOS".into());
                }
                if want("-n") {
                    parts.push("soraos".into());
                }
                if want("-r") {
                    parts.push(version.into());
                }
                if want("-v") {
                    parts.push(edition.clone());
                }
                if want("-m") {
                    parts.push("x86_64".into());
                }
                out(1, format!("{}\n", parts.join(" ")).as_bytes());
                Some(0)
            }
            "sair" => {
                out(1, b"");
                process::exit(argv.get(1).and_then(|a| a.parse().ok()).unwrap_or(0))
            }
            _ => None,
        }
    }
}

/// Linhas da ajuda: (seção, comando, descrição). Mesmo formato do `help` do vibeOS, só com o que o
/// `sh` e os apps do SORAOS têm de verdade.
const HELP: &[(&str, &str, &str)] = &[
    ("Arquivos", "ls [pasta]", "lista uma pasta (pastas terminam em /)"),
    ("", "cat [arquivo...]", "mostra arquivos (sem argumento: copia a entrada)"),
    ("", "cd [pasta], pwd", "muda / mostra a pasta de trabalho"),
    ("", "mkdir <pasta>...", "cria pastas"),
    ("", "rm <caminho>...", "remove arquivos e pastas vazias"),
    ("", "rmdir <pasta>...", "remove pastas vazias"),
    ("", "touch <arquivo>...", "cria arquivos vazios que não existem"),
    ("", "cp [-r] <origem>... <destino>", "copia arquivos (e pastas com -r)"),
    ("", "mv <origem>... <destino>", "move ou renomeia"),
    ("", "tee [-a] <arquivo>...", "copia a entrada para a saída e para arquivos"),
    ("", "mktemp [-d] [modelo.XXXXXX]", "cria um arquivo (ou pasta) temporário"),
    ("", "basename, dirname <caminho>", "nome e pasta de um caminho"),
    ("", "put <arquivo> [texto...]", "grava o texto no arquivo (sem texto: a entrada)"),
    ("", "head, tail, wc, cut, tr", "pedaços, contagem e troca de texto"),
    ("", "sort, uniq, cksum, hexdump", "ordena, tira repetidas, soma, mostra em hexa"),
    ("", "grep, sed, diff, patch, find", "busca, edita fluxos, compara e aplica"),
    ("", "gzip, gunzip, zcat, tar, unzip", "arquivos compactados"),
    ("", "edit <arquivo>", "editor de texto de tela cheia"),
    ("Programas", "<app> [args]", "roda um app do sistema (veja a lista abaixo)"),
    ("", "a | b, a > f, a >> f, a < f", "pipes e redirecionamento"),
    ("Sistema", "date [-u]", "data e hora (respeita o fuso das Configurações)"),
    ("", "env, sysinfo, disks", "ambiente, informações do sistema, discos"),
    ("", "ps, mem, uptime", "processos, memória, tempo ligado"),
    ("", "poweroff", "desliga o computador"),
    ("", "uname [-a|-s|-n|-r|-v|-m]", "nome, versão, edição e arquitetura do sistema"),
    ("", "sleep <segundos>, clear", "espera; limpa a tela"),
    ("", "ifconfig, ping, host", "rede: interface, eco ICMP, DNS"),
    ("", "curl, wget, nc", "rede: HTTP(S) e conexão TCP"),
    ("", "pkg, update, rescue", "pacotes, atualização do sistema, resgate de discos"),
    ("Shell", "echo [-n] ...", "escreve os argumentos"),
    ("", "printf <formato> [args...]", "saída formatada (%s %d %x %o %c, \\n)"),
    ("", "seq [-s sep] [início [passo]] fim", "números em sequência"),
    ("", "NOME=valor, export, unset", "define uma variável; passa aos programas; remove"),
    ("", "shift [n], set, local", "argumentos posicionais, opções, variáveis de função"),
    ("", "read [-r] [var...]", "lê uma linha para variáveis"),
    ("", "test / [ ], true, false, :", "condições e comandos de status"),
    ("", "eval, . arquivo (source)", "roda texto ou script no shell atual"),
    ("", "return, break, continue", "controle de funções e laços"),
    ("", "ajuda (help), sair (exit [n])", "esta ajuda; fecha o shell"),
];

/// Linhas de sintaxe (rótulo só na primeira).
const SYNTAX: &[&str] = &[
    "\"a b\", 'a b' e \\ aspas; $NOME ${NOME} $? $# $@ $*; * e ? casam arquivos",
    "$0 nome, $1..$9 argumentos, $# quantos, $@ cada um, $* juntos",
    "if/elif/else/fi, while/until/for ... do ... done, case ... esac, { ...; }",
    "f() { ...; }  (local, return), $(...) e `...`, ${x:-padrão} ${#x}",
    "a && b, a || b, a; b, # comentário",
];

/// Texto do `ajuda`: seções em colunas, como o `help` do vibeOS.
fn help_text(apps: &[String]) -> String {
    let mut s = String::new();
    for (section, cmd, desc) in HELP {
        s.push_str(&format!("{section:<10}{cmd:<41}{desc}\n"));
    }
    s.push_str(&format!("{:<10}{}\n", "Sintaxe", SYNTAX[0]));
    for line in &SYNTAX[1..] {
        s.push_str(&format!("{:<10}{line}\n", ""));
    }
    s.push_str(&format!("\nApps: {}\n", apps.join(" ")));
    s
}

fn console(fd: u8, bytes: &[u8]) {
    cli::write(fd, bytes);
}

fn run_text(shell: &mut Shell, src: &str) -> i32 {
    let mut host = AppHost;
    let mut c = console;
    let mut run = Run { host: &mut host, console: &mut c };
    shell.run(&mut run, src)
}

/// Escreve texto de interface (banner, prompt): no terminal do sistema ou, em `--stdio`, na saída padrão.
fn say(text: &str) {
    if STDIO.with(Cell::get) {
        cli::write(1, text.as_bytes());
    } else {
        sora_sdk::print!("{text}");
    }
}

fn interactive(shell: &mut Shell) -> i32 {
    let edition = env::edition().unwrap_or_else(|| "?".into());
    say(&format!("SORAOS sh ({edition}) — digite 'ajuda' para ver os apps.\n"));
    let mut pending = String::new();
    loop {
        say(if pending.is_empty() { "$ " } else { "> " });
        let Some(line) = read_input_line() else {
            say("\n");
            return shell.status;
        };
        pending.push_str(&line);
        pending.push('\n');
        match sora_sh::parse(&pending) {
            Err(ParseError::Incomplete) => continue,
            _ => {
                let src = std::mem::take(&mut pending);
                run_text(shell, &src);
                if shell.exited() {
                    return shell.status;
                }
            }
        }
    }
}

impl App for Sh {
    fn run() -> Result<(), String> {
        let args = env::args();
        let vars = env::vars();
        let code = match args.get(1).map(String::as_str) {
            None => {
                let mut sh = Shell::new("sh", Vec::new(), vars);
                interactive(&mut sh)
            }
            Some("--stdio") => {
                STDIO.with(|s| s.set(true));
                let mut sh = Shell::new("sh", Vec::new(), vars);
                interactive(&mut sh)
            }
            Some("-c") => {
                let Some(src) = args.get(2) else {
                    cli::write(2, "sh: -c precisa de um texto\n".as_bytes());
                    process::exit(2);
                };
                let name = args.get(3).cloned().unwrap_or_else(|| "sh".into());
                let rest = args.get(4..).map(<[String]>::to_vec).unwrap_or_default();
                let mut sh = Shell::new(&name, rest, vars);
                run_text(&mut sh, src)
            }
            Some(file) => {
                let text = match fs::read(file) {
                    Ok(d) => String::from_utf8_lossy(&d).into_owned(),
                    Err(e) => {
                        cli::write(2, format!("sh: {file}: {e}\n").as_bytes());
                        process::exit(127);
                    }
                };
                let mut sh = Shell::new(file, args[2..].to_vec(), vars);
                run_text(&mut sh, &text)
            }
        };
        if code != 0 {
            process::exit(code.clamp(0, 255) as u8);
        }
        Ok(())
    }
}

sora_sdk::export_app!(Sh);
