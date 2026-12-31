//! `cargo xtask e2e`, account phase: a data disk with one account that enters by itself. The
//! desktop and everything started from it run as that person, in their folder:
//!
//! * `init` says whose session it starts;
//! * a command typed in the Terminal runs as `ana`, starts in `/data/home/ana` and cannot
//!   write what is root's (seen from the serial console, which is root's);
//! * a program root starts is not let into ana's desktop;
//! * she has no password, so there is no login for her to pass: when her desktop falls it
//!   comes back by itself.
//!
//! Screenshots: `target/e2e/account-*.png`.

use std::path::Path;
use std::time::Duration;

use crate::e2e::{Report, shot};
use crate::screenshot::Session;

const USERS: &str = "next:1001\nana:1000:1000:Ana\n";
const GROUPS: &str = "admin:10:ana\nana:1000:\n";

/// A data disk with the account `ana`, its folder and the automatic entry.
pub fn prepare_disk(out: &Path) -> Result<String, String> {
    let p = out.join("account-disk.img");
    let _ = std::fs::remove_file(&p);
    let mut fs = sora_fs::host::create_image(&p, 32 << 20)?;
    let bad = |e: sora_fs::Error| e.to_string();
    fs.mkdir_all("/etc").map_err(bad)?;
    for (path, text) in [
        ("/etc/users", USERS),
        ("/etc/groups", GROUPS),
        ("/etc/autologin", "ana\n"),
    ] {
        fs.write_file(path, text.as_bytes()).map_err(bad)?;
    }
    let home = fs.mkdir_all("/home/ana").map_err(bad)?;
    fs.set_owner(home, 1000, 1000).map_err(bad)?;
    fs.set_mode(home, 0o700).map_err(bad)?;
    // Her own settings.
    let config = fs.mkdir_all("/home/ana/.config").map_err(bad)?;
    fs.set_owner(config, 1000, 1000).map_err(bad)?;
    fs.write_file("/home/ana/.config/desktop.conf", b"timezone = UTC+1\n")
        .map_err(bad)?;
    let tmp = fs.mkdir_all("/tmp").map_err(bad)?;
    fs.set_mode(tmp, 0o1777).map_err(bad)?;
    fs.unmount().map_err(bad)?;
    Ok(p.display().to_string())
}

pub fn run(s: &mut Session, out: &Path) -> Result<Report, String> {
    let mut r = Report::default();
    let wait = Duration::from_secs(20);
    std::thread::sleep(Duration::from_millis(300));
    r.check(
        s.serial_lines()
            .iter()
            .any(|l| l.contains("init: session of ana (uid 1000)")),
        || "init did not say it started ana's session".into(),
    );
    shot(s, "account-01-desktop", out)?;
    r.check(
        s.serial_lines().iter().any(|l| l.contains("tz +60 min")),
        || "ana's settings were not read from her folder".into(),
    );
    // Files starts in her folder, calls it Home and can make a folder there.
    s.chord(&["alt", "f1"])?;
    std::thread::sleep(Duration::from_millis(300));
    s.type_text("files")?;
    s.chord(&["ret"])?;
    s.wait_serial("Files \u{2014} Home", wait)?;
    std::thread::sleep(Duration::from_millis(500));
    s.chord(&["ctrl", "shift", "n"])?;
    std::thread::sleep(Duration::from_millis(400));
    s.type_text("made")?;
    s.chord(&["ret"])?;
    std::thread::sleep(Duration::from_millis(800));
    s.chord(&["alt", "f4"])?;
    std::thread::sleep(Duration::from_millis(300));

    s.chord(&["alt", "f1"])?;
    std::thread::sleep(Duration::from_millis(300));
    s.type_text("term")?;
    s.chord(&["ret"])?;
    s.wait_serial("terminal: first output painted", wait)?;
    std::thread::sleep(Duration::from_millis(300));
    // What ana may not do leaves no file; the rest is written down in her folder.
    for line in [
        "echo no > /data/etc/nope",
        "echo who=$(whoami) home=$HOME user=$USER > report",
        "id >> report",
        "echo pwd=$(pwd) >> report",
        "echo done > finished",
    ] {
        s.type_text(line)?;
        s.chord(&["ret"])?;
    }
    std::thread::sleep(Duration::from_millis(1500));
    shot(s, "account-02-terminal", out)?;

    // The serial console is root's and reads what she left.
    s.serial_line("test -d /data/home/ana/made && echo folder-$((1+1))")?;
    r.check(
        s.wait_serial("folder-2", Duration::from_secs(5)).is_ok(),
        || "Files did not make a folder in ana's folder".into(),
    );
    s.serial_line("cat /data/home/ana/report; ls /data/etc; echo listed-$((40+2))")?;
    s.wait_serial("listed-42", wait)?;
    let log = s.serial_lines();
    for want in [
        "who=ana home=/data/home/ana user=ana",
        "uid=1000",
        "pwd=/data/home/ana",
    ] {
        r.check(log.iter().any(|l| l.contains(want)), || {
            format!("ana's report lacks {want:?}")
        });
    }
    r.check(!log.iter().any(|l| l.trim_end() == "nope"), || {
        "ana wrote into /data/etc".into()
    });

    s.serial_line("/bin/about; echo about-$?")?;
    r.check(
        s.wait_serial("compositor: refused a client of another user", wait)
            .is_ok(),
        || "a program of root's was not refused by ana's desktop".into(),
    );

    s.chord(&["ctrl", "alt", "shift", "f12"])?;
    s.wait_serial("init: the session of ana ended", wait)?;
    let from = s.position();
    r.check(
        s.wait_serial("init: session of ana (uid 1000)", wait)
            .is_ok()
            && s.wait_serial("compositor: ready", wait).is_ok(),
        || "ana, who has no password, did not get her desktop back".into(),
    );
    r.check(
        !s.serial_lines()[from..]
            .iter()
            .any(|l| l.contains("compositor: greeter")),
        || "ana was asked for a password she does not have".into(),
    );
    Ok(r)
}
