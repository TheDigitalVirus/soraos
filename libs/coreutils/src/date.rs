//! `date` — data e hora locais, respeitando o fuso (`utc-offset`) e o idioma (`language`) do sistema.
//!
//! `date`, `date -u` (UTC) e `date +FORMATO` com `%Y %y %m %d %e %H %I %M %S %p %z %Z %a %A %b %B %F %T %s %n %t %%`.

use crate::Io;
use sora_host_common::i18n::{self, civil};
use sora_host_common::settings::Language;

const DEFAULT: &str = "%a %d %b %Y %H:%M:%S %z";

pub fn main(io: &mut Io) -> u8 {
    let mut utc = false;
    let mut format: Option<String> = None;
    for a in io.rest() {
        if a == "-u" || a == "--utc" {
            utc = true;
        } else if let Some(f) = a.strip_prefix('+') {
            format = Some(f.to_string());
        } else {
            io.fail(&format!("argumento inválido: {a} (uso: date [-u] [+FORMATO])"));
            return 2;
        }
    }
    let Some(env) = io.clock_env() else {
        io.fail("relógio indisponível neste sistema");
        return 1;
    };
    let offset = if utc { 0 } else { (env.setting)("utc-offset").trim().parse::<i32>().unwrap_or(0) };
    let lang = Language::parse(&(env.setting)("language")).unwrap_or_default();
    let secs = (env.wall)();
    let out = render(format.as_deref().unwrap_or(DEFAULT), secs, offset, lang);
    io.puts(&out);
    io.puts("\n");
    0
}

/// Formata `secs` (Unix) no fuso `offset_min` (minutos a leste de UTC).
pub fn render(fmt: &str, secs: u64, offset_min: i32, lang: Language) -> String {
    let local = secs as i64 + i64::from(offset_min) * 60;
    let (y, mo, d, h, mi, s, wd) = civil(local);
    let sign = if offset_min < 0 { '-' } else { '+' };
    let abs = offset_min.unsigned_abs();
    let h12 = if h % 12 == 0 { 12 } else { h % 12 };
    let mut out = String::new();
    let mut it = fmt.chars();
    while let Some(c) = it.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('Y') => out.push_str(&y.to_string()),
            Some('y') => out.push_str(&format!("{:02}", y.rem_euclid(100))),
            Some('m') => out.push_str(&format!("{mo:02}")),
            Some('d') => out.push_str(&format!("{d:02}")),
            Some('e') => out.push_str(&format!("{d:2}")),
            Some('H') => out.push_str(&format!("{h:02}")),
            Some('I') => out.push_str(&format!("{h12:02}")),
            Some('M') => out.push_str(&format!("{mi:02}")),
            Some('S') => out.push_str(&format!("{s:02}")),
            Some('p') => out.push_str(i18n::am_pm(lang, h >= 12)),
            Some('z') => out.push_str(&format!("{sign}{:02}{:02}", abs / 60, abs % 60)),
            Some('Z') => out.push_str(&if offset_min == 0 { "UTC".to_string() } else { format!("{sign}{:02}{:02}", abs / 60, abs % 60) }),
            Some('a') => out.push_str(&i18n::weekday_short(lang, wd)),
            Some('A') => out.push_str(i18n::weekday(lang, wd)),
            Some('b') => out.push_str(&i18n::month_short(lang, mo)),
            Some('B') => out.push_str(i18n::month(lang, mo)),
            Some('F') => out.push_str(&format!("{y}-{mo:02}-{d:02}")),
            Some('T') => out.push_str(&format!("{h:02}:{mi:02}:{s:02}")),
            Some('s') => out.push_str(&secs.to_string()),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('%') => out.push('%'),
            Some(o) => {
                out.push('%');
                out.push(o);
            }
            None => out.push('%'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-11 16:30:05 UTC, sexta-feira.
    const T: u64 = 1_797_006_605;

    fn run(args: &[&str], offset: &str, lang: &str) -> (String, u8) {
        fn wall() -> u64 {
            T
        }
        // Preferências por variável de teste: duas funções fixas bastam (sem estado global).
        fn set_br(k: &str) -> String {
            match k {
                "utc-offset" => "-180".into(),
                "language" => "pt-BR".into(),
                _ => String::new(),
            }
        }
        fn set_in_en(k: &str) -> String {
            match k {
                "utc-offset" => "330".into(),
                "language" => "en".into(),
                _ => String::new(),
            }
        }
        let _ = (offset, lang);
        let setting: fn(&str) -> String = if lang == "en" { set_in_en } else { set_br };
        let mut a: Vec<String> = vec!["date".into()];
        a.extend(args.iter().map(|s| s.to_string()));
        let mut out = Vec::new();
        let mut stdin = || None;
        let mut rf = |_: &str| Err("sem arquivos".to_string());
        let mut sink = |fd: u8, b: &[u8]| {
            if fd == 1 {
                out.extend_from_slice(b);
            }
        };
        let mut io = Io::new(a, vec![], &mut stdin, &mut rf, &mut sink).with_clock(wall, setting);
        let code = crate::run(&mut io);
        drop(io);
        (String::from_utf8(out).unwrap(), code)
    }

    #[test]
    fn default_follows_zone_and_language() {
        assert_eq!(run(&[], "", "pt").0, "sex 11 dez 2026 13:30:05 -0300\n");
        assert_eq!(run(&[], "", "en").0, "Fri 11 Dec 2026 22:00:05 +0530\n");
    }

    #[test]
    fn utc_and_formats() {
        assert_eq!(run(&["-u"], "", "pt").0, "sex 11 dez 2026 16:30:05 +0000\n");
        assert_eq!(run(&["-u", "+%F %T %Z"], "", "pt").0, "2026-12-11 16:30:05 UTC\n");
        assert_eq!(run(&["+%s"], "", "pt").0, "1797006605\n");
        assert_eq!(run(&["+%A, %e de %B de %Y"], "", "pt").0, "sexta-feira, 11 de dezembro de 2026\n");
        assert_eq!(run(&["+%I:%M %p|%%|%q"], "", "pt").0, "01:30 PM|%|%q\n");
    }

    #[test]
    fn bad_args_fail() {
        assert_eq!(run(&["x"], "", "pt").1, 2);
    }
}
