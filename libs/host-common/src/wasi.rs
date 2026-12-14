//! Constantes do subconjunto WASI da ABI (A1c, ADR-010), iguais nas duas edições.

/// Versão dos pacotes WASI importados pelo mundo `app`.
pub const VERSION: &str = "0.2.12";

/// Variável de ambiente que todo host define com a edição (`linux`/`core`).
pub const EDITION_VAR: &str = "SORA_EDITION";

/// Resultado de `wasi:cli/exit`: código 0 encerra o app com sucesso; qualquer
/// outro vira erro com esta mensagem. `exit(err)` equivale ao código 1.
pub fn exit_result(code: u8) -> Result<(), alloc::string::String> {
    if code == 0 {
        Ok(())
    } else {
        Err(alloc::format!("o app saiu com código {code}"))
    }
}

/// Inverso de [`exit_result`]: o código numérico de uma mensagem "o app saiu
/// com código N". Outra mensagem (erro de `run`, trap...) não tem código.
pub fn parse_exit_message(msg: &str) -> Option<u8> {
    msg.strip_prefix("o app saiu com código ")?.parse().ok()
}

/// Maior pedido aceito em `get-random-bytes` (o app não tem mais memória que isso).
pub const MAX_RANDOM: u64 = 64 * 1024 * 1024;

/// Converte data civil (UTC) em segundos desde 1970-01-01 (algoritmo de
/// Howard Hinnant, `days_from_civil`). Usado pelo RTC do Core.
pub fn unix_seconds(year: i64, month: u32, day: u32, h: u32, m: u32, s: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    days * 86_400 + (h * 3600 + m * 60 + s) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_to_unix() {
        assert_eq!(unix_seconds(1970, 1, 1, 0, 0, 0), 0);
        assert_eq!(unix_seconds(2000, 3, 1, 0, 0, 0), 951_868_800);
        assert_eq!(unix_seconds(2026, 12, 3, 18, 30, 5), 1_796_322_605);
    }

    #[test]
    fn exit_codes() {
        assert_eq!(exit_result(0), Ok(()));
        assert_eq!(exit_result(1).unwrap_err(), "o app saiu com código 1");
        assert_eq!(parse_exit_message(&exit_result(42).unwrap_err()), Some(42));
        assert_eq!(parse_exit_message("trap: x"), None);
        assert_eq!(parse_exit_message("o app saiu com código 300"), None);
    }
}
