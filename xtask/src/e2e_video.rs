//! `cargo xtask e2e`, video phase: a film on the screen and in the loudspeakers. The host decodes
//! the same film with the same libraries and compares:
//!
//! * Files opens it with the player, which plays it to its end; hardly a picture is left out;
//! * with the whole screen, the picture is as large as fits, and the controls and the pointer go
//!   away: every pixel is as the host paints it;
//! * standing still at its start it is the first picture, and 5 s later the one of that moment;
//! * QEMU wrote down the sound: the film's two tones, each on its side, as loud as the machine's
//!   volume says, and no longer than the film;
//! * a file that is no film is refused, and says why.
//!
//! The film: 6 s of `testsrc2` with 440 Hz on the left and 1000 Hz on the right, made with ffmpeg.

use std::path::{Path, PathBuf};
use std::time::Duration;

use sora_film::Film;
use sora_gfx::{Rect, Size, Surface, YuvImage, YuvPainter};

use crate::e2e::{Image, Report, shot};
use crate::e2e_sound::{gap, measure, parts, recorded};
use crate::qemu::SoundDevice;
use crate::screenshot::{Session, SessionOpts};

const FILM: &str = "xtask/fixtures/film.mp4";
const SECONDS: usize = 6;
/// Pictures a second.
const RATE: usize = 25;
/// The controls are no higher than this.
const CONTROLS: u32 = 80;

fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// The picture of the film at `at` milliseconds, on a black screen of this size, and where it is.
fn picture(film: &[u8], at: i64, screen: Size) -> Result<(Surface<'static>, Rect), String> {
    let mut film = Film::open(film).map_err(|e| e.to_string())?;
    film.seek(at * 1000);
    let shown = film.next(at * 1000).map_err(|e| e.to_string())?;
    let p = shown.ok_or("the film has no such picture")?.picture;
    let planes: [_; 3] = std::array::from_fn(|i| p.plane(i));
    let size = Size::new(p.shown[0] as i32, p.shown[1] as i32);
    let image = YuvImage {
        planes: planes.map(|(data, ..)| data),
        strides: planes.map(|(_, stride, _)| stride),
        size,
        bt709: p.colours.bt709,
        full: p.colours.full,
        turned: 0,
    };
    // It is less wide than the screen.
    let w = (screen.h * size.w + size.h / 2) / size.h;
    let place = Rect::new((screen.w - w) / 2, 0, w, screen.h);
    let mut s = Surface::new(screen.w, screen.h);
    let mut c = s.canvas();
    c.clear(sora_gfx::Color::BLACK);
    YuvPainter::new().paint(&mut c, &image, place);
    Ok((s, place))
}

/// Checks that the screen, but for its last `below` rows, is as the host paints it.
fn check(r: &mut Report, what: &str, img: &Image, want: &Surface, below: u32) {
    let pixels = want.pixels();
    let (mut wrong, mut first) = (0, None);
    for y in 0..img.h - below {
        for x in 0..img.w {
            if (img.at(x, y) ^ pixels[(y * img.w + x) as usize]) & 0xff_ffff != 0 {
                wrong += 1;
                first = first.or(Some((x, y)));
            }
        }
    }
    r.check(wrong == 0, || {
        format!("{what}: {wrong} pixels are not as the host paints them, the first at {first:?}")
    });
}

pub fn run(rest: &[String], quiet: bool, out: &Path) -> Result<(Report, usize), String> {
    let mut r = Report::default();
    let t = Duration::from_secs(20);
    let film = std::fs::read(crate::root().join(FILM)).map_err(|e| format!("{FILM}: {e}"))?;
    let disk = out.join("video.img");
    let mut fs = sora_fs::host::create_image(&disk, 64 << 20)?;
    crate::ssh::write_file(&mut fs, "/film.mp4", &film)?;
    crate::ssh::write_file(
        &mut fs,
        "/note.mp4",
        b"This is a text, whatever it is called.\n",
    )?;
    fs.sync().map_err(|e| e.to_string())?;
    drop(fs);
    let to: PathBuf = out.join("video.wav");
    let _ = std::fs::remove_file(&to);
    let mut common = crate::parse(rest)?;
    common.disk = Some(disk.display().to_string());
    common.timeout.get_or_insert(180);
    common.sound = Some(Some(SoundDevice::Virtio));
    common.audio = Some(format!("wav,path={},out.frequency=48000", to.display()));
    let mut s = Session::start(&SessionOpts {
        common,
        ready: "compositor: ready".into(),
        quiet,
        append: "wmlog theme=light".into(),
    })?;
    sleep(1000);

    // From Files, to the end.
    s.serial_line("run /bin/files /data &")?;
    s.wait_serial("files: window shown", t)?;
    sleep(1500);
    s.type_text("film")?;
    sleep(300);
    s.chord(&["ret"])?;
    let line = s.wait_serial("player: /data/film.mp4: ", t)?;
    r.check(line.ends_with("128 x 96, 6.0 s, with sound"), || {
        line.clone()
    });
    s.wait_serial("player: window shown", t)?;
    sleep(2500);
    shot(&mut s, "video-1-window", out)?;
    let end = s.wait_serial("player: the end: ", t)?;
    let numbers = end.split(|c: char| !c.is_ascii_digit());
    let numbers: Vec<usize> = numbers.filter_map(|n| n.parse().ok()).collect();
    let [.., seen, left_out] = numbers[..] else {
        return Err(format!("what was seen? {end}"));
    };
    r.check(
        seen + left_out <= SECONDS * RATE && seen > SECONDS * RATE * 9 / 10,
        || end.clone(),
    );

    // The whole screen: the controls and the pointer go away after 3 s.
    s.chord(&["f"])?;
    sleep(4500);
    let img = shot(&mut s, "video-2-screen", out)?;
    let screen = Size::new(img.w as i32, img.h as i32);
    let (last, place) = picture(&film, 5990, screen)?;
    r.check(place.w > screen.w / 2, || {
        format!("the picture is at {place:?}")
    });
    check(&mut r, "the last picture", &img, &last, 0);

    // From the start again, and to a stand; to the start, and 5 s on.
    s.chord(&["spc"])?;
    sleep(400);
    s.chord(&["spc"])?;
    sleep(300);
    for (key, at, what) in [("left", 0, "the first picture"), ("right", 5000, "at 5 s")] {
        s.chord(&[key])?;
        sleep(1200);
        let img = shot(&mut s, &format!("video-3-{key}"), out)?;
        check(&mut r, what, &img, &picture(&film, at, screen)?.0, CONTROLS);
        let bar = (0..screen.w as u32).any(|x| img.at(x, img.h - 5) & 0xff_ffff != 0);
        r.check(bar, || {
            format!("{what}: no controls, though it stands still")
        });
    }
    s.chord(&["esc"])?;
    sleep(700);
    let img = shot(&mut s, "video-4-window", out)?;
    r.check(img.at(2, 2) & 0xff_ffff != 0, || {
        "Escape does not give the desktop back".into()
    });

    s.serial_line("run /bin/player /data/note.mp4 &")?;
    let line = s.wait_serial("player: /data/note.mp4: ", t)?;
    r.check(!line.contains(" x "), || line.clone());
    sleep(1000);
    shot(&mut s, "video-5-refused", out)?;
    let log = s.serial_lines();
    let _ = std::fs::write(out.join("serial-video.log"), log.join("\n") + "\n");
    s.quit();
    let bad = crate::e2e::bad_log_lines(&log);

    // The sound: the film once, and the moment before it was stopped.
    let sound = recorded(&to)?;
    let all = parts(&sound);
    let &(from, len) = all.first().ok_or("no sound was played")?;
    r.check((SECONDS * 48000).abs_diff(len) < 4800, || {
        format!("{} ms of sound", len / 48)
    });
    let silent = gap(&sound[from..from + len]);
    r.check(silent < 48, || format!("{silent} frames of silence at the start"));
    // The machine is at 60 % of its volume, and the tones are at 40 %. AAC leaves noise of its own
    // in such pure tones: that is why this asks for less than the sound phase.
    let want = 0.4 * 0.6f64.powi(3);
    let windows: Vec<_> = sound[from..from + len]
        .chunks_exact(4800)
        .map(measure)
        .collect();
    let good = windows
        .iter()
        .filter(|(loud, rest)| *rest < 0.25 && loud.iter().all(|l| (l / want - 1.0).abs() < 0.15));
    let good = good.count();
    r.check(good + 4 >= windows.len(), || {
        format!("only {good} parts have the tones as loud as {want:.4}: {windows:.4?}")
    });
    Ok((r, bad))
}
