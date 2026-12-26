//! The volume: keys, the indicator they bring up, the quick menu's slider, the panel's item, and
//! nothing of it on a machine without sound.

#![allow(dead_code)]

#[path = "common/raw.rs"]
mod raw;

use raw::Raw;
use sora_proto::{Event, Key, Request, Setting, Settings};
use sora_wm::keymap::evdev::*;
use sora_wm::*;

fn sound() -> Raw {
    let mut r = Raw::new();
    r.eng.set_sound(true);
    r.wait(50);
    r.actions.clear();
    r
}

/// The volume and whether it is silent, as told to clients.
fn volume(r: &Raw) -> (u8, bool) {
    let s = r.eng.settings();
    (s.volume, s.muted)
}

/// The settings to be saved since the last call.
fn saved(r: &mut Raw) -> Vec<Setting> {
    let changed = |a: HostAction| match a {
        HostAction::SettingChanged { setting } => setting,
        a => panic!("{a:?}"),
    };
    std::mem::take(&mut r.actions)
        .into_iter()
        .map(changed)
        .collect()
}

/// Screen places at 100 %: the panel's item, and in the quick menu the volume's icon and the two
/// ends of its slider.
const PANEL_ITEM: (i32, i32) = (1280 - 8 - 6 - 38 - 88 - 44 - 38 + 17, 800 - 8 - 24);
const POWER: (i32, i32) = (1280 - 8 - 6 - 19, 800 - 8 - 24);
const MENU: (i32, i32) = (1280 - 8 - 6 - 248, 800 - 8 - 24 - 19 - 10 - 289);
const ICON: (i32, i32) = (MENU.0 + 6 + 18, MENU.1 + 6 + 19);
const TRACK: (i32, i32) = (MENU.0 + 6 + 46, 140);

#[test]
fn without_sound_there_is_none_of_it() {
    let mut r = Raw::new();
    let c = r.client();
    r.window(c, 1, 300, 200);
    r.wait(300);
    r.take(c);
    let before = r.fb.pixels().to_vec();
    r.tap(KEY_VOLUMEUP);
    r.wait(50);
    // The window gets the key.
    let keys: Vec<Key> = r
        .take(c)
        .into_iter()
        .filter_map(|e| {
            if let Event::Key { key, .. } = e {
                Some(key)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(keys, [Key::VolumeUp, Key::VolumeUp]);
    assert_eq!(r.fb.pixels(), before);
    assert!(!r.eng.settings().sound);
    // The quick menu's first item is the next one.
    r.click(POWER.0, POWER.1);
    r.tap(KEY_DOWN);
    r.tap(KEY_ENTER);
    assert_eq!(saved(&mut r), [Setting::Dark(false)]);
    // Once a device is found, both have it.
    r.eng.set_sound(true);
    r.click(PANEL_ITEM.0, PANEL_ITEM.1);
    assert_eq!(saved(&mut r), [Setting::Muted(true)]);
    r.eng.set_sound(false);
    r.click(PANEL_ITEM.0, PANEL_ITEM.1);
    assert_eq!(saved(&mut r), []);
}

#[test]
fn keys_and_what_they_show() {
    let mut r = sound();
    let c = r.client();
    r.window(c, 1, 300, 200);
    r.req(c, Request::GetFullSettings);
    r.wait(300);
    r.take(c);
    let before = r.fb.pixels().to_vec();
    r.tap(KEY_VOLUMEUP);
    r.tap(KEY_VOLUMEUP);
    r.tap(KEY_VOLUMEDOWN);
    assert_eq!(volume(&r), (65, false));
    assert_eq!(
        saved(&mut r),
        [
            Setting::Volume(65),
            Setting::Volume(70),
            Setting::Volume(65)
        ]
    );
    let events = r.take(c);
    assert!(
        !events.iter().any(|e| matches!(e, Event::Key { .. })),
        "the window does not get them"
    );
    let last = events.into_iter().rev().find_map(|e| {
        if let Event::FullSettings { settings } = e {
            Some(settings)
        } else {
            None
        }
    });
    assert_eq!(
        last,
        Some(Settings {
            sound: true,
            volume: 65,
            ..r.eng.settings()
        })
    );
    // Shown above the panel for a moment, and then not a pixel is left of it.
    r.wait(1400);
    let shown = r.fb.pixels().to_vec();
    assert_ne!(shown, before);
    r.wait(200);
    assert_eq!(r.fb.pixels(), before);
    // Silence, and back by the same key or by making it louder.
    r.tap(KEY_MUTE);
    assert_eq!(
        (volume(&r), saved(&mut r)),
        ((65, true), vec![Setting::Muted(true)])
    );
    r.tap(KEY_MUTE);
    assert_eq!(
        (volume(&r), saved(&mut r)),
        ((65, false), vec![Setting::Muted(false)])
    );
    r.tap(KEY_MUTE);
    r.tap(KEY_VOLUMEUP);
    assert_eq!(volume(&r), (70, false));
    assert_eq!(
        saved(&mut r),
        [
            Setting::Muted(true),
            Setting::Muted(false),
            Setting::Volume(70)
        ]
    );
    // To the ends and no further; held down, it goes on.
    r.key(KEY_VOLUMEDOWN, true);
    r.wait(3000);
    r.key(KEY_VOLUMEDOWN, false);
    assert_eq!(volume(&r), (0, false));
    r.actions.clear();
    r.tap(KEY_VOLUMEDOWN);
    assert_eq!(saved(&mut r), []);
    r.key(KEY_VOLUMEUP, true);
    r.wait(3000);
    r.key(KEY_VOLUMEUP, false);
    assert_eq!(volume(&r), (100, false));
}

#[test]
fn the_quick_menus_slider() {
    let mut r = sound();
    r.click(POWER.0, POWER.1);
    assert!(r.eng.menu_open());
    let y = ICON.1;
    // Down on the slider sets it, and it follows the pointer until the button is up.
    r.move_to(TRACK.0 + TRACK.1 / 4, y);
    r.button(true);
    assert_eq!(volume(&r), (25, false));
    r.move_to(TRACK.0 + TRACK.1 / 2, y + 100);
    assert_eq!(volume(&r), (50, false));
    r.move_to(TRACK.0 - 500, y);
    assert_eq!(volume(&r), (0, false));
    r.move_to(TRACK.0 + 200, y);
    assert_eq!(volume(&r), (100, false));
    r.button(false);
    r.move_to(TRACK.0 + 10, y);
    assert_eq!(volume(&r), (100, false));
    assert!(r.eng.menu_open());
    // The icon.
    r.click(ICON.0, y);
    assert_eq!(volume(&r), (100, true));
    r.click(ICON.0, y);
    assert_eq!(volume(&r), (100, false));
    // The wheel over it, down and up; elsewhere it does nothing.
    r.eng.pointer_scroll(r.now, 0, 48);
    r.drain();
    r.eng.pointer_scroll(r.now, 0, 48);
    r.drain();
    assert_eq!(volume(&r), (90, false));
    r.eng.pointer_scroll(r.now, 0, -48);
    r.drain();
    assert_eq!(volume(&r), (95, false));
    r.move_to(ICON.0, y + 38);
    r.eng.pointer_scroll(r.now, 0, 48);
    r.drain();
    assert_eq!(volume(&r), (95, false));
    // The arrows, once it is chosen, and Enter for silence.
    r.move_to(10, 10);
    r.tap(KEY_DOWN);
    r.tap(KEY_LEFT);
    r.tap(KEY_LEFT);
    r.tap(KEY_RIGHT);
    assert_eq!(volume(&r), (90, false));
    r.tap(KEY_ENTER);
    assert_eq!(volume(&r), (90, true));
    // Moving the slider ends it.
    r.click(TRACK.0 + TRACK.1 / 10, y);
    assert_eq!(volume(&r), (10, false));
}

#[test]
fn the_panels_item_and_clients() {
    let mut r = sound();
    r.click(PANEL_ITEM.0, PANEL_ITEM.1);
    assert_eq!(volume(&r), (60, true));
    r.eng.pointer_scroll(r.now, 0, -48);
    r.drain();
    assert_eq!(volume(&r), (65, false));
    r.actions.clear();
    // The Settings app.
    let c = r.client();
    r.req(c, Request::GetFullSettings);
    r.take(c);
    r.req(
        c,
        Request::SetSetting {
            setting: Setting::Volume(40),
        },
    );
    assert_eq!(
        (volume(&r), saved(&mut r)),
        ((40, false), vec![Setting::Volume(40)])
    );
    assert_eq!(r.take(c).len(), 1);
    r.req(
        c,
        Request::SetSetting {
            setting: Setting::Volume(40),
        },
    );
    assert_eq!((saved(&mut r), r.take(c)), (vec![], vec![]));
    r.req(
        c,
        Request::SetSetting {
            setting: Setting::Volume(101),
        },
    );
    assert_eq!(volume(&r), (40, false));
    assert!(matches!(r.take(c)[..], [Event::Error { .. }]));
}
