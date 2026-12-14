//! Inflate/deflate (RFC 1951), gzip (RFC 1952) e CRC-32, `no_std` + `alloc`.
//!
//! - [`inflate`]: descompressão completa (blocos stored, Huffman fixo e dinâmico), com **limite de
//!   saída** para não estourar a memória com "bombas" de compressão.
//! - [`deflate`]: compressão LZ77 (cadeias de hash) com Huffman fixo; cai para blocos stored se não
//!   ajudar. Sempre produz um fluxo válido que qualquer `inflate` lê.
//! - [`gzip_compress`] / [`gzip_decompress`]: contêiner gzip (vários membros, campos opcionais).
//! - [`crc32`] / [`Crc32`]: o CRC usado por gzip, zip e GPT.

#![no_std]

extern crate alloc;

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// Erro de formato ou de limite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub &'static str);

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.0)
    }
}

type Result<T> = core::result::Result<T, Error>;

// ---------------------------------------------------------------- CRC-32

const fn crc_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

static CRC_TABLE: [u32; 256] = crc_table();

/// CRC-32 incremental (polinômio 0xEDB88320).
#[derive(Clone, Copy)]
pub struct Crc32(u32);

impl Default for Crc32 {
    fn default() -> Self {
        Self::new()
    }
}

impl Crc32 {
    pub const fn new() -> Self {
        Crc32(!0)
    }

    pub fn update(&mut self, data: &[u8]) {
        let mut c = self.0;
        for &b in data {
            c = CRC_TABLE[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
        }
        self.0 = c;
    }

    pub fn finish(&self) -> u32 {
        !self.0
    }
}

/// CRC-32 de um bloco.
pub fn crc32(data: &[u8]) -> u32 {
    let mut c = Crc32::new();
    c.update(data);
    c.finish()
}

// ---------------------------------------------------------------- inflate

const LEN_BASE: [u16; 29] =
    [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEN_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145,
    8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] =
    [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
const CL_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u64,
    n: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Bits { data, pos: 0, buf: 0, n: 0 }
    }

    fn need(&mut self, k: u32) -> Result<()> {
        while self.n < k {
            let Some(&b) = self.data.get(self.pos) else { return Err(Error("fluxo deflate truncado")) };
            self.pos += 1;
            self.buf |= (b as u64) << self.n;
            self.n += 8;
        }
        Ok(())
    }

    fn bits(&mut self, k: u32) -> Result<u32> {
        if k == 0 {
            return Ok(0);
        }
        self.need(k)?;
        let v = (self.buf & ((1u64 << k) - 1)) as u32;
        self.buf >>= k;
        self.n -= k;
        Ok(v)
    }

    /// Descarta os bits até o próximo byte.
    fn align(&mut self) {
        let drop = self.n % 8;
        self.buf >>= drop;
        self.n -= drop;
    }

    /// Bytes ainda não consumidos (depois de `align`), devolvendo o que sobrou no buffer de bits.
    fn rest_pos(&self) -> usize {
        self.pos - (self.n / 8) as usize
    }
}

/// Tabela de Huffman canônica para decodificação por contagem.
struct Huff {
    count: [u16; 16],
    symbol: Vec<u16>,
}

impl Huff {
    fn new(lengths: &[u8]) -> Result<Huff> {
        let mut count = [0u16; 16];
        for &l in lengths {
            count[l as usize] += 1;
        }
        count[0] = 0;
        // conjunto de códigos não pode estar sobrescrito (incompleto é aceito: um só código)
        let mut left: i32 = 1;
        for len in 1..16 {
            left <<= 1;
            left -= count[len] as i32;
            if left < 0 {
                return Err(Error("códigos de Huffman sobrescritos"));
            }
        }
        let mut offs = [0u16; 16];
        for len in 1..15 {
            offs[len + 1] = offs[len] + count[len];
        }
        let mut symbol = vec![0u16; lengths.len()];
        for (sym, &l) in lengths.iter().enumerate() {
            if l != 0 {
                symbol[offs[l as usize] as usize] = sym as u16;
                offs[l as usize] += 1;
            }
        }
        Ok(Huff { count, symbol })
    }

    fn decode(&self, b: &mut Bits) -> Result<u16> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= b.bits(1)? as i32;
            let c = self.count[len] as i32;
            if code - c < first {
                return Ok(self.symbol[(index + (code - first)) as usize]);
            }
            index += c;
            first += c;
            first <<= 1;
            code <<= 1;
        }
        Err(Error("código de Huffman inválido"))
    }
}

fn fixed_tables() -> (Huff, Huff) {
    let mut l = [0u8; 288];
    for (i, x) in l.iter_mut().enumerate() {
        *x = match i {
            0..=143 => 8,
            144..=255 => 9,
            256..=279 => 7,
            _ => 8,
        };
    }
    (Huff::new(&l).unwrap(), Huff::new(&[5u8; 30]).unwrap())
}

fn inflate_codes(b: &mut Bits, out: &mut Vec<u8>, lit: &Huff, dist: &Huff, limit: usize) -> Result<()> {
    loop {
        let sym = lit.decode(b)? as usize;
        match sym {
            0..=255 => {
                if out.len() >= limit {
                    return Err(Error("saída maior que o limite"));
                }
                out.push(sym as u8);
            }
            256 => return Ok(()),
            257..=285 => {
                let i = sym - 257;
                let len = LEN_BASE[i] as usize + b.bits(LEN_EXTRA[i] as u32)? as usize;
                let ds = dist.decode(b)? as usize;
                if ds >= 30 {
                    return Err(Error("distância inválida"));
                }
                let d = DIST_BASE[ds] as usize + b.bits(DIST_EXTRA[ds] as u32)? as usize;
                if d > out.len() {
                    return Err(Error("distância além do início da saída"));
                }
                if out.len() + len > limit {
                    return Err(Error("saída maior que o limite"));
                }
                let start = out.len() - d;
                for k in 0..len {
                    let c = out[start + k];
                    out.push(c);
                }
            }
            _ => return Err(Error("símbolo de comprimento inválido")),
        }
    }
}

/// Descomprime um fluxo deflate cru. `limit` é o máximo de bytes de saída; passando disso, erro.
/// Devolve a saída e quantos bytes da entrada foram consumidos.
pub fn inflate_at(data: &[u8], limit: usize) -> Result<(Vec<u8>, usize)> {
    let mut b = Bits::new(data);
    let mut out = Vec::new();
    loop {
        let last = b.bits(1)? == 1;
        match b.bits(2)? {
            0 => {
                b.align();
                let len = b.bits(16)? as usize;
                let nlen = b.bits(16)? as usize;
                if len != (!nlen & 0xFFFF) {
                    return Err(Error("bloco stored com comprimento inconsistente"));
                }
                if out.len() + len > limit {
                    return Err(Error("saída maior que o limite"));
                }
                for _ in 0..len {
                    out.push(b.bits(8)? as u8);
                }
            }
            1 => {
                let (l, d) = fixed_tables();
                inflate_codes(&mut b, &mut out, &l, &d, limit)?;
            }
            2 => {
                let nlen = b.bits(5)? as usize + 257;
                let ndist = b.bits(5)? as usize + 1;
                let ncode = b.bits(4)? as usize + 4;
                if nlen > 286 || ndist > 30 {
                    return Err(Error("tabelas dinâmicas inválidas"));
                }
                let mut cl = [0u8; 19];
                for &o in CL_ORDER.iter().take(ncode) {
                    cl[o] = b.bits(3)? as u8;
                }
                let clh = Huff::new(&cl)?;
                let mut lengths = vec![0u8; nlen + ndist];
                let mut i = 0;
                while i < nlen + ndist {
                    let sym = clh.decode(&mut b)?;
                    if sym < 16 {
                        lengths[i] = sym as u8;
                        i += 1;
                    } else {
                        let (val, rep) = match sym {
                            16 => {
                                if i == 0 {
                                    return Err(Error("repetição sem comprimento anterior"));
                                }
                                (lengths[i - 1], 3 + b.bits(2)? as usize)
                            }
                            17 => (0, 3 + b.bits(3)? as usize),
                            _ => (0, 11 + b.bits(7)? as usize),
                        };
                        if i + rep > nlen + ndist {
                            return Err(Error("repetição passa do fim das tabelas"));
                        }
                        for _ in 0..rep {
                            lengths[i] = val;
                            i += 1;
                        }
                    }
                }
                if lengths[256] == 0 {
                    return Err(Error("sem código de fim de bloco"));
                }
                let lit = Huff::new(&lengths[..nlen])?;
                let dist = Huff::new(&lengths[nlen..])?;
                inflate_codes(&mut b, &mut out, &lit, &dist, limit)?;
            }
            _ => return Err(Error("tipo de bloco inválido")),
        }
        if last {
            break;
        }
    }
    b.align();
    Ok((out, b.rest_pos()))
}

/// Descomprime um fluxo deflate cru (ver [`inflate_at`]).
pub fn inflate(data: &[u8], limit: usize) -> Result<Vec<u8>> {
    inflate_at(data, limit).map(|(v, _)| v)
}

// ---------------------------------------------------------------- deflate

struct BitW {
    out: Vec<u8>,
    buf: u64,
    n: u32,
}

impl BitW {
    fn put(&mut self, v: u32, k: u32) {
        self.buf |= (v as u64) << self.n;
        self.n += k;
        while self.n >= 8 {
            self.out.push(self.buf as u8);
            self.buf >>= 8;
            self.n -= 8;
        }
    }

    /// Código de Huffman (bits mais significativos primeiro).
    fn code(&mut self, code: u32, len: u32) {
        let mut rev = 0;
        for i in 0..len {
            if code & (1 << i) != 0 {
                rev |= 1 << (len - 1 - i);
            }
        }
        self.put(rev, len);
    }

    fn flush(&mut self) {
        if self.n > 0 {
            self.out.push(self.buf as u8);
            self.buf = 0;
            self.n = 0;
        }
    }
}

fn put_lit(w: &mut BitW, sym: u32) {
    match sym {
        0..=143 => w.code(0x30 + sym, 8),
        144..=255 => w.code(0x190 + (sym - 144), 9),
        256..=279 => w.code(sym - 256, 7),
        _ => w.code(0xC0 + (sym - 280), 8),
    }
}

const WINDOW: usize = 32 * 1024;
const HASH_BITS: u32 = 15;
const MAX_CHAIN: usize = 64;

fn hash3(d: &[u8], i: usize) -> usize {
    let v = (d[i] as u32) | ((d[i + 1] as u32) << 8) | ((d[i + 2] as u32) << 16);
    (v.wrapping_mul(0x9E37_79B1) >> (32 - HASH_BITS)) as usize
}

/// Comprime com LZ77 + Huffman fixo (nível único). Se o resultado não for menor que o original,
/// usa blocos stored.
pub fn deflate(data: &[u8]) -> Vec<u8> {
    let mut w = BitW { out: Vec::new(), buf: 0, n: 0 };
    w.put(1, 1); // último bloco
    w.put(1, 2); // Huffman fixo
    let mut head = vec![usize::MAX; 1 << HASH_BITS];
    let mut prev = vec![usize::MAX; data.len()];
    let mut i = 0;
    while i < data.len() {
        let (mut best_len, mut best_dist) = (0usize, 0usize);
        if i + 3 <= data.len() {
            let h = hash3(data, i);
            let mut cand = head[h];
            let mut chain = 0;
            while cand != usize::MAX && chain < MAX_CHAIN && i - cand <= WINDOW {
                let max = (data.len() - i).min(258);
                let mut l = 0;
                while l < max && data[cand + l] == data[i + l] {
                    l += 1;
                }
                if l > best_len {
                    best_len = l;
                    best_dist = i - cand;
                    if l == max {
                        break;
                    }
                }
                cand = prev[cand];
                chain += 1;
            }
        }
        let step;
        if best_len >= 3 {
            let li = LEN_BASE.iter().rposition(|&b| b as usize <= best_len).unwrap();
            put_lit(&mut w, 257 + li as u32);
            w.put((best_len - LEN_BASE[li] as usize) as u32, LEN_EXTRA[li] as u32);
            let di = DIST_BASE.iter().rposition(|&b| b as usize <= best_dist).unwrap();
            w.code(di as u32, 5);
            w.put((best_dist - DIST_BASE[di] as usize) as u32, DIST_EXTRA[di] as u32);
            step = best_len;
        } else {
            put_lit(&mut w, data[i] as u32);
            step = 1;
        }
        for k in 0..step {
            let p = i + k;
            if p + 3 <= data.len() {
                let h = hash3(data, p);
                prev[p] = head[h];
                head[h] = p;
            }
        }
        i += step;
    }
    put_lit(&mut w, 256);
    w.flush();
    // stored só se for mais curto
    let stored_len = data.len() + 5 * data.len().div_ceil(65535).max(1);
    if w.out.len() <= stored_len {
        return w.out;
    }
    let mut out = Vec::with_capacity(stored_len);
    let mut chunks = data.chunks(65535).peekable();
    if data.is_empty() {
        out.extend_from_slice(&[1, 0, 0, 0xFF, 0xFF]);
    }
    while let Some(c) = chunks.next() {
        out.push(if chunks.peek().is_none() { 1 } else { 0 });
        out.extend_from_slice(&(c.len() as u16).to_le_bytes());
        out.extend_from_slice(&(!(c.len() as u16)).to_le_bytes());
        out.extend_from_slice(c);
    }
    out
}

// ---------------------------------------------------------------- gzip

/// Dados de um membro gzip.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GzipInfo {
    /// Nome original gravado no cabeçalho (`FNAME`), se houver.
    pub name: Option<String>,
    pub mtime: u32,
}

/// Cria um arquivo gzip de um membro. `name` e `mtime` vão no cabeçalho (`mtime` 0 = desconhecido).
pub fn gzip_compress(data: &[u8], name: Option<&str>, mtime: u32) -> Vec<u8> {
    let mut out = vec![0x1F, 0x8B, 8, if name.is_some() { 8 } else { 0 }];
    out.extend_from_slice(&mtime.to_le_bytes());
    out.push(0); // XFL
    out.push(255); // SO desconhecido
    if let Some(n) = name {
        out.extend_from_slice(n.as_bytes());
        out.push(0);
    }
    out.extend_from_slice(&deflate(data));
    out.extend_from_slice(&crc32(data).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

/// Lê um ou mais membros gzip concatenados e devolve os dados juntos e o cabeçalho do primeiro.
/// `limit` é o máximo de bytes de saída no total. Confere CRC e tamanho de cada membro.
pub fn gzip_decompress(data: &[u8], limit: usize) -> Result<(Vec<u8>, GzipInfo)> {
    let mut out = Vec::new();
    let mut info = None;
    let mut pos = 0;
    while pos < data.len() {
        // lixo de zeros depois do último membro é tolerado (como o gzip)
        if info.is_some() && data[pos..].iter().all(|&b| b == 0) {
            break;
        }
        let h = &data[pos..];
        if h.len() < 18 || h[0] != 0x1F || h[1] != 0x8B {
            return Err(Error(if info.is_none() { "não é um arquivo gzip" } else { "lixo depois do fim do gzip" }));
        }
        if h[2] != 8 {
            return Err(Error("método de compressão gzip desconhecido"));
        }
        let flg = h[3];
        if flg & 0xE0 != 0 {
            return Err(Error("flags gzip reservadas"));
        }
        let mtime = u32::from_le_bytes([h[4], h[5], h[6], h[7]]);
        let mut p = 10;
        let trunc = Error("cabeçalho gzip truncado");
        if flg & 4 != 0 {
            let xlen = u16::from_le_bytes([*h.get(p).ok_or(trunc.clone())?, *h.get(p + 1).ok_or(trunc.clone())?]) as usize;
            p += 2 + xlen;
        }
        let mut name = None;
        for (bit, is_name) in [(8u8, true), (16u8, false)] {
            if flg & bit != 0 {
                let end = h.get(p..).ok_or(trunc.clone())?.iter().position(|&b| b == 0).ok_or(trunc.clone())?;
                if is_name {
                    name = Some(String::from_utf8_lossy(&h[p..p + end]).into_owned());
                }
                p += end + 1;
            }
        }
        if flg & 2 != 0 {
            p += 2;
        }
        if p > h.len() {
            return Err(trunc);
        }
        let remaining = limit.saturating_sub(out.len());
        let (body, used) = inflate_at(&h[p..], remaining)?;
        let t = p + used;
        if h.len() < t + 8 {
            return Err(Error("rodapé gzip truncado"));
        }
        let crc = u32::from_le_bytes([h[t], h[t + 1], h[t + 2], h[t + 3]]);
        let isize = u32::from_le_bytes([h[t + 4], h[t + 5], h[t + 6], h[t + 7]]);
        if crc != crc32(&body) {
            return Err(Error("CRC do gzip não confere"));
        }
        if isize != body.len() as u32 {
            return Err(Error("tamanho do gzip não confere"));
        }
        out.extend_from_slice(&body);
        if info.is_none() {
            info = Some(GzipInfo { name, mtime });
        }
        pos += t + 8;
    }
    match info {
        Some(i) => Ok((out, i)),
        None => Err(Error("não é um arquivo gzip")),
    }
}

#[cfg(test)]
extern crate std;

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    #[test]
    fn crc_known() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
        let mut c = Crc32::new();
        c.update(b"1234");
        c.update(b"56789");
        assert_eq!(c.finish(), 0xCBF4_3926);
    }

    // `printf 'hello hello hello hello\n' | gzip -9 -n` e vetores do zlib/gzip reais.
    #[test]
    fn inflate_known_streams() {
        // bloco stored: "abc"
        assert_eq!(inflate(&[1, 3, 0, 0xFC, 0xFF, b'a', b'b', b'c'], 100).unwrap(), b"abc");
        // fixo: "a" repetido (gerado por zlib: 4b 04 00)
        assert_eq!(inflate(&[0x4B, 0x04, 0x00], 10).unwrap(), b"a");
        // dinâmico real: `echo -n "aaaaaaaaaabbbbbbbbbb" | zlib raw` não é fácil à mão; o ida-e-volta
        // abaixo cobre o dinâmico via gzip de ferramentas externas (ver teste do gzip real).
    }

    #[test]
    fn real_gzip_with_dynamic_block() {
        // saída de `python3 -c "import gzip,sys;sys.stdout.buffer.write(gzip.compress(bytes(range(256))*20+b'fim',9,mtime=0))"`
        let gz: &[u8] = include_bytes!("../tests/dyn.gz");
        let (d, info) = gzip_decompress(gz, 1 << 20).unwrap();
        let mut want: Vec<u8> = (0..=255u8).collect::<Vec<_>>().repeat(20);
        want.extend_from_slice(b"fim");
        assert_eq!(d, want);
        assert_eq!(info.mtime, 0);
    }

    fn lcg(seed: &mut u64) -> u8 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (*seed >> 33) as u8
    }

    #[test]
    fn deflate_roundtrips() {
        let mut cases: Vec<Vec<u8>> = vec![
            Vec::new(),
            b"a".to_vec(),
            b"abcabcabcabcabcabc".to_vec(),
            vec![0u8; 100_000],
            b"The quick brown fox jumps over the lazy dog. ".repeat(500),
        ];
        let mut s = 7u64;
        cases.push((0..20_000).map(|_| lcg(&mut s)).collect()); // incompressível → stored
        cases.push((0..70_000).map(|i| (i % 7) as u8 + (lcg(&mut s) & 1)).collect());
        for c in cases {
            let z = deflate(&c);
            assert_eq!(inflate(&z, c.len() + 1).unwrap(), c, "len {}", c.len());
        }
        assert!(deflate(&vec![0u8; 100_000]).len() < 1000);
    }

    #[test]
    fn deflate_stored_fallback_is_bounded() {
        let mut s = 1u64;
        let d: Vec<u8> = (0..100_000).map(|_| lcg(&mut s)).collect();
        assert!(deflate(&d).len() <= d.len() + 5 * 2);
    }

    #[test]
    fn limit_stops_bombs() {
        let z = deflate(&vec![0u8; 1_000_000]);
        assert!(z.len() < 10_000);
        assert_eq!(inflate(&z, 1000).unwrap_err().0, "saída maior que o limite");
        assert!(inflate(&z, 1_000_000).is_ok());
    }

    #[test]
    fn corrupt_input_never_panics() {
        let good = deflate(&b"hello world hello world hello world".repeat(10));
        let mut s = 99u64;
        for _ in 0..2000 {
            let mut bad = good.clone();
            for _ in 0..3 {
                let i = lcg(&mut s) as usize % bad.len();
                bad[i] ^= lcg(&mut s) | 1;
            }
            let cut = lcg(&mut s) as usize % (bad.len() + 1);
            let _ = inflate(&bad[..cut], 1 << 16);
            let _ = inflate(&bad, 1 << 16);
        }
        assert!(inflate(&[], 10).is_err());
        assert!(inflate(&[0x07], 10).is_err()); // tipo de bloco 3
    }

    #[test]
    fn gzip_roundtrip_and_errors() {
        let d = b"conteudo do arquivo\n".repeat(50);
        let gz = gzip_compress(&d, Some("a.txt"), 1_700_000_000);
        let (back, info) = gzip_decompress(&gz, 1 << 20).unwrap();
        assert_eq!(back, d);
        assert_eq!(info, GzipInfo { name: Some("a.txt".into()), mtime: 1_700_000_000 });
        // dois membros concatenados
        let mut two = gz.clone();
        two.extend_from_slice(&gzip_compress(b"fim\n", None, 0));
        let (back, _) = gzip_decompress(&two, 1 << 20).unwrap();
        assert_eq!(back, [d.clone(), b"fim\n".to_vec()].concat());
        // CRC adulterado
        let mut bad = gz.clone();
        let n = bad.len();
        bad[n - 6] ^= 1;
        assert_eq!(gzip_decompress(&bad, 1 << 20).unwrap_err().0, "CRC do gzip não confere");
        // truncado, vazio, não-gzip
        assert!(gzip_decompress(&gz[..gz.len() - 3], 1 << 20).is_err());
        assert!(gzip_decompress(&[], 10).is_err());
        assert!(gzip_decompress(b"nao sou gzip nao sou gzip", 10).is_err());
        // limite
        assert!(gzip_decompress(&gz, 10).is_err());
        let _ = format!("{}", Error("x"));
    }
}
