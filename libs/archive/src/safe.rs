//! Regras de extração segura.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Error, Result};

/// Normaliza o nome de uma entrada para um caminho relativo seguro (`a/b/c`, sem `.` nem `//`).
///
/// Recusa: caminho absoluto (`/x`, `\x`), letra de unidade (`C:`), componente `..`, byte NUL e
/// qualquer `\` (tratado como separador: `a\..\b` seria uma fuga no Windows). A raiz (`.` ou `./`)
/// vira texto vazio: quem extrai a ignora.
pub fn clean(name: &str) -> Result<String> {
    if name.contains('\0') {
        return Err(Error("nome com byte NUL"));
    }
    let name = name.replace('\\', "/");
    if name.starts_with('/') {
        return Err(Error("caminho absoluto"));
    }
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err(Error("letra de unidade no caminho"));
    }
    let mut parts: Vec<&str> = Vec::new();
    for c in name.split('/') {
        match c {
            "" | "." => {}
            ".." => return Err(Error("componente '..' no caminho")),
            other => parts.push(other),
        }
    }
    Ok(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_and_normalizes() {
        assert_eq!(clean("a/b.txt").unwrap(), "a/b.txt");
        assert_eq!(clean("./a//b/./c/").unwrap(), "a/b/c");
        assert_eq!(clean("./").unwrap(), "");
        assert_eq!(clean(".").unwrap(), "");
        assert_eq!(clean("a..b/..c/d..").unwrap(), "a..b/..c/d..");
        assert_eq!(clean("pasta\\arq").unwrap(), "pasta/arq");
    }

    #[test]
    fn refuses_escapes() {
        for bad in [
            "/etc/passwd", "../x", "a/../../x", "a/..", "..", "C:/x", "c:x", "\\x", "a\\..\\b", "a/b/../../..", "x\0y",
            "//rede/x",
        ] {
            assert!(clean(bad).is_err(), "{bad:?} deveria ser recusado");
        }
    }
}
