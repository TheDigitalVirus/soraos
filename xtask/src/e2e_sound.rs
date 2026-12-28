//! `cargo xtask e2e`, sound phase: what comes out of the machine. QEMU writes everything its sound
//! device plays into a WAV file, and the host measures it. Two boots, one for each device: virtio
//! sound and Intel HD Audio.
//!
//! In a terminal, `play` plays a second of two tones, 440 Hz on the left and 1000 Hz on the right:
//! at the volume of a new machine, then as loud as it gets after the keyboard's keys, then while
//! it is silent. The tones have to be there, each on its side, as loud as the volume says and
//! without gaps; and nothing else. The first is at 44.1 kHz, the second at 48 kHz, which has to
//! come out as it is, to the last bit.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::e2e::Report;
use crate::e2e_net::{dump, has, run_cmd, type_line};
use crate::qemu::SoundDevice;
use crate::screenshot::{Session, SessionOpts};

const RATE: usize = 48_000;
const TONES: [f64; 2] = [440.0, 1000.0];
/// How loud the tones are, of the most.
const LOUD: f64 = 0.4;
/// A window of the measurements: 100 ms, a whole number of periods of both.
const WINDOW: usize = RATE / 10;

pub(crate) type Frame = [i16; 2];

fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// The tones, `n` frames of them.
fn tones(rate: usize, n: usize) -> Vec<Frame> {
    let at = |hz: f64, i: usize| (std::f64::consts::TAU * hz * i as f64 / rate as f64).sin();
    (0..n)
        .map(|i| TONES.map(|hz| (LOUD * 32768.0 * at(hz, i)).round() as i16))
        .collect()
}

/// A WAV file of 16 bits.
fn wav(rate: usize, frames: &[Frame]) -> Vec<u8> {
    let data = frames.len() as u32 * 4;
    let mut b = b"RIFF".to_vec();
    b.extend((data + 36).to_le_bytes());
    b.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    b.extend(
        [rate as u32, rate as u32 * 4]
            .iter()
            .flat_map(|v| v.to_le_bytes()),
    );
    b.extend(b"\x04\0\x10\0data");
    b.extend(data.to_le_bytes());
    b.extend(frames.iter().flatten().flat_map(|v| v.to_le_bytes()));
    b
}

/// The frames that QEMU wrote: 48 kHz, two channels of 16 bits after a header of 44 bytes.
pub(crate) fn recorded(path: &Path) -> Result<Vec<Frame>, String> {
    let b = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let head = b.get(..44).ok_or("QEMU wrote no sound")?;
    let rate = u32::from_le_bytes([head[24], head[25], head[26], head[27]]);
    if rate as usize != RATE || head[22] != 2 || head[34] != 16 {
        return Err(format!(
            "QEMU wrote something else than asked for: {head:?}"
        ));
    }
    let v = |b: &[u8]| i16::from_le_bytes([b[0], b[1]]);
    Ok(b[44..]
        .chunks_exact(4)
        .map(|f| [v(f), v(&f[2..])])
        .collect())
}

/// Parts with sound in them: where they start and how long they are. Silence of less than 50 ms
/// is a gap in one, not its end.
pub(crate) fn parts(sound: &[Frame]) -> Vec<(usize, usize)> {
    let mut parts: Vec<(usize, usize)> = Vec::new();
    for (i, f) in sound.iter().enumerate() {
        if *f == [0, 0] {
            continue;
        }
        match parts.last_mut() {
            Some((from, len)) if i - (*from + *len) < RATE / 20 => *len = i - *from + 1,
            _ => parts.push((i, 1)),
        }
    }
    parts
}

/// How loud each tone is on its side in a window, of the most, and what else there is, of that.
pub(crate) fn measure(window: &[Frame]) -> ([f64; 2], f64) {
    let n = window.len() as f64;
    let mut rest = 0f64;
    let loud = [0, 1].map(|c| {
        let angle = |i: usize| std::f64::consts::TAU * TONES[c] * i as f64 / RATE as f64;
        let (mut sin, mut cos) = (0.0, 0.0);
        for (i, f) in window.iter().enumerate() {
            sin += f[c] as f64 * angle(i).sin() * 2.0 / n;
            cos += f[c] as f64 * angle(i).cos() * 2.0 / n;
        }
        let size = sin.hypot(cos).max(1e-9);
        let off = window.iter().enumerate().map(|(i, f)| {
            let want = sin * angle(i).sin() + cos * angle(i).cos();
            (f[c] as f64 - want).powi(2)
        });
        rest = rest.max((off.sum::<f64>() * 2.0 / n).sqrt() / size);
        size / 32768.0
    });
    (loud, rest)
}

/// The longest silence in the first 300 ms, in frames. There is none: a file starts to sound when
/// the stream has a third of a second of it.
pub(crate) fn gap(part: &[Frame]) -> usize {
    let start = &part[..part.len().min(RATE * 3 / 10)];
    let silences = start.split(|f| *f != [0, 0]).map(<[Frame]>::len);
    silences.max().unwrap_or(0)
}

/// Checks a second of the tones, `want` as loud. An emulated machine that the host does not run
/// for a while leaves a gap: that may happen in a window or two.
fn check(r: &mut Report, what: &str, part: &[Frame], want: f64) {
    r.check(
        (RATE * 97 / 100..RATE * 13 / 10).contains(&part.len()),
        || format!("{what}: {} ms of sound", part.len() * 1000 / RATE),
    );
    r.check(gap(part) < RATE / 1000, || {
        format!("{what}: {} frames of silence at the start", gap(part))
    });
    let windows: Vec<_> = part.chunks_exact(WINDOW).map(measure).collect();
    let good = windows
        .iter()
        .filter(|(loud, rest)| *rest < 0.01 && loud.iter().all(|l| (l / want - 1.0).abs() < 0.02));
    let good = good.count();
    r.check(windows.len() >= 9 && good + 2 >= windows.len(), || {
        format!("{what}: only {good} parts have the tones as loud as {want:.4}: {windows:.4?}")
    });
}

fn boot(
    o: &[String],
    quiet: bool,
    disk: &Path,
    device: SoundDevice,
    to: &Path,
) -> Result<Session, String> {
    let mut common = crate::parse(o)?;
    common.disk = Some(disk.display().to_string());
    common.timeout.get_or_insert(180);
    common.sound = Some(Some(device));
    common.audio = Some(format!("wav,path={},out.frequency={RATE}", to.display()));
    Session::start(&SessionOpts {
        common,
        ready: "compositor: ready".into(),
        quiet,
        append: "wmlog theme=light".into(),
    })
}

pub fn run(rest: &[String], quiet: bool, out: &Path) -> Result<(Report, usize), String> {
    let mut r = Report::default();
    let mut bad = 0;
    let disk = out.join("sound.img");
    let exact = tones(RATE, RATE);
    for (name, device) in [("virtio", SoundDevice::Virtio), ("hda", SoundDevice::Hda)] {
        let mut fs = sora_fs::host::create_image(&disk, 64 << 20)?;
        for rate in [44_100, RATE] {
            let file = wav(rate, &tones(rate, rate));
            crate::ssh::write_file(&mut fs, &format!("/{rate}.wav"), &file)?;
        }
        fs.sync().map_err(|e| e.to_string())?;
        drop(fs);
        let to: PathBuf = out.join(format!("sound-{name}.wav"));
        let _ = std::fs::remove_file(&to);
        let mut s = boot(rest, quiet, &disk, device, &to)?;
        let line = s.wait_serial("compositor: sound: ", Duration::from_secs(20))?;
        r.check(!line.ends_with("no device"), || format!("{name}: {line}"));
        sleep(300);
        s.chord(&["alt", "f1"])?;
        sleep(300);
        s.type_text("term")?;
        s.chord(&["ret"])?;
        s.wait_serial("terminal: first output painted", Duration::from_secs(20))?;
        sleep(500);
        let mut play = |s: &mut Session, file: &str| -> Result<(), String> {
            let done = |rows: &[String]| has(rows, "0:01 / 0:01") && has(rows, "end=0");
            let rows = run_cmd(s, &format!("play {file}; echo end=$?"), 30, done)?;
            r.check(done(&rows), || format!("{name}: play {file}: {rows:?}"));
            sleep(200);
            Ok(())
        };
        play(&mut s, "44100.wav")?;
        // As loud as it gets: eight steps of 5, and two that change nothing.
        for _ in 0..10 {
            s.chord(&["volumeup"])?;
        }
        let shown = crate::e2e::shot(&mut s, &format!("sound-{name}"), out)?;
        play(&mut s, "48000.wav")?;
        s.chord(&["audiomute"])?;
        play(&mut s, "44100.wav")?;
        s.chord(&["audiomute"])?;
        // The indicator is above the middle of the panel.
        let (x, y) = (shown.w / 2, shown.h - 8 - 48 - 28 - 26);
        let light = |x: u32| shown.at(x, y);
        r.check(light(x) != light(x + 200), || {
            format!("{name}: the volume keys show nothing")
        });
        type_line(&mut s, "clear")?;
        let _ = dump(&mut s)?;
        // The device stops by itself, and QEMU ends its file.
        sleep(1000);
        let log = s.serial_lines();
        let _ = std::fs::write(
            out.join(format!("serial-sound-{name}.log")),
            log.join("\n") + "\n",
        );
        s.quit();
        bad += crate::e2e::bad_log_lines(&log);

        let sound = recorded(&to)?;
        let parts = parts(&sound);
        r.check(parts.len() == 2, || {
            format!("{name}: {} sounds, not two: {parts:?}", parts.len())
        });
        let gain = |percent: f64| LOUD * (percent / 100.0).powi(3);
        if let [(a, n), (b, m)] = parts[..] {
            check(
                &mut r,
                &format!("{name}: at 60 %"),
                &sound[a..a + n],
                gain(60.0),
            );
            check(
                &mut r,
                &format!("{name}: at 100 %"),
                &sound[b..b + m],
                gain(100.0),
            );
            // The first frame is silence, and so is not seen here.
            let from = &sound[b - 1..];
            let same = exact.iter().zip(from).filter(|(a, b)| a == b).count();
            r.check(same > RATE * 9 / 10, || {
                format!("{name}: of {RATE} frames {same} came out as they went in")
            });
        }
    }
    Ok((r, bad))
}
