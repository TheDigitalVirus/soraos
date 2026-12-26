//! play: plays sound files (WAV, FLAC, MP3, AAC), one after another. `play [-q] [-v VOLUME]
//! FILE...` — a line for each file, and in a terminal how far it is. `VOLUME` is 0 to 100, on top
//! of the computer's. Ctrl-C stops. Exit status: 0, 1 if a file could not be played, 2 for bad
//! arguments.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;

use sora_media::{Clock, Track, Why};
use sora_rt::audio::gain;
use sora_rt::cli::Io;
use sora_rt::fs::path;
use sora_rt::handle::{wait_item, wait_many};
use sora_rt::process;
use sora_rt::time::{Duration, Instant};
use sora_rt::tty::Control;

sora_rt::entry!(main);

const USAGE: &str = "usage: play [-q] [-v VOLUME] FILE...\n";

fn main() -> i32 {
    let mut io = Io::take();
    let args: Vec<&str> = process::args().skip(1).collect();
    let (mut quiet, mut volume, mut files) = (false, 100, Vec::new());
    let mut rest = args.iter();
    while let Some(&a) = rest.next() {
        let ok = match a {
            "-q" => {
                quiet = true;
                true
            }
            "-v" => rest
                .next()
                .and_then(|v| v.parse().ok())
                .filter(|v: &u8| *v <= 100)
                .map(|v| volume = v)
                .is_some(),
            _ if a.starts_with('-') && a.len() > 1 => false,
            _ => {
                files.push(a);
                true
            }
        };
        if !ok {
            let _ = io.err().write_str(USAGE);
            return 2;
        }
    }
    if files.is_empty() {
        let _ = io.err().write_str(USAGE);
        return 2;
    }
    let catches = io.catch_interrupts();
    let mut status = 0;
    for f in files {
        match play(&mut io, f, volume, quiet, catches) {
            Ok(true) => {}
            Ok(false) => return 130,
            Err(why) => {
                let _ = writeln!(io.err(), "play: {f}: {why}");
                status = 1;
                // The next file would fare no better.
                if matches!(why, Why::Device(_)) {
                    break;
                }
            }
        }
    }
    status
}

/// How far it is, over what was there before.
fn tell(io: &mut Io, at: Duration, length: Option<Duration>) {
    let _ = write!(io.out, "\r{}", Clock(at));
    if let Some(l) = length {
        let _ = write!(io.out, " / {}", Clock(l));
    }
    io.out.flush();
}

/// Plays a file to its end; false if it was stopped.
fn play(io: &mut Io, file: &str, volume: u8, quiet: bool, catches: bool) -> Result<bool, Why> {
    let mut track = Track::open(file)?;
    track.set_volume(gain(volume))?;
    let (s, length) = (track.sound(), track.length());
    if !quiet {
        let _ = write!(
            io.out,
            "{}: {}, {} Hz, ",
            path::file_name(file),
            s.format,
            s.rate
        );
        let _ = match s.channels {
            1 => io.out.write_str("mono"),
            2 => io.out.write_str("stereo"),
            n => write!(io.out, "{n} channels"),
        };
        if let Some(l) = length {
            let _ = write!(io.out, ", {}", Clock(l));
        }
        let _ = io.out.write_str("\n");
        io.out.flush();
    }
    let show = !quiet && io.out.is_terminal();
    let mut shown = None;
    let mut done = false;
    let played = loop {
        done = done || !track.pump()?;
        if done && track.finished() {
            break true;
        }
        let at = track.position();
        if show && shown != Some(at.as_secs()) {
            shown = Some(at.as_secs());
            tell(io, at, length);
        }
        // Until there is room for more, the next second or, at the end, the last frame.
        let next = if done {
            20
        } else {
            1000 - at.subsec_millis() as u64
        };
        let next = Instant::now() + Duration::from_millis(next);
        let mut items = vec![];
        if !done {
            items.push(wait_item(&track, sora_rt::abi::signals::WRITABLE));
        }
        if catches && let Some(h) = io.interrupt_handle() {
            items.push(wait_item(h, Control::SIGNALS));
        }
        if items.is_empty() {
            sora_rt::time::sleep(Duration::from_millis(20));
        } else {
            let _ = wait_many(&mut items, Some(next));
        }
        if catches && io.interrupted() {
            break false;
        }
    };
    if show {
        // The end may have come between two seconds.
        tell(io, track.position(), length);
        let _ = io.out.write_str("\n");
        io.out.flush();
    }
    Ok(played)
}
