//! `cargo xtask e2e`, files phase: the file manager (`/bin/files`) driven like a user on a
//! scratch data disk prepared from the host, and the disk checked from the host afterwards:
//!
//! * the app starts on a given folder, lists it (serial log) and draws the rows;
//! * it creates the home folder layout on first use (`/data/home/Documents`, ...);
//! * a folder created through the UI (Ctrl+Shift+N), renamed (F2), a file copied from the
//!   read-only system image (`/bin/about`, Ctrl+C / Ctrl+V), another deleted (Delete +
//!   confirmation) — all of it is on the disk image afterwards, which passes `fsck`;
//! * pasting into the read-only system image fails with a message, not a crash;
//! * opening a program from the list launches it; opening a text file starts the editor
//!   (or explains that none is installed);
//! * "Other disks" in the sidebar shows the volumes of other systems; a folder copied from
//!   one arrives whole but for what cannot be copied, which is told, and nothing can be made
//!   there. Those disks do not change;
//! * a copy takes the place of what is there only if it is whole and the disk has no doubts;
//! * the serial log holds no panic, no protocol error.
//!
//! Screenshots: `target/e2e/files-*.png`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use sora_fs::Kind;

use crate::e2e::{Image, Report, shot};
use crate::screenshot::Session;

const DISK_MIB: u64 = 64;
/// The middle of the row "Other disks" of the sidebar, from the top of the window's content.
const OTHER_DISKS_Y: i32 = 384;

fn disk_path(out: &Path) -> PathBuf {
    out.join("files-disk.img")
}

/// A fresh formatted data disk: `/e2e/hello.txt` and `/e2e/sub/notes.txt`; no `/home`
/// (the app creates it).
pub fn prepare_disk(out: &Path) -> Result<String, String> {
    let p = disk_path(out);
    let mut fs = sora_fs::host::create_image(&p, DISK_MIB << 20)?;
    let e = |x: sora_fs::Error| x.to_string();
    let sub = fs.mkdir_all("/e2e/sub").map_err(e)?;
    let dir = fs.resolve("/e2e").map_err(e)?;
    let hello = fs.create(dir, "hello.txt", Kind::File).map_err(e)?;
    fs.write_at(hello, 0, b"hello from the host\n").map_err(e)?;
    let notes = fs.create(sub, "notes.txt", Kind::File).map_err(e)?;
    fs.write_at(notes, 0, b"some notes\n").map_err(e)?;
    fs.sync().map_err(e)?;
    Ok(p.display().to_string())
}

fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// Ctrl+L, a path, Enter; waits until the folder is listed.
fn goto(s: &mut Session, path: &str) -> Result<(), String> {
    s.chord(&["ctrl", "l"])?;
    sleep(80);
    s.type_text(path)?;
    s.chord(&["ret"])?;
    s.wait_serial(&format!("files: listed {path} ("), Duration::from_secs(10))?;
    sleep(150);
    Ok(())
}

/// Types a name's first letters: the list jumps to it (type-ahead).
fn pick(s: &mut Session, prefix: &str) -> Result<(), String> {
    sleep(1100); // a fresh type-ahead
    s.type_text(prefix)?;
    sleep(150);
    Ok(())
}

/// Pastes over what is there: the buttons of the question are Cancel, Skip, Replace, Keep Both.
fn paste_and_replace(s: &mut Session) -> Result<(), String> {
    s.chord(&["ctrl", "v"])?;
    sleep(400);
    for key in ["tab", "tab", "tab", "spc"] {
        s.chord(&[key])?;
        sleep(50);
    }
    Ok(())
}

fn luma(c: u32) -> u32 {
    (((c >> 16) & 0xff) * 299 + ((c >> 8) & 0xff) * 587 + (c & 0xff) * 114) / 1000
}

/// Pixels darker than `max` in a rectangle.
fn dark(img: &Image, x: i32, y: i32, w: i32, h: i32, max: u32) -> u32 {
    let mut n = 0;
    for yy in y.max(0)..(y + h).min(img.h as i32) {
        for xx in x.max(0)..(x + w).min(img.w as i32) {
            if luma(img.at(xx as u32, yy as u32)) < max {
                n += 1;
            }
        }
    }
    n
}

/// `compositor: window c1w1 "Files — e2e" frame 190,30 900x615 content 191,66 898x578 ...`
fn files_content(line: &str) -> Option<(i32, i32, i32, i32)> {
    let rest = line.split(" content ").nth(1)?;
    let mut f = rest.split_whitespace();
    let (x, y) = f.next()?.split_once(',')?;
    let (w, h) = f.next()?.split_once('x')?;
    Some((
        x.parse().ok()?,
        y.parse().ok()?,
        w.parse().ok()?,
        h.parse().ok()?,
    ))
}

pub fn run(s: &mut Session, out: &Path) -> Result<Report, String> {
    let mut r = Report::default();
    let t = Duration::from_secs(10);
    // Let the desktop settle (a busy guest drops serial input).
    sleep(1000);
    s.serial_line("run /bin/files /data/e2e &")?;
    s.wait_serial("files: created the home folder /data/home", t)?;
    let l = s.wait_serial("files: listed /data/e2e (", t)?;
    r.check(l.contains("(2 entries)"), || format!("first listing: {l}"));
    s.wait_serial("files: window shown", t)?;
    let w = s.wait_serial("\"Files \u{2014} e2e\"", t)?;
    let (cx, cy, cw, ch) = files_content(&w).ok_or_else(|| format!("no geometry in {w:?}"))?;
    sleep(400);
    let img = shot(s, "files-1-listed", out)?;
    // Rows: the list (right of the 188 px sidebar, below the toolbar and header) has text.
    let n = dark(&img, cx + 200, cy + 80, cw - 220, 70, 120);
    r.check(n > 80, || format!("listed rows: only {n} dark pixels"));
    let n = dark(&img, cx + 10, cy + 60, 170, 200, 120);
    r.check(n > 150, || format!("sidebar: only {n} dark pixels"));
    r.check(ch > 300, || format!("window content only {ch} px high"));

    // New folder, then rename it.
    s.chord(&["ctrl", "shift", "n"])?;
    sleep(300);
    s.type_text("made-by-e2e")?;
    s.chord(&["ret"])?;
    s.wait_serial("files: created /data/e2e/made-by-e2e", t)?;
    s.wait_serial("files: listed /data/e2e (3 entries)", t)?;
    sleep(200);
    shot(s, "files-2-created", out)?;
    s.chord(&["f2"])?;
    sleep(300);
    s.type_text("renamed-e2e")?;
    s.chord(&["ret"])?;
    s.wait_serial(
        "files: renamed /data/e2e/made-by-e2e -> /data/e2e/renamed-e2e",
        t,
    )?;
    s.wait_serial("files: listed /data/e2e (3 entries)", t)?;

    // Copy a program from the system image to the data disk.
    goto(s, "/bin")?;
    pick(s, "about")?;
    s.chord(&["ctrl", "c"])?;
    goto(s, "/data/e2e")?;
    s.chord(&["ctrl", "v"])?;
    let l = s.wait_serial("files: copy ", t)?;
    r.check(l.contains("copy done: 1 items"), || format!("copy: {l}"));
    s.wait_serial("files: listed /data/e2e (4 entries)", t)?;
    sleep(200);
    shot(s, "files-3-copied", out)?;

    // Delete with confirmation.
    pick(s, "hello")?;
    s.chord(&["delete"])?;
    sleep(400);
    let img = shot(s, "files-4-confirm", out)?;
    // The dialog's scrim darkens the window.
    let before = dark(&img, cx + 200, cy + ch - 120, 200, 60, 200);
    r.check(before > 5000, || {
        format!("delete confirmation scrim: only {before} darker pixels")
    });
    s.chord(&["ret"])?;
    let l = s.wait_serial("files: delete ", t)?;
    r.check(l.contains("delete done: 1 items"), || {
        format!("delete: {l}")
    });
    s.wait_serial("files: listed /data/e2e (3 entries)", t)?;

    // Pasting into the read-only system image is refused with a message.
    goto(s, "/")?;
    s.chord(&["ctrl", "v"])?;
    let l = s.wait_serial("files: error:", t)?;
    r.check(l.contains("read-only"), || format!("paste into /: {l}"));
    sleep(200);
    shot(s, "files-5-readonly", out)?;

    // Opening a program launches it.
    goto(s, "/bin")?;
    pick(s, "about")?;
    s.chord(&["ret"])?;
    s.wait_serial("files: launched /bin/about", t)?;
    s.wait_serial("about: window shown", t)?;
    sleep(300);
    s.chord(&["alt", "f4"])?;
    sleep(400);

    // A text file goes to the editor (or a clear message when there is none).
    goto(s, "/data/e2e/sub")?;
    pick(s, "notes")?;
    s.chord(&["ret"])?;
    let l = s.wait_serial("notes.txt", t)?;
    r.check(
        l.contains("opened /data/e2e/sub/notes.txt with /bin/editor")
            || l.contains("no text editor is installed"),
        || format!("open text: {l}"),
    );
    sleep(300);
    shot(s, "files-6-text", out)?;

    // The disks of other systems, from the sidebar's last place (32 px rows).
    s.chord(&["alt", "f4"])?;
    sleep(400);
    crate::e2e_display::click(s, cx + 60, cy + OTHER_DISKS_Y)?;
    let l = s.wait_serial("files: listed /disks (", t)?;
    // x86_64 has the one it starts from too.
    let all = l.contains("(7 entries)") || l.contains("(8 entries)");
    r.check(all, || format!("other disks: {l}"));
    sleep(300);
    shot(s, "files-7-other-disks", out)?;
    goto(s, "/disks/sda2-SORAEXT4")?;
    s.chord(&["ctrl", "shift", "n"])?;
    let l = s.wait_serial("files: error:", t)?;
    r.check(l.contains("a disk of another system"), || {
        format!("new folder on another system: {l}")
    });
    pick(s, "links")?;
    s.chord(&["ctrl", "c"])?;
    goto(s, "/data/e2e")?;
    s.chord(&["ctrl", "v"])?;
    let l = s.wait_serial("files: copy ", t)?;
    r.check(l.contains("copy done:"), || format!("copy: {l}"));
    let l = s.wait_serial(" left out, the first at ", t)?;
    r.check(l.contains("files: 4 left out"), || format!("left out: {l}"));
    sleep(200);
    shot(s, "files-8-left-out", out)?;

    // A damaged folder: what can be read of it is shown, and copied, and the rest is told.
    goto(s, "/disks/nvme0n1p5-SORAEXT2/photos")?;
    let told = "files: error: Some of this folder is missing";
    let told = s.serial_lines().iter().any(|l| l.contains(told));
    r.check(told, || "nothing tells that a folder is damaged".into());
    sleep(200);
    shot(s, "files-9-damaged", out)?;
    goto(s, "/disks/nvme0n1p5-SORAEXT2")?;
    pick(s, "photos")?;
    s.chord(&["ctrl", "c"])?;
    goto(s, "/data/e2e")?;
    s.chord(&["ctrl", "v"])?;
    // The part that cannot be read, and the second of two files with one name.
    let l = s.wait_serial(" left out, the first at ", t)?;
    r.check(l.contains("files: 2 left out"), || format!("left out: {l}"));

    // A file that lost a block is copied, and told; but it does not take the place of another.
    const LOST: &str = "/disks/nvme0n1p5-SORAEXT2/data";
    let told = format!("files: 1 copied but doubtful, the first at {LOST}/holes.bin");
    goto(s, LOST)?;
    pick(s, "holes")?;
    s.chord(&["ctrl", "c"])?;
    goto(s, "/data/e2e/sub")?;
    s.chord(&["ctrl", "v"])?;
    s.wait_serial(&told, t)?;
    s.wait_serial("files: listed /data/e2e/sub (2 entries)", t)?;
    paste_and_replace(s)?;
    s.wait_serial(&told, t)?;
    let l = s.wait_serial("files: error:", t)?;
    r.check(l.contains("\u{201c}holes (2).bin\u{201d}"), || {
        format!("where the copy is: {l}")
    });
    s.wait_serial("files: listed /data/e2e/sub (3 entries)", t)?;
    sleep(200);
    shot(s, "files-10-doubtful", out)?;
    // A good one does, and nothing else is left of it.
    goto(s, "/bin")?;
    pick(s, "about")?;
    s.chord(&["ctrl", "c"])?;
    goto(s, "/data/e2e")?;
    paste_and_replace(s)?;
    let l = s.wait_serial("files: copy ", t)?;
    r.check(l.contains("copy done: 1 items"), || format!("replace: {l}"));

    // Make it durable, then close the window.
    s.serial_line("sync")?;
    s.serial_line("echo e2e-synced")?;
    let synced = (0..100).any(|_| {
        sleep(50);
        s.serial_lines()
            .iter()
            .any(|l| l.trim_end() == "e2e-synced")
    });
    r.check(synced, || "sync did not finish".into());

    let log = s.serial_lines();
    let bad: Vec<&String> = log
        .iter()
        .filter(|l| {
            l.contains("panic") || l.contains("compositor error") || l.contains("dropping a watch")
        })
        .collect();
    r.check(bad.is_empty(), || format!("bad log lines: {bad:?}"));
    // What the kernel says of the disks that `disk::other_disks` damaged, each thing once.
    let said: Vec<&String> = log.iter().filter(|l| l.contains("] disks: ")).collect();
    let want = [
        "usb0: not shut down cleanly",
        "ext2 nvme0n1p5: damaged: a part of this folder cannot be read",
        "ext2 nvme0n1p5: damaged: a file with more or fewer blocks than it says",
    ];
    let right = said.len() == want.len() && said.iter().zip(want).all(|(l, w)| l.contains(w));
    r.check(right, || format!("about the other disks: {said:?}"));
    let errors = log.iter().filter(|l| l.contains("files: error:")).count();
    r.check(errors <= 8, || {
        format!(
            "{errors} error messages from files (want two of read-only folders, that of the \
             damaged one, four copies', maybe the editor one)"
        )
    });
    Ok(r)
}

/// After the session: the disk image holds what the UI did, and is consistent.
pub fn check_disk(out: &Path, r: &mut Report) -> Result<(), String> {
    let mut fs = sora_fs::host::open_image(&disk_path(out), true)?;
    let kind =
        |fs: &mut sora_fs::Fs<_>, p: &str| fs.resolve(p).and_then(|i| fs.stat(i)).map(|s| s.kind);
    for d in [
        "/home",
        "/home/Documents",
        "/home/Downloads",
        "/home/Pictures",
        "/home/Music",
        "/e2e/renamed-e2e",
    ] {
        let k = kind(&mut fs, d);
        r.check(matches!(k, Ok(Kind::Dir)), || {
            format!("{d} on the disk: {k:?}")
        });
    }
    for gone in ["/e2e/made-by-e2e", "/e2e/hello.txt"] {
        r.check(fs.resolve(gone).is_err(), || {
            format!("{gone} still on the disk")
        });
    }
    let about = fs.resolve("/e2e/about").and_then(|i| fs.stat(i));
    r.check(
        about
            .as_ref()
            .is_ok_and(|s| s.kind == Kind::File && s.size > 10_000),
        || format!("/e2e/about on the disk: {about:?}"),
    );
    // What came from the ext4 volume: the links to files, as those files.
    for (path, want) in [
        ("/e2e/links/caf\u{e9}.txt", 9),
        ("/e2e/links/file", 14),
        ("/e2e/links/absolute", 300_000),
    ] {
        let s = fs.resolve(path).and_then(|i| fs.stat(i));
        r.check(s.as_ref().is_ok_and(|s| s.size == want), || {
            format!("{path} on the disk: {s:?}")
        });
    }
    for path in ["/e2e/links/self", "/e2e/links/folder", "/e2e/links/broken"] {
        r.check(fs.resolve(path).is_err(), || format!("{path} was copied"));
    }
    // From the damaged folder: 150 but for the 31 after the damage and one that has the name of
    // another.
    let photos = fs.resolve("/e2e/photos").and_then(|i| fs.stat(i));
    r.check(photos.as_ref().is_ok_and(|s| s.entries == 118), || {
        format!("/e2e/photos on the disk: {photos:?}")
    });
    // The doubtful file, and the copy that did not replace it.
    for path in ["/e2e/sub/holes.bin", "/e2e/sub/holes (2).bin"] {
        let s = fs.resolve(path).and_then(|i| fs.stat(i));
        r.check(s.as_ref().is_ok_and(|s| s.size == 1_294_336), || {
            format!("{path} on the disk: {s:?}")
        });
    }
    r.check(fs.resolve("/e2e/about (2)").is_err(), || {
        "the copy of about is beside it".into()
    });
    let same = crate::disk::check_other_disks(&crate::root().join("target").join("vibeos"));
    r.check(same.is_ok(), || format!("other disks: {same:?}"));
    let f = fs.fsck().map_err(|e| e.to_string())?;
    r.check(f.errors.is_empty(), || format!("fsck: {:?}", f.errors));
    Ok(())
}
