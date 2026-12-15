//! Idioma da interface (I3): nomes de dias e meses e a linha de data, em português do Brasil e inglês.
//!
//! Só o que passa por aqui muda com a preferência `language`; o resto dos textos do sistema continua
//! em português. Texto novo de interface que deva ser traduzido entra neste módulo.

use alloc::format;
use alloc::string::String;

pub use crate::settings::Language;

const DAYS_PT: [&str; 7] =
    ["domingo", "segunda-feira", "terça-feira", "quarta-feira", "quinta-feira", "sexta-feira", "sábado"];
const DAYS_EN: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS_PT: [&str; 12] = [
    "janeiro", "fevereiro", "março", "abril", "maio", "junho", "julho", "agosto", "setembro", "outubro",
    "novembro", "dezembro",
];
const MONTHS_EN: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October",
    "November", "December",
];

/// Data civil (UTC) a partir de segundos Unix: (ano, mês, dia, hora, minuto, segundo, dia da
/// semana 0 = domingo). `civil_from_days`, H. Hinnant.
pub fn civil(secs: i64) -> (i64, u32, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    let wd = ((days % 7 + 11) % 7) as u32; // 1970-01-01 foi quinta (4)
    (y, m, d, (rem / 3600) as u32, (rem / 60 % 60) as u32, (rem % 60) as u32, wd)
}

/// Nome do dia da semana (`0` = domingo).
pub fn weekday(lang: Language, wd: u32) -> &'static str {
    let i = wd as usize % 7;
    match lang {
        Language::PtBr => DAYS_PT[i],
        Language::En => DAYS_EN[i],
    }
}

/// Nome do mês (`1` = janeiro).
pub fn month(lang: Language, month: u32) -> &'static str {
    let i = (month.clamp(1, 12) - 1) as usize;
    match lang {
        Language::PtBr => MONTHS_PT[i],
        Language::En => MONTHS_EN[i],
    }
}

/// Abreviação de três letras do dia (`0` = domingo): `dom`/`Sun`.
pub fn weekday_short(lang: Language, wd: u32) -> String {
    weekday(lang, wd).chars().take(3).collect()
}

/// Abreviação de três letras do mês (`1` = janeiro): `jan`/`Jan`.
pub fn month_short(lang: Language, m: u32) -> String {
    month(lang, m).chars().take(3).collect()
}

/// Linha de data por extenso: `terça-feira, 15 de dezembro de 2026` ou `Tuesday, December 15, 2026`.
pub fn long_date(lang: Language, wd: u32, day: u32, month_n: u32, year: i64) -> String {
    match lang {
        Language::PtBr => format!("{}, {day} de {} de {year}", weekday(lang, wd), month(lang, month_n)),
        Language::En => format!("{}, {} {day}, {year}", weekday(lang, wd), month(lang, month_n)),
    }
}

/// Indicador de manhã/tarde do relógio de 12 h.
pub fn am_pm(_lang: Language, pm: bool) -> &'static str {
    if pm { "PM" } else { "AM" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_dates() {
        assert_eq!(weekday(Language::PtBr, 2), "terça-feira");
        assert_eq!(weekday(Language::En, 2), "Tuesday");
        assert_eq!(month(Language::PtBr, 12), "dezembro");
        assert_eq!(month(Language::En, 3), "March");
        assert_eq!(weekday_short(Language::PtBr, 0), "dom");
        assert_eq!(month_short(Language::En, 12), "Dec");
        assert_eq!(long_date(Language::PtBr, 2, 15, 12, 2026), "terça-feira, 15 de dezembro de 2026");
        assert_eq!(long_date(Language::En, 2, 15, 12, 2026), "Tuesday, December 15, 2026");
        // Fora do intervalo não quebra.
        assert_eq!(month(Language::En, 0), "January");
        assert_eq!(month(Language::En, 99), "December");
        assert_eq!(weekday(Language::PtBr, 9), "terça-feira");
    }

    #[test]
    fn language_codes() {
        assert_eq!(Language::parse("pt-BR"), Some(Language::PtBr));
        assert_eq!(Language::parse("en"), Some(Language::En));
        assert_eq!(Language::parse("fr"), None);
        assert_eq!(Language::En.code(), "en");
    }
}
