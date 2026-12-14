//! Regras de `sora:app/fs` (A2a), iguais nas duas edições.
//!
//! - Tudo acontece dentro da **pasta pessoal** do usuário (Core: `/data/home`;
//!   Linux: diretório configurável). `/` e `""` são a raiz dela.
//! - Nomes longos (ADR-026): UTF-8 até 255 bytes, sem `/`, controles nem `\ : * ? " < > |`.
//!   Nada de `.`/`..`. Profundidade ≤ 8. (O FAT32 antigo do Core continua só 8.3: recusa com erro.)
//! - Listagens em ordem alfabética, só com nomes válidos.
//! - [`MemFs`]: implementação em memória com as mesmas regras (testes headless).

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

/// Maior arquivo lido/gravado de uma vez (16 MiB).
pub const MAX_FILE: usize = 16 * 1024 * 1024;
/// Maior profundidade de caminho.
pub const MAX_DEPTH: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsError {
    InvalidPath(String),
    NotFound(String),
    NotADirectory(String),
    IsADirectory(String),
    AlreadyExists(String),
    NotEmpty(String),
    TooLarge,
    NoSpace,
    Io(String),
    /// Mensagem já pronta (vinda do kernel pelo `last_error`).
    Message(String),
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FsError::InvalidPath(p) => write!(f, "caminho inválido: {p}"),
            FsError::NotFound(p) => write!(f, "não existe: {p}"),
            FsError::NotADirectory(p) => write!(f, "não é uma pasta: {p}"),
            FsError::IsADirectory(p) => write!(f, "é uma pasta: {p}"),
            FsError::AlreadyExists(p) => write!(f, "já existe: {p}"),
            FsError::NotEmpty(p) => write!(f, "pasta não está vazia: {p}"),
            FsError::TooLarge => write!(f, "arquivo maior que {} MiB", MAX_FILE >> 20),
            FsError::NoSpace => write!(f, "disco cheio"),
            FsError::Io(e) => write!(f, "erro de E/S: {e}"),
            FsError::Message(m) => f.write_str(m),
        }
    }
}

/// Entrada de listagem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// Última modificação, em segundos Unix (0 = desconhecida).
    pub mtime: u64,
}

fn valid_part(s: &str) -> bool {
    // Nomes longos (ADR-026): até 255 bytes de UTF-8, sem `/`, controles nem os caracteres que o
    // Windows recusa; `.` e `..` e espaço/ponto nas pontas ficam de fora.
    !s.is_empty()
        && s.len() <= 255
        && s != "."
        && s != ".."
        && !s.starts_with(' ')
        && !s.ends_with([' ', '.'])
        && !s.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
}

/// Nome válido para um componente de caminho.
pub fn valid_name(s: &str) -> bool {
    valid_part(s)
}

/// Divide e valida um caminho. `""`/`"/"` = raiz (lista vazia).
pub fn parse(path: &str) -> Result<Vec<&str>, FsError> {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() > MAX_DEPTH || !parts.iter().all(|p| valid_part(p)) {
        return Err(FsError::InvalidPath(path.to_string()));
    }
    Ok(parts)
}

/// Aplica o diretório de trabalho `cwd` a `path` (ambos relativos à raiz da pasta pessoal): um
/// caminho que começa com `/` ignora o `cwd`; `.` e `..` são resolvidos pelo texto (`..` na raiz
/// fica na raiz). O resultado não tem `/` no começo (`""` = raiz) e ainda precisa passar por [`parse`].
pub fn resolve(cwd: &str, path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if !path.starts_with('/') {
        parts.extend(cwd.split('/').filter(|p| !p.is_empty()));
    }
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

/// Forma canônica (`a/b.txt`), usada nas mensagens de erro.
pub fn canonical(parts: &[&str]) -> String {
    parts.join("/")
}

/// Ordena e descarta nomes que a ABI não aceita.
pub fn tidy(mut entries: Vec<Entry>) -> Vec<Entry> {
    entries.retain(|e| valid_part(&e.name));
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries
}

/// Listagem no fio (kernel ↔ runtime): por entrada `u8 dir, u64 tamanho, u64 mtime,
/// u16 tamanho do nome, nome`.
pub fn encode_list(entries: &[Entry]) -> Vec<u8> {
    let mut out = Vec::new();
    for e in entries {
        out.push(u8::from(e.is_dir));
        out.extend_from_slice(&e.size.to_le_bytes());
        out.extend_from_slice(&e.mtime.to_le_bytes());
        out.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
        out.extend_from_slice(e.name.as_bytes());
    }
    out
}

pub fn decode_list(mut b: &[u8]) -> Option<Vec<Entry>> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let is_dir = *b.first()? != 0;
        let size = u64::from_le_bytes(b.get(1..9)?.try_into().ok()?);
        let mtime = u64::from_le_bytes(b.get(9..17)?.try_into().ok()?);
        let n = u16::from_le_bytes(b.get(17..19)?.try_into().ok()?) as usize;
        let name = core::str::from_utf8(b.get(19..19 + n)?).ok()?.to_string();
        out.push(Entry { name, is_dir, size, mtime });
        b = &b[19 + n..];
    }
    Some(out)
}

/// Operações de `sora:app/fs` (os caminhos já chegam crus; cada backend valida
/// com [`parse`]).
pub trait Fs {
    fn read(&mut self, path: &str) -> Result<Vec<u8>, FsError>;
    fn write(&mut self, path: &str, data: &[u8]) -> Result<(), FsError>;
    fn list(&mut self, path: &str) -> Result<Vec<Entry>, FsError>;
    fn mkdir(&mut self, path: &str) -> Result<(), FsError>;
    fn remove(&mut self, path: &str) -> Result<(), FsError>;
    /// Renomeia/move um arquivo ou pasta (com tudo dentro). O destino não pode ser uma pasta; um
    /// arquivo de destino é substituído. O padrão só move arquivos (ler, gravar, remover).
    fn rename(&mut self, from: &str, to: &str) -> Result<(), FsError> {
        let data = self.read(from)?;
        self.write(to, &data)?;
        self.remove(from)
    }
}

#[derive(Debug, Clone)]
enum Node {
    File(Vec<u8>),
    Dir,
}

/// Pasta pessoal em memória com as regras da ABI.
#[derive(Debug, Default, Clone)]
pub struct MemFs {
    nodes: BTreeMap<String, Node>,
    /// Instante da última modificação de cada nó, em segundos Unix.
    times: BTreeMap<String, u64>,
    /// Relógio lógico: cada alteração avança um segundo (testes determinísticos).
    ticks: u64,
}

/// Início do relógio lógico do [`MemFs`] (2023-11-14).
const MEM_EPOCH: u64 = 1_700_000_000;

impl MemFs {
    fn touch(&mut self, key: &str) {
        self.ticks += 1;
        self.times.insert(key.to_string(), MEM_EPOCH + self.ticks);
    }

    fn parent_ok(&self, parts: &[&str]) -> Result<(), FsError> {
        for i in 1..parts.len() {
            let p = canonical(&parts[..i]);
            match self.nodes.get(&p) {
                Some(Node::Dir) => {}
                Some(Node::File(_)) => return Err(FsError::NotADirectory(p)),
                None => return Err(FsError::NotFound(p)),
            }
        }
        Ok(())
    }
}

impl Fs for MemFs {
    fn read(&mut self, path: &str) -> Result<Vec<u8>, FsError> {
        let parts = parse(path)?;
        let key = canonical(&parts);
        self.parent_ok(&parts)?;
        match self.nodes.get(&key) {
            Some(Node::File(d)) => Ok(d.clone()),
            Some(Node::Dir) => Err(FsError::IsADirectory(key)),
            None if parts.is_empty() => Err(FsError::IsADirectory(key)),
            None => Err(FsError::NotFound(key)),
        }
    }

    fn write(&mut self, path: &str, data: &[u8]) -> Result<(), FsError> {
        let parts = parse(path)?;
        if data.len() > MAX_FILE {
            return Err(FsError::TooLarge);
        }
        let key = canonical(&parts);
        if parts.is_empty() {
            return Err(FsError::IsADirectory(key));
        }
        self.parent_ok(&parts)?;
        if let Some(Node::Dir) = self.nodes.get(&key) {
            return Err(FsError::IsADirectory(key));
        }
        self.touch(&key);
        self.nodes.insert(key, Node::File(data.to_vec()));
        Ok(())
    }

    fn list(&mut self, path: &str) -> Result<Vec<Entry>, FsError> {
        let parts = parse(path)?;
        let key = canonical(&parts);
        if !parts.is_empty() {
            self.parent_ok(&parts)?;
            match self.nodes.get(&key) {
                Some(Node::Dir) => {}
                Some(Node::File(_)) => return Err(FsError::NotADirectory(key)),
                None => return Err(FsError::NotFound(key)),
            }
        }
        let prefix = if key.is_empty() {
            String::new()
        } else {
            format!("{key}/")
        };
        let entries = self
            .nodes
            .iter()
            .filter_map(|(k, n)| {
                let rest = k.strip_prefix(&prefix)?;
                (!rest.is_empty() && !rest.contains('/')).then(|| Entry {
                    name: rest.to_string(),
                    mtime: self.times.get(k).copied().unwrap_or(0),
                    is_dir: matches!(n, Node::Dir),
                    size: match n {
                        Node::File(d) => d.len() as u64,
                        Node::Dir => 0,
                    },
                })
            })
            .collect();
        Ok(tidy(entries))
    }

    fn mkdir(&mut self, path: &str) -> Result<(), FsError> {
        let parts = parse(path)?;
        let key = canonical(&parts);
        if parts.is_empty() || self.nodes.contains_key(&key) {
            return Err(FsError::AlreadyExists(key));
        }
        self.parent_ok(&parts)?;
        self.touch(&key);
        self.nodes.insert(key, Node::Dir);
        Ok(())
    }

    fn remove(&mut self, path: &str) -> Result<(), FsError> {
        let parts = parse(path)?;
        let key = canonical(&parts);
        if parts.is_empty() {
            return Err(FsError::InvalidPath(path.to_string()));
        }
        self.parent_ok(&parts)?;
        match self.nodes.get(&key) {
            None => return Err(FsError::NotFound(key)),
            Some(Node::Dir) => {
                let prefix = format!("{key}/");
                if self.nodes.keys().any(|k| k.starts_with(&prefix)) {
                    return Err(FsError::NotEmpty(key));
                }
            }
            Some(Node::File(_)) => {}
        }
        self.nodes.remove(&key);
        self.times.remove(&key);
        Ok(())
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), FsError> {
        let (pf, pt) = (parse(from)?, parse(to)?);
        let (kf, kt) = (canonical(&pf), canonical(&pt));
        if pf.is_empty() || pt.is_empty() {
            return Err(FsError::InvalidPath(from.to_string()));
        }
        self.parent_ok(&pf)?;
        self.parent_ok(&pt)?;
        let Some(node) = self.nodes.get(&kf).cloned() else {
            return Err(FsError::NotFound(kf));
        };
        if kf == kt {
            return Ok(());
        }
        let dir = matches!(node, Node::Dir);
        if dir && kt.starts_with(&format!("{kf}/")) {
            return Err(FsError::InvalidPath(to.to_string()));
        }
        match self.nodes.get(&kt) {
            Some(Node::Dir) => return Err(FsError::IsADirectory(kt)),
            Some(Node::File(_)) if dir => return Err(FsError::AlreadyExists(kt)),
            _ => {}
        }
        // Move o nó e, se for pasta, toda a subárvore.
        let prefix = format!("{kf}/");
        let moved: Vec<String> = self.nodes.keys().filter(|k| **k == kf || k.starts_with(&prefix)).cloned().collect();
        for k in moved {
            let nk = format!("{kt}{}", &k[kf.len()..]);
            if let Some(n) = self.nodes.remove(&k) {
                self.nodes.insert(nk.clone(), n);
            }
            if let Some(t) = self.times.remove(&k) {
                self.times.insert(nk, t);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn paths() {
        assert_eq!(parse("/a/b.txt").unwrap(), ["a", "b.txt"]);
        assert_eq!(parse("").unwrap(), Vec::<&str>::new());
        assert_eq!(parse("/Documents/Relatório final.txt").unwrap(), ["Documents", "Relatório final.txt"]);
        let longo = "x".repeat(256);
        for bad in ["a/../b", "a/./b", " a", "a ", "a.", "a:b", "a*b", "a\\b", "tab\tx", longo.as_str()] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn memfs_semantics() {
        let mut fs = MemFs::default();
        fs.mkdir("conf").unwrap();
        fs.write("conf/a.txt", b"xyz").unwrap();
        assert_eq!(fs.read("/conf/a.txt").unwrap(), b"xyz");
        assert_eq!(
            fs.list("conf").unwrap(),
            vec![Entry {
                name: "a.txt".into(),
                is_dir: false,
                size: 3,
                mtime: MEM_EPOCH + 2,
            }]
        );
        assert_eq!(
            fs.read("nao.txt").unwrap_err().to_string(),
            "não existe: nao.txt"
        );
        assert_eq!(
            fs.write("x/y", b"").unwrap_err(),
            FsError::NotFound("x".into())
        );
        assert_eq!(
            fs.remove("conf").unwrap_err(),
            FsError::NotEmpty("conf".into())
        );
        fs.remove("conf/a.txt").unwrap();
        fs.remove("conf").unwrap();
        assert!(fs.list("").unwrap().is_empty());
    }

    #[test]
    fn memfs_rename_files_and_trees() {
        let mut fs = MemFs::default();
        fs.mkdir("a").unwrap();
        fs.mkdir("a/b").unwrap();
        fs.write("a/b/x.txt", b"1").unwrap();
        fs.write("a/y.txt", b"2").unwrap();
        let t_x = fs.list("a/b").unwrap()[0].mtime;
        fs.rename("a", "z").unwrap();
        assert_eq!(fs.read("z/b/x.txt").unwrap(), b"1");
        assert_eq!(fs.read("z/y.txt").unwrap(), b"2");
        assert_eq!(fs.list("z/b").unwrap()[0].mtime, t_x, "mover não mexe no mtime");
        assert!(fs.list("a").is_err());
        // arquivo substitui arquivo; pasta não vira filho de si mesma; destino pasta recusa
        fs.write("w.txt", b"novo").unwrap();
        fs.rename("w.txt", "z/y.txt").unwrap();
        assert_eq!(fs.read("z/y.txt").unwrap(), b"novo");
        assert_eq!(fs.rename("z", "z/b/c").unwrap_err(), FsError::InvalidPath("z/b/c".into()));
        fs.write("f", b"").unwrap();
        assert_eq!(fs.rename("f", "z").unwrap_err(), FsError::IsADirectory("z".into()));
        assert_eq!(fs.rename("z", "f").unwrap_err(), FsError::AlreadyExists("f".into()));
        assert_eq!(fs.rename("nao", "q").unwrap_err(), FsError::NotFound("nao".into()));
    }

    #[test]
    fn list_wire_roundtrip() {
        let e = vec![
            Entry {
                name: "a".into(),
                is_dir: true,
                size: 0,
                mtime: 7,
            },
            Entry {
                name: "b.txt".into(),
                is_dir: false,
                size: 42,
                mtime: 1_700_000_123,
            },
        ];
        assert_eq!(decode_list(&encode_list(&e)).unwrap(), e);
    }
}

#[cfg(test)]
mod resolve_tests {
    use super::resolve;

    #[test]
    fn resolve_paths() {
        assert_eq!(resolve("", "a/b"), "a/b");
        assert_eq!(resolve("d", "a"), "d/a");
        assert_eq!(resolve("d/e", "../a"), "d/a");
        assert_eq!(resolve("d", "/a"), "a");
        assert_eq!(resolve("d", ""), "d");
        assert_eq!(resolve("d", "."), "d");
        assert_eq!(resolve("d", ".."), "");
        assert_eq!(resolve("", "../.."), "");
        assert_eq!(resolve("d", "./x/./y/"), "d/x/y");
        assert_eq!(resolve("d/e", "/"), "");
    }
}
