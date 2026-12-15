//! Regras de `sora:app/proc` (A2b), iguais nas duas edições.
//!
//! `run(nome, args)` executa outro app instalado **até o fim**, compartilhando o
//! terminal (saída e entrada) e a pasta pessoal do chamador. O filho usa as
//! capabilities do **próprio** manifesto. Resultado: `ok` se ele terminou bem;
//! senão `err` com o motivo (mesmas mensagens nas duas edições, ver abaixo).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Profundidade máxima de apps iniciados uns pelos outros (shell → app → ...).
pub const MAX_DEPTH: usize = 4;
/// Mais argumentos por chamada.
pub const MAX_ARGS: usize = 64;

/// Nome de app válido: `[a-z0-9_-]`, 1..=32.
pub fn valid_name(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

pub fn not_found(name: &str) -> String {
    format!("app não encontrado: {name}")
}

pub fn too_deep() -> String {
    format!("apps aninhados demais (máximo {MAX_DEPTH})")
}

pub fn denied(cap: &str) -> String {
    format!("o app usou '{cap}' sem a capability")
}

pub fn trap(msg: &str) -> String {
    format!("trap: {msg}")
}

/// Código de saída (0–255) de um filho a partir do resultado de `run`/`wait`
/// (ADR-028): `ok` = 0; "o app saiu com código N" = N; qualquer outro erro
/// (`err` do app, trap, capability negada, combustível) = 1.
pub fn exit_code(r: &Result<(), String>) -> u8 {
    match r {
        Ok(()) => 0,
        Err(m) => match crate::wasi::parse_exit_message(m) {
            Some(c) if c != 0 => c,
            _ => 1,
        },
    }
}

pub const OUT_OF_FUEL: &str = "o app esgotou o combustível";

/// Resultado de `wait` de um app encerrado por `kill`/`kill-pid` (I0), igual nas duas edições.
pub const KILLED: &str = "o app foi encerrado";

/// `kill-pid` fora do Core (na Linux Edition o `procs` lista o `/proc` do host).
pub const KILL_PID_UNSUPPORTED: &str = "encerrar por pid só existe no SORAOS Core";

/// `kill`/`kill-pid` num identificador que não existe (ou já terminou).
pub fn no_process(pid: u32) -> String {
    format!("processo inexistente: {pid}")
}

/// `kill-pid` num processo que não pode ser encerrado (o próprio app ou um serviço do sistema).
pub fn kill_refused(pid: u32) -> String {
    format!("não é possível encerrar o processo {pid}")
}

/// Argumentos no fio (syscall do Core): `u32 n` + (`u32 len`, bytes)*.
pub fn encode_args(args: &[String]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(args.len() as u32).to_le_bytes());
    for a in args {
        out.extend_from_slice(&(a.len() as u32).to_le_bytes());
        out.extend_from_slice(a.as_bytes());
    }
    out
}

pub fn decode_args(mut b: &[u8]) -> Option<Vec<String>> {
    let n = u32::from_le_bytes(b.get(..4)?.try_into().ok()?) as usize;
    if n > MAX_ARGS {
        return None;
    }
    b = &b[4..];
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let len = u32::from_le_bytes(b.get(..4)?.try_into().ok()?) as usize;
        out.push(String::from(core::str::from_utf8(b.get(4..4 + len)?).ok()?));
        b = &b[4 + len..];
    }
    b.is_empty().then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn names_and_args() {
        assert!(valid_name("hexdump") && valid_name("conf-chd"));
        assert!(!valid_name("") && !valid_name("../x") && !valid_name("Shell"));
        let args = vec![String::from("a b"), String::from("ção")];
        assert_eq!(decode_args(&encode_args(&args)).unwrap(), args);
        assert_eq!(decode_args(&[1, 0, 0]), None);
    }

    #[test]
    fn exit_codes_of_results() {
        assert_eq!(exit_code(&Ok(())), 0);
        assert_eq!(exit_code(&Err("o app saiu com código 7".into())), 7);
        assert_eq!(exit_code(&Err("falhou".into())), 1);
        assert_eq!(exit_code(&Err(trap("x"))), 1);
    }
}

