//! Interpretador do `sh`: expansões, redirecionamentos, pipelines, controle de fluxo, funções e
//! os builtins `: exit export unset shift return break continue read test [ eval . local set`.
//!
//! Os estágios de um pipeline rodam em sequência: a saída de um (em memória) é a entrada do
//! seguinte. Só o último e os comandos "ao vivo" escrevem direto no console.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use crate::ast::*;
use crate::parse::{ParseError, parse};

/// O que o shell precisa do ambiente em volta (apps, arquivos, terminal).
pub trait Host {
    /// Roda um programa. `stdin` `None` = herda o terminal. Escreve a saída por `out(fd, bytes)`
    /// (1 saída, 2 erro) e devolve o código de saída (127 = comando não encontrado).
    fn exec(
        &mut self,
        argv: &[String],
        env: &[(String, String)],
        stdin: Option<&[u8]>,
        out: &mut dyn FnMut(u8, &[u8]),
    ) -> i32;
    fn read_file(&mut self, path: &str) -> Result<Vec<u8>, String>;
    fn write_file(&mut self, path: &str, data: &[u8], append: bool) -> Result<(), String>;
    /// (nome, é pasta?) de cada entrada.
    fn list_dir(&mut self, path: &str) -> Result<Vec<(String, bool)>, String>;
    /// Próxima linha do terminal (sem `\n`); `None` = fim da entrada.
    fn read_line(&mut self) -> Option<String>;
    /// Muda o diretório de trabalho (herdado pelos programas iniciados depois).
    fn chdir(&mut self, _path: &str) -> Result<(), String> {
        Err("diretório de trabalho não suportado".to_string())
    }
    /// Diretório de trabalho atual (`/` = raiz).
    fn getcwd(&mut self) -> String {
        "/".to_string()
    }
    /// Comandos próprios do ambiente (ex.: `ajuda`); `None` = não é um deles.
    fn builtin(&mut self, _argv: &[String], _out: &mut dyn FnMut(u8, &[u8])) -> Option<i32> {
        None
    }
    /// Apaga um arquivo ou uma pasta vazia (`rmdir`).
    fn remove(&mut self, _path: &str) -> Result<(), String> {
        Err("remoção não suportada".to_string())
    }
    /// Cria uma pasta (`mkdir` do `cp -r` e do `mktemp -d`).
    fn mkdir(&mut self, _path: &str) -> Result<(), String> {
        Err("criação de pastas não suportada".to_string())
    }
    /// Espera `ms` milissegundos (`sleep`).
    fn sleep_ms(&mut self, _ms: u64) {}
    /// Relógio em milissegundos (semente do `mktemp`).
    fn now_ms(&mut self) -> u64 {
        0
    }
}

type Console<'a> = dyn FnMut(u8, &[u8]) + 'a;

/// Destino de um descritor de saída.
#[derive(Clone)]
enum Tgt {
    Console(u8),
    Buf(Rc<RefCell<Vec<u8>>>),
}

impl Tgt {
    fn write(&self, console: &mut Console, bytes: &[u8]) {
        match self {
            Tgt::Console(fd) => console(*fd, bytes),
            Tgt::Buf(b) => b.borrow_mut().extend_from_slice(bytes),
        }
    }
}

enum Stdin {
    Terminal,
    Data(Vec<u8>, usize),
}

struct Io {
    stdin: Stdin,
    out: Tgt,
    err: Tgt,
}

impl Io {
    fn live() -> Io {
        Io { stdin: Stdin::Terminal, out: Tgt::Console(1), err: Tgt::Console(2) }
    }
}

/// Anfitrião + console de uma execução.
pub struct Run<'a> {
    pub host: &'a mut dyn Host,
    pub console: &'a mut Console<'a>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Flow {
    Normal,
    Break(u32),
    Continue(u32),
    Return,
    Exit,
}

#[derive(Clone)]
pub struct Shell {
    vars: BTreeMap<String, String>,
    exported: BTreeSet<String>,
    funcs: BTreeMap<String, Command>,
    /// `$0` e `$1..`.
    pub script_name: String,
    pub positional: Vec<String>,
    pub status: i32,
    flow: Flow,
    depth: u32,
}

const MAX_DEPTH: u32 = 64;

struct Redirected {
    io: Io,
    stdout_file: Option<(String, bool, Rc<RefCell<Vec<u8>>>)>,
    stderr_file: Option<(String, bool, Rc<RefCell<Vec<u8>>>)>,
}

impl Shell {
    pub fn new(name: &str, args: Vec<String>, env: Vec<(String, String)>) -> Shell {
        let exported = env.iter().map(|(k, _)| k.clone()).collect();
        Shell {
            vars: env.into_iter().collect(),
            exported,
            funcs: BTreeMap::new(),
            script_name: name.to_string(),
            positional: args,
            status: 0,
            flow: Flow::Normal,
            depth: 0,
        }
    }

    pub fn var(&self, name: &str) -> Option<&str> {
        self.vars.get(name).map(String::as_str)
    }

    pub fn set_var(&mut self, name: &str, value: &str) {
        self.vars.insert(name.to_string(), value.to_string());
    }

    /// Terminou por `exit`?
    pub fn exited(&self) -> bool {
        self.flow == Flow::Exit
    }

    /// Roda um texto de programa; devolve o status. Erro de sintaxe: mensagem no erro padrão, 2.
    pub fn run(&mut self, run: &mut Run, src: &str) -> i32 {
        match parse(src) {
            Ok(list) => {
                let mut io = Io::live();
                self.run_list(run, &list, &mut io);
                if self.flow == Flow::Return {
                    self.flow = Flow::Normal;
                }
                self.status
            }
            Err(e) => {
                let m = match e {
                    ParseError::Incomplete => "erro de sintaxe: fim inesperado do texto".to_string(),
                    ParseError::Syntax(m) => format!("erro de sintaxe: {m}"),
                };
                (run.console)(2, format!("sh: {m}\n").as_bytes());
                self.status = 2;
                2
            }
        }
    }

    fn err(&self, run: &mut Run, io: &Io, msg: &str) {
        io.err.write(run.console, format!("sh: {msg}\n").as_bytes());
    }

    // --- execução ---------------------------------------------------------------------------

    fn run_list(&mut self, run: &mut Run, list: &List, io: &mut Io) {
        for item in list {
            self.run_and_or(run, item, io);
            if self.flow != Flow::Normal {
                return;
            }
        }
    }

    fn run_and_or(&mut self, run: &mut Run, a: &AndOr, io: &mut Io) {
        self.run_pipeline(run, &a.first, io);
        for (and, p) in &a.rest {
            if self.flow != Flow::Normal {
                return;
            }
            if (*and && self.status == 0) || (!*and && self.status != 0) {
                self.run_pipeline(run, p, io);
            }
        }
    }

    fn run_pipeline(&mut self, run: &mut Run, p: &Pipeline, io: &mut Io) {
        if p.cmds.len() == 1 {
            self.run_command(run, &p.cmds[0], io);
        } else {
            let mut prev: Option<Vec<u8>> = None;
            let last = p.cmds.len() - 1;
            for (i, c) in p.cmds.iter().enumerate() {
                let buf = Rc::new(RefCell::new(Vec::new()));
                let mut sio = Io {
                    stdin: match prev.take() {
                        Some(d) => Stdin::Data(d, 0),
                        None => match &io.stdin {
                            Stdin::Terminal => Stdin::Terminal,
                            Stdin::Data(d, pos) => Stdin::Data(d[*pos..].to_vec(), 0),
                        },
                    },
                    out: if i == last { io.out.clone() } else { Tgt::Buf(buf.clone()) },
                    err: io.err.clone(),
                };
                self.run_command(run, c, &mut sio);
                if i != last {
                    prev = Some(core::mem::take(&mut *buf.borrow_mut()));
                }
                if self.flow == Flow::Exit {
                    return;
                }
            }
        }
        if p.negate {
            self.status = i32::from(self.status == 0);
        }
    }

    /// Aplica os redirecionamentos de `c` sobre `io`.
    fn redirect(&mut self, run: &mut Run, c: &Command, io: &Io) -> Result<Redirected, ()> {
        let mut r = Redirected { io: Io { stdin: Stdin::Terminal, out: io.out.clone(), err: io.err.clone() }, stdout_file: None, stderr_file: None };
        r.io.stdin = match &io.stdin {
            Stdin::Terminal => Stdin::Terminal,
            Stdin::Data(d, p) => Stdin::Data(d[*p..].to_vec(), 0),
        };
        for rd in &c.redirs {
            match &rd.kind {
                RedirKind::In => {
                    let path = self.expand_one(run, io, &rd.target);
                    let content = if path == "/dev/null" { Ok(Vec::new()) } else { run.host.read_file(&path) };
                    match content {
                        Ok(d) if rd.fd == 0 => r.io.stdin = Stdin::Data(d, 0),
                        Ok(_) => {}
                        Err(e) => {
                            self.err(run, io, &format!("{path}: {e}"));
                            self.status = 1;
                            return Err(());
                        }
                    }
                }
                RedirKind::Here => {
                    let body = self.expand_one(run, io, &rd.target);
                    if rd.fd == 0 {
                        r.io.stdin = Stdin::Data(body.into_bytes(), 0);
                    }
                }
                RedirKind::Out | RedirKind::Append => {
                    let path = self.expand_one(run, io, &rd.target);
                    let append = rd.kind == RedirKind::Append;
                    let buf = Rc::new(RefCell::new(Vec::new()));
                    if path == "/dev/null" {
                        // descarta: o buffer nunca é gravado
                        match rd.fd {
                            1 => r.io.out = Tgt::Buf(buf),
                            2 => r.io.err = Tgt::Buf(buf),
                            _ => {}
                        }
                        continue;
                    }
                    // cria/trunca já (como o shell de verdade), mesmo sem saída
                    if !append {
                        if let Err(e) = run.host.write_file(&path, b"", false) {
                            self.err(run, io, &format!("{path}: {e}"));
                            self.status = 1;
                            return Err(());
                        }
                    }
                    match rd.fd {
                        1 => {
                            r.io.out = Tgt::Buf(buf.clone());
                            r.stdout_file = Some((path, true, buf));
                        }
                        2 => {
                            r.io.err = Tgt::Buf(buf.clone());
                            r.stderr_file = Some((path, true, buf));
                        }
                        _ => {}
                    }
                    // `true` na posição 1 = já truncado; anexar: não precisa truncar de novo
                    let _ = append;
                }
                RedirKind::Dup(m) => {
                    let src = match m {
                        1 => r.io.out.clone(),
                        2 => r.io.err.clone(),
                        _ => {
                            self.err(run, io, &format!("descritor inválido: {m}"));
                            self.status = 1;
                            return Err(());
                        }
                    };
                    match rd.fd {
                        1 => r.io.out = src,
                        2 => r.io.err = src,
                        _ => {}
                    }
                }
            }
        }
        // marca quais redirecionamentos eram de anexar
        for (i, rd) in c.redirs.iter().enumerate() {
            let _ = i;
            if rd.kind == RedirKind::Append {
                if let Some(f) = if rd.fd == 1 { r.stdout_file.as_mut() } else { r.stderr_file.as_mut() } {
                    f.1 = false; // `true` = truncar; `false` = anexar
                }
            }
        }
        Ok(r)
    }

    fn finish_redirect(&mut self, run: &mut Run, io: &Io, r: Redirected) {
        for f in [r.stdout_file, r.stderr_file].into_iter().flatten() {
            let (path, truncate, buf) = f;
            let data = buf.borrow().clone();
            // o arquivo já foi truncado ao abrir; escrevemos como anexo (também vale para `>`)
            let _ = truncate;
            if let Err(e) = run.host.write_file(&path, &data, true) {
                self.err(run, io, &format!("{path}: {e}"));
                self.status = 1;
            }
        }
    }

    fn run_command(&mut self, run: &mut Run, c: &Command, io: &mut Io) {
        if self.depth > MAX_DEPTH {
            self.err(run, io, "aninhamento fundo demais");
            self.status = 1;
            self.flow = Flow::Exit;
            return;
        }
        let has_redirs = !c.redirs.is_empty();
        let mut redirected;
        let target: &mut Io = if has_redirs {
            match self.redirect(run, c, io) {
                Ok(r) => {
                    redirected = Some(r);
                    &mut redirected.as_mut().unwrap().io
                }
                Err(()) => return,
            }
        } else {
            redirected = None;
            io
        };
        self.depth += 1;
        self.run_cmd(run, &c.cmd, target);
        self.depth -= 1;
        if let Some(r) = redirected {
            // o stdin consumido por `read` no composto não volta ao pai (aproximação)
            self.finish_redirect(run, io, r);
        }
    }

    fn run_cmd(&mut self, run: &mut Run, cmd: &Cmd, io: &mut Io) {
        match cmd {
            Cmd::Simple { assigns, words } => self.run_simple(run, assigns, words, io),
            Cmd::Group(l) => self.run_list(run, l, io),
            Cmd::Subshell(l) => {
                let saved = self.clone();
                self.run_list(run, l, io);
                let st = self.status;
                let exit = self.flow == Flow::Exit;
                *self = saved;
                self.status = st;
                if exit {
                    self.flow = Flow::Normal;
                }
            }
            Cmd::If { arms, els } => {
                for (cond, body) in arms {
                    self.run_list(run, cond, io);
                    if self.flow != Flow::Normal {
                        return;
                    }
                    if self.status == 0 {
                        self.run_list(run, body, io);
                        return;
                    }
                }
                match els {
                    Some(e) => self.run_list(run, e, io),
                    None => self.status = 0,
                }
            }
            Cmd::While { cond, body, until } => {
                self.status = 0;
                let mut guard = 0u64;
                loop {
                    self.run_list(run, cond, io);
                    if self.flow != Flow::Normal {
                        return;
                    }
                    if (self.status == 0) == *until {
                        break;
                    }
                    self.run_list(run, body, io);
                    if self.loop_flow() {
                        break;
                    }
                    guard += 1;
                    if guard > 50_000_000 {
                        self.err(run, io, "laço interrompido: iterações demais");
                        self.status = 1;
                        break;
                    }
                }
                if self.flow == Flow::Normal && guard == 0 {
                    // laço que não executou o corpo: status 0
                }
            }
            Cmd::For { var, items, body } => {
                let values: Vec<String> = match items {
                    Some(ws) => ws.iter().flat_map(|w| self.expand_fields(run, io, w)).collect(),
                    None => self.positional.clone(),
                };
                self.status = 0;
                for v in values {
                    self.vars.insert(var.clone(), v);
                    self.run_list(run, body, io);
                    if self.loop_flow() {
                        break;
                    }
                }
            }
            Cmd::Case { word, arms } => {
                let w = self.expand_one(run, io, word);
                self.status = 0;
                for (pats, body) in arms {
                    let hit = pats.iter().any(|p| {
                        let pat = self.expand_pattern(run, io, p);
                        sora_text::glob::matches(&pat, &w, false) || (pat == "*")
                    });
                    if hit {
                        self.run_list(run, body, io);
                        break;
                    }
                }
            }
            Cmd::Func { name, body } => {
                self.funcs.insert(name.clone(), (**body).clone());
                self.status = 0;
            }
        }
    }

    /// Trata `break`/`continue` ao fim de uma volta; `true` = sair do laço.
    fn loop_flow(&mut self) -> bool {
        match self.flow {
            Flow::Normal => false,
            Flow::Break(n) => {
                self.flow = if n > 1 { Flow::Break(n - 1) } else { Flow::Normal };
                true
            }
            Flow::Continue(n) => {
                if n > 1 {
                    self.flow = Flow::Continue(n - 1);
                    true
                } else {
                    self.flow = Flow::Normal;
                    false
                }
            }
            Flow::Return | Flow::Exit => true,
        }
    }

    fn run_simple(&mut self, run: &mut Run, assigns: &[(String, Word)], words: &[Word], io: &mut Io) {
        // atribuições
        let mut temp: Vec<(String, String)> = Vec::new();
        for (n, w) in assigns {
            let v = self.expand_one(run, io, w);
            temp.push((n.clone(), v));
        }
        let mut argv: Vec<String> = Vec::new();
        for w in words {
            argv.extend(self.expand_fields(run, io, w));
        }
        if argv.is_empty() {
            for (n, v) in temp {
                self.vars.insert(n, v);
            }
            // status de uma substituição de comando, se houve; senão 0 (mantido por expand)
            if words.is_empty() && !assigns.is_empty() && self.status != 0 && !assigns.iter().any(|(_, w)| w.parts.iter().any(|p| matches!(p, Part::Cmd { .. }))) {
                self.status = 0;
            }
            return;
        }
        let name = argv[0].clone();
        // atribuições temporárias valem só para este comando
        let saved: Vec<(String, Option<String>, bool)> = temp
            .iter()
            .map(|(n, _)| (n.clone(), self.vars.get(n).cloned(), self.exported.contains(n)))
            .collect();
        for (n, v) in &temp {
            self.vars.insert(n.clone(), v.clone());
            self.exported.insert(n.clone());
        }
        if let Some(f) = self.funcs.get(&name).cloned() {
            let old = core::mem::replace(&mut self.positional, argv[1..].to_vec());
            self.run_command(run, &f, io);
            if self.flow == Flow::Return {
                self.flow = Flow::Normal;
            }
            self.positional = old;
        } else if self.builtin(run, &argv, io) {
            // feito
        } else if let Some(done) = {
            let rest: Option<Vec<u8>> = match &io.stdin {
                Stdin::Terminal => None,
                Stdin::Data(d, p) => Some(d[*p..].to_vec()),
            };
            crate::extra::run(&mut *run.host, &argv, rest.as_deref())
        } {
            if !done.out.is_empty() {
                io.out.write(run.console, &done.out);
            }
            if !done.err.is_empty() {
                io.err.write(run.console, &done.err);
            }
            if done.ate_stdin {
                if let Stdin::Data(d, p) = &mut io.stdin {
                    *p = d.len();
                }
            }
            self.status = done.code;
        } else if let Some(code) = {
            let (out_t, err_t) = (io.out.clone(), io.err.clone());
            let Run { host, console } = &mut *run;
            host.builtin(&argv, &mut |fd, b| if fd == 2 { err_t.write(console, b) } else { out_t.write(console, b) })
        } {
            self.status = code;
        } else {
            let env: Vec<(String, String)> = self
                .vars
                .iter()
                .filter(|(k, _)| self.exported.contains(*k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            // O programa recebe o que resta da entrada; o shell não sabe quanto ele leu e mantém o
            // resto disponível para um `read` seguinte (diferente do POSIX, que compartilha o descritor).
            let stdin_data: Option<Vec<u8>> = match &io.stdin {
                Stdin::Terminal => None,
                Stdin::Data(d, p) => Some(d[*p..].to_vec()),
            };
            let out_t = io.out.clone();
            let err_t = io.err.clone();
            let Run { host, console } = run;
            let code = host.exec(&argv, &env, stdin_data.as_deref(), &mut |fd, b| {
                if fd == 2 { err_t.write(console, b) } else { out_t.write(console, b) }
            });
            self.status = code;
            if code == 127 {
                self.err(run, io, &format!("{name}: comando não encontrado"));
            }
        }
        for (n, old, was_exported) in saved {
            match old {
                Some(v) => {
                    self.vars.insert(n.clone(), v);
                }
                None => {
                    self.vars.remove(&n);
                }
            }
            if !was_exported {
                self.exported.remove(&n);
            }
        }
    }

    // --- builtins ---------------------------------------------------------------------------

    fn builtin(&mut self, run: &mut Run, argv: &[String], io: &mut Io) -> bool {
        let args = &argv[1..];
        match argv[0].as_str() {
            ":" => self.status = 0,
            "cd" => {
                let target = match args.first().map(String::as_str) {
                    None => self.vars.get("HOME").cloned().unwrap_or_else(|| "/".to_string()),
                    Some("-") => self.vars.get("OLDPWD").cloned().unwrap_or_else(|| "/".to_string()),
                    Some(p) => p.to_string(),
                };
                let before = run.host.getcwd();
                match run.host.chdir(&target) {
                    Ok(()) => {
                        let now = run.host.getcwd();
                        self.vars.insert("OLDPWD".into(), before);
                        self.vars.insert("PWD".into(), now.clone());
                        if args.first().map(String::as_str) == Some("-") {
                            io.out.write(run.console, format!("{now}\n").as_bytes());
                        }
                        self.status = 0;
                    }
                    Err(e) => {
                        self.err(run, io, &format!("cd: {target}: {e}"));
                        self.status = 1;
                    }
                }
            }
            "pwd" => {
                let cwd = run.host.getcwd();
                io.out.write(run.console, format!("{cwd}\n").as_bytes());
                self.status = 0;
            }
            "echo" => {
                let (nl, rest) = match args.first().map(String::as_str) {
                    Some("-n") => (false, &args[1..]),
                    _ => (true, args),
                };
                let mut text = rest.join(" ");
                if nl {
                    text.push('\n');
                }
                io.out.write(run.console, text.as_bytes());
                self.status = 0;
            }
            "exit" => {
                self.status = args.first().and_then(|a| a.parse().ok()).unwrap_or(self.status);
                self.flow = Flow::Exit;
            }
            "return" => {
                self.status = args.first().and_then(|a| a.parse().ok()).unwrap_or(self.status);
                self.flow = Flow::Return;
            }
            "break" | "continue" => {
                let n: u32 = args.first().and_then(|a| a.parse().ok()).unwrap_or(1).max(1);
                self.flow = if argv[0] == "break" { Flow::Break(n) } else { Flow::Continue(n) };
                self.status = 0;
            }
            "export" => {
                for a in args {
                    match a.split_once('=') {
                        Some((n, v)) => {
                            self.vars.insert(n.to_string(), v.to_string());
                            self.exported.insert(n.to_string());
                        }
                        None => {
                            self.exported.insert(a.clone());
                        }
                    }
                }
                self.status = 0;
            }
            "local" => {
                for a in args {
                    if let Some((n, v)) = a.split_once('=') {
                        self.vars.insert(n.to_string(), v.to_string());
                    }
                }
                self.status = 0;
            }
            "unset" => {
                for a in args {
                    self.vars.remove(a);
                    self.exported.remove(a);
                    self.funcs.remove(a);
                }
                self.status = 0;
            }
            "shift" => {
                let n: usize = args.first().and_then(|a| a.parse().ok()).unwrap_or(1);
                if n > self.positional.len() {
                    self.status = 1;
                } else {
                    self.positional.drain(..n);
                    self.status = 0;
                }
            }
            "set" => {
                // só `set -- a b c` (troca os parâmetros posicionais)
                if args.first().map(String::as_str) == Some("--") {
                    self.positional = args[1..].to_vec();
                }
                self.status = 0;
            }
            "read" => self.builtin_read(run, args, io),
            "test" => self.status = self.builtin_test(run, args, io),
            "[" => {
                if args.last().map(String::as_str) != Some("]") {
                    self.err(run, io, "[: falta ']'");
                    self.status = 2;
                } else {
                    self.status = self.builtin_test(run, &args[..args.len() - 1], io);
                }
            }
            "eval" => {
                let src = args.join(" ");
                match parse(&src) {
                    Ok(l) => self.run_list(run, &l, io),
                    Err(_) => {
                        self.err(run, io, "eval: erro de sintaxe");
                        self.status = 2;
                    }
                }
            }
            "." | "source" => {
                let Some(path) = args.first() else {
                    self.err(run, io, ".: falta o nome do arquivo");
                    self.status = 2;
                    return true;
                };
                match run.host.read_file(path) {
                    Ok(d) => match parse(&String::from_utf8_lossy(&d)) {
                        Ok(l) => self.run_list(run, &l, io),
                        Err(_) => {
                            self.err(run, io, &format!("{path}: erro de sintaxe"));
                            self.status = 2;
                        }
                    },
                    Err(e) => {
                        self.err(run, io, &format!("{path}: {e}"));
                        self.status = 1;
                    }
                }
            }
            _ => return false,
        }
        true
    }

    fn builtin_read(&mut self, run: &mut Run, args: &[String], io: &mut Io) {
        let names: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
        let line: Option<String> = match &mut io.stdin {
            Stdin::Terminal => run.host.read_line(),
            Stdin::Data(d, p) => {
                if *p >= d.len() {
                    None
                } else {
                    let rest = &d[*p..];
                    let end = rest.iter().position(|&b| b == b'\n');
                    let take = end.map_or(rest.len(), |e| e);
                    let s = String::from_utf8_lossy(&rest[..take]).into_owned();
                    *p += take + usize::from(end.is_some());
                    Some(s)
                }
            }
        };
        let Some(line) = line else {
            self.status = 1;
            return;
        };
        let names: Vec<String> = if names.is_empty() { vec!["REPLY".to_string()] } else { names.into_iter().cloned().collect() };
        let mut rest = line.trim_start().to_string();
        for (i, n) in names.iter().enumerate() {
            if i + 1 == names.len() {
                self.vars.insert(n.clone(), rest.trim_end().to_string());
            } else {
                let (w, r) = match rest.split_once(|c: char| c.is_whitespace()) {
                    Some((w, r)) => (w.to_string(), r.trim_start().to_string()),
                    None => (rest.clone(), String::new()),
                };
                self.vars.insert(n.clone(), w);
                rest = r;
            }
        }
        self.status = 0;
    }

    /// `test`/`[`: devolve o status (0 verdadeiro, 1 falso, 2 erro).
    fn builtin_test(&mut self, run: &mut Run, args: &[String], io: &mut Io) -> i32 {
        let mut a: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut negate = false;
        while a.first() == Some(&"!") && a.len() > 1 {
            negate = !negate;
            a.remove(0);
        }
        let r: Result<bool, String> = match a.as_slice() {
            [] => Ok(false),
            [s] => Ok(!s.is_empty()),
            ["-n", s] => Ok(!s.is_empty()),
            ["-z", s] => Ok(s.is_empty()),
            ["-e", p] => Ok(run.host.list_dir(p).is_ok() || run.host.read_file(p).is_ok()),
            ["-d", p] => Ok(run.host.list_dir(p).is_ok()),
            ["-f", p] => Ok(run.host.list_dir(p).is_err() && run.host.read_file(p).is_ok()),
            ["-s", p] => Ok(run.host.read_file(p).is_ok_and(|d| !d.is_empty())),
            [x, "=" | "==", y] => Ok(x == y),
            [x, "!=", y] => Ok(x != y),
            [x, op @ ("-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge"), y] => match (x.parse::<i64>(), y.parse::<i64>()) {
                (Ok(x), Ok(y)) => Ok(match *op {
                    "-eq" => x == y,
                    "-ne" => x != y,
                    "-lt" => x < y,
                    "-le" => x <= y,
                    "-gt" => x > y,
                    _ => x >= y,
                }),
                _ => Err(format!("{x} {op} {y}: esperava números inteiros")),
            },
            _ => Err("expressão não suportada".to_string()),
        };
        match r {
            Ok(b) => i32::from(!(b != negate)),
            Err(e) => {
                self.err(run, io, &format!("test: {e}"));
                2
            }
        }
    }

    // --- expansões --------------------------------------------------------------------------

    fn lookup(&self, name: &str) -> Option<String> {
        match name {
            "?" => Some(self.status.to_string()),
            "#" => Some(self.positional.len().to_string()),
            "$" => Some("1".to_string()),
            "0" => Some(self.script_name.clone()),
            "@" | "*" => Some(self.positional.join(" ")),
            n if n.chars().all(|c| c.is_ascii_digit()) => {
                n.parse::<usize>().ok().and_then(|i| self.positional.get(i - 1).cloned())
            }
            n => self.vars.get(n).cloned(),
        }
    }

    /// Texto de uma `Var` (aplicando o operador).
    fn var_value(&mut self, run: &mut Run, io: &Io, name: &str, op: &Option<VarOp>) -> String {
        let val = self.lookup(name);
        match op {
            None => val.unwrap_or_default(),
            Some(VarOp::Length) => val.map_or(0, |v| v.chars().count()).to_string(),
            Some(VarOp::Default { colon, word }) => match val {
                Some(v) if !(*colon && v.is_empty()) => v,
                _ => self.expand_one(run, io, word),
            },
            Some(VarOp::Assign { colon, word }) => match val {
                Some(v) if !(*colon && v.is_empty()) => v,
                _ => {
                    let v = self.expand_one(run, io, word);
                    self.vars.insert(name.to_string(), v.clone());
                    v
                }
            },
            Some(VarOp::Alt { colon, word }) => match val {
                Some(v) if !(*colon && v.is_empty()) => self.expand_one(run, io, word),
                _ => String::new(),
            },
        }
    }

    fn command_subst(&mut self, run: &mut Run, io: &Io, src: &str) -> String {
        let buf = Rc::new(RefCell::new(Vec::new()));
        let mut sio = Io { stdin: Stdin::Terminal, out: Tgt::Buf(buf.clone()), err: io.err.clone() };
        match parse(src) {
            Ok(l) => {
                let flow = self.flow;
                self.run_list(run, &l, &mut sio);
                if self.flow == Flow::Exit || self.flow == Flow::Return {
                    self.flow = flow;
                }
            }
            Err(_) => {
                self.err(run, io, "erro de sintaxe em $(...)");
                self.status = 2;
            }
        }
        let mut s = String::from_utf8_lossy(&buf.borrow()).into_owned();
        while s.ends_with('\n') {
            s.pop();
        }
        s
    }

    /// Expande para um único texto (sem divisão nem glob): atribuições, `case`, alvos de redirecionamento.
    fn expand_one(&mut self, run: &mut Run, io: &Io, w: &Word) -> String {
        let mut out = String::new();
        for p in &w.parts {
            match p {
                Part::Lit(s) | Part::Quoted(s) => out.push_str(s),
                Part::Var { name, op, .. } => out.push_str(&self.var_value(run, io, name, op)),
                Part::Cmd { src, .. } => out.push_str(&self.command_subst(run, io, src)),
                Part::Arith { expr, .. } => out.push_str(&self.arith(run, io, expr)),
            }
        }
        out
    }

    /// `$((..))`: expande o texto e calcula; erro vira mensagem e `0`.
    fn arith(&mut self, run: &mut Run, io: &Io, expr: &Word) -> String {
        let text = self.expand_one(run, io, expr);
        match crate::arith::eval(&text, &mut |n| self.lookup(n)) {
            Ok(v) => v.to_string(),
            Err(e) => {
                self.err(run, io, &format!("aritmética: {e}"));
                self.status = 1;
                "0".to_string()
            }
        }
    }

    /// Padrão de `case`: o que veio entre aspas perde o valor de glob.
    fn expand_pattern(&mut self, run: &mut Run, io: &Io, w: &Word) -> String {
        let mut out = String::new();
        for p in &w.parts {
            match p {
                Part::Lit(s) => out.push_str(s),
                Part::Quoted(s) => out.push_str(&escape_glob(s)),
                Part::Var { name, op, quoted } => {
                    let v = self.var_value(run, io, name, op);
                    out.push_str(&if *quoted { escape_glob(&v) } else { v });
                }
                Part::Cmd { src, quoted } => {
                    let v = self.command_subst(run, io, src);
                    out.push_str(&if *quoted { escape_glob(&v) } else { v });
                }
                Part::Arith { expr, .. } => out.push_str(&self.arith(run, io, expr)),
            }
        }
        out
    }

    /// Expansão completa de uma palavra de comando: campos, divisão em brancos e glob.
    fn expand_fields(&mut self, run: &mut Run, io: &Io, w: &Word) -> Vec<String> {
        // cada campo: (texto, padrão de glob com o que veio entre aspas escapado)
        let mut fields: Vec<(String, String)> = Vec::new();
        let mut cur: Option<(String, String)> = None;
        macro_rules! push_text {
            ($text:expr, $pat:expr) => {{
                let c = cur.get_or_insert_with(Default::default);
                c.0.push_str($text);
                c.1.push_str($pat);
            }};
        }
        for p in &w.parts {
            match p {
                Part::Lit(s) => push_text!(s, s),
                Part::Quoted(s) => {
                    cur.get_or_insert_with(Default::default);
                    push_text!(s, &escape_glob(s));
                }
                Part::Var { name, op, quoted } => {
                    if *quoted && (name == "@") && op.is_none() {
                        // "$@": um campo por parâmetro
                        let pos = self.positional.clone();
                        for (i, v) in pos.iter().enumerate() {
                            if i > 0 {
                                if let Some(c) = cur.take() {
                                    fields.push(c);
                                }
                            }
                            push_text!(v, &escape_glob(v));
                        }
                        continue;
                    }
                    let v = self.var_value(run, io, name, op);
                    self.add_expanded(&mut fields, &mut cur, &v, *quoted);
                }
                Part::Cmd { src, quoted } => {
                    let v = self.command_subst(run, io, src);
                    self.add_expanded(&mut fields, &mut cur, &v, *quoted);
                }
                Part::Arith { expr, quoted } => {
                    let v = self.arith(run, io, expr);
                    self.add_expanded(&mut fields, &mut cur, &v, *quoted);
                }
            }
        }
        if let Some(c) = cur.take() {
            fields.push(c);
        }
        let mut out = Vec::new();
        for (text, pat) in fields {
            if sora_text::glob::has_magic(&pat) {
                let mut hits = self.glob(run, &pat);
                if hits.is_empty() {
                    out.push(text);
                } else {
                    hits.sort();
                    out.extend(hits);
                }
            } else {
                out.push(text);
            }
        }
        out
    }

    fn add_expanded(&self, fields: &mut Vec<(String, String)>, cur: &mut Option<(String, String)>, v: &str, quoted: bool) {
        if quoted {
            let c = cur.get_or_insert_with(Default::default);
            c.0.push_str(v);
            c.1.push_str(&escape_glob(v));
            return;
        }
        // divisão em brancos
        let mut chars = v.chars().peekable();
        let mut word = String::new();
        let mut started = false;
        while let Some(ch) = chars.next() {
            if ch.is_whitespace() {
                if started {
                    let c = cur.get_or_insert_with(Default::default);
                    c.0.push_str(&word);
                    c.1.push_str(&word);
                    fields.push(cur.take().unwrap());
                    word.clear();
                    started = false;
                } else if cur.is_some() && !word.is_empty() {
                    unreachable!();
                } else if let Some(c) = cur.take() {
                    // brancos logo depois de texto já acumulado: fecha o campo
                    fields.push(c);
                }
            } else {
                word.push(ch);
                started = true;
            }
        }
        if started {
            let c = cur.get_or_insert_with(Default::default);
            c.0.push_str(&word);
            c.1.push_str(&word);
        }
    }

    /// Expande um padrão com `*`, `?`, `[..]` (por componente de caminho).
    fn glob(&mut self, run: &mut Run, pattern: &str) -> Vec<String> {
        let absolute = pattern.starts_with('/');
        let comps: Vec<&str> = pattern.split('/').filter(|c| !c.is_empty()).collect();
        let mut paths: Vec<String> = vec![String::new()];
        for (i, comp) in comps.iter().enumerate() {
            let last = i + 1 == comps.len();
            let mut next = Vec::new();
            for base in &paths {
                if sora_text::glob::has_magic(comp) {
                    let dir = if base.is_empty() { if absolute { "/".to_string() } else { String::new() } } else { base.clone() };
                    let Ok(entries) = run.host.list_dir(&dir) else { continue };
                    for (name, is_dir) in entries {
                        if name.starts_with('.') && !comp.starts_with('.') {
                            continue;
                        }
                        if sora_text::glob::matches(comp, &name, false) && (last || is_dir) {
                            next.push(join(base, &name, absolute));
                        }
                    }
                } else {
                    let plain = unescape_glob(comp);
                    let cand = join(base, &plain, absolute);
                    if last {
                        if run.host.list_dir(&cand).is_ok() || run.host.read_file(&cand).is_ok() {
                            next.push(cand);
                        }
                    } else if run.host.list_dir(&cand).is_ok() {
                        next.push(cand);
                    }
                }
            }
            paths = next;
            if paths.is_empty() {
                break;
            }
        }
        paths
    }
}

fn join(base: &str, name: &str, absolute: bool) -> String {
    if base.is_empty() {
        if absolute { format!("/{name}") } else { name.to_string() }
    } else {
        format!("{}/{name}", base.trim_end_matches('/'))
    }
}

fn escape_glob(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '*' | '?' | '[' | '\\') {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

fn unescape_glob(s: &str) -> String {
    let mut o = String::new();
    let mut esc = false;
    for c in s.chars() {
        if !esc && c == '\\' {
            esc = true;
        } else {
            esc = false;
            o.push(c);
        }
    }
    o
}
