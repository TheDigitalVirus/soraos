//! # sora-jpeg — reading JPEG pictures
//!
//! A pure library (`no_std` + `alloc`, no `unsafe`, no syscalls), written from the JPEG
//! specification (ITU-T T.81 | ISO/IEC 10918-1, with JFIF and Adobe's colour marker).
//!
//! * Every form cameras, phones and the web use: baseline and extended sequential, and
//!   progressive, Huffman coded, 8 bits a sample; grey, YCbCr, RGB, CMYK and YCCK; any whole
//!   chroma subsampling (4:4:4, 4:2:2, 4:2:0, 4:4:0, 4:1:1, ...); restart intervals; one scan or
//!   many. Refused by name: arithmetic coding, 12 bits, lossless, hierarchical.
//! * The samples are those of the reference decoder (libjpeg): the same accurate integer
//!   transform, the same smooth ("fancy") chroma enlargement, the same colour arithmetic. The
//!   tests compare every pixel with it.
//! * Output: opaque `0xFFRRGGBB`. Colour profiles (ICC) are ignored: a picture shows as its
//!   samples say. [`Info::orientation`] is how the camera was held (EXIF): the caller turns the
//!   picture.
//! * **Rows are streamed** ([`decode_rows`]): an ordinary picture is decoded with memory for two
//!   rows of blocks, so a caller that scales as it goes never holds the whole picture. Progressive
//!   pictures (and sequential ones in several scans) need their coefficients in memory first,
//!   which [`Limits::max_memory`] bounds.
//! * **Errors are values** on any input, never panics, and the work is bounded: the size is
//!   checked from the header, and a file may not have more than [`MAX_SCANS`] scans.
#![no_std]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod bits;
mod idct;
mod output;
mod scan;
#[cfg(test)]
mod tests;

use alloc::vec::Vec;

use bits::Huffman;
use output::Output;

/// The widest and tallest picture accepted (as sora-gfx's surfaces).
pub const MAX_SIDE: u32 = 16384;
/// The most scans in one file: encoders write about ten, and each one costs a pass over the
/// whole picture.
pub const MAX_SCANS: u32 = 100;

/// Why a picture could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Not a JPEG file (it does not start like one).
    NotJpeg,
    /// The file ends before its picture does.
    Truncated,
    /// Malformed: what is wrong.
    Invalid(&'static str),
    /// A valid file using something this library does not read.
    Unsupported(&'static str),
    /// The picture is larger than the caller's [`Limits`] (or [`MAX_SIDE`]).
    TooLarge,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::NotJpeg => f.write_str("not a JPEG file"),
            Error::Truncated => f.write_str("the file is cut short"),
            Error::Invalid(w) => write!(f, "damaged JPEG: {w}"),
            Error::Unsupported(w) => write!(f, "unsupported JPEG: {w}"),
            Error::TooLarge => f.write_str("picture too large"),
        }
    }
}

/// What a decoder may spend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Most pixels (width × height) accepted; checked against the header.
    pub max_pixels: u64,
    /// Most bytes of coefficients kept for a progressive picture (three bytes a pixel for
    /// ordinary photos).
    pub max_memory: u64,
}

impl Default for Limits {
    /// 64 Mi pixels, 256 MiB.
    fn default() -> Limits {
        Limits {
            max_pixels: 64 << 20,
            max_memory: 256 << 20,
        }
    }
}

/// The picture's header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    /// Pixels in a row, as stored.
    pub width: u32,
    /// Rows, as stored.
    pub height: u32,
    /// Colour channels stored: 1 (grey), 3 or 4.
    pub components: u8,
    /// Stored in passes of growing detail.
    pub progressive: bool,
    /// How to turn the picture before showing it (the EXIF tag): 1 as it is, 2 mirrored left to
    /// right, 3 half a turn, 4 mirrored top to bottom, 5 rows and columns swapped, 6 a quarter
    /// turn clockwise, 7 swapped along the other diagonal, 8 a quarter turn anticlockwise.
    pub orientation: u8,
}

/// True if `data` starts like a JPEG file.
pub fn is_jpeg(data: &[u8]) -> bool {
    data.starts_with(&[0xff, 0xd8, 0xff])
}

/// One colour channel of the frame.
struct Component {
    id: u8,
    /// Sampling factors.
    h: usize,
    v: usize,
    /// The quantization table's number.
    tq: usize,
    /// The table in force when the channel's first scan began.
    quant: Option<[u16; 64]>,
    /// Samples that belong to the picture.
    width: usize,
    height: usize,
    /// Blocks a row and rows of blocks, whole units (MCUs) included.
    stride: usize,
    rows: usize,
    /// The last block's DC value.
    pred: i32,
}

struct Frame {
    width: usize,
    height: usize,
    progressive: bool,
    comps: Vec<Component>,
    hmax: usize,
    vmax: usize,
    /// Units (MCUs) a row, and rows of them, of a scan with every channel.
    units_x: usize,
    units_y: usize,
}

/// How the channels make a colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Colour {
    Grey,
    Rgb,
    YCbCr,
    /// Stored inverted, as Adobe's programs do: how much light each ink lets through.
    Cmyk,
    Ycck,
}

/// Walks the file, collecting tables and the frame.
struct Reader<'a> {
    data: &'a [u8],
    at: usize,
    quant: [Option<[u16; 64]>; 4],
    dc: [Option<Huffman>; 4],
    ac: [Option<Huffman>; 4],
    restart: usize,
    frame: Option<Frame>,
    /// A frame header was read (`frame` is taken out to decode it).
    framed: bool,
    jfif: bool,
    /// The Adobe marker's transform byte.
    adobe: Option<u8>,
    orientation: u8,
}

/// The order coefficients are stored in: position in the block of the k-th one.
#[rustfmt::skip]
const ZIGZAG: [u8; 64] = [
     0,  1,  8, 16,  9,  2,  3, 10, 17, 24, 32, 25, 18, 11,  4,  5,
    12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13,  6,  7, 14, 21, 28,
    35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51,
    58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

fn be16(b: &[u8], at: usize) -> usize {
    (b[at] as usize) << 8 | b[at + 1] as usize
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Result<Reader<'a>, Error> {
        if !data.starts_with(&[0xff, 0xd8]) {
            return Err(if [0xff, 0xd8].starts_with(data) {
                Error::Truncated
            } else {
                Error::NotJpeg
            });
        }
        Ok(Reader {
            data,
            at: 2,
            quant: [None; 4],
            dc: [const { None }; 4],
            ac: [const { None }; 4],
            restart: 0,
            frame: None,
            framed: false,
            jfif: false,
            adobe: None,
            orientation: 1,
        })
    }

    /// The next marker's code; bytes that are no marker are skipped (some encoders leave
    /// padding). Restart markers and stuffed bytes left by a scan are skipped too.
    fn marker(&mut self) -> Result<u8, Error> {
        loop {
            let rest = &self.data[self.at..];
            let Some(ff) = rest.iter().position(|&b| b == 0xff) else {
                self.at = self.data.len();
                return Err(Error::Truncated);
            };
            // Any number of 0xff may come before the code.
            let Some(n) = rest[ff..].iter().position(|&b| b != 0xff) else {
                self.at = self.data.len();
                return Err(Error::Truncated);
            };
            let code = rest[ff + n];
            self.at += ff + n + 1;
            if !matches!(code, 0x00 | 0x01 | 0xd0..=0xd7) {
                return Ok(code);
            }
        }
    }

    /// A marker segment's contents.
    fn segment(&mut self) -> Result<&'a [u8], Error> {
        let rest = &self.data[self.at..];
        if rest.len() < 2 {
            return Err(Error::Truncated);
        }
        let len = be16(rest, 0);
        if len < 2 {
            return Err(Error::Invalid("segment length"));
        }
        if rest.len() < len {
            return Err(Error::Truncated);
        }
        self.at += len;
        Ok(&rest[2..len])
    }

    /// Reads segments up to a start of scan (its header is returned) or the end of the picture
    /// (`None`).
    fn next_scan(&mut self) -> Result<Option<&'a [u8]>, Error> {
        loop {
            let code = self.marker()?;
            match code {
                0xd8 => return Err(Error::Invalid("a second picture")),
                0xd9 => return Ok(None),
                0xda => {
                    let s = self.segment()?;
                    if !self.framed {
                        return Err(Error::Invalid("a scan before the frame"));
                    }
                    return Ok(Some(s));
                }
                0xdb => {
                    let s = self.segment()?;
                    self.quant_tables(s)?;
                }
                0xc4 => {
                    let s = self.segment()?;
                    self.huffman_tables(s)?;
                }
                0xdd => {
                    let s = self.segment()?;
                    if s.len() != 2 {
                        return Err(Error::Invalid("restart interval"));
                    }
                    self.restart = be16(s, 0);
                }
                0xc0..=0xc2 => {
                    let s = self.segment()?;
                    self.frame_header(s, code == 0xc2)?;
                }
                0xc3 | 0xcb => return Err(Error::Unsupported("lossless")),
                0xc5..=0xc7 | 0xcd..=0xcf | 0xde | 0xdf => {
                    return Err(Error::Unsupported("hierarchical"));
                }
                0xc9 | 0xca | 0xcc => return Err(Error::Unsupported("arithmetic coding")),
                0xdc => return Err(Error::Unsupported("the height is given after the picture")),
                0xe0 => {
                    let s = self.segment()?;
                    self.jfif |= s.starts_with(b"JFIF\0");
                }
                0xe1 => {
                    let s = self.segment()?;
                    if let Some(o) = s.strip_prefix(b"Exif\0\0").and_then(orientation) {
                        self.orientation = o;
                    }
                }
                0xee => {
                    let s = self.segment()?;
                    if s.len() >= 12 && s.starts_with(b"Adobe") {
                        self.adobe = Some(s[11]);
                    }
                }
                0xe2..=0xef | 0xfe => {
                    self.segment()?;
                }
                _ => return Err(Error::Invalid("an unknown marker")),
            }
        }
    }

    fn quant_tables(&mut self, mut s: &[u8]) -> Result<(), Error> {
        while let Some((&pt, rest)) = s.split_first() {
            let (wide, n) = (pt >> 4, (pt & 15) as usize);
            if wide > 1 || n > 3 {
                return Err(Error::Invalid("quantization table"));
            }
            let len = 64 << wide;
            if rest.len() < len {
                return Err(Error::Invalid("quantization table"));
            }
            let mut t = [0u16; 64];
            for k in 0..64 {
                t[ZIGZAG[k] as usize] = if wide == 1 {
                    be16(rest, 2 * k) as u16
                } else {
                    rest[k] as u16
                };
            }
            self.quant[n] = Some(t);
            s = &rest[len..];
        }
        Ok(())
    }

    fn huffman_tables(&mut self, mut s: &[u8]) -> Result<(), Error> {
        while !s.is_empty() {
            if s.len() < 17 {
                return Err(Error::Invalid("Huffman table"));
            }
            let (class, n) = (s[0] >> 4, (s[0] & 15) as usize);
            if class > 1 || n > 3 {
                return Err(Error::Invalid("Huffman table"));
            }
            let counts: &[u8; 16] = s[1..17].try_into().unwrap();
            let total: usize = counts.iter().map(|&c| c as usize).sum();
            if total > 256 || s.len() < 17 + total {
                return Err(Error::Invalid("Huffman table"));
            }
            let t =
                Huffman::new(counts, &s[17..17 + total]).ok_or(Error::Invalid("Huffman table"))?;
            if class == 0 {
                self.dc[n] = Some(t);
            } else {
                self.ac[n] = Some(t);
            }
            s = &s[17 + total..];
        }
        Ok(())
    }

    fn frame_header(&mut self, s: &[u8], progressive: bool) -> Result<(), Error> {
        if self.framed {
            return Err(Error::Invalid("a second frame"));
        }
        if s.len() < 6 || s.len() != 6 + 3 * s[5] as usize {
            return Err(Error::Invalid("frame header"));
        }
        if s[0] != 8 {
            return Err(Error::Unsupported("more than 8 bits a sample"));
        }
        let (height, width, n) = (be16(s, 1), be16(s, 3), s[5] as usize);
        if width == 0 {
            return Err(Error::Invalid("picture size"));
        }
        if height == 0 {
            return Err(Error::Unsupported("the height is given after the picture"));
        }
        if !matches!(n, 1 | 3 | 4) {
            return Err(Error::Unsupported("the number of colour channels"));
        }
        let mut comps: Vec<Component> = Vec::with_capacity(n);
        for c in s[6..].as_chunks::<3>().0 {
            let (mut h, mut v) = ((c[1] >> 4) as usize, (c[1] & 15) as usize);
            if !(1..=4).contains(&h) || !(1..=4).contains(&v) || c[2] > 3 {
                return Err(Error::Invalid("frame header"));
            }
            if comps.iter().any(|x| x.id == c[0]) {
                return Err(Error::Invalid("frame header"));
            }
            if n == 1 {
                // The factors of a lone channel have no meaning: its scans go block by block.
                (h, v) = (1, 1);
            }
            comps.push(Component {
                id: c[0],
                h,
                v,
                tq: c[2] as usize,
                quant: None,
                width: 0,
                height: 0,
                stride: 0,
                rows: 0,
                pred: 0,
            });
        }
        let hmax = comps.iter().map(|c| c.h).max().unwrap_or(1);
        let vmax = comps.iter().map(|c| c.v).max().unwrap_or(1);
        if comps.iter().any(|c| hmax % c.h != 0 || vmax % c.v != 0) {
            return Err(Error::Unsupported("the chroma subsampling"));
        }
        let (units_x, units_y) = (width.div_ceil(8 * hmax), height.div_ceil(8 * vmax));
        for c in &mut comps {
            c.width = (width * c.h).div_ceil(hmax);
            c.height = (height * c.v).div_ceil(vmax);
            c.stride = units_x * c.h;
            c.rows = units_y * c.v;
        }
        self.framed = true;
        self.frame = Some(Frame {
            width,
            height,
            progressive,
            comps,
            hmax,
            vmax,
            units_x,
            units_y,
        });
        Ok(())
    }

    fn info(&self) -> Option<Info> {
        let f = self.frame.as_ref()?;
        Some(Info {
            width: f.width as u32,
            height: f.height as u32,
            components: f.comps.len() as u8,
            progressive: f.progressive,
            orientation: self.orientation,
        })
    }

    fn colour(&self) -> Colour {
        let Some(f) = self.frame.as_ref() else {
            return Colour::Grey;
        };
        match f.comps.len() {
            1 => Colour::Grey,
            3 => match self.adobe {
                Some(0) => Colour::Rgb,
                Some(_) => Colour::YCbCr,
                None if self.jfif => Colour::YCbCr,
                None if f.comps.iter().map(|c| c.id).eq(*b"RGB") => Colour::Rgb,
                None => Colour::YCbCr,
            },
            _ => match self.adobe {
                Some(2) => Colour::Ycck,
                _ => Colour::Cmyk,
            },
        }
    }
}

/// The orientation tag of an EXIF block (a small TIFF file).
fn orientation(t: &[u8]) -> Option<u8> {
    let le = match t.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let u16_at = |at: usize| -> Option<u16> {
        let b: [u8; 2] = t.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if le {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    };
    let u32_at = |at: usize| -> Option<u32> {
        let b: [u8; 4] = t.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    };
    let dir = u32_at(4)? as usize;
    for i in 0..u16_at(dir)? as usize {
        let e = dir.checked_add(2 + 12 * i)?;
        if u16_at(e)? == 0x0112 {
            // One 16-bit number, kept in the entry itself.
            let v = u16_at(e.checked_add(8)?)?;
            return (u16_at(e + 2)? == 3 && (1..=8).contains(&v)).then_some(v as u8);
        }
    }
    None
}

/// Reads the header only: the size and the orientation, without decoding anything.
pub fn read_info(data: &[u8]) -> Result<Info, Error> {
    let mut r = Reader::new(data)?;
    // The orientation comes before the first scan, wherever the frame header is.
    r.next_scan()?;
    r.info().ok_or(Error::Invalid("no picture"))
}

/// Decodes the picture, handing each row to `sink` top to bottom as `(y, pixels)` (opaque
/// `0xFFRRGGBB`, `width` of them). On an error some rows may have been delivered already: the
/// caller drops what it made of them.
pub fn decode_rows<F: FnMut(u32, &[u32])>(
    data: &[u8],
    limits: Limits,
    mut sink: F,
) -> Result<Info, Error> {
    let mut r = Reader::new(data)?;
    let first = r.next_scan()?.ok_or(Error::Invalid("no picture data"))?;
    let info = r.info().ok_or(Error::Invalid("no picture"))?;
    if info.width > MAX_SIDE
        || info.height > MAX_SIDE
        || info.width as u64 * info.height as u64 > limits.max_pixels
    {
        return Err(Error::TooLarge);
    }
    let colour = r.colour();
    let mut frame = r.frame.take().ok_or(Error::Invalid("no picture"))?;
    let scan = scan::Scan::parse(first, &frame)?;
    if !frame.progressive && scan.comps.len() == frame.comps.len() {
        // Everything in one scan: rows come out as blocks go in.
        let mut out = Output::new(&frame, colour);
        let mut coder = scan::Coder::new(&r, &mut frame, &scan)?;
        for row in 0..frame.units_y {
            coder.unit_row(&mut frame, &mut out, row)?;
            out.emit(&frame, row + 1, &mut sink);
        }
        return Ok(info);
    }
    let blocks: u64 = frame.comps.iter().map(|c| (c.stride * c.rows) as u64).sum();
    if blocks * 128 > limits.max_memory {
        return Err(Error::TooLarge);
    }
    let mut coefs: Vec<Vec<[i16; 64]>> = Vec::new();
    for c in &frame.comps {
        let mut v = Vec::new();
        v.try_reserve_exact(c.stride * c.rows)
            .map_err(|_| Error::TooLarge)?;
        v.resize(c.stride * c.rows, [0i16; 64]);
        coefs.push(v);
    }
    let mut next = Some(first);
    let mut scans = 0;
    let mut done = scan::Progress::new(frame.comps.len());
    while let Some(header) = next {
        scans += 1;
        if scans > MAX_SCANS {
            return Err(Error::Unsupported("too many scans"));
        }
        let scan = scan::Scan::parse(header, &frame)?;
        done.check(&scan, frame.progressive)?;
        let mut coder = scan::Coder::new(&r, &mut frame, &scan)?;
        coder.whole(&mut frame, &scan, &mut coefs)?;
        r.at = coder.end();
        next = match r.next_scan() {
            Ok(n) => n,
            // Without its last marker a sequential picture that is all there is whole.
            Err(Error::Truncated) if !frame.progressive && done.complete() => None,
            Err(e) => return Err(e),
        };
    }
    if !done.complete() {
        return Err(Error::Invalid("a colour channel is missing"));
    }
    let mut out = Output::new(&frame, colour);
    for row in 0..frame.units_y {
        for (i, c) in frame.comps.iter().enumerate() {
            let quant = c.quant.ok_or(Error::Invalid("quantization table"))?;
            for by in row * c.v..(row + 1) * c.v {
                for bx in 0..c.stride {
                    out.block(i, bx, by, &coefs[i][by * c.stride + bx], &quant, 63);
                }
            }
        }
        out.emit(&frame, row + 1, &mut sink);
    }
    Ok(info)
}

/// Decodes the whole picture into memory.
pub fn decode(data: &[u8], limits: Limits) -> Result<(Info, Vec<u32>), Error> {
    let mut px = Vec::new();
    let info = decode_rows(data, limits, |_, row| px.extend_from_slice(row))?;
    Ok((info, px))
}
