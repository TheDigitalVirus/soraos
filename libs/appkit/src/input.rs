//! Entrada dos apps: eventos já traduzidos (modificadores e caractere) a partir dos eventos
//! crus da ABI (códigos de uso HID, sem texto).

use sora_host_common::keys::{Composer, Produced, altgr_char, produce};
pub use sora_host_common::settings::Layout;

/// Evento de entrada de um app de janela.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    /// Tecla apertada. `ch` é o caractere digitado (já com shift), se a tecla produz um.
    Key { code: u32, ch: Option<char>, shift: bool, ctrl: bool, alt: bool },
    PointerMove { x: i32, y: i32 },
    /// `button`: 1 esquerdo, 2 direito, 3 meio.
    PointerDown { x: i32, y: i32, button: u32 },
    PointerUp { x: i32, y: i32, button: u32 },
    /// Rolagem da roda, em pixels (positivo = para o fim do conteúdo).
    Scroll { dx: i32, dy: i32 },
    /// O usuário pediu para fechar a janela.
    Close,
}

/// Códigos HID usados pelos apps.
pub mod hid {
    pub const ENTER: u32 = 0x28;
    pub const ESC: u32 = 0x29;
    pub const BACKSPACE: u32 = 0x2A;
    pub const TAB: u32 = 0x2B;
    pub const SPACE: u32 = 0x2C;
    pub const F2: u32 = 0x3B;
    pub const F5: u32 = 0x3E;
    pub const HOME: u32 = 0x4A;
    pub const PAGE_UP: u32 = 0x4B;
    pub const DELETE: u32 = 0x4C;
    pub const END: u32 = 0x4D;
    pub const PAGE_DOWN: u32 = 0x4E;
    pub const RIGHT: u32 = 0x4F;
    pub const LEFT: u32 = 0x50;
    pub const DOWN: u32 = 0x51;
    pub const UP: u32 = 0x52;
    pub const KEYPAD_ENTER: u32 = 0x58;
    pub const F3: u32 = 0x3C;
    pub const MINUS: u32 = 0x2D;
    pub const EQUAL: u32 = 0x2E;
    pub const K0: u32 = 0x27;
    pub const A: u32 = 0x04;
    pub const F: u32 = 0x09;
    pub const G: u32 = 0x0A;
    pub const H: u32 = 0x0B;
    pub const L: u32 = 0x0F;
    pub const O: u32 = 0x12;
    pub const Q: u32 = 0x14;
    pub const Y: u32 = 0x1C;
    pub const Z: u32 = 0x1D;
    pub const C: u32 = 0x06;
    pub const D: u32 = 0x07;
    pub const U: u32 = 0x18;
    pub const N: u32 = 0x11;
    pub const S: u32 = 0x16;
    pub const V: u32 = 0x19;
    pub const X: u32 = 0x1B;
}

/// Estado dos modificadores, do layout e das teclas mortas; transforma `(tipo, código)` da ABI em
/// [`Input`].
#[derive(Default)]
pub struct InputState {
    shift: bool,
    ctrl: bool,
    alt: bool,
    /// Alt direito como AltGr (só no ABNT2; no US ele é um Alt comum).
    altgr: bool,
    layout: Layout,
    composer: Composer,
}

impl InputState {
    pub fn set_layout(&mut self, layout: Layout) {
        if layout != self.layout {
            self.layout = layout;
            self.altgr = false;
            self.composer.reset();
        }
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    /// Tecla (HID) apertada (`down`) ou solta. Devolve nada para soltar tecla e para os próprios
    /// modificadores; uma tecla morta devolve a tecla sem caractere; acento que não combinou com a
    /// letra devolve duas teclas (o acento e a letra).
    pub fn key(&mut self, code: u32, down: bool) -> Vec<Input> {
        match code {
            0xE1 | 0xE5 => self.shift = down,
            0xE0 | 0xE4 => self.ctrl = down,
            0xE6 if self.layout == Layout::BrAbnt2 => self.altgr = down,
            0xE2 | 0xE6 => self.alt = down,
            _ if down => {
                let mk = |ch| Input::Key { code, ch, shift: self.shift, ctrl: self.ctrl, alt: self.alt };
                if self.ctrl || self.alt {
                    self.composer.reset();
                    return vec![mk(char_for(code, self.shift, Layout::Us))];
                }
                // AltGr (ABNT2): o caractere da camada, sem tecla morta pendente.
                if self.altgr
                    && let Some(c) = altgr_char(code, self.layout)
                {
                    self.composer.reset();
                    return vec![mk(Some(c))];
                }
                // Teclado numérico: sempre os mesmos caracteres.
                if let Some(c) = keypad_char(code) {
                    return vec![mk(Some(c))];
                }
                return match produce(code, self.shift, self.layout) {
                    Some(p) => {
                        let [a, b] = self.composer.feed(p);
                        match (a, b) {
                            (None, None) => vec![mk(None)],
                            (a, None) => vec![mk(a)],
                            (a, b) => vec![mk(a), mk(b)],
                        }
                    }
                    None => {
                        self.composer.reset();
                        vec![mk(None)]
                    }
                };
            }
            _ => {}
        }
        Vec::new()
    }
}

fn keypad_char(code: u32) -> Option<char> {
    Some(match code {
        0x54 => '/',
        0x55 => '*',
        0x56 => '-',
        0x57 => '+',
        0x59..=0x61 => (b'1' + (code - 0x59) as u8) as char,
        0x62 => '0',
        0x63 => '.',
        _ => return None,
    })
}

/// Caractere de uma tecla HID (sem teclas mortas), com ou sem shift.
pub fn char_for(code: u32, shift: bool, layout: Layout) -> Option<char> {
    keypad_char(code).or_else(|| match produce(code, shift, layout) {
        Some(Produced::Char(c)) => Some(c),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(st: &mut InputState, codes: &[u32]) -> String {
        codes.iter().flat_map(|c| st.key(*c, true)).filter_map(|i| if let Input::Key { ch, .. } = i { ch } else { None }).collect()
    }

    #[test]
    fn us_and_shift_and_keypad() {
        let mut st = InputState::default();
        assert_eq!(chars(&mut st, &[0x04, 0x1E, 0x33]), "a1;");
        st.key(0xE1, true);
        assert_eq!(chars(&mut st, &[0x04, 0x1E]), "A!");
        st.key(0xE1, false);
        assert_eq!(chars(&mut st, &[0x59, 0x62, 0x57]), "10+");
        // Soltar tecla e modificadores não geram eventos.
        assert!(st.key(0x04, false).is_empty() && st.key(0xE1, true).is_empty());
    }

    #[test]
    fn abnt2_altgr_layer() {
        let mut st = InputState::default();
        st.set_layout(Layout::BrAbnt2);
        // AltGr (0xE6) segurado: 1 vira ¹, Q vira `/`; ao soltar, volta ao normal.
        st.key(0xE6, true);
        assert_eq!(chars(&mut st, &[0x1E, 0x14, 0x30]), "¹/ª");
        st.key(0xE6, false);
        assert_eq!(chars(&mut st, &[0x1E, 0x14]), "1q");
        // No US o Alt direito é só um Alt (sem caractere de camada).
        let mut us = InputState::default();
        us.key(0xE6, true);
        let keys = us.key(0x1E, true);
        assert!(matches!(keys[0], Input::Key { alt: true, .. }));
    }

    #[test]
    fn abnt2_dead_keys_and_ctrl() {
        let mut st = InputState::default();
        st.set_layout(Layout::BrAbnt2);
        assert_eq!(chars(&mut st, &[0x33]), "ç");
        // `~` + a = ã; `´` + espaço = ´; acento sem par vira acento + letra.
        assert_eq!(chars(&mut st, &[0x34, 0x04]), "ã");
        assert_eq!(chars(&mut st, &[0x2F, 0x2C]), "´");
        assert_eq!(chars(&mut st, &[0x2F, 0x05]), "´b");
        // Tecla morta vira evento sem caractere (os atalhos ainda veem a tecla).
        let ev = st.key(0x34, true);
        assert!(matches!(ev[..], [Input::Key { ch: None, code: 0x34, .. }]));
        st.key(0x04, true);
        // Ctrl usa letras US e não deixa acento pendente.
        st.key(0xE0, true);
        let ev = st.key(0x16, true);
        assert!(matches!(ev[..], [Input::Key { ch: Some('s'), ctrl: true, .. }]));
    }
}
