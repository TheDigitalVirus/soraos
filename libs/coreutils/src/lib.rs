//! Lógica dos utilitários de texto do SORAOS (U1, ADR-028), pura e testável no host.
//!
//! Cada ferramenta é uma função `fn(&mut Io) -> u8` (código de saída) em seu módulo. O [`Io`] junta
//! argumentos, ambiente, entrada padrão, leitura de arquivos e os destinos de saída e erro; o app
//! (um componente por ferramenta, D3) só liga isso aos fluxos do WASI com a macro [`app!`].
//!
//! Mensagens em português, no formato `ferramenta: mensagem`.

pub mod cksum;
pub mod cut;
pub mod diff;
pub mod env;
pub mod find;
pub mod grep;
pub mod head;
pub mod opts;
pub mod patch;
pub mod sed;
pub mod sort;
pub mod tail;
pub mod tr;
pub mod uniq;
pub mod wc;

/// Quanto de saída acumula antes de entregar ao destino.
const FLUSH_AT: usize = 32 * 1024;

/// Listagem de pasta: (nome, é pasta?).
pub type ListDir<'a> = dyn FnMut(&str) -> Result<Vec<(String, bool)>, String> + 'a;

/// Grava um arquivo (cria ou substitui).
pub type WriteFile<'a> = dyn FnMut(&str, &[u8]) -> Result<(), String> + 'a;

/// Apaga um arquivo.
pub type RemoveFile<'a> = dyn FnMut(&str) -> Result<(), String> + 'a;

/// Entrada e saída de uma execução.
pub struct Io<'a> {
    /// `args[0]` é o nome da ferramenta.
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    stdin: &'a mut dyn FnMut() -> Option<Vec<u8>>,
    read_file: &'a mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
    /// Lista uma pasta: (nome, é pasta?).
    list_dir: Option<&'a mut ListDir<'a>>,
    write_file: Option<&'a mut WriteFile<'a>>,
    remove_file: Option<&'a mut RemoveFile<'a>>,
    /// Entrega bytes: `1` saída, `2` erro.
    sink: &'a mut dyn FnMut(u8, &[u8]),
    out: Vec<u8>,
    err: Vec<u8>,
}

impl<'a> Io<'a> {
    pub fn new(
        args: Vec<String>,
        env: Vec<(String, String)>,
        stdin: &'a mut dyn FnMut() -> Option<Vec<u8>>,
        read_file: &'a mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
        sink: &'a mut dyn FnMut(u8, &[u8]),
    ) -> Self {
        Self { args, env, stdin, read_file, list_dir: None, write_file: None, remove_file: None, sink, out: Vec::new(), err: Vec::new() }
    }

    /// Liga a listagem de pastas (`find`, `grep -r`).
    pub fn with_list(mut self, f: &'a mut ListDir<'a>) -> Self {
        self.list_dir = Some(f);
        self
    }

    /// Liga a escrita e a remoção de arquivos (`sed -i`, `patch`).
    pub fn with_write(mut self, w: &'a mut WriteFile<'a>, r: &'a mut RemoveFile<'a>) -> Self {
        self.write_file = Some(w);
        self.remove_file = Some(r);
        self
    }

    /// Grava `data` em `path`.
    pub fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), String> {
        match self.write_file.as_mut() {
            Some(f) => f(path, data),
            None => Err("escrita de arquivos indisponível".to_string()),
        }
    }

    /// Apaga `path`.
    pub fn remove_file(&mut self, path: &str) -> Result<(), String> {
        match self.remove_file.as_mut() {
            Some(f) => f(path),
            None => Err("remoção de arquivos indisponível".to_string()),
        }
    }

    /// Conteúdo de uma pasta; erro se o host não oferece listagem.
    pub fn list(&mut self, path: &str) -> Result<Vec<(String, bool)>, String> {
        match self.list_dir.as_mut() {
            Some(f) => f(path),
            None => Err("listagem de pastas indisponível".to_string()),
        }
    }

    /// Nome da ferramenta (`args[0]`).
    pub fn name(&self) -> &str {
        self.args.first().map(String::as_str).unwrap_or("?")
    }

    /// Argumentos depois do nome.
    pub fn rest(&self) -> Vec<String> {
        self.args.iter().skip(1).cloned().collect()
    }

    /// Escreve na saída padrão.
    pub fn put(&mut self, bytes: &[u8]) {
        self.out.extend_from_slice(bytes);
        if self.out.len() >= FLUSH_AT {
            self.flush_out();
        }
    }

    pub fn puts(&mut self, s: &str) {
        self.put(s.as_bytes());
    }

    /// Escreve uma mensagem no erro padrão (`nome: mensagem`).
    pub fn fail(&mut self, msg: &str) {
        self.flush_out(); // mantém a ordem entre saída e erro
        let line = format!("{}: {msg}\n", self.name());
        self.err.extend_from_slice(line.as_bytes());
        let e = core::mem::take(&mut self.err);
        (self.sink)(2, &e);
    }

    fn flush_out(&mut self) {
        if !self.out.is_empty() {
            let o = core::mem::take(&mut self.out);
            (self.sink)(1, &o);
        }
    }

    /// Entrega o que sobrou.
    pub fn finish(&mut self) {
        self.flush_out();
    }

    /// Toda a entrada padrão.
    pub fn stdin_all(&mut self) -> Vec<u8> {
        let mut all = Vec::new();
        while let Some(chunk) = (self.stdin)() {
            all.extend_from_slice(&chunk);
        }
        all
    }

    /// Conteúdo de `path`; `-` é a entrada padrão.
    pub fn input(&mut self, path: &str) -> Result<Vec<u8>, String> {
        if path == "-" {
            Ok(self.stdin_all())
        } else {
            (self.read_file)(path)
        }
    }

    /// Lê `path` ou avisa o erro (`não foi possível abrir 'x': ...`).
    pub fn input_or_fail(&mut self, path: &str) -> Option<Vec<u8>> {
        match self.input(path) {
            Ok(d) => Some(d),
            Err(e) => {
                self.fail(&format!("não foi possível abrir '{path}': {e}"));
                None
            }
        }
    }
}

/// Divide em linhas, mantendo o `\n` de cada uma (a última pode não ter).
pub fn lines(data: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, &b) in data.iter().enumerate() {
        if b == b'\n' {
            out.push(&data[start..=i]);
            start = i + 1;
        }
    }
    if start < data.len() {
        out.push(&data[start..]);
    }
    out
}

/// Tira o `\n` do fim, se houver.
pub fn chomp(line: &[u8]) -> &[u8] {
    line.strip_suffix(b"\n").unwrap_or(line)
}

/// Ferramenta por nome (usada pelos testes e por um eventual binário multichamada).
pub fn run(io: &mut Io) -> u8 {
    let code = match io.name() {
        "true" => 0,
        "false" => 1,
        "env" => env::main(io),
        "find" => find::main(io),
        "grep" => grep::main(io),
        "head" => head::main(io),
        "tail" => tail::main(io),
        "wc" => wc::main(io),
        "cut" => cut::main(io),
        "diff" => diff::main(io),
        "patch" => patch::main(io),
        "sed" => sed::main(io),
        "tr" => tr::main(io),
        "uniq" => uniq::main(io),
        "sort" => sort::main(io),
        "cksum" => cksum::main(io),
        other => {
            let m = format!("ferramenta desconhecida: {other}");
            io.fail(&m);
            127
        }
    };
    io.finish();
    code
}

/// Liga uma ferramenta de [`run`] a um app do SDK: argumentos e ambiente do WASI, entrada e saída
/// pelos fluxos padrão, arquivos da pasta pessoal. O app precisa de `term` e `fs`.
///
/// ```ignore
/// sora_coreutils::app!(Head, "head");
/// ```
#[macro_export]
macro_rules! app {
    ($ty:ident, $tool:literal) => {
        struct $ty;
        impl ::sora_sdk::App for $ty {
            fn run() -> Result<(), String> {
                let mut args = ::sora_sdk::env::args();
                if args.is_empty() {
                    args.push($tool.to_string());
                }
                args[0] = $tool.to_string();
                let env = ::sora_sdk::env::vars();
                let mut stdin = || ::sora_sdk::cli::read_chunk();
                let mut read_file = |p: &str| ::sora_sdk::fs::read(p);
                let mut list_dir = |p: &str| {
                    ::sora_sdk::fs::list(p).map(|v| v.into_iter().map(|e| (e.name, e.is_dir)).collect())
                };
                let mut write_file = |p: &str, d: &[u8]| ::sora_sdk::fs::write(p, d);
                let mut remove_file = |p: &str| ::sora_sdk::fs::remove(p);
                let mut sink = |fd: u8, b: &[u8]| { ::sora_sdk::cli::write(fd, b); };
                let mut io = $crate::Io::new(args, env, &mut stdin, &mut read_file, &mut sink)
                    .with_list(&mut list_dir)
                    .with_write(&mut write_file, &mut remove_file);
                let code = $crate::run(&mut io);
                if code != 0 {
                    ::sora_sdk::process::exit(code);
                }
                Ok(())
            }
        }
        ::sora_sdk::export_app!($ty);
    };
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use std::collections::BTreeMap;

    /// Resultado de uma execução de teste.
    #[derive(Debug, PartialEq, Eq)]
    pub struct Out {
        pub out: String,
        pub err: String,
        pub code: u8,
        /// Arquivos gravados (`None` = apagado).
        pub written: BTreeMap<String, Option<String>>,
    }

    pub fn run_with(tool: &str, args: &[&str], stdin: &str, files: &[(&str, &str)]) -> Out {
        let files: BTreeMap<String, Vec<u8>> =
            files.iter().map(|(k, v)| (k.to_string(), v.as_bytes().to_vec())).collect();
        let mut input = Some(stdin.as_bytes().to_vec());
        let mut stdin_fn = || input.take().filter(|d| !d.is_empty());
        let mut read = |p: &str| files.get(p).cloned().ok_or_else(|| "não existe".to_string());
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut list = |p: &str| -> Result<Vec<(String, bool)>, String> {
            let pre = if p.is_empty() { String::new() } else { format!("{}/", p.trim_end_matches('/')) };
            let mut names: BTreeMap<String, bool> = BTreeMap::new();
            for k in files.keys() {
                if let Some(rest) = k.strip_prefix(&pre) {
                    match rest.split_once('/') {
                        Some((d, _)) => { names.insert(d.to_string(), true); }
                        None => { names.insert(rest.to_string(), false); }
                    }
                }
            }
            if names.is_empty() && !p.is_empty() { Err("não existe".into()) } else { Ok(names.into_iter().collect()) }
        };
        let mut written: BTreeMap<String, Option<String>> = BTreeMap::new();
        let wcell = std::cell::RefCell::new(&mut written);
        let mut wfile = |p: &str, d: &[u8]| -> Result<(), String> {
            wcell.borrow_mut().insert(p.to_string(), Some(String::from_utf8_lossy(d).into_owned()));
            Ok(())
        };
        let mut rfile = |p: &str| -> Result<(), String> {
            wcell.borrow_mut().insert(p.to_string(), None);
            Ok(())
        };
        let mut sink = |fd: u8, b: &[u8]| if fd == 1 { out.extend_from_slice(b) } else { err.extend_from_slice(b) };
        let mut full = vec![tool.to_string()];
        full.extend(args.iter().map(|s| s.to_string()));
        let env = vec![("A".to_string(), "1".to_string()), ("B".to_string(), "dois".to_string())];
        let mut io = Io::new(full, env, &mut stdin_fn, &mut read, &mut sink).with_list(&mut list).with_write(&mut wfile, &mut rfile);
        let code = run(&mut io);
        drop(io);
        drop(wcell);
        Out { written, out: String::from_utf8_lossy(&out).into_owned(), err: String::from_utf8_lossy(&err).into_owned(), code }
    }

    pub fn run1(tool: &str, args: &[&str], stdin: &str) -> String {
        let o = run_with(tool, args, stdin, &[]);
        assert_eq!(o.code, 0, "{tool} {args:?}: {}", o.err);
        o.out
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;

    #[test]
    fn true_false_unknown() {
        assert_eq!(run_with("true", &[], "", &[]).code, 0);
        assert_eq!(run_with("false", &[], "", &[]).code, 1);
        assert_eq!(run_with("nada", &[], "", &[]).code, 127);
    }
}
