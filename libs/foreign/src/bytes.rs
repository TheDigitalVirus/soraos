//! Checked access to on-disk structures (little-endian) and to files spread over a disk.

use alloc::vec::Vec;

use crate::{Error, Result, Source};

const SHORT: Error = Error::Corrupt("a structure is cut short");
const RANGE: Error = Error::Corrupt("a size or a position is out of range");

/// The `len` bytes of `b` from `at` on.
pub fn sub(b: &[u8], at: usize, len: usize) -> Result<&[u8]> {
    b.get(at..).and_then(|b| b.get(..len)).ok_or(SHORT)
}

fn array<const N: usize>(b: &[u8], at: usize) -> Result<[u8; N]> {
    sub(b, at, N)?.try_into().map_err(|_| SHORT)
}

pub fn byte(b: &[u8], at: usize) -> Result<u8> {
    b.get(at).copied().ok_or(SHORT)
}

pub fn le16(b: &[u8], at: usize) -> Result<u16> {
    array(b, at).map(u16::from_le_bytes)
}

pub fn le32(b: &[u8], at: usize) -> Result<u32> {
    array(b, at).map(u32::from_le_bytes)
}

pub fn le64(b: &[u8], at: usize) -> Result<u64> {
    array(b, at).map(u64::from_le_bytes)
}

pub fn add(a: u64, b: u64) -> Result<u64> {
    a.checked_add(b).ok_or(RANGE)
}

pub fn less(a: u64, b: u64) -> Result<u64> {
    a.checked_sub(b).ok_or(RANGE)
}

pub fn mul(a: u64, b: u64) -> Result<u64> {
    a.checked_mul(b).ok_or(RANGE)
}

/// `v` as a length or an index in memory.
pub fn index(v: u64) -> Result<usize> {
    usize::try_from(v).map_err(|_| RANGE)
}

/// `len` zero bytes; `len` comes from the disk, checked against a limit by the caller.
pub fn zeroed(len: usize) -> Result<Vec<u8>> {
    let mut v = Vec::new();
    v.try_reserve_exact(len).map_err(|_| Error::NoMemory)?;
    v.resize(len, 0);
    Ok(v)
}

/// `v.push(x)`, but a list that grows with the disk's contents must not take the system down.
pub fn push<T>(v: &mut Vec<T>, x: T) -> Result<()> {
    if v.len() == v.capacity() {
        v.try_reserve(v.len().max(4)).map_err(|_| Error::NoMemory)?;
    }
    v.push(x);
    Ok(())
}

/// Where a stretch of a file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// At this byte of the volume.
    At(u64),
    /// Nowhere: it reads as zeros.
    Hole,
}

/// The bytes of a file from some position on that lie together, at least one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub place: Place,
    pub len: u64,
}

/// What a failed read costs besides the bytes it asked for: the rest of this much.
const RETRY: usize = 4096;

/// Reads `buf` at byte `at` of a file whose pieces `piece` finds. Returns the bytes read: fewer
/// than asked when the disk fails or the structures break further on, an error only when there
/// are none. A bad sector thus costs what is from it on, not the megabyte it was read with.
pub fn read_pieces(
    src: &dyn Source,
    mut at: u64,
    buf: &mut [u8],
    mut piece: impl FnMut(u64) -> Result<Piece>,
) -> Result<usize> {
    let mut done = 0usize;
    let error = loop {
        let Some(rest) = buf.get_mut(done..).filter(|r| !r.is_empty()) else {
            return Ok(done);
        };
        let p = match piece(at) {
            Ok(p) => p,
            Err(e) => break e,
        };
        let n = usize::try_from(p.len).unwrap_or(usize::MAX).min(rest.len());
        let Some(now) = rest.get_mut(..n).filter(|n| !n.is_empty()) else {
            break Error::Corrupt("an empty stretch of a file");
        };
        match p.place {
            Place::Hole => now.fill(0),
            Place::At(pos) => {
                if let Err((got, e)) = read_some(src, pos, now) {
                    done = done.saturating_add(got);
                    break e;
                }
            }
        }
        done = done.saturating_add(n);
        at = match add(at, n as u64) {
            Ok(at) => at,
            Err(e) => break e,
        };
    };
    if done > 0 { Ok(done) } else { Err(error) }
}

/// Reads the bytes at `pos`: all of them, or as many as the device can and what stopped it.
fn read_some(src: &dyn Source, pos: u64, buf: &mut [u8]) -> Result<(), (usize, Error)> {
    if src.read_at(pos, buf).is_ok() {
        return Ok(());
    }
    let mut done = 0usize;
    for part in buf.chunks_mut(RETRY) {
        src.read_at(pos.saturating_add(done as u64), part)
            .map_err(|e| (done, e))?;
        done = done.saturating_add(part.len());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_past_the_end_are_errors() {
        let b = [1, 2, 3, 4, 5, 6, 7, 8];
        assert_eq!(le16(&b, 6), Ok(0x0807));
        assert_eq!(le16(&b, 7), Err(SHORT));
        assert_eq!(le32(&b, usize::MAX), Err(SHORT));
        assert_eq!(le64(&b, 0), Ok(0x0807_0605_0403_0201));
        assert_eq!(sub(&b, 8, 0), Ok(&[][..]));
        assert_eq!(sub(&b, 9, 0), Err(SHORT));
        assert_eq!(add(u64::MAX, 1), Err(RANGE));
        assert_eq!(less(1, 2), Err(RANGE));
        assert_eq!(mul(1 << 40, 1 << 40), Err(RANGE));
    }

    /// 64 KiB of `i % 251`, with bad sectors.
    struct Bad(&'static [u64]);

    impl Source for Bad {
        fn size(&self) -> u64 {
            65536
        }
        fn read_at(&self, at: u64, buf: &mut [u8]) -> Result<()> {
            let end = at + buf.len() as u64;
            if end > self.size() || self.0.iter().any(|s| s * 512 < end && at < (s + 1) * 512) {
                return Err(Error::Io);
            }
            for (i, b) in buf.iter_mut().enumerate() {
                *b = ((at + i as u64) % 251) as u8;
            }
            Ok(())
        }
    }

    #[test]
    fn a_bad_sector_costs_only_what_is_from_it_on() {
        // The file: 10000 bytes from byte 1000 of the disk, a hole of 5000, the rest from 20000.
        let piece = |at: u64| {
            Ok(match at {
                0..10000 => Piece {
                    place: Place::At(1000 + at),
                    len: 10000 - at,
                },
                10000..15000 => Piece {
                    place: Place::Hole,
                    len: 15000 - at,
                },
                15000..40000 => Piece {
                    place: Place::At(at + 5000),
                    len: 40000 - at,
                },
                _ => return Err(Error::Corrupt("no more")),
            })
        };
        let mut buf = vec![0xffu8; 60000];
        assert_eq!(read_pieces(&Bad(&[]), 0, &mut buf, piece), Ok(40000));
        assert_eq!(buf[9999], (10999 % 251) as u8);
        assert_eq!(buf[10000..15000], [0; 5000]);
        assert_eq!(buf[15000], (20000 % 251) as u8);
        assert_eq!(
            read_pieces(&Bad(&[]), 40000, &mut buf, piece),
            Err(Error::Corrupt("no more"))
        );
        assert_eq!(read_pieces(&Bad(&[]), 3, &mut buf[..0], piece), Ok(0));
        // Sector 60 is bytes 30720 to 31231 of the disk: 25720 of the file, in the third piece,
        // which is retried 4 KiB at a time from 15000 on.
        let got = read_pieces(&Bad(&[60]), 0, &mut buf, piece).unwrap();
        assert_eq!(got, 15000 + 2 * 4096);
        assert_eq!(
            read_pieces(&Bad(&[60]), 25720, &mut buf, piece),
            Err(Error::Io)
        );
        assert_eq!(
            read_pieces(&Bad(&[60]), 26232, &mut buf[..100], piece),
            Ok(100)
        );
    }
}
