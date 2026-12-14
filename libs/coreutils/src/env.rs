//! `env` — imprime o ambiente (`NOME=valor`, um por linha).

use crate::Io;

pub fn main(io: &mut Io) -> u8 {
    if io.args.len() > 1 {
        io.fail("argumentos não suportados (só lista o ambiente)");
        return 2;
    }
    let lines: Vec<String> = io.env.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
    for l in lines {
        io.puts(&l);
    }
    0
}

#[cfg(test)]
mod tests {
    use crate::testing::*;
    #[test]
    fn lista() {
        assert_eq!(run1("env", &[], ""), "A=1\nB=dois\n");
        assert_eq!(run_with("env", &["x"], "", &[]).code, 2);
    }
}
