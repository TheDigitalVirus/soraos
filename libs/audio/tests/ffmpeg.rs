//! Interop (ignored: needs `ffmpeg`): every file in the folder named by `SOUNDS`, decoded here and
//! by it. FLAC and WAV have to be the same to the last bit; what is lossy, as close as two right
//! decoders are. `SOUNDS=/dir cargo test -p sora-audio --release -- --ignored --nocapture`.
//! AAC files have to be made without noise in the place of sound (`-aac_pns 0`): each decoder makes
//! its own.

use std::process::Command;

use sora_audio::{Decoder, Input};

struct File(Vec<u8>);

impl Input for File {
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> sora_audio::Result<usize> {
        (&self.0[..]).read_at(at, buf)
    }
}

#[test]
#[ignore = "needs ffmpeg and a folder of sounds"]
fn as_ffmpeg_decodes_it() {
    let dir = std::env::var("SOUNDS").expect("SOUNDS");
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    let (mut wrong, mut count) = (0, 0);
    for path in files {
        let mut d = match Decoder::open(Box::new(File(std::fs::read(&path).unwrap()))) {
            Ok(d) => d,
            Err(e) => {
                println!("{}: {e:?}", path.display());
                wrong += 1;
                continue;
            }
        };
        let s = d.sound();
        let mut got = Vec::new();
        while d.next(&mut got).unwrap() {}
        let mut ffmpeg = Command::new("ffmpeg");
        ffmpeg
            .args(["-v", "error", "-i"])
            .arg(&path)
            .args(["-f", "f32le", "-"]);
        let o = ffmpeg.output().expect("ffmpeg");
        let want: Vec<f32> = o
            .stdout
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        let n = s.channels as usize;
        let frames = want.len() / n;
        // Lossy ones start with silence that is left out by some.
        let exact = matches!(s.format, "FLAC" | "WAV");
        let (mut most, mut sum) = (0f32, 0f64);
        if n <= 2 {
            for (g, w) in got.iter().zip(want.chunks(n)) {
                for c in 0..2 {
                    let d = (g[c] - w[c.min(n - 1)]).abs();
                    most = most.max(d);
                    sum += (d as f64).powi(2);
                }
            }
        }
        let rms = (sum / (2 * got.len().max(1)) as f64).sqrt();
        // The file says where the sound ends; ffmpeg gives the rest of the last block of AAC too.
        let more = if s.format == "AAC" { 1024 } else { 1 };
        let right = (got.len()..got.len() + more).contains(&frames)
            && if exact {
                most == 0.0
            } else {
                rms < 1.0 / 32768.0
            };
        count += 1;
        wrong += usize::from(!right);
        if !right || std::env::var("ALL").is_ok() {
            println!(
                "{} {}: {s:?}: {} frames of {frames}, off by {most:e} at most, {rms:e} on average",
                if right { "ok" } else { "WRONG" },
                path.display(),
                got.len()
            );
        }
    }
    assert!(count > 0 && wrong == 0, "{wrong} of {count} are not right");
}
