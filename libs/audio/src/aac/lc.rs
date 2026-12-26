//! The decoder of frames: 1024 lines of a spectrum for each channel ("long"), or 8 times 128
//! ("short"), as Huffman codes scaled by band, back to 1024 samples.

use alloc::boxed::Box;
use alloc::vec::Vec;

use super::bits::Bits;
use super::huffman::Book;
use super::imdct::Imdct;
use super::tables;
use crate::{Error, Result, math, two};

/// Samples of a channel in a frame.
pub const FRAME: usize = 1024;

pub const RATES: [u32; 13] = [
    96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
];

/// How a frame's windows go: long ones, one before short ones, eight short ones, one after them.
const START: u8 = 1;
const SHORT: u8 = 2;
const STOP: u8 = 3;

/// Books that are none: silence, noise, and two for what the left channel has, turned or not.
const SILENCE: u8 = 0;
const NOISE: u8 = 13;
const TURNED: u8 = 14;
const LEFT: u8 = 15;

/// The largest value, and the largest pulse on top of it.
const LARGEST: usize = 8191 + 15;
/// Bands of a window, at most (51 at 32 kHz).
const BANDS: usize = 64;
const CHANNELS: usize = 8;

/// How the lines of a channel are laid out.
#[derive(Clone, Copy, Default)]
struct Layout {
    windows: u8,
    /// Of the window: 0 a sine, 1 Kaiser-Bessel.
    shape: u8,
    bands: usize,
    /// Neighbouring short windows that share their scales, and how many each group has.
    groups: usize,
    lens: [u8; 8],
}

impl Layout {
    fn short(&self) -> bool {
        self.windows == SHORT
    }

    /// The place of each window: its group and its first line.
    fn windows(&self) -> impl Iterator<Item = (usize, usize)> + use<> {
        let (lens, groups) = (self.lens, self.groups);
        (0..groups)
            .flat_map(move |g| (0..lens[g]).map(move |_| g))
            .enumerate()
            .map(|(w, g)| (g, w * 128))
    }
}

/// Temporal noise shaping: a filter over the lines of `bands` bands.
#[derive(Clone, Copy, Default)]
struct Filter {
    bands: u8,
    order: usize,
    down: bool,
    /// As reflections.
    by: [f32; 12],
}

/// One channel's spectrum.
struct Channel {
    layout: Layout,
    /// By group and band: its book, and its scale, direction or loudness.
    books: [[u8; BANDS]; 8],
    scales: [[i32; BANDS]; 8],
    values: [i32; FRAME],
    lines: [f32; FRAME],
    /// By window.
    filters: [[Filter; 3]; 8],
}

/// What a channel keeps from one frame to the next.
struct Kept {
    overlap: [f32; FRAME],
    shape: u8,
    sound: [f32; FRAME],
}

pub struct Decoder {
    rate: usize,
    scale_book: Book,
    books: Vec<Book>,
    /// Whole numbers to the power of 4/3; and 2 to the power of (it - 100) / 4.
    pow43: Vec<f32>,
    gains: Vec<f32>,
    /// The first half of the windows, by shape.
    long: [Vec<f32>; 2],
    short: [Vec<f32>; 2],
    long_blocks: Imdct,
    short_blocks: Imdct,
    /// The channels of an element: one or two.
    now: [Box<Channel>; 2],
    kept: Vec<Box<Kept>>,
    seed: u32,
}

fn sine(n: usize) -> Vec<f32> {
    let step = math::PI / (2 * n) as f64;
    (0..n)
        .map(|i| math::sin(step * (i as f64 + 0.5)) as f32)
        .collect()
}

/// Kaiser and Bessel's, of `2 * n`.
fn kaiser(n: usize, alpha: f64) -> Vec<f32> {
    let middle = n as f64 / 2.0;
    let at = |j: usize| {
        let t = (j as f64 - middle) / middle;
        math::bessel_i0(math::PI * alpha * math::sqrt(1.0 - t * t))
    };
    let total: f64 = (0..=n).map(at).sum();
    let mut sum = 0.0;
    (0..n)
        .map(|j| {
            sum += at(j);
            math::sqrt(sum / total) as f32
        })
        .collect()
}

impl Decoder {
    /// For sound of about `rate` frames per second.
    pub fn new(rate: u32) -> Decoder {
        let nearest = (0..RATES.len()).min_by_key(|i| RATES[*i].abs_diff(rate));
        let channel = || {
            Box::new(Channel {
                layout: Layout::default(),
                books: [[0; BANDS]; 8],
                scales: [[0; BANDS]; 8],
                values: [0; FRAME],
                lines: [0.0; FRAME],
                filters: [[Filter::default(); 3]; 8],
            })
        };
        Decoder {
            rate: nearest.unwrap_or(0),
            scale_book: Book::new(tables::SF_CODES.iter().copied(), &tables::SF_BITS),
            books: tables::SPECTRAL
                .iter()
                .map(|(codes, bits)| Book::new(codes.iter().map(|&c| c as u32), bits))
                .collect(),
            pow43: (0..=LARGEST)
                .map(|v| (v as f64 * math::cbrt(v as f64)) as f32)
                .collect(),
            gains: (0..256)
                .map(|s| math::exp2_quarter(s - 100) as f32)
                .collect(),
            long: [sine(FRAME), kaiser(FRAME, 4.0)],
            short: [sine(128), kaiser(128, 6.0)],
            long_blocks: Imdct::new(2 * FRAME),
            short_blocks: Imdct::new(256),
            now: [channel(), channel()],
            kept: Vec::new(),
            seed: 0x1f2e_3d4c,
        }
    }

    /// Forgets the frames before the next one.
    pub fn clear(&mut self) {
        self.kept.clear();
    }

    /// Where the bands of a window start.
    fn bands(&self, short: bool) -> &'static [u16] {
        let tables = if short {
            &tables::SWB_SHORT
        } else {
            &tables::SWB_LONG
        };
        tables[self.rate]
    }

    /// Appends the [`FRAME`] frames of sound of a frame to `out`.
    pub fn frame(&mut self, data: &[u8], out: &mut Vec<[f32; 2]>) -> Result<()> {
        let mut b = Bits::new(data);
        let mut channels = 0;
        while b.left() >= 3 {
            match b.read(3)? {
                // One channel, or that of very low sounds.
                0 | 3 => {
                    b.read(4)?;
                    self.channel(&mut b, 0, None)?;
                    self.sound(0, channels)?;
                    channels += 1;
                }
                1 => {
                    self.pair(&mut b)?;
                    self.sound(0, channels)?;
                    self.sound(1, channels + 1)?;
                    channels += 2;
                }
                2 => return Err(Error::Unsupported("AAC with coupled channels")),
                // Data of others.
                4 => {
                    b.read(4)?;
                    let whole = b.bit()?;
                    let n = match b.read(8)? {
                        255 => 255 + b.read(8)?,
                        n => n,
                    };
                    if whole {
                        b.align();
                    }
                    b.skip(8 * n as usize)?;
                }
                5 => return Err(Error::Unsupported("AAC with channels of its own")),
                // What fills up a frame; the high half of HE-AAC is here.
                6 => {
                    let n = match b.read(4)? {
                        15 => 14 + b.read(8)?,
                        n => n,
                    };
                    b.skip(8 * n as usize)?;
                }
                _ => break,
            }
        }
        // The middle comes first, and the very low last: in the order of WAV files.
        let order: &[usize] = match channels {
            0 => return Err(Error::Damaged("a frame without channels")),
            1 => &[0],
            2 => &[0, 1],
            3 => &[1, 2, 0],
            4 => &[1, 2, 0, 3],
            5 => &[1, 2, 0, 3, 4],
            6 => &[1, 2, 0, 5, 3, 4],
            _ => &[1, 2, 0, 7, 3, 4, 5, 6],
        };
        let kept = &self.kept;
        let at = |c: usize, i: usize| {
            order
                .get(c)
                .and_then(|c| kept.get(*c))
                .map_or(0.0, |k| k.sound[i])
        };
        // One behind, as WAV has none like it: half on each side.
        let n = if channels == 4 { 5 } else { channels };
        let place = |c: usize| if channels == 4 { c.min(3) } else { c };
        out.extend((0..FRAME).map(|i| two(n, |c| at(place(c), i))));
        Ok(())
    }

    fn layout(&self, b: &mut Bits) -> Result<Layout> {
        b.bit()?;
        let (windows, shape) = (b.read(2)? as u8, b.read(1)? as u8);
        let mut l = Layout {
            windows,
            shape,
            groups: 1,
            lens: [1, 0, 0, 0, 0, 0, 0, 0],
            bands: 0,
        };
        if l.short() {
            l.bands = b.read(4)? as usize;
            let together = b.read(7)?;
            for w in 0..7 {
                l.groups += usize::from(together >> (6 - w) & 1 == 0);
                l.lens[l.groups - 1] += 1;
            }
        } else {
            l.bands = b.read(6)? as usize;
            if b.bit()? {
                return Err(Error::Unsupported("AAC with prediction"));
            }
        }
        if l.bands >= self.bands(l.short()).len() {
            return Err(Error::Damaged("more bands than there are"));
        }
        Ok(l)
    }

    /// Reads the lines of a channel into `now[c]`.
    fn channel(&mut self, b: &mut Bits, c: usize, common: Option<Layout>) -> Result<()> {
        let gain = b.read(8)? as i32;
        let l = match common {
            Some(l) => l,
            None => self.layout(b)?,
        };
        let short = l.short();
        let places = self.bands(short);
        let ch = &mut *self.now[c];
        ch.layout = l;
        // The books, in runs of bands.
        let (bits, most) = if short { (3, 7) } else { (5, 31) };
        for books in &mut ch.books[..l.groups] {
            let mut k = 0;
            while k < l.bands {
                let book = b.read(4)? as u8;
                let mut n = 0;
                loop {
                    let more = b.read(bits)? as usize;
                    n += more;
                    if more != most {
                        break;
                    }
                }
                let run = books[..l.bands].get_mut(k..k + n);
                if book == 12 {
                    return Err(Error::Damaged("no such book"));
                }
                run.ok_or(Error::Damaged("more bands than there are"))?
                    .fill(book);
                k += n;
            }
        }
        // The scales, each as the difference to the last of its kind.
        let (mut scale, mut direction, mut noise) = (gain, 0, None);
        for (books, scales) in ch.books[..l.groups].iter().zip(&mut ch.scales) {
            for (book, to) in books[..l.bands].iter().zip(scales) {
                *to = match *book {
                    SILENCE => 0,
                    TURNED | LEFT => {
                        direction += self.scale_book.read(b)? - 60;
                        direction
                    }
                    NOISE => {
                        let n = match noise {
                            None => gain - 90 + b.read(9)? as i32 - 256,
                            Some(n) => n + self.scale_book.read(b)? - 60,
                        };
                        noise = Some(n);
                        n
                    }
                    _ => {
                        scale += self.scale_book.read(b)? - 60;
                        if !(0..256).contains(&scale) {
                            return Err(Error::Damaged("a scale beyond the last"));
                        }
                        scale
                    }
                };
            }
        }
        // Pulses on top of a few of the lines.
        let mut pulses = [(0usize, 0i32); 4];
        let mut count = 0;
        if b.bit()? {
            count = b.read(2)? as usize + 1;
            let first = places.get(b.read(6)? as usize).filter(|_| !short);
            let mut at = *first.ok_or(Error::Damaged("a pulse without a place"))? as usize;
            for p in &mut pulses[..count] {
                at += b.read(5)? as usize;
                *p = (at, b.read(4)? as i32);
            }
        }
        ch.filters = [[Filter::default(); 3]; 8];
        if b.bit()? {
            filters(b, short, &mut ch.filters)?;
        }
        if b.bit()? {
            return Err(Error::Unsupported("AAC with gain control"));
        }

        // The values: those of a group's windows, band by band.
        ch.values.fill(0);
        let mut first = 0;
        for (books, len) in ch.books.iter().zip(l.lens).take(l.groups) {
            for (&book, place) in books[..l.bands].iter().zip(places.windows(2)) {
                if (1..=11).contains(&book) {
                    for w in first..first + len as usize {
                        let at = 128 * w;
                        let to = &mut ch.values[at + place[0] as usize..at + place[1] as usize];
                        values(&self.books[book as usize - 1], book, b, to)?;
                    }
                }
            }
            first += len as usize;
        }
        for &(at, by) in &pulses[..count] {
            let v = ch
                .values
                .get_mut(at)
                .ok_or(Error::Damaged("a pulse without a place"))?;
            *v += if *v > 0 { by } else { -by };
        }
        // What they stand for.
        ch.lines.fill(0.0);
        for (g, start) in l.windows() {
            for (k, place) in places.windows(2).enumerate().take(l.bands) {
                let band = start + place[0] as usize..start + place[1] as usize;
                let (lines, scale) = (&mut ch.lines[band.clone()], ch.scales[g][k]);
                match ch.books[g][k] {
                    1..=11 => {
                        let gain = self.gains[scale as usize & 255];
                        for (line, v) in lines.iter_mut().zip(&ch.values[band]) {
                            let size = self.pow43[(v.unsigned_abs() as usize).min(LARGEST)] * gain;
                            *line = if *v < 0 { -size } else { size };
                        }
                    }
                    NOISE => {
                        let mut power = 0.0f64;
                        for line in &mut *lines {
                            self.seed = self
                                .seed
                                .wrapping_mul(1_664_525)
                                .wrapping_add(1_013_904_223);
                            *line = self.seed as i32 as f32;
                            power += *line as f64 * *line as f64;
                        }
                        let want = math::exp2_quarter(scale.clamp(-100, 155));
                        let by = (want / math::sqrt(power.max(1.0))) as f32;
                        lines.iter_mut().for_each(|line| *line *= by);
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// Reads two channels that belong together into `now`.
    fn pair(&mut self, b: &mut Bits) -> Result<()> {
        b.read(4)?;
        let common = b.bit()?;
        if !common {
            self.channel(b, 0, None)?;
            self.channel(b, 1, None)?;
            let l = self.now[1].layout;
            let mut books = self.now[1].books[..l.groups]
                .iter()
                .flat_map(|g| &g[..l.bands]);
            // Without the same layout there are no bands of the left channel to go by.
            if books.any(|book| *book >= TURNED) {
                return Err(Error::Damaged("a direction for other bands"));
            }
        } else {
            let l = self.layout(b)?;
            // Bands that have the middle and the side.
            let mut middle = [[false; BANDS]; 8];
            let which = b.read(2)?;
            match which {
                0 => {}
                1 => {
                    for used in middle[..l.groups]
                        .iter_mut()
                        .flat_map(|g| &mut g[..l.bands])
                    {
                        *used = b.bit()?;
                    }
                }
                2 => middle = [[true; BANDS]; 8],
                _ => return Err(Error::Damaged("no such way to join channels")),
            }
            self.channel(b, 0, Some(l))?;
            self.channel(b, 1, Some(l))?;
            self.join(&l, &middle, which == 1);
        }
        Ok(())
    }

    /// Turns bands with the middle and the side, or with a direction, into left and right. If
    /// each says which (`by_band`), that also turns those with a direction around.
    fn join(&mut self, l: &Layout, middle: &[[bool; BANDS]; 8], by_band: bool) {
        let places = self.bands(l.short());
        let [left, right] = &mut self.now;
        for (g, start) in l.windows() {
            for (k, place) in places.windows(2).enumerate().take(l.bands) {
                let band = start + place[0] as usize..start + place[1] as usize;
                let (a, b) = (&mut left.lines[band.clone()], &mut right.lines[band]);
                let (book, middle) = (right.books[g][k], middle[g][k]);
                if book >= TURNED {
                    let by = math::exp2_quarter(-right.scales[g][k].clamp(-155, 100)) as f32;
                    let by = if (book == TURNED) != (middle && by_band) {
                        -by
                    } else {
                        by
                    };
                    b.iter_mut().zip(a).for_each(|(b, a)| *b = *a * by);
                } else if middle && book < NOISE && left.books[g][k] < NOISE {
                    for (a, b) in a.iter_mut().zip(b) {
                        (*a, *b) = (*a + *b, *a - *b);
                    }
                }
            }
        }
    }

    /// Shapes the noise of `now[c]` in time.
    fn shape(&mut self, c: usize) {
        let short = self.now[c].layout.short();
        let places = self.bands(short);
        let tables = if short {
            &tables::TNS_MAX_BANDS_128
        } else {
            &tables::TNS_MAX_BANDS_1024
        };
        let ch = &mut *self.now[c];
        let most = ch.layout.bands.min(tables[self.rate] as usize);
        for (w, filters) in ch
            .filters
            .iter()
            .enumerate()
            .take(if short { 8 } else { 1 })
        {
            let mut top = places.len() - 1;
            for f in filters {
                let bottom = top.saturating_sub(f.bands as usize);
                let band = 128 * w + places[bottom.min(most)] as usize
                    ..128 * w + places[top.min(most)] as usize;
                top = bottom;
                if f.order > 0 {
                    let lines = &mut ch.lines[band];
                    if f.down {
                        lines.reverse();
                    }
                    filter(lines, &f.by[..f.order]);
                    if f.down {
                        lines.reverse();
                    }
                }
            }
        }
    }

    /// Turns the lines of `now[c]` into the sound of channel `to`.
    fn sound(&mut self, c: usize, to: usize) -> Result<()> {
        if to >= CHANNELS {
            return Err(Error::Damaged("too many channels"));
        }
        self.shape(c);
        while self.kept.len() <= to {
            self.kept.push(Box::new(Kept {
                overlap: [0.0; FRAME],
                shape: 0,
                sound: [0.0; FRAME],
            }));
        }
        let (kept, l) = (&mut *self.kept[to], self.now[c].layout);
        let (before, shape) = (kept.shape as usize & 1, l.shape as usize & 1);
        let lines = &self.now[c].lines;
        let mut all = [0.0f32; 2 * FRAME];
        if l.short() {
            let mut one = [0.0f32; 256];
            for (w, lines) in lines.as_chunks::<128>().0.iter().enumerate() {
                self.short_blocks.run(lines, &mut one);
                let up = &self.short[if w == 0 { before } else { shape }];
                let down = &self.short[shape];
                let to = &mut all[448 + 128 * w..][..256];
                for i in 0..128 {
                    to[i] += one[i] * up[i];
                    to[128 + i] += one[128 + i] * down[127 - i];
                }
            }
        } else {
            self.long_blocks.run(lines, &mut all);
            let (up, down) = all.split_at_mut(FRAME);
            // Next to short windows there is as little overlap as those have.
            if l.windows == STOP {
                up[..448].fill(0.0);
                up[448..576]
                    .iter_mut()
                    .zip(&self.short[before])
                    .for_each(|(v, w)| *v *= w);
            } else {
                up.iter_mut()
                    .zip(&self.long[before])
                    .for_each(|(v, w)| *v *= w);
            }
            if l.windows == START {
                down[448..576]
                    .iter_mut()
                    .zip(self.short[shape].iter().rev())
                    .for_each(|(v, w)| *v *= w);
                down[576..].fill(0.0);
            } else {
                down.iter_mut()
                    .zip(self.long[shape].iter().rev())
                    .for_each(|(v, w)| *v *= w);
            }
        }
        let (now, next) = all.split_at(FRAME);
        for (to, (a, b)) in kept.sound.iter_mut().zip(now.iter().zip(&kept.overlap)) {
            *to = (a + b) * (1.0 / 32768.0);
        }
        kept.overlap.copy_from_slice(next);
        kept.shape = l.shape;
        Ok(())
    }
}

/// Reads the filters of a channel, by window.
fn filters(b: &mut Bits, short: bool, to: &mut [[Filter; 3]; 8]) -> Result<()> {
    let (windows, bits, most) = if short {
        (8, [1, 4, 3], 7)
    } else {
        (1, [2, 6, 5], 12)
    };
    for filters in &mut to[..windows] {
        let n = b.read(bits[0])? as usize;
        if n == 0 {
            continue;
        }
        let fine = b.read(1)? + 3;
        for f in &mut filters[..n] {
            f.bands = b.read(bits[1])? as u8;
            f.order = b.read(bits[2])? as usize;
            if f.order > most {
                return Err(Error::Damaged("a filter that is too long"));
            }
            if f.order == 0 {
                continue;
            }
            f.down = b.bit()?;
            let width = fine - b.read(1)?;
            let half = (1 << (fine - 1)) as f64;
            for by in &mut f.by[..f.order] {
                let v = b.read(width as usize)? as i32;
                let v = (v << (32 - width) >> (32 - width)) as f64;
                let steps = if v < 0.0 { half + 0.5 } else { half - 0.5 };
                *by = math::sin(v * math::PI / 2.0 / steps) as f32;
            }
        }
    }
    Ok(())
}

/// Takes from each line what those before it say of it; `by` are reflections.
fn filter(lines: &mut [f32], by: &[f32]) {
    let mut factors = [0.0f32; 12];
    for (i, &r) in by.iter().enumerate() {
        for j in 0..i.div_ceil(2) {
            let (a, b) = (factors[j], factors[i - 1 - j]);
            factors[j] = a + r * b;
            factors[i - 1 - j] = b + r * a;
        }
        factors[i] = r;
    }
    for at in 0..lines.len() {
        let (before, rest) = lines.split_at_mut(at);
        let sum: f32 = before
            .iter()
            .rev()
            .zip(&factors[..by.len()])
            .map(|(v, f)| v * f)
            .sum();
        rest[0] -= sum;
    }
}

/// Reads the values of a band, which are as many as a multiple of four.
fn values(codes: &Book, book: u8, b: &mut Bits, out: &mut [i32]) -> Result<()> {
    // How many a code has, how many different ones, and the least; without signs if that is 0.
    let (n, kinds, least) = match book {
        1 | 2 => (4, 3, -1),
        3 | 4 => (4, 3, 0),
        5 | 6 => (2, 9, -4),
        7 | 8 => (2, 8, 0),
        9 | 10 => (2, 13, 0),
        _ => (2, 17, 0),
    };
    for to in out.chunks_exact_mut(n) {
        let mut code = codes.read(b)?;
        for v in to.iter_mut().rev() {
            *v = code % kinds + least;
            code /= kinds;
        }
        if least < 0 {
            continue;
        }
        for v in &mut *to {
            if *v != 0 && b.bit()? {
                *v = -*v;
            }
        }
        if book == 11 {
            // Larger ones say how many bits they have.
            for v in to.iter_mut().filter(|v| v.abs() == 16) {
                let mut bits = 4;
                while b.bit()? {
                    bits += 1;
                    if bits > 12 {
                        return Err(Error::Damaged("a value that is too large"));
                    }
                }
                let size = (1 << bits) + b.read(bits)? as i32;
                *v = if *v < 0 { -size } else { size };
            }
        }
    }
    Ok(())
}
