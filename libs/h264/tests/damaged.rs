//! Streams with errors: a decoder may show nonsense for them, but it goes on.

mod units;

use sora_h264::Decoder;
use units::units;

struct Dice(u64);

impl Dice {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n.max(1)
    }
}

fn decode(units: &[Vec<u8>]) -> usize {
    let mut d = Decoder::new();
    let mut n = 0;
    for u in units {
        n += usize::from(d.unit(u).is_ok_and(|p| p.is_some()));
        d.trouble();
    }
    n + usize::from(d.finish().is_some())
}

/// Damages a stream at random and decodes it; the same `round` does the same.
fn damage(good: &[&[u8]], round: u64) {
    let mut dice = Dice((round + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
    let mut bad: Vec<Vec<u8>> = good.iter().map(|u| u.to_vec()).collect();
    for _ in 0..1 + dice.next(6) {
        let i = dice.next(bad.len());
        let len = bad[i].len();
        match dice.next(8) {
            0 if bad.len() > 1 => {
                bad.remove(i);
            }
            1 => {
                let other = dice.next(bad.len());
                bad.swap(i, other);
            }
            2 => bad[i].truncate(dice.next(len + 1)),
            // Near the start there are the headers.
            3 if len > 0 => bad[i][dice.next(len.min(12))] ^= 1 << dice.next(8),
            _ if len > 0 => bad[i][dice.next(len)] ^= 1 << dice.next(8),
            _ => {}
        }
    }
    decode(&bad);
}

fn folder(path: &str, rounds: u64) {
    let files = std::fs::read_dir(path).unwrap().map(|f| f.unwrap().path());
    let mut files: Vec<_> = files.collect();
    files.sort();
    assert!(!files.is_empty());
    for f in files {
        let data = std::fs::read(&f).unwrap();
        for round in 0..rounds {
            let done = std::panic::catch_unwind(|| damage(&units(&data), round));
            assert!(done.is_ok(), "{}: round {round}", f.display());
        }
    }
}

#[test]
fn damaged_streams() {
    folder(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures"), 12);
}

/// More of it: `SORA_H264_DAMAGE=FOLDER:ROUNDS`.
#[test]
fn many_damaged_streams() {
    if let Ok(what) = std::env::var("SORA_H264_DAMAGE") {
        let (path, rounds) = what.rsplit_once(':').unwrap();
        folder(path, rounds.parse().unwrap());
    }
}
