//! `cksum [arquivo...]` — CRC-32 POSIX (polinômio 0x04C11DB7) e tamanho em bytes.

use crate::Io;

const fn table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = (i as u32) << 24;
        let mut k = 0;
        while k < 8 {
            c = if c & 0x8000_0000 != 0 { (c << 1) ^ 0x04C1_1DB7 } else { c << 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

static TABLE: [u32; 256] = table();

/// CRC do `cksum` (inclui o tamanho no cálculo e complementa o resultado).
pub fn crc(data: &[u8]) -> u32 {
    let mut c = 0u32;
    let mut feed = |b: u8| c = (c << 8) ^ TABLE[((c >> 24) as u8 ^ b) as usize];
    for &b in data {
        feed(b);
    }
    let mut n = data.len() as u64;
    while n != 0 {
        feed(n as u8);
        n >>= 8;
    }
    !c
}

pub fn main(io: &mut Io) -> u8 {
    let files = if io.args.len() > 1 { io.rest() } else { vec!["-".to_string()] };
    let named = io.args.len() > 1;
    let mut code = 0;
    for f in &files {
        let Some(d) = io.input_or_fail(f) else {
            code = 1;
            continue;
        };
        let name = if named { format!(" {f}") } else { String::new() };
        io.puts(&format!("{} {}{name}\n", crc(&d), d.len()));
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;

    #[test]
    fn valores_conhecidos() {
        assert_eq!(crc(b""), 4294967295);
        assert_eq!(crc(b"123456789"), 930766865);
        assert_eq!(run1("cksum", &[], "123456789"), "930766865 9\n");
        let o = run_with("cksum", &["a"], "", &[("a", "123456789")]);
        assert_eq!(o.out, "930766865 9 a\n");
    }
}
