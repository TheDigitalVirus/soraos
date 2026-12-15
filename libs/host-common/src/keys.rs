//! Teclas: usos HID (página de teclado) → caracteres (layout US) e o tipo
//! [`Key`] de `term.read-key` (A2c), com roteiros de teclas para testes.

use alloc::vec::Vec;

/// Shift esquerdo/direito.
pub const LEFT_SHIFT: u32 = 0xE1;
pub const RIGHT_SHIFT: u32 = 0xE5;
pub const LEFT_CTRL: u32 = 0xE0;
pub const RIGHT_CTRL: u32 = 0xE4;
pub const ENTER: u32 = 0x28;
pub const ESCAPE: u32 = 0x29;
pub const BACKSPACE: u32 = 0x2A;
pub const TAB: u32 = 0x2B;
pub const HOME: u32 = 0x4A;
pub const PAGE_UP: u32 = 0x4B;
pub const DELETE: u32 = 0x4C;
pub const END: u32 = 0x4D;
pub const PAGE_DOWN: u32 = 0x4E;
pub const RIGHT: u32 = 0x4F;
pub const LEFT: u32 = 0x50;
pub const DOWN: u32 = 0x51;
pub const UP: u32 = 0x52;

/// `key-code` da ABI (mesma ordem do WIT).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum KeyCode {
    Char = 0,
    Enter,
    Backspace,
    Delete,
    Tab,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
}

impl KeyCode {
    const ALL: [KeyCode; 14] = [
        KeyCode::Char,
        KeyCode::Enter,
        KeyCode::Backspace,
        KeyCode::Delete,
        KeyCode::Tab,
        KeyCode::Escape,
        KeyCode::Up,
        KeyCode::Down,
        KeyCode::Left,
        KeyCode::Right,
        KeyCode::Home,
        KeyCode::End,
        KeyCode::PageUp,
        KeyCode::PageDown,
    ];

    pub fn from_u8(v: u8) -> Option<Self> {
        Self::ALL.get(v as usize).copied()
    }

    /// Nome usado nos roteiros (`<enter>`, `<page-up>`...).
    pub fn name(self) -> &'static str {
        match self {
            KeyCode::Char => "char",
            KeyCode::Enter => "enter",
            KeyCode::Backspace => "backspace",
            KeyCode::Delete => "delete",
            KeyCode::Tab => "tab",
            KeyCode::Escape => "esc",
            KeyCode::Up => "up",
            KeyCode::Down => "down",
            KeyCode::Left => "left",
            KeyCode::Right => "right",
            KeyCode::Home => "home",
            KeyCode::End => "end",
            KeyCode::PageUp => "page-up",
            KeyCode::PageDown => "page-down",
        }
    }
}

/// Tecla de `term.read-key`. `ch` só vale para `KeyCode::Char` (senão `'\0'`);
/// com Ctrl, `ch` é a letra minúscula (Ctrl+S = `{Char, 's', ctrl}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub code: KeyCode,
    pub ch: char,
    pub ctrl: bool,
}

impl Key {
    pub fn special(code: KeyCode) -> Self {
        Key {
            code,
            ch: '\0',
            ctrl: false,
        }
    }

    pub fn char(ch: char) -> Self {
        Key {
            code: KeyCode::Char,
            ch,
            ctrl: false,
        }
    }

    pub fn ctrl(ch: char) -> Self {
        Key {
            code: KeyCode::Char,
            ch,
            ctrl: true,
        }
    }
}

/// Roteiro de teclas para testes: texto literal com `<enter>`, `<up>`,
/// `<ctrl-s>`, `<lt>` (para `<`)... `None` se tiver nome desconhecido.
pub fn parse_script(s: &str) -> Option<Vec<Key>> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        if c == '<' {
            let end = rest.find('>')?;
            let name = &rest[1..end];
            rest = &rest[end + 1..];
            let key = if let Some(l) = name.strip_prefix("ctrl-") {
                let mut it = l.chars();
                match (it.next(), it.next()) {
                    (Some(c), None) if c.is_ascii_lowercase() => Key::ctrl(c),
                    _ => return None,
                }
            } else if name == "lt" {
                Key::char('<')
            } else {
                Key::special(*KeyCode::ALL[1..].iter().find(|k| k.name() == name)?)
            };
            out.push(key);
        } else {
            out.push(Key::char(c));
            rest = &rest[c.len_utf8()..];
        }
    }
    Some(out)
}

/// Tecla do teclado do Core (uso HID + modificadores) → [`Key`].
pub fn from_hid(hid: u32, shift: bool, ctrl: bool) -> Option<Key> {
    let special = match hid {
        ENTER => Some(KeyCode::Enter),
        ESCAPE => Some(KeyCode::Escape),
        BACKSPACE => Some(KeyCode::Backspace),
        TAB => Some(KeyCode::Tab),
        HOME => Some(KeyCode::Home),
        PAGE_UP => Some(KeyCode::PageUp),
        DELETE => Some(KeyCode::Delete),
        END => Some(KeyCode::End),
        PAGE_DOWN => Some(KeyCode::PageDown),
        RIGHT => Some(KeyCode::Right),
        LEFT => Some(KeyCode::Left),
        DOWN => Some(KeyCode::Down),
        UP => Some(KeyCode::Up),
        _ => None,
    };
    if let Some(code) = special {
        return Some(Key {
            code,
            ch: '\0',
            ctrl,
        });
    }
    if ctrl {
        return to_char(hid, false)
            .filter(char::is_ascii_lowercase)
            .map(Key::ctrl);
    }
    to_char(hid, shift).map(Key::char)
}

/// Caractere de uma tecla (`None` para teclas sem caractere).
pub fn to_char(hid: u32, shift: bool) -> Option<char> {
    let pick = |a: char, b: char| Some(if shift { b } else { a });
    match hid {
        0x04..=0x1D => {
            let c = (b'a' + (hid - 0x04) as u8) as char;
            Some(if shift { c.to_ascii_uppercase() } else { c })
        }
        0x1E..=0x26 => {
            const SHIFTED: &[u8; 9] = b"!@#$%^&*(";
            let i = (hid - 0x1E) as usize;
            pick((b'1' + i as u8) as char, SHIFTED[i] as char)
        }
        0x27 => pick('0', ')'),
        0x2C => Some(' '),
        0x2D => pick('-', '_'),
        0x2E => pick('=', '+'),
        0x2F => pick('[', '{'),
        0x30 => pick(']', '}'),
        0x31 => pick('\\', '|'),
        0x33 => pick(';', ':'),
        0x34 => pick('\'', '"'),
        0x35 => pick('`', '~'),
        0x36 => pick(',', '<'),
        0x37 => pick('.', '>'),
        0x38 => pick('/', '?'),
        _ => None,
    }
}

// --- Layouts (US e ABNT2) e teclas mortas ----------------------------------------------------

pub use crate::settings::Layout;

/// O que uma tecla produz num layout: um caractere ou uma tecla morta (acento à espera da letra).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Produced {
    Char(char),
    /// Acento (´ ` ~ ^ ¨): combina com a próxima letra.
    Dead(char),
}

/// O que a tecla `hid` produz em `layout` (só caracteres; teclas de controle dão `None`).
///
/// ABNT2: aspas simples/duplas na tecla do `` ` ``, `´`/`` ` `` e `~`/`^` mortos, `ç`, `[ ]` e
/// `\ |` deslocados em relação ao US, `; :` e `/ ?` nas teclas do ABNT2. (AltGr não é tratado:
/// a ABI de entrada só informa Shift e Ctrl.)
pub fn produce(hid: u32, shift: bool, layout: Layout) -> Option<Produced> {
    use Produced::{Char, Dead};
    if layout == Layout::Us {
        return to_char(hid, shift).map(Char);
    }
    let pick = |a: Produced, b: Produced| Some(if shift { b } else { a });
    match hid {
        0x23 if shift => Some(Dead('¨')), // Shift+6
        0x35 => pick(Char('\''), Char('"')),
        0x2F => pick(Dead('´'), Dead('`')),
        0x30 => pick(Char('['), Char('{')),
        0x31 | 0x32 => pick(Char(']'), Char('}')),
        0x33 => pick(Char('ç'), Char('Ç')),
        0x34 => pick(Dead('~'), Dead('^')),
        0x38 => pick(Char(';'), Char(':')),
        0x64 => pick(Char('\\'), Char('|')),
        0x87 => pick(Char('/'), Char('?')),
        _ => to_char(hid, shift).map(Char),
    }
}

/// Camada AltGr (Alt direito) do ABNT2: subconjunto da `br` do xkb. `1`–`6` dão `¹ ² ³ £ ¢ ¬`;
/// `Q`/`W` dão `/` e `?`; `E` dá `€`; a tecla extra `/ ?` dá `°`; `=` dá `§`; as teclas `[` e `]`
/// dão `ª` e `º`. Outras teclas não mudam. No layout US o AltGr não faz nada.
pub fn altgr_char(hid: u32, layout: Layout) -> Option<char> {
    if layout != Layout::BrAbnt2 {
        return None;
    }
    Some(match hid {
        0x1E => '¹',
        0x1F => '²',
        0x20 => '³',
        0x21 => '£',
        0x22 => '¢',
        0x23 => '¬',
        0x14 => '/',
        0x1A => '?',
        0x08 => '€',
        0x87 => '°',
        0x2E => '§',
        0x30 => 'ª',
        0x31 | 0x32 => 'º',
        _ => return None,
    })
}

/// Combina teclas mortas com a letra seguinte (`´` + `a` = `á`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Composer {
    dead: Option<char>,
}

/// Acento + letra → letra acentuada.
fn compose(accent: char, base: char) -> Option<char> {
    let table: &[(char, &str, &str)] = match accent {
        '´' => &[('a', "a", "á"), ('e', "e", "é"), ('i', "i", "í"), ('o', "o", "ó"), ('u', "u", "ú"), ('c', "c", "ç"), ('y', "y", "ý")],
        '`' => &[('a', "a", "à"), ('e', "e", "è"), ('i', "i", "ì"), ('o', "o", "ò"), ('u', "u", "ù")],
        '~' => &[('a', "a", "ã"), ('o', "o", "õ"), ('n', "n", "ñ")],
        '^' => &[('a', "a", "â"), ('e', "e", "ê"), ('i', "i", "î"), ('o', "o", "ô"), ('u', "u", "û")],
        '¨' => &[('a', "a", "ä"), ('e', "e", "ë"), ('i', "i", "ï"), ('o', "o", "ö"), ('u', "u", "ü"), ('y', "y", "ÿ")],
        _ => return None,
    };
    let lower = base.to_lowercase().next()?;
    let (_, _, out) = table.iter().find(|(b, _, _)| *b == lower)?;
    let c = out.chars().next()?;
    Some(if base.is_uppercase() { c.to_uppercase().next().unwrap_or(c) } else { c })
}

impl Composer {
    pub const fn new() -> Self {
        Self { dead: None }
    }

    /// Esquece uma tecla morta pendente (tecla de controle no meio).
    pub fn reset(&mut self) {
        self.dead = None;
    }

    /// Tira a tecla morta pendente (o acento sozinho), se houver.
    pub fn take_dead(&mut self) -> Option<char> {
        self.dead.take()
    }

    /// Processa uma tecla produzida: devolve até dois caracteres prontos.
    pub fn feed(&mut self, p: Produced) -> [Option<char>; 2] {
        match (self.dead.take(), p) {
            (None, Produced::Char(c)) => [Some(c), None],
            (None, Produced::Dead(d)) => {
                self.dead = Some(d);
                [None, None]
            }
            // Acento duas vezes: o próprio acento, uma vez.
            (Some(d), Produced::Dead(e)) if d == e => [Some(d), None],
            (Some(d), Produced::Dead(e)) => {
                self.dead = Some(e);
                [Some(d), None]
            }
            // Acento + espaço: o acento sozinho.
            (Some(d), Produced::Char(' ')) => [Some(d), None],
            (Some(d), Produced::Char(c)) => match compose(d, c) {
                Some(x) => [Some(x), None],
                None => [Some(d), Some(c)],
            },
        }
    }
}

/// Como [`from_hid`], para qualquer layout e com teclas mortas. Devolve até duas teclas (acento
/// que não combinou + a letra).
pub fn keys_from_hid(
    hid: u32,
    shift: bool,
    ctrl: bool,
    altgr: bool,
    layout: Layout,
    composer: &mut Composer,
) -> [Option<Key>; 2] {
    if layout == Layout::Us || ctrl {
        composer.reset();
        return [from_hid(hid, shift, ctrl), None];
    }
    if altgr && let Some(c) = altgr_char(hid, layout) {
        // AltGr + tecla: o caractere da camada (um acento pendente sai sozinho antes).
        let pending = composer.take_dead();
        return [pending.map(Key::char), Some(Key::char(c))];
    }
    match produce(hid, shift, layout) {
        Some(p) => {
            let [a, b] = composer.feed(p);
            [a.map(Key::char), b.map(Key::char)]
        }
        None => {
            composer.reset();
            [from_hid(hid, shift, ctrl), None]
        }
    }
}

/// Diferença entre dois relatórios de teclado USB no *boot protocol* (8 bytes:
/// modificadores, reservado, até 6 teclas). Devolve `(apertou, código HID)`
/// na ordem: soltas primeiro, depois apertadas. Relatório de "rollover"
/// (teclas = 1) é ignorado (devolve vazio). Modificadores viram 0xE0..=0xE7.
pub fn hid_boot_diff(prev: &[u8; 8], cur: &[u8; 8]) -> Vec<(bool, u32)> {
    if cur[2..].contains(&1) {
        return Vec::new();
    }
    let keys = |r: &[u8; 8]| -> Vec<u32> {
        let mut v: Vec<u32> = (0..8)
            .filter(|b| r[0] & (1 << b) != 0)
            .map(|b| 0xE0 + b)
            .collect();
        v.extend(r[2..].iter().filter(|&&k| k >= 4).map(|&k| k as u32));
        v
    };
    let (old, new) = (keys(prev), keys(cur));
    let mut out: Vec<(bool, u32)> = old
        .iter()
        .filter(|k| !new.contains(k))
        .map(|&k| (false, k))
        .collect();
    out.extend(new.iter().filter(|k| !old.contains(k)).map(|&k| (true, k)));
    out
}

#[cfg(test)]
mod tests {
    use super::hid_boot_diff;
    use alloc::vec;

    #[test]
    fn hid_boot_reports() {
        let none = [0u8; 8];
        // Shift esquerdo + "a".
        let a = [0x02, 0, 0x04, 0, 0, 0, 0, 0];
        assert_eq!(hid_boot_diff(&none, &a), vec![(true, 0xE1), (true, 0x04)]);
        // Solta o shift, aperta "b" mantendo "a".
        let ab = [0x00, 0, 0x04, 0x05, 0, 0, 0, 0];
        assert_eq!(hid_boot_diff(&a, &ab), vec![(false, 0xE1), (true, 0x05)]);
        // Solta tudo.
        assert_eq!(
            hid_boot_diff(&ab, &none),
            vec![(false, 0x04), (false, 0x05)]
        );
        // Rollover (teclas demais): ignorado.
        let roll = [0, 0, 1, 1, 1, 1, 1, 1];
        assert!(hid_boot_diff(&ab, &roll).is_empty());
    }

    use super::*;

    #[test]
    fn layout() {
        assert_eq!(to_char(0x04, false), Some('a'));
        assert_eq!(to_char(0x04, true), Some('A'));
        assert_eq!(to_char(0x1E, true), Some('!'));
        assert_eq!(to_char(0x37, false), Some('.'));
        assert_eq!(to_char(0x28, false), None);
    }

    #[test]
    fn scripts_and_hid() {
        let k = parse_script("aB<enter><up><ctrl-s><lt>").unwrap();
        assert_eq!(
            k,
            [
                Key::char('a'),
                Key::char('B'),
                Key::special(KeyCode::Enter),
                Key::special(KeyCode::Up),
                Key::ctrl('s'),
                Key::char('<'),
            ]
        );
        assert!(parse_script("<nada>").is_none());
        assert_eq!(from_hid(0x16, false, true), Some(Key::ctrl('s')));
        assert_eq!(from_hid(UP, false, false), Some(Key::special(KeyCode::Up)));
        assert_eq!(from_hid(0x04, true, false), Some(Key::char('A')));
        assert_eq!(KeyCode::from_u8(13), Some(KeyCode::PageDown));
    }

    #[test]
    fn abnt2_layout_and_dead_keys() {
        use Layout::{BrAbnt2, Us};
        let abnt = |h, s| produce(h, s, BrAbnt2);
        assert_eq!(abnt(0x33, false), Some(Produced::Char('ç')));
        assert_eq!(abnt(0x33, true), Some(Produced::Char('Ç')));
        assert_eq!(abnt(0x38, false), Some(Produced::Char(';')));
        assert_eq!(abnt(0x35, true), Some(Produced::Char('"')));
        assert_eq!(abnt(0x2F, false), Some(Produced::Dead('´')));
        assert_eq!(abnt(0x34, true), Some(Produced::Dead('^')));
        assert_eq!(abnt(0x23, true), Some(Produced::Dead('¨')));
        assert_eq!(abnt(0x23, false), Some(Produced::Char('6')));
        assert_eq!(abnt(0x64, false), Some(Produced::Char('\\')));
        assert_eq!(abnt(0x87, true), Some(Produced::Char('?')));
        assert_eq!(abnt(0x04, true), Some(Produced::Char('A')));
        assert_eq!(produce(0x33, false, Us), Some(Produced::Char(';')));
        // Composição.
        let mut c = Composer::new();
        let typed = |c: &mut Composer, ps: &[Produced]| -> alloc::string::String {
            ps.iter().flat_map(|p| c.feed(*p)).flatten().collect()
        };
        use Produced::{Char, Dead};
        assert_eq!(typed(&mut c, &[Dead('´'), Char('a'), Dead('~'), Char('o')]), "áõ");
        assert_eq!(typed(&mut c, &[Dead('^'), Char('E')]), "Ê");
        assert_eq!(typed(&mut c, &[Dead('´'), Char('c')]), "ç");
        assert_eq!(typed(&mut c, &[Dead('~'), Char('x')]), "~x", "não combina: acento e letra");
        assert_eq!(typed(&mut c, &[Dead('´'), Char(' ')]), "´");
        assert_eq!(typed(&mut c, &[Dead('´'), Dead('´')]), "´");
        assert_eq!(typed(&mut c, &[Dead('´'), Dead('~'), Char('a')]), "´ã");
        // Via teclas: `~` (0x34) + a (0x04) em ABNT2.
        let mut c = Composer::new();
        assert_eq!(keys_from_hid(0x34, false, false, false, BrAbnt2, &mut c), [None, None]);
        assert_eq!(keys_from_hid(0x04, false, false, false, BrAbnt2, &mut c), [Some(Key::char('ã')), None]);
        // Ctrl ignora o layout (Ctrl+S continua Ctrl+S) e US não muda.
        assert_eq!(keys_from_hid(0x16, false, true, false, BrAbnt2, &mut c), [Some(Key::ctrl('s')), None]);
        assert_eq!(keys_from_hid(0x33, false, false, false, Us, &mut c), [Some(Key::char(';')), None]);
    }

    #[test]
    fn abnt2_altgr_layer() {
        use Layout::{BrAbnt2, Us};
        let mut c = Composer::new();
        let altgr = |h, c: &mut Composer| keys_from_hid(h, false, false, true, BrAbnt2, c);
        assert_eq!(altgr(0x1E, &mut c), [None, Some(Key::char('¹'))]);
        assert_eq!(altgr(0x14, &mut c), [None, Some(Key::char('/'))]);
        assert_eq!(altgr(0x1A, &mut c), [None, Some(Key::char('?'))]);
        assert_eq!(altgr(0x08, &mut c), [None, Some(Key::char('€'))]);
        assert_eq!(altgr(0x87, &mut c), [None, Some(Key::char('°'))]);
        assert_eq!(altgr(0x30, &mut c), [None, Some(Key::char('ª'))]);
        assert_eq!(altgr(0x32, &mut c), [None, Some(Key::char('º'))]);
        // Tecla sem camada AltGr: comporta-se como sem AltGr.
        assert_eq!(altgr(0x04, &mut c), [Some(Key::char('a')), None]);
        // Acento pendente sai sozinho antes do caractere do AltGr.
        assert_eq!(keys_from_hid(0x34, false, false, false, BrAbnt2, &mut c), [None, None]);
        assert_eq!(altgr(0x1F, &mut c), [Some(Key::char('~')), Some(Key::char('²'))]);
        // No layout US o AltGr não muda nada; com Ctrl vale o Ctrl.
        assert_eq!(keys_from_hid(0x1E, false, false, true, Us, &mut c), [Some(Key::char('1')), None]);
        assert_eq!(keys_from_hid(0x16, false, true, true, BrAbnt2, &mut c), [Some(Key::ctrl('s')), None]);
        assert_eq!(altgr_char(0x1E, Us), None);
    }
}
