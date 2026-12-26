//! # sora-wallpaper — what is behind the windows
//!
//! The built-in wallpapers, drawn by code at any size ([`builtin`]: nothing to load, sharp on
//! every screen, a light and a dark version each), and the user's pictures ([`picture`]: PNG and
//! JPEG, made to cover the screen while they are decoded, so the whole picture is never in
//! memory).
//!
//! Pure (`no_std` + `alloc`, no syscalls): the window manager draws the built-in ones, the
//! compositor's loader thread and Settings' thumbnails read the pictures. Names are those of
//! [`sora_proto::Settings::wallpaper`].
#![no_std]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod drawings;
mod maths;
mod paint;
#[cfg(test)]
mod tests;

use alloc::string::String;
use alloc::vec::Vec;

use sora_gfx::resample::Resampler;
use sora_gfx::{Size, Surface};

/// Most pixels of a picture (an 8K photo has 33 million).
pub const MAX_PIXELS: u64 = 64 << 20;
/// Largest file read: a 16-bit PNG of 6016 × 3384 is about 60 MiB.
pub const MAX_FILE: u64 = 96 << 20;

/// Why a picture cannot be shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Neither PNG nor JPEG.
    Unknown,
    /// A PNG file that cannot be read.
    Png(sora_png::Error),
    /// A JPEG file that cannot be read.
    Jpeg(sora_jpeg::Error),
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::Unknown => f.write_str("neither a PNG nor a JPEG picture"),
            Error::Png(e) => e.fmt(f),
            Error::Jpeg(e) => e.fmt(f),
        }
    }
}

/// The built-in wallpaper `id` (one of [`sora_proto::BUILTIN_WALLPAPERS`]; another name gives
/// the first) at `size`, in its dark or its light version. The same every time, opaque.
pub fn builtin(id: &str, size: Size, dark: bool) -> Surface<'static> {
    let size = Size::new(
        size.w.clamp(1, sora_gfx::MAX_DIM),
        size.h.clamp(1, sora_gfx::MAX_DIM),
    );
    match id {
        "horizon" => drawings::horizon(size, dark),
        "nebula" => drawings::nebula(size, dark),
        "atom" => drawings::atom(size, dark),
        "aurora" => drawings::aurora(size, dark),
        "oxide" => drawings::oxide(size, dark),
        _ => drawings::orbit(size, dark),
    }
}

/// The order wallpapers are shown in: by name, capitals and small letters alike.
pub fn by_name(a: &str, b: &str) -> core::cmp::Ordering {
    let small = |s: &str| -> Vec<char> { s.chars().flat_map(char::to_lowercase).collect() };
    small(a).cmp(&small(b)).then_with(|| a.cmp(b))
}

/// What to call wallpaper `name`: "Horizon", or a picture's file name without its ending.
pub fn title(name: &str) -> String {
    if let Some(file) = sora_proto::wallpaper_picture(name) {
        return String::from(file.rsplit_once('.').map_or(file, |(stem, _)| stem));
    }
    let mut c = name.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// A picture's size as it is to be seen (turned as the camera was held), from its header.
pub fn picture_size(data: &[u8]) -> Result<(u32, u32), Error> {
    if data.starts_with(&sora_png::SIGNATURE) {
        let i = sora_png::read_info(data).map_err(Error::Png)?;
        return Ok((i.width, i.height));
    }
    if sora_jpeg::is_jpeg(data) {
        let i = sora_jpeg::read_info(data).map_err(Error::Jpeg)?;
        return Ok(if i.orientation >= 5 {
            (i.height, i.width)
        } else {
            (i.width, i.height)
        });
    }
    Err(Error::Unknown)
}

/// The picture in `data` (a whole PNG or JPEG file) made to cover `size`: scaled by the larger
/// of the two ratios, what does not fit cut evenly from both sides. Transparent parts show
/// `ground` (`0xFFRRGGBB`). `memory`: the most bytes it may use besides the result (only
/// interlaced PNG and progressive JPEG pictures need more than a few rows).
pub fn picture(
    data: &[u8],
    size: Size,
    ground: u32,
    memory: u64,
) -> Result<Surface<'static>, Error> {
    let mut s = if data.starts_with(&sora_png::SIGNATURE) {
        let i = sora_png::read_info(data).map_err(Error::Png)?;
        let pixels = i.width as u64 * i.height as u64;
        if pixels > MAX_PIXELS
            || i.width.max(i.height) > sora_png::MAX_SIDE
            || (i.interlaced && pixels * 4 > memory)
        {
            return Err(Error::Png(sora_png::Error::TooLarge));
        }
        let mut r = Resampler::cover(Size::new(i.width as i32, i.height as i32), size);
        let limits = sora_png::Limits {
            max_pixels: MAX_PIXELS,
        };
        sora_png::decode_rows(data, limits, |_, row| r.push_row(row)).map_err(Error::Png)?;
        r.finish()
    } else if sora_jpeg::is_jpeg(data) {
        let i = sora_jpeg::read_info(data).map_err(Error::Jpeg)?;
        if i.width as u64 * i.height as u64 > MAX_PIXELS
            || i.width.max(i.height) > sora_jpeg::MAX_SIDE
        {
            return Err(Error::Jpeg(sora_jpeg::Error::TooLarge));
        }
        // A picture on its side is scaled lying down and turned after.
        let lying = if i.orientation >= 5 {
            Size::new(size.h, size.w)
        } else {
            size
        };
        let mut r = Resampler::cover(Size::new(i.width as i32, i.height as i32), lying);
        let limits = sora_jpeg::Limits {
            max_pixels: MAX_PIXELS,
            max_memory: memory,
        };
        sora_jpeg::decode_rows(data, limits, |_, row| r.push_row(row)).map_err(Error::Jpeg)?;
        turned(r.finish(), i.orientation)
    } else {
        return Err(Error::Unknown);
    };
    for p in s.pixels_mut() {
        if *p >> 24 != 255 {
            *p = sora_gfx::blend_over(ground | 0xff00_0000, *p);
        }
    }
    Ok(s)
}

/// `s` turned as the EXIF orientation `o` says (see [`sora_jpeg::Info::orientation`]).
fn turned(mut s: Surface<'static>, o: u8) -> Surface<'static> {
    let (w, h) = (s.width() as usize, s.height() as usize);
    match o {
        2 => s.pixels_mut().chunks_mut(w).for_each(<[u32]>::reverse),
        3 => s.pixels_mut().reverse(),
        4 => {
            s.pixels_mut().reverse();
            s.pixels_mut().chunks_mut(w).for_each(<[u32]>::reverse);
        }
        5..=8 => {
            let mut t = Surface::new(h as i32, w as i32);
            let from: Vec<&[u32]> = s.pixels().chunks(w).collect();
            // By blocks of columns: a column at a time would miss the cache on every pixel.
            const N: usize = 16;
            for (part, rows) in t.pixels_mut().chunks_mut(h * N).enumerate() {
                for (x, _) in from.iter().enumerate() {
                    let src = if matches!(o, 5 | 8) {
                        from[x]
                    } else {
                        from[h - 1 - x]
                    };
                    for (k, row) in rows.chunks_mut(h).enumerate() {
                        let y = part * N + k;
                        row[x] = src[if matches!(o, 5 | 6) { y } else { w - 1 - y }];
                    }
                }
            }
            return t;
        }
        _ => {}
    }
    s
}
