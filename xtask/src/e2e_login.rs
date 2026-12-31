//! `cargo xtask e2e`, login phase: a data disk with no account. The first one is made on the
//! screen; then the session is locked, unlocked, signed out of and entered again, and a
//! desktop made to crash comes back asking for the password. The password checker is killed
//! while the screen is locked: nothing opens, and it comes back.
//!
//! Screenshots: `target/e2e/login-*.png`.

use std::path::Path;
use std::time::Duration;

use crate::e2e::{Report, shot};
use crate::screenshot::Session;
use sora_abi::rights;

/// A data disk with a file that was there before there were accounts.
pub fn prepare_disk(out: &Path) -> Result<String, String> {
    let p = out.join("login-disk.img");
    let _ = std::fs::remove_file(&p);
    let mut fs = sora_fs::host::create_image(&p, 32 << 20)?;
    let bad = |e: sora_fs::Error| e.to_string();
    fs.mkdir_all("/home").map_err(bad)?;
    fs.write_file("/home/old.txt", b"from before\n")
        .map_err(bad)?;
    fs.unmount().map_err(bad)?;
    Ok(p.display().to_string())
}

fn pause(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// Waits for a screen or a session, and for its first frame.
fn up(s: &mut Session, said: &str) -> Result<(), String> {
    // Argon2id and a new desktop under emulation take a while.
    s.wait_serial(said, Duration::from_secs(60))?;
    s.wait_serial("compositor: ready", Duration::from_secs(60))?;
    pause(400);
    Ok(())
}

/// What the serial console (root's) answers to `command`: whether it held.
fn holds(s: &mut Session, command: &str, mark: u32) -> Result<bool, String> {
    s.serial_line(&format!("{command} && echo held-$(({mark}+0))"))?;
    s.serial_line(&format!("echo asked-$(({mark}+0))"))?;
    let from = s.position();
    s.wait_serial(&format!("asked-{mark}"), Duration::from_secs(10))?;
    let held = format!("held-{mark}");
    Ok(s.serial_lines()[from..].iter().any(|l| l.contains(&held)))
}

fn lock(s: &mut Session) -> Result<(), String> {
    s.chord(&["meta_l", "l"])?;
    s.wait_serial("compositor: locked", Duration::from_secs(10))?;
    pause(400);
    Ok(())
}

/// The rights over the machine the compositor that came up last says it was given.
fn granted(s: &Session) -> Option<u32> {
    let lines = s.serial_lines();
    let said = |l: &String| {
        let (_, hex) = l.split_once("compositor: resource rights 0x")?;
        u32::from_str_radix(hex.trim(), 16).ok()
    };
    lines.iter().rev().find_map(said)
}

/// Kills the password checker from the console, `times` times: each time it takes longer to
/// come back (1, 2, 4 s). Returns when the last one ended.
fn kill_authd(s: &mut Session, times: u32) -> Result<(), String> {
    for n in 1..=times {
        s.serial_line("for p in $(ps | grep authd | cut -c 1-5); do kill $p; done")?;
        s.wait_serial("init: authd ended", Duration::from_secs(20))?;
        if n < times {
            s.wait_serial("init: authd started again", Duration::from_secs(20))?;
            pause(300);
        }
    }
    Ok(())
}

pub fn run(s: &mut Session, out: &Path) -> Result<Report, String> {
    let mut r = Report::default();
    let wait = Duration::from_secs(60);
    let (w, h) = s.screen;

    // 1. No account: the first one is made here. Passwords that differ make none.
    pause(300);
    r.check(
        s.serial_lines()
            .iter()
            .any(|l| l.contains("compositor: greeter: first account")),
        || "a disk without accounts did not show the first-account screen".into(),
    );
    shot(s, "login-01-first", out)?;
    r.check(
        granted(s) == Some(rights::BASIC | rights::MANAGE | rights::POWER),
        || format!("the greeter was given rights {:#x?}", granted(s)),
    );
    // No program gets a window beside it, root's own neither.
    s.serial_line("/bin/about &")?;
    // It looks for a desktop for a few seconds first.
    r.check(
        s.wait_serial("about: NOT_FOUND", Duration::from_secs(20))
            .is_ok(),
        || "a program was let in beside the greeter".into(),
    );
    s.type_text("ana")?;
    s.chord(&["tab"])?;
    s.type_text("secret1")?;
    s.chord(&["tab"])?;
    s.type_text("secret2")?;
    s.chord(&["ret"])?;
    pause(1500);
    r.check(!holds(s, "test -f /data/etc/users", 101)?, || {
        "passwords that differ made an account".into()
    });
    s.type_text("secret1")?;
    s.chord(&["ret"])?;
    s.type_text("secret1")?;
    s.chord(&["ret"])?;
    up(s, "init: session of ana (uid 1000)")?;
    r.check(holds(s, "test -f /data/home/ana/old.txt", 102)?, || {
        "what was in /data/home did not go to the first account".into()
    });
    r.check(
        granted(s).is_some_and(|g| g & (rights::NET_ADMIN | rights::SET_USER) == 0),
        || format!("ana's desktop was given rights {:#x?}", granted(s)),
    );

    // 2. A program of ana's, then the lock: nothing typed reaches it.
    s.chord(&["alt", "f1"])?;
    pause(300);
    s.type_text("term")?;
    s.chord(&["ret"])?;
    s.wait_serial("terminal: first output painted", wait)?;
    pause(500);
    let open = shot(s, "login-02-desktop", out)?;
    lock(s)?;
    let locked = shot(s, "login-03-locked", out)?;
    // The terminal is in the middle of the screen and the panel along the bottom: neither
    // shows through the lock (bottom strip, where the card never is).
    let strip = |i: &crate::e2e::Image| (0..w).map(|x| i.at(x, h - 8 - 24)).collect::<Vec<_>>();
    r.check(strip(&open) != strip(&locked), || {
        "the panel is still on the locked screen".into()
    });
    // As a password it is wrong; as a command it would leave a file.
    s.type_text("echo x > leak")?;
    s.chord(&["ret"])?;
    s.wait_serial("compositor: password refused", wait)?;
    r.check(!holds(s, "test -f /data/home/ana/leak", 103)?, || {
        "keys typed at the locked screen reached the terminal".into()
    });
    // With the checker dead the right password opens nothing either.
    s.type_text("secret1")?;
    kill_authd(s, 3)?;
    let from = s.position();
    s.chord(&["ret"])?;
    s.wait_serial("compositor: cannot ask authd", wait)?;
    s.wait_serial("init: authd started again", wait)?;
    pause(500);
    r.check(
        !s.serial_lines()[from..]
            .iter()
            .any(|l| l.contains("compositor: unlocked")),
        || "the lock opened without a password checker".into(),
    );
    s.type_text("secret1")?;
    s.chord(&["ret"])?;
    s.wait_serial("compositor: unlocked", wait)?;
    pause(500);
    s.type_text("echo y > back")?;
    s.chord(&["ret"])?;
    pause(1000);
    r.check(holds(s, "test -f /data/home/ana/back", 104)?, || {
        "the terminal did not get the keys back after unlocking".into()
    });
    r.check(holds(s, "test 1 = $(ps | grep -c terminal)", 105)?, || {
        "ps does not show ana's terminal".into()
    });
    // One that does not end with the terminal it was started from.
    for line in ["cp /bin/sh stay", "echo sleep 999 > s", "./stay s &"] {
        s.type_text(line)?;
        s.chord(&["ret"])?;
        pause(500);
    }
    r.check(holds(s, "test 1 = $(ps | grep -c stay)", 108)?, || {
        "ana's background program did not start".into()
    });

    // 3. Signing out ends her programs and asks again. The menu's rows from the bottom: shut
    //    down, restart, sign out.
    s.move_to(w - 8 - 6 - 19, h - 8 - 24)?;
    s.button("left", true)?;
    s.button("left", false)?;
    pause(400);
    for _ in 0..3 {
        s.chord(&["up"])?;
    }
    s.chord(&["ret"])?;
    s.wait_serial("compositor: sign out", wait)?;
    up(s, "compositor: greeter: login")?;
    shot(s, "login-04-signed-out", out)?;
    r.check(holds(s, "test 0 = $(ps | grep -c terminal)", 106)?, || {
        "ana's terminal outlived her session".into()
    });
    r.check(holds(s, "test 0 = $(ps | grep -c stay)", 109)?, || {
        "ana's background program outlived her session".into()
    });

    // 4. Her name is there already. A wrong password lets nobody in, and the third in a row
    //    makes the right one wait 4 s.
    for again in [1500, 2500, 0] {
        s.type_text("wrong-one")?;
        s.chord(&["ret"])?;
        s.wait_serial("compositor: password refused (Denied)", wait)?;
        pause(again);
    }
    s.type_text("secret1")?;
    s.chord(&["ret"])?;
    s.wait_serial("compositor: password refused (Wait(", wait)?;
    pause(4500);
    s.type_text("secret1")?;
    s.chord(&["ret"])?;
    up(s, "init: session of ana (uid 1000)")?;

    // 5. Crashing a locked desktop opens nothing.
    lock(s)?;
    s.chord(&["ctrl", "alt", "shift", "f12"])?;
    s.wait_serial("init: the session of ana ended", wait)?;
    let from = s.position();
    up(s, "compositor: greeter: login")?;
    r.check(
        !s.serial_lines()[from..]
            .iter()
            .any(|l| l.contains("init: session of")),
        || "a crashed desktop came back without a password".into(),
    );
    shot(s, "login-05-after-crash", out)?;
    Ok(r)
}
