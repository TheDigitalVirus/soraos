//! Layer III: 576 lines of a spectrum for each channel ("granule"), as Huffman codes scaled by
//! band, turned into 18 samples of each of 32 bands.

use alloc::vec::Vec;

use super::Bits;
use super::header::Header;
use super::tables::*;

/// How one channel of a granule is stored.
pub struct Granule {
    /// Bits of its scale factors and codes.
    len: usize,
    /// Pairs of values with codes of the large tables.
    pairs: usize,
    gain: u8,
    /// How many bits the scale factors have.
    packing: usize,
    /// 0: long; 1: start of short ones; 2: three short; 3: end of short ones.
    window: u8,
    /// Short, but for the two (or so) lowest bands.
    mixed: bool,
    bands: &'static [u8],
    long: usize,
    short: usize,
    /// The table of each of three regions, and how many bands they have.
    tables: [u8; 3],
    regions: [u8; 3],
    window_gains: [u8; 3],
    /// More gain for the highest bands; the scale factors in steps of 3 dB, not 1.5; and which
    /// table the values of 0 or 1 have.
    emphasis: bool,
    coarse: u8,
    ones: bool,
    /// The groups of scale factors that are those of the granule before it.
    same: u8,
}

pub struct Side {
    /// How many bytes before this frame its data starts.
    pub back: usize,
    /// By granule, and in it by channel.
    pub granules: Vec<Granule>,
}

pub fn side_info(r: &mut Bits, h: &Header) -> Option<Side> {
    let mut count = h.channels;
    let (back, mut same);
    if h.one {
        count *= 2;
        back = r.get(9) as usize;
        same = r.get(7 + count);
    } else {
        back = (r.get(8 + count) >> count) as usize;
        same = 0;
    }
    let mut sum = 0;
    let mut granules = Vec::with_capacity(count);
    for _ in 0..count {
        if h.channels == 1 {
            same <<= 4;
        }
        let len = r.get(12) as usize;
        sum += len;
        let pairs = r.get(9) as usize;
        let gain = r.get(8) as u8;
        let packing = r.get(if h.one { 4 } else { 9 }) as usize;
        let (mut window, mut mixed, mut window_gains) = (0, false, [0; 3]);
        let (mut bands, mut long, mut short) = (&LONG[h.bands][..], 22, 0);
        let (tables, regions);
        if r.get(1) == 1 {
            window = r.get(2) as u8;
            mixed = r.get(1) == 1;
            if window == 0 {
                return None;
            }
            let mut first = 7;
            if window == 2 {
                same &= 0x0f0f;
                if mixed {
                    (bands, long, short) = (&MIXED[h.bands], if h.one { 8 } else { 6 }, 30);
                } else {
                    (bands, long, short) = (&SHORT[h.bands], 0, 39);
                    first = 8;
                }
            }
            tables = [r.get(5) as u8, r.get(5) as u8, 0];
            regions = [first, 255, 0];
            window_gains = [(); 3].map(|()| r.get(3) as u8);
        } else {
            tables = [(); 3].map(|()| r.get(5) as u8);
            regions = [r.get(4) as u8, r.get(3) as u8, 255];
        }
        let emphasis = if h.one { r.get(1) == 1 } else { packing >= 500 };
        let (coarse, ones) = (r.get(1) as u8, r.get(1) == 1);
        granules.push(Granule {
            len,
            pairs,
            gain,
            packing,
            window,
            mixed,
            bands,
            long,
            short,
            tables,
            regions,
            window_gains,
            emphasis,
            coarse,
            ones,
            same: (same >> 12 & 15) as u8,
        });
        same <<= 4;
    }
    let room = r.end + back * 8;
    let right = r.at <= r.end && sum + r.at <= room && granules.iter().all(|g| g.pairs <= 288);
    right.then_some(Side { back, granules })
}

/// `y` divided by two to the power of a quarter of `quarters`.
fn quieter(mut y: f32, mut quarters: i32) -> f32 {
    /// Of 2 to the power of -30.
    const PARTS: [f32; 4] = [
        9.313_225_7e-10,
        7.831_458e-10,
        6.585_445e-10,
        5.537_677_2e-10,
    ];
    loop {
        let e = quarters.min(120);
        y *= PARTS[(e & 3) as usize] * (1 << 30 >> (e >> 2)) as f32;
        quarters -= e;
        if quarters <= 0 {
            return y;
        }
    }
}

/// Reads the scale factors of a channel into `scales`, as gains. `places` keeps them as they are:
/// for the next granule, and as the directions of bands that only have one.
fn scale_factors(
    r: &mut Bits,
    h: &Header,
    g: &Granule,
    second: bool,
    places: &mut [u8; 40],
) -> [f32; 40] {
    let mut counts = &PARTITIONS[(g.short > 0) as usize + (g.long == 0) as usize][..];
    let mut sizes = [0; 4];
    let mut same = g.same as i32;
    if h.one {
        const SIZES: [u8; 16] = [0, 1, 2, 3, 12, 5, 6, 7, 9, 10, 11, 13, 14, 15, 18, 19];
        let s = SIZES[g.packing & 15] as usize;
        sizes = [s >> 2, s >> 2, s & 3, s & 3];
    } else {
        const PARTS: [[i32; 4]; 6] = [
            [5, 5, 4, 4],
            [5, 5, 4, 1],
            [4, 3, 1, 1],
            [5, 6, 6, 1],
            [4, 4, 4, 1],
            [4, 3, 1, 1],
        ];
        let direction = h.direction && second;
        let mut left = g.packing as i32 >> direction as i32;
        let mut k = if direction { 3 } else { 0 };
        while let Some(parts) = PARTS.get(k).filter(|_| left >= 0) {
            let mut below = 1;
            for i in (0..4).rev() {
                sizes[i] = (left / below % parts[i]) as usize;
                below *= parts[i];
            }
            left -= below;
            k += 1;
        }
        counts = &counts[4 * k..];
        same = -16;
    }
    let mut factors = [0u8; 40];
    let mut at = 0;
    for (&n, bits) in counts.iter().zip(sizes) {
        let n = n as usize;
        if n == 0 {
            break;
        }
        if same & 8 != 0 {
            factors[at..at + n].copy_from_slice(&places[at..at + n]);
        } else {
            // In MPEG 2 the largest number says that there is no direction.
            let none = if same < 0 && bits > 0 {
                (1 << bits) - 1
            } else {
                u32::MAX
            };
            for k in at..at + n {
                let v = r.get(bits);
                places[k] = if v == none { 255 } else { v as u8 };
                factors[k] = v as u8;
            }
        }
        at += n;
        same *= 2;
    }
    factors[at..].fill(0);

    let step = g.coarse + 1;
    if g.short > 0 {
        for (i, f) in factors[g.long..g.long + g.short].iter_mut().enumerate() {
            *f += g.window_gains[i % 3] << (3 - step);
        }
    } else if g.emphasis {
        for (f, more) in factors[11..].iter_mut().zip([1, 1, 1, 1, 2, 2, 3, 3, 3, 2]) {
            *f += more;
        }
    }
    // The middle and the side are each the square root of two too large.
    let gain = g.gain as i32 - 214 - if h.middle_side { 2 } else { 0 };
    // From 2 to the power of 11, so that nothing gets larger.
    let gain = quieter(2048.0, 44 - gain);
    let mut scales = [0.0; 40];
    for (s, f) in scales.iter_mut().zip(&factors[..g.long + g.short]) {
        *s = quieter(gain, (*f as i32) << step);
    }
    scales
}

/// The next 32 bits, for codes.
struct Codes<'a> {
    data: &'a [u8],
    next: usize,
    word: u32,
    /// Where in the word the next byte goes; negative: there is no room for it yet.
    empty: i32,
}

impl<'a> Codes<'a> {
    fn new(r: &Bits<'a>) -> Codes<'a> {
        let mut c = Codes {
            data: r.data,
            next: r.at / 8,
            word: 0,
            empty: 24,
        };
        c.fill();
        c.take(r.at as u32 % 8);
        c
    }

    #[inline]
    fn fill(&mut self) {
        while self.empty >= 0 {
            self.word |= (self.data.get(self.next).copied().unwrap_or(0) as u32) << self.empty;
            self.next += 1;
            self.empty -= 8;
        }
    }

    #[inline]
    fn peek(&self, n: u32) -> usize {
        self.word.checked_shr(32 - n).unwrap_or(0) as usize
    }

    #[inline]
    fn take(&mut self, n: u32) {
        self.word <<= n;
        self.empty += n as i32;
    }

    /// Takes a sign.
    #[inline]
    fn signed(&mut self, v: f32) -> f32 {
        let v = if self.word >> 31 == 1 { -v } else { v };
        self.take(1);
        v
    }

    fn at(&self) -> usize {
        (self.next as i64 * 8 - 24 + self.empty as i64) as usize
    }
}

/// A whole number to the power of 4/3.
fn pow43(x: usize) -> f32 {
    if let Some(&p) = POW43.get(x) {
        return p;
    }
    // From the nearest one that a multiple of 64 leads to, by the first terms of the series.
    let (x, factor) = if x < 1024 { (x << 3, 16.0) } else { (x, 256.0) };
    let near = (x + 32) >> 6;
    let off = (x as f32 - (near << 6) as f32) / (near << 6) as f32;
    let p = POW43.get(near).copied().unwrap_or(0.0);
    p * (1.0 + off * (4.0 / 3.0 + off * (2.0 / 9.0))) * factor
}

/// Reads the lines of a channel, up to bit `end`.
fn lines(r: &mut Bits, g: &Granule, scales: &[f32; 40], end: usize, out: &mut [f32; 576]) {
    let mut c = Codes::new(r);
    let mut bands = g
        .bands
        .iter()
        .zip(scales)
        .take_while(|b| *b.0 > 0)
        .map(|(n, s)| (*n as usize / 2, *s));
    let mut at = 0;
    let mut left = g.pairs;
    // Pairs that the current band still has.
    let (mut here, mut scale) = (0, 0.0);
    for (&table, &count) in g.tables.iter().zip(&g.regions) {
        let book = &BOOKS[BOOK_STARTS[table as usize & 31] as usize..];
        let more = MORE_BITS[table as usize & 31] as u32;
        for _ in 0..count as usize + 1 {
            if left == 0 {
                break;
            }
            let Some(band) = bands.next() else { return };
            (here, scale) = band;
            for _ in 0..here.min(left) {
                // One that ends too soon is damaged; the rest of it is silent.
                if c.at() >= end {
                    return;
                }
                let mut bits = 5;
                let mut code = book[c.peek(bits)] as i32;
                while code < 0 {
                    c.take(bits);
                    bits = code as u32 & 7;
                    code = book
                        .get(c.peek(bits) + (-(code >> 3)) as usize)
                        .copied()
                        .unwrap_or(0) as i32;
                }
                c.take(code as u32 >> 8);
                for k in 0..2 {
                    let mut v = (code >> (4 * k) & 15) as usize;
                    if v == 15 && more > 0 {
                        v += c.peek(more);
                        c.take(more);
                        c.fill();
                    }
                    if v > 0 {
                        out[at + k] = c.signed(pow43(v) * scale);
                    }
                }
                c.fill();
                at += 2;
                here -= 1;
                left -= 1;
            }
        }
    }
    // Then by fours, of -1, 0 or 1, as long as there are bits.
    let book = if g.ones { &FOURS_B[..] } else { &FOURS_A };
    'fours: loop {
        let mut code = book[c.peek(4)] as u32;
        if code & 8 == 0 {
            let more = ((c.word << 4) >> (32 - (code & 3))) as usize;
            code = book.get((code >> 3) as usize + more).copied().unwrap_or(0) as u32;
        }
        c.take(code & 7);
        if c.at() > end {
            break;
        }
        for k in 0..4 {
            if k % 2 == 0 {
                if here == 0 {
                    let Some(band) = bands.next() else {
                        break 'fours;
                    };
                    (here, scale) = band;
                }
                here -= 1;
            }
            if code & 128 >> k != 0 {
                out[at + k] = c.signed(scale);
            }
        }
        c.fill();
        at += 4;
    }
}

fn middle_side(left: &mut [f32], right: &mut [f32]) {
    for (a, b) in left.iter_mut().zip(right) {
        (*a, *b) = (*a + *b, *a - *b);
    }
}

/// Bands above the last that the right channel has have one spectrum and a direction.
fn directions(
    h: &Header,
    g: &Granule,
    half: bool,
    places: &mut [u8; 40],
    [left, right]: &mut [[f32; 576]; 2],
) {
    /// How loud it is on the left; on the right it is what is missing to 1.
    const LEFT: [f32; 7] = [
        0.0,
        0.211_324_87,
        0.366_025_4,
        0.5,
        0.633_974_6,
        0.788_675_1,
        1.0,
    ];
    let bands = &g.bands[..g.long + g.short];
    // The last band that is not zero: of each window, if all are short.
    let mut last = [-1i32; 3];
    let mut at = 0;
    for (i, &n) in bands.iter().enumerate() {
        if right[at..at + n as usize].iter().any(|v| *v != 0.0) {
            last[i % 3] = i as i32;
        }
        at += n as usize;
    }
    if g.long > 0 {
        last = [last[0].max(last[1]).max(last[2]); 3];
    }
    // The highest bands have no scale factor: they go where the ones below them go.
    let windows = if g.short > 0 { 3 } else { 1 };
    for (i, last) in last.iter().enumerate().take(windows) {
        let top = bands.len() - windows + i;
        let below = top - windows;
        let middle = if h.one { 3 } else { 0 };
        places[top] = if *last >= below as i32 {
            middle
        } else {
            places[below]
        };
    }
    let mut at = 0;
    for (i, &n) in bands.iter().enumerate() {
        let (l, r) = (
            &mut left[at..at + n as usize],
            &mut right[at..at + n as usize],
        );
        at += n as usize;
        let place = places[i] as usize;
        if i as i32 > last[i % 3] && place < if h.one { 7 } else { 64 } {
            let (a, b) = match LEFT.get(place).filter(|_| h.one) {
                Some(&a) => (a, 1.0 - a),
                None => {
                    let quiet = quieter(1.0, ((place as i32 + 1) >> 1) << half as i32);
                    if place % 2 == 1 {
                        (quiet, 1.0)
                    } else {
                        (1.0, quiet)
                    }
                }
            };
            let gain = if h.middle_side {
                core::f32::consts::SQRT_2
            } else {
                1.0
            };
            for (l, r) in l.iter_mut().zip(r) {
                (*l, *r) = (*l * a * gain, *l * b * gain);
            }
        } else if h.middle_side {
            middle_side(l, r);
        }
    }
}

/// Decodes the channels of a granule into samples of 32 bands, 18 of each: those of band `b` are
/// `lines[c][18 * b..][..18]`.
pub fn granule(
    r: &mut Bits,
    h: &Header,
    g: &[Granule],
    places: &mut [[u8; 40]; 2],
    lines: &mut [[f32; 576]; 2],
    overlap: &mut [[f32; 288]; 2],
) {
    for (c, g) in g.iter().enumerate() {
        let end = r.at + g.len;
        let scales = scale_factors(r, h, g, c == 1, &mut places[c]);
        self::lines(r, g, &scales, end, &mut lines[c]);
        r.at = end;
    }
    if h.direction && g.len() == 2 {
        directions(h, &g[0], g[1].packing & 1 == 1, &mut places[1], lines);
    } else if h.middle_side {
        let [left, right] = lines;
        middle_side(left, right);
    }
    for ((g, lines), overlap) in g.iter().zip(lines).zip(overlap) {
        // How many of the 32 bands are long.
        let long = match (g.mixed, h.bands) {
            (false, _) => 0,
            // At 8 kHz they are twice as wide.
            (true, 1) => 4,
            (true, _) => 2,
        };
        let mut smooth = 31;
        if g.short > 0 {
            smooth = long.max(1) - 1;
            reorder(&mut lines[long * 18..], &g.bands[g.long..]);
        }
        antialias(lines, smooth);
        let (low, high) = lines.split_at_mut(18 * long);
        let (low_overlap, high_overlap) = overlap.split_at_mut(9 * long);
        long_blocks(low, low_overlap, &WINDOWS[0]);
        match g.window {
            2 => short_blocks(high, high_overlap),
            w => long_blocks(high, high_overlap, &WINDOWS[(w == 3) as usize]),
        }
        // Every other band comes upside down.
        for band in lines.chunks_exact_mut(36) {
            band[18..]
                .iter_mut()
                .skip(1)
                .step_by(2)
                .for_each(|v| *v = -*v);
        }
    }
}

/// Short blocks are stored window after window in each band: line after line instead.
fn reorder(lines: &mut [f32], bands: &[u8]) {
    let mut copy = [0.0; 576];
    let mut at = 0;
    for n in bands
        .chunks_exact(3)
        .map(|b| b[0] as usize)
        .take_while(|n| *n > 0)
    {
        // At 8 kHz, where nothing says how mixed blocks are, the bands do not add up.
        if at + 3 * n > lines.len() {
            break;
        }
        for i in 0..n {
            for w in 0..3 {
                copy[at + 3 * i + w] = lines[at + w * n + i];
            }
        }
        at += 3 * n;
    }
    lines[..at].copy_from_slice(&copy[..at]);
}

/// Takes out what the bands have of their neighbours, for the first `n` borders.
fn antialias(lines: &mut [f32; 576], n: usize) {
    const COS: [f32; 8] = [
        0.857_492_93,
        0.881_742,
        0.949_628_65,
        0.983_314_6,
        0.995_517_8,
        0.999_160_56,
        0.999_899_2,
        0.999_993_15,
    ];
    const SIN: [f32; 8] = [
        0.514_495_76,
        0.471_731_97,
        0.313_377_45,
        0.181_913_2,
        0.094_574_19,
        0.040_965_58,
        0.014_198_56,
        0.003_699_97,
    ];
    for border in (1..=n).map(|b| 18 * b) {
        for i in 0..8 {
            let (up, down) = (lines[border + i], lines[border - 1 - i]);
            lines[border + i] = up * COS[i] - down * SIN[i];
            lines[border - 1 - i] = up * SIN[i] + down * COS[i];
        }
    }
}

/// Of long blocks, and of the ones that end short ones; the ones that start them are the first
/// again, as short ones begin where those end.
const WINDOWS: [[f32; 18]; 2] = [
    [
        0.999_048_2,
        0.991_444_9,
        0.976_296,
        0.953_716_95,
        0.923_879_5,
        0.887_010_8,
        0.843_391_4,
        0.793_353_34,
        0.737_277_3,
        0.043_619_38,
        0.130_526_2,
        0.216_439_6,
        0.300_705_8,
        0.382_683_43,
        0.461_748_6,
        0.537_299_6,
        0.608_761_4,
        0.675_590_2,
    ],
    [
        1.0,
        1.0,
        1.0,
        1.0,
        1.0,
        1.0,
        0.991_444_9,
        0.923_879_5,
        0.793_353_34,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.130_526_2,
        0.382_683_43,
        0.608_761_4,
    ],
];

/// A cosine transform (III) of 9.
fn dct9(y: &mut [f32; 9]) {
    let [s0, s1, s2, s3, s4, s5, s6, s7, s8] = *y;
    let t0 = s0 + s6 * 0.5;
    let s0 = s0 - s6;
    let t4 = (s4 + s2) * 0.939_692_6;
    let t2 = (s8 + s2) * 0.766_044_43;
    let s6 = (s4 - s8) * 0.173_648_18;
    let s4 = s4 + s8 - s2;
    let s2 = s0 - s4 * 0.5;
    let y4 = s4 + s0;
    let s8 = t0 - t2 + s6;
    let s0 = t0 - t4 + t2;
    let s4 = t0 + t4 - s6;
    let s3 = s3 * 0.866_025_4;
    let t0 = (s5 + s1) * 0.984_807_75;
    let t4 = (s5 - s7) * 0.342_020_14;
    let t2 = (s1 + s7) * 0.642_787_6;
    let s1 = (s1 - s5 - s7) * 0.866_025_4;
    let s5 = t0 - s3 - t2;
    let s7 = t4 - s3 - t0;
    let s3 = t4 + s3 - t2;
    *y = [
        s4 - s7,
        s2 + s1,
        s0 - s3,
        s8 + s5,
        y4,
        s8 - s5,
        s0 + s3,
        s2 - s1,
        s4 + s7,
    ];
}

/// Turns 18 lines of each band into 18 samples, half of them with the block before it.
fn long_blocks(lines: &mut [f32], overlap: &mut [f32], window: &[f32; 18]) {
    let turn = &WINDOWS_TURNED;
    for (x, before) in lines.chunks_exact_mut(18).zip(overlap.chunks_exact_mut(9)) {
        let (mut a, mut b) = ([0.0; 9], [0.0; 9]);
        a[0] = -x[0];
        b[0] = x[17];
        for i in 0..4 {
            b[8 - 2 * i] = x[4 * i + 1] - x[4 * i + 2];
            a[1 + 2 * i] = x[4 * i + 1] + x[4 * i + 2];
            b[7 - 2 * i] = x[4 * i + 4] - x[4 * i + 3];
            a[2 + 2 * i] = -(x[4 * i + 3] + x[4 * i + 4]);
        }
        dct9(&mut a);
        dct9(&mut b);
        for i in [1, 3, 5, 7] {
            b[i] = -b[i];
        }
        for i in 0..9 {
            let old = before[i];
            let sum = a[i] * turn[9 + i] + b[i] * turn[i];
            before[i] = a[i] * turn[i] - b[i] * turn[9 + i];
            x[i] = old * window[i] - sum * window[9 + i];
            x[17 - i] = old * window[9 + i] + sum * window[i];
        }
    }
}

/// The sines and cosines of the transform.
const WINDOWS_TURNED: [f32; 18] = [
    0.737_277_3,
    0.793_353_34,
    0.843_391_4,
    0.887_010_8,
    0.923_879_5,
    0.953_716_95,
    0.976_296,
    0.991_444_9,
    0.999_048_2,
    0.675_590_2,
    0.608_761_4,
    0.537_299_6,
    0.461_748_6,
    0.382_683_43,
    0.300_705_8,
    0.216_439_6,
    0.130_526_2,
    0.043_619_38,
];

/// The same for three short blocks of 6 lines, which overlap each other.
fn short_blocks(lines: &mut [f32], overlap: &mut [f32]) {
    fn dct3(x0: f32, x1: f32, x2: f32) -> [f32; 3] {
        let (m, a) = (x1 * 0.866_025_4, x0 - x2 * 0.5);
        [a + m, x0 + x2, a - m]
    }
    /// One of them, `x` with a line of each of the three after another: 6 samples, and what the
    /// next one needs in `before`.
    fn one(x: &[f32], before: &mut [f32]) -> [f32; 6] {
        const TURN: [f32; 6] = [
            0.793_353_34,
            0.923_879_5,
            0.991_444_9,
            0.608_761_4,
            0.382_683_43,
            0.130_526_2,
        ];
        let a = dct3(-x[0], x[6] + x[3], x[12] + x[9]);
        let mut b = dct3(x[15], x[12] - x[9], x[6] - x[3]);
        b[1] = -b[1];
        let mut out = [0.0; 6];
        for i in 0..3 {
            let old = before[i];
            let sum = a[i] * TURN[3 + i] + b[i] * TURN[i];
            before[i] = a[i] * TURN[i] - b[i] * TURN[3 + i];
            out[i] = old * TURN[2 - i] - sum * TURN[5 - i];
            out[5 - i] = old * TURN[5 - i] + sum * TURN[2 - i];
        }
        out
    }
    for (x, before) in lines.chunks_exact_mut(18).zip(overlap.chunks_exact_mut(9)) {
        let mut lines = [0.0; 18];
        lines.copy_from_slice(x);
        x[..6].copy_from_slice(&before[..6]);
        let (first, last) = before.split_at_mut(6);
        x[6..12].copy_from_slice(&one(&lines, last));
        x[12..].copy_from_slice(&one(&lines[1..], last));
        first.copy_from_slice(&one(&lines[2..], last));
    }
}
