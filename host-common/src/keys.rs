//! Usos HID (página de teclado) → caracteres, layout US. Usado pelo terminal
//! do Core para montar linhas a partir das teclas.

/// Shift esquerdo/direito.
pub const LEFT_SHIFT: u32 = 0xE1;
pub const RIGHT_SHIFT: u32 = 0xE5;
pub const ENTER: u32 = 0x28;
pub const BACKSPACE: u32 = 0x2A;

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
        0x2B => Some('\t'),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout() {
        assert_eq!(to_char(0x04, false), Some('a'));
        assert_eq!(to_char(0x04, true), Some('A'));
        assert_eq!(to_char(0x1E, true), Some('!'));
        assert_eq!(to_char(0x37, false), Some('.'));
        assert_eq!(to_char(0x28, false), None);
    }
}
