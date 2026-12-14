//! Decodificadores de imagem para o Fotos: BMP, PPM/PGM (P6, P5, P3, P2) e PNG (sem entrelaçamento).
//! Tudo escrito à mão, com limites de tamanho: arquivo hostil dá erro, não pânico nem alocação gigante.
//! (PNG usa `miniz_oxide` só para o `inflate`.)

/// Imagem BGRA8 (a ordem dos buffers de superfície do SORAOS), linha de cima primeiro.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

const MAX_SIDE: u32 = 16_384;
const MAX_PIXELS: u64 = 40_000_000;

fn check_dims(w: u32, h: u32) -> Result<(), String> {
    if w == 0 || h == 0 {
        return Err("imagem sem tamanho".into());
    }
    if w > MAX_SIDE || h > MAX_SIDE || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(format!("imagem grande demais ({w}×{h})"));
    }
    Ok(())
}

/// Descobre o formato pelo começo do arquivo e decodifica.
pub fn decode(data: &[u8]) -> Result<Image, String> {
    if data.starts_with(b"BM") {
        decode_bmp(data)
    } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        decode_png(data)
    } else if data.len() > 2 && data[0] == b'P' && matches!(data[1], b'2' | b'3' | b'5' | b'6') {
        decode_pnm(data)
    } else {
        Err("formato não reconhecido (use BMP, PNG ou PPM/PGM)".into())
    }
}

fn u16le(d: &[u8], i: usize) -> Result<u16, String> {
    d.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or_else(|| "arquivo truncado".to_string())
}
fn u32le(d: &[u8], i: usize) -> Result<u32, String> {
    d.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).ok_or_else(|| "arquivo truncado".to_string())
}

// --- BMP ----------------------------------------------------------------------------------

pub fn decode_bmp(d: &[u8]) -> Result<Image, String> {
    let data_off = u32le(d, 10)? as usize;
    let hdr = u32le(d, 14)? as usize;
    if hdr < 40 {
        return Err("BMP antigo (cabeçalho < 40) não suportado".into());
    }
    let w = u32le(d, 18)? as i32;
    let h = u32le(d, 22)? as i32;
    let bpp = u16le(d, 28)?;
    let comp = u32le(d, 30)?;
    if w <= 0 || h == 0 {
        return Err("BMP com tamanho inválido".into());
    }
    let (top_down, h) = if h < 0 { (true, h.unsigned_abs()) } else { (false, h as u32) };
    let w = w as u32;
    check_dims(w, h)?;
    if !(comp == 0 || (comp == 3 && bpp == 32)) {
        return Err(format!("BMP comprimido (tipo {comp}) não suportado"));
    }
    if !matches!(bpp, 8 | 24 | 32) {
        return Err(format!("BMP de {bpp} bits não suportado"));
    }
    // Máscaras de 32 bpp com BI_BITFIELDS: só aceita o BGRA padrão.
    if comp == 3 {
        let (r, g, b) = (u32le(d, 54)?, u32le(d, 58)?, u32le(d, 62)?);
        if (r, g, b) != (0x00FF_0000, 0x0000_FF00, 0x0000_00FF) {
            return Err("BMP com máscaras de cor incomuns não suportado".into());
        }
    }
    let palette: Vec<[u8; 4]> = if bpp == 8 {
        let colors = match u32le(d, 46)? {
            0 => 256,
            n => n.min(256) as usize,
        };
        let base = 14 + hdr;
        (0..colors)
            .map(|i| d.get(base + i * 4..base + i * 4 + 4).map(|p| [p[0], p[1], p[2], 255]).ok_or_else(|| "paleta truncada".to_string()))
            .collect::<Result<_, _>>()?
    } else {
        Vec::new()
    };
    let stride = ((w as usize * bpp as usize).div_ceil(32)) * 4;
    let need = data_off.checked_add(stride.checked_mul(h as usize).ok_or("tamanho absurdo")?).ok_or("tamanho absurdo")?;
    if d.len() < need {
        return Err("BMP truncado".into());
    }
    let mut out = vec![0u8; w as usize * h as usize * 4];
    for y in 0..h as usize {
        let src_y = if top_down { y } else { h as usize - 1 - y };
        let row = &d[data_off + src_y * stride..][..stride];
        for x in 0..w as usize {
            let px = match bpp {
                8 => palette.get(row[x] as usize).copied().unwrap_or([0, 0, 0, 255]),
                24 => [row[x * 3], row[x * 3 + 1], row[x * 3 + 2], 255],
                // 32 bpp sem máscara de alfa: o canal costuma ser lixo/zero → opaco.
                _ => [row[x * 4], row[x * 4 + 1], row[x * 4 + 2], 255],
            };
            out[(y * w as usize + x) * 4..][..4].copy_from_slice(&px);
        }
    }
    Ok(Image { w, h, bgra: out })
}

// --- PPM / PGM ----------------------------------------------------------------------------

pub fn decode_pnm(d: &[u8]) -> Result<Image, String> {
    let kind = d[1];
    let mut pos = 2;
    let num = |pos: &mut usize| -> Result<u32, String> {
        loop {
            while *pos < d.len() && d[*pos].is_ascii_whitespace() {
                *pos += 1;
            }
            if d.get(*pos) == Some(&b'#') {
                while *pos < d.len() && d[*pos] != b'\n' {
                    *pos += 1;
                }
            } else {
                break;
            }
        }
        let start = *pos;
        while *pos < d.len() && d[*pos].is_ascii_digit() {
            *pos += 1;
        }
        std::str::from_utf8(&d[start..*pos]).ok().and_then(|s| s.parse().ok()).ok_or_else(|| "cabeçalho PNM inválido".to_string())
    };
    let w = num(&mut pos)?;
    let h = num(&mut pos)?;
    let maxval = num(&mut pos)?;
    check_dims(w, h)?;
    if maxval == 0 || maxval > 255 {
        return Err("PNM só com valores de 8 bits (maxval ≤ 255)".into());
    }
    let scale = |v: u32| (v.min(maxval) * 255 / maxval) as u8;
    let channels = if matches!(kind, b'3' | b'6') { 3 } else { 1 };
    let count = w as usize * h as usize * channels;
    let samples: Vec<u8> = if kind == b'5' || kind == b'6' {
        pos += 1; // um único espaço depois do maxval
        d.get(pos..pos + count).ok_or("PNM truncado")?.iter().map(|b| scale(u32::from(*b))).collect()
    } else {
        (0..count).map(|_| num(&mut pos).map(scale)).collect::<Result<_, _>>()?
    };
    let mut out = Vec::with_capacity(w as usize * h as usize * 4);
    for p in samples.chunks_exact(channels) {
        if channels == 3 {
            out.extend([p[2], p[1], p[0], 255]);
        } else {
            out.extend([p[0], p[0], p[0], 255]);
        }
    }
    Ok(Image { w, h, bgra: out })
}

// --- PNG ----------------------------------------------------------------------------------

pub fn decode_png(d: &[u8]) -> Result<Image, String> {
    let mut pos = 8;
    let (mut w, mut h, mut depth, mut ctype) = (0u32, 0u32, 0u8, 0u8);
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat: Vec<u8> = Vec::new();
    let mut seen_ihdr = false;
    loop {
        let len = u32::from_be_bytes(d.get(pos..pos + 4).ok_or("PNG truncado")?.try_into().expect("4 bytes")) as usize;
        let kind = d.get(pos + 4..pos + 8).ok_or("PNG truncado")?;
        let body = d.get(pos + 8..pos + 8 + len).ok_or("PNG truncado")?;
        pos += 12 + len;
        match kind {
            b"IHDR" => {
                if body.len() != 13 {
                    return Err("IHDR inválido".into());
                }
                w = u32::from_be_bytes(body[0..4].try_into().expect("4"));
                h = u32::from_be_bytes(body[4..8].try_into().expect("4"));
                depth = body[8];
                ctype = body[9];
                if body[10] != 0 || body[11] != 0 {
                    return Err("PNG com compressão/filtro desconhecidos".into());
                }
                if body[12] != 0 {
                    return Err("PNG entrelaçado não suportado".into());
                }
                check_dims(w, h)?;
                seen_ihdr = true;
            }
            b"PLTE" => palette = body.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
            b"tRNS" => trns = body.to_vec(),
            b"IDAT" => {
                if idat.len() + body.len() > 256 << 20 {
                    return Err("PNG grande demais".into());
                }
                idat.extend_from_slice(body);
            }
            b"IEND" => break,
            _ => {}
        }
    }
    if !seen_ihdr {
        return Err("PNG sem IHDR".into());
    }
    let channels = match ctype {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return Err("tipo de cor PNG inválido".into()),
    };
    let ok_depth = match ctype {
        0 => matches!(depth, 1 | 2 | 4 | 8 | 16),
        3 => matches!(depth, 1 | 2 | 4 | 8),
        _ => matches!(depth, 8 | 16),
    };
    if !ok_depth {
        return Err("profundidade de bits PNG inválida".into());
    }
    let bits_per_px = channels * depth as usize;
    let stride = (w as usize * bits_per_px).div_ceil(8);
    let bpp = bits_per_px.div_ceil(8); // bytes por pixel para os filtros
    let expected = (stride + 1) * h as usize;
    let raw = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&idat, expected + 1024)
        .map_err(|e| format!("PNG corrompido ({:?})", e.status))?;
    if raw.len() < expected {
        return Err("PNG truncado".into());
    }
    // Desfaz os filtros linha a linha.
    let mut img = vec![0u8; stride * h as usize];
    for y in 0..h as usize {
        let ft = raw[y * (stride + 1)];
        let line = &raw[y * (stride + 1) + 1..][..stride];
        let (prev, cur) = img.split_at_mut(y * stride);
        let prev: &[u8] = if y == 0 { &[] } else { &prev[(y - 1) * stride..] };
        let cur = &mut cur[..stride];
        for i in 0..stride {
            let a = if i >= bpp { cur[i - bpp] } else { 0 };
            let b = if y > 0 { prev[i] } else { 0 };
            let c = if y > 0 && i >= bpp { prev[i - bpp] } else { 0 };
            cur[i] = line[i].wrapping_add(match ft {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                4 => paeth(a, b, c),
                _ => return Err("filtro PNG inválido".into()),
            });
        }
    }
    // Amostra `n` (de 0) da linha em `depth` bits, reduzida a 8 bits (ou o índice, se for paleta).
    let sample = |row: &[u8], n: usize| -> u8 {
        match depth {
            8 => row[n],
            16 => row[n * 2],
            _ => {
                let per = 8 / depth as usize;
                let byte = row[n / per];
                let shift = 8 - depth as usize * (n % per + 1);
                (byte >> shift) & ((1 << depth) - 1)
            }
        }
    };
    let scale = |v: u8| -> u8 {
        match depth {
            1 => v * 255,
            2 => v * 85,
            4 => v * 17,
            _ => v,
        }
    };
    let mut out = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h as usize {
        let row = &img[y * stride..][..stride];
        for x in 0..w as usize {
            let px = match ctype {
                0 => {
                    let g = scale(sample(row, x));
                    [g, g, g, 255]
                }
                2 => [sample(row, x * 3 + 2), sample(row, x * 3 + 1), sample(row, x * 3), 255],
                3 => {
                    let i = sample(row, x) as usize;
                    let c = palette.get(i).ok_or("índice fora da paleta PNG")?;
                    [c[2], c[1], c[0], trns.get(i).copied().unwrap_or(255)]
                }
                4 => {
                    let g = sample(row, x * 2);
                    [g, g, g, sample(row, x * 2 + 1)]
                }
                _ => [sample(row, x * 4 + 2), sample(row, x * 4 + 1), sample(row, x * 4), sample(row, x * 4 + 3)],
            };
            out.extend(px);
        }
    }
    Ok(Image { w, h, bgra: out })
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (ia, ib, ic) = (i32::from(a), i32::from(b), i32::from(c));
    let p = ia + ib - ic;
    let (pa, pb, pc) = ((p - ia).abs(), (p - ib).abs(), (p - ic).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

// --- Escala -------------------------------------------------------------------------------

/// Reduz/amplia `img` para `dw × dh` (vizinho mais próximo para ampliar; média de caixa para reduzir
/// bastante), devolvendo BGRA.
pub fn scale(img: &Image, dw: u32, dh: u32) -> Vec<u8> {
    let mut out = vec![0u8; dw as usize * dh as usize * 4];
    let (sw, sh) = (img.w as usize, img.h as usize);
    for y in 0..dh as usize {
        let (y0, y1) = (y * sh / dh as usize, ((y + 1) * sh / dh as usize).max(y * sh / dh as usize + 1).min(sh));
        for x in 0..dw as usize {
            let (x0, x1) = (x * sw / dw as usize, ((x + 1) * sw / dw as usize).max(x * sw / dw as usize + 1).min(sw));
            let mut acc = [0u32; 4];
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let p = &img.bgra[(sy * sw + sx) * 4..][..4];
                    for k in 0..4 {
                        acc[k] += u32::from(p[k]);
                    }
                }
            }
            let o = &mut out[(y * dw as usize + x) * 4..][..4];
            for k in 0..4 {
                o[k] = (acc[k] / n) as u8;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_png(w: u32, h: u32, color: png::ColorType, depth: png::BitDepth, data: &[u8], plte: Option<Vec<u8>>) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut e = png::Encoder::new(&mut out, w, h);
            e.set_color(color);
            e.set_depth(depth);
            if let Some(p) = plte {
                e.set_palette(p);
            }
            let mut wr = e.write_header().unwrap();
            wr.write_image_data(data).unwrap();
        }
        out
    }

    #[test]
    fn png_rgb_rgba_gray_palette() {
        // RGB 2×1: vermelho, azul → BGRA.
        let p = encode_png(2, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[255, 0, 0, 0, 0, 255], None);
        let i = decode(&p).unwrap();
        assert_eq!((i.w, i.h), (2, 1));
        assert_eq!(i.bgra, [0, 0, 255, 255, 255, 0, 0, 255]);
        // RGBA com alfa.
        let p = encode_png(1, 1, png::ColorType::Rgba, png::BitDepth::Eight, &[10, 20, 30, 40], None);
        assert_eq!(decode(&p).unwrap().bgra, [30, 20, 10, 40]);
        // Cinza 1 bit (4 pixels numa linha: 1010).
        let p = encode_png(4, 1, png::ColorType::Grayscale, png::BitDepth::One, &[0b1010_0000], None);
        assert_eq!(decode(&p).unwrap().bgra.chunks(4).map(|c| c[0]).collect::<Vec<_>>(), [255, 0, 255, 0]);
        // Paleta de 4 bits.
        let p = encode_png(2, 1, png::ColorType::Indexed, png::BitDepth::Four, &[0x10], Some(vec![0, 0, 0, 9, 8, 7]));
        assert_eq!(decode(&p).unwrap().bgra, [7, 8, 9, 255, 0, 0, 0, 255]);
    }

    #[test]
    fn png_filters_work_on_a_gradient() {
        // Imagem que faz o encoder usar filtros variados.
        let (w, h) = (37u32, 29u32);
        let mut data = Vec::new();
        for y in 0..h {
            for x in 0..w {
                data.extend([(x * 7) as u8, (y * 9) as u8, ((x * y) % 251) as u8]);
            }
        }
        let mut out = Vec::new();
        {
            let mut e = png::Encoder::new(&mut out, w, h);
            e.set_color(png::ColorType::Rgb);
            e.set_depth(png::BitDepth::Eight);
            e.set_filter(png::FilterType::Paeth);
            let mut wr = e.write_header().unwrap();
            wr.write_image_data(&data).unwrap();
        }
        let i = decode(&out).unwrap();
        for (k, px) in data.chunks(3).enumerate() {
            assert_eq!(&i.bgra[k * 4..k * 4 + 3], &[px[2], px[1], px[0]], "pixel {k}");
        }
    }

    #[test]
    fn bmp_24_and_8_and_topdown() {
        // 2×2, 24 bpp, de baixo para cima. Linha de baixo: vermelho, verde; de cima: azul, branco.
        let mut f = b"BM".to_vec();
        f.extend([0u8; 12]);
        f[10..14].copy_from_slice(&54u32.to_le_bytes());
        f.extend(40u32.to_le_bytes());
        f.extend(2i32.to_le_bytes());
        f.extend(2i32.to_le_bytes());
        f.extend(1u16.to_le_bytes());
        f.extend(24u16.to_le_bytes());
        f.extend([0u8; 24]);
        // Linhas de 6 bytes + 2 de preenchimento.
        f.extend([0, 0, 255, 0, 255, 0, 0, 0]); // vermelho, verde (BGR)
        f.extend([255, 0, 0, 255, 255, 255, 0, 0]); // azul, branco
        let i = decode(&f).unwrap();
        assert_eq!((i.w, i.h), (2, 2));
        assert_eq!(&i.bgra[0..4], &[255, 0, 0, 255], "azul em cima à esquerda");
        assert_eq!(&i.bgra[8..12], &[0, 0, 255, 255], "vermelho embaixo à esquerda");
        // Altura negativa = de cima para baixo: a mesma matriz fica invertida.
        f[22..26].copy_from_slice(&(-2i32).to_le_bytes());
        let t = decode(&f).unwrap();
        assert_eq!(&t.bgra[0..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn pnm_variants() {
        let p6 = b"P6\n# comentario\n2 1\n255\n\xff\x00\x00\x00\x00\xff";
        assert_eq!(decode(p6).unwrap().bgra, [0, 0, 255, 255, 255, 0, 0, 255]);
        let p5 = b"P5 2 1 15 \x00\x0f";
        assert_eq!(decode(p5).unwrap().bgra, [0, 0, 0, 255, 255, 255, 255, 255]);
        let p3 = b"P3 1 1 255 1 2 3";
        assert_eq!(decode(p3).unwrap().bgra, [3, 2, 1, 255]);
    }

    #[test]
    fn hostile_inputs_error_not_panic() {
        assert!(decode(b"").is_err());
        assert!(decode(b"lixo qualquer").is_err());
        assert!(decode(b"BM").is_err());
        assert!(decode(b"P6 99999 99999 255 ").is_err());
        assert!(decode(b"P6 2 2 255 \x00").unwrap_err().contains("truncado"));
        // PNG cortado em todos os pontos.
        let p = encode_png(3, 3, png::ColorType::Rgb, png::BitDepth::Eight, &[7; 27], None);
        for n in 0..p.len() {
            let _ = decode(&p[..n]);
        }
        // Bytes corrompidos um a um.
        for i in 8..p.len() {
            let mut q = p.clone();
            q[i] ^= 0xFF;
            let _ = decode(&q);
        }
        // BMP gigante declarado em arquivo minúsculo.
        let mut b = b"BM".to_vec();
        b.extend([0u8; 12]);
        b[10..14].copy_from_slice(&54u32.to_le_bytes());
        b.extend(40u32.to_le_bytes());
        b.extend(i32::MAX.to_le_bytes());
        b.extend(i32::MAX.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(24u16.to_le_bytes());
        b.extend([0u8; 24]);
        assert!(decode(&b).unwrap_err().contains("grande demais"));
    }

    #[test]
    fn scaling() {
        let i = Image { w: 2, h: 1, bgra: vec![0, 0, 255, 255, 255, 0, 0, 255] };
        let up = scale(&i, 4, 2);
        assert_eq!(&up[0..4], &[0, 0, 255, 255]);
        assert_eq!(&up[12..16], &[255, 0, 0, 255]);
        let down = scale(&i, 1, 1);
        assert_eq!(&down[0..4], &[127, 0, 127, 255]);
    }
}
