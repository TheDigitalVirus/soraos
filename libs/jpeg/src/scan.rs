//! Scans: which channels and coefficients they carry, and their blocks.

use alloc::vec::Vec;

use crate::bits::{Bits, Huffman};
use crate::output::Output;
use crate::{Error, Frame, Reader, ZIGZAG, be16};

/// A scan's header.
pub(crate) struct Scan {
    /// The channels, by their place in the frame, with their Huffman tables' numbers.
    pub(crate) comps: Vec<(usize, usize, usize)>,
    /// First and last coefficient.
    first: usize,
    last: usize,
    /// The bit the scan before gave (0: none did), and the one this one gives.
    high: u32,
    low: u32,
}

impl Scan {
    pub(crate) fn parse(s: &[u8], frame: &Frame) -> Result<Scan, Error> {
        const BAD: Error = Error::Invalid("scan header");
        let n = *s.first().ok_or(BAD)? as usize;
        if !(1..=4).contains(&n) || s.len() != 4 + 2 * n {
            return Err(BAD);
        }
        let mut comps: Vec<(usize, usize, usize)> = Vec::with_capacity(n);
        for c in s[1..1 + 2 * n].as_chunks::<2>().0 {
            let i = frame.comps.iter().position(|x| x.id == c[0]).ok_or(BAD)?;
            let (dc, ac) = ((c[1] >> 4) as usize, (c[1] & 15) as usize);
            if comps.iter().any(|x| x.0 == i) || dc > 3 || ac > 3 {
                return Err(BAD);
            }
            comps.push((i, dc, ac));
        }
        if n > 1
            && comps
                .iter()
                .map(|x| frame.comps[x.0].h * frame.comps[x.0].v)
                .sum::<usize>()
                > 10
        {
            return Err(Error::Invalid("too many blocks in a unit"));
        }
        if !frame.progressive {
            // These fields have one value each in a sequential picture; some encoders write
            // others and mean the same.
            return Ok(Scan {
                comps,
                first: 0,
                last: 63,
                high: 0,
                low: 0,
            });
        }
        let w = be16(s, 1 + 2 * n);
        let scan = Scan {
            comps,
            first: w >> 8,
            last: w & 255,
            high: (s[3 + 2 * n] >> 4) as u32,
            low: (s[3 + 2 * n] & 15) as u32,
        };
        let ok = if scan.first == 0 {
            scan.last == 0
        } else {
            n == 1 && scan.first <= scan.last && scan.last <= 63
        };
        if !ok || scan.low > 13 || (scan.high != 0 && scan.high != scan.low + 1) {
            return Err(BAD);
        }
        Ok(scan)
    }
}

/// Which coefficients the scans so far gave.
pub(crate) struct Progress {
    /// By channel and coefficient: the lowest bit known (255: nothing yet).
    low: Vec<[u8; 64]>,
}

impl Progress {
    pub(crate) fn new(n: usize) -> Progress {
        let mut low = Vec::new();
        low.resize(n, [255u8; 64]);
        Progress { low }
    }

    /// Notes a scan; an error if it does not follow from the ones before.
    pub(crate) fn check(&mut self, s: &Scan, progressive: bool) -> Result<(), Error> {
        for &(i, ..) in &s.comps {
            let c = &mut self.low[i];
            let bad = if !progressive {
                c[0] != 255
            } else {
                // Detail only after the flat colour, and each bit after the one above it.
                (s.first > 0 && c[0] == 255)
                    || c[s.first..=s.last].iter().any(|&l| {
                        if s.high == 0 {
                            l != 255
                        } else {
                            l as u32 != s.high
                        }
                    })
            };
            if bad {
                return Err(Error::Invalid("the scans are out of order"));
            }
            c[s.first..=s.last].fill(s.low as u8);
        }
        Ok(())
    }

    /// Every channel has at least its flat colours.
    pub(crate) fn complete(&self) -> bool {
        self.low.iter().all(|c| c[0] != 255)
    }
}

/// Reads a scan's blocks.
pub(crate) struct Coder<'a> {
    bits: Bits<'a>,
    /// By place in the scan.
    dc: [Option<&'a Huffman>; 4],
    ac: [Option<&'a Huffman>; 4],
    order: Vec<usize>,
    /// Units between restart markers (0: none), units left before the next, its number.
    restart: usize,
    left: usize,
    number: u8,
    /// Progressive: blocks whose detail is over.
    run: u32,
}

impl<'a> Coder<'a> {
    pub(crate) fn new(r: &'a Reader<'_>, frame: &mut Frame, s: &Scan) -> Result<Coder<'a>, Error> {
        let mut c = Coder {
            bits: Bits::new(r.data, r.at),
            dc: [None; 4],
            ac: [None; 4],
            order: s.comps.iter().map(|x| x.0).collect(),
            restart: r.restart,
            left: r.restart,
            number: 0,
            run: 0,
        };
        for (k, &(i, dc, ac)) in s.comps.iter().enumerate() {
            let comp = &mut frame.comps[i];
            comp.pred = 0;
            if comp.quant.is_none() {
                comp.quant = Some(r.quant[comp.tq].ok_or(Error::Invalid("quantization table"))?);
            }
            if s.first == 0 && s.high == 0 {
                c.dc[k] = Some(r.dc[dc].as_ref().ok_or(Error::Invalid("Huffman table"))?);
            }
            if s.last > 0 {
                c.ac[k] = Some(r.ac[ac].as_ref().ok_or(Error::Invalid("Huffman table"))?);
            }
        }
        Ok(c)
    }

    /// Where the next marker is to be looked for.
    pub(crate) fn end(&self) -> usize {
        self.bits.position()
    }

    /// Before a unit: goes past a restart marker when one is due.
    #[inline(always)]
    fn unit(&mut self, frame: &mut Frame) -> Result<(), Error> {
        self.bits.check()?;
        if self.restart > 0 {
            if self.left == 0 {
                self.bits.restart(self.number)?;
                self.number = (self.number + 1) & 7;
                self.left = self.restart;
                self.run = 0;
                for &i in &self.order {
                    frame.comps[i].pred = 0;
                }
            }
            self.left -= 1;
        }
        Ok(())
    }

    /// A sequential picture with every channel in this scan: one row of units, to the output.
    pub(crate) fn unit_row(
        &mut self,
        frame: &mut Frame,
        out: &mut Output,
        row: usize,
    ) -> Result<(), Error> {
        let mut coefs = [0i16; 64];
        for ux in 0..frame.units_x {
            self.unit(frame)?;
            for k in 0..self.order.len() {
                let i = self.order[k];
                let (Some(dc), Some(ac)) = (self.dc[k], self.ac[k]) else {
                    continue;
                };
                let c = &mut frame.comps[i];
                let quant = c.quant.ok_or(Error::Invalid("quantization table"))?;
                for by in 0..c.v {
                    for bx in 0..c.h {
                        let last = sequential(&mut self.bits, dc, ac, &mut c.pred, &mut coefs)?;
                        out.block(i, ux * c.h + bx, row * c.v + by, &coefs, &quant, last);
                        if last > 0 {
                            coefs = [0; 64];
                        }
                    }
                }
            }
        }
        self.bits.check()
    }

    /// The whole scan into the pictures' coefficients.
    pub(crate) fn whole(
        &mut self,
        frame: &mut Frame,
        s: &Scan,
        coefs: &mut [Vec<[i16; 64]>],
    ) -> Result<(), Error> {
        if let [i] = self.order[..] {
            // A lone channel goes block by block, only those that touch the picture.
            let (w, h) = (
                frame.comps[i].width.div_ceil(8),
                frame.comps[i].height.div_ceil(8),
            );
            for by in 0..h {
                for bx in 0..w {
                    self.unit(frame)?;
                    let c = &mut frame.comps[i];
                    self.block(
                        0,
                        s,
                        &mut c.pred,
                        &mut coefs[i][by * c.stride + bx],
                        frame.progressive,
                    )?;
                }
            }
        } else {
            for uy in 0..frame.units_y {
                for ux in 0..frame.units_x {
                    self.unit(frame)?;
                    for k in 0..self.order.len() {
                        let i = self.order[k];
                        let c = &mut frame.comps[i];
                        for by in 0..c.v {
                            for bx in 0..c.h {
                                let at = (uy * c.v + by) * c.stride + ux * c.h + bx;
                                self.block(
                                    k,
                                    s,
                                    &mut c.pred,
                                    &mut coefs[i][at],
                                    frame.progressive,
                                )?;
                            }
                        }
                    }
                }
            }
        }
        self.bits.check()
    }

    #[inline(always)]
    fn block(
        &mut self,
        k: usize,
        s: &Scan,
        pred: &mut i32,
        coefs: &mut [i16; 64],
        progressive: bool,
    ) -> Result<(), Error> {
        let bits = &mut self.bits;
        if !progressive {
            if let (Some(dc), Some(ac)) = (self.dc[k], self.ac[k]) {
                sequential(bits, dc, ac, pred, coefs)?;
            }
            return Ok(());
        }
        if s.first == 0 {
            if s.high > 0 {
                if bits.bit() {
                    coefs[0] |= 1 << s.low;
                }
            } else if let Some(dc) = self.dc[k] {
                *pred = pred.wrapping_add(difference(bits, dc)?);
                coefs[0] = (*pred << s.low) as i16;
            }
            return Ok(());
        }
        let Some(ac) = self.ac[k] else { return Ok(()) };
        if s.high == 0 {
            first_detail(bits, ac, s, &mut self.run, coefs)
        } else {
            more_detail(bits, ac, s, &mut self.run, coefs)
        }
    }
}

/// How much the DC value changed since the last block.
#[inline(always)]
fn difference(bits: &mut Bits<'_>, dc: &Huffman) -> Result<i32, Error> {
    let n = dc.decode(bits)?;
    if n > 15 {
        return Err(Error::Invalid("a block's flat colour"));
    }
    Ok(bits.signed(n as u32))
}

/// A sequential block, into `coefs` (all zero before). Returns the place of its last
/// coefficient.
#[inline(always)]
fn sequential(
    bits: &mut Bits<'_>,
    dc: &Huffman,
    ac: &Huffman,
    pred: &mut i32,
    coefs: &mut [i16; 64],
) -> Result<usize, Error> {
    *pred = pred.wrapping_add(difference(bits, dc)?);
    coefs[0] = *pred as i16;
    let (mut k, mut last) = (1, 0);
    while k < 64 {
        if let Some((zeros, v)) = ac.small(bits) {
            k += zeros;
            if k > 63 {
                return Err(Error::Invalid("a block's detail"));
            }
            coefs[ZIGZAG[k] as usize] = v;
            last = k;
            k += 1;
            continue;
        }
        let rs = ac.decode(bits)?;
        let (zeros, size) = ((rs >> 4) as usize, (rs & 15) as u32);
        if size == 0 {
            if zeros != 15 {
                break;
            }
            k += 16;
            continue;
        }
        k += zeros;
        if k > 63 {
            return Err(Error::Invalid("a block's detail"));
        }
        coefs[ZIGZAG[k] as usize] = bits.signed(size) as i16;
        last = k;
        k += 1;
    }
    Ok(last)
}

/// Progressive: the first bits of some coefficients.
#[inline(always)]
fn first_detail(
    bits: &mut Bits<'_>,
    ac: &Huffman,
    s: &Scan,
    run: &mut u32,
    coefs: &mut [i16; 64],
) -> Result<(), Error> {
    if *run > 0 {
        *run -= 1;
        return Ok(());
    }
    let mut k = s.first;
    while k <= s.last {
        let rs = ac.decode(bits)?;
        let (zeros, size) = ((rs >> 4) as usize, (rs & 15) as u32);
        if size == 0 {
            if zeros < 15 {
                // This block and a number after it have no more.
                *run = (1 << zeros) + bits.number(zeros as u32) - 1;
                break;
            }
            k += 16;
            continue;
        }
        k += zeros;
        if k > s.last {
            return Err(Error::Invalid("a block's detail"));
        }
        coefs[ZIGZAG[k] as usize] = (bits.signed(size) << s.low) as i16;
        k += 1;
    }
    Ok(())
}

/// Progressive: one more bit of the coefficients known, and the ones that begin at this bit.
fn more_detail(
    bits: &mut Bits<'_>,
    ac: &Huffman,
    s: &Scan,
    run: &mut u32,
    coefs: &mut [i16; 64],
) -> Result<(), Error> {
    let one = 1i16 << s.low;
    let refine = |bits: &mut Bits<'_>, c: &mut i16| {
        if bits.bit() && *c & one == 0 {
            *c = c.wrapping_add(if *c > 0 { one } else { -one });
        }
    };
    let mut k = s.first;
    if *run == 0 {
        while k <= s.last {
            let rs = ac.decode(bits)?;
            let (mut zeros, size) = (rs >> 4, rs & 15);
            let mut new = 0;
            if size == 0 {
                if zeros < 15 {
                    *run = (1 << zeros) + bits.number(zeros as u32);
                    break;
                }
            } else if size == 1 {
                new = if bits.bit() { one } else { -one };
            } else {
                return Err(Error::Invalid("a block's detail"));
            }
            // Past the coefficients known, which get their bit, to the zero it is about.
            while k <= s.last {
                let c = &mut coefs[ZIGZAG[k] as usize];
                k += 1;
                if *c != 0 {
                    refine(bits, c);
                } else if zeros == 0 {
                    *c = new;
                    break;
                } else {
                    zeros -= 1;
                }
            }
        }
    }
    if *run > 0 {
        for &z in &ZIGZAG[k..=s.last] {
            let c = &mut coefs[z as usize];
            if *c != 0 {
                refine(bits, c);
            }
        }
        *run -= 1;
    }
    Ok(())
}
