//! `cargo xtask e2e`, wallpaper phase: what is behind the windows, pixel by pixel. The host makes
//! the same wallpapers with the same library and compares them with the screen. Three boots on a
//! scratch data disk (`target/e2e/wallpaper.img`, recreated every run):
//!
//! 1. The default. In Settings: another built-in one; the light theme, which has its own version
//!    of it; a picture (a JPEG with a name that is not ASCII) added with the file dialog, which is
//!    copied to `/data/wallpapers` as it is and shown as the host scales it.
//! 2. The picture again, from `desktop.conf`; and as the host asked for a slideshow there, a
//!    minute later the next one: a PNG written by QEMU. What was chosen stays in the file. The
//!    question about removing the first is open meanwhile, and that one is removed, not the next.
//! 3. The picture damaged on the disk: the default, a warning, and the choice stays in the file.
//!
//! Screenshots: `target/e2e/wallpaper-*.png`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use sora_gfx::{Size, Surface};

use crate::e2e::{Image, Report, shot};
use crate::e2e_settings::{click, open_settings};
use crate::screenshot::{Session, SessionOpts};

/// The picture as the person has it, and its name as a wallpaper.
const FROM: &str = "/Pictures/F\u{e9}rias na praia.JPG";
const ADDED: &str = "/wallpapers/F\u{e9}rias na praia.jpg";
const PNG: &str = "/wallpapers/Uma tela.png";
/// Shown through transparent parts (`user/compositor/src/wallload.rs`).
const GROUND: u32 = 0xff07_0b1c;
/// Places in the Settings window: the light theme, the wallpaper Aurora, "Add picture…"; and
/// "Remove", before the page is scrolled.
const LIGHT: (i32, i32) = (350, 202);
const AURORA: (i32, i32) = (300, 544);
const ADD: (i32, i32) = (700, 340);
const REMOVE: (i32, i32) = (594, 386);

fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

struct Phase<'a> {
    rest: &'a [String],
    quiet: bool,
    out: &'a Path,
    disk: PathBuf,
    bad: usize,
}

impl Phase<'_> {
    fn boot(&self) -> Result<Session, String> {
        let mut common = crate::parse(self.rest)?;
        common.disk = Some(self.disk.display().to_string());
        // The slideshow's minute, on top of a slow emulator.
        common.timeout.get_or_insert(240);
        let mut append = String::from("wmlog swcursor");
        if !common.append.is_empty() {
            append.push(' ');
            append.push_str(&std::mem::take(&mut common.append));
        }
        Session::start(&SessionOpts {
            common,
            ready: "compositor: ready".into(),
            quiet: self.quiet,
            append,
        })
    }

    /// Ends a boot: keeps its log, counts the kernel's warnings and errors.
    fn finish(&mut self, s: Session, n: u32) -> Vec<String> {
        let log = s.serial_lines();
        let path = self.out.join(format!("serial-wallpaper-{n}.log"));
        let _ = std::fs::write(path, log.join("\n") + "\n");
        s.quit();
        self.bad += crate::e2e::bad_log_lines(&log);
        log
    }

    fn on_disk<T>(&self, f: impl FnOnce(&mut Disk) -> sora_fs::Result<T>) -> Result<T, String> {
        let mut fs = sora_fs::host::open_image(&self.disk, false)?;
        let r = f(&mut fs).map_err(|e| format!("host: {e}"))?;
        fs.sync().map_err(|e| format!("host sync: {e}"))?;
        Ok(r)
    }

    fn conf(&self) -> Result<String, String> {
        let b = self.on_disk(|fs| fs.read_file("/etc/desktop.conf"))?;
        Ok(String::from_utf8_lossy(&b).into_owned())
    }
}

type Disk = sora_fs::Fs<sora_fs::host::FileDevice>;

/// How many of the points of a grid, right of `left` and above the panel, are not as in `want`.
fn wrong(img: &Image, want: &Surface, left: i32) -> (usize, usize) {
    let (mut all, mut wrong) = (0, 0);
    let pixels = want.pixels();
    for y in (3..img.h.saturating_sub(70)).step_by(7) {
        for x in (left.max(0) as u32 + 5..img.w).step_by(11) {
            // The pointer, in the middle until it is moved.
            if (img.w / 2 - 4..img.w / 2 + 24).contains(&x)
                && (img.h / 2 - 4..img.h / 2 + 32).contains(&y)
            {
                continue;
            }
            let (a, b) = (img.at(x, y), pixels[(y * img.w + x) as usize]);
            let far = (0..3).any(|k| (a >> (8 * k) & 0xff).abs_diff(b >> (8 * k) & 0xff) > 1);
            (all, wrong) = (all + 1, wrong + usize::from(far));
        }
    }
    (wrong, all)
}

/// Checks that the wallpaper on the screen is `want`, where no window covers it.
fn check(r: &mut Report, what: &str, img: &Image, want: &Surface, left: i32) {
    let (wrong, all) = wrong(img, want, left);
    r.check(all > 200 && wrong == 0, || {
        format!("{what}: {wrong} of {all} points are not as the host draws them")
    });
}

/// Waits until the wallpaper that the log line has is there, faded in.
fn shown(s: &mut Session, line: &str) -> Result<(), String> {
    s.wait_serial(
        &format!("compositor: wallpaper {line}"),
        Duration::from_secs(30),
    )?;
    sleep(900);
    Ok(())
}

pub fn run(rest: &[String], quiet: bool, out: &Path) -> Result<(Report, usize), String> {
    let mut r = Report::default();
    let disk = out.join("wallpaper.img");
    let mut p = Phase {
        rest,
        quiet,
        out,
        disk,
        bad: 0,
    };
    let photo = std::fs::read(crate::root().join("libs/jpeg/tests/pictures/420.jpg"));
    let photo = photo.map_err(|e| format!("420.jpg: {e}"))?;
    drop(sora_fs::host::create_image(&p.disk, 64 << 20)?);
    p.on_disk(|fs| {
        fs.mkdir_all("/Pictures")?;
        fs.write_file(FROM, &photo)
    })?;

    // 1. The built-in ones and a picture of one's own.
    let mut s = p.boot()?;
    let size = Size::new(s.screen.0 as i32, s.screen.1 as i32);
    let builtin = |id: &str, dark: bool| sora_wallpaper::builtin(id, size, dark);
    let scaled = |data: &[u8]| sora_wallpaper::picture(data, size, GROUND, 1 << 30);
    let screen = format!("{}x{}", size.w, size.h);
    let first = shot(&mut s, "wallpaper-1-default", out)?;
    check(&mut r, "the default", &first, &builtin("orbit", true), 0);
    let png = std::fs::read(out.join("wallpaper-1-default.png")).map_err(|e| e.to_string())?;
    let c = open_settings(&mut s)?;
    // The window covers the middle: from its right edge on.
    let right = c.0 + 860;
    shot(&mut s, "wallpaper-2-settings", out)?;
    click(&mut s, c.0 + AURORA.0, c.1 + AURORA.1)?;
    shown(&mut s, &format!("aurora {screen} dark in"))?;
    let img = shot(&mut s, "wallpaper-3-aurora", out)?;
    check(&mut r, "Aurora", &img, &builtin("aurora", true), right);
    click(&mut s, c.0 + LIGHT.0, c.1 + LIGHT.1)?;
    shown(&mut s, &format!("aurora {screen} in"))?;
    let img = shot(&mut s, "wallpaper-4-light", out)?;
    check(
        &mut r,
        "Aurora, light",
        &img,
        &builtin("aurora", false),
        right,
    );
    click(&mut s, c.0 + ADD.0, c.1 + ADD.1)?;
    sleep(700);
    for _ in 0..3 {
        s.chord(&["shift", "tab"])?;
    }
    s.chord(&["ctrl", "a"])?;
    // The dialog completes nothing: the whole path, with a letter that no key has.
    s.type_text("/data/Pictures")?;
    s.chord(&["ret"])?;
    sleep(500);
    shot(&mut s, "wallpaper-5-add", out)?;
    s.type_text("f")?;
    sleep(150);
    s.chord(&["ret"])?;
    let l = s.wait_serial("settings: wallpaper picture ", Duration::from_secs(20))?;
    r.check(l.ends_with(&format!("added as /data{ADDED}")), || l.clone());
    let name = ADDED.rsplit('/').next().unwrap_or("");
    shown(&mut s, &format!("{name} {screen} ("))?;
    let want = scaled(&photo).map_err(|e| e.to_string())?;
    let img = shot(&mut s, "wallpaper-6-picture", out)?;
    check(&mut r, "the picture", &img, &want, right);
    s.serial_line("sync")?;
    sleep(1500);
    p.finish(s, 1);
    let copy = p.on_disk(|fs| fs.read_file(ADDED));
    r.check(copy.as_ref() == Ok(&photo), || "the copy differs".into());
    let conf = p.conf()?;
    r.check(
        conf.contains(&format!("wallpaper = /data{ADDED}\n")) && conf.contains("theme = light"),
        || format!("desktop.conf after boot 1: {conf:?}"),
    );

    // 2. The same again, and the slideshow. Its first is the picture ("F" comes before "U").
    p.on_disk(|fs| {
        fs.write_file(PNG, &png)?;
        fs.write_file(
            "/etc/desktop.conf",
            (conf.clone() + "wallpaper_minutes = 1\n").as_bytes(),
        )
    })?;
    let conf = p.conf()?;
    let mut s = p.boot()?;
    let img = shot(&mut s, "wallpaper-7-next-boot", out)?;
    check(&mut r, "the picture, next boot", &img, &want, 0);
    let c = open_settings(&mut s)?;
    let right = c.0 + 860;
    click(&mut s, c.0 + REMOVE.0, c.1 + REMOVE.1)?;
    sleep(700);
    shot(&mut s, "wallpaper-8-remove", out)?;
    let l = s.wait_serial(
        "compositor: wallpaper Uma tela.png",
        Duration::from_secs(90),
    );
    r.check(l.is_ok(), || "the slideshow did not go on".into());
    sleep(900);
    let next = scaled(&png).map_err(|e| e.to_string())?;
    s.chord(&["ret"])?;
    let l = s.wait_serial("settings: wallpaper picture ", Duration::from_secs(20))?;
    r.check(l.ends_with(&format!("/data{ADDED} removed")), || l.clone());
    sleep(900);
    let img = shot(&mut s, "wallpaper-9-slideshow", out)?;
    check(&mut r, "the slideshow's next", &img, &next, right);
    s.serial_line("sync")?;
    sleep(1500);
    let log = p.finish(s, 2);
    let left = [ADDED, PNG].map(|f| p.on_disk(|fs| fs.read_file(f)).is_ok());
    r.check(left == [false, true], || {
        format!("after removing the first of two: {left:?}")
    });
    let warned = log.iter().any(|l| l.contains("compositor: warning"));
    r.check(!warned && p.conf()? == conf, || {
        "boot 2: a warning, or the slideshow wrote desktop.conf".into()
    });

    // 3. A damaged picture gives way to the default, but is still the one chosen.
    let conf = conf.replace("wallpaper_minutes = 1\n", "");
    p.on_disk(|fs| {
        fs.write_file("/etc/desktop.conf", conf.as_bytes())?;
        fs.write_file(ADDED, &photo[..photo.len() / 2])
    })?;
    let mut s = p.boot()?;
    let img = shot(&mut s, "wallpaper-10-damaged", out)?;
    check(
        &mut r,
        "a damaged picture",
        &img,
        &builtin("orbit", false),
        0,
    );
    s.serial_line("sync")?;
    sleep(1500);
    let log = p.finish(s, 3);
    let warnings = log.iter().filter(|l| l.contains("compositor: warning"));
    let warnings: Vec<_> = warnings.collect();
    r.check(warnings.len() == 1 && warnings[0].contains(name), || {
        format!("boot 3: {warnings:?}")
    });
    r.check(p.conf()? == conf, || "boot 3 changed desktop.conf".into());
    Ok((r, p.bad))
}
