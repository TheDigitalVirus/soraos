//! zip: leitura (stored e deflate, zip64).

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    Symlink,
}

#[derive(Debug, Clone)]
pub struct Entry {
    /// Nome como está no arquivo (ainda **não** passou por [`crate::safe::clean`]).
    pub name: String,
    pub kind: Kind,
    pub method: u16,
    pub csize: u64,
    pub size: u64,
    pub crc: u32,
    pub mode: u32,
    /// Segundos desde 1970 (hora gravada tratada como UTC); 0 se inválida.
    pub mtime: u64,
    offset: u64,
}

fn u16le(d: &[u8], p: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(p..p + 2)?.try_into().ok()?))
}
fn u32le(d: &[u8], p: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(p..p + 4)?.try_into().ok()?))
}
fn u64le(d: &[u8], p: usize) -> Option<u64> {
    Some(u64::from_le_bytes(d.get(p..p + 8)?.try_into().ok()?))
}

const TRUNC: Error = Error("arquivo zip truncado ou corrompido");

/// Dias desde 1970 de uma data civil (algoritmo de Howard Hinnant).
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn dos_time(date: u16, time: u16) -> u64 {
    let (y, m, d) = (1980 + (date >> 9) as i64, ((date >> 5) & 15) as i64, (date & 31) as i64);
    let (h, mi, s) = ((time >> 11) as i64, ((time >> 5) & 63) as i64, ((time & 31) * 2) as i64);
    if !(1..=12).contains(&m) || d == 0 || h > 23 || mi > 59 || s > 59 {
        return 0;
    }
    (days(y, m, d) * 86400 + h * 3600 + mi * 60 + s).max(0) as u64
}

/// Um zip aberto em memória.
pub struct Archive<'a> {
    data: &'a [u8],
    pub entries: Vec<Entry>,
}

impl<'a> Archive<'a> {
    pub fn open(data: &'a [u8]) -> Result<Archive<'a>> {
        // registro de fim do diretório central: procura de trás para frente
        let start = data.len().saturating_sub(22 + 65535);
        let eocd = (start..=data.len().saturating_sub(22))
            .rev()
            .find(|&i| data.get(i..i + 4) == Some(&[0x50, 0x4B, 5, 6]))
            .ok_or(Error("não é um arquivo zip (sem diretório central)"))?;
        let mut total = u16le(data, eocd + 10).ok_or(TRUNC)? as u64;
        let mut cd_size = u32le(data, eocd + 12).ok_or(TRUNC)? as u64;
        let mut cd_off = u32le(data, eocd + 16).ok_or(TRUNC)? as u64;
        if total == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_off == 0xFFFF_FFFF {
            // zip64: localizador logo antes do EOCD
            let loc = eocd.checked_sub(20).ok_or(TRUNC)?;
            if data.get(loc..loc + 4) != Some(&[0x50, 0x4B, 6, 7]) {
                return Err(Error("zip64 sem localizador"));
            }
            let z64 = u64le(data, loc + 8).ok_or(TRUNC)? as usize;
            if data.get(z64..z64 + 4) != Some(&[0x50, 0x4B, 6, 6]) {
                return Err(Error("registro zip64 inválido"));
            }
            total = u64le(data, z64 + 32).ok_or(TRUNC)?;
            cd_size = u64le(data, z64 + 40).ok_or(TRUNC)?;
            cd_off = u64le(data, z64 + 48).ok_or(TRUNC)?;
        }
        let cd_off = usize::try_from(cd_off).map_err(|_| TRUNC)?;
        let cd_end = cd_off.checked_add(usize::try_from(cd_size).map_err(|_| TRUNC)?).filter(|&e| e <= data.len()).ok_or(TRUNC)?;
        // cada entrada ocupa pelo menos 46 bytes: um total maior é mentira
        if total > (cd_end - cd_off) as u64 / 46 + 1 {
            return Err(Error("número de entradas incompatível com o diretório central"));
        }
        let mut entries = Vec::new();
        let mut p = cd_off;
        for _ in 0..total {
            if data.get(p..p + 4) != Some(&[0x50, 0x4B, 1, 2]) {
                return Err(Error("entrada do diretório central inválida"));
            }
            let made = u16le(data, p + 4).ok_or(TRUNC)?;
            let flags = u16le(data, p + 8).ok_or(TRUNC)?;
            let method = u16le(data, p + 10).ok_or(TRUNC)?;
            let (time, date) = (u16le(data, p + 12).ok_or(TRUNC)?, u16le(data, p + 14).ok_or(TRUNC)?);
            let crc = u32le(data, p + 16).ok_or(TRUNC)?;
            let mut csize = u32le(data, p + 20).ok_or(TRUNC)? as u64;
            let mut size = u32le(data, p + 24).ok_or(TRUNC)? as u64;
            let (nl, el, cl) =
                (u16le(data, p + 28).ok_or(TRUNC)? as usize, u16le(data, p + 30).ok_or(TRUNC)? as usize, u16le(data, p + 32).ok_or(TRUNC)? as usize);
            let ext = u32le(data, p + 38).ok_or(TRUNC)?;
            let mut offset = u32le(data, p + 42).ok_or(TRUNC)? as u64;
            let name_b = data.get(p + 46..p + 46 + nl).ok_or(TRUNC)?;
            let extra = data.get(p + 46 + nl..p + 46 + nl + el).ok_or(TRUNC)?;
            if flags & 1 != 0 {
                return Err(Error("arquivo zip cifrado não é suportado"));
            }
            // extra zip64 (id 1): só os campos que valem 0xFFFFFFFF, nesta ordem
            let mut e = 0;
            while e + 4 <= extra.len() {
                let (id, len) = (u16le(extra, e).ok_or(TRUNC)?, u16le(extra, e + 2).ok_or(TRUNC)? as usize);
                let body = extra.get(e + 4..e + 4 + len).ok_or(TRUNC)?;
                if id == 1 {
                    let mut q = 0;
                    if size == 0xFFFF_FFFF {
                        size = u64le(body, q).ok_or(TRUNC)?;
                        q += 8;
                    }
                    if csize == 0xFFFF_FFFF {
                        csize = u64le(body, q).ok_or(TRUNC)?;
                        q += 8;
                    }
                    if offset == 0xFFFF_FFFF {
                        offset = u64le(body, q).ok_or(TRUNC)?;
                    }
                }
                e += 4 + len;
            }
            let name = String::from_utf8_lossy(name_b).into_owned();
            let mode = if made >> 8 == 3 { ext >> 16 } else { 0 };
            let kind = if name.ends_with('/') {
                Kind::Dir
            } else if mode & 0o170000 == 0o120000 {
                Kind::Symlink
            } else {
                Kind::File
            };
            entries.push(Entry { name, kind, method, csize, size, crc, mode: mode & 0o7777, mtime: dos_time(date, time), offset });
            p += 46 + nl + el + cl;
        }
        Ok(Archive { data, entries })
    }

    /// Conteúdo de uma entrada, conferido pelo CRC. `limit` é o máximo aceito de bytes
    /// descomprimidos (vale o menor entre ele e o tamanho declarado; passar do declarado é erro).
    pub fn read(&self, e: &Entry, limit: u64) -> Result<Vec<u8>> {
        if e.size > limit {
            return Err(Error("entrada maior que o limite"));
        }
        let off = usize::try_from(e.offset).map_err(|_| TRUNC)?;
        let d = self.data;
        if d.get(off..off + 4) != Some(&[0x50, 0x4B, 3, 4]) {
            return Err(Error("cabeçalho local do zip inválido"));
        }
        let (nl, el) = (u16le(d, off + 26).ok_or(TRUNC)? as usize, u16le(d, off + 28).ok_or(TRUNC)? as usize);
        let start = off + 30 + nl + el;
        let end = usize::try_from(e.csize).ok().and_then(|c| start.checked_add(c)).filter(|&x| x <= d.len()).ok_or(TRUNC)?;
        let raw = &d[start..end];
        let out = match e.method {
            0 => raw.to_vec(),
            8 => sora_flate::inflate(raw, e.size as usize).map_err(|er| Error(er.0))?,
            _ => return Err(Error("método de compressão do zip não suportado")),
        };
        if out.len() as u64 != e.size {
            return Err(Error("tamanho da entrada não confere"));
        }
        if sora_flate::crc32(&out) != e.crc {
            return Err(Error("CRC da entrada não confere"));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn p16(v: &mut Vec<u8>, x: u16) {
        v.extend_from_slice(&x.to_le_bytes());
    }
    fn p32(v: &mut Vec<u8>, x: u32) {
        v.extend_from_slice(&x.to_le_bytes());
    }

    /// Zip mínimo (stored e deflate), opcionalmente com campos zip64 no diretório central.
    fn build(files: &[(&str, &[u8], u16)], zip64: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for (name, data, method) in files {
            let comp = if *method == 8 { sora_flate::deflate(data) } else { data.to_vec() };
            let off = out.len() as u32;
            out.extend_from_slice(&[0x50, 0x4B, 3, 4]);
            p16(&mut out, 20);
            p16(&mut out, 0);
            p16(&mut out, *method);
            p16(&mut out, 0);
            p16(&mut out, (1 << 5) | 1); // 1980-01-01
            p32(&mut out, sora_flate::crc32(data));
            p32(&mut out, comp.len() as u32);
            p32(&mut out, data.len() as u32);
            p16(&mut out, name.len() as u16);
            p16(&mut out, 0);
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&comp);
            cd.extend_from_slice(&[0x50, 0x4B, 1, 2]);
            p16(&mut cd, 0x031E);
            p16(&mut cd, 20);
            p16(&mut cd, 0);
            p16(&mut cd, *method);
            p16(&mut cd, 0);
            p16(&mut cd, (1 << 5) | 1);
            p32(&mut cd, sora_flate::crc32(data));
            if zip64 {
                p32(&mut cd, 0xFFFF_FFFF);
                p32(&mut cd, 0xFFFF_FFFF);
            } else {
                p32(&mut cd, comp.len() as u32);
                p32(&mut cd, data.len() as u32);
            }
            p16(&mut cd, name.len() as u16);
            p16(&mut cd, if zip64 { 20 } else { 0 });
            p16(&mut cd, 0);
            p16(&mut cd, 0);
            p16(&mut cd, 0);
            p32(&mut cd, 0o100644 << 16);
            p32(&mut cd, if zip64 { 0xFFFF_FFFF } else { off });
            cd.extend_from_slice(name.as_bytes());
            if zip64 {
                p16(&mut cd, 1);
                p16(&mut cd, 24);
                cd.extend_from_slice(&(data.len() as u64).to_le_bytes());
                cd.extend_from_slice(&(comp.len() as u64).to_le_bytes());
                cd.extend_from_slice(&(off as u64).to_le_bytes());
                // o extra declarado acima tem 20 bytes de corpo só para o teste ficar ajustado abaixo
            }
        }
        let cd_off = out.len();
        out.extend_from_slice(&cd);
        out.extend_from_slice(&[0x50, 0x4B, 5, 6]);
        p16(&mut out, 0);
        p16(&mut out, 0);
        p16(&mut out, files.len() as u16);
        p16(&mut out, files.len() as u16);
        p32(&mut out, cd.len() as u32);
        p32(&mut out, cd_off as u32);
        p16(&mut out, 0);
        out
    }

    #[test]
    fn reads_stored_and_deflate() {
        let a = b"conteudo A ".repeat(100);
        let z = build(&[("a.txt", &a, 8), ("d/", b"", 0), ("d/b.bin", b"\x00\x01\x02", 0)], false);
        let ar = Archive::open(&z).unwrap();
        assert_eq!(ar.entries.len(), 3);
        assert_eq!(ar.entries[1].kind, Kind::Dir);
        assert_eq!(ar.read(&ar.entries[0], 1 << 20).unwrap(), a);
        assert_eq!(ar.read(&ar.entries[2], 1 << 20).unwrap(), vec![0, 1, 2]);
        assert_eq!(ar.entries[0].mtime, 315_532_800); // 1980-01-01 00:00:00 UTC
        assert_eq!(ar.entries[0].mode, 0o644);
        assert!(ar.read(&ar.entries[0], 10).is_err());
    }

    #[test]
    fn real_zip_from_python() {
        let z: &[u8] = include_bytes!("../tests/py.zip");
        let ar = Archive::open(z).unwrap();
        let names: Vec<&str> = ar.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["ola.txt", "sub/", "sub/rep.txt"]);
        assert_eq!(ar.read(&ar.entries[0], 1 << 20).unwrap(), b"ola mundo\n");
        assert_eq!(ar.read(&ar.entries[2], 1 << 20).unwrap(), b"repete ".repeat(200));
    }

    #[test]
    fn detects_corruption() {
        let z = build(&[("a", b"abcabcabc", 8)], false);
        let mut bad = z.clone();
        bad[33] ^= 0xFF; // dentro dos dados comprimidos
        let ar = Archive::open(&bad).unwrap();
        assert!(ar.read(&ar.entries[0], 100).is_err());
        assert!(Archive::open(&z[..z.len() - 5]).is_err());
        assert!(Archive::open(b"nada").is_err());
        let mut seed = 3u64;
        for _ in 0..3000 {
            let mut b = z.clone();
            for _ in 0..3 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let i = (seed >> 33) as usize % b.len();
                b[i] = (seed >> 20) as u8;
            }
            if let Ok(a) = Archive::open(&b) {
                for e in &a.entries {
                    let _ = a.read(e, 1 << 16);
                }
            }
        }
    }

    #[test]
    fn lying_entry_count_is_refused() {
        let mut z = build(&[("a", b"x", 0)], false);
        let n = z.len();
        z[n - 12] = 0xFF; // total de entradas absurdo
        z[n - 13] = 0xFF;
        assert!(Archive::open(&z).is_err());
    }
}
