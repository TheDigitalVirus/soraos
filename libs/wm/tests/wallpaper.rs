//! The wallpaper: made by the host, faded in, fallbacks that are not saved, the slideshow's
//! timer, theme and mode changes.

#![allow(dead_code)]

#[path = "common/raw.rs"]
mod raw;

use raw::Raw;
use sora_gfx::Surface;
use sora_proto::{Event, Request, Setting, Settings};
use sora_wm::*;

const PIC: &str = "/data/wallpapers/beach.png";
const SCREEN: Size = Size { w: 320, h: 200 };

fn solid(size: Size, p: u32) -> Surface<'static> {
    let mut s = Surface::new(size.w, size.h);
    s.pixels_mut().fill(p);
    s
}

/// The wallpapers asked for since the last call.
fn loads(r: &mut Raw) -> Vec<(String, Size, bool)> {
    let mut out = Vec::new();
    r.actions.retain(|a| match a {
        HostAction::LoadWallpaper { name, size, dark } => {
            out.push((name.clone(), *size, *dark));
            false
        }
        _ => true,
    });
    out
}

fn load(name: &str, dark: bool) -> (String, Size, bool) {
    (name.into(), SCREEN, dark)
}

/// The settings to be saved since the last call.
fn saved(r: &mut Raw) -> Vec<Setting> {
    let mut out = Vec::new();
    r.actions.retain(|a| match a {
        HostAction::SettingChanged { setting } => {
            out.push(setting.clone());
            false
        }
        _ => true,
    });
    out
}

fn last_settings(r: &mut Raw, c: ClientId) -> Option<Settings> {
    r.take(c).into_iter().rev().find_map(|e| match e {
        Event::FullSettings { settings } => Some(settings),
        _ => None,
    })
}

/// A subscribed client.
fn watcher(r: &mut Raw) -> ClientId {
    let c = r.client();
    r.req(c, Request::GetFullSettings);
    r.take(c);
    c
}

/// The desktop where nothing else is drawn: well above the panel.
fn upper(r: &Raw) -> Vec<u32> {
    let w = r.fb.width() as usize;
    r.fb.pixels()[..w * 100].to_vec()
}

fn drawn(name: &str, dark: bool) -> Vec<u32> {
    sora_wallpaper::builtin(name, SCREEN, dark).pixels()[..SCREEN.w as usize * 100].to_vec()
}

fn px(r: &Raw) -> u32 {
    r.fb.pixel(3, 3).unwrap()
}

fn config() -> Config {
    Config {
        screen: SCREEN,
        ..Config::default()
    }
}

/// With a host that draws the built-in ones; the first frame is out.
fn raw(cfg: Config) -> Raw {
    let mut r = Raw::with(cfg);
    r.wait(100);
    r.actions.clear();
    r
}

#[test]
fn the_first_one_is_on_the_first_frame() {
    let mut r = Raw::bare(config());
    r.drain();
    assert_eq!(loads(&mut r), vec![load("orbit", true)]);
    assert!(r.eng.wallpaper_loaded(
        r.now,
        "orbit",
        SCREEN,
        true,
        Some(solid(SCREEN, 0xff0a0b0c))
    ));
    r.frame();
    assert_eq!(px(&r), 0xff0a0b0c);
    // Later than that: a plain colour first, then a fade.
    let mut r = Raw::bare(Config {
        wallpaper: PIC.into(),
        ..config()
    });
    r.drain();
    assert_eq!(loads(&mut r), vec![load(PIC, false)]);
    r.wait(50);
    let plain = px(&r);
    assert!(upper(&r).iter().all(|&p| p == plain));
    assert!(!r.eng.wants_frame(), "nothing is drawn while it waits");
    assert!(
        r.eng
            .wallpaper_loaded(r.now, PIC, SCREEN, false, Some(solid(SCREEN, 0xffffffff)))
    );
    r.wait(FADE_MS / 2);
    let mid = px(&r);
    assert!(mid > plain && mid < 0xffffffff, "{plain:08x} {mid:08x}");
    r.wait(FADE_MS);
    assert_eq!(px(&r), 0xffffffff);
    assert!(!r.eng.wants_frame(), "the fade ends");
    // An unknown name in the configuration means the default.
    let r = Raw::bare(Config {
        wallpaper: "/etc/passwd".into(),
        wallpaper_minutes: 60_000,
        ..config()
    });
    assert_eq!(
        (
            r.eng.settings().wallpaper.as_str(),
            r.eng.settings().wallpaper_minutes
        ),
        ("orbit", 1440)
    );
}

#[test]
fn a_new_one_fades_in_and_is_saved() {
    let mut r = raw(config());
    let c = watcher(&mut r);
    let old = upper(&r);
    assert_eq!(old, drawn("orbit", true));
    assert!(r.eng.change_setting(Setting::Wallpaper("oxide".into())));
    r.drain();
    assert_eq!(saved(&mut r), vec![Setting::Wallpaper("oxide".into())]);
    assert_eq!(
        last_settings(&mut r, c).map(|s| s.wallpaper),
        Some("oxide".into())
    );
    r.wait(FADE_MS / 2);
    let mid = upper(&r);
    r.wait(FADE_MS);
    let new = upper(&r);
    assert_eq!(new, drawn("oxide", true), "it ends on exactly the new one");
    // Halfway through, about halfway between.
    let far = |a: &[u32], b: &[u32]| -> u64 {
        a.iter()
            .zip(b)
            .flat_map(|(a, b)| {
                [16, 8, 0].map(|s| ((a >> s & 255) as i64 - (b >> s & 255) as i64).unsigned_abs())
            })
            .sum()
    };
    let (all, part) = (far(&old, &new), far(&old, &mid));
    assert!(
        part * 10 > all * 4 && part * 10 < all * 6,
        "{part} of {all}"
    );
    assert!(!r.eng.wants_frame(), "the fade ends");
    // The same again: accepted, nothing to save; what is not a wallpaper: refused.
    assert!(r.eng.change_setting(Setting::Wallpaper("oxide".into())));
    for bad in [
        "",
        "lagoon",
        "/etc/beach.png",
        "/data/wallpapers/",
        "/data/wallpapers/.x.png",
        "/data/wallpapers/a/b.png",
        "/data/wallpapers/a.gif",
    ] {
        assert!(
            !r.eng.change_setting(Setting::Wallpaper(bad.into())),
            "{bad}"
        );
    }
    assert!(!r.eng.change_setting(Setting::WallpaperMinutes(1441)));
    r.drain();
    assert!(saved(&mut r).is_empty() && loads(&mut r).is_empty());
}

#[test]
fn a_fade_can_be_interrupted() {
    let mut r = raw(config());
    r.eng.change_setting(Setting::Wallpaper("oxide".into()));
    r.drain();
    r.wait(FADE_MS / 2);
    let mid = upper(&r);
    r.eng.change_setting(Setting::Wallpaper("aurora".into()));
    r.drain();
    r.wait(16);
    // It goes on from what is on the screen, without a jump.
    let next = upper(&r);
    let jump = mid
        .iter()
        .zip(&next)
        .map(|(a, b)| ((a & 255) as i32 - (b & 255) as i32).abs())
        .max()
        .unwrap();
    assert!(jump < 12, "{jump}");
    r.wait(2 * FADE_MS);
    assert_eq!(upper(&r), drawn("aurora", true));
}

#[test]
fn only_the_last_one_asked_for_is_used() {
    let mut r = Raw::bare(config());
    r.eng.wallpaper_loaded(
        r.now,
        "orbit",
        SCREEN,
        true,
        Some(solid(SCREEN, 0xff101010)),
    );
    r.wait(50);
    r.actions.clear();
    assert!(r.eng.change_setting(Setting::Wallpaper(PIC.into())));
    r.drain();
    assert_eq!(loads(&mut r), vec![load(PIC, false)]);
    // Nothing changes until it arrives.
    r.wait(100);
    assert_eq!(px(&r), 0xff101010);
    // Another one, another size, the other theme's: late answers, ignored.
    let big = Size::new(640, 400);
    let pic = |size| Some(solid(size, 0xff112233));
    assert!(!r.eng.wallpaper_loaded(
        r.now,
        "/data/wallpapers/other.png",
        SCREEN,
        false,
        pic(SCREEN)
    ));
    assert!(!r.eng.wallpaper_loaded(r.now, PIC, big, false, pic(big)));
    assert!(
        !r.eng
            .wallpaper_loaded(r.now, PIC, SCREEN, true, pic(SCREEN))
    );
    assert!(!r.eng.wallpaper_loaded(r.now, "orbit", SCREEN, true, None));
    assert!(!r.eng.wants_frame());
    assert!(
        r.eng
            .wallpaper_loaded(r.now, PIC, SCREEN, false, pic(SCREEN))
    );
    r.wait(2 * FADE_MS);
    assert_eq!(px(&r), 0xff112233);
    assert_eq!(r.eng.settings().wallpaper, PIC);
    // Once used, the same answer again is not wanted either.
    assert!(
        !r.eng
            .wallpaper_loaded(r.now, PIC, SCREEN, false, pic(SCREEN))
    );
}

#[test]
fn an_unreadable_picture_gives_way_to_the_default_without_saving() {
    let mut r = raw(Config {
        wallpaper: "nebula".into(),
        ..config()
    });
    let c = watcher(&mut r);
    r.eng.change_setting(Setting::Wallpaper(PIC.into()));
    r.drain();
    assert_eq!(saved(&mut r), vec![Setting::Wallpaper(PIC.into())]);
    assert_eq!(loads(&mut r), vec![load(PIC, false)]);
    r.take(c);
    assert!(r.eng.wallpaper_loaded(r.now, PIC, SCREEN, false, None));
    r.drain();
    assert_eq!(
        last_settings(&mut r, c).map(|s| s.wallpaper),
        Some("orbit".into())
    );
    assert!(saved(&mut r).is_empty(), "the choice stays saved");
    r.wait(2 * FADE_MS);
    assert_eq!(upper(&r), drawn("orbit", true));
    // A default that cannot be made is not asked for for ever.
    let mut r = Raw::bare(config());
    r.drain();
    loads(&mut r);
    assert!(r.eng.wallpaper_loaded(r.now, "orbit", SCREEN, true, None));
    r.wait(100);
    assert!(loads(&mut r).is_empty());
}

#[test]
fn the_slideshow_asks_for_the_next_one_and_does_not_save() {
    let next = |r: &mut Raw| -> Vec<String> {
        let mut out = Vec::new();
        r.actions.retain(|a| match a {
            HostAction::NextWallpaper { current } => {
                out.push(current.clone());
                false
            }
            _ => true,
        });
        out
    };
    let mut r = raw(Config {
        clock: false,
        ..config()
    });
    assert_eq!(r.eng.next_deadline(), None);
    assert!(r.eng.change_setting(Setting::WallpaperMinutes(5)));
    r.drain();
    assert_eq!(saved(&mut r), vec![Setting::WallpaperMinutes(5)]);
    assert_eq!(r.eng.settings().wallpaper_minutes, 5);
    let due = r.now + 5 * 60_000;
    assert_eq!(r.eng.next_deadline(), Some(due));
    r.wait(5 * 60_000 - 100);
    assert!(next(&mut r).is_empty());
    r.wait(200);
    assert_eq!(next(&mut r), ["orbit"]);
    r.eng.rotate_wallpaper(PIC);
    r.drain();
    assert_eq!(loads(&mut r), vec![load(PIC, false)]);
    assert!(saved(&mut r).is_empty(), "its choices are not saved");
    assert_eq!(r.eng.settings().wallpaper, PIC);
    // Nothing else to show: it is asked again an interval later.
    r.wait(5 * 60_000 + 100);
    assert_eq!(next(&mut r), [PIC]);
    r.eng.rotate_wallpaper(PIC);
    r.eng.rotate_wallpaper("nonsense");
    r.drain();
    assert!(loads(&mut r).is_empty());
    // The user's own choice starts the wait again.
    r.wait(3 * 60_000);
    r.eng.change_setting(Setting::Wallpaper("atom".into()));
    r.drain();
    r.wait(5 * 60_000 - 1000);
    assert!(next(&mut r).is_empty());
    r.wait(2000);
    assert_eq!(next(&mut r), ["atom"]);
    // Off: no more wake-ups for it.
    r.eng.change_setting(Setting::WallpaperMinutes(0));
    r.wait(2 * FADE_MS);
    assert_eq!(r.eng.next_deadline(), None);
}

#[test]
fn a_mode_change_makes_it_again() {
    let mut r = raw(Config {
        wallpaper: PIC.into(),
        ..config()
    });
    r.eng
        .wallpaper_loaded(r.now, PIC, SCREEN, false, Some(solid(SCREEN, 0xff445566)));
    r.wait(2 * FADE_MS);
    let new = Size::new(400, 300);
    r.eng.resize_screen(new);
    r.fb = Surface::new(new.w, new.h);
    r.drain();
    assert_eq!(loads(&mut r), vec![(PIC.into(), new, false)]);
    r.wait(50);
    assert_eq!(px(&r), 0xff445566, "the old one, stretched, meanwhile");
    // Made for the new size: at once, it is the same picture.
    assert!(
        r.eng
            .wallpaper_loaded(r.now, PIC, new, false, Some(solid(new, 0xff445577)))
    );
    r.frame();
    assert_eq!(px(&r), 0xff445577);
    assert!(!r.eng.wants_frame());
    // In the middle of a fade, too: the new one is stretched.
    r.draws = true;
    r.eng.change_setting(Setting::Wallpaper("oxide".into()));
    r.drain();
    r.wait(100);
    r.eng.resize_screen(SCREEN);
    r.fb = Surface::new(SCREEN.w, SCREEN.h);
    r.drain();
    r.wait(50);
    assert_eq!(upper(&r), drawn("oxide", true));
}

#[test]
fn the_built_in_ones_follow_the_theme() {
    let mut r = raw(config());
    assert!(r.eng.change_setting(Setting::Dark(false)));
    r.drain();
    r.wait(2 * FADE_MS);
    assert_eq!(upper(&r), drawn("orbit", false));
    // A picture stays as it is, without being read again.
    r.eng.change_setting(Setting::Wallpaper(PIC.into()));
    r.drain();
    loads(&mut r);
    r.eng
        .wallpaper_loaded(r.now, PIC, SCREEN, false, Some(solid(SCREEN, 0xff778899)));
    r.wait(2 * FADE_MS);
    r.eng.change_setting(Setting::Dark(true));
    r.drain();
    r.wait(2 * FADE_MS);
    assert!(loads(&mut r).is_empty());
    assert_eq!(px(&r), 0xff778899);
    // The plain colour of a start that still waits for its picture.
    let mut r = Raw::bare(Config {
        wallpaper: PIC.into(),
        ..config()
    });
    r.wait(50);
    let dark = px(&r);
    r.eng.change_setting(Setting::Dark(false));
    r.wait(50);
    assert!(px(&r) & 255 > dark & 255);
    assert!(
        r.eng
            .wallpaper_loaded(r.now, PIC, SCREEN, false, Some(solid(SCREEN, 0xff778899))),
        "still wanted"
    );
}

#[test]
fn reduce_motion_switches_at_once() {
    let mut r = raw(Config {
        reduce_motion: true,
        ..config()
    });
    r.eng.change_setting(Setting::Wallpaper("horizon".into()));
    r.drain();
    r.frame();
    assert_eq!(upper(&r), drawn("horizon", true));
    assert!(!r.eng.wants_frame());
}
