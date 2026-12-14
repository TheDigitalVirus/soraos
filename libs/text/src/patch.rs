//! Leitura e aplicação de diffs unificados (o que o `patch` faz).

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::diff::split_lines;

/// Um bloco `@@`. Cada linha é (marca, conteúdo com o `\n` do fim, se houver); a marca é
/// `' '`, `'-'` ou `'+'`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: usize,
    pub old_len: usize,
    pub new_start: usize,
    pub new_len: usize,
    pub lines: Vec<(u8, Vec<u8>)>,
}

/// As mudanças de um arquivo: nomes das linhas `---`/`+++` (sem data) e os blocos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePatch {
    pub old_name: String,
    pub new_name: String,
    pub hunks: Vec<Hunk>,
}

impl FilePatch {
    /// Arquivo criado pelo patch (o lado velho é `/dev/null`).
    pub fn is_create(&self) -> bool {
        self.old_name == "/dev/null"
    }

    /// Arquivo apagado pelo patch.
    pub fn is_delete(&self) -> bool {
        self.new_name == "/dev/null"
    }
}

fn header_name(rest: &str) -> String {
    // "nome<TAB>data" ou "nome  data": o nome vai até o primeiro tab; sem tab, até o primeiro espaço
    // seguido de algo que pareça data (aqui basta cortar no tab).
    let rest = rest.trim_end_matches(['\r', '\n']);
    let name = rest.split('\t').next().unwrap_or(rest);
    name.trim_end().to_string()
}

fn parse_range(s: &str) -> Option<(usize, usize)> {
    match s.split_once(',') {
        Some((a, b)) => Some((a.parse().ok()?, b.parse().ok()?)),
        None => Some((s.parse().ok()?, 1)),
    }
}

fn parse_hunk_header(line: &str) -> Option<(usize, usize, usize, usize)> {
    let rest = line.strip_prefix("@@ -")?;
    let (old, rest) = rest.split_once(" +")?;
    let (new, _) = rest.split_once(" @@")?;
    let (os, ol) = parse_range(old)?;
    let (ns, nl) = parse_range(new)?;
    Some((os, ol, ns, nl))
}

/// Lê um texto com um ou mais diffs unificados. Lixo antes de cada `---` (cabeçalhos de `git`,
/// `diff -u a b`, `Index:`) é ignorado.
pub fn parse(patch: &[u8]) -> Result<Vec<FilePatch>, String> {
    let lines = split_lines(patch);
    let text = |i: usize| -> String { String::from_utf8_lossy(lines[i]).into_owned() };
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if !(lines[i].starts_with(b"--- ") && i + 1 < lines.len() && lines[i + 1].starts_with(b"+++ ")) {
            i += 1;
            continue;
        }
        let old_name = header_name(&text(i)[4..]);
        let new_name = header_name(&text(i + 1)[4..]);
        i += 2;
        let mut hunks = Vec::new();
        while i < lines.len() && lines[i].starts_with(b"@@ ") {
            let Some((os, ol, ns, nl)) = parse_hunk_header(&text(i)) else {
                return Err(alloc::format!("cabeçalho de bloco malformado: {}", text(i).trim_end()));
            };
            i += 1;
            let (mut old_seen, mut new_seen) = (0, 0);
            let mut body: Vec<(u8, Vec<u8>)> = Vec::new();
            while (old_seen < ol || new_seen < nl) && i < lines.len() {
                let l = lines[i];
                match l.first() {
                    Some(b' ') => {
                        body.push((b' ', l[1..].to_vec()));
                        old_seen += 1;
                        new_seen += 1;
                    }
                    Some(b'-') => {
                        body.push((b'-', l[1..].to_vec()));
                        old_seen += 1;
                    }
                    Some(b'+') => {
                        body.push((b'+', l[1..].to_vec()));
                        new_seen += 1;
                    }
                    // Editores que cortam o espaço de uma linha de contexto vazia.
                    Some(b'\n') | Some(b'\r') => {
                        body.push((b' ', b"\n".to_vec()));
                        old_seen += 1;
                        new_seen += 1;
                    }
                    _ => return Err(alloc::format!("bloco truncado ou com linha inválida: {}", text(i).trim_end())),
                }
                i += 1;
                // "\ No newline at end of file" tira o \n da linha anterior.
                while i < lines.len() && lines[i].starts_with(b"\\") {
                    if let Some(last) = body.last_mut() {
                        if last.1.ends_with(b"\n") {
                            last.1.pop();
                        }
                    }
                    i += 1;
                }
            }
            if old_seen != ol || new_seen != nl {
                return Err(alloc::format!("bloco truncado (esperava -{ol} +{nl}, achou -{old_seen} +{new_seen})"));
            }
            hunks.push(Hunk { old_start: os, old_len: ol, new_start: ns, new_len: nl, lines: body });
        }
        if hunks.is_empty() {
            return Err(alloc::format!("{old_name}: diff sem blocos"));
        }
        out.push(FilePatch { old_name, new_name, hunks });
    }
    if out.is_empty() {
        return Err("não há diff unificado válido na entrada".to_string());
    }
    Ok(out)
}

/// Tira os `n` primeiros componentes do caminho (`-pN`). `None` se o caminho tem menos que isso.
pub fn strip_path(name: &str, n: usize) -> Option<String> {
    let mut rest = name;
    for _ in 0..n {
        let (_, tail) = rest.split_once('/')?;
        rest = tail.trim_start_matches('/');
    }
    if rest.is_empty() { None } else { Some(rest.to_string()) }
}

/// O que cada bloco fez ao ser aplicado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Applied {
    /// Deslocamento (em linhas) em relação ao lugar indicado no cabeçalho.
    pub offset: isize,
}

/// Aplica os blocos a `orig`. Cada bloco é procurado primeiro onde o cabeçalho manda, depois cada
/// vez mais longe (como o `patch`); sem fuzz: o contexto tem que casar inteiro. Com `reverse`,
/// desfaz o diff. Tudo ou nada: no primeiro bloco que não casa devolve `Err` e nada é produzido.
pub fn apply(orig: &[u8], hunks: &[Hunk], reverse: bool) -> Result<(Vec<u8>, Vec<Applied>), String> {
    let src = split_lines(orig);
    let mut out: Vec<u8> = Vec::new();
    let mut pos = 0usize; // próxima linha de `src` ainda não copiada
    let mut shift: isize = 0;
    let mut applied = Vec::new();
    for (n, h) in hunks.iter().enumerate() {
        let add_mark = if reverse { b'-' } else { b'+' };
        let old: Vec<&[u8]> = h.lines.iter().filter(|(m, _)| *m != add_mark).map(|(_, l)| l.as_slice()).collect();
        let (start, len) = if reverse { (h.new_start, h.new_len) } else { (h.old_start, h.old_len) };
        // `start` 1-based; com 0 linhas velhas o bloco vai DEPOIS da linha `start`.
        let nominal = if len == 0 { start as isize } else { start as isize - 1 } + shift;
        let fits = |at: isize| -> bool {
            if at < pos as isize || at as usize + old.len() > src.len() {
                return false;
            }
            old.iter().enumerate().all(|(k, l)| src[at as usize + k] == *l)
        };
        let max = src.len() as isize + 1;
        let mut found = None;
        for d in 0..=max {
            if fits(nominal + d) {
                found = Some(nominal + d);
                break;
            }
            if d > 0 && fits(nominal - d) {
                found = Some(nominal - d);
                break;
            }
        }
        let Some(at) = found else {
            return Err(alloc::format!("bloco #{} não casa (perto da linha {})", n + 1, nominal.max(0) + 1));
        };
        let at = at as usize;
        for l in &src[pos..at] {
            out.extend_from_slice(l);
        }
        for (m, l) in &h.lines {
            if *m == b' ' || *m == add_mark {
                out.extend_from_slice(l);
            }
        }
        pos = at + old.len();
        let off = at as isize - nominal;
        shift += off;
        applied.push(Applied { offset: off });
    }
    for l in &src[pos..] {
        out.extend_from_slice(l);
    }
    Ok((out, applied))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use alloc::string::String;
    use crate::diff::unified;

    fn roundtrip(a: &str, b: &str) {
        let (la, lb) = (split_lines(a.as_bytes()), split_lines(b.as_bytes()));
        let u = unified("a/f", "b/f", &la, &lb, 3);
        let parsed = parse(&u).unwrap();
        assert_eq!(parsed.len(), 1);
        let (got, _) = apply(a.as_bytes(), &parsed[0].hunks, false).unwrap();
        assert_eq!(got, b.as_bytes(), "{a:?} → {b:?}");
        let (back, _) = apply(b.as_bytes(), &parsed[0].hunks, true).unwrap();
        assert_eq!(back, a.as_bytes(), "reverso de {a:?} → {b:?}");
    }

    #[test]
    fn apply_roundtrips() {
        roundtrip("a\nb\nc\n", "a\nX\nc\n");
        roundtrip("", "novo\n");
        roundtrip("velho\n", "");
        roundtrip("x\ny", "x\ny\n");
        roundtrip("x\ny\n", "x\ny");
        let a: String = (1..=30).map(|i| format!("l{i}\n")).collect();
        let b = a.replace("l3\n", "tres\n").replace("l20\n", "").replace("l29\n", "l29\nextra\n");
        roundtrip(&a, &b);
    }

    #[test]
    fn parse_headers_and_names() {
        let p = b"diff --git a/x b/x\nindex 1..2\n--- a/x\t2020-01-01\n+++ b/x\t2020-01-02\n@@ -1 +1 @@\n-a\n+b\n--- /dev/null\n+++ b/novo\n@@ -0,0 +1,2 @@\n+1\n+2\n";
        let v = parse(p).unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].old_name.as_str(), v[0].new_name.as_str()), ("a/x", "b/x"));
        assert!(v[1].is_create() && !v[1].is_delete());
        assert_eq!(strip_path("a/x/y", 1).as_deref(), Some("x/y"));
        assert_eq!(strip_path("x", 1), None);
        assert_eq!(strip_path("x", 0).as_deref(), Some("x"));
    }

    #[test]
    fn parse_rejects_garbage() {
        assert!(parse(b"nada aqui\n").is_err());
        assert!(parse(b"--- a\n+++ b\n@@ -1,2 +1,2 @@\n a\n").is_err());
        assert!(parse(b"--- a\n+++ b\n@@ lixo @@\n").is_err());
    }

    #[test]
    fn offset_and_failure() {
        let patch = b"--- f\n+++ f\n@@ -2,3 +2,3 @@\n b\n-c\n+C\n d\n";
        let h = parse(patch).unwrap();
        // o arquivo ganhou 3 linhas no começo: o bloco acha o lugar certo
        let (got, ap) = apply(b"x\ny\nz\na\nb\nc\nd\ne\n", &h[0].hunks, false).unwrap();
        assert_eq!(got, b"x\ny\nz\na\nb\nC\nd\ne\n");
        assert_eq!(ap[0].offset, 3);
        // contexto diferente: falha e não produz nada
        assert!(apply(b"a\nb\nQ\nd\n", &h[0].hunks, false).is_err());
    }

    #[test]
    fn multiple_hunks_keep_shift() {
        let a: String = (1..=40).map(|i| format!("l{i}\n")).collect();
        let b = a.replace("l5\n", "l5\nnova\n").replace("l35\n", "trinta e cinco\n");
        let u = unified("f", "f", &split_lines(a.as_bytes()), &split_lines(b.as_bytes()), 2);
        let h = parse(&u).unwrap();
        assert_eq!(h[0].hunks.len(), 2);
        let with_header = alloc::format!("c0\nc1\n{a}");
        let (got, _) = apply(with_header.as_bytes(), &h[0].hunks, false).unwrap();
        assert_eq!(got, alloc::format!("c0\nc1\n{b}").as_bytes());
    }
}
