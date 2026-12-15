//! `sora:app/settings`: preferências do usuário (tema, layout do teclado, fuso e relógio de 24 h).
//!
//! A interface é por chave/valor em texto (`get`/`set`), para novas preferências não mudarem a ABI.
//! O valor guardado é o mesmo nas duas edições; o que muda é onde cada uma **aplica** (o Core
//! repinta o compositor e troca a tradução de teclas; a Linux Edition só guarda, e os apps leem).
//!
//! Chaves e valores:
//! - `theme`: `dark` | `light`
//! - `layout`: `us` | `br-abnt2`
//! - `utc-offset`: minutos a leste de UTC, de `-720` a `840`, múltiplo de 15 (Brasília: `-180`)
//! - `clock-24h`: `true` | `false`
//! - `language`: `pt-BR` | `en` (nomes de dias e meses; ver [`crate::i18n`])
//!
//! Persistência: texto `chave=valor`, uma por linha ([`Prefs::to_text`] / [`Prefs::from_text`]).

use alloc::format;
use alloc::string::{String, ToString};

/// Chaves conhecidas, na ordem em que são gravadas.
pub const KEYS: [&str; 5] = ["theme", "layout", "utc-offset", "clock-24h", "language"];

/// Layout físico do teclado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    #[default]
    Us,
    /// Português do Brasil, ABNT2.
    BrAbnt2,
}

impl Layout {
    pub fn code(self) -> &'static str {
        match self {
            Layout::Us => "us",
            Layout::BrAbnt2 => "br-abnt2",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "us" => Some(Layout::Us),
            "br-abnt2" => Some(Layout::BrAbnt2),
            _ => None,
        }
    }
}

/// Idioma da interface (I3). Hoje só afeta o que passa por [`crate::i18n`]: nomes de dias e meses,
/// a linha de data do relógio e o comando `date`; o resto dos textos continua em português.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    #[default]
    PtBr,
    En,
}

impl Language {
    pub fn code(self) -> &'static str {
        match self {
            Language::PtBr => "pt-BR",
            Language::En => "en",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pt-BR" | "pt-br" | "pt" => Some(Language::PtBr),
            "en" | "en-US" | "en-us" => Some(Language::En),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prefs {
    pub dark: bool,
    pub layout: Layout,
    /// Minutos a leste de UTC.
    pub utc_offset_min: i32,
    pub clock_24h: bool,
    pub language: Language,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { dark: true, layout: Layout::Us, utc_offset_min: 0, clock_24h: true, language: Language::PtBr }
    }
}

impl Prefs {
    /// Valor de `key` como texto (`None` se a chave não existe).
    pub fn get(&self, key: &str) -> Option<String> {
        Some(match key {
            "theme" => (if self.dark { "dark" } else { "light" }).to_string(),
            "layout" => self.layout.code().to_string(),
            "utc-offset" => format!("{}", self.utc_offset_min),
            "clock-24h" => (if self.clock_24h { "true" } else { "false" }).to_string(),
            "language" => self.language.code().to_string(),
            _ => return None,
        })
    }

    /// Altera `key`. Valor inválido ou chave desconhecida não muda nada.
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        match key {
            "theme" => match value {
                "dark" => self.dark = true,
                "light" => self.dark = false,
                _ => return Err(format!("tema inválido: {value} (use dark ou light)")),
            },
            "layout" => {
                self.layout = Layout::parse(value).ok_or_else(|| format!("layout desconhecido: {value} (us, br-abnt2)"))?;
            }
            "utc-offset" => {
                let m: i32 = value.parse().map_err(|_| format!("fuso inválido: {value}"))?;
                if !(-720..=840).contains(&m) || m % 15 != 0 {
                    return Err(format!("fuso fora do intervalo: {m} (−720 a 840, múltiplo de 15)"));
                }
                self.utc_offset_min = m;
            }
            "clock-24h" => match value {
                "true" => self.clock_24h = true,
                "false" => self.clock_24h = false,
                _ => return Err(format!("valor inválido: {value} (true ou false)")),
            },
            "language" => {
                self.language =
                    Language::parse(value).ok_or_else(|| format!("idioma desconhecido: {value} (pt-BR, en)"))?;
            }
            _ => return Err(format!("preferência desconhecida: {key}")),
        }
        Ok(())
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for k in KEYS {
            out.push_str(k);
            out.push('=');
            out.push_str(&self.get(k).unwrap_or_default());
            out.push('\n');
        }
        out
    }

    /// Lê o texto salvo; linhas inválidas ou desconhecidas são ignoradas (o resto vale).
    pub fn from_text(text: &str) -> Self {
        let mut p = Self::default();
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=') {
                let _ = p.set(k.trim(), v.trim());
            }
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_set_roundtrip() {
        let mut p = Prefs::default();
        assert_eq!(p.get("theme").as_deref(), Some("dark"));
        p.set("theme", "light").unwrap();
        p.set("layout", "br-abnt2").unwrap();
        p.set("utc-offset", "-180").unwrap();
        p.set("clock-24h", "false").unwrap();
        p.set("language", "en").unwrap();
        assert_eq!(
            p,
            Prefs { dark: false, layout: Layout::BrAbnt2, utc_offset_min: -180, clock_24h: false, language: Language::En }
        );
        for k in KEYS {
            let v = p.get(k).unwrap();
            let mut q = Prefs::default();
            q.set(k, &v).unwrap();
            assert_eq!(q.get(k), Some(v));
        }
        assert_eq!(p.get("nada"), None);
    }

    #[test]
    fn rejects_bad_values_without_changing() {
        let mut p = Prefs::default();
        let before = p;
        for (k, v) in [
            ("theme", "azul"),
            ("layout", "fr"),
            ("utc-offset", "abc"),
            ("utc-offset", "-181"),
            ("utc-offset", "900"),
            ("utc-offset", "-780"),
            ("clock-24h", "sim"),
            ("language", "fr"),
            ("zoom", "2"),
        ] {
            assert!(p.set(k, v).is_err(), "{k}={v}");
            assert_eq!(p, before, "{k}={v}");
        }
        p.set("utc-offset", "345").unwrap(); // Nepal +5:45
        p.set("utc-offset", "-720").unwrap();
        p.set("utc-offset", "840").unwrap();
    }

    #[test]
    fn text_roundtrip_and_tolerance() {
        let p = Prefs { dark: false, layout: Layout::BrAbnt2, utc_offset_min: 330, clock_24h: false, language: Language::En };
        assert_eq!(Prefs::from_text(&p.to_text()), p);
        // Lixo, chave desconhecida e valor inválido não derrubam o resto.
        let t = "lixo sem igual\nzoom=3\ntheme=light\nutc-offset=xx\nlayout = br-abnt2 \n";
        let q = Prefs::from_text(t);
        assert!(!q.dark && q.layout == Layout::BrAbnt2 && q.utc_offset_min == 0);
        assert_eq!(Prefs::from_text(""), Prefs::default());
    }
}
